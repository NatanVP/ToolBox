//! Página "Temas" das configurações: a prévia grande ao vivo à esquerda, parada na tela, e à
//! direita, rolando, a galeria dos temas prontos e do usuário e os ajustes (modos Simples e
//! Avançado). O seletor "Ajustar: Este tema | Todos os temas" decide se velocidade,
//! intensidade, loop e fundo vão para o tema ou para os valores globais. As decisões ficam em
//! [`crate::theme_model`]; aqui só se desenha e se encaminha o clique. Gravar e falar com o
//! daemon é com o `main` ([`Request`]).
//!
//! Referência aprovada: o artboard "Temas" do plano `2026-12-10-temas-menu-escuro.md`.

use crate::{widgets, widgets_shell};
use eframe::egui::{self, Color32, CornerRadius, Role, Sense, Stroke, TextureHandle};
use toolbox_core::theme::{BackdropMode, MotionIntensity, ThemeOrigin, VariantLetter};
use toolbox_core::{Config, MenuItem, Rgba, Theme, ThemeCatalog};

use crate::preview::{self, Preview, Sample, Scene};
use crate::theme_model::{INTENSITIES, Moment, PaletteKey, SHAPES, ThemeDraft};
use crate::window_style::{self, caption};

/// Cores sugeridas para a cor principal, depois da original do tema (protótipo).
const ACCENTS: [&str; 6] = [
    "#ff6363", "#5e6ad2", "#30a46c", "#f5a623", "#e93d82", "#00c2c7",
];
/// Fundos sugeridos, depois do original do tema.
const BACKGROUNDS: [&str; 5] = ["#0b0b0c", "#161b24", "#fff6fa", "#f1ece2", "#10101a"];

/// Chaves da camada do tema que cada grupo de ajustes controla (contagem e restauração).
const BACKDROP_KEYS: &[(&str, &str)] = &[
    ("backdrop", "mode"),
    ("backdrop", "disco"),
    ("backdrop", "anel"),
    ("backdrop", "pilulas"),
];
const MOVEMENT_KEYS: &[(&str, &str)] = &[
    ("motion", "loop_on"),
    ("motion", "speed"),
    ("motion", "intensity"),
];
const ANIMATION_KEYS: &[(&str, &str)] = &[
    ("motion", "pack"),
    ("motion", "open"),
    ("motion", "close"),
    ("motion", "focus"),
    ("motion", "select"),
    ("motion", "loop"),
    ("motion", "pill"),
];
const APPEARANCE_KEYS: &[(&str, &str)] = &[
    ("palette", "accent"),
    ("palette", "background"),
    ("item", "shape"),
    ("font", "family"),
];
const RESTORE_GROUP: &str = "Restaurar o padrão deste grupo";
/// Largura da página a partir da qual a prévia fica ao lado dos ajustes.
const WIDE: f32 = 1000.0;
/// Espaço entre a prévia e os ajustes.
const COLUMN_GAP: f32 = 24.0;

/// Para onde vão velocidade, intensidade, loop e modo do fundo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Scope {
    /// A sobrescrita do tema em edição.
    #[default]
    Theme,
    /// Os valores globais do `config.toml`, que valem para os temas sem sobrescrita.
    All,
}

impl Scope {
    /// O escopo de um alvo da busca: os ajustes só globais pedem "Todos os temas", os que só
    /// existem no tema pedem "Este tema"; velocidade e intensidade existem nos dois.
    fn for_anchor(anchor: &str, current: Self) -> Self {
        if ["padrao", "reduzir", "loop", "descricoes"]
            .iter()
            .any(|k| anchor.contains(k))
        {
            Self::All
        } else if anchor.contains("pacote") || anchor.contains("fundo") {
            Self::Theme
        } else {
            current
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Simple,
    Advanced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ThemeFilter {
    #[default]
    All,
    Dark,
    Light,
    Mine,
}

impl ThemeFilter {
    fn matches(self, card: &Card) -> bool {
        let [r, g, b] = card.theme.palette.background.rgb();
        let light = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) > 128_000;
        match self {
            Self::All => true,
            Self::Dark => !light,
            Self::Light => light,
            Self::Mine => card.user,
        }
    }
}

/// O que a página pede ao `main`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Delete(String),
    /// Tornar `name` o tema geral (`theme` no `config.toml`).
    Use(String),
    /// Gravar o tema do usuário `name` com `source` e, com `then_use`, ativá-lo.
    Save {
        name: String,
        source: String,
        then_use: bool,
    },
    /// "Testar na tela" com o tema em edição.
    Test(String),
    /// Apagar as alterações do tema pronto `name` (já confirmado).
    Restore(String),
}

/// A resposta da pergunta feita ao salvar um tema pronto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveChoice {
    /// "Mudar o X": o próprio tema pronto passa a valer alterado.
    Change,
    /// "Salvar como cópia", com o nome que a pessoa deu.
    Copy(String),
}

/// A pergunta aberta: `name` só existe depois de escolher a cópia.
struct SaveDialog {
    title: String,
    name: Option<String>,
    problem: Option<String>,
}

/// O tema que o salvar comum grava junto do `config.toml`.
#[derive(Debug, PartialEq)]
pub enum PendingTheme {
    /// Cópia nova de um tema pronto, que nunca substitui um arquivo existente.
    New { name: String, source: String },
    /// O próprio arquivo do tema do usuário `name`.
    Replace { name: String },
    /// O arquivo que altera o tema pronto `name`.
    Override { name: String },
}

/// Lado da miniatura de um cartão de versão do fundo, em px lógicos.
const THUMB: f32 = 72.0;

pub struct ThemePage {
    draft: ThemeDraft,
    mode: Mode,
    /// Tema serializado que o modo Avançado edita.
    fields: toml::Value,
    /// Mudanças fora do modo Avançado; `fields` é refeito quando fica para trás.
    generation: u64,
    fields_generation: Option<u64>,
    /// Muda a cada mudança do rascunho (inclusive no modo Avançado): a chave da prévia.
    draft_version: u64,
    preview: Preview,
    /// Última cena pedida, marcada no trilho sob a prévia.
    scene: Scene,
    sample: Sample,
    /// Cartões da galeria, resolvidos uma vez por versão do catálogo e escala da tela (`None`:
    /// a refazer). Nada de resolver tema nenhum a cada quadro.
    cards: Option<Gallery>,
    status: String,
    filter: ThemeFilter,
    confirming_delete: Option<String>,
    confirming_select: Option<String>,
    confirming_restore: Option<String>,
    save_dialog: Option<SaveDialog>,
    save_choice: Option<SaveChoice>,
    field_error: Option<String>,
    customize: bool,
    anchor: Option<String>,
    pending_count: usize,
    backdrop_thumbs: BackdropThumbs,
    scope: Scope,
}

/// Miniaturas dos cartões de versão do fundo, uma por modo e letra, guardadas entre quadros.
/// Só se refazem quando o tema muda em algo além da escolha de versão, ou a escala da tela, ou
/// os itens de amostra: nenhum desenho por quadro.
#[derive(Default)]
struct BackdropThumbs {
    /// A versão do rascunho já conferida: entre mudanças dele, nada a comparar.
    version: Option<u64>,
    /// O tema das miniaturas, sem a escolha de modo e versão (que não muda o desenho delas).
    theme: Option<Theme>,
    ppp_bits: u32,
    /// No máximo 12 (3 modos × 4 versões).
    textures: Vec<((BackdropMode, VariantLetter), TextureHandle)>,
}

impl BackdropThumbs {
    /// Confere o rascunho `version` (com o tema `theme`) e a escala `ppp`; esquece as
    /// miniaturas que deixaram de valer.
    fn sync(&mut self, version: u64, theme: &Theme, ppp: f32) {
        if self.ppp_bits != ppp.to_bits() {
            self.ppp_bits = ppp.to_bits();
            self.textures.clear();
        }
        if self.version == Some(version) {
            return;
        }
        self.version = Some(version);
        let mut plain = theme.clone();
        plain.backdrop.mode = None;
        plain.backdrop.disco = None;
        plain.backdrop.anel = None;
        plain.backdrop.pilulas = None;
        if self.theme.as_ref() != Some(&plain) {
            self.theme = Some(plain);
            self.textures.clear();
        }
    }

    fn get(&self, mode: BackdropMode, letter: VariantLetter) -> Option<TextureHandle> {
        self.textures
            .iter()
            .find(|(k, _)| *k == (mode, letter))
            .map(|(_, t)| t.clone())
    }

    fn clear(&mut self) {
        self.version = None;
        self.theme = None;
        self.textures.clear();
    }
}

impl ThemePage {
    /// Abre a página no tema `active`; se ele não resolve, no padrão.
    pub fn new(catalog: &ThemeCatalog, active: &str, menu: &[MenuItem]) -> Self {
        let draft = ThemeDraft::new(catalog, active)
            .or_else(|_| ThemeDraft::new(catalog, toolbox_core::theme::DEFAULT_THEME))
            .unwrap_or_else(|_| ThemeDraft::from_theme(Theme::toolbox()));
        let sample = Sample::from_menu(menu);
        let mut preview = Preview::new(sample.clone());
        preview.set_live(true);
        // O que o tema ativo ignorou (ex.: `[animation]` sob versões) fica visível desde o início.
        let status = draft.theme().warnings.join(" ");
        Self {
            draft,
            mode: Mode::Simple,
            fields: toml::Value::Table(toml::Table::new()),
            generation: 0,
            fields_generation: None,
            draft_version: 0,
            preview,
            scene: Scene::Open,
            sample,
            cards: None,
            status,
            filter: ThemeFilter::All,
            confirming_delete: None,
            confirming_select: None,
            confirming_restore: None,
            save_dialog: None,
            save_choice: None,
            field_error: None,
            customize: false,
            backdrop_thumbs: BackdropThumbs::default(),
            anchor: None,
            pending_count: 0,
            scope: Scope::Theme,
        }
    }

    /// Há ajustes do tema que a barra comum ainda não gravou.
    pub fn has_pending(&self) -> bool {
        self.draft.is_dirty() || self.field_error.is_some()
    }

    pub fn pending_count(&self) -> usize {
        self.pending_count
            .max(usize::from(self.field_error.is_some()))
    }

    #[cfg(test)]
    pub fn theme(&self) -> &Theme {
        self.draft.theme()
    }

    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn set_status(&mut self, status: impl Into<String>) {
        self.status = status.into();
    }

    /// O menu do usuário mudou: as prévias passam a mostrá-lo.
    pub fn set_menu(&mut self, menu: &[MenuItem]) {
        let sample = Sample::from_menu(menu);
        if sample != self.sample {
            self.backdrop_thumbs.clear();
            self.sample = sample.clone();
            self.preview.set_sample(sample);
            self.cards = None;
        }
    }

    /// Depois de gravar o tema `name`: a página passa a editá-lo, sem ajustes.
    pub fn saved(&mut self, catalog: &ThemeCatalog, name: &str) {
        self.select(catalog, name);
    }

    fn select(&mut self, catalog: &ThemeCatalog, name: &str) {
        match ThemeDraft::new(catalog, name) {
            Ok(draft) => {
                // O que o tema ignorou (ex.: `[animation]` sob versões) fica visível.
                self.status = draft.theme().warnings.join(" ");
                self.draft = draft;
                self.field_error = None;
                self.changed(Some(Scene::Open));
            }
            Err(e) => self.status = e,
        }
    }

    /// Cartão atual não apaga ajustes; trocar um rascunho exige confirmação.
    fn request_select(&mut self, catalog: &ThemeCatalog, name: &str) -> Option<Request> {
        let on = self.draft.base() == name;
        if !on {
            if self.has_pending() {
                self.confirming_select = Some(name.to_owned());
            } else {
                self.select(catalog, name);
                return Some(Request::Use(name.to_owned()));
            }
        }
        None
    }

    fn finish_selection(&mut self, catalog: &ThemeCatalog, discard: bool) -> Option<Request> {
        let name = self.confirming_select.take()?;
        if discard {
            self.select(catalog, &name);
            Some(Request::Use(name))
        } else {
            None
        }
    }

    /// Limpa o rascunho já persistido mesmo quando o catálogo não pôde ser relido.
    pub fn accept_saved(&mut self) {
        self.status.clear();
        self.draft.reset();
        self.field_error = None;
        self.changed(None);
        self.cards = None;
    }

    /// Algo mudou fora do modo Avançado; `scene` repete uma cena da prévia.
    fn changed(&mut self, scene: Option<Scene>) {
        fn leaves(value: &toml::Value) -> usize {
            match value {
                toml::Value::Table(table) => table.values().map(leaves).sum(),
                _ => 1,
            }
        }
        self.pending_count = self
            .draft
            .source(None)
            .ok()
            .and_then(|source| toml::from_str::<toml::Value>(&source).ok())
            .map_or(0, |mut value| {
                if let Some(table) = value.as_table_mut() {
                    table.remove("base");
                }
                leaves(&value)
            })
            + self.draft.inherited_count();
        self.generation += 1;
        self.draft_version += 1;
        if let Some(scene) = scene {
            self.play(scene);
        }
    }

    fn play(&mut self, scene: Scene) {
        self.scene = scene;
        self.preview.play(scene);
    }

    /// Resultado de uma edição do rascunho: erro vira aviso, sucesso limpa o aviso.
    fn edited(&mut self, result: Result<(), String>, scene: Option<Scene>) {
        match result {
            Ok(()) => {
                self.status.clear();
                self.changed(scene);
            }
            Err(e) => self.status = format!("Ajuste recusado: {e}"),
        }
    }

    /// O tema `name` foi apagado: se era o aberto, a página volta ao padrão.
    pub fn discard_deleted(&mut self, name: &str, catalog: &ThemeCatalog) {
        if self.draft.base() == name {
            self.select(catalog, toolbox_core::theme::DEFAULT_THEME);
        }
    }

    pub fn navigate_to(&mut self, anchor: &str) {
        // Os alvos da busca são ajustes da aba Simples.
        self.mode = Mode::Simple;
        self.scope = Scope::for_anchor(anchor, self.scope);
        self.anchor = Some(anchor.to_owned());
    }

    /// Antes de salvar um tema pronto é preciso perguntar: mudar ele ou salvar uma cópia.
    /// Devolve `true` (e abre a pergunta) se o salvar tem de esperar a resposta.
    pub fn ask_before_save(&mut self, catalog: &ThemeCatalog) -> bool {
        let base = self.draft.base();
        let builtin = catalog
            .names()
            .any(|(name, origin)| name == base && origin == ThemeOrigin::Builtin);
        if !builtin
            || !self.has_pending()
            || self.field_error.is_some()
            || self.save_choice.is_some()
        {
            return false;
        }
        if self.save_dialog.is_none() {
            self.save_dialog = Some(SaveDialog {
                title: self.draft.base_theme().title.clone(),
                name: None,
                problem: None,
            });
        }
        true
    }

    /// Desenha a pergunta, em qualquer página. Devolve `true` quando a pessoa escolheu e o
    /// salvar pode seguir.
    pub fn save_dialog_ui(&mut self, ctx: &egui::Context, catalog: &ThemeCatalog) -> bool {
        let Some(dialog) = &mut self.save_dialog else {
            return false;
        };
        let p = window_style::current();
        let mut choice = None;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("save-builtin-theme"))
            .frame(window_style::card_frame(&p).inner_margin(20))
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.heading(format!("Salvar as mudanças do {}?", dialog.title));
                if let Some(name) = &mut dialog.name {
                    ui.colored_label(p.muted, "Nome da cópia");
                    if widgets::labeled_text_field(ui, name, "Nome da cópia").changed() {
                        dialog.problem = None;
                    }
                } else {
                    ui.colored_label(
                        p.muted,
                        "É um tema pronto. Dá para mudar ele mesmo (e restaurar o original \
                         depois) ou guardar as mudanças numa cópia.",
                    );
                }
                if let Some(problem) = &dialog.problem {
                    ui.colored_label(p.danger_text, problem);
                }
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(name) = &dialog.name {
                        if widgets::action_button(ui, "Salvar cópia", true, 0.0).clicked() {
                            match ThemeDraft::copy_name(catalog, name) {
                                Ok(_) => choice = Some(SaveChoice::Copy(name.clone())),
                                Err(problem) => dialog.problem = Some(problem),
                            }
                        }
                    } else {
                        let change = format!("Mudar o {}", dialog.title);
                        if widgets::action_button(ui, &change, true, 0.0).clicked() {
                            choice = Some(SaveChoice::Change);
                        }
                        if widgets::action_button(ui, "Salvar como cópia", false, 0.0).clicked() {
                            dialog.name = Some(self.draft.suggested_title());
                        }
                    }
                    cancel = widgets::action_button(ui, "Cancelar", false, 0.0).clicked();
                });
            });
        let chosen = choice.is_some();
        if chosen || cancel || modal.should_close() {
            self.save_dialog = None;
        }
        if chosen {
            self.save_choice = choice;
        }
        chosen
    }

    /// O que a barra comum grava pelo rascunho: um tema pronto segue a resposta da pergunta
    /// ([`Self::ask_before_save`]); um tema do usuário é regravado no próprio arquivo
    /// ([`Self::merged_source`]).
    pub fn pending_save(&mut self, catalog: &ThemeCatalog) -> Option<PendingTheme> {
        let choice = self.save_choice.take();
        if let Some(error) = &self.field_error {
            self.status = format!("Não foi possível salvar o tema: {error}");
            return None;
        }
        let base = self.draft.base();
        if catalog
            .names()
            .any(|(name, origin)| name == base && origin == ThemeOrigin::User)
        {
            return Some(PendingTheme::Replace {
                name: base.to_owned(),
            });
        }
        match choice? {
            SaveChoice::Change => Some(PendingTheme::Override {
                name: base.to_owned(),
            }),
            SaveChoice::Copy(title) => {
                let (name, title) = match ThemeDraft::copy_name(catalog, &title) {
                    Ok(copy) => copy,
                    Err(problem) => {
                        self.status = problem;
                        return None;
                    }
                };
                match self.save_request(catalog, &name, &title, true)? {
                    Request::Save { name, source, .. } => Some(PendingTheme::New { name, source }),
                    _ => None,
                }
            }
        }
    }

    /// O arquivo que altera o tema pronto em edição, com o rascunho por cima de `existing`.
    pub fn override_source(
        &mut self,
        catalog: &ThemeCatalog,
        existing: Option<&str>,
    ) -> Option<String> {
        match self.draft.override_source(catalog, existing) {
            Ok(source) => Some(source),
            Err(e) => {
                self.status = format!("Não foi possível salvar o tema: {e}");
                None
            }
        }
    }

    /// O arquivo do tema do usuário `name` (hoje com `existing`) com o rascunho por cima.
    pub fn merged_source(
        &mut self,
        catalog: &ThemeCatalog,
        name: &str,
        existing: &str,
    ) -> Option<String> {
        match self.draft.merged_into(catalog, name, existing) {
            Ok(source) => Some(source),
            Err(e) => {
                self.status = format!("Não foi possível salvar o tema: {e}");
                None
            }
        }
    }

    /// `catalog_version` muda sempre que o catálogo muda (tema salvo): os cartões da galeria
    /// se refazem só então. `config` recebe os valores de "Todos os temas"; `kde` é o
    /// "Reduzir movimento" do KDE, lido pelo `main` ao abrir a página.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &ThemeCatalog,
        catalog_version: u64,
        config: &mut Config,
        deleted: &[String],
        kde: Option<f32>,
    ) -> Option<Request> {
        self.preview.set_kde_factor(kde);
        let mut request = None;
        let width = ui.available_width();
        if width >= WIDE {
            // Prévia parada à esquerda (~55%); só os ajustes rolam.
            self.header(ui);
            let height = ui.available_height();
            ui.horizontal_top(|ui| {
                // Entre as duas colunas entram o espaço pedido e o espaçamento entre itens.
                let spacing = ui.spacing().item_spacing.x;
                let left = ((width - COLUMN_GAP) * 0.55).floor();
                ui.allocate_ui_with_layout(
                    egui::vec2(left, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        if let Some(r) = self.preview_card(ui, config, left, height) {
                            request = Some(r);
                        }
                    },
                );
                ui.add_space((COLUMN_GAP - 2.0 * spacing).max(0.0));
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("theme-settings")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                // A sombra dura dos cartões não pode ser cortada na borda.
                                ui.set_width(ui.available_width() - 6.0);
                                if let Some(r) =
                                    self.settings(ui, catalog, catalog_version, config, deleted)
                                {
                                    request = Some(r);
                                }
                            });
                    },
                );
            });
        } else {
            // Janela estreita: a prévia vai para cima e tudo rola junto.
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width() - 6.0);
                    self.header(ui);
                    let width = ui.available_width();
                    if let Some(r) = self.preview_card(ui, config, width, width.min(340.0) + 110.0)
                    {
                        request = Some(r);
                    }
                    ui.add_space(20.0);
                    if let Some(r) = self.settings(ui, catalog, catalog_version, config, deleted) {
                        request = Some(r);
                    }
                });
        }
        request
    }

    /// A galeria e os ajustes do tema, na coluna que rola.
    fn settings(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &ThemeCatalog,
        catalog_version: u64,
        config: &mut Config,
        deleted: &[String],
    ) -> Option<Request> {
        let mut request = self.gallery(ui, catalog, catalog_version, deleted);
        ui.add_space(16.0);
        let title = format!("Ajustes do tema {}", self.draft.theme().title);
        widgets_shell::section_title(ui, &title);
        if catalog.override_of(self.draft.base()).is_some()
            && widgets::secondary_button(ui, "Restaurar o original").clicked()
        {
            self.confirming_restore = Some(self.draft.base().to_owned());
        }
        if let Some(name) = self.confirming_restore.clone() {
            match crate::confirm(
                ui.ctx(),
                "restore-theme-confirm",
                "Restaurar o original?",
                "As mudanças deste tema, salvas ou não, são apagadas. Quem usa o tema passa a \
                 ver o original.",
                "Apagar alterações",
            ) {
                Some(true) => {
                    request = Some(Request::Restore(name));
                    self.confirming_restore = None;
                }
                Some(false) => self.confirming_restore = None,
                None => {}
            }
        }
        self.controls(ui, catalog, config);
        request
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        widgets_shell::page_header(
            ui,
            "Temas",
            "Escolha um tema e ajuste o que quiser. A prévia muda na hora; o menu de verdade \
             só muda quando você salvar.",
        );
    }

    // --------------------------------------------------------------------------------------
    // Galeria
    // --------------------------------------------------------------------------------------

    fn gallery(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &ThemeCatalog,
        catalog_version: u64,
        deleted: &[String],
    ) -> Option<Request> {
        let ppp = ui.ctx().pixels_per_point();
        if self
            .cards
            .as_ref()
            .is_none_or(|g| g.catalog_version != catalog_version || g.ppp != ppp)
        {
            self.cards = Some(Gallery::new(catalog, catalog_version, ppp));
        }
        let filters = [
            (ThemeFilter::All, "Todos"),
            (ThemeFilter::Dark, "Escuros"),
            (ThemeFilter::Light, "Claros"),
            (ThemeFilter::Mine, "Meus"),
        ];
        let labels: Vec<_> = filters
            .iter()
            .map(|(filter, label)| {
                let count = self.cards.as_ref().map_or(0, |gallery| {
                    gallery
                        .cards
                        .iter()
                        .filter(|card| filter.matches(card) && !deleted.contains(&card.name))
                        .count()
                });
                format!("{label} {count}")
            })
            .collect();
        let options: Vec<_> = filters
            .iter()
            .zip(&labels)
            .map(|((filter, _), label)| (*filter, label.as_str()))
            .collect();
        widgets::segmented_wrapped(ui, "theme-filter", &mut self.filter, &options);
        let mut clicked = None;
        let mut budget = 3;
        let mut pending = false;
        ui.add_space(8.0);
        let available = ui.available_width();
        let columns = (available / 230.0).floor().clamp(1.0, 3.0);
        let width = ((available - 8.0 * (columns - 1.0)) / columns).floor();
        if let Some(gallery) = &mut self.cards {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
            let mut cards: Vec<_> = gallery
                .cards
                .iter_mut()
                .filter(|card| self.filter.matches(card) && !deleted.contains(&card.name))
                .collect();
            for row in cards.chunks_mut(columns as usize) {
                ui.horizontal(|ui| {
                    for card in row {
                        ui.push_id(&card.name, |ui| {
                            if card.thumb.is_none() {
                                if budget > 0 {
                                    budget -= 1;
                                    if let Some(image) = preview::thumbnail(
                                        &card.theme,
                                        &self.sample,
                                        36.0 / 392.0 * ppp,
                                    ) {
                                        card.thumb = Some(ui.ctx().load_texture(
                                            format!("theme:{}", card.name),
                                            image,
                                            egui::TextureOptions::LINEAR,
                                        ));
                                    }
                                } else {
                                    pending = true;
                                }
                            }
                            let response = widgets_shell::theme_row(
                                ui,
                                &card.theme,
                                card.thumb.as_ref().map(TextureHandle::id),
                                self.draft.base() == card.name,
                                width,
                                card.altered.then_some("alterado"),
                            );
                            if response.clicked() {
                                clicked = Some(card.name.clone());
                            }
                            if card.user {
                                let rect = egui::Rect::from_center_size(
                                    response.rect.right_center() - egui::vec2(18.0, 0.0),
                                    egui::vec2(24.0, 24.0),
                                );
                                if delete_button(ui, rect, &card.theme.title) {
                                    self.confirming_delete = Some(card.name.clone());
                                }
                            }
                        });
                    }
                });
            }
        }
        if pending {
            ui.ctx().request_repaint();
        }
        let mut request = None;
        if let Some(name) = clicked {
            request = self.request_select(catalog, &name);
        }
        if let Some(name) = self.confirming_delete.clone() {
            let dependents = crate::storage::theme_dependents(catalog, &name);
            if dependents.is_empty() {
                match crate::confirm(
                    ui.ctx(),
                    "delete-theme-confirm",
                    "Apagar tema?",
                    "Gavetas que usam este tema voltam ao tema geral. Dá para desfazer até salvar.",
                    "Apagar tema",
                ) {
                    Some(true) => {
                        request = Some(Request::Delete(name));
                        self.confirming_delete = None;
                    }
                    Some(false) => self.confirming_delete = None,
                    None => {}
                }
            } else if crate::confirm(
                ui.ctx(),
                "delete-theme-blocked",
                "Não dá para apagar este tema",
                &format!(
                    "{} herda deste tema; apague-o antes ou troque a base.",
                    dependents.join(", ")
                ),
                "Fechar",
            )
            .is_some()
            {
                self.confirming_delete = None;
            }
        }
        if self.confirming_select.is_some()
            && let Some(discard) = crate::confirm(
                ui.ctx(),
                "switch-theme-confirm",
                "Descartar os ajustes deste tema?",
                "Os ajustes ainda não foram salvos. Deseja descartá-los e trocar de tema?",
                "Descartar e trocar",
            )
        {
            request = self.finish_selection(catalog, discard);
        }
        request
    }

    // --------------------------------------------------------------------------------------
    // Ajustes
    // --------------------------------------------------------------------------------------

    fn controls(&mut self, ui: &mut egui::Ui, catalog: &ThemeCatalog, config: &mut Config) {
        ui.horizontal(|ui| {
            // O rótulo vai no meio da altura do trilho, que só se sabe depois de desenhá-lo.
            let (label, _) = ui.allocate_exact_size(egui::vec2(56.0, 1.0), Sense::hover());
            let rail = widgets::rail(
                ui,
                "theme-scope",
                &mut self.scope,
                &[(Scope::Theme, "Este tema"), (Scope::All, "Todos os temas")],
            );
            let p = window_style::current();
            ui.painter().text(
                egui::pos2(label.left(), rail.rect.center().y),
                egui::Align2::LEFT_CENTER,
                "Ajustar",
                egui::FontId::proportional(14.0),
                p.text,
            );
        });
        ui.add_space(12.0);
        if self.scope == Scope::All {
            self.global_controls(ui, catalog, config);
            return;
        }
        // O espaço entre cartões é só o pedido aqui.
        ui.spacing_mut().item_spacing.y = 0.0;
        widgets::underline_tabs(
            ui,
            &mut self.mode,
            &[(Mode::Simple, "Simples"), (Mode::Advanced, "Avançado")],
        );
        ui.add_space(12.0);
        match self.mode {
            Mode::Simple => {
                ui.spacing_mut().item_spacing.y = 8.0;
                self.backdrop_card(ui, catalog, config);
                self.group_restore(ui, catalog, BACKDROP_KEYS);
                ui.add_space(12.0);
                self.movement_card(ui, catalog, config);
                self.group_restore(ui, catalog, MOVEMENT_KEYS);
                ui.add_space(12.0);
                self.animation_card(ui, catalog);
                self.group_restore(ui, catalog, ANIMATION_KEYS);
                ui.add_space(12.0);
                self.appearance_card(ui, catalog);
                self.group_restore(ui, catalog, APPEARANCE_KEYS);
            }
            Mode::Advanced => self.advanced(ui, catalog),
        }
        if self.draft.is_dirty() {
            ui.add_space(12.0);
            if widgets::text_action(ui, "Desfazer ajustes do tema").clicked() {
                self.draft.reset();
                self.changed(Some(Scene::Open));
            }
        }
    }

    /// "Todos os temas": os valores globais de movimento e fundo e as preferências do menu que
    /// não têm versão por tema.
    fn global_controls(&mut self, ui: &mut egui::Ui, catalog: &ThemeCatalog, config: &mut Config) {
        let p = window_style::current();
        ui.spacing_mut().item_spacing.y = 8.0;
        widgets_shell::section_heading(ui, "Movimento", None);
        let mut looping = config.motion_loop;
        let response = widgets_shell::switch_row(
            ui,
            &mut looping,
            "Loop com o menu aberto",
            Some("Movimento contínuo enquanto o menu está aberto."),
        );
        widgets::scroll_anchor(&mut self.anchor, "loop", &response);
        if response.changed() {
            self.set_loop(catalog, config, looping);
        }
        let mut speed = config.motion_speed;
        let mut changed = false;
        let label = widgets_shell::field_line(ui, "Velocidade", |ui| {
            let chip = widgets::speed_chip(speed);
            let track = widgets::slider_with_chip(ui, &mut speed, 0.25..=1.5, chip);
            changed = track.changed();
            widgets::slider_marks(
                ui,
                track.rect,
                0.25..=1.5,
                &[(0.25, "Bem lenta"), (1.0, "Normal (1×)"), (1.5, "Rápida")],
            );
        });
        widgets::scroll_anchor(&mut self.anchor, "velocidade", &label);
        if changed {
            self.set_speed(catalog, config, speed);
        }
        let mut intensity = config.motion_intensity;
        let mut changed = false;
        let label = widgets_shell::field_line(ui, "Intensidade", |ui| {
            changed = widgets::rail(ui, "all-intensity", &mut intensity, &INTENSITIES).changed();
        });
        widgets::scroll_anchor(&mut self.anchor, "intensidade", &label);
        if changed {
            self.set_intensity(catalog, config, intensity);
        }
        let response = widgets_shell::switch_row(
            ui,
            &mut config.respect_reduced_motion,
            "Respeitar reduzir movimento do KDE",
            Some("A preferência do sistema vence as animações."),
        );
        widgets::scroll_anchor(&mut self.anchor, "reduzir", &response);
        ui.add_space(12.0);
        let title = widgets_shell::section_heading(ui, "Fundo padrão", None);
        widgets::scroll_anchor(&mut self.anchor, "padrao", &title);
        let mut mode = config.menu_backdrop;
        if widgets::rail(
            ui,
            "default-backdrop",
            &mut mode,
            &[
                (BackdropMode::Disco, "Disco"),
                (BackdropMode::Anel, "Anel"),
                (BackdropMode::Pilulas, "Só pílulas"),
            ],
        )
        .changed()
        {
            self.set_backdrop_mode(catalog, config, mode);
        }
        ui.add_space(12.0);
        widgets_shell::section_heading(ui, "Menu", None);
        let response = widgets_shell::switch_row(
            ui,
            &mut config.show_descriptions,
            "Mostrar descrições",
            Some("Uma frase explica o item em foco."),
        );
        widgets::scroll_anchor(&mut self.anchor, "descricoes", &response);
        ui.add_space(8.0);
        // O que o tema declara (salvo, herdado da origem ou no rascunho) vence estes valores.
        let own = self.draft.own_globals();
        let note = if own.is_empty() {
            "Pacote de animação, cores, forma e versões do fundo são de cada tema: escolha \
             Este tema para mudá-los."
                .to_owned()
        } else {
            format!(
                "{} tem {}: {} os valores de todos os temas.",
                self.draft.theme().title,
                own_list(&own),
                if own.len() == 1 { "vence" } else { "vencem" }
            )
        };
        ui.add(egui::Label::new(egui::RichText::new(note).size(12.0).color(p.muted)).wrap());
        if !own.is_empty() {
            let label = format!("Fazer o {} seguir todos os temas", self.draft.theme().title);
            if widgets::button_36(ui, &label, widgets::Button36Kind::Secondary)
                .on_hover_text("O tema deixa de ter esses ajustes próprios ao salvar.")
                .clicked()
            {
                let r = self.draft.follow_globals(catalog);
                self.edited(r, Some(Scene::Open));
            }
        }
    }

    /// Velocidade no escopo escolhido (de 0,25× a 1,5×).
    fn set_speed(&mut self, catalog: &ThemeCatalog, config: &mut Config, speed: f32) {
        if !speed.is_finite() {
            return;
        }
        let speed = speed.clamp(0.25, 1.5);
        match self.scope {
            Scope::All => config.motion_speed = speed,
            Scope::Theme => {
                let r = self.draft.set_speed(catalog, Some(speed));
                self.edited(r, Some(Scene::Open));
            }
        }
    }

    fn set_intensity(
        &mut self,
        catalog: &ThemeCatalog,
        config: &mut Config,
        value: MotionIntensity,
    ) {
        match self.scope {
            Scope::All => config.motion_intensity = value,
            Scope::Theme => {
                let r = self.draft.set_intensity(catalog, Some(value));
                self.edited(r, Some(Scene::Open));
            }
        }
    }

    fn set_loop(&mut self, catalog: &ThemeCatalog, config: &mut Config, on: bool) {
        match self.scope {
            Scope::All => config.motion_loop = on,
            Scope::Theme => {
                let r = self.draft.set_loop_on(catalog, Some(on));
                self.edited(r, Some(Scene::Open));
            }
        }
    }

    fn set_backdrop_mode(
        &mut self,
        catalog: &ThemeCatalog,
        config: &mut Config,
        mode: BackdropMode,
    ) {
        match self.scope {
            Scope::All => config.menu_backdrop = mode,
            Scope::Theme => {
                let r = self.draft.set_backdrop(catalog, Some(mode), None);
                self.edited(r, Some(Scene::Open));
            }
        }
    }

    /// Título da seção com quantos ajustes do grupo foram mudados.
    fn group_title(&self, ui: &mut egui::Ui, title: &str, keys: &[(&str, &str)]) -> egui::Response {
        let changed = match self.draft.override_count(keys) {
            0 => None,
            1 => Some("1 ajuste mudado".to_owned()),
            n => Some(format!("{n} ajustes mudados")),
        };
        widgets_shell::section_heading(ui, title, changed.as_deref())
    }

    /// Fim do grupo: o botão fica sempre à vista, apagado quando não há o que desfazer.
    fn group_restore(&mut self, ui: &mut egui::Ui, catalog: &ThemeCatalog, keys: &[(&str, &str)]) {
        let enabled = self.draft.override_count(keys) > 0;
        let clicked = ui
            .push_id(keys, |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    widgets::button_36(ui, RESTORE_GROUP, widgets::Button36Kind::Secondary)
                        .clicked()
                })
                .inner
            })
            .inner;
        if clicked {
            let r = self.draft.clear_overrides(catalog, keys);
            self.edited(r, Some(Scene::Open));
        }
    }

    fn backdrop_card(&mut self, ui: &mut egui::Ui, catalog: &ThemeCatalog, config: &mut Config) {
        let title = self.group_title(ui, "Fundo", BACKDROP_KEYS);
        widgets::scroll_anchor(&mut self.anchor, "fundo", &title);
        let theme = self.draft.theme().clone();
        let mut mode = config.backdrop_mode(&theme);
        if widgets::rail(
            ui,
            "backdrop-mode",
            &mut mode,
            &[
                (BackdropMode::Disco, "Disco"),
                (BackdropMode::Anel, "Anel"),
                (BackdropMode::Pilulas, "Só pílulas"),
            ],
        )
        .changed()
        {
            self.set_backdrop_mode(catalog, config, mode);
        }
        let current_letter = match mode {
            BackdropMode::Disco => theme.backdrop.disco,
            BackdropMode::Anel => theme.backdrop.anel,
            BackdropMode::Pilulas => theme.backdrop.pilulas,
        }
        .unwrap_or(VariantLetter::A);
        let ppp = ui.ctx().pixels_per_point();
        self.backdrop_thumbs.sync(self.draft_version, &theme, ppp);
        let mut picked = None;
        tile_grid(ui, &VariantLetter::ALL, 118.0, |ui, letter, size| {
            let name = toolbox_radial::backdrops::variant_name(&theme.family, mode, letter);
            let upper = letter.as_str().to_uppercase();
            let texture = self.backdrop_thumbs.get(mode, letter).or_else(|| {
                preview::backdrop_thumbnail(&theme, &self.sample, mode, letter, THUMB / 392.0 * ppp)
                    .map(|image| {
                        let t = ui.ctx().load_texture(
                            format!("backdrop:{mode:?}:{}", letter.as_str()),
                            image,
                            egui::TextureOptions::LINEAR,
                        );
                        self.backdrop_thumbs
                            .textures
                            .push(((mode, letter), t.clone()));
                        t
                    })
            });
            let label = format!("{upper} · {name}");
            let p = window_style::current();
            let response = widgets::tile_button(
                ui,
                current_letter == letter,
                &label,
                size,
                |painter, rect| {
                    let desk = egui::Rect::from_min_size(
                        rect.min + egui::vec2(6.0, 6.0),
                        egui::vec2(rect.width() - 12.0, THUMB + 8.0),
                    );
                    painter.rect_filled(desk, 6.0, preview::DESK);
                    if let Some(texture) = &texture {
                        painter
                            .with_clip_rect(desk.intersect(painter.clip_rect()))
                            .image(
                                texture.id(),
                                egui::Rect::from_center_size(
                                    desk.center(),
                                    texture.resolution_vec2() / ppp,
                                ),
                                egui::Rect::from_min_max(
                                    egui::pos2(0.0, 0.0),
                                    egui::pos2(1.0, 1.0),
                                ),
                                Color32::WHITE,
                            );
                    }
                    widgets::truncated_text(
                        painter,
                        egui::pos2(rect.center().x, desk.bottom() + 15.0),
                        rect.width() - 12.0,
                        &label,
                        12.0,
                        p.text,
                    );
                },
            );
            if response.clicked() {
                picked = Some(letter);
            }
        });
        if let Some(letter) = picked {
            let r = self.draft.set_backdrop(catalog, Some(mode), Some(letter));
            self.edited(r, Some(Scene::Open));
        }
    }

    fn movement_card(&mut self, ui: &mut egui::Ui, catalog: &ThemeCatalog, config: &mut Config) {
        self.group_title(ui, "Movimento", MOVEMENT_KEYS);
        let theme = self.draft.theme().clone();
        let mut looping = config.motion_loop_for(&theme);
        if widgets_shell::switch_row(
            ui,
            &mut looping,
            "Animação de fundo",
            Some("Continua também com só pílulas"),
        )
        .changed()
        {
            self.set_loop(catalog, config, looping);
        }
        let mut speed = config.motion_speed_for(&theme);
        let mut changed = false;
        let label = widgets_shell::field_line(ui, "Velocidade", |ui| {
            let chip = widgets::speed_chip(speed);
            let track = widgets::slider_with_chip(ui, &mut speed, 0.25..=1.5, chip);
            changed = track.changed();
            widgets::slider_marks(
                ui,
                track.rect,
                0.25..=1.5,
                &[(0.25, "Bem lenta"), (1.0, "Normal (1×)"), (1.5, "Rápida")],
            );
        });
        widgets::scroll_anchor(&mut self.anchor, "velocidade", &label);
        if changed {
            self.set_speed(catalog, config, speed);
        }
        let mut intensity = theme.motion.intensity.unwrap_or(config.motion_intensity);
        let mut changed = false;
        let label = widgets_shell::field_line(ui, "Intensidade", |ui| {
            changed = widgets::rail(ui, "theme-intensity", &mut intensity, &INTENSITIES).changed();
        });
        widgets::scroll_anchor(&mut self.anchor, "intensidade", &label);
        if changed {
            self.set_intensity(catalog, config, intensity);
        }
        ui.add(
            egui::Label::new(
                egui::RichText::new(
                    "Velocidade é o tempo; intensidade é o tamanho do movimento (quanto pula, \
                     gira, treme).",
                )
                .size(12.0)
                .color(window_style::current().muted),
            )
            .wrap(),
        );
    }

    fn animation_card(&mut self, ui: &mut egui::Ui, catalog: &ThemeCatalog) {
        let title = self.group_title(ui, "Animação", ANIMATION_KEYS);
        widgets::scroll_anchor(&mut self.anchor, "pacote", &title);
        let variants = self.draft.variants().to_vec();
        let packs: Vec<_> = (0..variants.len())
            .filter_map(VariantLetter::from_index)
            .collect();
        let current = self.draft.pack();
        let mut picked = None;
        tile_grid(ui, &packs, 56.0, |ui, letter, size| {
            let Some(variant) = variants
                .iter()
                .enumerate()
                .find(|(i, _)| VariantLetter::from_index(*i) == Some(letter))
                .map(|(_, v)| v)
            else {
                return;
            };
            let label = format!("{} · {}", letter.as_str().to_uppercase(), variant.name);
            let movements = format!(
                "{} · {} · {}",
                Moment::Open.movement(variant),
                Moment::Select.movement(variant),
                Moment::Close.movement(variant)
            );
            let p = window_style::current();
            let response =
                widgets::tile_button(ui, current == letter, &label, size, |painter, rect| {
                    for (y, text, font, color) in [
                        (-9.0, &label, 13.0, p.text),
                        (10.0, &movements, 11.0, p.muted),
                    ] {
                        widgets::truncated_text(
                            painter,
                            rect.center() + egui::vec2(0.0, y),
                            rect.width() - 12.0,
                            text,
                            font,
                            color,
                        );
                    }
                });
            if response.clicked() {
                picked = Some(letter);
            }
        });
        if let Some(letter) = picked {
            let r = self.draft.set_pack(catalog, letter);
            self.edited(r, Some(Scene::Open));
        }
        widgets::disclosure_row(ui, "Personalizar por momento", &mut self.customize);
        if self.customize {
            for moment in Moment::ALL {
                caption(ui, moment.label());
                let mut letter = moment.get(&self.draft.letters());
                let options: Vec<_> = self
                    .draft
                    .variants()
                    .iter()
                    .enumerate()
                    .filter_map(|(i, v)| Some((VariantLetter::from_index(i)?, moment.movement(v))))
                    .collect();
                if widgets::rail(ui, ("moment", moment.key()), &mut letter, &options).changed() {
                    let r = self.draft.set_moment(catalog, moment, letter);
                    self.edited(r, Some(Scene::Open));
                }
            }
        }
    }

    fn appearance_card(&mut self, ui: &mut egui::Ui, catalog: &ThemeCatalog) {
        self.group_title(ui, "Aparência", APPEARANCE_KEYS);
        let base = self.draft.base_theme().clone();
        let theme = self.draft.theme().clone();

        let mut accent = None;
        widgets_shell::field_line(ui, "Cor principal", |ui| {
            accent = swatches(
                ui,
                base.palette.accent,
                &ACCENTS,
                theme.palette.accent,
                true,
                "Cor original do tema",
            );
        });
        if let Some(color) = accent {
            let r = self.draft.set_color(catalog, PaletteKey::Accent, color);
            self.edited(r, None);
        }

        let mut background = None;
        widgets_shell::field_line(ui, "Cor de fundo", |ui| {
            background = swatches(
                ui,
                base.palette.background,
                &BACKGROUNDS,
                theme.palette.background,
                false,
                "Fundo original do tema",
            );
        });
        if let Some(color) = background {
            let r = self.draft.set_color(catalog, PaletteKey::Background, color);
            self.edited(r, None);
        }

        let mut shape = theme.item.shape.values().first().copied();
        let shapes: Vec<_> = SHAPES.iter().map(|(s, l)| (Some(*s), *l)).collect();
        let mut changed = false;
        widgets_shell::field_line(ui, "Forma do item", |ui| {
            changed = widgets::rail(ui, "theme-shape", &mut shape, &shapes).changed();
        });
        if changed && let Some(shape) = shape {
            let r = self.draft.set_shape(catalog, shape);
            self.edited(r, Some(Scene::Open));
        }

        let mut families: Vec<&str> = toolbox_radial::embedded_font_families().collect();
        families.dedup();
        let options: Vec<_> = families.iter().map(|f| (*f, *f)).collect();
        let mut family = families
            .iter()
            .copied()
            .find(|f| *f == theme.font.family)
            .unwrap_or("");
        let mut changed = false;
        widgets_shell::field_line(ui, "Fonte", |ui| {
            changed = widgets::rail(ui, "theme-font", &mut family, &options).changed();
        });
        if changed {
            let r = self.draft.set_font(catalog, family);
            self.edited(r, None);
        }
    }

    // --------------------------------------------------------------------------------------
    // Prévia
    // --------------------------------------------------------------------------------------

    /// O cartão da prévia: nome do tema, "Prévia ao vivo · velocidade · intensidade", Repetir e
    /// Testar na tela, e o palco com o menu animando. `height` é a altura que a coluna tem; o
    /// palco não passa de quadrado.
    fn preview_card(
        &mut self,
        ui: &mut egui::Ui,
        config: &Config,
        width: f32,
        height: f32,
    ) -> Option<Request> {
        let p = window_style::current();
        // Só com a janela à vista e em foco: minimizada ou atrás de outra, nada de quadros.
        let visible = ui
            .ctx()
            .input(|i| i.focused && i.viewport().minimized != Some(true));
        let theme = self.draft.theme().clone();
        let speed = config.motion_speed_for(&theme);
        let intensity = theme.motion.intensity.unwrap_or(config.motion_intensity);
        let intensity = INTENSITIES
            .iter()
            .find(|(i, _)| *i == intensity)
            .map_or("", |(_, label)| label)
            .to_lowercase();
        let status = format!(
            "Prévia ao vivo · {} · {intensity}",
            widgets::speed_chip(speed)
        );
        let mut request = None;
        // A sombra dura do cartão fica dentro da coluna.
        let outer = width - 6.0;
        let card = window_style::card_frame(&p)
            .inner_margin(egui::Margin {
                left: 18,
                right: 18,
                top: 14,
                bottom: 18,
            })
            .show(ui, |ui| {
                let inner = outer - 36.0 - 2.0 * p.border_width;
                ui.set_width(inner);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        let mut title = egui::text::LayoutJob::simple_singleline(
                            theme.title.clone(),
                            egui::FontId::new(24.0, egui::FontFamily::Name(p.font_title.into())),
                            p.text,
                        );
                        title.wrap.max_rows = 1;
                        title.wrap.max_width = (inner - 260.0).max(120.0);
                        title.wrap.break_anywhere = true;
                        ui.label(title);
                        ui.horizontal(|ui| {
                            let (dot, _) =
                                ui.allocate_exact_size(egui::vec2(8.0, 14.0), Sense::hover());
                            ui.painter().circle_filled(dot.center(), 4.0, p.accent_2);
                            ui.label(
                                egui::RichText::new(&status)
                                    .size(12.0)
                                    .strong()
                                    .color(p.muted),
                            );
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::button_36(ui, "Repetir", widgets::Button36Kind::Primary)
                            .on_hover_text("Recomeça a animação da prévia")
                            .clicked()
                        {
                            self.play(Scene::Open);
                        }
                        if widgets::button_36(
                            ui,
                            "Testar na tela",
                            widgets::Button36Kind::Secondary,
                        )
                        .on_hover_text(
                            "Abre o menu de verdade com este tema por 5 segundos. Nenhuma \
                                 ação é executada.",
                        )
                        .clicked()
                        {
                            match self.draft.test_source(&self.draft.theme().title, config) {
                                Ok(source) => request = Some(Request::Test(source)),
                                Err(e) => self.status = e,
                            }
                        }
                    });
                });
                ui.add_space(12.0);
                let stage_h = (height - 110.0).clamp(240.0, inner.max(240.0));
                self.preview.ui(
                    ui,
                    (self.draft.theme(), self.draft_version),
                    config,
                    egui::vec2(inner, stage_h),
                    visible,
                );
            });
        card.response
            .widget_info(|| egui::WidgetInfo::labeled(Role::Group, true, "Prévia ao vivo"));
        request
    }

    // --------------------------------------------------------------------------------------
    // Formulário
    // --------------------------------------------------------------------------------------

    fn advanced(&mut self, ui: &mut egui::Ui, catalog: &ThemeCatalog) {
        if self.fields_generation != Some(self.generation) {
            // Sem `[animation]`: o movimento legado não se edita aqui.
            self.fields = self.draft.fields();
            self.fields_generation = Some(self.generation);
        }
        ui.add(
            egui::Label::new(
                egui::RichText::new(
                    "Todos os detalhes do tema. Mudar uma cor da paleta muda tudo o que aponta \
                     para ela.",
                )
                .size(12.0)
                .color(window_style::current().muted),
            )
            .wrap(),
        );
        // O formulário genérico já esconde `motion.variant`: as versões são do tema de origem.
        if theme_fields(ui, "Tema", &mut self.fields) {
            self.apply_fields(catalog);
        }
    }

    fn apply_fields(&mut self, catalog: &ThemeCatalog) {
        match self.draft.set_fields(catalog, &self.fields) {
            Ok(()) => {
                self.field_error = None;
                self.status.clear();
                self.changed(Some(Scene::Open));
                self.fields_generation = Some(self.generation);
            }
            Err(error) => {
                self.status = format!("Ajuste recusado: {error}");
                self.field_error = Some(error);
            }
        }
    }

    fn save_request(
        &mut self,
        catalog: &ThemeCatalog,
        name: &str,
        title: &str,
        then_use: bool,
    ) -> Option<Request> {
        match self.draft.saved_source(catalog, name, title) {
            Ok(source) => Some(Request::Save {
                name: name.to_owned(),
                source,
                then_use,
            }),
            Err(e) => {
                self.status = format!("Não foi possível salvar o tema: {e}");
                None
            }
        }
    }
}

/// "intensidade própria", "velocidade própria e loop próprio": os ajustes do tema que vencem
/// os de todos os temas, com o gênero de cada um.
fn own_list(labels: &[&str]) -> String {
    let words: Vec<String> = labels
        .iter()
        .map(|l| match *l {
            "velocidade" | "intensidade" => format!("{l} própria"),
            other => format!("{other} próprio"),
        })
        .collect();
    match words.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} e {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// Lixeira de um tema do usuário, sobre a linha dele.
fn delete_button(ui: &mut egui::Ui, rect: egui::Rect, title: &str) -> bool {
    let label = format!("Apagar tema {title}");
    let trash = ui.interact(rect, ui.scope_id().with("delete-theme"), Sense::click());
    trash.widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, &label));
    let p = window_style::current();
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, p.surface);
    let stroke = Stroke::new(1.5, p.danger_text);
    painter.rect_stroke(
        rect.shrink2(egui::vec2(7.0, 6.0))
            .translate(egui::vec2(0.0, 2.0)),
        1.0,
        stroke,
        egui::StrokeKind::Inside,
    );
    painter.line_segment(
        [
            rect.min + egui::vec2(5.0, 6.0),
            rect.min + egui::vec2(19.0, 6.0),
        ],
        stroke,
    );
    painter.line_segment(
        [
            rect.min + egui::vec2(10.0, 4.0),
            rect.min + egui::vec2(14.0, 4.0),
        ],
        stroke,
    );
    trash.on_hover_text(label).clicked()
}

/// Os cartões da galeria para uma versão do catálogo e uma escala da tela.
struct Gallery {
    catalog_version: u64,
    ppp: f32,
    cards: Vec<Card>,
}

struct Card {
    name: String,
    user: bool,
    /// Tema pronto com mudanças do usuário.
    altered: bool,
    /// Resolvido uma vez; o cartão usa o título e o fundo, a miniatura usa o resto.
    theme: Theme,
    thumb: Option<TextureHandle>,
}

impl Gallery {
    /// Resolve cada tema uma vez: prontos primeiro (o padrão à frente), depois os do usuário.
    /// Um tema que não resolve fica de fora.
    fn new(catalog: &ThemeCatalog, catalog_version: u64, ppp: f32) -> Self {
        let mut names: Vec<(String, bool)> = catalog
            .names()
            .map(|(n, o)| (n.to_owned(), o == toolbox_core::theme::ThemeOrigin::User))
            .collect();
        names.sort_by_key(|(n, user)| (*user, n != toolbox_core::theme::DEFAULT_THEME));
        let cards = names
            .into_iter()
            .filter_map(|(name, user)| {
                let theme = catalog.resolve(&name).ok()?;
                Some(Card {
                    altered: catalog.override_of(&name).is_some(),
                    name,
                    user,
                    theme,
                    thumb: None,
                })
            })
            .collect();
        Self {
            catalog_version,
            ppp,
            cards,
        }
    }
}

fn color32(rgba: Rgba) -> Color32 {
    let [r, g, b] = rgba.rgb();
    Color32::from_rgb(r, g, b)
}

/// Tabelas (e listas com tabelas) ganham seção própria, fora da seção de quem as contém.
fn is_group(value: &toml::Value) -> bool {
    match value {
        toml::Value::Table(_) => true,
        toml::Value::Array(values) => values.iter().any(is_group),
        _ => false,
    }
}

/// Editor de campos com os controles da janela, sem combos ou caixas padrão: uma seção por
/// tabela, com uma linha por campo.
fn theme_fields(ui: &mut egui::Ui, key: &str, value: &mut toml::Value) -> bool {
    let mut changed = false;
    ui.push_id(key, |ui| match value {
        toml::Value::Table(table) => {
            if table.values().any(|v| !is_group(v)) {
                ui.add_space(12.0);
                widgets_shell::group(ui, crate::label(key), |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (key, value) in table.iter_mut().filter(|(_, v)| !is_group(v)) {
                        changed |= field_rows(ui, key, value);
                    }
                });
            }
            for (key, value) in table.iter_mut().filter(|(_, v)| is_group(v)) {
                changed |= theme_fields(ui, key, value);
            }
        }
        toml::Value::Array(values) => {
            for (i, value) in values.iter_mut().enumerate() {
                changed |= theme_fields(ui, &format!("{key} {i}"), value);
            }
        }
        _ => {}
    });
    changed
}

/// As linhas de um campo simples (uma por item, nas listas).
fn field_rows(ui: &mut egui::Ui, key: &str, value: &mut toml::Value) -> bool {
    let mut changed = false;
    let label = crate::label(key).to_owned();
    ui.push_id(key, |ui| match value {
        toml::Value::Array(values) => {
            for (i, value) in values.iter_mut().enumerate() {
                changed |= field_rows(ui, &format!("{key} {i}"), value);
            }
        }
        toml::Value::Boolean(on) => {
            widgets::form_row(ui, &label, |ui| {
                let response = widgets::switch(ui, on, "", None);
                // O rótulo é desenhado pela linha: o interruptor leva o nome dele.
                response
                    .widget_info(|| egui::WidgetInfo::selected(Role::CheckBox, true, *on, &label));
                changed |= response.changed();
            });
        }
        toml::Value::String(text) => {
            changed |= widgets::form_row(ui, &label, |ui| {
                widgets::labeled_text_field(ui, text, &label).changed()
            });
        }
        toml::Value::Integer(number) => {
            let mut text = number.to_string();
            if widgets::form_row(ui, &label, |ui| {
                widgets::labeled_text_field(ui, &mut text, &label).changed()
            }) && let Ok(parsed) = text.parse()
            {
                *number = parsed;
                changed = true;
            }
        }
        toml::Value::Float(number) => {
            let mut text = number.to_string();
            if widgets::form_row(ui, &label, |ui| {
                widgets::labeled_text_field(ui, &mut text, &label).changed()
            }) && let Ok(parsed) = text.parse::<f64>()
                && parsed.is_finite()
            {
                *number = parsed;
                changed = true;
            }
        }
        toml::Value::Table(_) | toml::Value::Datetime(_) => {}
    });
    changed
}

/// Cartões em grade de tamanho fixo: 4 colunas quando cabem, senão 2.
fn tile_grid(
    ui: &mut egui::Ui,
    letters: &[VariantLetter],
    height: f32,
    mut add: impl FnMut(&mut egui::Ui, VariantLetter, egui::Vec2),
) {
    const GAP: f32 = 8.0;
    let available = ui.available_width();
    let columns: usize = if available >= 4.0 * 100.0 + 3.0 * GAP {
        4
    } else {
        2
    };
    let width = ((available - GAP * (columns as f32 - 1.0)) / columns as f32).floor();
    for row in letters.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for letter in row {
                ui.push_id(letter.as_str(), |ui| {
                    add(ui, *letter, egui::vec2(width, height));
                });
            }
        });
    }
}

/// Fileira de amostras de cor (a original do tema primeiro) e um seletor livre. Devolve a cor
/// escolhida, se mudou.
fn swatches(
    ui: &mut egui::Ui,
    original: Rgba,
    presets: &[&str],
    current: Rgba,
    round: bool,
    original_label: &str,
) -> Option<Rgba> {
    let p = window_style::current();
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        let colors = std::iter::once((original, original_label.to_owned())).chain(
            presets
                .iter()
                .filter_map(|hex| Rgba::parse(hex).ok())
                .filter(|c| c.rgb() != original.rgb())
                .map(|c| (c, format!("Cor {c}"))),
        );
        for (color, label) in colors {
            let (rect, response) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), Sense::click());
            let on = current.rgb() == color.rgb();
            let painter = ui.painter();
            let radius = if round { 15 } else { 8 };
            painter.rect(
                rect.shrink(2.0),
                CornerRadius::same(radius),
                color32(color),
                Stroke::new(1.0, p.border),
                egui::StrokeKind::Inside,
            );
            if on {
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(radius + 2),
                    Stroke::new(2.0, p.accent_ink),
                    egui::StrokeKind::Inside,
                );
            }
            if response.hovered() {
                painter.rect_filled(
                    rect,
                    CornerRadius::same(radius + 2),
                    window_style::hover_overlay(&p),
                );
            }
            if response.has_focus() {
                painter.rect_stroke(
                    rect.expand(2.0),
                    CornerRadius::same(radius + 4),
                    window_style::focus_stroke(&p),
                    egui::StrokeKind::Inside,
                );
            }
            response.widget_info(|| egui::WidgetInfo::selected(Role::Button, true, on, &label));
            let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.clicked() && !on {
                picked = Some(color);
            }
        }
    });
    picked
}

#[cfg(test)]
mod phase6_tests {
    use super::*;
    #[test]
    fn controls_count_changes_and_failed_save_keeps_them() {
        let catalog = toolbox_radial::builtin_catalog();
        let mut page = ThemePage::new(&catalog, "toolbox", &[]);
        let result = page.draft.set_speed(&catalog, Some(0.6));
        page.edited(result, None);
        let result =
            page.draft
                .set_backdrop(&catalog, Some(BackdropMode::Anel), Some(VariantLetter::D));
        page.edited(result, None);
        assert_eq!(page.pending_count(), 3);
        assert!(
            page.ask_before_save(&catalog),
            "tema pronto: pergunta antes"
        );
        page.save_choice = Some(SaveChoice::Copy("Meu ToolBox".into()));
        let Some(PendingTheme::New { source, .. }) = page.pending_save(&catalog) else {
            panic!("rascunho válido")
        };
        assert!(source.contains("speed = 0.6"));
        assert!(source.contains("anel"));
        assert!(page.has_pending());
    }

    #[test]
    fn theme_filter_mine_lists_only_user_themes() {
        let mut catalog = toolbox_radial::builtin_catalog();
        catalog
            .add_user(
                "meu",
                r#"base = "toolbox"
title = "Meu"
"#,
            )
            .unwrap();
        let gallery = Gallery::new(&catalog, 0, 1.0);
        let names: Vec<_> = gallery
            .cards
            .iter()
            .filter(|card| ThemeFilter::Mine.matches(card))
            .map(|card| card.name.as_str())
            .collect();
        assert_eq!(names, ["meu"]);
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;
    #[test]
    fn review_dirty_theme_switch_needs_confirmation_and_ignores_current_card() {
        let catalog = toolbox_radial::builtin_catalog();
        let mut page = ThemePage::new(&catalog, "toolbox", &[]);
        let result = page.draft.set_speed(&catalog, Some(0.6));
        page.edited(result, None);
        assert!(page.request_select(&catalog, "toolbox").is_none());
        assert!(page.confirming_select.is_none());
        assert!(page.request_select(&catalog, "pixel").is_none());
        assert_eq!(page.draft.base(), "toolbox");
        assert!(page.has_pending());
        page.finish_selection(&catalog, false);
        assert_eq!(page.draft.base(), "toolbox");
        page.request_select(&catalog, "pixel");
        assert_eq!(
            page.finish_selection(&catalog, true),
            Some(Request::Use("pixel".into()))
        );
        assert_eq!(page.draft.base(), "pixel");
        assert_eq!(page.pending_count(), 0);
    }
    #[test]
    fn review_failed_catalog_reload_accepts_saved_draft() {
        let mut app =
            crate::test_settings(std::env::temp_dir().join("toolbox-review-catalog/config.toml"))
                .unwrap();
        let result = app.theme_page.draft.set_speed(&app.catalog, Some(0.6));
        app.theme_page.edited(result, None);
        assert!(app.theme_page.has_pending());
        app.finish_saved_catalog(Err(std::io::Error::other("catálogo indisponível")));
        assert!(!app.theme_page.has_pending());
        assert_eq!(app.theme_page.pending_count(), 0);
        assert!(app.status.contains("Salvo; falha ao reler temas"));
    }

    #[test]
    fn review_saving_a_user_theme_writes_its_own_file() {
        let dir = std::env::temp_dir().join(format!("toolbox-own-theme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "theme = \"meu-jellykit\"\n").unwrap();
        let file = dir.join("themes/meu-jellykit.toml");
        std::fs::write(&file, "base = \"jellykit\"\ntitle = \"Meu Jelly\"\n").unwrap();
        let mut app = crate::test_settings(path.clone()).unwrap();
        assert_eq!(app.theme_page.draft.base(), "meu-jellykit");
        let result = app.theme_page.draft.set_speed(&app.catalog, Some(0.5));
        app.theme_page.edited(result, None);
        app.save_all();
        assert!(!app.has_pending(), "{}", app.status);
        let saved: toml::Table = toml::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(saved["title"].as_str(), Some("Meu Jelly"));
        assert_eq!(saved["motion"]["speed"].as_float(), Some(0.5));
        let files = std::fs::read_dir(dir.join("themes"))
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .is_ok_and(|e| e.path().extension().is_some_and(|x| x == "toml"))
            })
            .count();
        assert_eq!(files, 1, "nenhuma cópia \"Meu Jelly 2\"");
        let config = Config::from_toml_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(config.theme, "meu-jellykit");

        // Num tema pronto, a cópia só nasce quando a pessoa a escolhe.
        std::fs::write(&path, "theme = \"pixel\"\n").unwrap();
        let mut app = crate::test_settings(path).unwrap();
        let result = app.theme_page.draft.set_speed(&app.catalog, Some(0.5));
        app.theme_page.edited(result, None);
        app.save_all();
        assert!(!dir.join("themes/meu-pixel.toml").exists());
        app.theme_page.save_choice = Some(SaveChoice::Copy("Meu Pixel".into()));
        app.save_all();
        assert!(dir.join("themes/meu-pixel.toml").exists(), "{}", app.status);

        // Mudado por fora antes do salvar: a mudança externa fica, o rascunho entra por cima.
        let mut app = crate::test_settings(dir.join("config.toml")).unwrap();
        app.theme_page.select(&app.catalog, "meu-jellykit");
        let result = app.theme_page.draft.set_speed(&app.catalog, Some(0.75));
        app.theme_page.edited(result, None);
        std::fs::write(&file, "base = \"jellykit\"\ntitle = \"Mudado\"\n").unwrap();
        app.save_all();
        let saved: toml::Table = toml::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(saved["title"].as_str(), Some("Mudado"), "{}", app.status);
        assert_eq!(saved["motion"]["speed"].as_float(), Some(0.75));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn review_invalid_theme_save_reports_error_in_global_status() {
        let mut app =
            crate::test_settings(std::env::temp_dir().join("toolbox-review-invalid/config.toml"))
                .unwrap();
        app.theme_page.fields = app.theme_page.draft.fields();
        app.theme_page.fields["palette"]["accent"] = "cor inválida".into();
        app.theme_page.apply_fields(&app.catalog);
        app.save_all();
        assert!(app.status.contains("Não foi possível salvar o tema"));
        assert!(app.has_pending());
    }

    #[test]
    fn review_advanced_counts_fields_and_invalid_draft_blocks_save() {
        let catalog = toolbox_radial::builtin_catalog();
        let mut page = ThemePage::new(&catalog, "toolbox", &[]);
        page.fields = page.draft.fields();
        page.fields
            .get_mut("motion")
            .unwrap()
            .as_table_mut()
            .unwrap()
            .insert("speed".into(), 0.6.into());
        page.apply_fields(&catalog);
        assert_eq!(page.pending_count(), 1);
        page.fields["palette"]["accent"] = "#ff0000".into();
        page.apply_fields(&catalog);
        assert_eq!(page.pending_count(), 2);
        page.fields["palette"]["accent"] = "cor inválida".into();
        page.apply_fields(&catalog);
        assert!(page.pending_save(&catalog).is_none());
        assert!(!page.status().is_empty());
        assert!(page.has_pending());
    }
}

#[cfg(test)]
mod acabamento_tests {
    use super::*;
    use crate::window_style::{BEGE, COMANDO, WindowPalette};
    use egui::accesskit::{Action, ActionRequest, Node, NodeId, TreeId};

    /// A página de verdade, quadro a quadro, com cliques e a árvore de acessibilidade.
    struct Screen {
        ctx: egui::Context,
        catalog: ThemeCatalog,
        page: ThemePage,
        config: Config,
        size: egui::Vec2,
        time: f64,
        output: egui::FullOutput,
    }

    impl Screen {
        fn new(width: f32, palette: WindowPalette) -> Self {
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::window_fonts());
            window_style::set_current(&ctx, palette);
            ctx.enable_accesskit();
            let catalog = toolbox_radial::builtin_catalog();
            let page = ThemePage::new(&catalog, "toolbox", &[]);
            let mut screen = Self {
                ctx,
                catalog,
                page,
                config: Config::default(),
                // Alta o bastante para nada do formulário Avançado ficar fora do quadro.
                size: egui::vec2(width, 14000.0),
                time: 0.0,
                output: Default::default(),
            };
            for _ in 0..8 {
                screen.run(vec![]);
            }
            screen
        }

        fn run(&mut self, events: Vec<egui::Event>) {
            self.time += 0.2;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let (page, catalog, config) = (&mut self.page, &self.catalog, &mut self.config);
            let mut output = self.ctx.run_ui(input, |ui| {
                page.ui(ui, catalog, 0, config, &[], None);
            });
            output.textures_delta.clear();
            self.output = output;
        }

        /// Um quadro novo, para a árvore vir completa.
        fn nodes(&mut self) -> Vec<(NodeId, Node)> {
            self.ctx.enable_accesskit();
            self.run(vec![]);
            self.output
                .platform_output
                .accesskit_update
                .clone()
                .map(|update| update.nodes)
                .unwrap_or_default()
        }

        fn find(&mut self, label: &str) -> Vec<(NodeId, egui::Rect)> {
            self.nodes()
                .iter()
                .filter(|(_, node)| node.label() == Some(label))
                .map(|(id, node)| (*id, bounds(node)))
                .collect()
        }

        fn one(&mut self, label: &str) -> egui::Rect {
            let found = self.find(label);
            assert!(!found.is_empty(), "sem `{label}` na tela");
            found[0].1
        }

        fn click_at(&mut self, pos: egui::Pos2) {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            self.run(vec![egui::Event::PointerMoved(pos)]);
            self.run(vec![button(true), button(false)]);
            self.run(vec![egui::Event::PointerGone]);
        }

        fn click(&mut self, label: &str) {
            let pos = self.one(label).center();
            self.click_at(pos);
        }

        fn shapes(&self) -> Vec<egui::Shape> {
            fn flat(shape: &egui::Shape, out: &mut Vec<egui::Shape>) {
                match shape {
                    egui::Shape::Vec(list) => list.iter().for_each(|s| flat(s, out)),
                    other => out.push(other.clone()),
                }
            }
            let mut out = Vec::new();
            for clipped in &self.output.shapes {
                flat(&clipped.shape, &mut out);
            }
            out
        }

        /// Textos desenhados: conteúdo, área, tamanho da fonte e cor.
        fn texts(&self) -> Vec<(String, egui::Rect, f32, Color32)> {
            self.shapes()
                .into_iter()
                .filter_map(|shape| {
                    let egui::Shape::Text(text) = shape else {
                        return None;
                    };
                    let format = &text.galley.job.sections.first()?.format;
                    let mut color = text.override_text_color.unwrap_or(format.color);
                    if color == Color32::PLACEHOLDER {
                        color = text.fallback_color;
                    }
                    Some((
                        text.galley.job.text.clone(),
                        text.visual_bounding_rect(),
                        format.font_id.size,
                        color,
                    ))
                })
                .collect()
        }
    }

    fn bounds(node: &Node) -> egui::Rect {
        let b = node.bounds().unwrap_or_default();
        egui::Rect::from_min_max(
            egui::pos2(b.x0 as f32, b.y0 as f32),
            egui::pos2(b.x1 as f32, b.y1 as f32),
        )
    }

    /// A página numa janela de altura comum (a prévia fica fixa e os ajustes rolam).
    fn window(width: f32) -> Screen {
        let mut screen = Screen::new(width, window_style::ADESIVO);
        screen.size.y = 760.0;
        for _ in 0..4 {
            screen.run(vec![]);
        }
        screen
    }

    #[test]
    fn live_preview_card_has_title_status_and_repeat_without_disc() {
        let mut screen = window(1280.0);
        screen.one("Testar na tela");
        // "Repetir" recomeça a abertura, e ela continua valendo no quadro seguinte.
        screen.page.play(Scene::Close);
        screen.click("Repetir");
        screen.run(vec![]);
        assert_eq!(screen.page.scene, Scene::Open);
        let texts = screen.texts();
        let title = texts
            .iter()
            .find(|(t, _, size, _)| t == "ToolBox" && *size >= 22.0)
            .expect("nome do tema em letra grande");
        let status = texts
            .iter()
            .find(|(t, ..)| t == "Prévia ao vivo · 1,00× · médio")
            .expect("linha de estado da prévia");
        assert!(status.1.top() >= title.1.top() - 4.0);
        // Sem o trilho de cenas antigo nem o título pequeno pintado na prévia.
        assert!(screen.find("Selecionar").is_empty());
        assert!(!texts.iter().any(|(t, ..)| t.starts_with("PRÉVIA AO VIVO")));
        assert!(
            !screen
                .shapes()
                .iter()
                .any(|s| matches!(s, egui::Shape::Circle(c) if c.radius > 100.0)),
            "sem o disco atrás da prévia"
        );
    }

    #[test]
    fn preview_left_settings_right_and_preview_on_top_when_narrow() {
        let mut wide = window(1280.0);
        let repeat = wide.one("Repetir");
        let scope = wide.one("Todos os temas");
        assert!(repeat.right() < scope.left(), "{repeat:?} {scope:?}");
        // A prévia ocupa ~55% da largura.
        let card = wide.one("Prévia ao vivo");
        assert!(
            (card.width() / 1280.0 - 0.55).abs() < 0.07,
            "{}",
            card.width()
        );
        let mut narrow = window(900.0);
        let repeat = narrow.one("Repetir");
        let scope = narrow.one("Todos os temas");
        assert!(repeat.bottom() < scope.top(), "{repeat:?} {scope:?}");
    }

    #[test]
    fn preview_stays_put_while_settings_scroll() {
        let mut screen = window(1280.0);
        let repeat = screen.one("Repetir");
        let before = screen.one("Este tema");
        let pos = egui::pos2(1100.0, 500.0);
        for _ in 0..6 {
            screen.run(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -120.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Default::default(),
                },
            ]);
        }
        for _ in 0..10 {
            screen.run(vec![]);
        }
        let after = screen.find("Este tema");
        assert!(
            after
                .first()
                .is_none_or(|(_, r)| r.top() < before.top() - 50.0),
            "os ajustes rolaram"
        );
        assert_eq!(screen.one("Repetir"), repeat, "a prévia ficou no lugar");
    }

    #[test]
    fn scope_all_themes_writes_globals_this_theme_writes_the_override() {
        let catalog = toolbox_radial::builtin_catalog();
        let mut page = ThemePage::new(&catalog, "toolbox", &[]);
        let mut config = Config::default();
        assert_eq!(page.scope, Scope::Theme);
        // Todos os temas: grava os valores globais e o tema continua sem ajustes.
        page.scope = Scope::All;
        page.set_speed(&catalog, &mut config, 0.5);
        page.set_intensity(&catalog, &mut config, MotionIntensity::Exagerado);
        page.set_loop(&catalog, &mut config, false);
        page.set_backdrop_mode(&catalog, &mut config, BackdropMode::Anel);
        assert_eq!(config.motion_speed, 0.5);
        assert_eq!(config.motion_intensity, MotionIntensity::Exagerado);
        assert!(!config.motion_loop);
        assert_eq!(config.menu_backdrop, BackdropMode::Anel);
        assert!(!page.has_pending());
        // Este tema: grava a sobrescrita do tema e não mexe no global.
        page.scope = Scope::Theme;
        page.set_speed(&catalog, &mut config, 1.25);
        page.set_intensity(&catalog, &mut config, MotionIntensity::Sutil);
        page.set_loop(&catalog, &mut config, true);
        page.set_backdrop_mode(&catalog, &mut config, BackdropMode::Pilulas);
        let theme = page.theme();
        assert_eq!(theme.motion.speed, Some(1.25));
        assert_eq!(theme.motion.intensity, Some(MotionIntensity::Sutil));
        assert_eq!(theme.motion.loop_on, Some(true));
        assert_eq!(theme.backdrop.mode, Some(BackdropMode::Pilulas));
        assert_eq!(config.motion_speed, 0.5);
        assert_eq!(config.menu_backdrop, BackdropMode::Anel);
        assert!(page.has_pending());
        // Valores fora da faixa não passam.
        page.scope = Scope::All;
        page.set_speed(&catalog, &mut config, 99.0);
        assert_eq!(config.motion_speed, 1.5);
    }

    #[test]
    fn all_themes_scope_shows_the_global_settings_only() {
        let mut screen = Screen::new(1280.0, window_style::ADESIVO);
        screen.one("Este tema");
        screen.one("Cor original do tema");
        assert!(screen.find("Respeitar reduzir movimento do KDE").is_empty());
        screen.click("Todos os temas");
        for label in [
            "Loop com o menu aberto",
            "Respeitar reduzir movimento do KDE",
            "Mostrar descrições",
            "Disco",
            "Só pílulas",
        ] {
            screen.one(label);
        }
        let texts = screen.texts();
        for words in ["Ajustar", "Velocidade", "Intensidade", "Fundo padrão"] {
            assert!(texts.iter().any(|(t, ..)| t == words), "{words}");
        }
        // Os ajustes que só existem por tema somem.
        assert!(screen.find("Cor original do tema").is_empty());
        // Clicar grava o global e deixa o tema sem ajustes.
        screen.click("Exagerado");
        screen.click("Anel");
        assert_eq!(screen.config.motion_intensity, MotionIntensity::Exagerado);
        assert_eq!(screen.config.menu_backdrop, BackdropMode::Anel);
        assert!(!screen.page.has_pending());
        screen.config.motion_speed = 1.0;
        screen.click("Este tema");
        screen.one("Cor original do tema");
    }

    #[test]
    fn all_themes_shows_saved_overrides_and_can_make_the_theme_follow_them() {
        // Pixel salvo com intensidade "Sem": com o rascunho vazio, ela ainda vence a global.
        let mut screen = Screen::new(1280.0, window_style::ADESIVO);
        let mut catalog = toolbox_radial::builtin_catalog();
        catalog
            .add_override("pixel", "[motion]\nintensity = \"sem\"\n")
            .unwrap();
        screen.page = ThemePage::new(&catalog, "pixel", &[]);
        screen.catalog = catalog;
        screen.run(vec![]);
        screen.click("Todos os temas");
        let note = |screen: &Screen| {
            screen
                .texts()
                .into_iter()
                .any(|(t, ..)| t.contains("intensidade própria"))
        };
        assert!(note(&screen), "o aviso conta o que já está salvo");
        const FOLLOW: &str = "Fazer o Pixel seguir todos os temas";
        screen.click(FOLLOW);
        screen.run(vec![]);
        assert_eq!(screen.page.theme().motion.intensity, None);
        assert!(screen.page.has_pending());
        assert!(screen.page.pending_count() >= 1);
        assert!(!note(&screen));
        assert!(screen.find(FOLLOW).is_empty());
        // A global escolhida agora chega à prévia do tema.
        screen.click("Exagerado");
        assert_eq!(
            screen.config.time_scale(screen.page.theme()),
            1.0 / screen.config.motion_speed
        );
    }

    #[test]
    fn search_anchor_picks_the_scope() {
        let catalog = toolbox_radial::builtin_catalog();
        let mut page = ThemePage::new(&catalog, "toolbox", &[]);
        for (anchor, scope) in [
            ("padrao fundo disco anel pilulas", Scope::All),
            ("reduzir movimento kde", Scope::All),
            ("loop movimento", Scope::All),
            ("pacote", Scope::Theme),
            ("fundo disco anel pilulas", Scope::Theme),
        ] {
            page.navigate_to(anchor);
            assert_eq!(page.scope, scope, "{anchor}");
        }
        // Velocidade e intensidade existem nos dois: o escopo fica.
        page.scope = Scope::All;
        page.navigate_to("velocidade");
        assert_eq!(page.scope, Scope::All);
    }

    #[test]
    fn simple_controls_visible_without_new_theme() {
        let mut screen = Screen::new(1200.0, COMANDO);
        assert!(screen.find("Novo tema").is_empty());
        for label in ["Simples", "Avançado", "Cor original do tema", "Círculo"] {
            screen.one(label);
        }
        assert!(screen.find("Destaque").is_empty());
        screen.click("Avançado");
        screen.one("Destaque");
        assert!(screen.find("Círculo").is_empty());
        screen.click("Simples");
        screen.one("Círculo");
        // A busca por um ajuste simples volta para a aba dele.
        screen.click("Avançado");
        screen.page.navigate_to("velocidade");
        screen.run(vec![]);
        screen.one("Círculo");
    }

    #[test]
    fn groups_are_sections_without_boxes() {
        let mut screen = Screen::new(1200.0, COMANDO);
        screen.run(vec![]);
        let p = window_style::current();
        let texts = screen.texts();
        let mut tops = Vec::new();
        for title in ["Fundo", "Movimento", "Animação", "Aparência"] {
            let (_, rect, ..) = texts
                .iter()
                .find(|(text, _, size, _)| text == title && *size == 15.0)
                .unwrap_or_else(|| panic!("sem o título {title}"));
            assert!(
                !screen
                    .shapes()
                    .iter()
                    .any(|s| matches!(s, egui::Shape::Rect(r)
                    if r.fill == p.surface && r.rect.contains(rect.center()))),
                "{title} dentro de uma caixa"
            );
            tops.push(rect.top());
        }
        assert!(tops.windows(2).all(|t| t[0] < t[1]), "{tops:?}");
    }

    #[test]
    fn theme_grid_rows_are_52px_and_click_selects() {
        for width in [622.0, 860.0] {
            let mut screen = Screen::new(width, BEGE);
            for name in ["Bauhaus", "Jellykit"] {
                let row = screen.one(name);
                assert_eq!(row.height(), 52.0, "{width}");
                assert!(row.right() <= width + 0.5, "{width}: {row:?}");
            }
            assert!(
                screen
                    .texts()
                    .iter()
                    .any(|t| t.0.starts_with("Ajustes do tema ") && t.2 == 15.0)
            );
            screen.click("Bauhaus");
            assert_eq!(screen.page.draft.base(), "bauhaus");
        }
    }

    #[test]
    fn theme_group_restore_always_visible_and_disabled_without_changes() {
        const LABEL: &str = "Restaurar o padrão deste grupo";
        let mut screen = Screen::new(1200.0, COMANDO);
        screen.run(vec![]);
        let disabled = |screen: &mut Screen| -> Vec<bool> {
            let mut found: Vec<_> = screen
                .nodes()
                .iter()
                .filter(|(_, node)| node.label() == Some(LABEL))
                .map(|(_, node)| (bounds(node).top(), node.is_disabled()))
                .collect();
            found.sort_by(|a, b| a.0.total_cmp(&b.0));
            found.into_iter().map(|(_, d)| d).collect()
        };
        let count =
            |screen: &Screen, text: &str| screen.texts().iter().filter(|t| t.0 == text).count();
        assert_eq!(disabled(&mut screen), [true; 4]);
        assert_eq!(count(&screen, "1 ajuste mudado"), 0);

        screen.click("Quadrado");
        assert_eq!(disabled(&mut screen), [true, true, true, false]);
        assert_eq!(count(&screen, "1 ajuste mudado"), 1);
        let result = screen.page.draft.set_speed(&screen.catalog, Some(0.6));
        screen.page.edited(result, None);
        let result = screen.page.draft.set_loop_on(&screen.catalog, Some(false));
        screen.page.edited(result, None);
        screen.run(vec![]);
        assert_eq!(disabled(&mut screen), [true, false, true, false]);
        assert_eq!(count(&screen, "2 ajustes mudados"), 1);

        // Clique de verdade no botão do grupo Movimento: volta a velocidade, deixa a forma.
        let mut buttons = screen.find(LABEL);
        buttons.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
        screen.click_at(buttons[1].1.center());
        screen.run(vec![]);
        assert_eq!(screen.page.theme().motion.speed, None);
        assert_eq!(
            screen.page.theme().item.shape.values().first(),
            Some(&toolbox_core::theme::ItemShape::Square)
        );
        assert_eq!(disabled(&mut screen), [true, true, true, false]);
        assert_eq!(count(&screen, "2 ajustes mudados"), 0);
    }

    #[test]
    fn shape_and_font_use_segmented_rail() {
        let mut screen = Screen::new(1200.0, COMANDO);
        let family = toolbox_radial::embedded_font_families().last().unwrap();
        let nodes = screen.nodes();
        for label in ["Círculo", "Quadrado", family] {
            let (_, node) = nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label))
                .unwrap_or_else(|| panic!("sem {label}"));
            assert_eq!(node.role(), egui::Role::RadioButton, "{label}");
        }
        screen.click(family);
        assert_eq!(screen.page.theme().font.family, family);
    }

    #[test]
    fn moments_are_a_collapsible_row() {
        let mut screen = Screen::new(1200.0, COMANDO);
        assert!(screen.texts().iter().all(|t| t.0 != "Pílula do ditado"));
        assert_eq!(screen.one("Personalizar por momento").height(), 36.0);
        screen.click("Personalizar por momento");
        screen.run(vec![]);
        assert!(screen.texts().iter().any(|t| t.0 == "Pílula do ditado"));
    }

    #[test]
    fn version_cards_fixed_size_with_hover_focus() {
        for width in [1400.0, 1000.0, 622.0] {
            let mut screen = Screen::new(width, COMANDO);
            let nodes = screen.nodes();
            let tiles: Vec<(NodeId, egui::Rect)> = nodes
                .iter()
                .filter(|(_, node)| {
                    node.label().is_some_and(|label| {
                        ["A · ", "B · ", "C · ", "D · "]
                            .iter()
                            .any(|start| label.starts_with(start))
                    })
                })
                .map(|(id, node)| (*id, bounds(node)))
                .collect();
            let mut tiles = tiles;
            tiles.sort_by(|a, b| {
                (a.1.top(), a.1.left())
                    .partial_cmp(&(b.1.top(), b.1.left()))
                    .unwrap()
            });
            assert!(tiles.len() >= 8, "{width}: {}", tiles.len());
            // Quatro versões do fundo e, depois, os pacotes: cada grupo de um tamanho só.
            let (versions, packs) = tiles.split_at(4);
            for group in [versions, packs] {
                for (_, rect) in group {
                    assert_eq!(rect.size(), group[0].1.size(), "{width}: {group:?}");
                    assert!(rect.right() <= width, "{width}: {rect:?}");
                }
            }
            let p = window_style::current();
            let (id, rect) = versions[1];
            screen.run(vec![egui::Event::PointerMoved(rect.center())]);
            screen.run(vec![]);
            assert_eq!(
                screen.output.platform_output.cursor_icon,
                egui::CursorIcon::PointingHand
            );
            let overlay = window_style::hover_overlay(&p);
            assert!(
                screen.shapes().iter().any(
                    |s| matches!(s, egui::Shape::Rect(r) if r.fill == overlay && r.rect == rect)
                )
            );
            screen.run(vec![
                egui::Event::PointerGone,
                egui::Event::AccessKitActionRequest(ActionRequest {
                    action: Action::Focus,
                    target_tree: TreeId::ROOT,
                    target_node: id,
                    data: None,
                }),
            ]);
            screen.run(vec![]);
            let ring = window_style::focus_stroke(&p);
            assert!(
                screen.shapes().iter().any(
                    |s| matches!(s, egui::Shape::Rect(r) if r.stroke == ring && r.rect == rect)
                )
            );
        }
    }

    #[test]
    fn theme_modals_cancel_and_confirm() {
        let mut screen = Screen::new(1200.0, COMANDO);
        screen.click("Quadrado");
        screen.click("Bauhaus");
        screen.click("Continuar editando");
        assert_eq!(screen.page.draft.base(), "toolbox");
        screen.click("Bauhaus");
        screen.click("Descartar e trocar");
        assert_eq!(screen.page.draft.base(), "bauhaus");
    }

    #[test]
    fn advanced_rows_label_left_field_right() {
        for width in [1200.0, 622.0] {
            let mut screen = Screen::new(width, COMANDO);
            screen.click("Avançado");
            screen.run(vec![]);
            // Há outros "Destaque" no formulário: o da paleta é o primeiro sob o título dela.
            let palette = screen
                .texts()
                .into_iter()
                .find(|t| t.0 == "Paleta")
                .unwrap()
                .1;
            let field = screen
                .find("Destaque")
                .into_iter()
                .map(|(_, rect)| rect)
                .filter(|rect| rect.top() > palette.top())
                .min_by(|a, b| a.top().total_cmp(&b.top()))
                .unwrap();
            assert_eq!(field.height(), 36.0);
            assert!(
                field.width() <= 220.0 && field.width() >= 100.0,
                "{field:?}"
            );
            assert!(field.right() <= width, "{field:?}");
            assert!(
                screen
                    .texts()
                    .iter()
                    .any(|(text, rect, ..)| text == "Destaque"
                        && rect.right() <= field.left()
                        && (rect.center().y - field.center().y).abs() < 4.0),
                "rótulo à esquerda de {field:?}"
            );
            screen.click_at(field.center());
            let select_all = egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            };
            screen.run(vec![select_all, egui::Event::Text("#00ff00".into())]);
            screen.run(vec![]);
            assert_eq!(screen.page.theme().palette.accent.rgb(), [0, 255, 0]);
        }
    }

    #[test]
    fn advanced_switches_keep_their_names() {
        let mut screen = Screen::new(1200.0, COMANDO);
        screen.click("Avançado");
        let nodes = screen.nodes();
        assert!(
            nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Tingir ícones")
                    && node.role() == egui::Role::CheckBox)
        );
    }

    #[test]
    fn nothing_overflows_the_window_width() {
        // 622 px é o conteúdo numa janela de 900 px.
        for width in [622.0, 940.0, 1200.0] {
            let mut screen = Screen::new(width, BEGE);
            screen.click("Personalizar por momento");
            for tab in ["Simples", "Avançado"] {
                screen.click(tab);
                for (_, node) in screen.nodes() {
                    if matches!(
                        node.role(),
                        egui::Role::Button
                            | egui::Role::RadioButton
                            | egui::Role::CheckBox
                            | egui::Role::TextInput
                    ) {
                        let rect = bounds(&node);
                        assert!(
                            rect.right() <= width + 0.5,
                            "{width} {tab} {:?}: {rect:?}",
                            node.label()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn theme_page_light_theme_has_contrast() {
        let lum = |c: Color32| {
            let linear = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
        };
        for palette in [BEGE, COMANDO] {
            let mut screen = Screen::new(1200.0, palette);
            screen.click("Quadrado");
            screen.run(vec![]);
            let texts = screen.texts();
            for title in [
                "Fundo",
                "Movimento",
                "Animação",
                "Aparência",
                "1 ajuste mudado",
                "Cor principal",
                "Personalizar por momento",
                "Testar na tela",
                "Simples",
                "Avançado",
            ] {
                let (_, _, _, color) = texts
                    .iter()
                    .find(|t| t.0 == title)
                    .unwrap_or_else(|| panic!("sem {title}"));
                for fill in [palette.surface, palette.panel] {
                    let (a, b) = (lum(*color), lum(fill));
                    let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                    assert!(contrast >= 4.5, "{title}: {contrast}");
                }
            }
        }
    }
}

#[cfg(test)]
mod builtin_save_tests {
    use std::path::PathBuf;

    use eframe::egui;
    use toolbox_core::Config;

    struct App {
        ctx: egui::Context,
        app: crate::Settings,
        dir: PathBuf,
        time: f64,
        output: egui::FullOutput,
    }

    impl App {
        fn open(name: &str, config: &str, themes: &[(&str, &str)]) -> Self {
            let dir =
                std::env::temp_dir().join(format!("toolbox-builtin-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("themes")).unwrap();
            std::fs::write(dir.join("config.toml"), config).unwrap();
            for (name, source) in themes {
                std::fs::write(dir.join(format!("themes/{name}.toml")), source).unwrap();
            }
            let app = crate::test_settings(dir.join("config.toml")).unwrap();
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::window_fonts());
            ctx.enable_accesskit();
            let mut window = Self {
                ctx,
                app,
                dir,
                time: 0.0,
                output: Default::default(),
            };
            window.frames();
            window
        }

        fn run(&mut self, events: Vec<egui::Event>) {
            self.time += 0.2;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 2400.0),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            let mut output = self.ctx.run_ui(input, |ui| {
                eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest());
            });
            output.textures_delta.clear();
            self.output = output;
        }

        fn frames(&mut self) {
            for _ in 0..3 {
                self.ctx.enable_accesskit();
                self.run(vec![]);
            }
        }

        fn find(&mut self, label: &str) -> Option<egui::Rect> {
            self.ctx.enable_accesskit();
            self.run(vec![]);
            let update = self.output.platform_output.accesskit_update.as_ref()?;
            update.nodes.iter().find_map(|(_, node)| {
                let b = (node.label() == Some(label)).then(|| node.bounds())??;
                Some(egui::Rect::from_min_max(
                    egui::pos2(b.x0 as f32, b.y0 as f32),
                    egui::pos2(b.x1 as f32, b.y1 as f32),
                ))
            })
        }

        fn click(&mut self, label: &str) {
            let pos = self
                .find(label)
                .unwrap_or_else(|| panic!("sem `{label}` na tela"))
                .center();
            self.run(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.run(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }]);
            }
            self.frames();
        }

        fn shows(&mut self, wanted: &str) -> bool {
            fn walk(shape: &egui::Shape, wanted: &str) -> bool {
                match shape {
                    egui::Shape::Vec(list) => list.iter().any(|s| walk(s, wanted)),
                    egui::Shape::Text(text) => text.galley.text() == wanted,
                    _ => false,
                }
            }
            self.run(vec![]);
            self.output.shapes.iter().any(|s| walk(&s.shape, wanted))
        }

        fn set_speed(&mut self, speed: f32) {
            let result = self
                .app
                .theme_page
                .draft
                .set_speed(&self.app.catalog, Some(speed));
            self.app.theme_page.edited(result, None);
            self.frames();
        }

        fn themes(&self) -> Vec<String> {
            let mut files: Vec<_> = std::fs::read_dir(self.dir.join("themes"))
                .unwrap()
                .filter_map(|e| {
                    let path = e.unwrap().path();
                    (path.extension()? == "toml")
                        .then(|| path.file_name().unwrap().to_string_lossy().into_owned())
                })
                .collect();
            files.sort();
            files
        }

        fn config(&self) -> Config {
            let text = std::fs::read_to_string(self.dir.join("config.toml")).unwrap();
            Config::from_toml_str(&text).unwrap()
        }

        /// O catálogo relido do disco, como o daemon o veria.
        fn speed_on_disk(&self, name: &str) -> Option<f32> {
            let (catalog, rejected) = crate::storage::catalog(&self.dir.join("themes")).unwrap();
            assert_eq!(rejected, 0);
            catalog.resolve(name).unwrap().motion.speed
        }

        fn title(&self, name: &str) -> String {
            self.app.catalog.resolve(name).unwrap().title
        }
    }

    impl Drop for App {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn saving_builtin_asks_change_or_copy() {
        let mut w = App::open("asks", "theme = \"pixel\"\n", &[]);
        let change = format!("Mudar o {}", w.title("pixel"));
        w.set_speed(0.5);
        w.click("Salvar");
        assert!(w.find(&change).is_some());
        assert!(w.find("Salvar como cópia").is_some());
        assert!(w.find("Cancelar").is_some());
        assert!(w.themes().is_empty(), "nada gravado antes de escolher");
        w.click("Cancelar");
        assert!(w.find(&change).is_none());
        assert!(w.themes().is_empty());
        assert!(w.app.has_pending(), "os ajustes continuam");
    }

    #[test]
    fn change_builtin_writes_same_name_and_overrides() {
        let mut w = App::open("change", "theme = \"pixel\"\n", &[]);
        let change = format!("Mudar o {}", w.title("pixel"));
        let original = w.speed_on_disk("pixel");
        assert_ne!(original, Some(0.5));
        w.set_speed(0.5);
        w.click("Salvar");
        w.click(&change);
        assert_eq!(w.themes(), ["pixel.toml"], "{}", w.app.status);
        assert_eq!(w.speed_on_disk("pixel"), Some(0.5));
        assert_eq!(w.config().theme, "pixel");
        assert!(!w.app.has_pending(), "{}", w.app.status);
        assert_eq!(w.app.theme_page.theme().motion.speed, Some(0.5));
        // Mudar de novo soma ao arquivo, sem criar outro.
        let result = w.app.theme_page.draft.set_font(&w.app.catalog, "Inter");
        w.app.theme_page.edited(result, None);
        w.click("Salvar");
        w.click(&change);
        assert_eq!(w.themes(), ["pixel.toml"], "{}", w.app.status);
        assert_eq!(w.speed_on_disk("pixel"), Some(0.5));
        assert_eq!(w.app.theme_page.theme().font.family, "Inter");
    }

    #[test]
    fn copy_asks_name_and_never_auto_suffixes() {
        let mut w = App::open("copy", "theme = \"pixel\"\n", &[]);
        let suggested = format!("Meu {}", w.title("pixel"));
        let file = format!("meu-{}.toml", w.title("pixel").to_lowercase());
        w.set_speed(0.5);
        w.click("Salvar");
        w.click("Salvar como cópia");
        assert!(w.shows(&suggested), "nome sugerido no campo");
        assert!(w.themes().is_empty(), "só grava depois do nome");
        w.click("Salvar cópia");
        assert_eq!(w.themes(), std::slice::from_ref(&file), "{}", w.app.status);
        assert!(!w.app.has_pending(), "{}", w.app.status);
        assert_ne!(w.speed_on_disk("pixel"), Some(0.5), "o pronto não muda");

        // Voltando ao pronto, o mesmo nome é recusado em vez de virar "… 2".
        w.app.theme_page.saved(&w.app.catalog, "pixel");
        w.app.use_theme("pixel");
        w.set_speed(0.7);
        w.click("Salvar");
        w.click("Salvar como cópia");
        w.click("Salvar cópia");
        assert!(w.shows("Já existe um tema com esse nome."));
        assert_eq!(w.themes(), [file]);
        assert!(w.app.has_pending());
    }

    #[test]
    fn restore_original_removes_override_after_confirm() {
        let mut w = App::open(
            "restore",
            "theme = \"pixel\"\n",
            &[("pixel", "[motion]\nspeed = 0.5\n")],
        );
        assert_eq!(w.app.theme_page.theme().motion.speed, Some(0.5));
        assert!(w.shows("alterado"));
        w.click("Restaurar o original");
        assert_eq!(w.themes(), ["pixel.toml"], "pede confirmação antes");
        w.click("Continuar editando");
        assert_eq!(w.themes(), ["pixel.toml"]);
        w.click("Restaurar o original");
        w.click("Apagar alterações");
        assert!(w.themes().is_empty(), "{}", w.app.status);
        assert_ne!(w.app.theme_page.theme().motion.speed, Some(0.5));
        assert!(!w.shows("alterado"));
        assert!(w.find("Restaurar o original").is_none());
        assert_eq!(w.config().theme, "pixel");
        let backups = std::fs::read_dir(w.dir.join("themes/.apagados")).unwrap();
        assert_eq!(backups.count(), 1, "o arquivo vai para o backup");
    }

    #[test]
    fn user_theme_saves_in_place_without_asking() {
        let mut w = App::open(
            "own",
            "theme = \"meu\"\n",
            &[("meu", "base = \"pixel\"\ntitle = \"Meu\"\n")],
        );
        w.set_speed(0.5);
        w.click("Salvar");
        assert!(w.find("Salvar como cópia").is_none());
        assert_eq!(w.themes(), ["meu.toml"]);
        assert_eq!(w.speed_on_disk("meu"), Some(0.5));
        assert!(!w.app.has_pending(), "{}", w.app.status);
    }

    #[test]
    fn menus_using_builtin_keep_working_after_override() {
        let config = "theme = \"pixel\"\n[clipboard]\ntheme = \"pixel\"\n";
        let mut w = App::open("menus", config, &[]);
        let change = format!("Mudar o {}", w.title("pixel"));
        w.set_speed(0.5);
        w.click("Salvar");
        w.click(&change);
        assert_eq!(w.config().theme, "pixel");
        assert_eq!(w.config().clipboard.theme, "pixel");
        assert_eq!(w.speed_on_disk("pixel"), Some(0.5));
        assert_eq!(w.app.catalog.resolve("pixel").unwrap().family, "pixel");
        // O backup leva o tema alterado.
        let backup = w.dir.join("backup.toml");
        let rejected =
            crate::export::export_file(&backup, &w.config(), &w.dir.join("themes")).unwrap();
        assert!(rejected.is_empty(), "{rejected:?}");
        let text = std::fs::read_to_string(backup).unwrap();
        assert!(text.contains("pixel = "), "{text}");
    }
}
