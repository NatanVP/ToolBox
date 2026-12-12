//! Página "Estúdio" das configurações: ferramentas (ligar, favoritas, ordem e variantes),
//! opções de fábrica, receitas e conjuntos, e o comportamento da janela do Estúdio.
//!
//! Tudo fica no rascunho até a barra comum salvar. O `studio.toml` mora ao lado do
//! `config.toml` e é regravado só no que mudou, preservando os comentários
//! ([`storage::update_studio`]). Apagar ou renomear um conjunto ou uma receita devolve um
//! [`StudioEvent`] para a janela ajustar as pílulas do menu que o abrem.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, Role, Sense, Stroke, Vec2};
use toolbox_core::action::STUDIO_NAME_MAX;
use toolbox_core::studio::{
    self, Category, OptionValues, Recipe, Step, StudioConfig, StudioOpen, ToolRef, ToolSet,
    ToolSpec,
};
use toolbox_core::{MenuItem, Rgba};

use crate::widgets_shell;
use crate::window_style::{self, WindowPalette};
use crate::{icon_cache::IconCache, storage, widgets};

/// Abas da página.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Tools,
    Factory,
    Collections,
    Behavior,
}

/// O que a página pede à janela depois de mexer em conjuntos e receitas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StudioEvent {
    /// Apagado: as pílulas que o abriam passam a abrir "Última".
    Deleted(StudioOpen),
    /// Renomeado: as pílulas seguem o nome novo.
    Renamed {
        from: StudioOpen,
        to: StudioOpen,
    },
    SetPill {
        name: String,
        on: bool,
    },
}

/// O que a leitura do `studio.toml` deixou para trás. Salvar troca listas e receitas inteiras
/// pelas do rascunho, então o que não entrou nele sumiria em silêncio: o salvar espera a
/// pessoa confirmar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoadProblem {
    None,
    /// Itens ignorados (ids que sumiram, receitas sem passos…), um por aviso.
    Ignored(usize),
    /// O arquivo não pôde ser lido ou é inválido: o rascunho partiu do padrão. Antes do
    /// primeiro salvar, o original vai para `studio.toml.bak`.
    Broken,
}

/// Arrasto de uma favorita (índice na lista).
#[derive(Clone, Copy)]
struct FavoriteDrag(usize);
/// Arrasto de uma ferramenta na ordem da categoria.
#[derive(Clone, Copy)]
struct ToolDrag(usize);
/// Arrasto de um passo ou de uma ferramenta dentro de uma receita ou de um conjunto.
#[derive(Clone)]
struct ItemDrag(StudioOpen, usize);

/// Pedido de um cartão de receita ou conjunto, aplicado depois do desenho.
enum Edit {
    DraftName(String),
    CommitRename,
    CancelRename,
    Delete,
    Duplicate,
    OpenPicker,
    ClosePicker,
    Add(ToolRef),
    Remove(usize),
    Move(usize, usize),
    SetPill(bool),
}

struct CollectionPicker {
    target: StudioOpen,
    query: String,
    selected: usize,
    focus_on_open: bool,
}

impl CollectionPicker {
    fn new(target: StudioOpen) -> Self {
        Self {
            target,
            query: String::new(),
            selected: 0,
            focus_on_open: true,
        }
    }
}

struct CollectionRename {
    target: StudioOpen,
    draft: String,
    problem: Option<String>,
    focus_on_open: bool,
}

pub struct StudioPage {
    path: PathBuf,
    /// Texto gravado do `studio.toml` (vazio se não existe).
    source: String,
    saved: StudioConfig,
    cfg: StudioConfig,
    set_icons: IconCache,
    /// Avisos da leitura (ids que sumiram, arquivo inválido).
    warnings: Vec<String>,
    load_problem: LoadProblem,
    /// A pessoa confirmou que salvar pode remover os itens ignorados (ou substituir o
    /// arquivo inválido).
    discard_ok: bool,
    /// O diálogo dessa confirmação está aberto.
    discard_prompt: bool,
    tab: Tab,
    category: Category,
    factory_query: String,
    factory_tool: &'static str,
    /// Receita ou conjunto com o seletor de ferramentas aberto, e a busca dele.
    picker: Option<CollectionPicker>,
    /// Receita ou conjunto sendo renomeado, e o nome em edição.
    renaming: Option<CollectionRename>,
    /// Identidade estável de cada cartão de receita e conjunto (não muda ao renomear).
    recipe_ids: Vec<u64>,
    set_ids: Vec<u64>,
    next_card_id: u64,
    /// Apagar à espera de confirmação: alvo e texto do aviso.
    confirm: Option<(StudioOpen, String)>,
    notice: String,
    /// Campos diferentes do salvo, refeito só quando o rascunho muda.
    changes_cache: RefCell<Option<(StudioConfig, usize)>>,
}

impl StudioPage {
    /// Lê o `studio.toml` ao lado de `config`. Ausente vale o padrão; inválido vale o
    /// padrão e vira aviso (e salvar recusa sobrescrever o arquivo).
    pub fn load(config: &Path) -> Self {
        let path = storage::studio_path(config);
        let mut warnings = Vec::new();
        let mut load_problem = LoadProblem::None;
        let source = storage::read_studio(&path).unwrap_or_else(|e| {
            warnings.push(format!("Não foi possível ler o studio.toml: {e}"));
            load_problem = LoadProblem::Broken;
            String::new()
        });
        let (cfg, problem) = read_config(&source);
        let cfg = match (cfg, load_problem) {
            (_, LoadProblem::Broken) => StudioConfig::default(),
            (Ok((cfg, found)), _) => {
                warnings.extend(found);
                load_problem = problem;
                cfg
            }
            (Err(e), _) => {
                warnings.push(e);
                load_problem = problem;
                StudioConfig::default()
            }
        };
        let mut next_card_id = 0u64;
        let recipe_ids = (0..cfg.recipes.len())
            .map(|_| {
                let id = next_card_id;
                next_card_id += 1;
                id
            })
            .collect();
        let set_ids = (0..cfg.sets.len())
            .map(|_| {
                let id = next_card_id;
                next_card_id += 1;
                id
            })
            .collect();
        Self {
            path,
            source,
            saved: cfg.clone(),
            cfg,
            set_icons: IconCache::new(),
            warnings,
            load_problem,
            discard_ok: false,
            discard_prompt: false,
            tab: Tab::Tools,
            category: Category::Text,
            factory_query: String::new(),
            factory_tool: studio::tools().first().map_or("", |t| t.id),
            picker: None,
            renaming: None,
            recipe_ids,
            set_ids,
            next_card_id,
            confirm: None,
            notice: String::new(),
            changes_cache: RefCell::new(None),
        }
    }

    /// A configuração como está no rascunho.
    pub fn config(&self) -> &StudioConfig {
        &self.cfg
    }

    pub fn has_pending(&self) -> bool {
        self.cfg != self.saved
    }

    /// Há um nome de receita ou conjunto sendo editado com texto diferente do atual.
    pub(crate) fn has_pending_rename(&self) -> bool {
        self.renaming
            .as_ref()
            .is_some_and(|rename| match &rename.target {
                StudioOpen::Set { name } | StudioOpen::Recipe { name } => {
                    rename.draft.trim() != name
                }
                _ => false,
            })
    }

    /// A aba que exibe os cartões (e o erro de renomear) está aberta.
    pub(crate) fn rename_visible(&self) -> bool {
        self.tab == Tab::Collections
    }

    fn alloc_card_id(&mut self) -> u64 {
        let id = self.next_card_id;
        self.next_card_id += 1;
        id
    }

    fn sync_card_ids(&mut self) {
        while self.recipe_ids.len() < self.cfg.recipes.len() {
            let id = self.alloc_card_id();
            self.recipe_ids.push(id);
        }
        self.recipe_ids.truncate(self.cfg.recipes.len());
        while self.set_ids.len() < self.cfg.sets.len() {
            let id = self.alloc_card_id();
            self.set_ids.push(id);
        }
        self.set_ids.truncate(self.cfg.sets.len());
    }

    /// Campos diferentes do salvo (cada favorita, ferramenta desligada, opção…).
    pub fn pending_count(&self) -> usize {
        let editing_name = usize::from(self.has_pending_rename());
        if !self.has_pending() {
            return editing_name;
        }
        if let Some((cached, count)) = &*self.changes_cache.borrow()
            && *cached == self.cfg
        {
            return count + editing_name;
        }
        let count = match (
            toml::Value::try_from(&self.saved),
            toml::Value::try_from(&self.cfg),
        ) {
            (Ok(saved), Ok(current)) => crate::changed_fields(Some(&saved), Some(&current)).max(1),
            _ => 1,
        };
        self.changes_cache.replace(Some((self.cfg.clone(), count)));
        count + editing_name
    }

    /// O que impede salvar: receita sem passos (o núcleo a descartaria ao ler) ou, com
    /// mudança pendente, itens ignorados na leitura que o salvar removeria sem a pessoa
    /// confirmar.
    pub fn save_problem(&self) -> Option<String> {
        if let Some(recipe) = self.cfg.recipes.iter().find(|r| r.steps.is_empty()) {
            return Some(format!("a receita \"{}\" não tem passos", recipe.name));
        }
        if !self.has_pending() || self.discard_ok {
            return None;
        }
        match self.load_problem {
            LoadProblem::None => None,
            LoadProblem::Ignored(n) => Some(format!(
                "o studio.toml tem {} ignorado{} na leitura, que salvar vai remover; \
                 confirme na página Estúdio",
                items(n),
                if n == 1 { "" } else { "s" }
            )),
            LoadProblem::Broken => Some(
                "o studio.toml não pôde ser lido; confirme na página Estúdio que ele pode ser \
                 substituído (o original vai para studio.toml.bak)"
                    .into(),
            ),
        }
    }

    /// A pessoa aceitou perder os itens ignorados (ou substituir o arquivo inválido).
    pub fn accept_discard(&mut self) {
        self.discard_ok = true;
        self.discard_prompt = false;
    }

    /// Grava o rascunho. Devolve o texto anterior do arquivo, para [`Self::restore`] se o
    /// resto do salvar comum falhar.
    pub fn save(&mut self) -> Result<String, String> {
        if let Some(problem) = self.save_problem() {
            return Err(format!("Falta corrigir: {problem}"));
        }
        // Arquivo inválido: guarda o original e grava do zero, já que não há o que
        // preservar com segurança dentro dele.
        let base = if self.load_problem == LoadProblem::Broken {
            let backup = storage::backup_studio(&self.path).map_err(|e| {
                format!("Não foi possível guardar uma cópia do studio.toml antes de salvar: {e}")
            })?;
            if let Some(name) = backup.as_deref().and_then(Path::file_name) {
                self.notice = format!(
                    "O studio.toml antigo foi guardado em {}.",
                    name.to_string_lossy()
                );
            }
            ""
        } else {
            self.source.as_str()
        };
        let text = storage::update_studio(base, &self.cfg)
            .map_err(|e| format!("Não foi possível salvar o Estúdio: {e}"))?;
        storage::atomic_write(&self.path, Some(&self.source), &text)
            .map_err(|e| format!("Não foi possível salvar o Estúdio: {e}"))?;
        self.saved = self.cfg.clone();
        // O arquivo agora é o rascunho: não sobrou nada ignorado.
        self.warnings.clear();
        self.load_problem = LoadProblem::None;
        self.discard_ok = false;
        Ok(std::mem::replace(&mut self.source, text))
    }

    /// Volta o arquivo ao texto `previous`; o rascunho continua como estava (pendente).
    pub fn restore(&mut self, previous: String) -> Result<(), String> {
        storage::atomic_write(&self.path, Some(&self.source), &previous)
            .map_err(|e| e.to_string())?;
        let (parsed, problem) = read_config(&previous);
        self.warnings = match &parsed {
            Ok((_, found)) => found.clone(),
            Err(e) => vec![e.clone()],
        };
        self.saved = parsed.map(|(cfg, _)| cfg).unwrap_or_default();
        // A confirmação já dada continua valendo para o mesmo arquivo de volta.
        self.discard_ok = problem != LoadProblem::None;
        self.load_problem = problem;
        self.source = previous;
        Ok(())
    }

    /// O texto da confirmação, com a lista do que a leitura ignorou.
    fn discard_text(&self) -> String {
        const SHOWN: usize = 8;
        let mut text = match self.load_problem {
            LoadProblem::Broken => "O studio.toml não pôde ser lido. Ao salvar, ele é trocado \
                pelo que está nesta página; o original fica guardado em studio.toml.bak.\n"
                .to_owned(),
            _ => format!(
                "Ao salvar, {} do studio.toml que a leitura ignorou sai do arquivo:\n",
                items(self.load_problem_count())
            ),
        };
        for warning in self.warnings.iter().take(SHOWN) {
            text.push_str("\n• ");
            text.push_str(warning);
        }
        if self.warnings.len() > SHOWN {
            text.push_str(&format!("\n… e mais {}", self.warnings.len() - SHOWN));
        }
        text
    }

    fn load_problem_count(&self) -> usize {
        match self.load_problem {
            LoadProblem::Ignored(n) => n,
            _ => 0,
        }
    }

    /// A busca da barra lateral leva à aba do ajuste.
    pub fn navigate_to(&mut self, anchor: &str) {
        self.tab = if anchor.contains("receita") || anchor.contains("conjunto") {
            Tab::Collections
        } else if anchor.contains("comportamento") {
            Tab::Behavior
        } else if anchor.contains("fabrica") {
            Tab::Factory
        } else {
            Tab::Tools
        };
    }

    // ----------------------------------------------------------------------------------
    // Ferramentas
    // ----------------------------------------------------------------------------------

    pub fn toggle_favorite(&mut self, r: ToolRef) {
        self.cfg.toggle_favorite(r);
    }

    pub fn move_favorite(&mut self, from: usize, to: usize) {
        move_in(&mut self.cfg.favorites, from, to);
    }

    pub fn set_enabled(&mut self, id: &str, on: bool) {
        self.cfg.disabled.retain(|d| d != id);
        if !on {
            self.cfg.disabled.push(id.to_owned());
        }
    }

    /// Mostra ou esconde a categoria no seletor do Estúdio.
    pub fn set_category_shown(&mut self, category: Category, shown: bool) {
        self.cfg.hidden_categories.retain(|c| *c != category);
        if !shown {
            self.cfg.hidden_categories.push(category);
        }
    }

    /// Ordem da categoria na página: a própria primeiro, depois a de fábrica. Inclui as
    /// desligadas e não põe as favoritas na frente (a janela põe).
    pub fn tool_order(&self, category: Category) -> Vec<&'static str> {
        let factory: Vec<&'static str> = studio::tools_in(category).iter().map(|t| t.id).collect();
        let mut out: Vec<&'static str> = Vec::with_capacity(factory.len());
        for id in self.cfg.order.get(&category).into_iter().flatten() {
            if let Some(found) = factory.iter().copied().find(|f| f == id)
                && !out.contains(&found)
            {
                out.push(found);
            }
        }
        for id in factory {
            if !out.contains(&id) {
                out.push(id);
            }
        }
        out
    }

    /// Move a ferramenta da posição `from` para `to` na ordem da categoria. Igual à de
    /// fábrica, a ordem própria some do arquivo.
    pub fn move_tool(&mut self, category: Category, from: usize, to: usize) {
        let mut order = self.tool_order(category);
        if !move_in(&mut order, from, to) {
            return;
        }
        let factory: Vec<&str> = studio::tools_in(category).iter().map(|t| t.id).collect();
        if order == factory {
            self.cfg.order.remove(&category);
        } else {
            self.cfg
                .order
                .insert(category, order.into_iter().map(str::to_owned).collect());
        }
    }

    // ----------------------------------------------------------------------------------
    // Opções de fábrica
    // ----------------------------------------------------------------------------------

    /// Valores que a janela usa ao abrir a ferramenta: os padrões da pessoa sobre os de fábrica.
    pub fn factory_values(&self, spec: &ToolSpec) -> OptionValues {
        self.cfg.values_for(spec)
    }

    /// Guarda só o que difere da fábrica; nada diferente, nada no arquivo.
    pub fn set_factory_values(&mut self, spec: &ToolSpec, values: OptionValues) {
        let factory = spec.default_values();
        let mine: OptionValues = values
            .into_iter()
            .filter(|(key, value)| factory.get(key).is_some_and(|d| d != value))
            .collect();
        if mine.is_empty() {
            self.cfg.defaults.remove(spec.id);
        } else {
            self.cfg.defaults.insert(spec.id.to_owned(), mine);
        }
    }

    pub fn reset_factory(&mut self, spec: &ToolSpec) {
        self.cfg.defaults.remove(spec.id);
    }

    // ----------------------------------------------------------------------------------
    // Receitas e conjuntos
    // ----------------------------------------------------------------------------------

    /// Receita nova, com nome livre ("Receita nova", "Receita nova 2"…), já com o seletor
    /// de passos aberto.
    pub fn add_recipe(&mut self) -> String {
        let _ = self.commit_rename();
        let names: Vec<&str> = self.cfg.recipes.iter().map(|r| r.name.as_str()).collect();
        let name = fresh_name(&names, "Receita nova");
        self.cfg.recipes.push(Recipe {
            name: name.clone(),
            steps: Vec::new(),
        });
        let id = self.alloc_card_id();
        self.recipe_ids.push(id);
        self.picker = Some(CollectionPicker::new(StudioOpen::Recipe {
            name: name.clone(),
        }));
        name
    }

    pub fn add_set(&mut self) -> String {
        let _ = self.commit_rename();
        let names: Vec<&str> = self.cfg.sets.iter().map(|s| s.name.as_str()).collect();
        let name = fresh_name(&names, "Conjunto novo");
        self.cfg.sets.push(ToolSet::new(name.clone(), Vec::new()));
        let id = self.alloc_card_id();
        self.set_ids.push(id);
        self.picker = Some(CollectionPicker::new(StudioOpen::Set {
            name: name.clone(),
        }));
        name
    }

    /// Renomeia. `Ok(None)` quando o nome não muda; nome vazio, repetido, longo demais ou
    /// com caracteres de controle é recusado com o motivo.
    pub fn rename(
        &mut self,
        target: &StudioOpen,
        new: &str,
    ) -> Result<Option<StudioEvent>, String> {
        let new = new.trim();
        if new.is_empty() {
            return Err("O nome não pode ficar vazio.".into());
        }
        if new.len() > STUDIO_NAME_MAX {
            return Err(format!("Nome longo demais (até {STUDIO_NAME_MAX} bytes)."));
        }
        if new.chars().any(char::is_control) {
            return Err("O nome não pode ter caracteres de controle.".into());
        }
        let to = match target {
            StudioOpen::Set { name } if name == new => return Ok(None),
            StudioOpen::Recipe { name } if name == new => return Ok(None),
            StudioOpen::Set { name } => {
                if self.cfg.set(new).is_some() {
                    return Err("Já existe um conjunto com esse nome.".into());
                }
                let set = self
                    .cfg
                    .sets
                    .iter_mut()
                    .find(|s| &s.name == name)
                    .ok_or("Conjunto não encontrado.")?;
                set.name = new.to_owned();
                StudioOpen::Set { name: new.into() }
            }
            StudioOpen::Recipe { name } => {
                if self.cfg.recipe(new).is_some() {
                    return Err("Já existe uma receita com esse nome.".into());
                }
                let recipe = self
                    .cfg
                    .recipes
                    .iter_mut()
                    .find(|r| &r.name == name)
                    .ok_or("Receita não encontrada.")?;
                recipe.name = new.to_owned();
                let (old, renamed) = (ToolRef::recipe(name), ToolRef::recipe(new));
                for item in self.cfg.sets.iter_mut().flat_map(|s| s.tools.iter_mut()) {
                    if *item == old {
                        *item = renamed.clone();
                    }
                }
                StudioOpen::Recipe { name: new.into() }
            }
            StudioOpen::Last | StudioOpen::Category { .. } => return Ok(None),
        };
        if let Some(picker) = self.picker.as_mut().filter(|state| &state.target == target) {
            picker.target = to.clone();
            picker.focus_on_open = true;
        }
        if let Some(rename) = self
            .renaming
            .as_mut()
            .filter(|state| &state.target == target)
        {
            rename.target = to.clone();
        }
        Ok(Some(StudioEvent::Renamed {
            from: target.clone(),
            to,
        }))
    }

    /// Aplica o nome em edição ao rascunho e mantém o erro junto ao campo, se houver.
    pub(crate) fn commit_rename(&mut self) -> Result<Option<StudioEvent>, String> {
        let Some(rename) = &self.renaming else {
            return Ok(None);
        };
        let (target, draft) = (rename.target.clone(), rename.draft.clone());
        match self.rename(&target, &draft) {
            Ok(event) => {
                self.renaming = None;
                Ok(event)
            }
            Err(problem) => {
                if let Some(rename) = &mut self.renaming {
                    rename.problem = Some(problem.clone());
                }
                Err(problem)
            }
        }
    }

    /// Pede confirmação para apagar `target`, avisando quantas pílulas do menu (`uses`)
    /// passarão a abrir "Última".
    pub fn request_delete(&mut self, target: StudioOpen, uses: usize) {
        let (what, name) = match &target {
            StudioOpen::Set { name } => ("O conjunto", name),
            StudioOpen::Recipe { name } => ("A receita", name),
            StudioOpen::Last | StudioOpen::Category { .. } => return,
        };
        let text = match uses {
            0 => format!("{what} \"{name}\" sai do Estúdio quando você salvar."),
            1 => format!(
                "{what} \"{name}\" está em 1 pílula do menu. Ela continua funcionando, mas \
                 passa a abrir a última categoria usada."
            ),
            n => format!(
                "{what} \"{name}\" está em {n} pílulas do menu. Elas continuam funcionando, \
                 mas passam a abrir a última categoria usada."
            ),
        };
        self.confirm = Some((target, text));
    }

    /// O aviso do apagar em espera.
    pub fn confirm_text(&self) -> Option<&str> {
        self.confirm.as_ref().map(|(_, text)| text.as_str())
    }

    pub fn cancel_delete(&mut self) {
        self.confirm = None;
    }

    /// Apaga o que estava em espera e devolve o evento para a janela ajustar o menu.
    pub fn confirm_delete(&mut self) -> Option<StudioEvent> {
        let (target, _) = self.confirm.take()?;
        self.sync_card_ids();
        match &target {
            StudioOpen::Set { name } => {
                let mut i = 0;
                while i < self.cfg.sets.len() {
                    if &self.cfg.sets[i].name == name {
                        self.cfg.sets.remove(i);
                        self.set_ids.remove(i);
                    } else {
                        i += 1;
                    }
                }
            }
            StudioOpen::Recipe { name } => {
                let mut i = 0;
                while i < self.cfg.recipes.len() {
                    if &self.cfg.recipes[i].name == name {
                        self.cfg.recipes.remove(i);
                        self.recipe_ids.remove(i);
                    } else {
                        i += 1;
                    }
                }
                let gone = ToolRef::recipe(name);
                for set in &mut self.cfg.sets {
                    set.tools.retain(|item| *item != gone);
                }
            }
            StudioOpen::Last | StudioOpen::Category { .. } => return None,
        }
        if self
            .picker
            .as_ref()
            .is_some_and(|state| state.target == target)
        {
            self.picker = None;
        }
        if self
            .renaming
            .as_ref()
            .is_some_and(|state| state.target == target)
        {
            self.renaming = None;
        }
        Some(StudioEvent::Deleted(target))
    }

    fn duplicate(&mut self, target: &StudioOpen) {
        self.sync_card_ids();
        match target {
            StudioOpen::Recipe { name } => {
                if let Some(mut copy) = self.cfg.recipe(name).cloned() {
                    let names: Vec<&str> =
                        self.cfg.recipes.iter().map(|r| r.name.as_str()).collect();
                    copy.name = copy_name(&names, name, "Cópia de receita");
                    self.cfg.recipes.push(copy);
                    let id = self.alloc_card_id();
                    self.recipe_ids.push(id);
                }
            }
            StudioOpen::Set { name } => {
                if let Some(mut copy) = self.cfg.set(name).cloned() {
                    let names: Vec<&str> = self.cfg.sets.iter().map(|s| s.name.as_str()).collect();
                    copy.name = copy_name(&names, name, "Cópia de conjunto");
                    self.cfg.sets.push(copy);
                    let id = self.alloc_card_id();
                    self.set_ids.push(id);
                }
            }
            StudioOpen::Last | StudioOpen::Category { .. } => {}
        }
    }

    /// Aplica o pedido de um cartão; devolve o evento de renomear, se houve.
    fn apply(&mut self, target: &StudioOpen, edit: Edit, uses: usize) -> Option<StudioEvent> {
        match edit {
            Edit::DraftName(draft) => {
                let event = match self.commit_rename() {
                    Ok(event) => event,
                    Err(_) => return None,
                };
                self.picker = None;
                self.renaming = Some(CollectionRename {
                    target: target.clone(),
                    draft,
                    problem: None,
                    focus_on_open: true,
                });
                return event;
            }
            Edit::SetPill(on) => {
                if let StudioOpen::Set { name } = target {
                    return Some(StudioEvent::SetPill {
                        name: name.clone(),
                        on,
                    });
                }
            }
            Edit::CommitRename => return self.commit_rename().ok().flatten(),
            Edit::CancelRename => self.renaming = None,
            Edit::Delete => self.request_delete(target.clone(), uses),
            Edit::Duplicate => self.duplicate(target),
            Edit::OpenPicker => {
                self.picker = Some(CollectionPicker::new(target.clone()));
            }
            Edit::ClosePicker => self.picker = None,
            Edit::Add(r) => match target {
                StudioOpen::Recipe { name } => {
                    let step = step_for(&self.cfg, &r);
                    if let (Some(recipe), Some(step)) =
                        (self.cfg.recipes.iter_mut().find(|x| &x.name == name), step)
                    {
                        recipe.steps.push(step);
                    }
                }
                StudioOpen::Set { name } => {
                    if let Some(set) = self.cfg.sets.iter_mut().find(|x| &x.name == name)
                        && !set.tools.contains(&r)
                    {
                        set.tools.push(r);
                    }
                }
                StudioOpen::Last | StudioOpen::Category { .. } => {}
            },
            Edit::Remove(i) => match target {
                StudioOpen::Recipe { name } => {
                    if let Some(recipe) = self.cfg.recipes.iter_mut().find(|x| &x.name == name)
                        && i < recipe.steps.len()
                    {
                        recipe.steps.remove(i);
                    }
                }
                StudioOpen::Set { name } => {
                    if let Some(set) = self.cfg.sets.iter_mut().find(|x| &x.name == name)
                        && i < set.tools.len()
                    {
                        set.tools.remove(i);
                    }
                }
                StudioOpen::Last | StudioOpen::Category { .. } => {}
            },
            Edit::Move(from, to) => match target {
                StudioOpen::Recipe { name } => {
                    if let Some(recipe) = self.cfg.recipes.iter_mut().find(|x| &x.name == name) {
                        move_in(&mut recipe.steps, from, to);
                    }
                }
                StudioOpen::Set { name } => {
                    if let Some(set) = self.cfg.sets.iter_mut().find(|x| &x.name == name) {
                        move_in(&mut set.tools, from, to);
                    }
                }
                StudioOpen::Last | StudioOpen::Category { .. } => {}
            },
        }
        None
    }

    // ----------------------------------------------------------------------------------
    // Desenho
    // ----------------------------------------------------------------------------------

    /// Desenha a página. `menu` conta as pílulas que abrem cada conjunto ou receita.
    pub fn ui(&mut self, ui: &mut egui::Ui, menu: &[MenuItem]) -> Vec<StudioEvent> {
        let p = window_style::current();
        let mut events = Vec::new();
        widgets_shell::page_header(
            ui,
            "Estúdio",
            "Ferramentas, padrões, receitas e conjuntos da janela do Estúdio.",
        );
        let can_discard = self.load_problem != LoadProblem::None && !self.discard_ok;
        if !self.warnings.is_empty() || can_discard {
            warning_frame().show(ui, |ui| {
                for warning in &self.warnings {
                    ui.colored_label(p.danger_text, warning);
                }
                if can_discard {
                    let label = match self.load_problem {
                        LoadProblem::Broken => "Substituir o studio.toml ao salvar…",
                        _ => "Remover os itens ignorados ao salvar…",
                    };
                    if widgets::secondary_button(ui, label).clicked() {
                        self.discard_prompt = true;
                    }
                }
            });
        }
        if self.discard_prompt {
            let (heading, action) = match self.load_problem {
                LoadProblem::Broken => ("Substituir o studio.toml?", "Substituir"),
                _ => ("Remover os itens ignorados?", "Remover"),
            };
            match crate::confirm(
                ui.ctx(),
                "studio-discard",
                heading,
                &self.discard_text(),
                action,
            ) {
                Some(true) => self.accept_discard(),
                Some(false) => self.discard_prompt = false,
                None => {}
            }
        }
        ui.add_space(10.0);
        let previous_tab = self.tab;
        page_tabs(ui, &mut self.tab);
        if previous_tab == Tab::Collections && self.tab != Tab::Collections {
            events.extend(self.commit_rename().ok().flatten());
        }
        if !self.notice.is_empty() {
            ui.colored_label(p.muted, &self.notice);
        }
        ui.add_space(10.0);
        egui::ScrollArea::vertical()
            .id_salt("studio-page-scroll")
            .show(ui, |ui| match self.tab {
                Tab::Tools => self.tools_ui(ui),
                Tab::Factory => self.factory_ui(ui),
                Tab::Collections => self.collections_ui(ui, menu, &mut events),
                Tab::Behavior => self.behavior_ui(ui),
            });
        if let Some(text) = self.confirm_text().map(str::to_owned) {
            let heading = match self.confirm.as_ref().map(|(target, _)| target) {
                Some(StudioOpen::Recipe { .. }) => "Apagar a receita?",
                _ => "Apagar o conjunto?",
            };
            match collection_delete_dialog(ui.ctx(), heading, &text) {
                Some(true) => events.extend(self.confirm_delete()),
                Some(false) => self.cancel_delete(),
                None => {}
            }
        }
        events
    }

    fn tools_ui(&mut self, ui: &mut egui::Ui) {
        let p = window_style::current();
        self.favorites_ui(ui);
        ui.add_space(14.0);
        category_filter(ui, &mut self.category);
        ui.colored_label(
            p.muted,
            "Arraste para mudar a ordem na coluna, ou use Subir e Descer. Ferramentas \
             desligadas somem da janela.",
        );
        ui.add_space(4.0);

        let category = self.category;
        let order = self.tool_order(category);
        let color = category_color(category);
        list_panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut shown = !self.cfg.hidden_categories.contains(&category);
            if category_header(ui, category, color, order.len(), &mut shown) {
                self.set_category_shown(category, shown);
            }
            ui.spacing_mut().item_spacing.y = 2.0;
            let mut dropped = None;
            let mut step = None;
            let mut star = None;
            let mut enable = None;
            for (index, id) in order.iter().copied().enumerate() {
                let Some(spec) = studio::tool(id) else {
                    continue;
                };
                let drag_id = ui.make_persistent_id(("studio-tool", category, id));
                let row = widgets::drag_source(ui, drag_id, ToolDrag(index), |ui| {
                    let reference = ToolRef(id.to_owned());
                    let favorite = self.cfg.favorites.contains(&reference);
                    let enabled = !self.cfg.disabled.iter().any(|disabled| disabled == id);
                    if !enabled {
                        ui.multiply_opacity(0.5);
                    }
                    let mut on = enabled;
                    let (star_clicked, moved) =
                        tool_row(ui, spec, (index, order.len()), color, favorite, &mut on);
                    if star_clicked {
                        star = Some(reference);
                    }
                    if let Some(moved) = moved {
                        step = Some(moved);
                    }
                    if on != enabled {
                        enable = Some((id, on));
                    }
                    if !spec.variants.is_empty() {
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: 72,
                                ..egui::Margin::ZERO
                            })
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for variant in spec.variants {
                                        let reference = ToolRef(format!("{id}#{}", variant.id));
                                        let favorite = self.cfg.favorites.contains(&reference);
                                        let label =
                                            format!("Favoritar {} · {}", spec.name, variant.label);
                                        if variant_chip(ui, variant.label, &label, favorite)
                                            .clicked()
                                        {
                                            star = Some(reference);
                                        }
                                    }
                                });
                            });
                    }
                });
                if let Some(slot) = drop_slot::<ToolDrag>(ui, &row.response, index, p) {
                    dropped = Some(slot);
                }
            }
            if let Some(r) = star {
                self.toggle_favorite(r);
            }
            if let Some((id, on)) = enable {
                self.set_enabled(id, on);
            }
            if let Some((from, to)) = step.or(dropped) {
                self.move_tool(category, from, to);
            }
        });
    }

    fn favorites_ui(&mut self, ui: &mut egui::Ui) {
        let p = window_style::current();
        widgets_shell::section_title(ui, "Favoritas");
        list_panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if self.cfg.favorites.is_empty() {
                empty_favorites(ui);
                return;
            }
            let favorites = self.cfg.favorites.clone();
            let mut dropped = None;
            let mut unstar = None;
            let mut step = None;
            ui.spacing_mut().item_spacing.y = 2.0;
            for (index, reference) in favorites.iter().enumerate() {
                let label = ref_label(reference);
                let id = ui.make_persistent_id(("studio-favorite", &reference.0));
                let row = widgets::drag_source(ui, id, FavoriteDrag(index), |ui| {
                    let (rect, hovered) = list_row_frame(ui, 36.0);
                    let y = rect.center().y;
                    paint_drag_handle(ui, egui::pos2(rect.left() + 15.0, y), p.muted);

                    let star_rect = egui::Rect::from_center_size(
                        egui::pos2(rect.right() - 20.0, y),
                        Vec2::splat(24.0),
                    );
                    let star =
                        star_button(ui, star_rect, true, &format!("Tirar {label} das favoritas"));
                    if star.clicked() {
                        unstar = Some(reference.clone());
                    }
                    let arrows = egui::Rect::from_min_size(
                        star_rect.left_top() - Vec2::new(40.0, 0.0),
                        Vec2::new(32.0, 24.0),
                    );
                    if let Some(moved) = move_buttons(
                        ui,
                        arrows,
                        (index, favorites.len()),
                        &label,
                        hovered || star.has_focus(),
                    ) {
                        step = Some(moved);
                    }
                    let text_rect = egui::Rect::from_min_max(
                        rect.left_top() + Vec2::new(32.0, 0.0),
                        egui::pos2(arrows.left() - 8.0, rect.bottom()),
                    );
                    list_text(ui, text_rect, &label, 14.0, p.text);
                });
                if let Some(slot) = drop_slot::<FavoriteDrag>(ui, &row.response, index, p) {
                    dropped = Some(slot);
                }
            }
            if let Some(r) = unstar {
                self.toggle_favorite(r);
            } else if let Some((from, to)) = step.or(dropped) {
                self.move_favorite(from, to);
            }
        });
    }

    fn factory_ui(&mut self, ui: &mut egui::Ui) {
        let p = window_style::current();
        ui.colored_label(
            p.muted,
            "Os valores com que cada ferramenta abre na janela. Só o que difere da fábrica é \
             gravado.",
        );
        ui.add_space(6.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(250.0);
                widgets::search_field(ui, &mut self.factory_query, "Buscar ferramenta");
                ui.add_space(6.0);
                for spec in studio::search(&self.factory_query) {
                    let changed = self.cfg.defaults.contains_key(spec.id);
                    if list_row(ui, spec.name, self.factory_tool == spec.id, changed).clicked() {
                        self.factory_tool = spec.id;
                    }
                }
            });
            ui.add_space(16.0);
            ui.vertical(|ui| {
                let Some(spec) = studio::tool(self.factory_tool) else {
                    return;
                };
                widgets::section(ui, spec.name, |ui| {
                    ui.set_width(ui.available_width().min(460.0));
                    ui.colored_label(p.muted, spec.description);
                    ui.add_space(8.0);
                    let mut values = self.factory_values(spec);
                    if crate::studio::view::options(ui, spec, &mut values) {
                        self.set_factory_values(spec, values);
                    }
                    if self.cfg.defaults.contains_key(spec.id) {
                        ui.add_space(8.0);
                        if widgets::secondary_button(ui, "Voltar ao de fábrica").clicked() {
                            self.reset_factory(spec);
                        }
                    }
                });
            });
        });
    }

    fn collections_ui(
        &mut self,
        ui: &mut egui::Ui,
        menu: &[MenuItem],
        events: &mut Vec<StudioEvent>,
    ) {
        ui.colored_label(
            window_style::current().muted,
            "Receitas aplicam passos em sequência. Conjuntos reúnem ferramentas numa categoria do seletor.",
        );
        ui.add_space(8.0);
        if ui.available_width() < 760.0 {
            self.recipes_ui(ui, menu, events);
            ui.add_space(16.0);
            self.sets_ui(ui, menu, events);
        } else {
            ui.columns(2, |columns| {
                self.recipes_ui(&mut columns[0], menu, events);
                self.sets_ui(&mut columns[1], menu, events);
            });
        }
    }

    fn recipes_ui(&mut self, ui: &mut egui::Ui, menu: &[MenuItem], events: &mut Vec<StudioEvent>) {
        if collection_heading(ui, "Receitas", "+ Nova receita")
            || self.cfg.recipes.is_empty() && empty_collection(ui, &mut self.set_icons, true)
        {
            events.extend(self.commit_rename().ok().flatten());
            self.add_recipe();
        }
        self.sync_card_ids();
        for index in 0..self.cfg.recipes.len() {
            let card_id = self.recipe_ids[index];
            let recipe = &self.cfg.recipes[index];
            let target = StudioOpen::Recipe {
                name: recipe.name.clone(),
            };
            let items: Vec<_> = recipe
                .steps
                .iter()
                .map(|step| CollectionItem {
                    label: step_label(step),
                    recipe: false,
                })
                .collect();
            let uses = crate::menu_model::studio_uses(menu, &target);
            let edits = collection_card(
                ui,
                CollectionCard {
                    id: card_id,
                    target: &target,
                    items: &items,
                    uses,
                    recipes: &[],
                    icon: "resumir",
                    color: RECIPE_COLOR,
                },
                &mut self.set_icons,
                &mut self.renaming,
                &mut self.picker,
                |_, _, _| {},
            );
            for edit in edits {
                events.extend(self.apply(&target, edit, uses));
            }
        }
    }

    fn sets_ui(&mut self, ui: &mut egui::Ui, menu: &[MenuItem], events: &mut Vec<StudioEvent>) {
        if collection_heading(ui, "Conjuntos", "+ Novo conjunto")
            || self.cfg.sets.is_empty() && empty_collection(ui, &mut self.set_icons, false)
        {
            events.extend(self.commit_rename().ok().flatten());
            self.add_set();
        }
        self.sync_card_ids();
        for index in 0..self.cfg.sets.len() {
            let card_id = self.set_ids[index];
            let set = &mut self.cfg.sets[index];
            let target = StudioOpen::Set {
                name: set.name.clone(),
            };
            let items: Vec<_> = set
                .tools
                .iter()
                .map(|reference| {
                    if let Some(name) = reference.recipe_name() {
                        CollectionItem {
                            label: name.to_owned(),
                            recipe: true,
                        }
                    } else {
                        CollectionItem {
                            label: ref_label(reference),
                            recipe: false,
                        }
                    }
                })
                .collect();
            let uses = crate::menu_model::studio_uses(menu, &target);
            let icon = set.icon.clone();
            let color = set.accent().map_or(window_style::current().accent, |rgb| {
                Color32::from_rgb(rgb.r, rgb.g, rgb.b)
            });
            let recipes = &self.cfg.recipes;
            let edits = collection_card(
                ui,
                CollectionCard {
                    id: card_id,
                    target: &target,
                    items: &items,
                    uses,
                    recipes,
                    icon: icon.as_deref().unwrap_or("gaveta"),
                    color,
                },
                &mut self.set_icons,
                &mut self.renaming,
                &mut self.picker,
                |ui, icons, edits| set_options(ui, set, icons, uses > 0, edits),
            );
            for edit in edits {
                events.extend(self.apply(&target, edit, uses));
            }
        }
    }

    fn behavior_ui(&mut self, ui: &mut egui::Ui) {
        let p = window_style::current();
        let behavior = &mut self.cfg.behavior;
        widgets_shell::group(ui, "Comportamento", |ui| {
            widgets::switch(
                ui,
                &mut behavior.suggestions,
                "Sugestões pelo conteúdo",
                Some("Mostra \"Parece JSON: Formatar\" acima do Resultado; nunca aplica sozinho."),
            );
            widgets::switch(
                ui,
                &mut behavior.copy_and_close,
                "Mostrar \"Copiar e fechar\"",
                Some("Ao lado de Copiar: copia o Resultado e fecha a janela."),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Opções valem na hora até (KiB)");
                let mut kib = (behavior.live_limit / 1024) as f64;
                if widgets::number_field(ui, "studio-live-limit", &mut kib, true) {
                    behavior.live_limit = live_limit_from_kib(kib);
                }
            });
            ui.colored_label(
                p.muted,
                "Acima disso, as opções esperam o botão Aplicar. Padrão: 1024 KiB (1 MiB).",
            );
        });
    }
}

fn page_tabs(ui: &mut egui::Ui, selected: &mut Tab) {
    let p = window_style::current();
    let tabs = ui.horizontal_wrapped(|ui| {
        for (tab, label) in [
            (Tab::Tools, "Ferramentas"),
            (Tab::Factory, "Opções de fábrica"),
            (Tab::Collections, "Receitas e conjuntos"),
            (Tab::Behavior, "Comportamento"),
        ] {
            let active = *selected == tab;
            let color = if active { p.text } else { p.muted };
            let galley =
                ui.painter()
                    .layout_no_wrap(label.into(), egui::FontId::proportional(14.0), color);
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(galley.size().x + 20.0, 36.0), Sense::click());
            control_feedback(ui, &response, 6.0);
            ui.painter()
                .galley(rect.center() - galley.size() / 2.0, galley, color);
            if active {
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() - 1.0,
                    Stroke::new(2.0, p.accent_ink),
                );
            }
            response.widget_info(|| {
                egui::WidgetInfo::selected(Role::Button, ui.is_enabled(), active, label)
            });
            if response.clicked() {
                *selected = tab;
            }
        }
    });
    let y = tabs.response.rect.bottom();
    ui.painter()
        .hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));
}

fn category_color(category: Category) -> Color32 {
    match category {
        Category::Text => Color32::from_rgb(147, 197, 253),
        Category::Dev => Color32::from_rgb(196, 181, 253),
        Category::Data => Color32::from_rgb(94, 234, 212),
        _ => window_style::current().accent_ink,
    }
}

/// Abas sublinhadas das categorias (Texto | Dev | Dados).
fn category_filter(ui: &mut egui::Ui, selected: &mut Category) {
    ui.horizontal_wrapped(|ui| {
        for category in Category::LEVA1 {
            let active = *selected == category;
            if widgets::underlined_tab(ui, category.label(), active).clicked() {
                *selected = category;
            }
        }
    });
}

pub(crate) fn list_panel() -> egui::Frame {
    window_style::card_frame(&window_style::current()).inner_margin(8)
}

fn category_header(
    ui: &mut egui::Ui,
    category: Category,
    color: Color32,
    count: usize,
    shown: &mut bool,
) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::hover());
    let label = format!(
        "{} · {count} {}",
        category.label().to_uppercase(),
        if count == 1 {
            "FERRAMENTA"
        } else {
            "FERRAMENTAS"
        },
    );
    let p = window_style::current();
    let color = if p.dark { color } else { p.text };
    let format = egui::TextFormat {
        font_id: egui::FontId::proportional(11.0),
        extra_letter_spacing: 1.0,
        color,
        coords: egui::epaint::text::VariationCoords::new([("wght", 700.0)]),
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::single_section(label, format);
    let divider = (rect.right() - 170.0).max(rect.left());
    job.wrap = egui::text::TextWrapping::truncate_at_width((divider - rect.left() - 16.0).max(0.0));
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        rect.left_center() + Vec2::new(8.0, -galley.size().y / 2.0),
        galley,
        color,
    );

    let bounds = egui::Rect::from_min_max(
        egui::pos2(divider, rect.top() + 2.0),
        rect.right_bottom() - Vec2::new(8.0, 2.0),
    );
    switch_in(ui, bounds, shown, "Mostrar no seletor", true)
        .on_hover_text("Desligada, a categoria sai do seletor; a busca ainda acha as ferramentas.")
        .changed()
}

/// Reserva o espaço do interruptor dentro de uma linha desenhada separadamente.
fn switch_in(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    on: &mut bool,
    label: &str,
    show_label: bool,
) -> egui::Response {
    let p = window_style::current();
    let mut slot = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    // O realce, o anel de foco e o cursor vêm do próprio `widgets::switch`; desenhar de novo
    // aqui duplicaria o anel.
    let response = widgets::switch(&mut slot, on, "", None);
    response
        .widget_info(|| egui::WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, label));
    if show_label {
        let text_rect = rect.with_max_x((rect.right() - 49.0).max(rect.left()));
        list_text(ui, text_rect, label, 13.0, p.text);
    }
    response
}

pub(crate) fn list_row_frame(ui: &mut egui::Ui, height: f32) -> (egui::Rect, bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.painter()
            .rect_filled(rect, 10.0, window_style::current().surface_2);
    }
    (rect, hovered)
}

fn tool_row(
    ui: &mut egui::Ui,
    spec: &ToolSpec,
    position: (usize, usize),
    color: Color32,
    favorite: bool,
    on: &mut bool,
) -> (bool, Option<(usize, usize)>) {
    let p = window_style::current();
    let (rect, hovered) = list_row_frame(ui, 56.0);
    let y = rect.center().y;
    paint_drag_handle(ui, egui::pos2(rect.left() + 15.0, y), p.muted);
    let icon = egui::Rect::from_center_size(egui::pos2(rect.left() + 47.0, y), Vec2::splat(30.0));
    ui.painter()
        .rect_filled(icon, 7.0, color_with_alpha(color, 33));
    let font = egui::FontId::proportional(12.0);
    let glyph = if ui.fonts_mut(|fonts| fonts.has_glyphs(&font, spec.icon)) {
        spec.icon
    } else {
        // A fonte Latin-1 não cobre todos os símbolos do catálogo.
        match spec.name.char_indices().nth(1) {
            Some((end, _)) => &spec.name[..end],
            None => spec.name,
        }
    };
    ui.painter().text(
        icon.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        font,
        if p.dark { color } else { p.text },
    );

    let switch_rect =
        egui::Rect::from_center_size(egui::pos2(rect.right() - 30.0, y), Vec2::new(44.0, 34.0));
    let star_rect = egui::Rect::from_center_size(
        switch_rect.left_center() - Vec2::new(20.0, 0.0),
        Vec2::splat(24.0),
    );
    let arrows = egui::Rect::from_min_size(
        star_rect.left_top() - Vec2::new(40.0, 0.0),
        Vec2::new(32.0, 24.0),
    );
    let text_left = icon.right() + 10.0;
    let text_right = (arrows.left() - 8.0).max(text_left);
    let name_rect = egui::Rect::from_min_max(
        egui::pos2(text_left, y - 17.0),
        egui::pos2(text_right, y + 1.0),
    );
    let hint_rect = name_rect.translate(Vec2::new(0.0, 17.0));
    list_text(ui, name_rect, spec.name, 14.0, p.text);
    if list_text(ui, hint_rect, spec.description, 12.0, p.muted) {
        ui.interact(
            hint_rect,
            ui.make_persistent_id("tool-description"),
            Sense::hover(),
        )
        .on_hover_text(spec.description);
    }

    let focused = ui
        .memory(|memory| memory.focused())
        .and_then(|id| ui.ctx().read_response(id))
        .is_some_and(|response| rect.contains_rect(response.rect) && response.has_focus());
    let moved = move_buttons(ui, arrows, position, spec.name, hovered || focused);
    let star = star_button(ui, star_rect, favorite, &format!("Favoritar {}", spec.name));
    switch_in(ui, switch_rect, on, spec.name, false).on_hover_text(spec.description);
    (star.clicked(), moved)
}

fn list_text(ui: &egui::Ui, rect: egui::Rect, text: &str, size: f32, color: Color32) -> bool {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        egui::FontId::proportional(size),
        color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    ui.painter().galley(
        rect.left_center() - Vec2::new(0.0, galley.size().y / 2.0),
        galley,
        color,
    );
    elided
}

fn empty_favorites(ui: &mut egui::Ui) {
    let p = window_style::current();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 72.0), Sense::hover());
    let top = rect.center_top();
    paint_star(
        ui.painter(),
        top + Vec2::new(0.0, 16.0),
        12.0,
        p.muted,
        false,
    );
    for (offset, label, size, color) in [
        (38.0, "Nenhuma favorita", 14.0, p.text),
        (
            55.0,
            "Use a estrela ao lado de uma ferramenta ou variante.",
            12.0,
            p.muted,
        ),
    ] {
        let galley =
            ui.painter()
                .layout_no_wrap(label.into(), egui::FontId::proportional(size), color);
        ui.painter().galley(
            top + Vec2::new(0.0, offset) - galley.size() / 2.0,
            galley,
            color,
        );
    }
}

fn control_feedback(ui: &egui::Ui, response: &egui::Response, radius: f32) {
    if response.hovered() {
        ui.painter().rect_filled(
            response.rect,
            radius,
            color_with_alpha(window_style::current().text, 15),
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    control_focus(ui, response, radius);
}

fn control_focus(ui: &egui::Ui, response: &egui::Response, radius: f32) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            radius,
            Stroke::new(2.0, window_style::current().accent),
            egui::StrokeKind::Inside,
        );
    }
}

/// Bytes a partir do campo em KiB: de 1 KiB a 1 GiB.
fn live_limit_from_kib(kib: f64) -> usize {
    (kib.round().clamp(1.0, 1024.0 * 1024.0) as usize) * 1024
}

/// Move o item `from` para `to`; `false` se algum índice está fora.
fn move_in<T>(list: &mut Vec<T>, from: usize, to: usize) -> bool {
    if from >= list.len() || to >= list.len() || from == to {
        return false;
    }
    let item = list.remove(from);
    list.insert(to, item);
    true
}

/// "Receita nova", ou "Receita nova 2", "Receita nova 3"… se o nome já existe.
fn fresh_name(names: &[&str], base: &str) -> String {
    if !names.contains(&base) {
        return base.to_owned();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|name| !names.contains(&name.as_str()))
        .unwrap_or_else(|| base.to_owned())
}

/// Nome único da cópia, com um nome curto se o original não deixa espaço para o sufixo.
fn copy_name(names: &[&str], source: &str, fallback: &str) -> String {
    let name = fresh_name(names, &format!("{source} (cópia)"));
    if name.len() <= STUDIO_NAME_MAX {
        name
    } else {
        fresh_name(names, fallback)
    }
}

/// "Caixa · camelCase" para uma variante; o nome da ferramenta para as outras.
fn ref_label(r: &ToolRef) -> String {
    if let Some(name) = r.recipe_name() {
        return format!("Receita: {name}");
    }
    let Some(spec) = studio::tool(r.tool_id()) else {
        return r.0.clone();
    };
    match r
        .variant()
        .and_then(|v| spec.variants.iter().find(|x| x.id == v))
    {
        Some(variant) => format!("{} · {}", spec.name, variant.label),
        None => spec.name.to_owned(),
    }
}

/// Nome do passo da receita, com a variante quando os valores são os dela.
fn step_label(step: &Step) -> String {
    match step {
        Step::Tool { id, values } => {
            let Some(spec) = studio::tool(id) else {
                return id.clone();
            };
            match spec
                .variants
                .iter()
                .find(|v| spec.values_for_variant(v.id).as_ref() == Some(values))
            {
                Some(variant) => format!("{} · {}", spec.name, variant.label),
                None => spec.name.to_owned(),
            }
        }
        // Receitas nunca guardam edição manual; o texto dela não aparece aqui.
        Step::Manual { .. } => "Edição manual".into(),
    }
}

/// Passo de receita para a ferramenta (ou variante) `r`, com os padrões da pessoa.
fn step_for(cfg: &StudioConfig, r: &ToolRef) -> Option<Step> {
    let spec = r.resolve()?;
    let values = match r.variant() {
        Some(variant) => spec.values_for_variant(variant)?,
        None => cfg.values_for(spec),
    };
    Some(Step::Tool {
        id: spec.id.to_owned(),
        values,
    })
}

const RECIPE_COLOR: Color32 = Color32::from_rgb(253, 186, 116);
const STAR_COLOR: Color32 = Color32::from_rgb(252, 211, 77);
/// Âmbar escuro: o amarelo some nos fundos claros.
const STAR_COLOR_LIGHT: Color32 = Color32::from_rgb(133, 77, 14);

/// Cor da estrela de favorita com contraste no visual atual.
fn star_color() -> Color32 {
    if window_style::current().dark {
        STAR_COLOR
    } else {
        STAR_COLOR_LIGHT
    }
}

/// Um conjunto pode receber receitas, seguidas de até dez ferramentas ou variantes.
fn picker_results(recipes: &[Recipe], target: &StudioOpen, query: &str) -> Vec<(ToolRef, String)> {
    let mut out = Vec::new();
    if matches!(target, StudioOpen::Set { .. }) {
        let recipe_query = query.trim().to_lowercase();
        out.extend(
            recipes
                .iter()
                .filter(|recipe| {
                    format!("receita: {}", recipe.name.to_lowercase()).contains(&recipe_query)
                })
                .map(|recipe| (ToolRef::recipe(&recipe.name), recipe.name.clone())),
        );
    }
    let limit = out.len() + 10;
    for spec in studio::search(query) {
        out.push((ToolRef(spec.id.to_owned()), spec.name.to_owned()));
        for variant in spec.variants {
            out.push((
                ToolRef(format!("{}#{}", spec.id, variant.id)),
                format!("{} · {}", spec.name, variant.label),
            ));
        }
        if out.len() >= limit {
            break;
        }
    }
    out.truncate(limit);
    out
}

struct CollectionItem {
    label: String,
    recipe: bool,
}

struct CollectionCard<'a> {
    id: u64,
    target: &'a StudioOpen,
    items: &'a [CollectionItem],
    uses: usize,
    recipes: &'a [Recipe],
    icon: &'a str,
    color: Color32,
}

fn collection_heading(ui: &mut egui::Ui, title: &str, action: &str) -> bool {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(title)
                .size(15.0)
                .variation("wght", 700.0),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            widgets::secondary_button(ui, action).clicked()
        })
        .inner
    })
    .inner
}

fn empty_collection(ui: &mut egui::Ui, icons: &mut IconCache, recipe: bool) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 150.0), Sense::hover());
    dashed_outline(ui, rect);
    let mut content = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(Vec2::new(10.0, 0.0)))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    content.add_space(14.0);
    let (icon, color, title, hint, action) = if recipe {
        (
            "resumir",
            RECIPE_COLOR,
            "Crie sua primeira receita",
            "Encadeie ferramentas para aplicar vários passos de uma vez.",
            "Criar receita",
        )
    } else {
        (
            "gaveta",
            window_style::current().accent_ink,
            "Crie seu primeiro conjunto",
            "Reúna ferramentas e receitas numa categoria do seletor.",
            "Criar conjunto",
        )
    };
    let (icon_rect, _) = content.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
    collection_icon(&content, icons, icon_rect, icon, color);
    content.label(
        egui::RichText::new(title)
            .size(15.0)
            .variation("wght", 600.0),
    );
    content.label(
        egui::RichText::new(hint)
            .size(12.0)
            .color(window_style::current().muted),
    );
    content.add_space(3.0);
    widgets::primary_button(&mut content, action).clicked()
}

/// Desenha a mesma estrutura para receitas e conjuntos e devolve os pedidos do cartão.
fn collection_card(
    ui: &mut egui::Ui,
    card: CollectionCard<'_>,
    icons: &mut IconCache,
    renaming: &mut Option<CollectionRename>,
    picker: &mut Option<CollectionPicker>,
    options: impl FnOnce(&mut egui::Ui, &mut IconCache, &mut Vec<Edit>),
) -> Vec<Edit> {
    let (name, recipe) = match card.target {
        StudioOpen::Recipe { name } => (name.as_str(), true),
        StudioOpen::Set { name } => (name.as_str(), false),
        StudioOpen::Last | StudioOpen::Category { .. } => return Vec::new(),
    };
    // A identidade do cartão não depende do nome nem da posição das colunas.
    let id = egui::Id::unique(("studio-collection", card.id));
    let mut edits = Vec::new();
    ui.scope_builder(egui::UiBuilder::new().scope_id(id), |ui| {
        list_panel()
            .inner_margin(egui::Margin::symmetric(8, 0))
            .show(ui, |ui| {
                let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    id.with("open"),
                    true,
                );
                let rename = renaming
                    .as_mut()
                    .filter(|state| &state.target == card.target);
                let opened = collection_header(
                    ui,
                    &card,
                    icons,
                    (name, recipe),
                    state.is_open(),
                    rename,
                    &mut edits,
                );
                if opened != state.is_open() {
                    state.set_open(opened);
                    state.store(ui.ctx());
                }
                let picker = picker.as_mut().filter(|state| &state.target == card.target);
                if !opened {
                    if picker.is_some() {
                        edits.push(Edit::ClosePicker);
                    }
                    return;
                }

                collection_items(ui, card.target, card.items, &mut edits);
                let add = |ui: &mut egui::Ui, edits: &mut Vec<Edit>| {
                    ui.scope_builder(egui::UiBuilder::new().scope_id(id.with("add")), |ui| {
                        collection_add(ui, &card, picker, edits);
                    });
                };
                if recipe && card.items.is_empty() {
                    warning_frame().show(ui, |ui| {
                        ui.colored_label(
                            window_style::current().danger_text,
                            "Sem passos ainda: a receita só pode ser salva com pelo menos um.",
                        );
                        add(ui, &mut edits);
                    });
                } else {
                    if card.items.is_empty() {
                        ui.colored_label(window_style::current().muted, "Sem ferramentas ainda.");
                    }
                    add(ui, &mut edits);
                }
                if !recipe && appearance_open(ui) {
                    options(ui, icons, &mut edits);
                }
                ui.add_space(8.0);
            });
    });
    ui.add_space(8.0);
    // As ações do corpo ainda usam a identidade anterior do cartão.
    if let Some(index) = edits
        .iter()
        .position(|edit| matches!(edit, Edit::CommitRename))
    {
        edits.remove(index);
        edits.push(Edit::CommitRename);
    }
    edits
}

fn collection_header(
    ui: &mut egui::Ui,
    card: &CollectionCard<'_>,
    icons: &mut IconCache,
    (name, recipe): (&str, bool),
    open: bool,
    rename: Option<&mut CollectionRename>,
    edits: &mut Vec<Edit>,
) -> bool {
    let p = window_style::current();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::hover());
    let icon_rect =
        egui::Rect::from_center_size(rect.left_center() + Vec2::new(14.0, 0.0), Vec2::splat(28.0));
    collection_icon(ui, icons, icon_rect, card.icon, card.color);

    let action_rect = |from_right| {
        egui::Rect::from_center_size(
            rect.right_center() - Vec2::new(from_right, 0.0),
            Vec2::splat(28.0),
        )
    };
    let rename_rect = action_rect(76.0);
    let edit = collection_icon_button(
        ui,
        rename_rect,
        "rename-btn",
        &format!("Renomear {name}"),
        CardIcon::Pencil,
        true,
    );
    if edit.clicked() && rename.is_none() {
        edits.push(Edit::DraftName(name.to_owned()));
    }
    let menu = collection_icon_button(
        ui,
        action_rect(45.0),
        "more-btn",
        &format!("Mais ações para {name}"),
        CardIcon::More,
        true,
    );
    egui::Popup::menu(&menu)
        .frame(list_panel().inner_margin(4))
        .show(|ui| {
            ui.set_min_width(124.0);
            if menu_action(ui, "Duplicar", p.text) {
                edits.push(Edit::Duplicate);
            }
            if menu_action(ui, "Apagar", p.danger_text) {
                edits.push(Edit::Delete);
            }
        });
    let collapse_label = format!("{} {name}", if open { "Recolher" } else { "Expandir" });
    let collapse = collection_icon_button(
        ui,
        action_rect(14.0),
        "collapse-btn",
        &collapse_label,
        CardIcon::Chevron(open),
        true,
    );

    let left = icon_rect.right() + 9.0;
    let right = (rename_rect.left() - 5.0).max(left);
    let name_rect = egui::Rect::from_min_max(
        egui::pos2(left, rect.top() + 4.0),
        egui::pos2(right, rect.top() + 26.0),
    );
    if let Some(rename) = rename {
        rename_field(ui, name_rect, rename, edits, &edit);
        if let Some(problem) = &rename.problem {
            warning_frame().show(ui, |ui| {
                ui.colored_label(p.danger_text, problem);
                if widgets::secondary_button(ui, "Cancelar").clicked() {
                    edits.push(Edit::CancelRename);
                    edit.request_focus();
                }
            });
        }
    } else {
        collection_title(ui, name_rect, name);
    }
    let count = card.items.len();
    let subtitle = if recipe {
        if count == 1 {
            "1 passo".to_owned()
        } else {
            format!("{count} passos")
        }
    } else {
        let pills = if card.uses == 1 {
            "1 pílula".to_owned()
        } else {
            format!("{} pílulas", card.uses)
        };
        format!("{} · em {pills}", items(count))
    };
    list_text(
        ui,
        name_rect.translate(Vec2::new(0.0, 18.0)),
        &subtitle,
        12.0,
        p.muted,
    );
    open ^ collapse.clicked()
}

fn rename_field(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    rename: &mut CollectionRename,
    edits: &mut Vec<Edit>,
    anchor: &egui::Response,
) {
    let id = ui.make_persistent_id("rename");
    let (cancel, save) = if ui.memory(|memory| memory.has_focus(id)) {
        ui.input_mut(|input| {
            (
                input.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                input.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            )
        })
    } else {
        (false, false)
    };
    let response = ui.place(
        rect,
        collection_text_edit(&mut rename.draft, "Nome", rect.width()).id(id),
    );
    label_text_edit(&response, "Nome", &rename.draft);
    let opening = std::mem::take(&mut rename.focus_on_open);
    if opening {
        response.request_focus();
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
            let end = egui::text::CCursor::new(rename.draft.chars().count());
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::default(),
                    end,
                )));
            state.store(ui.ctx(), id);
        }
    }
    if response.changed() {
        rename.problem = None;
    }
    if cancel {
        edits.push(Edit::CancelRename);
        anchor.request_focus();
    } else if save
        || !opening
            && rename.problem.is_none()
            && response.lost_focus()
            && ui.input(|input| input.focused)
    {
        edits.push(Edit::CommitRename);
    }
}

fn collection_title(ui: &egui::Ui, rect: egui::Rect, label: &str) {
    let color = window_style::current().text;
    let format = egui::TextFormat {
        font_id: egui::FontId::proportional(15.0),
        color,
        coords: egui::epaint::text::VariationCoords::new([("wght", 600.0)]),
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::single_section(label.to_owned(), format);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        rect.left_center() - Vec2::new(0.0, galley.size().y / 2.0),
        galley,
        color,
    );
}

fn collection_text_edit<'a>(text: &'a mut String, hint: &str, width: f32) -> egui::TextEdit<'a> {
    let p = window_style::current();
    egui::TextEdit::singleline(text)
        .hint_text(egui::RichText::new(hint).color(p.muted))
        .font(egui::FontId::proportional(13.0))
        .text_color(p.text)
        .background_color(p.panel)
        .desired_width(width)
        .event_filter(egui::EventFilter {
            escape: true,
            vertical_arrows: true,
            horizontal_arrows: true,
            ..Default::default()
        })
}

fn label_text_edit(response: &egui::Response, label: &str, value: &str) {
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::text_edit(response.enabled(), value, value, label);
        info.label = Some(label.to_owned());
        info
    });
}

fn collection_icon(
    ui: &egui::Ui,
    icons: &mut IconCache,
    rect: egui::Rect,
    icon: &str,
    color: Color32,
) {
    ui.painter()
        .rect_filled(rect, 7.0, color_with_alpha(color, 33));
    let p = window_style::current();
    icons.paint_glyph(
        ui.painter(),
        rect.shrink(6.0),
        icon,
        if p.dark { color } else { p.text },
    );
}

pub(crate) enum CardIcon {
    Pencil,
    More,
    Chevron(bool),
    Remove,
}

pub(crate) fn collection_icon_button(
    ui: &egui::Ui,
    rect: egui::Rect,
    id_salt: &str,
    label: &str,
    icon: CardIcon,
    visible: bool,
) -> egui::Response {
    let response = ui.interact(
        rect,
        ui.make_persistent_id(id_salt),
        Sense::click_and_drag(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    if visible || response.has_focus() {
        control_feedback(ui, &response, 6.0);
        paint_card_icon(ui.painter(), rect.center(), icon);
        response.on_hover_text(label)
    } else {
        response
    }
}

fn paint_card_icon(painter: &egui::Painter, center: egui::Pos2, icon: CardIcon) {
    let muted = window_style::current().muted;
    let stroke = Stroke::new(1.4, muted);
    let point = |x, y| center + Vec2::new(x, y);
    match icon {
        CardIcon::Pencil => {
            painter.add(egui::Shape::closed_line(
                vec![
                    point(-6.0, 6.0),
                    point(-5.0, 2.5),
                    point(3.5, -6.0),
                    point(6.0, -3.5),
                    point(-2.5, 5.0),
                ],
                stroke,
            ));
            painter.line_segment([point(1.8, -4.3), point(4.3, -1.8)], stroke);
        }
        CardIcon::More => {
            for x in [-4.5, 0.0, 4.5] {
                painter.circle_filled(point(x, 0.0), 1.2, muted);
            }
        }
        CardIcon::Chevron(open) => {
            let y = if open { 2.5 } else { -2.5 };
            painter.line(vec![point(-4.5, y), point(0.0, -y), point(4.5, y)], stroke);
        }
        CardIcon::Remove => {
            painter.line_segment([point(-3.5, -3.5), point(3.5, 3.5)], stroke);
            painter.line_segment([point(-3.5, 3.5), point(3.5, -3.5)], stroke);
        }
    }
}

pub(crate) fn menu_action(ui: &mut egui::Ui, label: &str, color: Color32) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
    control_feedback(ui, &response, 6.0);
    list_text(ui, rect.shrink2(Vec2::new(8.0, 0.0)), label, 13.0, color);
    response.widget_info(|| egui::WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    if response.clicked() {
        ui.close();
        true
    } else {
        false
    }
}

fn color_with_alpha(color: Color32, alpha: u8) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

fn warning_frame() -> egui::Frame {
    let danger = window_style::current().danger;
    egui::Frame::new()
        .fill(color_with_alpha(danger, 31))
        .stroke(Stroke::new(1.0, danger))
        .corner_radius(12)
        .inner_margin(8)
}

fn collection_delete_dialog(ctx: &egui::Context, heading: &str, message: &str) -> Option<bool> {
    let p = window_style::current();
    let mut decision = None;
    let modal = egui::Modal::new(egui::Id::unique("studio-delete"))
        .frame(list_panel().inner_margin(0))
        .show(ctx, |ui| {
            ui.set_width(396.0);
            warning_frame().show(ui, |ui| {
                ui.heading(egui::RichText::new(heading).color(p.text));
                ui.colored_label(p.danger_text, message);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::danger_button(ui, "Apagar").clicked() {
                        decision = Some(true);
                    }
                    if widgets::secondary_button(ui, "Continuar editando").clicked() {
                        decision = Some(false);
                    }
                });
            });
        });
    decision.or_else(|| modal.should_close().then_some(false))
}

fn dashed_outline(ui: &egui::Ui, rect: egui::Rect) {
    let rect = rect.shrink(0.5);
    ui.painter().extend(egui::Shape::dashed_line(
        &[
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            rect.left_bottom(),
            rect.left_top(),
        ],
        Stroke::new(1.0, window_style::current().border),
        4.0,
        3.0,
    ));
}

fn collection_items(
    ui: &mut egui::Ui,
    target: &StudioOpen,
    items: &[CollectionItem],
    edits: &mut Vec<Edit>,
) {
    let p = window_style::current();
    let mut moved = None;
    let mut dropped = None;
    for (index, item) in items.iter().enumerate() {
        let id = ui.make_persistent_id(("studio-item", index));
        let row = widgets::drag_source(ui, id, ItemDrag(target.clone(), index), |ui| {
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
            ui.painter().rect_filled(rect, 7.0, p.surface_2);
            let center = rect.left_center() + Vec2::new(15.0, 0.0);
            ui.painter().circle_filled(center, 9.0, p.panel);
            ui.painter().text(
                center,
                egui::Align2::CENTER_CENTER,
                index + 1,
                egui::FontId::proportional(11.0),
                p.text,
            );

            let hovered = ui.rect_contains_pointer(rect);
            let remove_rect = egui::Rect::from_center_size(
                rect.right_center() - Vec2::new(16.0, 0.0),
                Vec2::splat(24.0),
            );
            let remove = collection_icon_button(
                ui,
                remove_rect,
                "remove-btn",
                &format!("Tirar {}", item.label),
                CardIcon::Remove,
                hovered,
            );
            if remove.clicked() {
                edits.push(Edit::Remove(index));
            }
            let arrows = egui::Rect::from_min_size(
                remove_rect.left_top() - Vec2::new(34.0, 0.0),
                Vec2::new(32.0, 24.0),
            );
            if let Some(step) = move_buttons(
                ui,
                arrows,
                (index, items.len()),
                &item.label,
                hovered || remove.has_focus(),
            ) {
                moved = Some(step);
            }
            let mut right = arrows.left() - 5.0;
            if item.recipe {
                let badge = egui::Rect::from_center_size(
                    egui::pos2(right - 22.0, center.y),
                    Vec2::new(44.0, 18.0),
                );
                ui.painter()
                    .rect_filled(badge, 6.0, color_with_alpha(RECIPE_COLOR, 33));
                ui.painter().text(
                    badge.center(),
                    egui::Align2::CENTER_CENTER,
                    "receita",
                    egui::FontId::proportional(11.0),
                    if p.dark { RECIPE_COLOR } else { p.text },
                );
                right = badge.left() - 6.0;
            }
            let left = rect.left() + 32.0;
            let text_rect = egui::Rect::from_min_max(
                egui::pos2(left, rect.top()),
                egui::pos2(right.max(left), rect.bottom()),
            );
            list_text(ui, text_rect, &item.label, 13.0, p.text);
        });
        let response = row.response;
        let same_target = response
            .dnd_hover_payload::<ItemDrag>()
            .is_some_and(|drag| drag.0 == *target);
        if same_target
            && let Some(slot) = drop_line(ui, &response, index, p)
            && let Some(drag) = response.dnd_release_payload::<ItemDrag>()
        {
            dropped = Some(slot_move(drag.1, slot));
        }
    }
    if let Some((from, to)) = moved.or(dropped) {
        edits.push(Edit::Move(from, to));
    }
}

fn collection_add(
    ui: &mut egui::Ui,
    card: &CollectionCard<'_>,
    picker: Option<&mut CollectionPicker>,
    edits: &mut Vec<Edit>,
) {
    let label = if matches!(card.target, StudioOpen::Recipe { .. }) {
        "+ Adicionar ferramenta"
    } else {
        "+ Adicionar ferramenta ou receita"
    };
    let (rect, anchor) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
    dashed_outline(ui, rect);
    control_feedback(ui, &anchor, 7.0);
    list_text(
        ui,
        rect.shrink2(Vec2::new(8.0, 0.0)),
        label,
        13.0,
        window_style::current().text,
    );
    anchor.widget_info(|| {
        egui::WidgetInfo::selected(Role::Button, ui.is_enabled(), picker.is_some(), label)
    });

    if anchor.clicked() {
        edits.push(if picker.is_some() {
            Edit::ClosePicker
        } else {
            Edit::OpenPicker
        });
    } else if let Some(picker) = picker {
        let focus_on_open = std::mem::take(&mut picker.focus_on_open);
        let output = list_panel().show(ui, |ui| collection_picker(ui, card, picker, focus_on_open));
        if focus_on_open {
            output.response.scroll_to_me(Some(egui::Align::BOTTOM));
        }
        if let Some(edit) = output.inner {
            if matches!(edit, Edit::ClosePicker) {
                anchor.request_focus();
            }
            edits.push(edit);
        }
    }
}

fn collection_picker(
    ui: &mut egui::Ui,
    card: &CollectionCard<'_>,
    picker: &mut CollectionPicker,
    focus_on_open: bool,
) -> Option<Edit> {
    let hint = if matches!(card.target, StudioOpen::Recipe { .. }) {
        "Buscar ferramenta para o próximo passo"
    } else {
        "Buscar ferramenta ou receita"
    };
    let id = ui.make_persistent_id("query");
    let focused = ui.memory(|memory| memory.has_focus(id));
    let (up, down, choose, close) = ui.input_mut(|input| {
        if !focused {
            return (false, false, false, false);
        }
        (
            input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
            input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
            input.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            input.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
        )
    });
    if close {
        return Some(Edit::ClosePicker);
    }
    let width = ui.available_width();
    let search = ui.add(collection_text_edit(&mut picker.query, hint, width).id(id));
    label_text_edit(&search, hint, &picker.query);
    if focus_on_open {
        search.request_focus();
    }
    let results = picker_results(card.recipes, card.target, &picker.query);
    if results.is_empty() {
        ui.colored_label(
            window_style::current().muted,
            format!("Nada encontrado para “{}”", picker.query.trim()),
        );
        picker.selected = 0;
        return None;
    }

    if search.changed() {
        picker.selected = 0;
    }
    let last = results.len() - 1;
    picker.selected =
        (picker.selected.saturating_sub(usize::from(up)) + usize::from(down)).min(last);
    let mut chosen = choose.then(|| Edit::Add(results[picker.selected].0.clone()));
    egui::ScrollArea::vertical()
        .max_height(210.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (index, (reference, label)) in results.into_iter().enumerate() {
                let category = if reference.recipe_name().is_some() {
                    "Receitas"
                } else {
                    reference.resolve().map_or("", |spec| spec.category.label())
                };
                let selected = index == picker.selected;
                let response = picker_row(ui, &label, category, selected);
                if selected && (up || down || search.changed()) {
                    response.scroll_to_me(Some(egui::Align::Center));
                }
                if response.has_focus() {
                    ui.memory_mut(|memory| {
                        memory.set_focus_lock_filter(
                            response.id,
                            egui::EventFilter {
                                escape: true,
                                ..Default::default()
                            },
                        );
                    });
                    if ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    }) {
                        chosen = Some(Edit::ClosePicker);
                    }
                }
                if response.clicked() {
                    picker.selected = index;
                    chosen = Some(Edit::Add(reference));
                    search.request_focus();
                }
            }
        });
    chosen
}

fn picker_row(ui: &mut egui::Ui, label: &str, category: &str, selected: bool) -> egui::Response {
    let p = window_style::current();
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
    if selected {
        ui.painter()
            .rect_filled(rect, 6.0, color_with_alpha(p.accent, 41));
    }
    control_feedback(ui, &response, 6.0);
    let tag = ui.painter().layout_no_wrap(
        category.to_owned(),
        egui::FontId::proportional(12.0),
        p.muted,
    );
    let tag_pos = rect.right_center() - Vec2::new(tag.size().x + 8.0, tag.size().y / 2.0);
    ui.painter().galley(tag_pos, tag, p.muted);
    let left = rect.left() + 8.0;
    let name = egui::Rect::from_min_max(
        egui::pos2(left, rect.top()),
        egui::pos2((tag_pos.x - 8.0).max(left), rect.bottom()),
    );
    list_text(ui, name, label, 13.0, p.text);
    response
        .widget_info(|| egui::WidgetInfo::selected(Role::Button, ui.is_enabled(), selected, label));
    response
}

fn appearance_open(ui: &mut egui::Ui) -> bool {
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        ui.make_persistent_id("appearance"),
        false,
    );
    let (_, rect) = ui.allocate_space(Vec2::new(ui.available_width(), 32.0));
    let response = ui.interact(
        rect,
        ui.make_persistent_id("appearance-toggle"),
        Sense::click(),
    );
    control_feedback(ui, &response, 7.0);
    list_text(
        ui,
        rect.shrink2(Vec2::new(8.0, 0.0)),
        "Aparência",
        13.0,
        window_style::current().text,
    );
    paint_card_icon(
        ui.painter(),
        rect.right_center() - Vec2::new(14.0, 0.0),
        CardIcon::Chevron(state.is_open()),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(Role::Button, ui.is_enabled(), state.is_open(), "Aparência")
    });
    if response.clicked() {
        state.set_open(!state.is_open());
        state.store(ui.ctx());
    }
    state.is_open()
}

const SET_COLORS: [(&str, &str); 6] = [
    ("#FDBA74", "Laranja"),
    ("#F9A8D4", "Rosa"),
    ("#93C5FD", "Azul"),
    ("#5EEAD4", "Turquesa"),
    ("#C4B5FD", "Lilás"),
    ("#FCD34D", "Amarelo"),
];

fn set_options(
    ui: &mut egui::Ui,
    set: &mut ToolSet,
    icons: &mut IconCache,
    mut has_pill: bool,
    edits: &mut Vec<Edit>,
) {
    let p = window_style::current();
    ui.colored_label(p.muted, "Ícone");
    ui.horizontal_wrapped(|ui| {
        for (icon, label) in studio::config::SET_ICONS {
            let selected = set.icon.as_deref() == Some(icon);
            let response = set_choice(ui, label, selected);
            icons.paint_glyph(
                ui.painter(),
                egui::Rect::from_center_size(response.rect.center(), Vec2::splat(19.0)),
                icon,
                p.text,
            );
            if response.clicked() {
                set.icon = (!selected).then(|| icon.to_owned());
            }
        }
    });
    ui.colored_label(p.muted, "Cor");
    ui.horizontal_wrapped(|ui| {
        for (hex, label) in SET_COLORS {
            let selected = set
                .color
                .as_deref()
                .is_some_and(|color| color.eq_ignore_ascii_case(hex));
            let response = set_choice(ui, label, selected);
            if let Ok(rgb) = Rgba::parse(hex) {
                ui.painter().circle_filled(
                    response.rect.center(),
                    8.0,
                    Color32::from_rgb(rgb.r, rgb.g, rgb.b),
                );
            }
            if response.clicked() {
                set.color = (!selected).then(|| hex.to_owned());
            }
        }
    });
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
    switch_in(
        ui,
        rect,
        &mut set.in_picker,
        "Mostrar no seletor do Estúdio",
        true,
    );
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
    if switch_in(ui, rect, &mut has_pill, "Pílula no menu radial", true).changed() {
        edits.push(Edit::SetPill(has_pill));
    }
}

fn set_choice(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let p = window_style::current();
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    ui.painter().rect_filled(rect, 6.0, p.surface_2);
    control_feedback(ui, &response, 6.0);
    if selected && !response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            6.0,
            Stroke::new(1.0, p.accent_ink),
            egui::StrokeKind::Inside,
        );
    }
    response
        .widget_info(|| egui::WidgetInfo::selected(Role::Button, ui.is_enabled(), selected, label));
    response.on_hover_text(label)
}

/// ▲ e ▼ ficam na ordem de leitura, mesmo quando o restante da linha usa layout reverso.
pub(crate) fn move_buttons(
    ui: &egui::Ui,
    rect: egui::Rect,
    (index, len): (usize, usize),
    label: &str,
    visible: bool,
) -> Option<(usize, usize)> {
    let muted = window_style::current().muted;
    let arrows = [
        ("Subir", index.checked_sub(1), -1.0),
        ("Descer", (index + 1 < len).then_some(index + 1), 1.0),
    ];
    let controls = arrows.map(|(name, target, direction)| {
        let center = rect.center() + Vec2::new(8.0 * direction, 0.0);
        let bounds = egui::Rect::from_center_size(center, Vec2::new(16.0, rect.height()));
        let enabled = target.is_some() && ui.is_enabled();
        // O botão resolve o clique sem iniciar o arrasto da linha de fundo.
        let sense = if enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        };
        let response = ui.interact(bounds, ui.make_persistent_id(name), sense);
        response.widget_info(|| egui::WidgetInfo::labeled(Role::Button, enabled, name));
        (name, target, direction, enabled, response)
    });
    let visible = visible
        || controls
            .iter()
            .any(|(_, _, _, _, response)| response.has_focus());
    let mut moved = None;
    for (name, target, direction, enabled, response) in controls {
        if response.clicked() {
            moved = target.map(|target| (index, target));
        }
        if !visible {
            continue;
        }
        if enabled {
            control_feedback(ui, &response, 4.0);
        }
        let center = response.rect.center();
        let color = if enabled {
            muted
        } else {
            muted.gamma_multiply(0.4)
        };
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                center + Vec2::new(0.0, 4.0 * direction),
                center + Vec2::new(-5.0, -3.0 * direction),
                center + Vec2::new(5.0, -3.0 * direction),
            ],
            color,
            Stroke::NONE,
        ));
        response.on_hover_text(format!("{name} {label}"));
    }
    moved
}

/// Linha de inserção sob o arrasto: `Some(vaga)` (antes de tirar o item arrastado) quando
/// o ponteiro está sobre esta linha.
fn drop_line(
    ui: &egui::Ui,
    response: &egui::Response,
    index: usize,
    p: WindowPalette,
) -> Option<usize> {
    let pointer = ui.input(|i| i.pointer.interact_pos())?;
    let before = pointer.y < response.rect.center().y;
    let y = if before {
        response.rect.top() - 2.0
    } else {
        response.rect.bottom() + 2.0
    };
    ui.painter()
        .hline(response.rect.x_range(), y, Stroke::new(2.0, p.accent_ink));
    Some(if before { index } else { index + 1 })
}

/// A vaga conta o próprio item; depois de tirá-lo, o que vinha depois sobe uma.
fn slot_move(from: usize, slot: usize) -> (usize, usize) {
    (from, if slot > from { slot - 1 } else { slot })
}

/// Soltura de um arrasto do tipo `D` (que guarda o índice de origem) sobre a linha `index`.
fn drop_slot<D: Copy + Send + Sync + 'static + Into<usize>>(
    ui: &egui::Ui,
    response: &egui::Response,
    index: usize,
    p: WindowPalette,
) -> Option<(usize, usize)> {
    response.dnd_hover_payload::<D>()?;
    let slot = drop_line(ui, response, index, p)?;
    let drag = response.dnd_release_payload::<D>()?;
    Some(slot_move((*drag).into(), slot))
}

impl From<FavoriteDrag> for usize {
    fn from(drag: FavoriteDrag) -> usize {
        drag.0
    }
}

impl From<ToolDrag> for usize {
    fn from(drag: ToolDrag) -> usize {
        drag.0
    }
}

/// Alça de arrasto: seis pontos.
fn paint_drag_handle(ui: &egui::Ui, center: egui::Pos2, color: Color32) {
    for y in [-5.0, 0.0, 5.0] {
        for x in [-2.5, 2.5] {
            ui.painter()
                .circle_filled(center + Vec2::new(x, y), 1.5, color);
        }
    }
}

fn star_button(ui: &egui::Ui, rect: egui::Rect, on: bool, label: &str) -> egui::Response {
    let p = window_style::current();
    let response = ui.interact(rect, ui.make_persistent_id("favorite-star"), Sense::click());
    control_feedback(ui, &response, 5.0);
    let color = if on { star_color() } else { p.muted };
    paint_star(ui.painter(), rect.center(), 9.0, color, on);
    response.widget_info(|| egui::WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), on, label));
    response.on_hover_text(label)
}

fn variant_chip(ui: &mut egui::Ui, text: &str, label: &str, on: bool) -> egui::Response {
    let p = window_style::current();
    let galley = ui
        .painter()
        .layout_no_wrap(text.into(), egui::FontId::proportional(12.0), p.text);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 32.0, 24.0), Sense::click());
    let border = if on { p.accent_ink } else { p.border };
    ui.painter().rect_filled(rect, 6.0, p.surface_2);
    control_feedback(ui, &response, 6.0);
    if !response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            6.0,
            Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
    }
    let color = if on { star_color() } else { p.muted };
    paint_star(
        ui.painter(),
        rect.left_center() + Vec2::new(13.0, 0.0),
        6.0,
        color,
        on,
    );
    ui.painter().galley(
        rect.left_center() + Vec2::new(23.0, -galley.size().y / 2.0),
        galley,
        p.text,
    );
    response.widget_info(|| egui::WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), on, label));
    response.on_hover_text(label)
}

/// A fonte da janela só tem Latin-1, então a estrela é desenhada.
fn paint_star(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius: f32,
    color: Color32,
    filled: bool,
) {
    let points: [egui::Pos2; 10] = std::array::from_fn(|i| {
        let r = if i % 2 == 0 { radius } else { radius * 0.44 };
        let angle = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
        center + r * Vec2::angled(angle)
    });
    if filled {
        // A estrela não é convexa. Cada triângulo parte do centro.
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(center, color);
        for point in points {
            mesh.colored_vertex(point, color);
        }
        for i in 0..10 {
            mesh.add_triangle(0, 1 + i, 1 + (i + 1) % 10);
        }
        painter.add(mesh);
    } else {
        painter.add(egui::Shape::closed_line(
            points.into(),
            Stroke::new(1.5, color),
        ));
    }
}

/// Linha escolhível de uma lista (ferramentas das opções de fábrica); o ponto marca as que
/// têm padrão próprio.
fn list_row(ui: &mut egui::Ui, text: &str, selected: bool, changed: bool) -> egui::Response {
    let p = window_style::current();
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::click());
    let fill = if selected {
        p.surface_2
    } else if response.hovered() {
        p.surface
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, p.radius, fill);
    ui.painter().text(
        egui::pos2(rect.left() + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(14.0),
        if selected { p.text } else { p.muted },
    );
    if changed {
        ui.painter().circle_filled(
            egui::pos2(rect.right() - 10.0, rect.center().y),
            3.5,
            p.accent,
        );
    }
    let label = if changed {
        format!("{text}, com padrão próprio")
    } else {
        text.to_owned()
    };
    response.widget_info(|| egui::WidgetInfo::selected(Role::Tab, true, selected, &label));
    response
}

/// O config lido e os avisos, ou o erro da leitura.
type Parsed = Result<(StudioConfig, Vec<String>), String>;

/// Lê o texto do `studio.toml` (vazio vale o padrão) e diz o que ficou para trás.
fn read_config(source: &str) -> (Parsed, LoadProblem) {
    if source.trim().is_empty() {
        return (Ok((StudioConfig::default(), Vec::new())), LoadProblem::None);
    }
    match StudioConfig::parse(source) {
        Ok((cfg, found)) => {
            let problem = if found.is_empty() {
                LoadProblem::None
            } else {
                LoadProblem::Ignored(found.len())
            };
            (Ok((cfg, found)), problem)
        }
        Err(e) => (Err(e), LoadProblem::Broken),
    }
}

/// "1 item" ou "N itens".
fn items(n: usize) -> String {
    if n == 1 {
        "1 item".into()
    } else {
        format!("{n} itens")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;
    use std::path::PathBuf;
    use toolbox_core::studio::{self, Category, OptionKind, OptionValue, StudioOpen, ToolRef};
    use toolbox_core::{Action, Config};

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("toolbox-studio-page-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn draw_tools(
        ctx: &egui::Context,
        page: &mut StudioPage,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 2400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| page.tools_ui(ui),
        );
        output.textures_delta.clear();
        output
    }

    fn click_tool_control(ctx: &egui::Context, page: &mut StudioPage, pos: egui::Pos2) {
        draw_tools(ctx, page, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw_tools(
                ctx,
                page,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    }

    fn tools_context() -> egui::Context {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::window_fonts());
        ctx.enable_accesskit();
        ctx
    }

    fn tool_control(
        output: &egui::FullOutput,
        label: &str,
        row: Option<egui::Pos2>,
    ) -> (egui::accesskit::NodeId, egui::Rect) {
        output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find_map(|(id, node)| {
                let bounds = node.bounds()?;
                let rect = egui::Rect::from_min_max(
                    egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                    egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                );
                (node.label() == Some(label)
                    && row.is_none_or(|pos| (pos.y - rect.center().y).abs() < 16.0))
                .then_some((*id, rect))
            })
            .unwrap_or_else(|| panic!("Controle ausente: {label}"))
    }

    fn painted_text<'a>(
        output: &'a egui::FullOutput,
        label: &str,
    ) -> Option<&'a egui::epaint::TextShape> {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => Some(text),
            _ => None,
        })
    }

    #[test]
    fn tool_list_follows_light_theme() {
        let dir = temp_dir("light-tool-list");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let ctx = tools_context();
        let palette = window_style::BEGE;
        window_style::set_current(&ctx, palette);
        let draw = |page: &mut StudioPage, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 2400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    page_tabs(ui, &mut page.tab);
                    page.tools_ui(ui);
                },
            );
            output.textures_delta.clear();
            output
        };
        let output = draw(&mut page, vec![]);
        let spec = studio::tool(page.tool_order(Category::Text)[0]).unwrap();
        let pos = tool_control(&output, spec.name, None).1.center();
        let output = draw(&mut page, vec![egui::Event::PointerMoved(pos)]);
        let fixed_dark_colors = [
            Color32::from_rgb(22, 23, 28),
            Color32::from_rgb(138, 145, 157),
            Color32::from_rgb(75, 81, 96),
            Color32::WHITE,
            Color32::from_white_alpha(10),
            Color32::from_white_alpha(13),
            Color32::from_white_alpha(15),
            Color32::from_white_alpha(20),
            Color32::from_white_alpha(23),
            Color32::from_white_alpha(26),
        ];
        let mut colors = Vec::new();
        for shape in output.shapes {
            match shape.shape {
                egui::Shape::Rect(rect) => colors.extend([rect.fill, rect.stroke.color]),
                egui::Shape::Circle(circle) => colors.extend([circle.fill, circle.stroke.color]),
                egui::Shape::Path(path) => {
                    colors.push(path.fill);
                    if let egui::epaint::ColorMode::Solid(color) = path.stroke.color {
                        colors.push(color);
                    }
                }
                egui::Shape::LineSegment { stroke, .. } => colors.push(stroke.color),
                egui::Shape::Text(text) => colors.push(text.fallback_color),
                _ => {}
            }
        }
        for color in &colors {
            assert!(!fixed_dark_colors.contains(color), "cor fixa: {color:?}");
        }
        for color in [
            palette.surface,
            palette.surface_2,
            palette.border,
            palette.text,
            palette.muted,
        ] {
            assert!(colors.contains(&color), "cor da paleta ausente: {color:?}");
        }
        window_style::set_current(&ctx, window_style::COMANDO);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tool_row_tabs_follow_visual_order() {
        let dir = temp_dir("tool-row-tab-order");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let spec = studio::tool(page.tool_order(Category::Text)[1]).unwrap();
        let ctx = tools_context();
        let output = draw_tools(&ctx, &mut page, vec![]);
        let (switch, rect) = tool_control(&output, spec.name, None);
        let up = tool_control(&output, "Subir", Some(rect.center())).0;
        let down = tool_control(&output, "Descer", Some(rect.center())).0;
        let star = tool_control(&output, &format!("Favoritar {}", spec.name), None).0;
        draw_tools(
            &ctx,
            &mut page,
            vec![egui::Event::AccessKitActionRequest(
                egui::accesskit::ActionRequest {
                    action: egui::accesskit::Action::Focus,
                    target_tree: egui::accesskit::TreeId::ROOT,
                    target_node: up,
                    data: None,
                },
            )],
        );
        for next in [down, star, switch] {
            let output = draw_tools(
                &ctx,
                &mut page,
                vec![key_event(egui::Key::Tab, egui::Modifiers::NONE)],
            );
            assert_eq!(output.platform_output.accesskit_update.unwrap().focus, next);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn truncated_tool_description_has_full_tooltip() {
        let ctx = tools_context();
        ctx.all_styles_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let spec = studio::tool("dev.codec").unwrap();
        let draw = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(350.0, 180.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let mut enabled = true;
                    tool_row(ui, spec, (1, 3), Color32::BLUE, false, &mut enabled);
                },
            );
            output.textures_delta.clear();
            output
        };
        let output = draw(vec![]);
        let description = painted_text(&output, spec.description).unwrap();
        assert!(description.galley.elided);
        let pos = description.visual_bounding_rect().center();
        draw(vec![egui::Event::PointerMoved(pos)]);
        let output = draw(vec![]);
        assert!(output.shapes.iter().any(|shape| matches!(
            &shape.shape,
            egui::Shape::Text(text) if text.galley.text() == spec.description && !text.galley.elided
        )));
    }

    #[test]
    fn move_up_moves_up_and_down_moves_down() {
        let dir = temp_dir("move-buttons");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let original = page.tool_order(Category::Text);
        let label = format!("Favoritar {}", studio::tool(original[1]).unwrap().name);
        let ctx = tools_context();
        draw_tools(&ctx, &mut page, vec![]);
        let output = draw_tools(&ctx, &mut page, vec![]);
        let row = tool_control(&output, &label, None).1.center();
        let up = tool_control(&output, "Subir", Some(row)).1.center();
        let down = tool_control(&output, "Descer", Some(row)).1.center();
        assert!(up.x < down.x, "Subir deve vir antes de Descer na linha");
        click_tool_control(&ctx, &mut page, up);
        assert_eq!(
            page.tool_order(Category::Text)[..2],
            [original[1], original[0]]
        );

        let output = draw_tools(&ctx, &mut page, vec![]);
        let row = tool_control(&output, &label, None).1.center();
        let down = tool_control(&output, "Descer", Some(row)).1.center();
        click_tool_control(&ctx, &mut page, down);
        assert_eq!(page.tool_order(Category::Text), original);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn row_arrows_only_on_hover_or_focus() {
        fn arrows_painted(output: &egui::FullOutput, rect: egui::Rect) -> bool {
            output.shapes.iter().any(|shape| {
                matches!(shape.shape, egui::Shape::Path(_) | egui::Shape::Text(_))
                    && rect.contains_rect(shape.shape.visual_bounding_rect())
            })
        }

        let dir = temp_dir("arrow-visibility");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let spec = studio::tool(page.tool_order(Category::Text)[1]).unwrap();
        let ctx = tools_context();
        draw_tools(&ctx, &mut page, vec![]);
        let output = draw_tools(&ctx, &mut page, vec![]);
        let (star_id, star) = tool_control(&output, &format!("Favoritar {}", spec.name), None);
        let up = tool_control(&output, "Subir", Some(star.center())).1;
        let down = tool_control(&output, "Descer", Some(star.center())).1;
        assert!(!arrows_painted(&output, up));
        assert!(!arrows_painted(&output, down));

        let output = draw_tools(
            &ctx,
            &mut page,
            vec![egui::Event::PointerMoved(star.center())],
        );
        assert!(arrows_painted(&output, up));
        assert!(arrows_painted(&output, down));

        let output = draw_tools(
            &ctx,
            &mut page,
            vec![
                egui::Event::PointerGone,
                egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
                    action: egui::accesskit::Action::Focus,
                    target_tree: egui::accesskit::TreeId::ROOT,
                    target_node: star_id,
                    data: None,
                }),
            ],
        );
        assert!(arrows_painted(&output, up));
        assert!(arrows_painted(&output, down));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn disabled_tool_row_is_dimmed() {
        let dir = temp_dir("tool-opacity");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let spec = studio::tool(page.tool_order(Category::Text)[0]).unwrap();
        let ctx = tools_context();
        let output = draw_tools(&ctx, &mut page, vec![]);
        assert_eq!(
            painted_text(&output, spec.name).unwrap().fallback_color.a(),
            255
        );

        page.set_enabled(spec.id, false);
        let output = draw_tools(&ctx, &mut page, vec![]);
        assert_eq!(
            painted_text(&output, spec.name).unwrap().fallback_color.a(),
            128
        );
        let switch = tool_control(&output, spec.name, None).1.center();
        click_tool_control(&ctx, &mut page, switch);
        assert!(!page.cfg.disabled.iter().any(|id| id == spec.id));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn variant_chips_toggle_favorite() {
        let dir = temp_dir("variant-chip");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let spec = studio::tool("text.case").unwrap();
        let variant = &spec.variants[0];
        let reference = ToolRef(format!("{}#{}", spec.id, variant.id));
        let label = format!("Favoritar {} · {}", spec.name, variant.label);
        let ctx = tools_context();
        for favorite in [true, false] {
            let output = draw_tools(&ctx, &mut page, vec![]);
            let chip = tool_control(&output, &label, None).1;
            let text = painted_text(&output, variant.label)
                .unwrap()
                .visual_bounding_rect();
            assert_eq!(chip.height(), 24.0);
            assert!(
                chip.contains(text.center()),
                "o texto faz parte da ficha clicável"
            );
            click_tool_control(&ctx, &mut page, text.center());
            assert_eq!(page.cfg.favorites.contains(&reference), favorite);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn favorites_empty_state() {
        let dir = temp_dir("favorites-empty");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        page.cfg.favorites.clear();
        let ctx = tools_context();
        let output = draw_tools(&ctx, &mut page, vec![]);
        let title = painted_text(&output, "Nenhuma favorita").unwrap();
        let hint = painted_text(
            &output,
            "Use a estrela ao lado de uma ferramenta ou variante.",
        )
        .unwrap();
        assert!((title.visual_bounding_rect().center().x - 450.0).abs() < 1.0);
        assert!(hint.pos.y > title.pos.y);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn draw_collections(
        ctx: &egui::Context,
        page: &mut StudioPage,
        width: f32,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 1600.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                page.collections_ui(ui, &[], &mut Vec::new());
            },
        );
        output.textures_delta.clear();
        output
    }

    fn click_collection(ctx: &egui::Context, page: &mut StudioPage, label: &str) {
        draw_collections(ctx, page, 900.0, vec![]);
        let output = draw_collections(ctx, page, 900.0, vec![]);
        let pos = tool_control(&output, label, None).1.center();
        draw_collections(ctx, page, 900.0, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw_collections(
                ctx,
                page,
                900.0,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    }

    fn key_event(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn replace_text(text: &str) -> Vec<egui::Event> {
        vec![
            key_event(
                egui::Key::A,
                egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
            ),
            egui::Event::Text(text.into()),
        ]
    }

    #[test]
    fn recipe_and_set_cards_share_header() {
        let dir = temp_dir("shared-header");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let recipe = page.add_recipe();
        let set = page.add_set();
        page.picker = None;
        let step = step_for(&page.cfg, &ToolRef("text.clean".into())).unwrap();
        page.cfg.recipes[0].steps.push(step);
        page.cfg.sets[0].tools.push(ToolRef::recipe(&recipe));
        let ctx = tools_context();
        let output = draw_collections(&ctx, &mut page, 900.0, vec![]);
        let recipe_edit = tool_control(&output, &format!("Renomear {recipe}"), None).1;
        let set_edit = tool_control(&output, &format!("Renomear {set}"), None).1;
        assert_eq!(recipe_edit.size(), egui::Vec2::splat(28.0));
        assert_eq!(recipe_edit.size(), set_edit.size());
        assert_eq!(recipe_edit.center().y, set_edit.center().y);
        assert!(painted_text(&output, "1 passo").is_some());
        assert!(painted_text(&output, "1 item · em 0 pílulas").is_some());
        assert!(painted_text(&output, "receita").is_some());

        click_collection(&ctx, &mut page, &format!("Recolher {set}"));
        let output = draw_collections(&ctx, &mut page, 900.0, vec![]);
        assert!(find_by_label(&output, &format!("Expandir {set}")).is_some());
        assert!(find_by_label(&output, "Aparência").is_none());
        assert!(find_by_label(&output, "+ Adicionar ferramenta").is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rename_in_place_enter_saves_esc_cancels() {
        let dir = temp_dir("rename-in-place");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let recipe = page.add_recipe();
        let set = page.add_set();
        page.picker = None;
        let ctx = tools_context();
        click_collection(&ctx, &mut page, &format!("Renomear {recipe}"));
        let output = draw_collections(&ctx, &mut page, 900.0, vec![]);
        let (editor, _) = tool_control(&output, "Nome", None);
        assert_eq!(
            output.platform_output.accesskit_update.unwrap().focus,
            editor
        );
        draw_collections(&ctx, &mut page, 900.0, replace_text("Faxina"));
        draw_collections(
            &ctx,
            &mut page,
            900.0,
            vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(page.cfg.recipe("Faxina").is_some());
        assert!(page.renaming.is_none());

        click_collection(&ctx, &mut page, &format!("Renomear {set}"));
        draw_collections(&ctx, &mut page, 900.0, vec![]);
        draw_collections(&ctx, &mut page, 900.0, replace_text("Descartar este nome"));
        draw_collections(
            &ctx,
            &mut page,
            900.0,
            vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(page.cfg.set(&set).is_some());
        assert!(page.cfg.set("Descartar este nome").is_none());
        assert!(page.renaming.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rename_keeps_layout_below_header() {
        let dir = temp_dir("rename-layout");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let set = page.add_set();
        page.picker = None;
        let reference = ToolRef("text.clean".into());
        let label = format!("Tirar {}", ref_label(&reference));
        page.cfg.sets[0].tools.push(reference);
        let ctx = tools_context();
        let widths = [759.0, 900.0];
        let initial_items = widths.map(|width| {
            let output = draw_collections(&ctx, &mut page, width, vec![]);
            tool_control(&output, &label, None).1
        });

        click_collection(&ctx, &mut page, &format!("Renomear {set}"));
        for (width, first_item) in widths.into_iter().zip(initial_items) {
            let editing = draw_collections(&ctx, &mut page, width, vec![]);
            let item_while_editing = tool_control(&editing, &label, None).1;
            let subtitle = painted_text(&editing, "1 item · em 0 pílulas").unwrap();
            assert_eq!(item_while_editing, first_item, "largura {width}");
            assert!(item_while_editing.top() > subtitle.visual_bounding_rect().bottom());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn click_collection_pos(ctx: &egui::Context, page: &mut StudioPage, pos: egui::Pos2) {
        draw_collections(ctx, page, 900.0, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw_collections(
                ctx,
                page,
                900.0,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    }

    fn first_by_y(output: &egui::FullOutput, label: &str) -> egui::Rect {
        output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .filter_map(|(_, node)| {
                let bounds = node.bounds()?;
                (node.label() == Some(label)).then_some(egui::Rect::from_min_max(
                    egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                    egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                ))
            })
            .min_by(|a, b| a.top().total_cmp(&b.top()))
            .unwrap_or_else(|| panic!("Controle ausente: {label}"))
    }

    #[test]
    fn rename_commits_on_focus_loss() {
        let dir = temp_dir("rename-focus-loss");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let set = page.add_set();
        let duplicate = page.add_set();
        page.picker = None;
        let ctx = tools_context();
        click_collection(&ctx, &mut page, &format!("Renomear {set}"));
        draw_collections(&ctx, &mut page, 900.0, vec![]);
        draw_collections(&ctx, &mut page, 900.0, replace_text(&duplicate));
        let out = draw_collections(&ctx, &mut page, 900.0, vec![]);
        click_collection_pos(&ctx, &mut page, first_by_y(&out, "Aparência").center());
        assert!(page.cfg.set(&set).is_some());
        assert_eq!(
            page.renaming.as_ref().unwrap().problem.as_deref(),
            Some("Já existe um conjunto com esse nome.")
        );
        // Fecha Aparência se o clique do erro a abriu, para conferir que o clique válido abaixo
        // realmente abre Aparência do cartão renomeado.
        let mid = draw_collections(&ctx, &mut page, 900.0, vec![]);
        if find_by_label(&mid, "Mostrar no seletor do Estúdio").is_some() {
            click_collection_pos(&ctx, &mut page, first_by_y(&mid, "Aparência").center());
        }
        let before_valid = draw_collections(&ctx, &mut page, 900.0, vec![]);
        assert!(
            find_by_label(&before_valid, "Mostrar no seletor do Estúdio").is_none(),
            "Aparência deve começar recolhida antes do clique"
        );
        click_collection(&ctx, &mut page, "Nome");
        draw_collections(&ctx, &mut page, 900.0, replace_text(" Rotina "));
        let out = draw_collections(&ctx, &mut page, 900.0, vec![]);
        click_collection_pos(&ctx, &mut page, first_by_y(&out, "Aparência").center());
        assert!(page.renaming.is_none());
        assert!(page.cfg.set("Rotina").is_some());
        assert!(page.cfg.set(&set).is_none());
        let after_valid = draw_collections(&ctx, &mut page, 900.0, vec![]);
        assert!(
            find_by_label(&after_valid, "Mostrar no seletor do Estúdio").is_some(),
            "o clique em Aparência que gravou o nome também deve abrir Aparência"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn add_collection_commits_pending_rename() {
        let dir = temp_dir("add-commits-rename");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let recipe = page.add_recipe();
        let set = page.add_set();
        let set_dup = page.add_set();
        page.picker = None;
        let ctx = tools_context();

        // Renomear receita e clicar "+ Nova receita" na mesma coluna grava o nome.
        click_collection(&ctx, &mut page, &format!("Renomear {recipe}"));
        draw_collections(&ctx, &mut page, 900.0, vec![]);
        draw_collections(&ctx, &mut page, 900.0, replace_text("Faxina"));
        click_collection(&ctx, &mut page, "+ Nova receita");
        assert!(page.renaming.is_none());
        assert!(
            page.cfg.recipe("Faxina").is_some(),
            "clicar '+ Nova receita' não pode descartar o nome digitado"
        );
        assert_eq!(page.cfg.recipes.len(), 2);

        // Renomear conjunto e clicar "+ Novo conjunto" na mesma coluna grava o nome.
        page.picker = None;
        click_collection(&ctx, &mut page, &format!("Renomear {set}"));
        draw_collections(&ctx, &mut page, 900.0, vec![]);
        draw_collections(&ctx, &mut page, 900.0, replace_text("Rotina"));
        click_collection(&ctx, &mut page, "+ Novo conjunto");
        assert!(page.renaming.is_none());
        assert!(
            page.cfg.set("Rotina").is_some(),
            "clicar '+ Novo conjunto' não pode descartar o nome digitado"
        );
        assert_eq!(page.cfg.sets.len(), 3);

        // Nome inválido (repetido) ao clicar "+ Novo conjunto" mantém o erro visível sem descartar.
        page.picker = None;
        click_collection(&ctx, &mut page, &format!("Renomear {set_dup}"));
        draw_collections(&ctx, &mut page, 900.0, vec![]);
        draw_collections(&ctx, &mut page, 900.0, replace_text("Rotina"));
        click_collection(&ctx, &mut page, "+ Novo conjunto");
        assert!(
            page.renaming
                .as_ref()
                .and_then(|r| r.problem.as_deref())
                .is_some(),
            "nome inválido não pode ser descartado sem aviso ao clicar '+ Novo conjunto'"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rename_preserves_card_state_and_first_click_on_menu_and_appearance() {
        let dir = temp_dir("rename-stable-id");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let set = page.add_set();
        page.picker = None;
        let ctx = tools_context();

        // 1) Aparência aberta continua aberta após renomear com Enter.
        click_collection(&ctx, &mut page, "Aparência");
        let opened = draw_collections(&ctx, &mut page, 900.0, vec![]);
        assert!(find_by_label(&opened, "Mostrar no seletor do Estúdio").is_some());

        click_collection(&ctx, &mut page, &format!("Renomear {set}"));
        draw_collections(&ctx, &mut page, 900.0, vec![]);
        draw_collections(&ctx, &mut page, 900.0, replace_text("Alfa"));
        draw_collections(
            &ctx,
            &mut page,
            900.0,
            vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(page.cfg.set("Alfa").is_some());
        let after_enter = draw_collections(&ctx, &mut page, 900.0, vec![]);
        assert!(
            find_by_label(&after_enter, "Mostrar no seletor do Estúdio").is_some(),
            "Aparência deve continuar aberta depois de renomear"
        );

        // 2) Renomear e clicar "⋯" na 1ª vez grava o nome E abre o menu.
        click_collection(&ctx, &mut page, "Renomear Alfa");
        draw_collections(&ctx, &mut page, 900.0, vec![]);
        draw_collections(&ctx, &mut page, 900.0, replace_text("Beta"));
        click_collection(&ctx, &mut page, "Mais ações para Alfa");
        assert!(page.cfg.set("Beta").is_some());
        let menu_open = draw_collections(&ctx, &mut page, 900.0, vec![]);
        assert!(
            find_by_label(&menu_open, "Duplicar").is_some(),
            "1º clique em ⋯ após renomear deve abrir o menu"
        );

        // Fecha menu, recolhe o cartão e renomeia: deve continuar recolhido.
        draw_collections(
            &ctx,
            &mut page,
            900.0,
            vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        click_collection(&ctx, &mut page, "Recolher Beta");
        let collapsed = draw_collections(&ctx, &mut page, 900.0, vec![]);
        assert!(find_by_label(&collapsed, "Expandir Beta").is_some());

        click_collection(&ctx, &mut page, "Renomear Beta");
        draw_collections(&ctx, &mut page, 900.0, vec![]);
        draw_collections(&ctx, &mut page, 900.0, replace_text("Gama"));
        draw_collections(
            &ctx,
            &mut page,
            900.0,
            vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        let still_collapsed = draw_collections(&ctx, &mut page, 900.0, vec![]);
        assert!(
            find_by_label(&still_collapsed, "Expandir Gama").is_some(),
            "cartão recolhido deve continuar recolhido depois de renomear"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn window_blur_does_not_commit_rename() {
        let dir = temp_dir("rename-window-blur");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let set = page.add_set();
        page.picker = None;
        let ctx = tools_context();

        click_collection(&ctx, &mut page, &format!("Renomear {set}"));
        draw_collections(&ctx, &mut page, 900.0, vec![]);
        draw_collections(&ctx, &mut page, 900.0, replace_text("Em edição"));

        // Simula Alt-Tab (janela perde o foco do SO).
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 1600.0),
                )),
                focused: false,
                events: vec![egui::Event::WindowFocused(false)],
                ..Default::default()
            },
            |ui| page.collections_ui(ui, &[], &mut Vec::new()),
        );
        out.textures_delta.clear();
        assert!(
            page.renaming.is_some(),
            "trocar de janela (Alt-Tab) não deve encerrar a edição do nome"
        );
        assert_eq!(
            page.renaming.as_ref().map(|r| r.draft.as_str()),
            Some("Em edição")
        );
        assert!(page.cfg.set("Em edição").is_none());

        // Volta o foco para a janela e confirma com Enter.
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 1600.0),
                )),
                focused: true,
                events: vec![
                    egui::Event::WindowFocused(true),
                    key_event(egui::Key::Enter, egui::Modifiers::NONE),
                ],
                ..Default::default()
            },
            |ui| page.collections_ui(ui, &[], &mut Vec::new()),
        );
        out.textures_delta.clear();
        assert!(page.renaming.is_none());
        assert!(page.cfg.set("Em edição").is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn favorite_star_has_contrast_in_light_theme() {
        fn lum(c: Color32) -> f32 {
            let linear = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
        }
        let contrast = |a, b| {
            let (a, b): (f32, f32) = (lum(a), lum(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for (key, p) in [
            ("adesivo", window_style::ADESIVO),
            ("bege", window_style::BEGE),
            ("jellykit", window_style::JELLYKIT),
        ] {
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::window_fonts());
            window_style::set_current(&ctx, p);
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let rect = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), Vec2::splat(24.0));
                star_button(ui, rect, true, "estrela");
                variant_chip(ui, "chip", "chip", true);
            });
            output.textures_delta.clear();
            let stars: Vec<Color32> = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Mesh(mesh) => mesh.vertices.first().map(|v| v.color),
                    _ => None,
                })
                .collect();
            assert_eq!(stars.len(), 2, "{key}");
            for star in stars {
                for bg in [p.panel, p.surface, p.surface_2] {
                    let ratio = contrast(star, bg);
                    assert!(ratio >= 3.0, "{key}: {ratio:.2} sobre {bg:?}");
                }
            }
        }
    }

    #[test]
    fn footer_never_says_saved_with_hidden_pending() {
        let dir = temp_dir("footer-hidden-pending");
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        std::fs::write(
            dir.join(studio::config::STUDIO_FILE),
            "[[sets]]\nname = 'Diário'\ntools = ['text.clean']",
        )
        .unwrap();
        let mut app = crate::test_settings(path).unwrap();
        app.studio_page.renaming = Some(CollectionRename {
            target: StudioOpen::Set {
                name: "Diário".into(),
            },
            draft: "   ".into(),
            problem: None,
            focus_on_open: false,
        });
        app.section = crate::Section::General;
        app.config.motion_loop = !app.config.motion_loop;
        app.save_all();

        let ctx = egui::Context::default();
        ctx.set_fonts(crate::window_fonts());
        let footer = |app: &mut crate::Settings| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(1200.0, 100.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    app.save_footer(ui);
                },
            );
            output.textures_delta.clear();
            output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let texts = footer(&mut app);
        assert!(!texts.iter().any(|t| t == "Salvo."), "{texts:?}");
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with("Salvo, menos Estúdio: ")),
            "{texts:?}"
        );

        // Desistindo do nome, o aviso parcial não fica para trás.
        app.studio_page.renaming = None;
        let texts = footer(&mut app);
        assert!(
            !texts.iter().any(|t| t.starts_with("Salvo, menos")),
            "{texts:?}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_rename_in_hidden_tab_does_not_block_saving_other_pages() {
        let dir = temp_dir("hidden-invalid-rename");
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        std::fs::write(
            dir.join(studio::config::STUDIO_FILE),
            "[[sets]]\nname = 'Diário'\ntools = ['text.clean']",
        )
        .unwrap();
        let mut app = crate::test_settings(path.clone()).unwrap();
        app.section = crate::Section::Studio;
        app.studio_page.tab = Tab::Collections;

        // Deixa um nome inválido (vazio) em edição na aba Receitas e conjuntos.
        app.studio_page.renaming = Some(CollectionRename {
            target: StudioOpen::Set {
                name: "Diário".into(),
            },
            draft: "   ".into(),
            problem: None,
            focus_on_open: false,
        });

        // Na própria aba, Salvar bloqueia e mostra o erro.
        app.save_all();
        assert!(
            app.status.contains("Falta corrigir"),
            "na própria aba deve acusar o erro: {}",
            app.status
        );
        assert!(
            app.studio_page
                .renaming
                .as_ref()
                .and_then(|r| r.problem.as_deref())
                .is_some()
        );

        // Em outra página (Geral), o nome inválido oculto não pode bloquear o Salvar.
        app.section = crate::Section::General;
        app.config.show_descriptions = !app.config.show_descriptions;
        app.menu_page
            .set_show_descriptions(app.config.show_descriptions);
        let expected_desc = app.config.show_descriptions;
        app.save_all();
        assert!(
            !app.status.contains("Falta corrigir"),
            "erro oculto no Estúdio não pode bloquear Salvar em Geral: {}",
            app.status
        );
        let saved_cfg = Config::from_toml_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved_cfg.show_descriptions, expected_desc);
        // O erro continua registrado na aba Receitas e conjuntos para quando a pessoa voltar.
        assert!(
            app.studio_page
                .renaming
                .as_ref()
                .and_then(|r| r.problem.as_deref())
                .is_some()
        );

        // Em outra aba do próprio Estúdio (Ferramentas), também não bloqueia salvar favoritas.
        app.section = crate::Section::Studio;
        app.studio_page.tab = Tab::Tools;
        app.studio_page
            .toggle_favorite(ToolRef("text.clean".into()));
        app.save_all();
        assert!(
            !app.status.contains("Falta corrigir"),
            "erro oculto em Receitas e conjuntos não pode bloquear Salvar em Ferramentas: {}",
            app.status
        );
        let (saved_studio, _) = studio::config::load(&dir);
        assert_eq!(saved_studio.favorites, [ToolRef("text.clean".into())]);
        assert!(saved_studio.set("Diário").is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unsaved_dot_counts_name_being_edited() {
        let dir = temp_dir("unsaved-dot-rename");
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        std::fs::write(
            dir.join(studio::config::STUDIO_FILE),
            "[[sets]]\nname = 'Diário'\ntools = ['text.clean']",
        )
        .unwrap();
        let mut app = crate::test_settings(path).unwrap();
        app.section = crate::Section::Studio;
        app.studio_page.tab = Tab::Collections;
        assert!(!app.section_pending(crate::Section::Studio));

        let ctx = tools_context();
        let draw = |app: &mut crate::Settings, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 1000.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest()),
            );
            output.textures_delta.clear();
            output
        };
        draw(&mut app, vec![]);
        let pos = tool_control(&draw(&mut app, vec![]), "Renomear Diário", None)
            .1
            .center();
        draw(&mut app, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw(
                &mut app,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        draw(&mut app, vec![]);
        draw(&mut app, replace_text("Rotina"));
        let out = draw(&mut app, vec![]);
        assert!(
            app.section_pending(crate::Section::Studio),
            "ponto não salvo da barra lateral deve contar o nome em edição"
        );
        assert!(
            find_by_label(&out, "Estúdio, alterações não salvas").is_some(),
            "botão lateral do Estúdio deve anunciar alterações não salvas"
        );
        draw(
            &mut app,
            vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        let after_cancel = draw(&mut app, vec![]);
        assert!(!app.section_pending(crate::Section::Studio));
        assert!(find_by_label(&after_cancel, "Estúdio, alterações não salvas").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn favorite_stars_are_yellow_not_accent() {
        let dir = temp_dir("yellow-star");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        page.toggle_favorite(ToolRef("text.clean".into()));
        page.toggle_favorite(ToolRef("text.case#camel".into()));
        let ctx = tools_context();
        let palette = window_style::COMANDO;
        let expected = Color32::from_rgb(0xFC, 0xD3, 0x4D);
        assert_ne!(palette.accent, expected);
        window_style::set_current(&ctx, palette);
        let output = draw_tools(&ctx, &mut page, vec![]);

        let star_rect = tool_control(&output, "Favoritar Limpar texto", None).1;
        let variant_rect = tool_control(&output, "Favoritar Caixa · camelCase", None).1;
        let mesh_colors_in = |bounds: egui::Rect| -> Vec<Color32> {
            output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Mesh(mesh) if bounds.contains_rect(mesh.calc_bounds()) => {
                        Some(mesh.vertices.iter().map(|v| v.color).collect::<Vec<_>>())
                    }
                    _ => None,
                })
                .flatten()
                .collect()
        };
        let row_star_colors = mesh_colors_in(star_rect);
        assert!(
            !row_star_colors.is_empty() && row_star_colors.iter().all(|c| *c == expected),
            "estrela da linha deve ser amarela (#FCD34D), obtido: {row_star_colors:?}"
        );
        let variant_star_colors = mesh_colors_in(variant_rect);
        assert!(
            !variant_star_colors.is_empty() && variant_star_colors.iter().all(|c| *c == expected),
            "estrela da variante deve ser amarela (#FCD34D), obtido: {variant_star_colors:?}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn global_save_includes_the_name_being_edited() {
        let dir = temp_dir("save-rename");
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        std::fs::write(
            dir.join(studio::config::STUDIO_FILE),
            "[[sets]]\nname = 'Diário'\ntools = ['text.clean']",
        )
        .unwrap();
        let mut app = crate::test_settings(path).unwrap();
        app.section = crate::Section::Studio;
        app.studio_page.tab = Tab::Collections;
        let ctx = tools_context();
        let mut draw = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 1000.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| eframe::App::ui(&mut app, ui, &mut eframe::Frame::_new_kittest()),
            );
            output.textures_delta.clear();
            output
        };
        for (label, after_click) in [
            ("Renomear Diário", replace_text("Rotina")),
            ("Salvar", vec![]),
        ] {
            draw(vec![]);
            let pos = tool_control(&draw(vec![]), label, None).1.center();
            draw(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                draw(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
            draw(vec![]);
            draw(after_click);
        }
        assert!(app.studio_page.renaming.is_none());
        assert_eq!(app.pending_count(), 0, "{}", app.status);
        let (saved, warnings) = studio::config::load(&dir);
        assert!(warnings.is_empty());
        assert!(saved.set("Rotina").is_some());
        assert!(saved.set("Diário").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn delete_only_inside_menu() {
        let dir = temp_dir("collection-menu");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let recipe = page.add_recipe();
        let set = page.add_set();
        page.picker = None;
        page.cfg.sets[0].tools.push(ToolRef::recipe(&recipe));
        page.cfg.sets[0].icon = Some("globo".into());
        let ctx = tools_context();
        let output = draw_collections(&ctx, &mut page, 900.0, vec![]);
        assert!(find_by_label(&output, "Apagar").is_none());
        assert!(find_by_label(&output, "Duplicar").is_none());

        click_collection(&ctx, &mut page, &format!("Mais ações para {set}"));
        click_collection(&ctx, &mut page, "Duplicar");
        assert_eq!(page.cfg.sets.len(), 2);
        assert_eq!(page.cfg.sets[1].tools, page.cfg.sets[0].tools);
        assert_eq!(page.cfg.sets[1].icon, page.cfg.sets[0].icon);
        assert_ne!(page.cfg.sets[1].name, set);

        let step = step_for(&page.cfg, &ToolRef("text.clean".into())).unwrap();
        page.cfg.recipes[0].steps.push(step);
        click_collection(&ctx, &mut page, &format!("Mais ações para {recipe}"));
        click_collection(&ctx, &mut page, "Duplicar");
        assert_eq!(page.cfg.recipes.len(), 2);
        assert_eq!(page.cfg.recipes[1].steps, page.cfg.recipes[0].steps);
        assert_ne!(page.cfg.recipes[1].name, recipe);

        click_collection(&ctx, &mut page, &format!("Mais ações para {recipe}"));
        click_collection(&ctx, &mut page, "Apagar");
        assert!(page.confirm_text().is_some());
        assert!(
            page.cfg.recipe(&recipe).is_some(),
            "o menu pede confirmação"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn add_picker_keyboard_and_nothing_found() {
        let dir = temp_dir("collection-picker");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let name = page.add_recipe();
        let target = StudioOpen::Recipe { name };
        page.picker = None;
        let ctx = tools_context();
        click_collection(&ctx, &mut page, "+ Adicionar ferramenta");
        let output = draw_collections(&ctx, &mut page, 900.0, vec![]);
        let (editor, _) = tool_control(&output, "Buscar ferramenta para o próximo passo", None);
        assert_eq!(
            output.platform_output.accesskit_update.unwrap().focus,
            editor
        );
        let output = draw_collections(
            &ctx,
            &mut page,
            900.0,
            vec![egui::Event::Text("zzzqxx".into())],
        );
        assert!(painted_text(&output, "Nada encontrado para “zzzqxx”").is_some());
        draw_collections(
            &ctx,
            &mut page,
            900.0,
            vec![key_event(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert!(page.cfg.recipes[0].steps.is_empty());

        let query = "base64";
        let offers = picker_results(&page.cfg.recipes, &target, query);
        assert!(offers.len() >= 2);
        draw_collections(&ctx, &mut page, 900.0, replace_text(query));
        for key in [
            egui::Key::ArrowDown,
            egui::Key::ArrowDown,
            egui::Key::ArrowUp,
            egui::Key::Enter,
        ] {
            draw_collections(
                &ctx,
                &mut page,
                900.0,
                vec![key_event(key, egui::Modifiers::NONE)],
            );
        }
        assert_eq!(
            page.cfg.recipes[0].steps,
            [step_for(&page.cfg, &offers[1].0).unwrap()]
        );
        draw_collections(
            &ctx,
            &mut page,
            900.0,
            vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(page.picker.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn collections_stack_below_760px() {
        let dir = temp_dir("collection-stack");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let ctx = tools_context();
        let output = draw_collections(&ctx, &mut page, 759.0, vec![]);
        let recipes = painted_text(&output, "Receitas").unwrap().pos;
        let sets = painted_text(&output, "Conjuntos").unwrap().pos;
        assert_eq!(recipes.x, sets.x);
        assert!(sets.y > recipes.y + 150.0);

        let output = draw_collections(&ctx, &mut page, 760.0, vec![]);
        let recipes = painted_text(&output, "Receitas").unwrap().pos;
        let sets = painted_text(&output, "Conjuntos").unwrap().pos;
        assert_eq!(recipes.y, sets.y);
        assert!(sets.x > recipes.x);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn empty_collections_show_create_block() {
        let dir = temp_dir("collections-empty");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let ctx = tools_context();
        let output = draw_collections(&ctx, &mut page, 900.0, vec![]);
        assert!(painted_text(&output, "Crie sua primeira receita").is_some());
        assert!(painted_text(&output, "Crie seu primeiro conjunto").is_some());
        assert!(find_by_label(&output, "Criar conjunto").is_some());
        click_collection(&ctx, &mut page, "Criar receita");
        assert_eq!(page.cfg.recipes.len(), 1);
        assert!(page.picker.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn studio_page_saves_favorites_and_order() {
        let dir = temp_dir("order");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        assert!(!page.has_pending());
        page.toggle_favorite(ToolRef("text.case#camel".into()));
        page.toggle_favorite(ToolRef("text.clean".into()));
        let order = page.tool_order(Category::Text);
        let (first, second) = (order[0], order[1]);
        page.move_tool(Category::Text, 1, 0);
        assert_eq!(page.tool_order(Category::Text)[..2], [second, first]);
        page.move_favorite(1, 0);
        page.set_enabled(first, false);
        assert!(page.pending_count() >= 3);
        page.save().unwrap();
        assert!(!page.has_pending());
        let (saved, warnings) = studio::config::load(&dir);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            saved.favorites,
            [
                ToolRef("text.clean".into()),
                ToolRef("text.case#camel".into())
            ]
        );
        assert_eq!(saved.order[&Category::Text][..2], [second, first]);
        assert_eq!(saved.disabled, [first]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ignored_items_are_not_dropped_without_confirmation() {
        let dir = temp_dir("ignored");
        let file = dir.join("studio.toml");
        let source = "favorites = [\"text.clean\", \"text.id_antigo\"]\n\
\n\
[[recipes]]\n\
name = \"Limpeza\"\n\
steps = [{ Tool = { id = \"text.id_antigo\", values = {} } }, { Tool = { id = \"text.clean\", values = {} } }]\n";
        std::fs::write(&file, source).unwrap();
        let mut page = StudioPage::load(&dir.join("config.toml"));
        assert_eq!(page.warnings.len(), 2, "{:?}", page.warnings);
        // Sem mudança, nada bloqueia o salvar das outras páginas.
        assert_eq!(page.save_problem(), None);
        page.toggle_favorite(ToolRef("text.case#camel".into()));
        let problem = page.save_problem().unwrap();
        assert!(problem.contains("2 itens"), "{problem}");
        assert!(page.save().is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), source);
        // Confirmado, o salvar segue e os itens que não resolvem saem.
        page.accept_discard();
        assert_eq!(page.save_problem(), None);
        page.save().unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("id_antigo"), "{text}");
        assert!(text.contains("text.case#camel"), "{text}");
        assert!(page.warnings.is_empty());
        // Depois de gravado, o arquivo não tem mais o que ignorar.
        page.toggle_favorite(ToolRef("text.clean".into()));
        assert_eq!(page.save_problem(), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn broken_studio_toml_is_backed_up_before_first_save() {
        let dir = temp_dir("broken");
        let file = dir.join("studio.toml");
        // TOML válido, mas `favorites` com tipo errado: a leitura falha inteira.
        let source = "# minhas notas\nfavorites = 3\n";
        std::fs::write(&file, source).unwrap();
        let mut page = StudioPage::load(&dir.join("config.toml"));
        assert!(!page.warnings.is_empty());
        page.toggle_favorite(ToolRef("text.clean".into()));
        assert!(page.save_problem().unwrap().contains("studio.toml.bak"));
        assert!(page.save().is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), source);
        page.accept_discard();
        page.save().unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("studio.toml.bak")).unwrap(),
            source
        );
        let (saved, warnings) = studio::config::load(&dir);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(saved.favorites, [ToolRef("text.clean".into())]);
        // A cópia é só antes do primeiro salvar.
        page.toggle_favorite(ToolRef("text.case#camel".into()));
        page.save().unwrap();
        assert!(!dir.join("studio.toml.bak.1").exists());
        // Uma cópia que já existe nunca é sobrescrita.
        std::fs::write(&file, "favorites = 3\n").unwrap();
        assert_eq!(
            storage::backup_studio(&file).unwrap(),
            Some(dir.join("studio.toml.bak.1"))
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("studio.toml.bak")).unwrap(),
            source
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn set_offers_recipes_and_follows_rename_and_delete() {
        let dir = temp_dir("set-recipe");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let recipe = page.add_recipe();
        let recipe_target = StudioOpen::Recipe {
            name: recipe.clone(),
        };
        page.apply(&recipe_target, Edit::Add(ToolRef("text.clean".into())), 0);
        let set = page.add_set();
        let set_target = StudioOpen::Set { name: set.clone() };

        let offered = picker_results(&page.config().recipes, &set_target, "receita nova");
        assert!(offered.iter().any(|(r, _)| *r == ToolRef::recipe(&recipe)));
        // Receita não entra dentro de receita.
        assert!(
            picker_results(&page.config().recipes, &recipe_target, "")
                .iter()
                .all(|(r, _)| r.recipe_name().is_none())
        );

        page.apply(&set_target, Edit::Add(ToolRef::recipe(&recipe)), 0);
        page.apply(&set_target, Edit::Add(ToolRef("text.sort".into())), 0);
        page.rename(&recipe_target, "Faxina").unwrap();
        assert_eq!(
            page.config().sets[0].tools,
            [ToolRef::recipe("Faxina"), ToolRef("text.sort".into())]
        );
        assert_eq!(
            ref_label(&page.config().sets[0].tools[0]),
            "Receita: Faxina"
        );
        page.save().unwrap();
        let (saved, warnings) = studio::config::load(&dir);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(saved.sets[0].tools.len(), 2);

        page.request_delete(
            StudioOpen::Recipe {
                name: "Faxina".into(),
            },
            0,
        );
        page.confirm_delete().unwrap();
        assert_eq!(page.config().sets[0].tools, [ToolRef("text.sort".into())]);
        page.save().unwrap();
        assert!(studio::config::load(&dir).1.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn toggle_saved_keeping_comments() {
        let dir = temp_dir("hidden");
        let file = dir.join(studio::config::STUDIO_FILE);
        std::fs::write(
            &file,
            "# minhas notas\nfavorites = ['text.clean'] # a de sempre\n",
        )
        .unwrap();
        let mut app = crate::test_settings(dir.join("config.toml")).unwrap();
        app.section = crate::Section::Studio;
        app.studio_page.tab = Tab::Tools;
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::window_fonts());
        ctx.enable_accesskit();
        let draw = |app: &mut crate::Settings, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200.0, 2400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest()),
            );
            output.textures_delta.clear();
            output
        };
        let click = |app: &mut crate::Settings| {
            draw(app, Vec::new());
            let output = draw(app, Vec::new());
            let pos = find_by_label(&output, "Mostrar no seletor").expect("interruptor");
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            draw(app, vec![egui::Event::PointerMoved(pos)]);
            draw(app, vec![button(true)]);
            draw(app, vec![button(false)]);
        };
        click(&mut app);
        assert_eq!(app.studio_page.config().hidden_categories, [Category::Text]);
        app.save_all();
        assert_eq!(app.pending_count(), 0, "{}", app.status);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("# minhas notas"), "{text}");
        assert!(text.contains("# a de sempre"), "{text}");
        assert_eq!(
            studio::config::load(&dir).0.hidden_categories,
            [Category::Text]
        );
        click(&mut app);
        app.save_all();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("hidden_categories"), "{text}");
        assert!(text.contains("# minhas notas"), "{text}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn factory_option_edit_writes_defaults_only_when_changed() {
        let dir = temp_dir("factory");
        let mut page = StudioPage::load(&dir.join("config.toml"));
        let spec = studio::tool("text.clean").unwrap();
        let (key, default) = spec
            .options
            .iter()
            .find_map(|o| match o.kind {
                OptionKind::Toggle { default } => Some((o.key, default)),
                _ => None,
            })
            .unwrap();
        let mut values = page.factory_values(spec);
        assert_eq!(values, spec.default_values());
        page.set_factory_values(spec, values.clone());
        assert!(page.config().defaults.is_empty());
        assert!(!page.has_pending());
        values.insert(key.into(), OptionValue::Bool(!default));
        page.set_factory_values(spec, values.clone());
        assert_eq!(page.config().defaults[spec.id].len(), 1);
        assert_eq!(
            page.config().defaults[spec.id][key],
            OptionValue::Bool(!default)
        );
        values.insert(key.into(), OptionValue::Bool(default));
        page.set_factory_values(spec, values.clone());
        assert!(page.config().defaults.is_empty());
        assert!(!page.has_pending());
        values.insert(key.into(), OptionValue::Bool(!default));
        page.set_factory_values(spec, values);
        page.save().unwrap();
        let text = std::fs::read_to_string(dir.join(studio::config::STUDIO_FILE)).unwrap();
        assert!(text.contains("[defaults.\"text.clean\"]"), "{text}");
        assert!(text.contains(&format!("{key} = {}", !default)), "{text}");
        let (saved, _) = studio::config::load(&dir);
        assert_eq!(saved.defaults.len(), 1);
        assert_eq!(saved.defaults[spec.id].len(), 1);
        page.reset_factory(spec);
        assert!(page.config().defaults.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deleting_set_used_by_pill_warns_and_keeps_pill_valid() {
        let dir = temp_dir("delete-set");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            r#"[[menu.items]]
label = "Estúdio do dia"
action = { type = "studio", open = { kind = "set", name = "Do dia" }, tool = "text.clean" }
"#,
        )
        .unwrap();
        std::fs::write(
            dir.join(studio::config::STUDIO_FILE),
            "# meus conjuntos\nfavorites = []\n\n[[sets]]\nname = \"Do dia\"\ntools = [\"text.clean\"]\n",
        )
        .unwrap();
        let mut app = crate::test_settings(path.clone()).unwrap();
        let target = StudioOpen::Set {
            name: "Do dia".into(),
        };
        let uses = crate::menu_model::studio_uses(&app.menu_page.menu().items, &target);
        assert_eq!(uses, 1);
        app.studio_page.request_delete(target, uses);
        let warning = app.studio_page.confirm_text().unwrap().to_owned();
        assert!(warning.contains("1 pílula"), "{warning}");
        let event = app.studio_page.confirm_delete().unwrap();
        app.handle_studio(event);
        let expected = Action::Studio {
            open: StudioOpen::Last,
            tool: Some("text.clean".into()),
        };
        assert_eq!(app.menu_page.menu().items[0].action, Some(expected.clone()));
        assert!(app.studio_page.config().sets.is_empty());
        app.save_all();
        assert_eq!(app.pending_count(), 0, "{}", app.status);
        let saved = Config::from_toml_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.menu.items[0].action, Some(expected));
        let studio_text = std::fs::read_to_string(dir.join(studio::config::STUDIO_FILE)).unwrap();
        assert!(studio_text.contains("# meus conjuntos"), "{studio_text}");
        assert!(studio::config::load(&dir).0.sets.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn studio_page_edits_icon_color_and_flag() {
        let dir = temp_dir("set-options");
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        std::fs::write(
            dir.join(studio::config::STUDIO_FILE),
            "[[sets]] # meu conjunto\nname = 'Diário' # título\ntools = ['text.clean']",
        )
        .unwrap();
        let mut app = crate::test_settings(path.clone()).unwrap();
        app.section = crate::Section::Studio;
        app.studio_page.tab = Tab::Collections;

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let draw = |app: &mut crate::Settings, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 1000.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest()),
            );
            output.textures_delta.clear();
            output
        };
        let click = |app: &mut crate::Settings, label| {
            draw(app, Vec::new());
            let output = draw(app, Vec::new());
            let pos = find_by_label(&output, label)
                .unwrap_or_else(|| panic!("controle ausente: {label}"));
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            draw(app, vec![egui::Event::PointerMoved(pos)]);
            draw(app, vec![button(true)]);
            draw(app, vec![button(false)]);
        };
        for label in [
            "Aparência",
            "Pasta",
            "Azul",
            "Mostrar no seletor do Estúdio",
            "Pílula no menu radial",
        ] {
            click(&mut app, label);
        }
        app.save_all();
        assert_eq!(app.pending_count(), 0, "{}", app.status);
        let (saved, warnings) = studio::config::load(&dir);
        assert!(warnings.is_empty());
        let serialized: toml::Table = toml::from_str(&saved.to_toml()).unwrap();
        let set = &serialized["sets"].as_array().unwrap()[0];
        assert_eq!(set["icon"].as_str(), Some("gaveta"));
        assert_eq!(set["color"].as_str(), Some("#93C5FD"));
        assert_eq!(set["in_picker"].as_bool(), Some(false));
        let source = std::fs::read_to_string(dir.join(studio::config::STUDIO_FILE)).unwrap();
        assert!(source.contains("[[sets]] # meu conjunto"));
        assert!(source.contains("name = 'Diário' # título"));
        let target = StudioOpen::Set {
            name: "Diário".into(),
        };
        assert_eq!(
            crate::menu_model::studio_uses(&app.menu_page.menu().items, &target),
            1
        );
        click(&mut app, "Pílula no menu radial");
        assert_eq!(
            crate::menu_model::studio_uses(&app.menu_page.menu().items, &target),
            0
        );
        assert!(app.studio_page.config().set("Diário").is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn studio_page_draws_every_tab_and_the_pill_inspector() {
        let dir = temp_dir("draw");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            r#"[[menu.items]]
label = "Estúdio"
action = { type = "studio", open = { kind = "recipe", name = "Limpa" }, tool = "text.case#camel" }
"#,
        )
        .unwrap();
        let mut app = crate::test_settings(path).unwrap();
        app.studio_page.add_recipe();
        app.studio_page.add_set();
        app.menu_page.select_for_tests(0);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::window_fonts());
        for tab in [Tab::Tools, Tab::Factory, Tab::Collections, Tab::Behavior] {
            app.studio_page.tab = tab;
            for section in [crate::Section::Studio, crate::Section::Menu] {
                app.section = section;
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    eframe::App::ui(&mut app, ui, &mut eframe::Frame::_new_kittest());
                });
                output.textures_delta.clear();
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Acha um controle pelo nome que ele dá à acessibilidade.
    fn find_by_label(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        let update = output.platform_output.accesskit_update.as_ref()?;
        update.nodes.iter().find_map(|(_, node)| {
            (node.label() == Some(label)).then(|| {
                let b = node.bounds()?;
                Some(egui::pos2(
                    ((b.x0 + b.x1) / 2.0) as f32,
                    ((b.y0 + b.y1) / 2.0) as f32,
                ))
            })?
        })
    }

    #[test]
    fn star_inside_a_draggable_row_is_clickable() {
        let dir = temp_dir("star");
        let mut app = crate::test_settings(dir.join("config.toml")).unwrap();
        app.section = crate::Section::Studio;
        app.studio_page.tab = Tab::Tools;
        let first = app.studio_page.tool_order(Category::Text)[0];
        let label = format!("Favoritar {}", studio::tool(first).unwrap().name);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::window_fonts());
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 2400.0));
        let mut run = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw, |ui| {
                eframe::App::ui(&mut app, ui, &mut eframe::Frame::_new_kittest());
            });
            output.textures_delta.clear();
            output
        };
        run(vec![]);
        let out = run(vec![]);
        let star = find_by_label(&out, &label).expect("estrela na tela");
        let press = |pressed| egui::Event::PointerButton {
            pos: star,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(vec![egui::Event::PointerMoved(star)]);
        run(vec![press(true)]);
        run(vec![press(false)]);
        drop(run);
        assert!(
            app.studio_page
                .cfg
                .favorites
                .contains(&ToolRef(first.to_owned())),
            "o clique na estrela devia favoritar {first}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dragging_a_tool_row_still_reorders() {
        let dir = temp_dir("drag");
        let mut app = crate::test_settings(dir.join("config.toml")).unwrap();
        app.section = crate::Section::Studio;
        app.studio_page.tab = Tab::Tools;
        let before = app.studio_page.tool_order(Category::Text);
        let name = |id: &str| format!("Favoritar {}", studio::tool(id).unwrap().name);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::window_fonts());
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 2400.0));
        let mut run = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw, |ui| {
                eframe::App::ui(&mut app, ui, &mut eframe::Frame::_new_kittest());
            });
            output.textures_delta.clear();
            output
        };
        run(vec![]);
        let out = run(vec![]);
        let from = find_by_label(&out, &name(before[0])).unwrap() + egui::vec2(30.0, 0.0);
        let to = find_by_label(&out, &name(before[3])).unwrap() + egui::vec2(30.0, 6.0);
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(vec![egui::Event::PointerMoved(from)]);
        run(vec![press(from, true)]);
        for i in 1..=8 {
            run(vec![egui::Event::PointerMoved(
                from + (to - from) * (i as f32 / 8.0),
            )]);
        }
        run(vec![press(to, false)]);
        run(vec![]);
        drop(run);
        let after = app.studio_page.tool_order(Category::Text);
        assert_ne!(before, after, "arrastar devia mudar a ordem");
        assert_ne!(after[0], before[0]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
