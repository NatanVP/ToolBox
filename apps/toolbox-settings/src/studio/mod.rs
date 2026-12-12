//! Sobreposição do Estúdio (`toolbox-studio`): cartões de Entrada, passos e Resultado e
//! seletor de ferramentas com prévia. O motor fica em `toolbox_core::studio`.

mod ai;
mod copy;
mod launch;
mod overlay;
mod picker;
mod rail;
mod ring;
pub(crate) mod view;

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, RichText, Stroke};
use toolbox_core::rewrite::RewriteProvider;
use toolbox_core::studio::{
    self, Category, Chain, OptionValues, Step, StudioConfig, StudioOpen, StudioState, ToolOutput,
    ToolRef, ToolShape, ToolSpec,
};

use crate::window_style::{self, WindowPalette};
use crate::{icon_cache::IconCache, widgets};
use copy::{Copier, CopyError, DaemonCopier};
use launch::{Input, LaunchArgs};

use rail::Tab;

/// Acima disto a caixa mostra só uma prévia: o egui monta o texto inteiro na tela, e 1 MiB
/// em duas caixas passava de 500 MB de memória. As ferramentas e o Copiar usam tudo.
const BIG_TEXT: usize = 256 * 1024;
/// Tamanho da prévia de um texto grande.
const PREVIEW_BYTES: usize = 64 * 1024;
const WHEEL_STEP_POINTS: f32 = 50.0;

enum FlowAction {
    None,
    OpenSearch,
    ApplyFocused,
    Remove(usize),
    BackTo(usize),
}

enum CatScroll {
    None,
    Instant,
    Smooth,
}

struct StepHeader<'a> {
    index: usize,
    label: &'a str,
    summary: &'a str,
    selected: bool,
    failed: bool,
    scale: f32,
}

pub(crate) struct StudioApp {
    chain: Chain,
    undo_snapshot: Option<Chain>,
    ai_job: Option<ai::Job>,
    ai_provider: Option<Arc<dyn RewriteProvider>>,
    next_ai_run: u64,
    cfg: StudioConfig,
    state: StudioState,
    state_dir: Option<PathBuf>,
    palette: WindowPalette,
    motion: toolbox_core::theme::MotionSettings,
    /// Relógio do egui: facilita testar a abertura sem esperar tempo real.
    opened_at: Option<f64>,
    picker: picker::Picker,
    set_icons: IconCache,
    picker_spin: Option<ring::Spin>,
    category_spin: Option<ring::Spin>,
    wheel_accum: f32,
    category_wheel_accum: f32,
    preview_cache: Option<(ToolRef, u64, picker::Preview)>,
    current: &'static ToolSpec,
    values: OptionValues,
    input_buf: String,
    result_buf: String,
    second_buf: String,
    use_second: bool,
    show_diff: bool,
    diff_cache: Option<Vec<view::Piece>>,
    /// Com uma vista (diferença, tabela, árvore) ativa, a pessoa pediu para ver o texto.
    show_text: bool,
    /// Acima do limite de "ao vivo", a mudança espera o botão Aplicar.
    pending_apply: bool,
    notice: Option<String>,
    copier: Box<dyn Copier>,
    /// Variante escolhida no quadradinho (ex.: `camel` da Caixa).
    variant: Option<String>,
    /// Pasta do `studio.toml` (favoritas, ordem e receitas são gravadas lá).
    cfg_dir: Option<PathBuf>,
    /// Conjunto aberto pela pílula, mesmo que esteja oculto no seletor.
    opened_set: Option<String>,
    /// Busca do Ctrl+K aberta, com o texto digitado.
    search: Option<String>,
    /// Índice do resultado destacado na busca do Ctrl+K.
    search_index: usize,
    /// Última posição do ponteiro vista com a busca aberta (mouse parado não rouba o destaque).
    search_pointer_pos: Option<egui::Pos2>,
    /// Pede ao ScrollArea de categorias para trazer a aba ativa à vista no próximo quadro.
    scroll_cat_into_view: CatScroll,
    /// Relógio do egui da última cópia bem-sucedida (para o aviso "✓ copiado" de 2 s).
    copied_at: Option<f64>,
    /// Nome da receita sendo salva.
    recipe_name: Option<String>,
    /// Texto grande: a pessoa pediu para editar a Entrada / o Resultado mesmo assim.
    edit_big: [bool; 2],
    /// Passo cujas opções o painel edita (etiqueta clicada ou o último aplicado). Mexer nas
    /// opções refaz esse passo, mesmo com uma Edição manual depois dele.
    selected_step: Option<usize>,
    /// Entrada ou "outro texto" editados acima do limite: esperam o Aplicar.
    pending_texts: bool,
    /// O studio.toml não pôde ser lido: nada é gravado por cima dele.
    cfg_readonly: bool,
    /// Retângulos das linhas e do cartão em foco no último quadro.
    #[cfg(test)]
    picker_rects: Vec<(ToolRef, egui::Rect)>,
    #[cfg(test)]
    preview_rect: Option<egui::Rect>,
    #[cfg(test)]
    preview_runs: usize,
    /// Retângulos dos cartões de passos no último quadro.
    #[cfg(test)]
    step_rects: Vec<egui::Rect>,
}

impl StudioApp {
    pub(crate) fn new(
        input: Input,
        args: &LaunchArgs,
        cfg: StudioConfig,
        state: StudioState,
        copier: Box<dyn Copier>,
    ) -> Self {
        let mut chain = Chain::new(input.text.clone());
        chain.set_clock(
            studio::run_ctx_fns().0,
            toolbox_linux::localtime::utc_offset,
        );
        let pick = |id: &str| studio::tool(id).filter(|_| !cfg.disabled.iter().any(|d| d == id));
        let first_in = |c: Category| {
            cfg.ordered(c)
                .first()
                .and_then(|r| r.resolve())
                .or_else(|| studio::tools_in(c).first().copied())
        };
        let mut notice = input.notice.map(str::to_owned);
        let opened_set = match &args.open {
            StudioOpen::Set { name } if cfg.set(name).is_some() => Some(name.clone()),
            StudioOpen::Set { .. } => {
                notice = Some("O conjunto da pílula não existe mais.".into());
                None
            }
            _ => None,
        };
        let first_of_set = opened_set.as_deref().and_then(|name| {
            picker::tools(&cfg, &Tab::Set(name.to_owned()))
                .into_iter()
                .find_map(|r| r.resolve().map(|t| (t, r.variant().map(str::to_owned))))
        });
        let requested = args.tool.as_deref().and_then(pick);
        if args.tool.is_some() && requested.is_none() {
            notice = Some("A ferramenta pedida pela pílula não existe mais.".into());
        }
        let current = requested
            .or_else(|| match &args.open {
                StudioOpen::Category { category } => first_in(*category),
                StudioOpen::Set { .. } => first_of_set.as_ref().map(|f| f.0),
                _ => None,
            })
            .or_else(|| state.last_tool.as_deref().and_then(pick))
            .or_else(|| first_in(Category::Text))
            .or_else(|| studio::tools().first().copied());
        let current = match current {
            Some(t) => t,
            // Sem nenhuma ferramenta registrada não há o que mostrar; só acontece num build
            // quebrado, e a janela abre com a primeira de teste do motor.
            None => &FALLBACK,
        };
        let mut picker = picker::new(&cfg, opened_set.as_deref());
        if let StudioOpen::Category { category } = &args.open
            && let Some(index) = picker
                .cats
                .iter()
                .position(|tab| *tab == Tab::Category(*category))
        {
            picker.cat = index;
        }
        let variant = first_of_set
            .filter(|f| requested.is_none() && f.0.id == current.id)
            .and_then(|f| f.1);
        let values = variant
            .as_deref()
            .and_then(|v| current.values_for_variant(v))
            .unwrap_or_else(|| cfg.values_for(current));
        let scroll_cat_into_view = if picker.cat > 0 {
            CatScroll::Instant
        } else {
            CatScroll::None
        };
        let mut app = StudioApp {
            chain,
            undo_snapshot: None,
            ai_job: None,
            ai_provider: None,
            next_ai_run: 0,
            palette: window_style::current(),
            motion: toolbox_core::theme::MotionSettings::default(),
            opened_at: None,
            picker,
            set_icons: IconCache::new(),
            picker_spin: None,
            category_spin: None,
            wheel_accum: 0.0,
            category_wheel_accum: 0.0,
            preview_cache: None,
            current,
            values,
            input_buf: input.text,
            result_buf: String::new(),
            second_buf: String::new(),
            use_second: false,
            show_diff: false,
            diff_cache: None,
            show_text: false,
            pending_apply: false,
            notice,
            copier,
            cfg,
            state,
            state_dir: None,
            variant,
            cfg_dir: None,
            opened_set,
            search: None,
            search_index: 0,
            search_pointer_pos: None,
            scroll_cat_into_view,
            copied_at: None,
            recipe_name: None,
            edit_big: [false; 2],
            selected_step: None,
            pending_texts: false,
            cfg_readonly: false,
            #[cfg(test)]
            picker_rects: Vec::new(),
            #[cfg(test)]
            preview_rect: None,
            #[cfg(test)]
            preview_runs: 0,
            #[cfg(test)]
            step_rects: Vec::new(),
        };
        if let StudioOpen::Recipe { name } = &args.open {
            if !app.append_recipe(name) {
                app.notice = Some("A receita da pílula não existe mais.".into());
            }
        } else if app.current.is_manual()
            || (!app.input_buf.is_empty() && app.current.shape == ToolShape::Transform)
        {
            app.apply();
        }
        app.sync();
        app
    }

    fn is_current_last(&self) -> bool {
        matches!(self.chain.steps().last(), Some(Step::Tool { id, .. }) if id == self.current.id)
    }

    fn is_live(&self) -> bool {
        self.chain.result().len() <= self.cfg.behavior.live_limit
            && self.chain.original().len() <= self.cfg.behavior.live_limit
    }

    fn sync(&mut self) {
        if let Some(job) = &self.ai_job
            && !self.chain.manual_running(job.index, job.run)
        {
            job.cancel();
        }
        self.result_buf.clear();
        self.result_buf.push_str(self.chain.result());
        self.diff_cache = None;
        self.show_text = false;
    }

    /// O passo que as opções do painel editam: o escolhido, se ainda é a ferramenta atual; senão
    /// o último, se é ela.
    fn editing_index(&self) -> Option<usize> {
        let is_current = |i: usize| matches!(self.chain.steps().get(i), Some(Step::Tool { id, .. }) if id == self.current.id);
        self.selected_step.filter(|&i| is_current(i)).or_else(|| {
            self.chain
                .steps()
                .len()
                .checked_sub(1)
                .filter(|&i| is_current(i))
        })
    }

    /// Aplica a ferramenta atual: refaz o passo dela que está em edição, ou acrescenta um novo.
    fn apply(&mut self) {
        self.apply_to(self.editing_index());
    }

    /// Leva para a cadeia a Entrada que esperava o Aplicar.
    fn flush_texts(&mut self) {
        if self.pending_texts {
            self.undo_snapshot = None;
            self.chain.set_original(self.input_buf.clone());
            self.chain
                .set_second(self.use_second.then(|| self.second_buf.clone()));
            self.pending_texts = false;
        }
    }

    /// Acrescenta todos os passos da receita; `false` se ela não existe mais.
    fn append_recipe(&mut self, name: &str) -> bool {
        let Some(recipe) = self.cfg.recipe(name).cloned() else {
            return false;
        };
        self.flush_texts();
        for step in recipe.steps {
            if let Step::Tool { id, values } = step {
                self.chain.append_tool(&id, values);
            }
        }
        let index = self
            .chain
            .first_waiting()
            .or_else(|| self.chain.steps().len().checked_sub(1));
        if let Some(index) = index {
            self.select_step(index);
        }
        self.pending_apply = false;
        self.sync();
        true
    }

    fn apply_to(&mut self, index: Option<usize>) {
        self.flush_texts();
        match index {
            Some(i) => self.chain.set_values(i, self.values.clone()),
            None => {
                self.chain.append_tool(self.current.id, self.values.clone());
                self.selected_step = self.chain.steps().len().checked_sub(1);
            }
        }
        self.pending_apply = false;
        self.sync();
    }

    fn set_current_tool(&mut self, spec: &'static ToolSpec, variant: Option<&str>) {
        self.current = spec;
        self.variant = variant
            .filter(|v| spec.variants.iter().any(|x| x.id == *v))
            .map(str::to_owned);
        self.values = self.tool_values(spec, variant);
        self.state.last_tool = Some(spec.id.to_owned());
        self.selected_step = None;
    }

    fn tool_values(&self, spec: &ToolSpec, variant: Option<&str>) -> OptionValues {
        variant
            .and_then(|v| spec.values_for_variant(v))
            .unwrap_or_else(|| self.cfg.values_for(spec))
    }

    /// Seleção na busca ou nas sugestões.
    fn select(&mut self, spec: &'static ToolSpec, variant: Option<&str>) {
        self.set_current_tool(spec, variant);
        match spec.shape {
            ToolShape::Manual => {
                if let Some(index) = self.editing_index() {
                    self.select_step(index);
                } else {
                    self.apply_to(None);
                }
            }
            ToolShape::Generate => self.pending_apply = false,
            ToolShape::Transform | ToolShape::Compare => {
                if self.is_live() {
                    self.apply();
                } else {
                    self.pending_apply = true;
                }
            }
        }
    }

    fn values_changed(&mut self) {
        if self.current.is_manual() {
            // Atualiza só a instrução. A entrada pendente fica para o botão Rodar.
            if let Some(index) = self.editing_index() {
                self.chain.set_values(index, self.values.clone());
                self.sync();
            }
            return;
        }
        let applied = self.editing_index().is_some();
        if self.current.shape == ToolShape::Generate && !applied {
            return;
        }
        if self.is_live() {
            self.apply();
        } else {
            self.pending_apply = true;
        }
    }

    fn start_ai(&mut self, ctx: &egui::Context) {
        if self.ai_job.is_some() || !self.current.is_manual() {
            return;
        }
        if self.pending_texts || self.editing_index().is_none() {
            self.apply_to(self.editing_index());
        }
        let Some(index) = self.editing_index() else {
            return;
        };
        let run = self.next_ai_run;
        self.next_ai_run = run.wrapping_add(1);
        if !self.chain.begin_manual(index, run) {
            return;
        }
        let text = self.chain.text_before(index);
        let instruction = self.current.text(&self.values, studio::AI_INSTRUCTION_KEY);
        let job = ai::validate(text, instruction).and_then(|()| {
            ai::Job::spawn(
                ctx.clone(),
                index,
                run,
                text.to_owned(),
                instruction.to_owned(),
                self.ai_provider.clone(),
                self.cfg_dir.clone(),
            )
        });
        match job {
            Ok(job) => self.ai_job = Some(job),
            Err(error) => self.chain.finish_manual(index, run, Err(error)),
        }
        self.sync();
    }

    fn cancel_ai(&mut self) {
        if let Some(job) = &self.ai_job {
            job.cancel();
            self.chain.cancel_manual(job.index, job.run);
        }
    }

    fn receive_ai(&mut self) {
        if let Some(result) = self.ai_job.as_ref().and_then(ai::Job::take_result)
            && let Some(job) = self.ai_job.take()
            && !job.cancelled()
        {
            self.chain.finish_manual(job.index, job.run, result);
            self.sync();
        }
    }

    fn ai_progress(&mut self, ui: &mut egui::Ui) {
        let Some(job) = &self.ai_job else {
            return;
        };
        if job.cancelled() {
            ui.colored_label(self.palette.muted, "Cancelando…");
        } else {
            ui.horizontal(|ui| {
                ui.colored_label(self.palette.muted, "Pedindo à IA…");
                if widgets::secondary_button(ui, "Cancelar").clicked() {
                    self.cancel_ai();
                }
            });
        }
    }

    fn ai_controls(&mut self, ui: &mut egui::Ui) -> bool {
        ui.colored_label(self.palette.muted, "não roda sozinho");
        let index = self.editing_index();
        if self
            .ai_job
            .as_ref()
            .is_some_and(|job| Some(job.index) == index || job.cancelled())
        {
            self.ai_progress(ui);
            return false;
        }
        let ready = self.ai_job.is_none() && index.is_none_or(|i| self.chain.manual_ready(i));
        ui.add_enabled_ui(ready, |ui| widgets::primary_button(ui, "Rodar"))
            .inner
            .clicked()
    }

    fn generate(&mut self) {
        self.apply();
    }

    fn edit_result(&mut self) {
        self.chain.edit_result(self.result_buf.clone());
        self.diff_cache = None;
    }

    fn edit_input(&mut self) {
        self.cancel_ai();
        if self.input_buf.len() > self.cfg.behavior.live_limit {
            self.diff_cache = None;
            self.pending_texts = true;
            self.pending_apply = true;
            return;
        }
        self.undo_snapshot = None;
        self.chain.set_original(self.input_buf.clone());
        self.sync();
    }

    fn undo(&mut self) {
        if let Some(snapshot) = self.undo_snapshot.take() {
            self.chain = snapshot;
        } else if !self.chain.undo() {
            return;
        }
        self.selected_step = self.chain.steps().len().checked_sub(1);
        if let Some(index) = self.selected_step {
            self.select_step(index);
        }
        self.sync();
    }

    fn reset(&mut self) {
        if !self.chain.steps().is_empty() {
            self.undo_snapshot = Some(self.chain.clone());
        }
        self.chain.reset();
        self.selected_step = None;
        self.sync();
    }

    fn select_step(&mut self, index: usize) {
        if let Some(Step::Tool { id, values }) = self.chain.steps().get(index).cloned()
            && let Some(spec) = studio::tool(&id)
        {
            self.current = spec;
            self.values = values;
            self.variant = None;
        }
        self.selected_step = Some(index);
    }

    fn back_to(&mut self, index: usize) {
        if index < self.chain.steps().len().saturating_sub(1) {
            self.undo_snapshot = Some(self.chain.clone());
        }
        self.chain.truncate_after(index);
        self.select_step(index);
        self.sync();
    }

    fn remove_step(&mut self, index: usize) {
        if index >= self.chain.steps().len() {
            return;
        }
        self.undo_snapshot = Some(self.chain.clone());
        self.chain.remove(index);
        self.selected_step = match self.selected_step {
            Some(i) if i == index => None,
            Some(i) if i > index => Some(i - 1),
            other => other,
        };
        self.sync();
    }

    fn set_second(&mut self) {
        self.cancel_ai();
        if self.use_second && self.second_buf.len() > self.cfg.behavior.live_limit {
            self.pending_texts = true;
            self.pending_apply = true;
            return;
        }
        self.undo_snapshot = None;
        let second = self.use_second.then(|| self.second_buf.clone());
        self.chain.set_second(second);
        self.sync();
    }

    /// O primeiro passo que falhou: índice, nome e a mensagem (com linha e coluna).
    fn first_error(&self) -> Option<(usize, String)> {
        (0..self.chain.steps().len()).find_map(|i| {
            let err = self.chain.state(i)?.error.as_ref()?;
            let name = self.chip_labels().get(i).cloned().unwrap_or_default();
            Some((i, format!("{name}: {}", err.message())))
        })
    }

    /// Copia o Resultado; `true` se pode fechar a janela.
    fn copy(&mut self, ctx: &egui::Context, close: bool) -> bool {
        let text = self.chain.result().to_owned();
        match self.copier.copy(&text) {
            Ok(()) => {
                self.copied_at = Some(ctx.input(|i| i.time));
                self.notice = None;
                true
            }
            Err(e) => {
                ctx.copy_text(text);
                self.notice = Some(match e {
                    CopyError::NoDaemon if close => {
                        "Copiado só enquanto a janela está aberta: o ToolBox não está rodando, e \
                         fechar perderia o texto."
                            .into()
                    }
                    CopyError::NoDaemon => {
                        "Copiado. Sem o ToolBox rodando, a cópia vale enquanto a janela estiver \
                         aberta."
                            .into()
                    }
                    CopyError::TooLarge => {
                        "Copiado pela janela: passa de 2 MiB, e o ToolBox não guarda tanto.".into()
                    }
                    CopyError::Refused(msg) => format!("O ToolBox recusou a cópia ({msg})."),
                });
                false
            }
        }
    }

    fn close_window(&self, ctx: &egui::Context) {
        self.save_state();
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn open_search(&mut self) {
        self.search = Some(String::new());
        self.search_index = 0;
        self.search_pointer_pos = None;
    }

    fn apply_search_result(&mut self, spec: &'static ToolSpec) {
        let tab = Tab::Category(spec.category);
        if let Some(category) = self.picker.cats.iter().position(|item| *item == tab)
            && let Some(index) = picker::tools(&self.cfg, &tab)
                .iter()
                .position(|r| r.tool_id() == spec.id)
        {
            self.picker.cat = category;
            self.picker.tool[category] = index;
            self.picker_spin = None;
            self.category_spin = None;
        }
        self.select(spec, None);
        self.search = None;
        self.search_index = 0;
    }

    /// Etiquetas dos passos ("Limpar texto › Ordenar linhas › Edição manual").
    fn chip_labels(&self) -> Vec<String> {
        self.chain
            .steps()
            .iter()
            .map(|s| match s {
                Step::Tool { id, .. } => {
                    studio::tool(id).map_or_else(|| id.clone(), |t| t.name.into())
                }
                Step::Manual { .. } => "Edição manual".into(),
            })
            .collect()
    }

    /// Recarrega o que o seletor mostra ao voltar à janela, sem consultar o disco nos
    /// quadros ociosos.
    fn reload_collections(&mut self) {
        let Some(dir) = &self.cfg_dir else {
            return;
        };
        if let Ok(source) = crate::storage::read_studio(&dir.join(studio::config::STUDIO_FILE))
            && let Ok((cfg, warnings)) = StudioConfig::parse(&source)
        {
            // Com avisos, nada é gravado pela janela: as receitas salvas só nela ficam.
            let recipes_changed = warnings.is_empty() && cfg.recipes != self.cfg.recipes;
            if !recipes_changed
                && cfg.sets == self.cfg.sets
                && cfg.hidden_categories == self.cfg.hidden_categories
            {
                return;
            }
            if recipes_changed {
                self.cfg.recipes = cfg.recipes;
            }
            self.cfg.sets = cfg.sets;
            self.cfg.hidden_categories = cfg.hidden_categories;
            self.sync_picker_sets();
        }
    }

    fn sync_picker_sets(&mut self) {
        if self
            .opened_set
            .as_deref()
            .is_some_and(|name| self.cfg.set(name).is_none())
        {
            self.opened_set = None;
        }
        self.picker.sync_sets(&self.cfg, self.opened_set.as_deref());
        self.category_spin = None;
        self.picker_spin = None;
        self.preview_cache = None;
    }

    /// Muda o config da janela e grava a mesma mudança por cima do studio.toml **relido**:
    /// o que a página Estúdio das configurações gravou nesse meio-tempo não se perde. Se o
    /// arquivo não pôde ser lido, ou tem itens que não existem mais, nada é gravado (eles
    /// sumiriam); a mudança vale só até fechar a janela. Se a operação for recusada, a
    /// janela passa a usar a configuração relida.
    fn update_cfg(&mut self, change: impl Fn(&mut StudioConfig) -> bool) -> bool {
        self.preview_cache = None;
        let mut local = self.cfg.clone();
        let changed = change(&mut local);
        if changed {
            self.cfg = local;
        }
        let Some(dir) = self.cfg_dir.clone() else {
            return changed;
        };
        if self.cfg_readonly {
            if changed {
                self.notice = Some(
                    "O studio.toml tem um erro: a mudança vale só até fechar. Corrija na página Estúdio."
                        .into(),
                );
            }
            return changed;
        }
        let path = dir.join(studio::config::STUDIO_FILE);
        let loaded = crate::storage::read_studio(&path).ok().and_then(|source| {
            let (fresh, warnings) = StudioConfig::parse(&source).ok()?;
            warnings.is_empty().then_some((source, fresh))
        });
        let Some((source, fresh)) = loaded else {
            if changed {
                self.notice = Some(
                    "O studio.toml tem itens que não existem mais: abra a página Estúdio das \
                     configurações para revisar. A mudança vale só até fechar."
                        .into(),
                );
            }
            return changed;
        };
        let mut updated = fresh.clone();
        if !changed || !change(&mut updated) {
            let picker_changed = self.cfg.sets != fresh.sets
                || self.cfg.recipes != fresh.recipes
                || self.cfg.hidden_categories != fresh.hidden_categories;
            self.cfg = fresh;
            if picker_changed {
                self.sync_picker_sets();
            }
            self.notice = Some("A ordem mudou em outra janela; recarreguei".into());
            return false;
        }
        if let Err(e) = crate::storage::update_studio_window(&path, &source, &fresh, &updated) {
            tracing::warn!(erro = ?e.kind(), "studio.toml não foi salvo");
            self.notice = Some("Não deu para salvar as preferências do Estúdio.".into());
        }
        if self.cfg.sets != updated.sets {
            self.cfg.sets = updated.sets;
            self.sync_picker_sets();
        }
        true
    }

    /// A ferramenta (ou a variante) atual como referência de favorita.
    fn current_ref(&self) -> ToolRef {
        ToolRef(match &self.variant {
            Some(v) => format!("{}#{v}", self.current.id),
            None => self.current.id.to_owned(),
        })
    }

    fn is_favorite(&self) -> bool {
        self.cfg.favorites.contains(&self.current_ref())
    }

    fn toggle_favorite(&mut self) {
        let r = self.current_ref();
        let want = !self.cfg.favorites.contains(&r);
        self.update_cfg(|cfg| {
            if cfg.favorites.contains(&r) != want {
                cfg.toggle_favorite(r.clone());
            }
            true
        });
    }

    /// Grava os passos atuais (sem as Edições manuais) como receita; o mesmo nome substitui.
    fn save_recipe(&mut self, name: &str) -> bool {
        let name = name.trim();
        let steps = self.chain.recipe();
        if name.is_empty() || steps.is_empty() {
            return false;
        }
        let recipe = studio::Recipe {
            name: name.to_owned(),
            steps,
        };
        self.notice = Some(format!("Receita \"{name}\" salva."));
        self.update_cfg(|cfg| {
            cfg.recipes.retain(|r| r.name != recipe.name);
            cfg.recipes.push(recipe.clone());
            true
        });
        self.sync_picker_sets();
        true
    }

    /// Sugestão pelo conteúdo, se ligada e se ainda não é a ferramenta atual aplicada.
    fn suggestion(&self) -> Option<studio::Suggestion> {
        if !self.cfg.behavior.suggestions {
            return None;
        }
        let s = studio::suggest(self.chain.result())?;
        let applied = self.is_current_last() && self.current.id == s.tool;
        (!applied && studio::tool(s.tool).is_some()).then_some(s)
    }

    fn take_suggestion(&mut self, s: &studio::Suggestion) {
        if let Some(spec) = studio::tool(s.tool) {
            self.select(spec, s.variant);
        }
    }

    /// Resultados da busca do Ctrl+K (sem as desligadas), no máximo 12.
    fn search_results(&self, query: &str) -> Vec<&'static ToolSpec> {
        studio::search(query)
            .into_iter()
            .filter(|t| !self.cfg.disabled.iter().any(|d| d == t.id))
            .take(12)
            .collect()
    }

    fn save_state(&self) {
        if let Some(dir) = &self.state_dir
            && let Err(e) = studio::config::save_state(dir, &self.state)
        {
            tracing::warn!(erro = ?e.kind(), "estado do Estúdio não foi salvo");
        }
    }

    // ----------------------------------------------------------------------------------
    // Desenho
    // ----------------------------------------------------------------------------------

    /// Rótulo, cor, glyph opcional de conjunto e símbolo padrão de uma categoria do seletor.
    fn tab_appearance<'a>(
        &'a self,
        tab: &'a Tab,
    ) -> (&'a str, egui::Color32, Option<&'a str>, &'static str) {
        let (label, color, icon) = picker::appearance(&self.cfg, tab, self.palette.accent);
        let (color, symbol) = match tab {
            Tab::Favorites => (color, "★"),
            Tab::Category(Category::Text) => (color, "¶"),
            Tab::Category(Category::Dev) => (color, "{}"),
            Tab::Category(Category::Data) => (color, "≡"),
            Tab::Category(_) => (color, "◈"),
            Tab::Recipes => (overlay::RECIPES_COLOR, "»"),
            Tab::Set(_) => (color, "◈"),
        };
        (label, overlay::tint_for(color, self.palette), icon, symbol)
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        let now = ui.ctx().input(|i| i.time);
        let show_copied = if let Some(at) = self.copied_at {
            let elapsed = (now - at).max(0.0);
            if elapsed >= 2.0 {
                self.copied_at = None;
                false
            } else {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(
                        (2.0 - elapsed).max(0.01),
                    ));
                true
            }
        } else {
            false
        };

        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let can_undo = !self.chain.steps().is_empty() || self.undo_snapshot.is_some();
            if ui
                .add_enabled_ui(can_undo, |ui| {
                    overlay::ghost_button(ui, "Desfazer", Some("↶"), Some("Ctrl Z"), false)
                })
                .inner
                .clicked()
            {
                self.undo();
            }
            if overlay::ghost_button(ui, "Diferenças", Some("±"), Some("D"), self.show_diff)
                .clicked()
            {
                self.show_diff = !self.show_diff;
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if overlay::primary_button(ui, "Copiar", Some("Ctrl C"), false).clicked() {
                    self.copy(ui.ctx(), false);
                }
                if self.cfg.behavior.copy_and_close
                    && overlay::secondary_button(ui, "Copiar e fechar", Some("Ctrl ⏎")).clicked()
                    && self.copy(ui.ctx(), true)
                {
                    self.close_window(ui.ctx());
                }
                if show_copied {
                    let c = overlay::colors(self.palette);
                    ui.label(RichText::new("✓ copiado").size(12.5).color(c.success));
                }
            });
        });
    }

    /// Parte descritiva da sugestão para a barra de cima (ex.: `"parece JSON"`).
    fn suggestion_hint(label: &str) -> String {
        let head = label.split(" → ").next().unwrap_or(label).trim();
        if let Some(rest) = head.strip_prefix("Parece ") {
            format!("parece {rest}")
        } else {
            head.to_owned()
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui, scale: f32) {
        let p = self.palette;
        let c = overlay::colors(p);
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0 * scale;
            ui.label(RichText::new("✦").size(16.0 * scale).color(p.accent_ink));
            ui.label(
                RichText::new("Estúdio")
                    .size(18.0 * scale)
                    .strong()
                    .color(c.text),
            );

            let chars = self.input_buf.chars().count();
            let count_text = if chars == 1 {
                "1 caractere".to_owned()
            } else {
                format!("{chars} caracteres")
            };
            let suggestion = self.suggestion();
            if let Some(sug) = suggestion {
                let hint = Self::suggestion_hint(sug.label);
                let meta = format!("{count_text} · {hint}");
                let response = ui
                    .add(
                        egui::Label::new(RichText::new(meta).size(12.0 * scale).color(c.muted))
                            .sense(egui::Sense::click())
                            .selectable(false),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!("Aplicar sugestão: {}", sug.label));
                if response.clicked() {
                    self.take_suggestion(&sug);
                }
            } else {
                ui.add(
                    egui::Label::new(RichText::new(count_text).size(12.0 * scale).color(c.muted))
                        .selectable(false),
                );
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0 * scale;
                // Botão fechar × (32 × 32), equivale ao Esc.
                let close_side = 32.0 * scale;
                let (close_rect, mut close_resp) =
                    ui.allocate_exact_size(egui::Vec2::splat(close_side), egui::Sense::click());
                close_resp = close_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Fechar · Esc");
                if close_resp.hovered() {
                    ui.painter()
                        .rect_filled(close_rect, 8.0 * scale, c.hover_bg);
                }
                if close_resp.has_focus() {
                    overlay::focus_ring(ui.painter(), close_rect, 8.0 * scale, p.accent_ink);
                }
                ui.painter().text(
                    close_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "×",
                    egui::FontId::proportional(17.0 * scale),
                    if close_resp.hovered() {
                        c.text
                    } else {
                        c.muted
                    },
                );
                close_resp
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Fechar"));
                if close_resp.clicked() {
                    self.close_window(ui.ctx());
                }

                // Campo de busca (220 × 32): clique abre a busca do Ctrl K.
                let search_size = egui::vec2(220.0 * scale, 32.0 * scale);
                let (search_rect, mut search_resp) =
                    ui.allocate_exact_size(search_size, egui::Sense::click());
                search_resp = search_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                let fill = if search_resp.hovered() {
                    c.surface_2
                } else {
                    c.surface_subtle
                };
                ui.painter().rect(
                    search_rect,
                    8.0 * scale,
                    fill,
                    Stroke::new(1.0, c.border),
                    egui::StrokeKind::Inside,
                );
                if search_resp.has_focus() {
                    overlay::focus_ring(ui.painter(), search_rect, 8.0 * scale, p.accent_ink);
                }
                let icon_center =
                    egui::pos2(search_rect.left() + 16.0 * scale, search_rect.center().y);
                overlay::paint_search_icon(ui.painter(), icon_center, 13.0 * scale, c.muted);
                let mut inner = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(egui::Rect::from_min_max(
                            egui::pos2(search_rect.left() + 28.0 * scale, search_rect.top()),
                            egui::pos2(search_rect.right() - 8.0 * scale, search_rect.bottom()),
                        ))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                inner.add(
                    egui::Label::new(
                        RichText::new("Buscar ferramenta")
                            .size(12.0 * scale)
                            .color(c.muted),
                    )
                    .truncate()
                    .selectable(false),
                );
                inner.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    overlay::keycap(ui, "Ctrl K");
                });
                search_resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, "Buscar ferramenta")
                });
                if search_resp.clicked() {
                    self.open_search();
                }
            });
        });
    }

    fn step_picker_category(&mut self, steps: i32, now: f64) {
        let from = self.picker.cat;
        self.picker.step_cat(steps);
        if from != self.picker.cat {
            self.picker_spin = None;
            self.scroll_cat_into_view = CatScroll::Smooth;
            ring::retarget(
                &mut self.category_spin,
                from,
                self.picker.cat,
                now,
                self.motion.time_scale > 0.0,
            );
        }
    }

    fn step_picker_tool(&mut self, steps: i32, now: f64) {
        let cat = self.picker.cat;
        let len = picker::tools(&self.cfg, &self.picker.cats[cat]).len();
        self.move_picker_tool(len, steps, now);
    }

    fn move_picker_tool(&mut self, len: usize, steps: i32, now: f64) {
        let cat = self.picker.cat;
        let from = self.picker.tool[cat];
        self.picker.step_tool(len, steps);
        ring::retarget(
            &mut self.picker_spin,
            from,
            self.picker.tool[cat],
            now,
            self.motion.time_scale > 0.0,
        );
    }

    fn apply_focused_tool(&mut self) {
        let Some(reference) = self.picker.focused(&self.cfg) else {
            return;
        };
        if let Some(name) = reference.recipe_name() {
            self.append_recipe(name);
        } else if let Some(spec) = reference.resolve() {
            self.set_current_tool(spec, reference.variant());
            self.apply_to(None);
        }
    }

    fn wheel_picker(
        &mut self,
        ctx: &egui::Context,
        layout: &ring::Layout,
        progress: f32,
        now: f64,
    ) {
        if self.search.is_some() {
            return;
        }
        let transform = overlay::card_transform(ctx.content_rect().center(), progress);
        let events = ctx.input(|input| {
            let pos = input.pointer.hover_pos()?;
            let over_card = [layout.input, layout.flow, layout.result]
                .into_iter()
                .any(|rect| (transform * rect).contains(pos));
            if over_card {
                return None;
            }
            Some(
                input
                    .events
                    .iter()
                    .filter_map(|event| {
                        let egui::Event::MouseWheel {
                            delta,
                            modifiers,
                            unit,
                            ..
                        } = event
                        else {
                            return None;
                        };
                        let delta = if modifiers.shift && delta.y == 0.0 {
                            delta.x
                        } else {
                            delta.y
                        };
                        (delta.is_finite() && delta != 0.0).then_some((
                            modifiers.shift,
                            *unit,
                            -delta,
                        ))
                    })
                    .collect::<Vec<_>>(),
            )
        });
        for (category, unit, delta) in events.into_iter().flatten() {
            let steps = match unit {
                egui::MouseWheelUnit::Point => {
                    let accum = if category {
                        &mut self.category_wheel_accum
                    } else {
                        &mut self.wheel_accum
                    };
                    *accum += delta;
                    let steps = (*accum / WHEEL_STEP_POINTS) as i32;
                    *accum %= WHEEL_STEP_POINTS;
                    steps
                }
                egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => delta.round() as i32,
            };
            if steps == 0 {
                continue;
            }
            if category {
                self.step_picker_category(steps, now);
            } else {
                self.step_picker_tool(steps, now);
            }
        }
    }

    fn cached_preview(&mut self, reference: &ToolRef) -> Option<&picker::Preview> {
        if self.picker_spin.is_some() || self.category_spin.is_some() {
            return None;
        }
        // A prévia usa o texto que chegaria ao próximo passo. Se uma edição grande ainda
        // está pendente, vale o limite sobre o que a pessoa acabou de digitar.
        let input = if self.pending_texts {
            self.input_buf.as_str()
        } else {
            self.chain.result()
        };
        let mut hasher = DefaultHasher::new();
        input.hash(&mut hasher);
        let hash = hasher.finish();
        if self
            .preview_cache
            .as_ref()
            .is_none_or(|(cached_ref, cached_hash, _)| {
                *cached_ref != *reference || *cached_hash != hash
            })
        {
            let live_limit = self.cfg.behavior.live_limit;
            let preview = match reference.recipe_name() {
                Some(name) => picker::preview_recipe(
                    self.cfg.recipe(name)?,
                    input,
                    self.chain.second(),
                    live_limit,
                ),
                None => {
                    let spec = reference.resolve()?;
                    let values = self.tool_values(spec, reference.variant());
                    picker::preview(spec, &values, input, live_limit)
                }
            };
            self.preview_cache = Some((reference.clone(), hash, preview));
            #[cfg(test)]
            {
                self.preview_runs += 1;
            }
        }
        self.preview_cache.as_ref().map(|(_, _, preview)| preview)
    }

    fn draw_picker(&mut self, ui: &mut egui::Ui, layout: &ring::Layout, now: f64) {
        let ctx = ui.ctx().clone();
        for spin in [&mut self.category_spin, &mut self.picker_spin] {
            if self.motion.time_scale <= 0.0 || spin.as_ref().is_some_and(|spin| spin.done(now)) {
                *spin = None;
            }
            if spin.is_some() {
                ctx.request_repaint();
            }
        }
        #[cfg(test)]
        {
            self.picker_rects.clear();
            self.preview_rect = None;
        }
        let scale = layout.scale;
        let cat = self.picker.cat;
        let tools_len = self
            .picker
            .cats
            .get(cat)
            .map_or(0, |tab| picker::tools(&self.cfg, tab).len());
        let focus = self.picker.tool.get(cat).copied().unwrap_or(0);
        let counter = if tools_len == 0 {
            "0 de 0".to_owned()
        } else {
            format!("{} de {tools_len}", focus.min(tools_len - 1) + 1)
        };

        let header_rect = egui::Rect::from_min_size(
            layout.picker.min,
            egui::vec2(layout.picker.width(), 36.0 * scale),
        );
        let mut header_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(header_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        overlay::column_header(&mut header_ui, scale, "Ferramentas", &counter);

        self.picker_categories(ui, layout, now);
        self.picker_tools(ui, layout, now);

        // Rodapé do seletor com as dicas de navegação.
        let c = overlay::colors(self.palette);
        let footer_rect = egui::Rect::from_min_max(
            egui::pos2(layout.picker.left(), layout.picker.bottom() - 28.0 * scale),
            layout.picker.max,
        );
        overlay::divider_h(ui.painter(), footer_rect.x_range(), footer_rect.top());
        let mut footer = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(footer_rect.shrink2(egui::vec2(8.0 * scale, 0.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        footer.spacing_mut().item_spacing.x = 4.0 * scale;
        let hint_size = (10.5 * scale).clamp(9.5, 12.0);
        overlay::keycap(&mut footer, "roda");
        footer.add(
            egui::Label::new(RichText::new("ferramenta ·").size(hint_size).color(c.muted))
                .selectable(false),
        );
        overlay::keycap(&mut footer, "← →");
        footer.add(
            egui::Label::new(RichText::new("categoria ·").size(hint_size).color(c.muted))
                .selectable(false),
        );
        overlay::keycap(&mut footer, "Enter");
        footer.add(
            egui::Label::new(RichText::new("encaixar").size(hint_size).color(c.muted))
                .selectable(false),
        );
    }

    fn picker_categories(&mut self, ui: &mut egui::Ui, layout: &ring::Layout, now: f64) {
        let area = layout.picker_categories;
        let scale = layout.scale;
        let focus = self.picker.cat;
        let c = overlay::colors(self.palette);
        let accent = self.palette.accent;
        overlay::divider_v(ui.painter(), area.right(), area.y_range());

        let mut clicked = None;
        let scroll_to_active = std::mem::replace(&mut self.scroll_cat_into_view, CatScroll::None);
        let inner = area.shrink2(egui::vec2(4.0 * scale, 8.0 * scale));
        let mut col = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        col.set_clip_rect(col.clip_rect().intersect(area));
        egui::ScrollArea::vertical()
            .id_salt("studio-picker-cats")
            .max_height(inner.height())
            .auto_shrink(false)
            .animated(self.motion.time_scale > 0.0)
            .show(&mut col, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0 * scale;
                for (index, tab) in self.picker.cats.iter().enumerate() {
                    let active = index == focus;
                    let (label, color, glyph, symbol) = self.tab_appearance(tab);
                    let label = label.to_owned();
                    let glyph = glyph.map(str::to_owned);
                    let (rect, mut response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 32.0 * scale),
                        egui::Sense::click(),
                    );
                    response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if active
                        && !matches!(scroll_to_active, CatScroll::None)
                        && !inner.contains_rect(rect)
                    {
                        let anim = if matches!(scroll_to_active, CatScroll::Instant)
                            || self.motion.time_scale <= 0.0
                        {
                            egui::style::ScrollAnimation::none()
                        } else {
                            egui::style::ScrollAnimation::default()
                        };
                        ui.scroll_to_rect_animation(rect, Some(egui::Align::Center), anim);
                    }
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::Button, true, active, &label)
                    });

                    let radius = 8.0 * scale;
                    if active {
                        let active_bg = color.gamma_multiply(if c.dark { 0.14 } else { 0.24 });
                        ui.painter().rect_filled(rect, radius, active_bg);
                        // Barra de 3 × 20 px na cor da categoria encostada no lado direito.
                        let bar = egui::Rect::from_center_size(
                            egui::pos2(rect.right() - 1.5 * scale, rect.center().y),
                            egui::vec2(3.0 * scale, 20.0 * scale),
                        );
                        ui.painter().rect_filled(bar, 1.5 * scale, color);
                    } else if response.hovered() {
                        ui.painter().rect_filled(rect, radius, c.hover_bg);
                    }
                    if response.has_focus() {
                        overlay::focus_ring(ui.painter(), rect, radius, accent);
                    }

                    let icon_side = 14.0 * scale;
                    let icon_rect = egui::Rect::from_center_size(
                        egui::pos2(rect.left() + 14.0 * scale, rect.center().y),
                        egui::Vec2::splat(icon_side),
                    );
                    let icon_color = if !c.dark {
                        if active { c.text } else { c.muted }
                    } else if active {
                        color
                    } else {
                        color.gamma_multiply(0.75)
                    };
                    if let Some(ref glyph_name) = glyph {
                        self.set_icons
                            .paint_glyph(ui.painter(), icon_rect, glyph_name, icon_color);
                    } else {
                        ui.painter().text(
                            icon_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            symbol,
                            egui::FontId::proportional(icon_side),
                            icon_color,
                        );
                    }

                    let label_rect = egui::Rect::from_min_max(
                        egui::pos2(rect.left() + 26.0 * scale, rect.top()),
                        egui::pos2(rect.right() - 6.0 * scale, rect.bottom()),
                    );
                    let mut text = RichText::new(&label).size(12.0 * scale).color(if active {
                        c.text
                    } else {
                        c.muted
                    });
                    if active {
                        text = text.strong();
                    }
                    overlay::picker_label(ui, label_rect, text);

                    if response.clicked() {
                        response.surrender_focus();
                        clicked = Some(index);
                    }
                }
            });
        if let Some(index) = clicked {
            self.step_picker_category(index as i32 - focus as i32, now);
            ui.ctx().request_repaint();
        }
    }

    fn picker_tools(&mut self, ui: &mut egui::Ui, layout: &ring::Layout, now: f64) {
        let area = layout.picker_tools;
        let old_clip = ui.clip_rect();
        ui.set_clip_rect(old_clip.intersect(area));
        let cat = self.picker.cat;
        let tab = &self.picker.cats[cat];
        let tools = picker::tools(&self.cfg, tab);
        let (_, color, _, _) = self.tab_appearance(tab);
        self.picker.step_tool(tools.len(), 0);
        let focus = self.picker.tool[cat];
        let scale = layout.scale;
        let center = area.center();
        if tools.is_empty() {
            let rect = egui::Rect::from_center_size(center, egui::vec2(area.width(), 50.0 * scale));
            let muted = overlay::colors(self.palette).muted;
            overlay::picker_label(
                ui,
                rect,
                RichText::new("Nada aqui").color(muted).size(13.0 * scale),
            );
            ui.set_clip_rect(old_clip);
            return;
        }
        let position = self
            .picker_spin
            .as_ref()
            .map_or(focus as f32, |s| s.value(now));
        let row_h = 34.0;
        let card_h = 204.0;
        let row_gap = 6.0;
        let focus_y = center.y + ((focus as f32 - position) * row_h).clamp(-100.0, 100.0) * scale;
        let next_step = self.chain.steps().len() + 1;
        let can_click = self.picker_spin.is_none();
        let sense = if can_click {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        };
        let mut clicked = None;

        // Primeiro as linhas inativas da roda, depois o degradê nas extremidades e por fim o cartão.
        for (index, reference) in tools.iter().enumerate() {
            if index == focus {
                continue;
            }
            let distance = index as f32 - focus as f32;
            let offset =
                row_h * distance + (card_h * 0.5 + row_gap - row_h * 0.5) * distance.signum();
            let y = focus_y + offset * scale;
            let rect = egui::Rect::from_center_size(
                egui::pos2(center.x, y),
                egui::vec2(area.width() - 8.0 * scale, row_h * scale),
            );
            let visible = rect.intersect(area);
            if !visible.is_positive() {
                continue;
            }
            let Some((icon, name, _)) = picker::card_info(&self.cfg, reference) else {
                continue;
            };
            let mut response = ui.interact(visible, ui.scope_id().with(("tool", reference)), sense);
            if can_click {
                response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
            }
            response
                .widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, false, &name));
            #[cfg(test)]
            self.picker_rects.push((reference.clone(), visible));
            let alpha = (1.0 - 0.18 * (index as f32 - position).abs()).max(0.15);
            overlay::picker_row(
                ui,
                rect,
                scale,
                (&icon, &name),
                color,
                alpha,
                can_click && response.hovered(),
            );
            if can_click && response.clicked() {
                response.surrender_focus();
                clicked = Some(index);
            }
        }

        // Máscara de degradê de 48 px nas extremidades superior e inferior da roda.
        let fade_bg = overlay::colors(self.palette).window_bg;
        let fade_h = (48.0 * scale).min(area.height() * 0.35);
        overlay::vertical_fade(
            ui.painter(),
            egui::Rect::from_min_size(area.min, egui::vec2(area.width(), fade_h)),
            fade_bg,
            true,
        );
        overlay::vertical_fade(
            ui.painter(),
            egui::Rect::from_min_size(
                egui::pos2(area.left(), area.bottom() - fade_h),
                egui::vec2(area.width(), fade_h),
            ),
            fade_bg,
            false,
        );

        // Cartão em foco por cima do degradê.
        if let Some(reference) = tools.get(focus)
            && let Some((icon, name, description)) = picker::card_info(&self.cfg, reference)
        {
            let rect = egui::Rect::from_center_size(
                egui::pos2(center.x, focus_y),
                egui::vec2(area.width() - 8.0 * scale, card_h * scale),
            );
            let visible = rect.intersect(area);
            if visible.is_positive() {
                let mut card_resp =
                    ui.interact(visible, ui.scope_id().with(("tool", reference)), sense);
                if can_click {
                    card_resp = card_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                }
                card_resp.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::Button, true, true, &name)
                });
                #[cfg(test)]
                {
                    self.preview_rect = Some(visible);
                }
                let footer = match reference.recipe_name().and_then(|n| self.cfg.recipe(n)) {
                    Some(recipe) if recipe.steps.len() > 1 => format!(
                        "Encaixar como passos {next_step} a {}",
                        next_step + recipe.steps.len() - 1
                    ),
                    _ => format!("Encaixar como passo {next_step}"),
                };
                let preview = self.cached_preview(reference);
                let btn_resp = overlay::picker_card(
                    ui,
                    rect,
                    scale,
                    color,
                    (&icon, &name, &description),
                    preview,
                    footer,
                );
                if can_click && (btn_resp.clicked() || card_resp.clicked()) {
                    card_resp.surrender_focus();
                    btn_resp.surrender_focus();
                    clicked = Some(focus);
                }
            }
        }

        ui.set_clip_rect(old_clip);
        if let Some(index) = clicked {
            if index == focus {
                self.apply_focused_tool();
            } else {
                self.move_picker_tool(tools.len(), index as i32 - focus as i32, now);
            }
            ui.ctx().request_repaint();
        }
    }

    fn options_panel(&mut self, ui: &mut egui::Ui) {
        let p = self.palette;
        ui.horizontal(|ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(self.current.description)
                        .size(12.0)
                        .color(p.muted),
                )
                .wrap(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let fav = self.is_favorite();
                let tip = if self.variant.is_some() {
                    "Favoritar esta variante (vira quadradinho próprio)"
                } else {
                    "Favoritar"
                };
                if window_style::segment(ui, if fav { "★" } else { "☆" }, fav)
                    .on_hover_text(tip)
                    .clicked()
                {
                    self.toggle_favorite();
                }
            });
        });
        if let Some(v) = self
            .variant
            .as_deref()
            .and_then(|v| self.current.variants.iter().find(|x| x.id == v))
        {
            ui.colored_label(p.accent_ink, v.label);
        }
        ui.add_space(4.0);
        match self.current.shape {
            ToolShape::Generate => {
                ui.horizontal(|ui| {
                    let again = self.editing_index().is_some();
                    if widgets::primary_button(ui, if again { "Gerar de novo" } else { "Gerar" })
                        .clicked()
                    {
                        self.generate();
                    }
                });
            }
            ToolShape::Compare => {
                let mut on = self.use_second;
                if widgets::switch(
                    ui,
                    &mut on,
                    "Comparar com outro texto",
                    Some("Padrão: Entrada × Resultado"),
                )
                .changed()
                {
                    self.use_second = on;
                    self.set_second();
                }
            }
            ToolShape::Transform | ToolShape::Manual => {}
        }
        if self.pending_apply && !self.current.is_manual() {
            ui.colored_label(p.muted, "Texto grande: as mudanças esperam o Aplicar.");
            if widgets::primary_button(ui, "Aplicar").clicked() {
                self.apply();
            }
        }
        ui.add_space(4.0);
        ui.scope(|ui| {
            let run_ai = self.current.is_manual() && self.ai_controls(ui);
            let spec = self.current;
            if view::options(ui, spec, &mut self.values) {
                self.values_changed();
            }
            if run_ai {
                self.start_ai(ui.ctx());
            }
            if let Some(index) = self.editing_index()
                && let Some(state) = self.chain.state(index)
            {
                if let Some(err) = &state.error {
                    ui.add_space(8.0);
                    ui.colored_label(p.danger_text, err.message());
                }
                if let Some(ToolOutput::Info(rows)) = &state.output {
                    ui.add_space(10.0);
                    window_style::caption(ui, "Resultado da análise");
                    view::info(ui, rows);
                }
            }
        });
    }

    /// Campo para salvar os passos atuais como receita no studio.toml.
    fn recipe_editor(&mut self, ui: &mut egui::Ui) {
        let Some(mut name) = self.recipe_name.take() else {
            return;
        };
        window_style::caption(ui, "Nome da receita");
        let r = widgets::search_field(ui, &mut name, "ex.: Limpar lista de e-mails");
        r.request_focus();
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let mut keep = true;
        ui.horizontal(|ui| {
            if (widgets::primary_button(ui, "Salvar").clicked() || enter) && self.save_recipe(&name)
            {
                keep = false;
            }
            if widgets::secondary_button(ui, "Cancelar").clicked() {
                keep = false;
            }
        });
        if keep {
            self.recipe_name = Some(name);
        }
    }

    /// Resumo curto das opções escolhidas num passo do fluxo.
    fn step_summary(&self, index: usize) -> String {
        let Some(Step::Tool { id, values }) = self.chain.steps().get(index) else {
            return String::new();
        };
        let Some(spec) = studio::tool(id) else {
            return String::new();
        };
        spec.options
            .iter()
            .filter_map(|option| {
                if let studio::OptionKind::Choice { choices, .. } = option.kind {
                    choices
                        .iter()
                        .find(|(value, _)| *value == spec.text(values, option.key))
                        .map(|(_, label)| *label)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }

    fn chips(&mut self, ui: &mut egui::Ui, scale: f32) -> Vec<egui::Rect> {
        let step_count = self.chain.steps().len();
        let steps_info = match step_count {
            0 => String::new(),
            1 => "1 passo".to_owned(),
            n => format!("{n} passos"),
        };
        overlay::column_header(ui, scale, "Fluxo", &steps_info);

        let avail_h = ui.available_height();
        let inner_w = (ui.available_width() - 16.0 * scale).max(60.0);
        // Largura somada de "Recomeçar [Ctrl R]" + "Salvar receita [S]" numa só linha.
        let one_row_footer = inner_w >= 310.0;
        let base_footer_h: f32 = if one_row_footer { 44.0 } else { 76.0 };
        let footer_h = if self.recipe_name.is_some() {
            (base_footer_h + 114.0).min((avail_h - 48.0).max(96.0))
        } else {
            base_footer_h
        };
        let body_h = (avail_h - footer_h).max(48.0);

        let mut rects = Vec::new();
        let mut action = FlowAction::None;
        let first_waiting = self.chain.first_waiting();
        let focused_name = self
            .picker
            .focused(&self.cfg)
            .and_then(|r| picker::card_info(&self.cfg, &r))
            .map(|(_, name, _)| name);
        let c = overlay::colors(self.palette);

        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(
                (10.0 * scale).round() as i8,
                (8.0 * scale).round() as i8,
            ))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("studio-steps")
                    .max_height((body_h - 16.0 * scale).max(40.0))
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let labels = self.chip_labels();
                        for (i, label) in labels.iter().enumerate() {
                            let (rect, step_action) =
                                self.flow_step_card(ui, i, label, scale, step_count, first_waiting);
                            if !matches!(step_action, FlowAction::None) {
                                action = step_action;
                            }
                            rects.push(rect);
                            ui.add_space(6.0 * scale);
                        }

                        if step_count == 0 {
                            if self.pending_apply || self.current.shape == ToolShape::Generate {
                                egui::Frame::new()
                                    .fill(c.surface_subtle)
                                    .corner_radius(8)
                                    .inner_margin(8)
                                    .show(ui, |ui| self.options_panel(ui));
                                ui.add_space(8.0 * scale);
                            } else if self.flow_empty_state(ui, scale) {
                                action = FlowAction::OpenSearch;
                            }
                        }

                        if self.flow_add_slot(ui, step_count + 1, focused_name.as_deref(), scale) {
                            action = FlowAction::ApplyFocused;
                        }
                    });
            });

        let footer_top = ui.max_rect().bottom() - footer_h;
        let footer_rect = egui::Rect::from_min_max(
            egui::pos2(ui.max_rect().left(), footer_top),
            ui.max_rect().max,
        );
        self.flow_footer(ui, footer_rect, scale, one_row_footer);

        match action {
            FlowAction::None => {}
            FlowAction::OpenSearch => self.open_search(),
            FlowAction::ApplyFocused => self.apply_focused_tool(),
            FlowAction::Remove(i) => self.remove_step(i),
            FlowAction::BackTo(i) => self.back_to(i),
        }
        rects
    }

    fn flow_step_card(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        label: &str,
        scale: f32,
        step_count: usize,
        first_waiting: Option<usize>,
    ) -> (egui::Rect, FlowAction) {
        let p = self.palette;
        let c = overlay::colors(p);
        let selected = self.selected_step.or_else(|| self.editing_index()) == Some(index);
        let failed = self.chain.state(index).is_some_and(|s| s.error.is_some());
        let summary = self.step_summary(index);
        let mut action = FlowAction::None;

        let card_rect = ui
            .push_id(index, |ui| {
                let card =
                    ui.scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
                        let fill = if selected {
                            c.surface_2
                        } else {
                            c.surface_subtle
                        };
                        let stroke = if selected {
                            Stroke::new(1.0, p.accent.gamma_multiply(0.53))
                        } else {
                            Stroke::new(1.0, c.hairline)
                        };
                        let frame_resp = egui::Frame::new()
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(8)
                            .inner_margin(egui::Margin {
                                left: if selected { 11 } else { 10 },
                                right: 10,
                                top: 8,
                                bottom: 8,
                            })
                            .show(ui, |ui| {
                                ui.set_width((ui.available_width() - 2.0).max(40.0));
                                if self.flow_step_header(
                                    ui,
                                    StepHeader {
                                        index,
                                        label,
                                        summary: &summary,
                                        selected,
                                        failed,
                                        scale,
                                    },
                                ) {
                                    action = FlowAction::Remove(index);
                                }
                                if first_waiting.is_some_and(|w| w < index) {
                                    ui.colored_label(c.muted, "Aguardando o passo de IA anterior.");
                                }
                                if !selected
                                    && self.ai_job.as_ref().is_some_and(|job| {
                                        job.index == index
                                            && self.chain.manual_running(index, job.run)
                                    })
                                {
                                    self.ai_progress(ui);
                                }
                                if selected && self.flow_step_body(ui, index, step_count, scale) {
                                    action = FlowAction::BackTo(index);
                                }
                            });
                        if selected {
                            // Barra de 3 px na cor de destaque encostada à esquerda.
                            let r = frame_resp.response.rect;
                            let bar = egui::Rect::from_min_max(
                                egui::pos2(r.left(), r.top() + 4.0),
                                egui::pos2(r.left() + 3.0, r.bottom() - 4.0),
                            );
                            ui.painter().rect_filled(bar, 1.5, p.accent);
                        }
                    });
                // O fundo pertence ao Ui pai: botões e opções recebem os próprios cliques.
                if card.response.clicked() {
                    self.select_step(index);
                }
                card.response.rect
            })
            .inner;
        (card_rect, action)
    }

    fn flow_step_header(&self, ui: &mut egui::Ui, h: StepHeader<'_>) -> bool {
        let StepHeader {
            index,
            label,
            summary,
            selected,
            failed,
            scale,
        } = h;
        let p = self.palette;
        let c = overlay::colors(p);
        let mut removed = false;
        ui.horizontal(|ui| {
            // Número num círculo de 20 px.
            let circle_d = 20.0 * scale;
            let (c_rect, _) =
                ui.allocate_exact_size(egui::Vec2::splat(circle_d), egui::Sense::hover());
            ui.painter().circle_filled(
                c_rect.center(),
                circle_d * 0.5,
                if selected { p.accent } else { c.hairline },
            );
            ui.painter().text(
                c_rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("{}", index + 1),
                egui::FontId::proportional(11.0 * scale),
                if selected { p.accent_text } else { c.muted },
            );

            let title = format!("{}{label}", if failed { "⚠ " } else { "" });
            let mut name_text = RichText::new(title).size(14.0 * scale).color(if selected {
                c.text
            } else {
                c.text_soft
            });
            if selected {
                name_text = name_text.strong();
            }
            ui.add(egui::Label::new(name_text).truncate().selectable(false));

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if selected {
                    let trash_side = 24.0 * scale;
                    let (t_rect, mut t_resp) =
                        ui.allocate_exact_size(egui::Vec2::splat(trash_side), egui::Sense::click());
                    t_resp = t_resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Remover passo · Del");
                    if t_resp.hovered() {
                        ui.painter().rect_filled(t_rect, 6.0 * scale, c.hover_bg);
                    }
                    if t_resp.has_focus() {
                        overlay::focus_ring(ui.painter(), t_rect, 6.0 * scale, p.accent_ink);
                    }
                    overlay::paint_trash_icon(
                        ui.painter(),
                        t_rect.center(),
                        14.0 * scale,
                        if t_resp.hovered() {
                            p.danger_text
                        } else {
                            c.muted
                        },
                    );
                    t_resp.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::Role::Button,
                            true,
                            format!("Tirar passo {}", index + 1),
                        )
                    });
                    if t_resp.clicked() {
                        removed = true;
                    }
                }
                if !summary.is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(summary).size(12.0 * scale).color(c.muted))
                            .truncate()
                            .selectable(false),
                    );
                }
            });
        });
        removed
    }

    fn flow_step_body(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        step_count: usize,
        scale: f32,
    ) -> bool {
        let c = overlay::colors(self.palette);
        ui.add_space(6.0 * scale);
        let div_y = ui.cursor().top();
        overlay::divider_h(ui.painter(), ui.max_rect().x_range(), div_y);
        ui.add_space(8.0 * scale);
        if matches!(self.chain.steps().get(index), Some(Step::Tool { .. })) {
            self.options_panel(ui);
        } else {
            ui.colored_label(c.muted, "Edição manual do Resultado.");
        }
        if index + 1 < step_count {
            ui.add_space(6.0 * scale);
            return overlay::ghost_button(ui, "Voltar até aqui", None, Some("Ctrl B"), false)
                .clicked();
        }
        false
    }

    /// Bloco de 72 px do fluxo vazio com ícone `+` e botão "Adicionar primeiro passo".
    fn flow_empty_state(&self, ui: &mut egui::Ui, scale: f32) -> bool {
        let p = self.palette;
        let c = overlay::colors(p);
        let empty_h = 72.0 * scale;
        let (rect, mut resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), empty_h),
            egui::Sense::click(),
        );
        resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        let bg = if resp.hovered() {
            c.hover_bg
        } else {
            c.surface_subtle
        };
        ui.painter().rect_filled(rect, 8.0 * scale, bg);
        overlay::dashed_rect(ui.painter(), rect, 8.0 * scale, c.border);
        if resp.has_focus() {
            overlay::focus_ring(ui.painter(), rect, 8.0 * scale, p.accent_ink);
        }
        ui.painter().text(
            egui::pos2(rect.center().x, rect.center().y - 12.0 * scale),
            egui::Align2::CENTER_CENTER,
            "+",
            egui::FontId::proportional(18.0 * scale),
            p.accent_ink,
        );
        ui.painter().text(
            egui::pos2(rect.center().x, rect.center().y + 12.0 * scale),
            egui::Align2::CENTER_CENTER,
            "Adicionar primeiro passo",
            egui::FontId::proportional(13.0 * scale),
            c.text,
        );
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, "Adicionar primeiro passo")
        });
        ui.add_space(8.0 * scale);
        resp.clicked()
    }

    /// Espaço tracejado de 40 px: `"+ Passo NN · <ferramenta em foco>"` + tecla `Enter`.
    fn flow_add_slot(
        &self,
        ui: &mut egui::Ui,
        next_step: usize,
        focused_name: Option<&str>,
        scale: f32,
    ) -> bool {
        let p = self.palette;
        let c = overlay::colors(p);
        let slot_h = 40.0 * scale;
        let (slot_rect, mut slot_resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), slot_h),
            if focused_name.is_some() {
                egui::Sense::click()
            } else {
                egui::Sense::hover()
            },
        );
        if focused_name.is_some() {
            slot_resp = slot_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        if focused_name.is_some() && slot_resp.hovered() {
            ui.painter().rect_filled(slot_rect, 8.0 * scale, c.hover_bg);
        }
        overlay::dashed_rect(ui.painter(), slot_rect, 8.0 * scale, c.border);
        if focused_name.is_some() && slot_resp.has_focus() {
            overlay::focus_ring(ui.painter(), slot_rect, 8.0 * scale, p.accent_ink);
        }
        let mut slot_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(slot_rect.shrink2(egui::vec2(10.0 * scale, 0.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        slot_ui.spacing_mut().item_spacing.x = 4.0 * scale;
        if let Some(name) = focused_name {
            slot_ui.add(
                egui::Label::new(
                    RichText::new(format!("+ Passo {next_step:02} ·"))
                        .size(12.5 * scale)
                        .color(c.muted),
                )
                .selectable(false),
            );
            slot_ui.add(
                egui::Label::new(
                    RichText::new(name)
                        .size(12.5 * scale)
                        .strong()
                        .color(c.text),
                )
                .truncate()
                .selectable(false),
            );
            slot_ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                overlay::keycap(ui, "Enter");
            });
            let full = format!("+ Passo {next_step:02} · {name}");
            slot_resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &full));
            slot_resp.clicked()
        } else {
            let fallback = format!("+ Passo {next_step:02} · escolha uma ferramenta");
            slot_ui.add(
                egui::Label::new(RichText::new(&fallback).size(12.5 * scale).color(c.muted))
                    .truncate()
                    .selectable(false),
            );
            false
        }
    }

    /// Rodapé fixo da coluna do Fluxo: editor de receita (quando aberto), Recomeçar e Salvar receita.
    fn flow_footer(
        &mut self,
        ui: &mut egui::Ui,
        footer_rect: egui::Rect,
        scale: f32,
        one_row: bool,
    ) {
        overlay::divider_h(ui.painter(), footer_rect.x_range(), footer_rect.top());
        let inner = footer_rect.shrink2(egui::vec2(8.0 * scale, 6.0));
        let mut footer_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        footer_ui.set_clip_rect(footer_ui.clip_rect().intersect(footer_rect));
        let draw_buttons = |app: &mut Self, ui: &mut egui::Ui| {
            let has_steps = !app.chain.steps().is_empty();
            if ui
                .add_enabled_ui(has_steps, |ui| {
                    overlay::ghost_button(ui, "Recomeçar", None, Some("Ctrl R"), false)
                })
                .inner
                .clicked()
            {
                app.reset();
            }
            let can_save = !app.chain.recipe().is_empty();
            if ui
                .add_enabled_ui(can_save, |ui| {
                    overlay::ghost_button(ui, "Salvar receita", None, Some("S"), false)
                })
                .inner
                .clicked()
            {
                app.recipe_name = Some(String::new());
            }
        };
        let draw_actions = |app: &mut Self, ui: &mut egui::Ui| {
            ui.set_max_width(inner.width());
            if one_row {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    draw_buttons(app, ui);
                });
            } else {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    draw_buttons(app, ui);
                });
            }
        };
        if self.recipe_name.is_some() {
            egui::ScrollArea::vertical()
                .id_salt("studio-flow-footer")
                .max_height(inner.height().max(30.0))
                .auto_shrink(false)
                .show(&mut footer_ui, |ui| {
                    ui.set_max_width(inner.width());
                    self.recipe_editor(ui);
                    ui.add_space(4.0);
                    draw_actions(self, ui);
                });
        } else {
            draw_actions(self, &mut footer_ui);
        }
    }

    fn text_box(
        ui: &mut egui::Ui,
        text: &mut String,
        id: &str,
        height: f32,
        interactive: bool,
        hint: Option<&str>,
    ) -> egui::Response {
        let c = overlay::current_colors();
        egui::Frame::new()
            .fill(c.surface_subtle)
            .stroke(Stroke::new(1.0, c.hairline))
            .corner_radius(8)
            .inner_margin(8)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(id)
                    .max_height(height)
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let mut edit = egui::TextEdit::multiline(text)
                            .id_salt(id)
                            .font(egui::TextStyle::Monospace)
                            .frame(egui::Frame::NONE)
                            .interactive(interactive)
                            .lock_focus(true);
                        if let Some(hint) = hint {
                            edit = edit.hint_text(RichText::new(hint).color(c.muted));
                        }
                        let response =
                            ui.add_sized([ui.available_width(), (height - 4.0).max(20.0)], edit);
                        // O egui só aplica `set_focus_lock_filter` a partir do segundo quadro com
                        // foco; limpar `focus_direction` impede que uma seta logo após o clique
                        // leve o foco para outra coluna da janela única.
                        if response.has_focus() {
                            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                        }
                        response
                    })
                    .inner
            })
            .inner
    }

    /// Prévia só de leitura de um texto grande; `true` se a pessoa pediu para editar.
    fn big_preview(ui: &mut egui::Ui, text: &str, id: &str, height: f32) -> bool {
        let p = window_style::current();
        let mut cut = PREVIEW_BYTES.min(text.len());
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        let start_y = ui.cursor().top();
        ui.colored_label(
            p.muted,
            format!(
                "Texto grande ({} KiB): mostrando o começo. As ferramentas e o Copiar usam o texto inteiro.",
                text.len() / 1024
            ),
        );
        let label_h = (ui.cursor().top() - start_y).max(0.0);
        // Desconta o aviso acima, a moldura (18 px), o espaçamento e o botão "Editar mesmo assim".
        let reserve = label_h + 18.0 + ui.spacing().item_spacing.y + 38.0;
        egui::Frame::new()
            .fill(p.surface)
            .stroke(Stroke::new(p.border_width, p.border))
            .corner_radius(p.radius)
            .inner_margin(8)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(id)
                    .max_height((height - reserve).max(40.0))
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.label(RichText::new(&text[..cut]).monospace().color(p.text));
                    });
            });
        widgets::secondary_button(ui, "Editar mesmo assim (mais lento)").clicked()
    }

    fn entrada(&mut self, ui: &mut egui::Ui, scale: f32) {
        let chars = self.input_buf.chars().count();
        let lines = if self.input_buf.is_empty() {
            0
        } else {
            self.input_buf.lines().count()
        };
        let lines_word = if lines == 1 { "linha" } else { "linhas" };
        let info = format!("{chars} car. · {lines} {lines_word}");
        overlay::column_header(ui, scale, "Entrada", &info);
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(
                (10.0 * scale).round() as i8,
                (8.0 * scale).round() as i8,
            ))
            .show(ui, |ui| {
                let avail = (ui.available_height() - 18.0).max(80.0);
                let height = if self.use_second {
                    (avail * 0.46).max(80.0)
                } else {
                    avail
                };
                if self.input_buf.len() > BIG_TEXT && !self.edit_big[0] {
                    if Self::big_preview(ui, &self.input_buf, "studio-input-big", height) {
                        self.edit_big[0] = true;
                    }
                } else if Self::text_box(
                    ui,
                    &mut self.input_buf,
                    "studio-input",
                    height,
                    true,
                    Some("Cole ou digite um texto"),
                )
                .changed()
                {
                    self.edit_input();
                }
                if self.use_second {
                    ui.add_space(6.0 * scale);
                    window_style::caption(ui, "OUTRO TEXTO · para comparar");
                    if Self::text_box(
                        ui,
                        &mut self.second_buf,
                        "studio-second",
                        (avail * 0.42).max(60.0),
                        true,
                        Some("Cole ou digite outro texto"),
                    )
                    .changed()
                    {
                        self.set_second();
                    }
                }
            });
    }

    fn resultado(&mut self, ui: &mut egui::Ui, scale: f32) {
        let p = self.palette;
        let info = if self.show_diff {
            if self.input_buf.len() > BIG_TEXT || self.result_buf.len() > BIG_TEXT {
                "Diferenças".to_owned()
            } else {
                let pieces = self
                    .diff_cache
                    .get_or_insert_with(|| view::word_diff(&self.input_buf, &self.result_buf));
                let count = view::diff_count(pieces);
                if count == 1 {
                    "Diferenças · 1 trecho".to_owned()
                } else {
                    format!("Diferenças · {count} trechos")
                }
            }
        } else {
            format!("{} car.", self.result_buf.chars().count())
        };
        overlay::column_header(ui, scale, "Resultado", &info);
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(
                (10.0 * scale).round() as i8,
                (8.0 * scale).round() as i8,
            ))
            .show(ui, |ui| {
                let error_h = if self.first_error().is_some() {
                    28.0 * scale
                } else {
                    0.0
                };
                let avail_h = (ui.available_height() - error_h).max(60.0);
                self.result_view(ui, avail_h);
                if let Some((_, message)) = self.first_error() {
                    ui.add_space(4.0);
                    ui.colored_label(p.danger_text, message);
                }
            });
    }

    fn result_view(&mut self, ui: &mut egui::Ui, box_height: f32) {
        if self.show_diff {
            self.word_diff_view(ui, box_height);
            return;
        }
        let view = self
            .is_current_last()
            .then(|| self.chain.last_view().cloned())
            .flatten();
        // Vistas estruturadas reservam espaço para o botão "Mostrar o texto" abaixo delas.
        let view_h = (box_height - 44.0).max(40.0);
        match view {
            Some(ToolOutput::Diff(lines)) if !self.show_text => {
                egui::ScrollArea::vertical()
                    .id_salt("studio-diff")
                    .max_height(view_h)
                    .show(ui, |ui| view::diff_lines(ui, &lines));
                if widgets::secondary_button(ui, "Mostrar o texto").clicked() {
                    self.show_text = true;
                }
            }
            Some(ToolOutput::Table(t)) if !self.show_text => {
                ui.allocate_ui(egui::vec2(ui.available_width(), view_h), |ui| {
                    view::table(ui, &t)
                });
                if widgets::secondary_button(ui, "Mostrar o texto").clicked() {
                    self.show_text = true;
                }
            }
            Some(ToolOutput::Tree(node)) if !self.show_text => {
                ui.allocate_ui(egui::vec2(ui.available_width(), view_h), |ui| {
                    view::tree(ui, &node)
                });
                if widgets::secondary_button(ui, "Mostrar o texto").clicked() {
                    self.show_text = true;
                }
            }
            _ if self.result_buf.len() > BIG_TEXT && !self.edit_big[1] => {
                if Self::big_preview(
                    ui,
                    &self.result_buf,
                    "studio-result-big",
                    (box_height - 18.0).max(40.0),
                ) {
                    self.edit_big[1] = true;
                }
            }
            _ => {
                if Self::text_box(
                    ui,
                    &mut self.result_buf,
                    "studio-result",
                    (box_height - 18.0).max(40.0),
                    true,
                    None,
                )
                .changed()
                {
                    self.edit_result();
                }
            }
        }
    }

    fn word_diff_view(&mut self, ui: &mut egui::Ui, box_height: f32) {
        let p = self.palette;
        if self.input_buf.len() > BIG_TEXT || self.result_buf.len() > BIG_TEXT {
            ui.colored_label(
                p.muted,
                "Ver diferenças funciona até 256 KiB de texto; este é maior.",
            );
            return;
        }

        let pieces = self
            .diff_cache
            .get_or_insert_with(|| view::word_diff(&self.input_buf, &self.result_buf));
        ui.colored_label(p.muted, view::diff_summary(pieces));
        if pieces.is_empty() {
            return;
        }
        // Desconta o resumo desenhado acima e a margem/borda (18 px) da moldura.
        let scroll_h = (ui.available_height() - 18.0)
            .min((box_height - 42.0).max(40.0))
            .max(40.0);
        egui::Frame::new()
            .fill(p.surface)
            .stroke(Stroke::new(p.border_width, p.border))
            .corner_radius(p.radius)
            .inner_margin(8)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("studio-worddiff")
                    .max_height(scroll_h)
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(view::diff_job(pieces, p)).wrap());
                    });
            });
    }

    fn keys(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};

        let consume_shortcut = |modifiers, key: Key| {
            ctx.input_mut(|i| {
                if !i.consume_key(modifiers, key) {
                    return false;
                }
                let symbol = key.symbol_or_name();
                if symbol.len() == 1 {
                    i.events.retain(|event| {
                        !matches!(event, egui::Event::Text(text) if text.eq_ignore_ascii_case(symbol))
                    });
                }
                true
            })
        };
        if consume_shortcut(Modifiers::COMMAND, Key::K) {
            if self.search.is_some() {
                self.search = None;
                self.search_index = 0;
            } else {
                self.open_search();
            }
        }
        if let Some(query) = self.search.clone() {
            if consume_shortcut(Modifiers::NONE, Key::Escape) {
                self.search = None;
                self.search_index = 0;
                return;
            }
            let results = self.search_results(&query);
            if !results.is_empty() {
                self.search_index = self.search_index.min(results.len() - 1);
                let down =
                    ctx.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown));
                let up = ctx.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp));
                if down > 0 {
                    self.search_index = (self.search_index + down).min(results.len() - 1);
                }
                if up > 0 {
                    self.search_index = self.search_index.saturating_sub(up);
                }
                if consume_shortcut(Modifiers::NONE, Key::Enter) {
                    self.apply_search_result(results[self.search_index]);
                }
            } else {
                let _ = consume_shortcut(Modifiers::NONE, Key::Enter);
            }
            return;
        }
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        if consume_shortcut(Modifiers::COMMAND, Key::Enter) && self.copy(ctx, true) {
            self.close_window(ctx);
        }
        if ctx.input_mut(|i| {
            let copy = i.events.contains(&egui::Event::Copy);
            i.events.retain(|e| *e != egui::Event::Copy);
            copy
        }) {
            self.copy(ctx, false);
        }
        let now = ctx.input(|i| i.time);
        for (key, category, step) in [
            (Key::ArrowLeft, true, -1),
            (Key::ArrowRight, true, 1),
            (Key::ArrowUp, false, -1),
            (Key::ArrowDown, false, 1),
        ] {
            let count = ctx.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, key)) as i32;
            if count > 0 {
                if category {
                    self.step_picker_category(count * step, now);
                } else {
                    self.step_picker_tool(count * step, now);
                }
            }
        }
        if consume_shortcut(Modifiers::NONE, Key::Enter) {
            self.apply_focused_tool();
        }
        // Um R ou B digitado tem os mesmos eventos de uma tecla de atalho sem Ctrl.
        if consume_shortcut(Modifiers::COMMAND, Key::R) {
            self.reset();
        }
        if consume_shortcut(Modifiers::NONE, Key::S) {
            self.recipe_name = Some(String::new());
        }
        let selected = self.selected_step.or_else(|| self.editing_index());
        if consume_shortcut(Modifiers::COMMAND, Key::B)
            && let Some(index) = selected
        {
            self.back_to(index);
        }
        if consume_shortcut(Modifiers::NONE, Key::Delete)
            && let Some(index) = selected
        {
            self.remove_step(index);
        }
        if consume_shortcut(Modifiers::NONE, Key::D) {
            self.show_diff = !self.show_diff;
        }
        if consume_shortcut(Modifiers::NONE, Key::Slash) {
            self.open_search();
        }
        if consume_shortcut(Modifiers::COMMAND, Key::Z) {
            self.undo();
        }
        if consume_shortcut(Modifiers::NONE, Key::Escape) {
            self.close_window(ctx);
        }
    }

    /// A busca do Ctrl+K: cartão de 420 px a 20% do topo, linhas de 34 px, ↑/↓, Enter e Esc.
    fn search_popup(&mut self, ctx: &egui::Context) -> Option<egui::Rect> {
        let mut query = self.search.take()?;
        let prev_query = query.clone();
        let p = self.palette;
        let c = overlay::colors(p);
        let screen = ctx.content_rect();
        let card_w = 420.0_f32.min((screen.width() - 32.0).max(260.0));
        let top_pos = egui::pos2(screen.center().x, screen.top() + screen.height() * 0.20);
        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
        let pointer_moved = pointer_pos.is_some() && pointer_pos != self.search_pointer_pos;
        let mut chosen = None;
        let mut keep = true;
        let area_resp = egui::Area::new(egui::Id::unique("studio-search"))
            .fade_in(false)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(top_pos)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let shadow = egui::Shadow {
                    offset: [0, 20],
                    blur: 60,
                    spread: 0,
                    color: egui::Color32::from_black_alpha(if c.dark { 180 } else { 80 }),
                };
                egui::Frame::new()
                    .fill(c.panel_bg)
                    .stroke(Stroke::new(1.0, c.border))
                    .corner_radius(12)
                    .shadow(shadow)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(card_w - 24.0);
                        let r = widgets::search_field(
                            ui,
                            &mut query,
                            "Buscar ferramenta (ex.: base64, acento)",
                        );
                        r.request_focus();
                        if query != prev_query {
                            self.search_index = 0;
                        }
                        let results = self.search_results(&query);
                        if !results.is_empty() {
                            self.search_index = self.search_index.min(results.len() - 1);
                        } else {
                            self.search_index = 0;
                        }
                        ui.add_space(8.0);
                        for (idx, spec) in results.iter().enumerate() {
                            let highlighted = idx == self.search_index;
                            let (row_rect, mut row_resp) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 34.0),
                                egui::Sense::click(),
                            );
                            row_resp = row_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                            let fill = if highlighted {
                                p.accent.gamma_multiply(0.16)
                            } else if row_resp.hovered() {
                                c.hover_bg
                            } else {
                                egui::Color32::TRANSPARENT
                            };
                            let stroke = if highlighted {
                                Stroke::new(1.0, p.accent.gamma_multiply(0.40))
                            } else {
                                Stroke::NONE
                            };
                            ui.painter().rect(
                                row_rect,
                                6.0,
                                fill,
                                stroke,
                                egui::StrokeKind::Inside,
                            );
                            if row_resp.has_focus() {
                                overlay::focus_ring(ui.painter(), row_rect, 6.0, p.accent_ink);
                            }

                            let cat_color = overlay::tint_for(
                                ring::category_color(Some(spec.category), p.accent),
                                p,
                            );
                            ui.painter().text(
                                egui::pos2(row_rect.left() + 14.0, row_rect.center().y),
                                egui::Align2::CENTER_CENTER,
                                spec.icon,
                                egui::FontId::proportional(13.0),
                                cat_color,
                            );
                            let mut row_ui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(egui::Rect::from_min_max(
                                        egui::pos2(row_rect.left() + 30.0, row_rect.top()),
                                        egui::pos2(row_rect.right() - 10.0, row_rect.bottom()),
                                    ))
                                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            );
                            row_ui.add(
                                egui::Label::new(RichText::new(spec.name).size(13.0).color(c.text))
                                    .truncate()
                                    .selectable(false),
                            );
                            row_ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(spec.category.label())
                                                .size(11.5)
                                                .color(c.muted),
                                        )
                                        .selectable(false),
                                    );
                                },
                            );
                            row_resp.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::Role::Button,
                                    true,
                                    highlighted,
                                    spec.name,
                                )
                            });
                            if pointer_moved && row_resp.hovered() {
                                self.search_index = idx;
                            }
                            if row_resp.clicked() {
                                chosen = Some(*spec);
                            }
                        }
                        if results.is_empty() {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!("Nada encontrado para “{query}”"))
                                    .size(13.0)
                                    .color(c.muted),
                            );
                            ui.add_space(6.0);
                        }
                        ui.add_space(6.0);
                        if overlay::ghost_button(ui, "Fechar", None, Some("Esc"), false).clicked() {
                            keep = false;
                        }
                    });
            });
        self.search_pointer_pos = pointer_pos;
        if let Some(spec) = chosen {
            self.apply_search_result(spec);
            keep = false;
        }
        if keep {
            self.search = Some(query);
        }
        Some(area_resp.response.rect)
    }

    fn remember_size(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.save_state();
        }
    }

    pub(crate) fn frame(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        window_style::set_current(&ctx, self.palette);
        if self.motion.time_scale <= 0.0 {
            // Inclui as barras de rolagem do egui no pedido de movimento reduzido.
            ctx.all_styles_mut(|style| style.animation_time = 0.0);
        }
        if ctx.input(|input| input.events.contains(&egui::Event::WindowFocused(true))) {
            self.reload_collections();
        }
        self.receive_ai();
        self.keys(&ctx);
        self.remember_size(&ctx);
        let p = self.palette;
        let c = overlay::colors(p);
        let screen = ctx.content_rect();
        let now = ctx.input(|i| i.time);
        let start = *self.opened_at.get_or_insert(now);
        let elapsed_ms = ((now - start).max(0.0) * 1000.0) as u64;
        let progress = overlay::open_progress(elapsed_ms, self.motion.time_scale <= 0.0);
        if progress < 1.0 {
            ctx.request_repaint();
        }
        egui::Area::new(egui::Id::unique("studio-veil"))
            .fade_in(false)
            .order(egui::Order::Background)
            .fixed_pos(screen.min)
            .interactable(false)
            .show(&ctx, |ui| {
                ui.set_min_size(screen.size());
                overlay::veil(ui, overlay::VEIL_ALPHA * progress);
            });
        let layout = ring::layout(screen);
        let scale = layout.scale;
        self.wheel_picker(&ctx, &layout, progress, now);

        // Captura antes da janela: um clique que abre a busca neste quadro não pode fechá-la.
        let search_was_open = self.search.is_some();

        let window = overlay::window_panel(&ctx, &layout, progress, |ui| {
            let mut top_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(layout.top.shrink2(egui::vec2(16.0 * scale, 2.0 * scale)))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            self.top_bar(&mut top_ui, scale);

            let mut input_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(layout.input)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            input_ui.set_clip_rect(input_ui.clip_rect().intersect(layout.input));
            self.entrada(&mut input_ui, scale);

            let mut flow_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(layout.flow)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            flow_ui.set_clip_rect(flow_ui.clip_rect().intersect(layout.flow));
            let steps_rects = self.chips(&mut flow_ui, scale);

            let mut result_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(layout.result)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            result_ui.set_clip_rect(result_ui.clip_rect().intersect(layout.result));
            self.resultado(&mut result_ui, scale);

            let mut picker_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(layout.picker)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            picker_ui.set_clip_rect(picker_ui.clip_rect().intersect(layout.picker));
            self.draw_picker(&mut picker_ui, &layout, now);

            let mut bottom_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(layout.bottom.shrink2(egui::vec2(16.0 * scale, 4.0 * scale)))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            self.bottom_bar(&mut bottom_ui);

            steps_rects
        });
        #[cfg(test)]
        {
            self.step_rects.clone_from(&window.inner);
        }

        let notice = self.notice.as_ref().map(|notice| {
            egui::Area::new(egui::Id::unique("studio-notice"))
                .fade_in(false)
                .pivot(egui::Align2::CENTER_BOTTOM)
                .fixed_pos(egui::pos2(
                    layout.window.center().x,
                    layout.bottom.top() - 8.0 * scale,
                ))
                .order(egui::Order::Foreground)
                .movable(false)
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(c.panel_bg)
                        .stroke(Stroke::new(1.0, c.border))
                        .corner_radius(255)
                        .inner_margin(egui::Margin::symmetric(12, 5))
                        .show(ui, |ui| {
                            ui.colored_label(c.muted, notice);
                        });
                })
        });
        let search_rect = self.search_popup(&ctx);
        // Janela única, aviso e popup protegem o clique sobre o véu.
        if let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) {
            let over_search = search_rect.is_some_and(|r| r.contains(pos));
            if search_was_open && !over_search && ctx.input(|i| i.pointer.primary_clicked()) {
                self.search = None;
                self.search_index = 0;
            }
            let protected = window.response.rect.contains(pos)
                || layout.window.contains(pos)
                || over_search
                || notice
                    .as_ref()
                    .is_some_and(|n| n.response.rect.contains(pos));
            if !protected
                && !search_was_open
                && !ctx.is_pointer_over_egui()
                && ctx.input(|i| i.pointer.primary_clicked())
            {
                self.close_window(&ctx);
            }
        }
    }
}

impl eframe::App for StudioApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
    }
}

/// Usada só se nenhuma ferramenta estiver registrada (build quebrado): devolve o texto.
static FALLBACK: ToolSpec = ToolSpec {
    id: "studio.none",
    category: Category::Text,
    also_in: &[],
    name: "Nenhuma ferramenta",
    icon: "–",
    description: "Nenhuma ferramenta disponível neste build.",
    keywords: &[],
    shape: ToolShape::Transform,
    options: &[],
    variants: &[],
    run: |_, input, _| Ok(ToolOutput::Text(input.to_owned())),
};

/// Paleta do tema geral do menu (o Estúdio veste cada tema) e o movimento dele.
fn palette(config_dir: Option<&PathBuf>) -> (WindowPalette, toolbox_core::theme::MotionSettings) {
    // O Estúdio veste o tema geral do menu (cores, borda, sombra); sem config legível, o
    // tema padrão do ToolBox.
    config_dir
        .and_then(|dir| {
            let path = dir.join("config.toml");
            let source = crate::storage::read_config(&path).ok()?;
            let config = toolbox_core::Config::from_toml_str(&source).ok()?;
            let catalog = crate::storage::catalog(&dir.join("themes")).ok()?.0;
            let theme = catalog.resolve_or_default(&config.theme).0;
            Some((
                window_style::from_theme(&theme),
                config.motion_settings(&theme),
            ))
        })
        .unwrap_or_else(|| {
            (
                window_style::from_theme(&toolbox_core::Theme::toolbox()),
                toolbox_core::theme::MotionSettings::default(),
            )
        })
}

/// Fontes da janela e, por trás delas, fontes do sistema para o texto da pessoa (acentos
/// raros, símbolos, matemática, alfabetos não latinos). As embutidas só cobrem o Latin-1.
fn studio_fonts() -> egui::FontDefinitions {
    let mut fonts = crate::window_fonts();
    let mut seen = Vec::new();
    for family in [
        "Noto Sans Mono",
        "Noto Sans",
        "Noto Sans Math",
        "Noto Sans Symbols 2",
        "DejaVu Sans",
    ] {
        let Ok(out) = std::process::Command::new("fc-match")
            .args(["-f", "%{file}", family])
            .output()
        else {
            break;
        };
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let usable = (path.ends_with(".ttf") || path.ends_with(".otf"))
            && !seen.contains(&path)
            && std::fs::metadata(&path).is_ok_and(|m| m.len() < 30 * 1024 * 1024);
        if !usable {
            continue;
        }
        if let Ok(bytes) = std::fs::read(&path) {
            let name = format!("sistema-{}", seen.len());
            fonts
                .font_data
                .insert(name.clone(), egui::FontData::from_owned(bytes).into());
            for list in fonts.families.values_mut() {
                list.push(name.clone());
            }
            seen.push(path);
        }
    }
    fonts
}

/// Ponto de entrada do binário `toolbox-studio`.
pub fn run_studio() -> Result<(), Box<dyn std::error::Error>> {
    let args = launch::parse_args(std::env::args_os().skip(1))?;
    let input = if args.stdin {
        launch::read_input(std::io::stdin().lock())
    } else {
        Input::default()
    };
    let config_dir = launch::config_dir().ok();
    let (cfg, warnings) = config_dir.as_ref().map_or_else(
        || (StudioConfig::default(), Vec::new()),
        |d| studio::config::load(d),
    );
    if !warnings.is_empty() {
        tracing::warn!(avisos = warnings.len(), "studio.toml com itens ignorados");
    }
    let state_dir = launch::state_dir().ok();
    let state = state_dir
        .as_ref()
        .map_or_else(StudioState::default, |d| studio::config::load_state(d));
    let (palette, motion) = palette(config_dir.as_ref());
    let mut app = StudioApp::new(input, &args, cfg, state, Box::new(DaemonCopier::from_env()));
    app.palette = palette;
    app.motion = motion;
    app.state_dir = state_dir;
    app.cfg_dir = config_dir.clone();
    // studio.toml ilegível ou com erro de sintaxe: a janela usa o padrão e não grava por cima.
    app.cfg_readonly = config_dir.as_ref().is_some_and(|d| {
        match std::fs::read_to_string(d.join(studio::config::STUDIO_FILE)) {
            Ok(src) => StudioConfig::parse(&src).is_err(),
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        }
    });
    if !warnings.is_empty() && app.notice.is_none() {
        app.notice = Some(format!(
            "{} item(ns) do studio.toml foram ignorados. Revise a página Estúdio nas configurações.",
            warnings.len()
        ));
    }
    eframe::run_native(
        "toolbox-studio",
        eframe::NativeOptions {
            event_loop_builder: Some(Box::new(|builder| {
                use winit::platform::wayland::EventLoopBuilderExtWayland;
                builder.with_wayland();
            })),
            viewport: crate::with_app_icon(
                egui::ViewportBuilder::default()
                    .with_title("ToolBox — Estúdio")
                    .with_app_id("toolbox-studio")
                    .with_fullscreen(true)
                    .with_transparent(true)
                    .with_decorations(false),
            ),
            ..Default::default()
        },
        Box::new(move |cc| {
            cc.egui_ctx.set_fonts(studio_fonts());
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Clone, Default)]
    struct FakeCopier(Rc<RefCell<Vec<String>>>);

    impl Copier for FakeCopier {
        fn copy(&self, text: &str) -> Result<(), CopyError> {
            self.0.borrow_mut().push(text.to_owned());
            Ok(())
        }
    }

    fn app(text: &str, args: LaunchArgs) -> StudioApp {
        StudioApp::new(
            Input {
                text: text.into(),
                notice: None,
            },
            &args,
            StudioConfig::default(),
            StudioState::default(),
            Box::new(FakeCopier::default()),
        )
    }

    fn tool_args(id: &str) -> LaunchArgs {
        LaunchArgs {
            stdin: true,
            open: StudioOpen::Last,
            tool: Some(id.into()),
        }
    }

    fn shortcut(
        a: &mut StudioApp,
        ctx: &egui::Context,
        key: egui::Key,
        modifiers: egui::Modifiers,
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(pointer(key_press(key, modifiers)), |_| a.keys(ctx));
        output.textures_delta.clear();
        output
    }

    fn key_press(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
        let event = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        let mut events = vec![event(true)];
        let symbol = key.symbol_or_name();
        if !modifiers.command && !modifiers.ctrl && (symbol.len() == 1) {
            let text = if modifiers.shift {
                symbol.to_owned()
            } else {
                symbol.to_ascii_lowercase()
            };
            events.push(egui::Event::Text(text));
        }
        events.push(event(false));
        events
    }

    #[test]
    fn old_toml_with_simple_mode_opens_orbit() {
        let source = "modo = \"simples\"\nfavorites = ['text.clean']\n";
        let (cfg, warnings) = StudioConfig::parse(source).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(cfg.favorites, [ToolRef("text.clean".into())]);

        let mut a = app_with("  abc  ", tool_args("text.clean"), cfg);
        assert!(a.notice.is_none());
        a.select(studio::tool("text.case").unwrap(), Some("upper"));
        assert_eq!(a.chain.steps().len(), 2);
        assert_eq!(a.chain.result(), "ABC");
    }

    #[test]
    fn no_mode_switch_in_bottom_bar() {
        let mut a = app("abc", tool_args("text.case"));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut out = ctx.run_ui(pointer(vec![]), |ui| a.bottom_bar(ui));
        out.textures_delta.clear();

        for label in ["Desfazer", "Diferenças", "Copiar"] {
            named_bounds(&out, label);
        }
        let tree = out.platform_output.accesskit_update.unwrap();
        for label in ["Simples", "Órbita"] {
            assert!(
                !tree
                    .nodes
                    .iter()
                    .any(|(_, node)| node.label() == Some(label)),
                "controle inesperado na barra inferior: {label}"
            );
        }
    }

    #[test]
    fn shortcuts_are_text_inside_input() {
        let mut a = app("abc", tool_args("text.case"));
        let ctx = egui::Context::default();
        ctx.memory_mut(|m| m.request_focus(egui::Id::unique("input")));
        let _ = shortcut(&mut a, &ctx, egui::Key::R, egui::Modifiers::NONE);
        assert_eq!(a.chain.steps().len(), 1);
    }

    #[test]
    fn typing_without_focus_never_resets() {
        let mut a = app("abc", tool_args("text.case"));
        let ctx = egui::Context::default();
        let steps = a.chain.steps().to_vec();
        for key in [
            egui::Key::R,
            egui::Key::E,
            egui::Key::M,
            egui::Key::O,
            egui::Key::V,
            egui::Key::E,
            egui::Key::R,
        ] {
            let _ = shortcut(&mut a, &ctx, key, egui::Modifiers::NONE);
            assert_eq!(a.chain.steps(), steps);
            assert!(a.search.is_none());
        }
    }

    #[test]
    fn shortcut_text_is_swallowed() {
        let mut a = app("abc", tool_args("text.case"));
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(
            pointer(key_press(egui::Key::D, egui::Modifiers::NONE)),
            |_| {
                a.keys(&ctx);
                assert!(ctx.input(|i| {
                    !i.events
                        .iter()
                        .any(|event| matches!(event, egui::Event::Text(_)))
                }));
            },
        );
        output.textures_delta.clear();
        assert!(a.show_diff);
        assert!(a.search.is_none());

        let _ = shortcut(&mut a, &ctx, egui::Key::Slash, egui::Modifiers::NONE);
        assert_eq!(a.search.as_deref(), Some(""));
    }

    #[test]
    fn undo_restores_after_reset_and_back_to() {
        let mut a = app("  abc  ", tool_args("text.clean"));
        a.select(studio::tool("text.case").unwrap(), Some("upper"));
        let steps = a.chain.steps().to_vec();
        let result = a.chain.result().to_owned();
        let ctx = egui::Context::default();

        let _ = shortcut(&mut a, &ctx, egui::Key::R, egui::Modifiers::COMMAND);
        assert!(a.chain.steps().is_empty());
        let _ = shortcut(&mut a, &ctx, egui::Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(a.chain.steps(), steps);
        assert_eq!(a.chain.result(), result);

        a.select_step(0);
        let _ = shortcut(&mut a, &ctx, egui::Key::B, egui::Modifiers::COMMAND);
        assert_eq!(a.chain.steps(), &steps[..1]);
        a.undo();
        assert_eq!(a.chain.steps(), steps);
        assert_eq!(a.chain.result(), result);

        a.select_step(0);
        let _ = shortcut(&mut a, &ctx, egui::Key::Delete, egui::Modifiers::NONE);
        assert_eq!(a.chain.steps(), &steps[1..]);
        a.undo();
        assert_eq!(a.chain.steps(), steps);
        assert_eq!(a.chain.result(), result);
        a.undo();
        assert_eq!(a.chain.steps(), &steps[..1]);
    }

    #[test]
    fn copy_event_copies_result_only_without_focus() {
        let mut a = app("abc", tool_args("text.case"));
        let fake = FakeCopier::default();
        a.copier = Box::new(fake.clone());
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(pointer(vec![egui::Event::Copy]), |_| a.keys(&ctx));
        output.textures_delta.clear();
        assert_eq!(*fake.0.borrow(), vec![a.chain.result().to_owned()]);
        ctx.memory_mut(|m| m.request_focus(egui::Id::unique("input")));
        let mut output = ctx.run_ui(pointer(vec![egui::Event::Copy]), |_| a.keys(&ctx));
        output.textures_delta.clear();
        assert_eq!(fake.0.borrow().len(), 1);
    }

    #[test]
    fn ctrl_enter_copies_and_closes() {
        let mut a = app("abc", LaunchArgs::default());
        let fake = FakeCopier::default();
        a.copier = Box::new(fake.clone());
        let ctx = egui::Context::default();
        let out = shortcut(&mut a, &ctx, egui::Key::Enter, egui::Modifiers::COMMAND);
        assert_eq!(fake.0.borrow().len(), 1);
        assert!(
            out.viewport_output
                .values()
                .any(|v| v.commands.contains(&egui::ViewportCommand::Close))
        );
    }

    fn draw_result_view(a: &mut StudioApp, ctx: &egui::Context) -> egui::FullOutput {
        let mut out = ctx.run_ui(pointer(vec![]), |ui| a.result_view(ui, 250.0));
        out.textures_delta.clear();
        out
    }

    fn has_painted_text(out: &egui::FullOutput, text: &str) -> bool {
        out.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Text(shape) if shape.galley.job.text == text)
        })
    }

    #[test]
    fn diff_compares_input_against_result() {
        let mut a = app("maçã", tool_args("text.unaccent"));
        a.use_second = true;
        a.second_buf = "pera".into();
        a.set_second();
        a.select(studio::tool("text.compare").unwrap(), None);
        let ctx = egui::Context::default();

        assert_eq!(a.input_buf, "maçã");
        assert_eq!(a.result_buf, "maca");
        let tool_view = draw_result_view(&mut a, &ctx);
        assert!(has_painted_text(&tool_view, "+ pera"));

        a.show_diff = true;
        let out = draw_result_view(&mut a, &ctx);
        assert!(
            has_painted_text(&out, "maçãmaca"),
            "Ver diferenças deve desenhar a Entrada e o Resultado; a vista da ferramenta ainda aparece: {}",
            has_painted_text(&out, "+ pera")
        );

        assert!(has_painted_text(&out, "1 trecho mudou"));

        a.show_diff = false;
        assert!(has_painted_text(&draw_result_view(&mut a, &ctx), "+ pera"));
    }

    #[test]
    fn diff_cache_invalidates_on_new_step() {
        let mut a = app("maçã + fruta", tool_args("text.unaccent"));
        a.show_diff = true;
        let ctx = egui::Context::default();
        let before = draw_result_view(&mut a, &ctx);
        assert!(has_painted_text(&before, "maçãmaca + fruta"));

        a.select(studio::tool("text.case").unwrap(), Some("upper"));
        let after = draw_result_view(&mut a, &ctx);
        assert!(has_painted_text(&after, "maçãMACA + frutaFRUTA"));
        assert!(has_painted_text(&after, "2 trechos mudaram"));
        assert!(!has_painted_text(&after, "maçãmaca + fruta"));
    }

    #[test]
    fn diff_updates_when_input_is_waiting_for_apply() {
        let mut a = app("maçã", tool_args("text.unaccent"));
        a.show_diff = true;
        let ctx = egui::Context::default();
        assert!(has_painted_text(
            &draw_result_view(&mut a, &ctx),
            "maçãmaca"
        ));

        a.cfg.behavior.live_limit = 4;
        a.input_buf = "banana".into();
        a.edit_input();
        assert!(a.pending_texts);
        assert_eq!(a.chain.original(), "maçã");
        assert_eq!(a.result_buf, "maca");

        let out = draw_result_view(&mut a, &ctx);
        assert!(
            has_painted_text(&out, "bananamaca"),
            "a vista ainda desenha a Entrada anterior: {}",
            has_painted_text(&out, "maçãmaca")
        );
    }

    #[test]
    fn identical_texts_say_no_differences() {
        let mut a = app("texto igual", tool_args("text.unaccent"));
        a.show_diff = true;
        let ctx = egui::Context::default();
        let out = draw_result_view(&mut a, &ctx);
        assert!(has_painted_text(&out, "Nenhuma diferença."));
    }

    #[test]
    fn d_toggles_diff() {
        let mut a = app("abc", LaunchArgs::default());
        let old = a.show_diff;
        let _ = shortcut(
            &mut a,
            &egui::Context::default(),
            egui::Key::D,
            egui::Modifiers::NONE,
        );
        assert_ne!(a.show_diff, old);
    }

    #[test]
    fn del_removes_selected_step() {
        let mut a = app("abc", tool_args("text.case"));
        a.select_step(0);
        let _ = shortcut(
            &mut a,
            &egui::Context::default(),
            egui::Key::Delete,
            egui::Modifiers::NONE,
        );
        assert!(a.chain.steps().is_empty());
    }

    #[test]
    fn b_goes_back_to_selected_step() {
        let mut a = app("abc", tool_args("text.case"));
        a.select(studio::tool("text.clean").unwrap(), None);
        a.select_step(0);
        let _ = shortcut(
            &mut a,
            &egui::Context::default(),
            egui::Key::B,
            egui::Modifiers::COMMAND,
        );
        assert_eq!(a.chain.steps().len(), 1);
    }

    #[test]
    fn recipe_open_applies_all_steps() {
        let cfg = StudioConfig {
            recipes: vec![studio::Recipe {
                name: "Dois".into(),
                steps: vec![
                    Step::Tool {
                        id: "text.clean".into(),
                        values: OptionValues::new(),
                    },
                    Step::Tool {
                        id: "text.case".into(),
                        values: OptionValues::new(),
                    },
                ],
            }],
            ..StudioConfig::default()
        };
        let args = LaunchArgs {
            open: StudioOpen::Recipe {
                name: "Dois".into(),
            },
            ..LaunchArgs::default()
        };
        let a = StudioApp::new(
            Input {
                text: "abc".into(),
                notice: None,
            },
            &args,
            cfg,
            StudioState::default(),
            Box::new(FakeCopier::default()),
        );
        assert_eq!(a.chain.steps().len(), 2);
    }

    #[test]
    fn slash_focuses_search() {
        let mut a = app("abc", LaunchArgs::default());
        let ctx = egui::Context::default();
        let _ = shortcut(&mut a, &ctx, egui::Key::Slash, egui::Modifiers::NONE);
        assert_eq!(a.search.as_deref(), Some(""));
        frames(&mut a, &ctx, vec![pointer(vec![])]);
        assert!(ctx.memory(|m| m.focused().is_some()));
    }

    use std::sync::{Mutex, atomic::AtomicBool, mpsc};
    use std::thread::{self, ThreadId};
    use std::time::{Duration, Instant};
    use toolbox_core::rewrite::{ProviderError, RewriteOutput, RewriteProvider, RewriteRequest};

    struct FakeAi {
        calls: mpsc::Sender<(ThreadId, String, String)>,
        responses: Mutex<mpsc::Receiver<Result<RewriteOutput, ProviderError>>>,
    }

    impl RewriteProvider for FakeAi {
        fn id(&self) -> &str {
            "chatgpt"
        }

        fn is_local(&self) -> bool {
            false
        }

        fn rewrite(
            &self,
            req: &RewriteRequest<'_>,
            _: Instant,
            _: &AtomicBool,
        ) -> Result<RewriteOutput, ProviderError> {
            self.calls
                .send((
                    thread::current().id(),
                    req.text.into(),
                    req.mode.instruction.clone(),
                ))
                .unwrap();
            self.responses
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
        }
    }

    struct AiHarness {
        app: StudioApp,
        ctx: egui::Context,
        calls: mpsc::Receiver<(ThreadId, String, String)>,
        responses: mpsc::Sender<Result<RewriteOutput, ProviderError>>,
    }

    fn ai_values(instruction: &str) -> OptionValues {
        OptionValues::from([(
            "instrucao".into(),
            studio::OptionValue::Text(instruction.into()),
        )])
    }

    impl AiHarness {
        fn new(mut app: StudioApp) -> Self {
            let (calls_tx, calls) = mpsc::channel();
            let (responses, responses_rx) = mpsc::channel();
            app.ai_provider = Some(Arc::new(FakeAi {
                calls: calls_tx,
                responses: Mutex::new(responses_rx),
            }));
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            Self {
                app,
                ctx,
                calls,
                responses,
            }
        }

        fn single() -> Self {
            let cfg = StudioConfig {
                defaults: [("ai.ask".into(), ai_values("Resuma o texto."))].into(),
                ..StudioConfig::default()
            };
            Self::new(app_with("Texto de entrada", tool_args("ai.ask"), cfg))
        }

        fn recipe() -> Self {
            let cfg = StudioConfig {
                recipes: vec![studio::Recipe {
                    name: "Fluxo com IA".into(),
                    steps: vec![
                        Step::Tool {
                            id: "ai.ask".into(),
                            values: ai_values("Resuma o texto."),
                        },
                        Step::Tool {
                            id: "text.case".into(),
                            values: studio::tool("text.case")
                                .unwrap()
                                .values_for_variant("upper")
                                .unwrap(),
                        },
                    ],
                }],
                ..StudioConfig::default()
            };
            Self::new(app_with(
                "Texto de entrada",
                open(StudioOpen::Recipe {
                    name: "Fluxo com IA".into(),
                }),
                cfg,
            ))
        }

        fn draw(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440.0, 900.0),
                )),
                time: Some(1.0),
                events,
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(raw, |ui| self.app.frame(ui));
            output.textures_delta.clear();
            output
        }

        fn frame(&mut self) -> egui::FullOutput {
            self.draw(vec![])
        }

        fn click(&mut self, label: &str) {
            self.app.motion.time_scale = 0.0;
            self.frame();
            let pos = named_bounds(&self.frame(), label).center();
            self.draw(vec![egui::Event::PointerMoved(pos)]);
            self.draw(vec![press(pos, true)]);
            self.draw(vec![press(pos, false)]);
            self.draw(vec![egui::Event::PointerGone]);
        }

        fn finish(&mut self, result: Result<&str, ProviderError>) -> egui::FullOutput {
            for _ in 0..3 {
                self.frame();
            }
            let (wake, woke) = mpsc::channel();
            self.ctx.set_request_repaint_callback(move |_| {
                let _ = wake.send(());
            });
            self.responses
                .send(result.map(|text| RewriteOutput {
                    text: text.into(),
                    model: "falso".into(),
                }))
                .unwrap();
            woke.recv_timeout(Duration::from_secs(3))
                .expect("a thread deve acordar a janela");
            self.frame()
        }
    }

    #[test]
    fn ai_step_never_runs_live() {
        let mut h = AiHarness::single();
        let spec = studio::tool("ai.ask").expect("ferramenta registrada");
        assert_eq!(spec.category, Category::Text);
        assert!(spec.is_manual());
        assert_eq!(
            studio::run_tool(
                spec,
                &studio::ToolCtx::system("abc"),
                "abc",
                &ai_values("Resuma.")
            ),
            Err(studio::ToolError::ManualOnly),
        );
        h.app.select(spec, None);
        h.app.input_buf = "Entrada editada".into();
        h.app.edit_input();
        h.app.values = ai_values("Reformule.");
        h.app.values_changed();
        h.app.cached_preview(&ToolRef("ai.ask".into()));
        assert!(h.calls.try_recv().is_err());
        assert_eq!(h.app.chain.original(), "Entrada editada");
        assert_eq!(h.app.chain.result(), "Entrada editada");
    }

    #[test]
    fn ai_step_runs_on_button_in_thread() {
        let mut h = AiHarness::single();
        h.click("Rodar");
        let (worker, input, instruction) = h.calls.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_ne!(worker, thread::current().id());
        assert_eq!(
            (input.as_str(), instruction.as_str()),
            ("Texto de entrada", "Resuma o texto.")
        );
        named_bounds(&h.frame(), "Cancelar");
        h.finish(Ok("Resumo"));
        assert_eq!(h.app.chain.result(), "Resumo");
        h.frame();
        assert_eq!(
            h.frame().viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            Duration::MAX,
        );
    }

    #[test]
    fn ai_error_is_short_and_keeps_input() {
        let mut h = AiHarness::single();
        for (error, expected) in [
            (ProviderError::Auth, "Entre com o ChatGPT nas configurações"),
            (ProviderError::Network, "Sem rede ou ChatGPT fora do ar."),
        ] {
            h.click("Rodar");
            h.calls.recv_timeout(Duration::from_secs(3)).unwrap();
            h.finish(Err(error));
            let error = h
                .app
                .chain
                .state(0)
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .message();
            assert_eq!(error, expected);
            assert_eq!(h.app.chain.original(), "Texto de entrada");
            assert_eq!(h.app.chain.result(), "Texto de entrada");
        }
    }

    #[test]
    fn ai_cancel_ignores_late_result_and_keeps_step_available() {
        let mut h = AiHarness::recipe();
        h.click("Rodar");
        h.calls.recv_timeout(Duration::from_secs(3)).unwrap();
        h.click("Cancelar");
        assert!(h.app.ai_job.as_ref().unwrap().cancelled());
        h.finish(Ok("Resposta atrasada"));
        assert_eq!(h.app.chain.result(), "Texto de entrada");
        assert_eq!(h.app.chain.first_waiting(), Some(0));
        assert!(h.app.chain.state(1).unwrap().output.is_none());
        h.click("Rodar");
        h.calls.recv_timeout(Duration::from_secs(3)).unwrap();
        h.finish(Ok("Resposta nova"));
        assert_eq!(h.app.chain.result(), "RESPOSTA NOVA");
    }

    #[test]
    fn ai_run_button_is_visible_with_a_long_instruction() {
        let mut h = AiHarness::single();
        h.app.motion.time_scale = 0.0;
        h.app.values = ai_values(&"á".repeat(500));
        h.app.values_changed();
        h.frame();

        let bounds = named_bounds(&h.frame(), "Rodar");
        let visible = ring::layout(h.ctx.content_rect()).flow;
        assert!(
            visible.contains_rect(bounds),
            "Rodar ocupa {bounds:?} fora da área visível {visible:?}"
        );
        h.click("Rodar");
        let (_, _, sent) = h.calls.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(sent.chars().count(), 500);
        h.finish(Ok("Resumo"));
    }

    #[test]
    fn ai_step_rejects_overlong_unicode_instruction_before_sending() {
        let mut h = AiHarness::single();
        h.app.motion.time_scale = 0.0;
        // Uma instrução programática pode exceder o limite do campo de edição.
        h.app.values = ai_values(&"á".repeat(501));
        h.app.values_changed();
        h.app.start_ai(&h.ctx);
        assert!(h.calls.try_recv().is_err());
        let error = h.app.chain.state(0).unwrap().error.as_ref().unwrap();
        assert!(error.message().contains("500 caracteres"));
        h.app.values = ai_values(&"á".repeat(500));
        h.app.values_changed();
        h.app.start_ai(&h.ctx);
        let (_, _, sent) = h.calls.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(sent.chars().count(), 500);
        h.finish(Ok("Resumo"));
    }

    #[test]
    fn ai_step_in_recipe_waits_for_run() {
        let mut h = AiHarness::recipe();
        h.frame();
        assert_eq!(h.app.chain.steps().len(), 2);
        assert_eq!(h.app.chain.result(), "Texto de entrada");
        assert!(h.app.chain.state(1).unwrap().output.is_none());
        assert!(h.calls.try_recv().is_err());
        h.click("Rodar");
        h.calls.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(h.app.chain.state(1).unwrap().output.is_none());
        h.finish(Ok("resumo"));
        assert_eq!(h.app.chain.result(), "RESUMO");
    }

    #[test]
    fn opens_with_requested_tool_applied() {
        let a = app("  b\na\n\nb\n", tool_args("text.clean"));
        assert_eq!(a.current.id, "text.clean");
        assert_eq!(a.chip_labels(), vec!["Limpar texto"]);
        assert_ne!(a.chain.result(), a.chain.original());
        assert_eq!(a.input_buf, "  b\na\n\nb\n");
    }

    #[test]
    fn selecting_tools_accumulates_and_undo_goes_back() {
        let mut a = app("banana\nMaçã\n", tool_args("text.sort"));
        let after_sort = a.chain.result().to_owned();
        let case = studio::tool("text.case").unwrap();
        a.select(case, Some("upper"));
        assert_eq!(a.chip_labels().len(), 2);
        assert_eq!(a.chain.result(), after_sort.to_uppercase());
        a.undo();
        assert_eq!(a.chain.result(), after_sort);
        a.reset();
        assert_eq!(a.chain.result(), "banana\nMaçã\n");
    }

    #[test]
    fn manual_edit_becomes_a_step() {
        let mut a = app("abc", tool_args("text.case"));
        a.result_buf = "editado".into();
        a.edit_result();
        assert_eq!(
            a.chip_labels().last().map(String::as_str),
            Some("Edição manual")
        );
        assert_eq!(a.chain.result(), "editado");
    }

    #[test]
    fn generate_waits_for_the_button() {
        let mut a = app("", LaunchArgs::default());
        let uuid = studio::tool("dev.uuid").or_else(|| studio::tool("text.lorem"));
        let Some(spec) = uuid else {
            return; // as ferramentas de gerar chegam nas Tasks 5 e 7
        };
        a.select(spec, None);
        assert!(a.chain.steps().is_empty());
        a.generate();
        assert_eq!(a.chain.steps().len(), 1);
        assert!(!a.chain.result().is_empty());
    }

    #[test]
    fn big_input_waits_for_apply() {
        let mut a = app("x\n", LaunchArgs::default());
        a.cfg.behavior.live_limit = 1;
        a.reset();
        let case = studio::tool("text.case").unwrap();
        a.select(case, None);
        assert!(a.pending_apply);
        assert!(a.chain.steps().is_empty());
        a.apply();
        assert!(!a.pending_apply);
        assert_eq!(a.chain.steps().len(), 1);
    }

    #[test]
    fn copy_uses_the_copier() {
        let fake = FakeCopier::default();
        let mut a = StudioApp::new(
            Input {
                text: "oi".into(),
                notice: None,
            },
            &tool_args("text.case"),
            StudioConfig::default(),
            StudioState::default(),
            Box::new(fake.clone()),
        );
        let ctx = egui::Context::default();
        assert!(a.copy(&ctx, true));
        assert_eq!(fake.0.borrow().len(), 1);
    }

    #[test]
    fn missing_tool_opens_with_notice() {
        let a = app("abc", tool_args("x.nao_existe"));
        assert!(a.notice.is_some());
        assert!(a.chain.steps().len() <= 1);
    }

    #[test]
    fn window_state_saved_without_text() {
        let mut a = app("segredo", tool_args("text.clean"));
        let dir = std::env::temp_dir().join(format!("studio-state-{}", std::process::id()));
        a.state_dir = Some(dir.clone());
        a.state.width = 900.0;
        a.save_state();
        let saved = std::fs::read_to_string(dir.join(studio::config::STATE_FILE)).unwrap();
        assert!(!saved.contains("segredo"));
        assert!(saved.contains("900"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn pointer(events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            events,
            ..Default::default()
        }
    }

    fn press(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn frames(a: &mut StudioApp, ctx: &egui::Context, input: Vec<egui::RawInput>) {
        for raw in input {
            let mut output = ctx.run_ui(raw, |ui| a.frame(ui));
            output.textures_delta.clear();
        }
    }

    fn wheel_event(modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            delta: egui::vec2(0.0, -1.0),
            modifiers,
        }
    }

    fn spin_frame(
        a: &mut StudioApp,
        ctx: &egui::Context,
        time: f64,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let mut raw = pointer(events);
        raw.time = Some(time);
        let mut output = ctx.run_ui(raw, |ui| a.frame(ui));
        output.textures_delta.clear();
        output
    }

    fn spinning_app() -> (StudioApp, egui::Context) {
        let mut a = app("abc", LaunchArgs::default());
        a.opened_at = Some(0.0);
        (a, egui::Context::default())
    }

    #[test]
    fn wheel_moves_tool_focus() {
        let (mut a, ctx) = spinning_app();
        let initial = a.picker.tool[a.picker.cat];
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(
            &mut a,
            &ctx,
            1.1,
            vec![
                egui::Event::PointerMoved(egui::pos2(10.0, 10.0)),
                wheel_event(egui::Modifiers::NONE),
            ],
        );
        assert_eq!(a.picker.tool[a.picker.cat], initial + 1);
        assert_eq!(
            out.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            std::time::Duration::ZERO
        );

        let center = a.preview_rect.unwrap().center();
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.2,
            vec![
                egui::Event::PointerMoved(center),
                wheel_event(egui::Modifiers::NONE),
            ],
        );
        assert_eq!(a.picker.tool[a.picker.cat], initial + 2);
    }

    #[test]
    fn touchpad_small_deltas_accumulate() {
        let (mut a, ctx) = spinning_app();
        let cat = a.picker.cat;
        let initial = a.picker.tool[cat];
        let point = |delta| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            delta: egui::vec2(0.0, delta),
            modifiers: egui::Modifiers::NONE,
        };
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.0,
            vec![egui::Event::PointerMoved(egui::pos2(10.0, 10.0))],
        );
        for event in 1..=10 {
            let _ = spin_frame(
                &mut a,
                &ctx,
                1.0 + f64::from(event) / 100.0,
                vec![point(-8.0)],
            );
            assert_eq!(a.picker.tool[cat], initial + usize::from(event >= 7));
        }
        let _ = spin_frame(&mut a, &ctx, 1.2, vec![wheel_event(egui::Modifiers::NONE)]);
        assert_eq!(a.picker.tool[cat], initial + 2);
        let _ = spin_frame(&mut a, &ctx, 1.3, vec![point(-20.0)]);
        assert_eq!(a.picker.tool[cat], initial + 3);
        let page = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Page,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            delta: egui::vec2(0.0, 2.0),
            modifiers: egui::Modifiers::NONE,
        };
        let _ = spin_frame(&mut a, &ctx, 1.4, vec![page]);
        assert_eq!(a.picker.tool[cat], initial + 1);
    }

    #[test]
    fn shift_wheel_and_arrows_change_category() {
        let (mut a, ctx) = spinning_app();
        let original = a.picker.cat;
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.0,
            vec![
                egui::Event::PointerMoved(egui::pos2(10.0, 10.0)),
                wheel_event(egui::Modifiers::SHIFT),
            ],
        );
        assert_eq!(a.picker.cats[a.picker.cat], Tab::Category(Category::Dev));
        let _ = shortcut(&mut a, &ctx, egui::Key::ArrowLeft, egui::Modifiers::NONE);
        assert_eq!(a.picker.cat, original);
        let _ = shortcut(&mut a, &ctx, egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_eq!(a.picker.tool[original], 1);
        let _ = shortcut(&mut a, &ctx, egui::Key::ArrowRight, egui::Modifiers::NONE);
        assert_eq!(a.picker.cats[a.picker.cat], Tab::Category(Category::Dev));
        assert_eq!(a.picker.tool[a.picker.cat], 0);
    }

    #[test]
    fn arrows_ignored_inside_input() {
        let (mut a, ctx) = spinning_app();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let _ = spin_frame(&mut a, &ctx, 1.1, vec![]);
        let input = ring::layout(ctx.content_rect()).input;
        click_at(&mut a, &ctx, input.left_top() + egui::vec2(45.0, 85.0));
        assert!(ctx.memory(|m| m.focused().is_some()));
        let cat = a.picker.cat;
        let tool = a.picker.tool[cat];
        let steps = a.chain.steps().len();
        for key in [
            egui::Key::ArrowRight,
            egui::Key::ArrowDown,
            egui::Key::Enter,
        ] {
            frames(
                &mut a,
                &ctx,
                vec![pointer(key_press(key, egui::Modifiers::NONE))],
            );
        }
        assert_eq!(a.picker.cat, cat);
        assert_eq!(a.picker.tool[cat], tool);
        assert_eq!(a.chain.steps().len(), steps);
    }

    #[test]
    fn enter_applies_focused_tool() {
        let (mut a, ctx) = spinning_app();
        let _ = shortcut(&mut a, &ctx, egui::Key::ArrowDown, egui::Modifiers::NONE);
        let reference = a.picker.focused(&a.cfg).unwrap();
        let initial = a.chain.steps().len();
        let _ = shortcut(&mut a, &ctx, egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(a.chain.steps().len(), initial + 1);
        assert!(
            matches!(a.chain.steps().last(), Some(Step::Tool { id, .. }) if id == reference.tool_id())
        );

        let _ = shortcut(&mut a, &ctx, egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(
            a.chain.steps().len(),
            initial + 2,
            "cada Enter encaixa um passo"
        );
    }

    #[test]
    fn empty_category_ignores_enter() {
        let (mut a, ctx) = spinning_app();
        let _ = shortcut(&mut a, &ctx, egui::Key::ArrowLeft, egui::Modifiers::NONE);
        assert_eq!(a.picker.cats[a.picker.cat], Tab::Favorites);
        let initial = a.chain.steps().len();
        let _ = shortcut(&mut a, &ctx, egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(a.chain.steps().len(), initial);
        ctx.enable_accesskit();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.5, vec![]);
        named_bounds(&out, "Nada aqui");
    }

    #[test]
    fn nothing_visible_shows_empty_and_search_still_works() {
        let mut a = app("b\na", LaunchArgs::default());
        a.cfg.hidden_categories = Category::LEVA1.to_vec();
        a.sync_picker_sets();
        assert_eq!(a.picker.cats, [Tab::Favorites]);
        assert_eq!(a.picker.cat, 0);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        frames(&mut a, &ctx, vec![pointer(vec![])]);
        let out = spin_frame(&mut a, &ctx, 1.0, vec![]);
        named_bounds(&out, "Nada aqui");
        assert!(!a.search_results("ordenar").is_empty());
    }

    #[test]
    fn hidden_category_tools_still_found_by_search() {
        let mut a = app("b\na", LaunchArgs::default());
        a.cfg.hidden_categories = vec![Category::Text];
        a.sync_picker_sets();
        assert!(!a.picker.cats.contains(&Tab::Category(Category::Text)));
        assert!(
            a.search_results("ordenar")
                .iter()
                .any(|t| t.id == "text.sort")
        );
    }

    #[test]
    fn window_picks_up_hidden_categories_on_focus() {
        let dir =
            std::env::temp_dir().join(format!("toolbox-studio-hidden-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = app("", LaunchArgs::default());
        a.cfg_dir = Some(dir.clone());
        std::fs::write(
            dir.join(studio::config::STUDIO_FILE),
            "hidden_categories = ['dev']\n",
        )
        .unwrap();
        a.reload_collections();
        assert!(!a.picker.cats.contains(&Tab::Category(Category::Dev)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn picking_recipe_applies_all_steps() {
        let mut a = app("  b  \n  a  ", LaunchArgs::default());
        a.cfg.recipes = vec![studio::Recipe {
            name: "Dois".into(),
            steps: ["text.clean", "text.sort"]
                .map(|id| Step::Tool {
                    id: id.into(),
                    values: studio::tool(id).unwrap().default_values(),
                })
                .to_vec(),
        }];
        a.sync_picker_sets();
        a.chain.reset();
        a.picker.cat = a.picker.cats.len() - 1;
        assert_eq!(a.picker.cats[a.picker.cat], Tab::Recipes);
        // O cartão em foco se desenha com o nome da receita e a prévia da receita inteira.
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        frames(&mut a, &ctx, vec![pointer(vec![])]);
        let out = spin_frame(&mut a, &ctx, 1.0, vec![]);
        named_bounds(&out, "Dois");
        assert!(matches!(
            &a.preview_cache,
            Some((_, _, picker::Preview::Text { after, .. })) if after == "a\nb"
        ));
        a.apply_focused_tool();
        assert_eq!(a.chain.steps().len(), 2);
        assert_eq!(a.result_buf, "a\nb");
        assert_eq!(a.current.id, "text.sort");
        assert_eq!(a.selected_step, Some(1));
    }

    #[test]
    fn recipe_saved_in_window_appears_without_reopening() {
        let mut a = app("b\na", tool_args("text.sort"));
        assert!(!a.picker.cats.contains(&Tab::Recipes));
        assert!(a.save_recipe("Ordenar"));
        assert!(a.picker.cats.contains(&Tab::Recipes));
    }

    #[test]
    fn window_picks_up_new_recipe_on_focus() {
        let dir =
            std::env::temp_dir().join(format!("toolbox-studio-recipes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = app("", LaunchArgs::default());
        a.cfg_dir = Some(dir.clone());
        std::fs::write(
            dir.join(studio::config::STUDIO_FILE),
            "[[recipes]]\nname = 'Nova'\nsteps = [{ Tool = { id = 'text.clean', values = {} } }]\n",
        )
        .unwrap();
        a.reload_collections();
        assert!(a.picker.cats.contains(&Tab::Recipes));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn click_on_row_focuses_and_click_on_preview_applies() {
        let (mut a, ctx) = spinning_app();
        a.motion.time_scale = 0.0;
        frames(&mut a, &ctx, vec![pointer(vec![]), pointer(vec![])]);
        let initial = a.chain.steps().len();
        let (expected, row) = a.picker_rects.first().unwrap().clone();
        let out = click_at(&mut a, &ctx, row.center());
        assert!(
            !out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::Close)
        );
        assert_eq!(a.picker.focused(&a.cfg), Some(expected.clone()));
        assert_eq!(a.chain.steps().len(), initial);

        frames(&mut a, &ctx, vec![pointer(vec![])]);
        let center = a.preview_rect.unwrap().center();
        click_at(&mut a, &ctx, center);
        assert_eq!(a.chain.steps().len(), initial + 1);
        assert!(
            matches!(a.chain.steps().last(), Some(Step::Tool { id, .. }) if id == expected.tool_id())
        );
    }

    #[test]
    fn click_during_spin_does_nothing_wrong() {
        let (mut a, ctx) = spinning_app();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.1,
            key_press(egui::Key::ArrowDown, egui::Modifiers::NONE),
        );
        let focused = a.picker.focused(&a.cfg).unwrap();
        let initial = a.chain.steps().len();
        for (time, pos) in [
            (1.11, a.preview_rect.unwrap().center()),
            (1.14, a.picker_rects.first().unwrap().1.center()),
        ] {
            let _ = spin_frame(
                &mut a,
                &ctx,
                time,
                vec![egui::Event::PointerMoved(pos), press(pos, true)],
            );
            let _ = spin_frame(&mut a, &ctx, time + 0.01, vec![press(pos, false)]);
            assert!(a.picker_spin.is_some());
            assert_eq!(a.chain.steps().len(), initial);
            assert_eq!(a.picker.focused(&a.cfg), Some(focused.clone()));
        }
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.17,
            key_press(egui::Key::Enter, egui::Modifiers::NONE),
        );
        assert_eq!(a.chain.steps().len(), initial + 1);
        assert!(
            matches!(a.chain.steps().last(), Some(Step::Tool { id, .. }) if id == focused.tool_id())
        );
    }

    #[test]
    fn preview_recomputed_only_on_change() {
        let (mut a, ctx) = spinning_app();
        a.motion.time_scale = 0.0;
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let _ = spin_frame(&mut a, &ctx, 1.1, vec![]);
        assert_eq!(a.preview_runs, 1);
        a.input_buf = "mudou a entrada".into();
        a.edit_input();
        let _ = spin_frame(&mut a, &ctx, 1.2, vec![]);
        assert_eq!(a.preview_runs, 2);
        let _ = shortcut(&mut a, &ctx, egui::Key::ArrowDown, egui::Modifiers::NONE);
        let _ = spin_frame(&mut a, &ctx, 1.3, vec![]);
        assert_eq!(a.preview_runs, 3);
    }

    #[test]
    fn preview_uses_variant_and_user_defaults() {
        let case = studio::tool("text.case").unwrap();
        for (favorite, expected) in [("text.case#camel", "meuTexto"), ("text.case", "meu_texto")] {
            let cfg = StudioConfig {
                favorites: vec![ToolRef(favorite.into())],
                defaults: [(case.id.into(), case.values_for_variant("snake").unwrap())].into(),
                ..StudioConfig::default()
            };
            let mut a = app_with("Meu texto", tool_args("text.clean"), cfg);
            let reference = a.picker.focused(&a.cfg).unwrap();
            assert_eq!(reference.0, favorite);
            let preview = a.cached_preview(&reference).unwrap();
            let picker::Preview::Text { after, .. } = preview else {
                panic!("a Caixa deveria produzir uma prévia de texto");
            };
            let after = after.clone();
            a.apply_focused_tool();
            assert_eq!(a.chain.result(), expected);
            assert_eq!(after, a.chain.result(), "prévia de {favorite}");
        }
    }

    #[test]
    fn big_picker_preview_waits_for_explicit_apply() {
        let (mut a, ctx) = spinning_app();
        a.cfg.behavior.live_limit = 3;
        a.input_buf = "texto acima do limite".into();
        a.edit_input();
        ctx.enable_accesskit();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.1, vec![]);
        named_bounds(&out, "Texto grande: a prévia aparece ao encaixar");
        assert!(matches!(
            a.preview_cache,
            Some((_, _, picker::Preview::Big))
        ));
        assert_eq!(a.chain.original(), "abc");
        let initial = a.chain.steps().len();

        let _ = spin_frame(
            &mut a,
            &ctx,
            1.2,
            key_press(egui::Key::Enter, egui::Modifiers::NONE),
        );
        assert_eq!(a.chain.original(), a.input_buf);
        assert_eq!(a.chain.steps().len(), initial + 1);
    }

    #[test]
    fn picker_preview_error_does_not_block_apply() {
        let mut a = app_with(
            "{",
            tool_args("text.clean"),
            StudioConfig {
                favorites: vec![ToolRef("dev.json".into())],
                ..StudioConfig::default()
            },
        );
        let ctx = egui::Context::default();
        a.opened_at = Some(0.0);
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        assert!(matches!(
            a.preview_cache,
            Some((_, _, picker::Preview::Error(_)))
        ));
        let next_index = a.chain.steps().len();

        let _ = spin_frame(
            &mut a,
            &ctx,
            1.1,
            key_press(egui::Key::Enter, egui::Modifiers::NONE),
        );
        assert!(
            matches!(a.chain.steps().get(next_index), Some(Step::Tool { id, .. }) if id == "dev.json")
        );
        assert!(a.chain.state(next_index).unwrap().error.is_some());
    }

    #[test]
    fn fast_wheel_retargets_spin() {
        let (mut a, ctx) = spinning_app();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        assert_eq!(a.preview_runs, 1);
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.1,
            vec![
                egui::Event::PointerMoved(egui::pos2(10.0, 10.0)),
                wheel_event(egui::Modifiers::NONE),
            ],
        );
        for step in 1..=4 {
            let time = 1.1 + f64::from(step) * 0.025;
            let current = a.picker_spin.as_ref().unwrap().value(time);
            let _ = spin_frame(&mut a, &ctx, time, vec![wheel_event(egui::Modifiers::NONE)]);
            let spin = a.picker_spin.as_ref().unwrap();
            assert!((spin.from - current).abs() < 0.001);
            assert_eq!(spin.to, (step + 1) as f32);
            assert_eq!(a.preview_runs, 1);
        }
        assert_eq!(a.picker.tool[a.picker.cat], 5);
        let _ = spin_frame(&mut a, &ctx, 1.49, vec![]);
        assert!(a.picker_spin.is_none());
        assert_eq!(a.preview_runs, 2);
        assert_eq!(
            a.preview_cache
                .as_ref()
                .map(|(reference, _, _)| reference.clone()),
            a.picker.focused(&a.cfg)
        );
    }

    #[test]
    fn picker_spin_finishes_and_goes_idle() {
        let (mut a, ctx) = spinning_app();
        ctx.all_styles_mut(|style| style.interaction.tooltip_delay = 0.0);
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.0,
            vec![
                egui::Event::PointerMoved(egui::pos2(10.0, 10.0)),
                wheel_event(egui::Modifiers::NONE),
            ],
        );
        for time in [1.1, 1.2, 1.3, 1.35] {
            let _ = spin_frame(&mut a, &ctx, time, vec![]);
        }
        let out = spin_frame(&mut a, &ctx, 1.35, vec![]);
        assert!(a.picker_spin.is_none());
        assert_eq!(
            out.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            std::time::Duration::MAX,
            "{:?}",
            ctx.repaint_causes()
        );
    }

    #[test]
    fn wheel_over_card_does_not_move_picker() {
        let (mut a, ctx) = spinning_app();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let pos = ring::layout(ctx.content_rect()).flow.center();
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.1,
            vec![
                egui::Event::PointerMoved(pos),
                wheel_event(egui::Modifiers::NONE),
            ],
        );
        assert_eq!(a.picker.tool[a.picker.cat], 0);
    }

    #[test]
    fn reduced_motion_moves_picker_instantly() {
        let (mut a, ctx) = spinning_app();
        a.motion.time_scale = 0.0;
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.1,
            vec![
                egui::Event::PointerMoved(egui::pos2(10.0, 10.0)),
                wheel_event(egui::Modifiers::NONE),
            ],
        );
        assert_eq!(a.picker.tool[a.picker.cat], 1);
        assert!(a.picker_spin.is_none());
        assert_eq!(a.preview_runs, 2);
    }

    fn click_closes(pos: egui::Pos2) -> bool {
        let mut a = app("abc", tool_args("text.clean"));
        let ctx = egui::Context::default();
        frames(
            &mut a,
            &ctx,
            vec![
                pointer(vec![]),
                pointer(vec![]),
                pointer(vec![egui::Event::PointerMoved(pos)]),
                pointer(vec![press(pos, true)]),
            ],
        );
        let output = ctx.run_ui(pointer(vec![press(pos, false)]), |ui| a.frame(ui));
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&egui::ViewportCommand::Close)
    }

    #[test]
    fn click_on_veil_closes() {
        assert!(click_closes(egui::pos2(4.0, 4.0)));
    }

    #[test]
    fn click_inside_card_does_not_close() {
        assert!(!click_closes(egui::pos2(600.0, 400.0)));
    }

    #[test]
    fn header_has_no_category_tabs() {
        let (mut a, ctx) = spinning_app();
        ctx.enable_accesskit();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.1, vec![]);
        let header = ring::layout(ctx.content_rect()).top;
        let search = named_bounds(&out, "Buscar ferramenta");
        let keycap = named_bounds(&out, "Ctrl K");
        assert!(header.contains(named_bounds(&out, "Estúdio").center()));
        assert!(header.contains(search.center()));
        assert!(header.contains(keycap.center()));
        assert!(search.center().x < keycap.center().x);
        assert!(!header.contains(named_bounds(&out, "Favoritas").center()));
    }

    fn named_bounds(output: &egui::FullOutput, label: &str) -> egui::Rect {
        let tree = output
            .platform_output
            .accesskit_update
            .as_ref()
            .expect("accesskit");
        let b = tree
            .nodes
            .iter()
            .find_map(|(_, n)| {
                (n.label().or_else(|| n.value()) == Some(label))
                    .then(|| n.bounds())
                    .flatten()
            })
            .unwrap_or_else(|| panic!("controle ausente: {label}"));
        egui::Rect::from_min_max(
            egui::pos2(b.x0 as f32, b.y0 as f32),
            egui::pos2(b.x1 as f32, b.y1 as f32),
        )
    }

    fn click_at(a: &mut StudioApp, ctx: &egui::Context, pos: egui::Pos2) -> egui::FullOutput {
        frames(
            a,
            ctx,
            vec![
                pointer(vec![egui::Event::PointerMoved(pos)]),
                pointer(vec![press(pos, true)]),
            ],
        );
        let mut out = ctx.run_ui(pointer(vec![press(pos, false)]), |ui| a.frame(ui));
        out.textures_delta.clear();
        out
    }

    #[test]
    fn selected_step_shows_its_options_inline() {
        let mut a = app("abc", tool_args("text.clean"));
        a.select(studio::tool("text.case").unwrap(), Some("upper"));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        frames(&mut a, &ctx, vec![pointer(vec![]), pointer(vec![])]);
        let pos = a.step_rects[0].left_top() + egui::vec2(40.0, 20.0);
        click_at(&mut a, &ctx, pos);
        let output = ctx.run_ui(pointer(vec![]), |ui| a.frame(ui));
        assert_eq!(a.selected_step, Some(0));
        assert_eq!(
            a.chain.steps().len(),
            2,
            "selecionar não descarta passos seguintes"
        );
        let option = studio::tool("text.clean").unwrap().options[0].label;
        assert!(a.step_rects[0].contains_rect(named_bounds(&output, option)));
        assert_eq!(a.current.id, "text.clean");
    }

    #[test]
    fn remove_step_from_card() {
        let mut a = app("abc", tool_args("text.clean"));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        frames(&mut a, &ctx, vec![pointer(vec![]), pointer(vec![])]);
        let output = ctx.run_ui(pointer(vec![]), |ui| a.frame(ui));
        let pos = named_bounds(&output, "Tirar passo 1").center();
        click_at(&mut a, &ctx, pos);
        assert!(a.chain.steps().is_empty());
    }

    #[test]
    fn copy_and_close_copies_and_closes() {
        let fake = FakeCopier::default();
        let mut a = app("abc", tool_args("text.clean"));
        a.copier = Box::new(fake.clone());
        a.cfg.behavior.copy_and_close = true;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        frames(&mut a, &ctx, vec![pointer(vec![]), pointer(vec![])]);
        let output = ctx.run_ui(pointer(vec![]), |ui| a.frame(ui));
        let pos = named_bounds(&output, "Copiar e fechar").center();
        let output = click_at(&mut a, &ctx, pos);
        assert_eq!(&*fake.0.borrow(), &[a.chain.result().to_owned()]);
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::Close)
        );
    }

    #[test]
    fn empty_slot_hint_shows_next_step_number() {
        let mut a = app("abc", tool_args("text.unaccent"));
        let focused = a.picker.focused(&a.cfg).unwrap();
        let (_, name, _) = picker::card_info(&a.cfg, &focused).unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        frames(&mut a, &ctx, vec![pointer(vec![]), pointer(vec![])]);
        let output = ctx.run_ui(pointer(vec![]), |ui| a.frame(ui));
        named_bounds(&output, &format!("+ Passo 02 · {name}"));
    }

    #[test]
    fn option_control_in_step_card_remains_clickable() {
        let mut a = app("abc", tool_args("text.clean"));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        frames(&mut a, &ctx, vec![pointer(vec![]), pointer(vec![])]);
        let output = ctx.run_ui(pointer(vec![]), |ui| a.frame(ui));
        let spec = studio::tool("text.clean").unwrap();
        let option = &spec.options[0];
        let before = a.values.clone();
        let pos = named_bounds(&output, option.label).center();
        click_at(&mut a, &ctx, pos);
        assert_ne!(
            a.values, before,
            "o fundo do cartão não pode tomar o clique da opção"
        );
        assert!(matches!(&a.chain.steps()[0], Step::Tool { values, .. } if values == &a.values));
    }

    #[test]
    fn rendered_cards_keep_fixed_geometry() {
        for size in [egui::vec2(1366.0, 768.0), egui::vec2(3840.0, 2160.0)] {
            let mut a = app("abc", tool_args("text.clean"));
            let ctx = egui::Context::default();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            for _ in 0..3 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| a.frame(ui),
                );
                output.textures_delta.clear();
            }
            let layout = ring::layout(screen);
            let actual = ctx
                .memory(|m| m.area_rect(egui::Id::unique("studio-window")))
                .unwrap();
            assert!(
                actual.min.distance(layout.window.min) < 2.0,
                "studio-window: {actual:?} != {:?}",
                layout.window
            );
            assert!(
                actual.max.distance(layout.window.max) < 2.0,
                "studio-window: {actual:?} != {:?}",
                layout.window
            );
        }
    }

    #[test]
    fn open_progress_ramps_and_clamps() {
        assert_eq!(overlay::open_progress(0, false), 0.0);
        assert!((overlay::open_progress(70, false) - 0.5).abs() < 0.001);
        assert_eq!(overlay::open_progress(140, false), 1.0);
        assert_eq!(overlay::open_progress(500, false), 1.0);
        assert_eq!(overlay::open_progress(u64::MAX, false), 1.0);
    }

    #[test]
    fn reduced_motion_opens_instantly() {
        assert_eq!(overlay::open_progress(0, true), 1.0);
        assert_eq!(overlay::open_progress(70, true), 1.0);
    }

    #[test]
    fn idle_frame_requests_no_repaint() {
        let mut a = app("abc", tool_args("text.clean"));
        let ctx = egui::Context::default();
        // Consome também o quadro extra que o egui agenda após request_repaint.
        for time in [0.0, 0.07, 0.14, 0.30, 0.30] {
            let mut input = pointer(vec![]);
            input.time = Some(time);
            frames(&mut a, &ctx, vec![input]);
        }
        let mut input = pointer(vec![]);
        input.time = Some(0.30);
        let mut output = ctx.run_ui(input, |ui| a.frame(ui));
        output.textures_delta.clear();
        assert_eq!(
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            std::time::Duration::MAX
        );
    }

    #[test]
    fn opening_animates_veil_and_card_scale() {
        let mut a = app("abc", tool_args("text.clean"));
        let ctx = egui::Context::default();
        let mut input = pointer(vec![]);
        input.time = Some(0.0);
        frames(&mut a, &ctx, vec![input]);
        let mut input = pointer(vec![]);
        input.time = Some(0.07);
        let screen = input.screen_rect.unwrap();
        let mut output = ctx.run_ui(input, |ui| a.frame(ui));
        output.textures_delta.clear();
        let expected =
            egui::Color32::from_black_alpha((overlay::VEIL_ALPHA * 0.5 * 255.0).round() as u8);
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Rect(r) if r.rect == screen && r.fill == expected)));
        let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::unique("studio-window"));
        assert!((ctx.layer_transform_to_global(layer).unwrap().scaling - 0.98).abs() < 0.001);
        assert_eq!(
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            std::time::Duration::ZERO
        );
    }

    #[test]
    fn reduced_motion_skips_visual_animation() {
        let mut a = app("abc", tool_args("text.clean"));
        a.motion.time_scale = 0.0;
        let ctx = egui::Context::default();
        for _ in 0..3 {
            let mut input = pointer(vec![]);
            input.time = Some(0.0);
            frames(&mut a, &ctx, vec![input]);
        }
        let mut input = pointer(vec![]);
        input.time = Some(0.0);
        let screen = input.screen_rect.unwrap();
        let mut output = ctx.run_ui(input, |ui| a.frame(ui));
        output.textures_delta.clear();
        let expected = egui::Color32::from_black_alpha((overlay::VEIL_ALPHA * 255.0).round() as u8);
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Rect(r) if r.rect == screen && r.fill == expected)));
        let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::unique("studio-window"));
        assert!(ctx.layer_transform_to_global(layer).is_none());
        assert_eq!(
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            std::time::Duration::MAX,
            "{:?}",
            ctx.repaint_causes()
        );
    }

    #[test]
    fn palette_loads_motion_settings_from_config() {
        let dir = std::env::temp_dir().join(format!("studio-motion-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), "motion_intensity = \"sem\"\n").unwrap();
        let (_, motion) = palette(Some(&dir));
        assert_eq!(motion.time_scale, 0.0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn studio_window_snapshot() {
        let mut a = app("Maçã\nbanana\n\nMaçã\n", tool_args("text.clean"));
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::window_fonts());
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| a.frame(ui));
            output.textures_delta.clear();
        }
        assert_eq!(a.chip_labels(), vec!["Limpar texto"]);
        assert_eq!(a.step_rects.len(), 1);
        assert!(!a.picker_rects.is_empty());
        assert!(a.preview_rect.is_some());
        assert!(
            ctx.memory(|m| m.area_rect(egui::Id::unique("studio-window")))
                .is_some(),
            "área ausente: studio-window"
        );
        for old_id in [
            "studio-panels",
            "studio-entrada",
            "studio-steps",
            "studio-resultado",
            "studio-top-bar",
            "studio-action-pill",
            "studio-picker",
        ] {
            assert!(
                ctx.memory(|m| m.area_rect(egui::Id::unique(old_id)))
                    .is_none(),
                "área antiga inesperada: {old_id}"
            );
        }
        assert!(a.result_buf.contains("banana"));
        assert!(!a.result_buf.contains("\n\n"));
    }

    fn app_with(text: &str, args: LaunchArgs, cfg: StudioConfig) -> StudioApp {
        StudioApp::new(
            Input {
                text: text.into(),
                notice: None,
            },
            &args,
            cfg,
            StudioState::default(),
            Box::new(FakeCopier::default()),
        )
    }

    fn open(open: StudioOpen) -> LaunchArgs {
        LaunchArgs {
            stdin: true,
            open,
            tool: None,
        }
    }

    #[test]
    fn ctrl_k_finds_by_keyword_without_accent() {
        let a = app("", LaunchArgs::default());
        let ids: Vec<&str> = a.search_results("acento").iter().map(|t| t.id).collect();
        assert!(ids.contains(&"text.unaccent"), "{ids:?}");
        let ids: Vec<&str> = a.search_results("BASE64").iter().map(|t| t.id).collect();
        assert!(ids.contains(&"dev.codec"), "{ids:?}");
        assert!(a.search_results("zzzz-nada").is_empty());
    }

    #[test]
    fn recipe_open_applies_steps() {
        let cfg = StudioConfig {
            recipes: vec![studio::Recipe {
                name: "Arrumar".into(),
                steps: vec![
                    Step::Tool {
                        id: "text.clean".into(),
                        values: studio::tool("text.clean").unwrap().default_values(),
                    },
                    Step::Tool {
                        id: "text.case".into(),
                        values: studio::tool("text.case")
                            .unwrap()
                            .values_for_variant("upper")
                            .unwrap(),
                    },
                ],
            }],
            ..StudioConfig::default()
        };
        let a = app_with(
            "  b\n\nb\na\n",
            open(StudioOpen::Recipe {
                name: "Arrumar".into(),
            }),
            cfg,
        );
        assert_eq!(a.chip_labels(), vec!["Limpar texto", "Caixa"]);
        assert_eq!(a.current.id, "text.case");
        assert_eq!(
            a.chain.result().trim(),
            a.chain.result().trim().to_uppercase()
        );
    }

    #[test]
    fn recipe_open_keeps_consecutive_steps_of_same_tool() {
        let spec = studio::tool("text.case").unwrap();
        let cfg = StudioConfig {
            recipes: vec![studio::Recipe {
                name: "Caixas".into(),
                steps: ["upper", "lower"]
                    .into_iter()
                    .map(|variant| Step::Tool {
                        id: spec.id.into(),
                        values: spec.values_for_variant(variant).unwrap(),
                    })
                    .collect(),
            }],
            ..StudioConfig::default()
        };
        let a = app_with(
            "Olá",
            open(StudioOpen::Recipe {
                name: "Caixas".into(),
            }),
            cfg,
        );
        assert_eq!(a.chain.steps().len(), 2);
        assert_eq!(a.chain.result(), "olá");
    }

    #[test]
    fn set_open_selects_set_tab() {
        let cfg = StudioConfig {
            sets: vec![studio::ToolSet::new(
                "Dia a dia",
                vec![
                    ToolRef("text.case#camel".into()),
                    ToolRef("dev.json".into()),
                ],
            )],
            ..StudioConfig::default()
        };
        let a = app_with(
            "meu texto",
            open(StudioOpen::Set {
                name: "Dia a dia".into(),
            }),
            cfg,
        );
        assert_eq!(a.picker.cats[a.picker.cat], Tab::Set("Dia a dia".into()));
        assert_eq!(a.picker.cat, 4);
        assert_eq!(a.current.id, "text.case");
        assert_eq!(a.variant.as_deref(), Some("camel"));
        assert_eq!(a.chain.result(), "meuTexto");
        assert_eq!(
            a.picker.focused(&a.cfg),
            Some(ToolRef("text.case#camel".into()))
        );
    }

    #[test]
    fn set_renamed_while_open_keeps_picker_valid() {
        let dir = std::env::temp_dir().join(format!("studio-set-reload-{}", std::process::id()));
        let mut cfg =
            StudioConfig::parse("[[sets]]\nname = 'Dia a dia'\ntools = ['text.case#camel']")
                .unwrap()
                .0;
        let mut a = app_with(
            "meu texto",
            open(StudioOpen::Set {
                name: "Dia a dia".into(),
            }),
            cfg.clone(),
        );
        a.cfg_dir = Some(dir.clone());
        let ctx = egui::Context::default();
        for name in [Some("No trabalho"), None] {
            if let Some(name) = name {
                cfg.sets[0].name = name.into();
            } else {
                cfg.sets.clear();
            }
            studio::config::save(&dir, &cfg).unwrap();
            frames(
                &mut a,
                &ctx,
                vec![egui::RawInput {
                    events: vec![egui::Event::WindowFocused(true)],
                    ..Default::default()
                }],
            );
            assert!(!a.picker.cats.contains(&Tab::Set("Dia a dia".into())));
            assert_eq!(a.chain.result(), "meuTexto");
            if let Some(name) = name {
                assert!(a.picker.cats.contains(&Tab::Set(name.into())));
            } else {
                assert!(!a.picker.cats.iter().any(|tab| matches!(tab, Tab::Set(_))));
            }
            assert!(a.picker.focused(&a.cfg).is_some());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_set_falls_back_to_last_with_notice() {
        let a = app_with(
            "x",
            open(StudioOpen::Set {
                name: "Sumiu".into(),
            }),
            StudioConfig::default(),
        );
        assert!(a.notice.as_deref().is_some_and(|n| n.contains("conjunto")));
        assert!(matches!(a.picker.cats[a.picker.cat], Tab::Category(_)));
    }

    #[test]
    fn suggestion_click_applies_tool() {
        let mut a = app("{\"b\":1,\"a\":[1,2]}", LaunchArgs::default());
        a.reset();
        let sug = a.suggestion().expect("deve sugerir JSON");
        assert_eq!(sug.tool, "dev.json");
        a.take_suggestion(&sug);
        assert_eq!(a.current.id, "dev.json");
        assert!(
            a.chain.result().contains('\n'),
            "formatado em várias linhas"
        );
        assert!(a.suggestion().is_none(), "já aplicada, some");
        a.cfg.behavior.suggestions = false;
        a.reset();
        assert!(a.suggestion().is_none());
    }

    #[test]
    fn favorite_variant_and_recipe_are_saved() {
        let dir = std::env::temp_dir().join(format!("studio-cfg-{}", std::process::id()));
        let mut a = app("Olá mundo", tool_args("text.sort"));
        a.cfg_dir = Some(dir.clone());
        a.select(studio::tool("text.case").unwrap(), Some("snake"));
        a.toggle_favorite();
        assert!(a.is_favorite());
        assert!(a.save_recipe("Ordenar e snake"));
        assert!(!a.save_recipe("  "));
        let (back, warnings) = studio::config::load(&dir);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back.favorites, vec![ToolRef("text.case#snake".into())]);
        assert_eq!(back.recipes[0].name, "Ordenar e snake");
        assert_eq!(back.recipes[0].steps.len(), 2);
        let saved = std::fs::read_to_string(dir.join(studio::config::STUDIO_FILE)).unwrap();
        assert!(
            !saved.contains("mundo"),
            "o texto nunca vai para o studio.toml"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn big_text_draws_a_preview_without_panicking() {
        let big = "maçã ação\n".repeat(40_000);
        assert!(big.len() > BIG_TEXT);
        let mut a = app(&big, tool_args("text.clean"));
        a.show_diff = true;
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::window_fonts());
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| a.frame(ui));
            output.textures_delta.clear();
        }
        assert_eq!(a.edit_big, [false, false]);
        assert!(a.result_buf.len() > BIG_TEXT);
    }

    #[test]
    fn option_change_after_manual_edit_redoes_that_step_only() {
        let mut a = app("abc def", tool_args("text.case"));
        a.result_buf = "EDITADO À MÃO".into();
        a.edit_result();
        let steps = a.chain.steps().len();
        // Mexer nas opções da Caixa (passo 0) com a Edição manual depois dela.
        a.values = studio::tool("text.case")
            .unwrap()
            .values_for_variant("snake")
            .unwrap();
        a.values_changed();
        assert_eq!(a.chain.steps().len(), steps, "não acrescenta outra Caixa");
        assert_eq!(
            a.chain.result(),
            "EDITADO À MÃO",
            "a edição manual continua valendo"
        );
        assert_eq!(a.chain.text_before(1), "abc_def", "o passo 0 foi refeito");
    }

    #[test]
    fn middle_step_error_is_reported_with_its_name() {
        let mut a = app("{nao é json", tool_args("text.clean"));
        a.select(studio::tool("dev.json").unwrap(), Some("format"));
        a.select(studio::tool("text.sort").unwrap(), None);
        let (index, message) = a.first_error().expect("o JSON inválido aparece");
        assert_eq!(index, 1);
        assert!(message.starts_with("JSON"), "{message}");
        assert!(message.contains("linha"), "{message}");
    }

    #[test]
    fn big_input_edit_waits_for_apply() {
        let mut a = app("abc", tool_args("text.case"));
        a.cfg.behavior.live_limit = 10;
        a.input_buf = "texto bem maior que o limite".into();
        a.edit_input();
        assert!(a.pending_apply);
        assert_eq!(a.chain.original(), "abc", "não recalculou a cada tecla");
        a.apply();
        assert_eq!(a.chain.original(), "texto bem maior que o limite");
        assert!(!a.pending_apply);
    }

    #[test]
    fn readonly_config_is_never_overwritten() {
        let dir = std::env::temp_dir().join(format!("studio-ro-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(studio::config::STUDIO_FILE);
        std::fs::write(&file, "isto não é [toml").unwrap();
        let mut a = app("x", tool_args("text.case"));
        a.cfg_dir = Some(dir.clone());
        a.cfg_readonly = true;
        a.toggle_favorite();
        assert!(a.is_favorite(), "vale na janela");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "isto não é [toml");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn window_save_keeps_comments() {
        let dir = std::env::temp_dir().join(format!("studio-comment-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(studio::config::STUDIO_FILE);
        let old = "# minhas notas\nmodo = 'orbita' # meu modo\n\n\
                   # só minhas favoritas\nfavorites = [\n  'text.clean', # limpeza\n] # lista\n\n\
                   behavior = { suggestions = false } # sem sugestões\n\n\
                   [[recipes]] # receita original\nname = 'De antes'\n\n\
                   [[recipes.steps]]\nTool = { id = 'text.clean', values = {} } # passo original\n";
        std::fs::write(&path, old).unwrap();
        let (cfg, warnings) = studio::config::load(&dir);
        assert!(warnings.is_empty());
        let mut a = app_with("x", tool_args("text.case"), cfg);
        a.cfg_dir = Some(dir.clone());

        a.toggle_favorite();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("# minhas notas"));
        assert!(saved.contains("# só minhas favoritas"));
        assert!(saved.contains("'text.clean', # limpeza"));
        assert!(saved.contains("# lista"));
        assert!(saved.contains("behavior = { suggestions = false } # sem sugestões"));
        let (cfg, warnings) = StudioConfig::parse(&saved).unwrap();
        assert!(warnings.is_empty());
        assert!(!saved.contains("modo ="));
        assert_eq!(
            cfg.favorites,
            [ToolRef("text.clean".into()), ToolRef("text.case".into())]
        );

        assert!(a.save_recipe("Nova"));
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("[[recipes]] # receita original\nname = 'De antes'"));
        assert!(saved.contains("# passo original"));
        let (cfg, warnings) = StudioConfig::parse(&saved).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(cfg.recipes.len(), 2);
        assert_eq!(cfg.recipes[1].name, "Nova");

        assert!(a.save_recipe("De antes"));
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("[[recipes]] # receita original\nname = 'De antes'"));
        let (cfg, warnings) = StudioConfig::parse(&saved).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(cfg.recipes.len(), 2);
        assert_eq!(cfg.recipes[0].name, "Nova");
        assert_eq!(cfg.recipes[1].name, "De antes");
        assert_eq!(cfg.recipes[1].steps, a.chain.recipe());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saving_keeps_changes_made_by_the_settings_page() {
        let dir = std::env::temp_dir().join(format!("studio-lost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = app("x", tool_args("text.case"));
        a.cfg_dir = Some(dir.clone());
        // A página Estúdio grava um conjunto com a janela aberta.
        let page = StudioConfig {
            sets: vec![studio::ToolSet::new(
                "Da página",
                vec![ToolRef("text.clean".into())],
            )],
            ..StudioConfig::default()
        };
        studio::config::save(&dir, &page).unwrap();
        a.toggle_favorite();
        let (back, _) = studio::config::load(&dir);
        assert_eq!(back.sets.len(), 1, "o conjunto da página continua");
        assert_eq!(back.favorites, vec![ToolRef("text.case".into())]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejected_config_change_reloads_without_writing() {
        let dir = std::env::temp_dir().join(format!("studio-reload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(studio::config::STUDIO_FILE);
        let page = StudioConfig {
            favorites: vec![ToolRef("text.clean".into())],
            ..StudioConfig::default()
        };
        studio::config::save(&dir, &page).unwrap();
        let saved = format!(
            "# outra janela\n{}",
            std::fs::read_to_string(&path).unwrap()
        );
        std::fs::write(&path, &saved).unwrap();
        let mut a = app("x", tool_args("text.case"));
        a.cfg_dir = Some(dir.clone());
        let change = |cfg: &mut StudioConfig| {
            let order_changed = cfg.favorites.contains(&ToolRef("text.clean".into()));
            cfg.toggle_favorite(ToolRef("text.case".into()));
            !order_changed
        };
        for _ in 0..2 {
            assert!(!a.update_cfg(change));
            assert_eq!(a.cfg.favorites, page.favorites);
            assert_eq!(
                a.notice.as_deref(),
                Some("A ordem mudou em outra janela; recarreguei")
            );
            assert!(std::fs::read_to_string(&path).unwrap() == saved);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn window_fits_1366x768_and_4k() {
        for size in [egui::vec2(1366.0, 768.0), egui::vec2(3840.0, 2160.0)] {
            let mut a = app("abc", tool_args("text.clean"));
            a.motion.time_scale = 0.0;
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut out = egui::FullOutput::default();
            for _ in 0..2 {
                out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        time: Some(1.0),
                        ..Default::default()
                    },
                    |ui| a.frame(ui),
                );
                out.textures_delta.clear();
            }
            let l = ring::layout(screen);
            assert!(
                screen.contains_rect(l.window),
                "janela fora da tela {size:?}"
            );
            assert!(l.window.contains_rect(l.top));
            assert!(l.window.contains_rect(l.bottom));
            let cols = [l.input, l.flow, l.result, l.picker];
            for (i, col) in cols.iter().enumerate() {
                assert!(l.window.contains_rect(*col), "coluna {i} fora da janela");
                for other in &cols[..i] {
                    assert!(!col.intersects(*other), "colunas se sobrepõem");
                }
            }
            let copy = named_bounds(&out, "Copiar");
            assert!(
                l.bottom.contains_rect(copy),
                "Copiar {copy:?} fora da barra {:?}",
                l.bottom
            );
            for label in ["Estúdio", "Buscar ferramenta", "Fechar"] {
                let bounds = named_bounds(&out, label);
                assert!(
                    l.top.contains_rect(bounds),
                    "{label} {bounds:?} fora da barra de cima {:?} em {size:?}",
                    l.top
                );
            }
            for label in ["Desfazer", "Diferenças", "Copiar"] {
                let bounds = named_bounds(&out, label);
                assert!(
                    l.bottom.contains_rect(bounds),
                    "{label} {bounds:?} fora da barra de baixo {:?} em {size:?}",
                    l.bottom
                );
            }
            assert!(l.input.contains_rect(named_bounds(&out, "Entrada")));
            assert!(l.flow.contains_rect(named_bounds(&out, "Fluxo")));
            assert!(l.flow.contains_rect(named_bounds(&out, "Recomeçar")));
            assert!(l.flow.contains_rect(named_bounds(&out, "Salvar receita")));
            assert!(l.result.contains_rect(named_bounds(&out, "Resultado")));
            assert!(l.picker.contains_rect(named_bounds(&out, "Ferramentas")));
            assert!(l.picker.contains_rect(named_bounds(&out, "Favoritas")));
        }
    }

    #[test]
    fn empty_flow_shows_add_first_step_and_opens_search() {
        let mut a = app("", LaunchArgs::default());
        a.motion.time_scale = 0.0;
        assert!(a.chain.steps().is_empty());
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        // Usa 1920×1080 para que o botão do Fluxo fique fora do popup da busca: se o clique que
        // abre a busca a fechar no mesmo quadro, !over_search dispara e o teste falha.
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        let run = |a: &mut StudioApp, time: f64, events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| a.frame(ui),
            );
            out.textures_delta.clear();
            out
        };
        let _ = run(&mut a, 1.0, vec![]);
        let out = run(&mut a, 1.1, vec![]);
        assert!(
            !has_painted_text(&out, "Sem opções."),
            "fluxo vazio não deve mostrar painel Sem opções"
        );
        let pos = named_bounds(&out, "Adicionar primeiro passo").center();
        let _ = run(&mut a, 1.2, vec![egui::Event::PointerMoved(pos)]);
        let _ = run(&mut a, 1.2, vec![press(pos, true)]);
        let _ = run(&mut a, 1.2, vec![press(pos, false)]);
        assert!(a.search.is_some(), "clicar deve abrir a busca");
        // No quadro seguinte a busca precisa continuar aberta, fora do ponto clicado e focada.
        let _ = run(&mut a, 1.3, vec![]);
        assert!(
            a.search.is_some(),
            "a busca não pode fechar no quadro seguinte"
        );
        let search_rect = ctx
            .memory(|m| m.area_rect(egui::Id::unique("studio-search")))
            .expect("popup da busca deve continuar visível");
        assert!(
            !search_rect.contains(pos),
            "o ponto clicado {pos:?} deve estar fora de {search_rect:?} para testar o clique-fora"
        );
        let _ = run(&mut a, 1.4, vec![egui::Event::Text("base64".into())]);
        assert_eq!(
            a.search.as_deref(),
            Some("base64"),
            "campo da busca deve estar focado e aceitar digitação"
        );
    }

    #[test]
    fn add_slot_names_focused_tool_and_applies_on_click() {
        let mut a = app("abc", tool_args("text.unaccent"));
        a.motion.time_scale = 0.0;
        let focused = a.picker.focused(&a.cfg).unwrap();
        let (_, name, _) = picker::card_info(&a.cfg, &focused).unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.1, vec![]);
        let expected_label = format!("+ Passo 02 · {name}");
        let pos = named_bounds(&out, &expected_label).center();
        let before = a.chain.steps().len();
        click_at(&mut a, &ctx, pos);
        assert_eq!(a.chain.steps().len(), before + 1);
        assert!(
            matches!(a.chain.steps().last(), Some(Step::Tool { id, .. }) if id == focused.tool_id())
        );
    }

    #[test]
    fn diff_toggle_shows_pressed_state() {
        let mut a = app("maçã", tool_args("text.unaccent"));
        a.motion.time_scale = 0.0;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.1, vec![]);
        let toggled = |output: &egui::FullOutput| {
            let tree = output
                .platform_output
                .accesskit_update
                .as_ref()
                .expect("accesskit");
            tree.nodes
                .iter()
                .find_map(|(_, n)| (n.label() == Some("Diferenças")).then(|| n.toggled()))
                .expect("botão Diferenças")
        };
        assert_eq!(toggled(&out), Some(egui::accesskit::Toggled::False));
        let pos = named_bounds(&out, "Diferenças").center();
        click_at(&mut a, &ctx, pos);
        let out = spin_frame(&mut a, &ctx, 1.2, vec![]);
        assert!(a.show_diff);
        assert_eq!(toggled(&out), Some(egui::accesskit::Toggled::True));
    }

    #[test]
    fn copied_feedback_expires_and_stops_repaint() {
        let mut a = app("abc", tool_args("text.clean"));
        a.motion.time_scale = 0.0;
        a.opened_at = Some(0.0);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let pos = named_bounds(&out, "Copiar").center();
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.0,
            vec![egui::Event::PointerMoved(pos), press(pos, true)],
        );
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![press(pos, false)]);
        let active = spin_frame(&mut a, &ctx, 1.1, vec![]);
        assert!(
            has_painted_text(&active, "✓ copiado"),
            "confirmação deve aparecer logo após copiar"
        );
        assert!(
            active.viewport_output[&egui::ViewportId::ROOT].repaint_delay
                < std::time::Duration::MAX,
            "deve agendar redesenho enquanto a confirmação está visível"
        );
        let _ = spin_frame(&mut a, &ctx, 3.1, vec![]);
        let _ = spin_frame(&mut a, &ctx, 3.1, vec![]);
        let idle = spin_frame(&mut a, &ctx, 3.2, vec![]);
        assert!(
            !has_painted_text(&idle, "✓ copiado"),
            "confirmação deve sumir após 2 s"
        );
        assert_eq!(
            idle.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            std::time::Duration::MAX,
            "redesenho deve parar quando a confirmação some"
        );
    }

    #[test]
    fn search_arrow_keys_move_highlight_and_enter_applies() {
        let mut a = app("maçã", LaunchArgs::default());
        a.motion.time_scale = 0.0;
        let ctx = egui::Context::default();
        a.search = Some(String::new());
        let results = a.search_results("");
        assert!(results.len() >= 3);
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.1,
            key_press(egui::Key::ArrowDown, egui::Modifiers::NONE),
        );
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.2,
            key_press(egui::Key::ArrowDown, egui::Modifiers::NONE),
        );
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.3,
            key_press(egui::Key::ArrowUp, egui::Modifiers::NONE),
        );
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.4,
            key_press(egui::Key::Enter, egui::Modifiers::NONE),
        );
        assert!(a.search.is_none(), "Enter deve fechar a busca");
        assert_eq!(a.current.id, results[1].id);
    }

    #[test]
    fn search_empty_says_nothing_found() {
        let mut a = app("abc", LaunchArgs::default());
        a.motion.time_scale = 0.0;
        a.search = Some("zzz-nada".into());
        let ctx = egui::Context::default();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.1, vec![]);
        assert!(
            has_painted_text(&out, "Nada encontrado para “zzz-nada”"),
            "mensagem de busca vazia incorreta"
        );
    }

    #[test]
    fn preview_same_text_says_no_change() {
        let cfg = StudioConfig {
            favorites: vec![ToolRef("text.unaccent".into())],
            ..StudioConfig::default()
        };
        let mut a = app_with("texto simples", tool_args("text.clean"), cfg);
        a.motion.time_scale = 0.0;
        a.opened_at = Some(0.0);
        let ctx = egui::Context::default();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.1, vec![]);
        assert!(
            has_painted_text(&out, "Sem alteração"),
            "prévia sem mudança deve exibir 'Sem alteração'"
        );
    }

    #[test]
    fn close_button_closes_like_esc() {
        let dir = std::env::temp_dir().join(format!("studio-close-btn-{}", std::process::id()));
        let mut a = app("abc", tool_args("text.clean"));
        a.motion.time_scale = 0.0;
        a.state_dir = Some(dir.clone());
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.1, vec![]);
        let pos = named_bounds(&out, "Fechar").center();
        let closed = click_at(&mut a, &ctx, pos);
        assert!(
            closed.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::Close),
            "botão fechar deve encerrar a janela como o Esc"
        );
        assert!(dir.join(studio::config::STATE_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn click_at_screen(
        a: &mut StudioApp,
        ctx: &egui::Context,
        screen: egui::Rect,
        pos: egui::Pos2,
    ) -> egui::FullOutput {
        let mut run = |events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(1.0),
                    events,
                    ..Default::default()
                },
                |ui| a.frame(ui),
            );
            out.textures_delta.clear();
            out
        };
        let _ = run(vec![egui::Event::PointerMoved(pos)]);
        let _ = run(vec![press(pos, true)]);
        run(vec![press(pos, false)])
    }

    #[test]
    fn clicking_search_field_opens_search() {
        let mut a = app("abc", tool_args("text.clean"));
        a.motion.time_scale = 0.0;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.1, vec![]);
        let pos = named_bounds(&out, "Buscar ferramenta").center();
        click_at(&mut a, &ctx, pos);
        assert!(
            a.search.is_some(),
            "clicar no campo Buscar ferramenta deve abrir a busca"
        );
        let _ = spin_frame(&mut a, &ctx, 1.2, vec![]);
        assert!(
            a.search.is_some(),
            "a busca deve continuar aberta no quadro seguinte"
        );
    }

    #[test]
    fn add_first_step_opens_search_at_1920x1080() {
        let mut a = app("", LaunchArgs::default());
        a.motion.time_scale = 0.0;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        let mut out = egui::FullOutput::default();
        for _ in 0..2 {
            out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(1.0),
                    ..Default::default()
                },
                |ui| a.frame(ui),
            );
            out.textures_delta.clear();
        }
        let pos = named_bounds(&out, "Adicionar primeiro passo").center();
        let _ = click_at_screen(&mut a, &ctx, screen, pos);
        assert!(
            a.search.is_some(),
            "Adicionar primeiro passo deve abrir a busca em 1920x1080"
        );
        let mut next = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                time: Some(1.1),
                ..Default::default()
            },
            |ui| a.frame(ui),
        );
        next.textures_delta.clear();
        assert!(a.search.is_some(), "a busca deve continuar aberta");
    }

    #[test]
    fn flow_footer_fits_inside_column_at_1366x768_and_4k() {
        for size in [egui::vec2(1366.0, 768.0), egui::vec2(3840.0, 2160.0)] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let l = ring::layout(screen);
            for editing_recipe in [false, true] {
                let mut a = app("abc", tool_args("text.unaccent"));
                a.motion.time_scale = 0.0;
                if editing_recipe {
                    a.recipe_name = Some(String::new());
                }
                let ctx = egui::Context::default();
                ctx.enable_accesskit();
                let mut out = egui::FullOutput::default();
                for _ in 0..2 {
                    out = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(screen),
                            time: Some(1.0),
                            ..Default::default()
                        },
                        |ui| a.frame(ui),
                    );
                    out.textures_delta.clear();
                }
                for label in ["Recomeçar", "Salvar receita"] {
                    let bounds = named_bounds(&out, label);
                    assert!(
                        l.flow.contains_rect(bounds),
                        "{label} {bounds:?} fora de flow {:?} (size={size:?}, recipe={editing_recipe})",
                        l.flow
                    );
                }
                if editing_recipe {
                    for label in ["Salvar", "Cancelar"] {
                        let bounds = named_bounds(&out, label);
                        assert!(
                            l.flow.contains_rect(bounds),
                            "{label} {bounds:?} fora de flow {:?} (size={size:?})",
                            l.flow
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn window_follows_light_theme() {
        fn any_shape(shapes: &[egui::Shape], pred: &impl Fn(&egui::Shape) -> bool) -> bool {
            shapes.iter().any(|shape| {
                pred(shape) || matches!(shape, egui::Shape::Vec(inner) if any_shape(inner, pred))
            })
        }
        let mut a = app("abc", tool_args("text.clean"));
        a.motion.time_scale = 0.0;
        a.palette = window_style::JELLYKIT;
        assert!(!a.palette.dark);
        let ctx = egui::Context::default();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.1, vec![]);
        let top_shapes: Vec<egui::Shape> = out.shapes.iter().map(|c| c.shape.clone()).collect();
        let has_light_window = any_shape(&top_shapes, &|shape| {
            matches!(
                shape,
                egui::Shape::Rect(r) if r.fill == window_style::JELLYKIT.panel && r.rect.width() > 500.0
            )
        });
        assert!(
            has_light_window,
            "a janela única deve usar o fundo claro da paleta no tema claro"
        );
        let dark_title = any_shape(&top_shapes, &|shape| {
            matches!(
                shape,
                egui::Shape::Text(t)
                    if t.galley.job.text == "Estúdio"
                        && t.galley
                            .job
                            .sections
                            .first()
                            .is_some_and(|s| s.format.color == window_style::JELLYKIT.text)
            )
        });
        assert!(
            dark_title,
            "o título deve usar a cor de texto escura da paleta no tema claro"
        );
    }

    #[test]
    fn arrows_win_over_resting_mouse() {
        let mut a = app("maçã", LaunchArgs::default());
        a.motion.time_scale = 0.0;
        a.search = Some(String::new());
        let results = a.search_results("");
        assert!(results.len() >= 2);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.1, vec![]);
        let search_rect = ctx
            .memory(|m| m.area_rect(egui::Id::unique("studio-search")))
            .expect("área da busca");
        let tree = out
            .platform_output
            .accesskit_update
            .as_ref()
            .expect("accesskit");
        let row0 = tree
            .nodes
            .iter()
            .filter_map(|(_, n)| {
                if n.label() != Some(results[0].name) {
                    return None;
                }
                let b = n.bounds()?;
                let rect = egui::Rect::from_min_max(
                    egui::pos2(b.x0 as f32, b.y0 as f32),
                    egui::pos2(b.x1 as f32, b.y1 as f32),
                );
                search_rect.contains_rect(rect).then(|| rect.center())
            })
            .next()
            .expect("linha 0 dentro do popup da busca");
        // Posiciona o mouse sobre o resultado 0 dentro da busca e o deixa parado ali.
        let _ = spin_frame(&mut a, &ctx, 1.2, vec![egui::Event::PointerMoved(row0)]);
        // Seta para baixo deve mover o destaque para o resultado 1.
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.3,
            key_press(egui::Key::ArrowDown, egui::Modifiers::NONE),
        );
        // Mais um quadro com o mouse parado sobre o resultado 0 não pode roubar o destaque.
        let _ = spin_frame(&mut a, &ctx, 1.4, vec![]);
        assert_eq!(
            a.search_index, 1,
            "mouse parado não deve sobrescrever as setas"
        );
        let _ = spin_frame(
            &mut a,
            &ctx,
            1.5,
            key_press(egui::Key::Enter, egui::Modifiers::NONE),
        );
        assert!(a.search.is_none());
        assert_eq!(a.current.id, results[1].id);
    }

    #[test]
    fn result_views_and_show_text_button_fit_column() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1366.0, 768.0));
        let l = ring::layout(screen);

        // Vista de tabela (CSV) + botão "Mostrar o texto" cabem dentro de layout.result.
        let mut a = app("a,b\n1,2\n3,4", tool_args("data.csv_table"));
        a.motion.time_scale = 0.0;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut out = egui::FullOutput::default();
        for _ in 0..2 {
            out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(1.0),
                    ..Default::default()
                },
                |ui| a.frame(ui),
            );
            out.textures_delta.clear();
        }
        let show_text = named_bounds(&out, "Mostrar o texto");
        assert!(
            l.result.contains_rect(show_text),
            "Mostrar o texto {show_text:?} fora de result {:?}",
            l.result
        );
    }

    #[test]
    fn picker_categories_scrolls_active_set_into_view() {
        let mut cfg = StudioConfig::default();
        for i in 1..=20 {
            cfg.sets.push(studio::ToolSet::new(
                format!("Conjunto {i:02}"),
                vec![ToolRef("text.clean".into())],
            ));
        }
        let mut a = app_with("abc", LaunchArgs::default(), cfg);
        a.motion.time_scale = 0.0;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        // Navega até o último conjunto (fora da área inicial de 484 px).
        let steps = (a.picker.cats.len() - 1 - a.picker.cat) as i32;
        a.step_picker_category(steps, 1.1);
        let _ = spin_frame(&mut a, &ctx, 1.1, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.2, vec![]);
        let last = named_bounds(&out, "Conjunto 20");
        let cats_area = ring::layout(ctx.content_rect()).picker_categories;
        assert!(
            cats_area.intersects(last),
            "categoria ativa {last:?} deve estar visível em {cats_area:?}"
        );
    }

    #[test]
    fn empty_picker_tab_uses_theme_muted_color() {
        fn find_text_color(shapes: &[egui::Shape], text: &str) -> Option<egui::Color32> {
            for shape in shapes {
                match shape {
                    egui::Shape::Text(t) if t.galley.job.text == text => {
                        return t
                            .galley
                            .job
                            .sections
                            .first()
                            .map(|s| s.format.color)
                            .or(Some(t.fallback_color));
                    }
                    egui::Shape::Vec(inner) => {
                        if let Some(color) = find_text_color(inner, text) {
                            return Some(color);
                        }
                    }
                    _ => {}
                }
            }
            None
        }
        let mut cfg = StudioConfig::default();
        cfg.favorites.clear();
        let mut a = app_with("abc", tool_args("text.clean"), cfg);
        a.motion.time_scale = 0.0;
        a.palette = window_style::JELLYKIT;
        a.picker.cat = 0; // Aba Favoritas vazia -> "Nada aqui"
        let ctx = egui::Context::default();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.1, vec![]);
        let shapes: Vec<egui::Shape> = out.shapes.iter().map(|c| c.shape.clone()).collect();
        let color = find_text_color(&shapes, "Nada aqui").expect("texto 'Nada aqui'");
        assert_eq!(
            color,
            window_style::JELLYKIT.muted,
            "Nada aqui deve usar a cor secundária da paleta do tema"
        );
    }

    #[test]
    fn big_preview_edit_button_fits_column_at_1366x768() {
        let big = "maçã ação\n".repeat(40_000);
        assert!(big.len() > BIG_TEXT);
        for size in [egui::vec2(1366.0, 768.0), egui::vec2(3840.0, 2160.0)] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let l = ring::layout(screen);
            let mut a = app(&big, tool_args("text.clean"));
            a.motion.time_scale = 0.0;
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::window_fonts());
            ctx.enable_accesskit();
            let mut out = egui::FullOutput::default();
            for _ in 0..2 {
                out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        time: Some(1.0),
                        ..Default::default()
                    },
                    |ui| a.frame(ui),
                );
                out.textures_delta.clear();
            }
            let tree = out
                .platform_output
                .accesskit_update
                .as_ref()
                .expect("accesskit");
            let mut buttons: Vec<egui::Rect> = tree
                .nodes
                .iter()
                .filter_map(|(_, n)| {
                    (n.label() == Some("Editar mesmo assim (mais lento)")).then(|| {
                        let b = n.bounds()?;
                        Some(egui::Rect::from_min_max(
                            egui::pos2(b.x0 as f32, b.y0 as f32),
                            egui::pos2(b.x1 as f32, b.y1 as f32),
                        ))
                    })?
                })
                .collect();
            buttons.sort_by(|a, b| a.left().total_cmp(&b.left()));
            assert_eq!(
                buttons.len(),
                2,
                "esperados 2 botões Editar mesmo assim (Entrada e Resultado) em {size:?}"
            );
            assert!(
                l.input.contains_rect(buttons[0]),
                "Entrada: Editar mesmo assim {:?} fora de {:?} em {size:?}",
                buttons[0],
                l.input
            );
            assert!(
                l.result.contains_rect(buttons[1]),
                "Resultado: Editar mesmo assim {:?} fora de {:?} em {size:?}",
                buttons[1],
                l.result
            );
        }
    }

    #[test]
    fn opening_on_last_set_scrolls_active_category_into_view() {
        let mut cfg = StudioConfig::default();
        for i in 1..=20 {
            cfg.sets.push(studio::ToolSet::new(
                format!("Conjunto {i:02}"),
                vec![ToolRef("text.clean".into())],
            ));
        }
        let mut a = app_with(
            "abc",
            LaunchArgs {
                open: StudioOpen::Set {
                    name: "Conjunto 20".into(),
                },
                ..LaunchArgs::default()
            },
            cfg,
        );
        a.motion.time_scale = 0.0;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let _ = spin_frame(&mut a, &ctx, 1.0, vec![]);
        let out = spin_frame(&mut a, &ctx, 1.1, vec![]);
        let last = named_bounds(&out, "Conjunto 20");
        let cats_area = ring::layout(ctx.content_rect()).picker_categories;
        assert!(
            cats_area.intersects(last),
            "ao abrir num conjunto do fim da lista, {last:?} deve estar visível em {cats_area:?}"
        );
    }
}
