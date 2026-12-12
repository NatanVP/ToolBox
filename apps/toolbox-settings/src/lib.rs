//! Janela de configurações sob demanda; nenhuma renderização com o processo fechado.
//!
//! Janela no visual fixo Adesivo ([`window_style`]): o ícone, as abas das seções e a busca
//! numa linha no topo; a página no meio e o rodapé de salvar embaixo.
mod apps_list;
mod export;
mod general_page;
mod icon_cache;
mod menu_model;
mod menu_page;
mod pad_capture;
mod pad_mouse_section;
mod pad_section;
mod phrases_page;
mod preview;
mod shortcut_record;
mod storage;
mod studio;
mod studio_page;
mod theme_model;
mod theme_page;
mod welcome_page;
mod widgets;
mod widgets_shell;
mod win_switcher;
mod window_style;

use eframe::egui::{self, Stroke};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use toolbox_core::{Action, Config, ThemeCatalog};
use winit::platform::wayland::EventLoopBuilderExtWayland;

/// Seções da barra lateral.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Themes,
    Menu,
    /// Frases prontas: lista, editor e prévia.
    Phrases,
    /// Geral: Texto com IA, backup e o que não é de um tema nem do menu.
    General,
    /// Ferramentas, receitas e conjuntos da janela do Estúdio.
    Studio,
    /// Primeiros passos: o diagnóstico em cartões.
    Welcome,
}

impl Section {
    const ALL: [Section; 6] = [
        Section::Themes,
        Section::Menu,
        Section::Phrases,
        Section::General,
        Section::Studio,
        Section::Welcome,
    ];

    fn label(self) -> &'static str {
        match self {
            Section::Themes => "Temas",
            Section::Menu => "Menu",
            Section::Phrases => "Frases",
            Section::General => "Geral",
            Section::Studio => "Estúdio",
            Section::Welcome => "Primeiros passos",
        }
    }

    /// Palavras que a busca encontra, sem acento e em minúsculas.
    fn keywords(self) -> &'static [&'static str] {
        match self {
            Section::Themes => &[
                "tema",
                "velocidade",
                "anel",
                "cor",
                "principal",
                "fundo",
                "forma",
                "fonte",
                "pacote",
                "animacao",
                "momento",
                "previa",
                "intensidade",
                "testar",
                "avancado",
                "token",
                "paleta",
                "visual",
                "loop",
                "movimento",
                "reduzir",
                "padrao",
                "descricoes",
            ],
            Section::Menu => &[
                "menu",
                "item",
                "acao",
                "acoes",
                "gaveta",
                "icone",
                "catalogo",
                "descricao",
                "atalho",
                "aplicativo",
                "site",
                "destaque",
                "radial",
                "lista",
                "historico",
                "clipboard",
                "botao",
            ],
            Section::Phrases => &["frases", "snippet", "assinatura", "texto pronto"],
            Section::General => &[
                "geral",
                "exportar",
                "importar",
                "backup",
                "substituir",
                "texto com ia",
            ],
            Section::Studio => &[
                "estudio",
                "ferramenta",
                "favorita",
                "receita",
                "conjunto",
                "variante",
                "fabrica",
                "sugestao",
                "json",
                "csv",
            ],
            Section::Welcome => &[
                "primeiros passos",
                "diagnostico",
                "instalar",
                "bem-vindo",
                "chatgpt",
                "login",
            ],
        }
    }

    /// A seção responde à busca `query` (já normalizada por [`fold`]).
    fn matches(self, query: &str) -> bool {
        query.is_empty()
            || fold(self.label()).contains(query)
            || self.keywords().iter().any(|k| k.contains(query))
    }
}

#[cfg(test)]
thread_local! {
    /// Só nos testes de captura (`live_shot`): força a paleta da janela.
    static SHOT_PALETTE: std::cell::Cell<Option<window_style::WindowPalette>> = const { std::cell::Cell::new(None) };
}

/// Paleta forçada pela captura de teste; fora dos testes, nenhuma.
#[cfg(test)]
fn shot_palette() -> Option<window_style::WindowPalette> {
    SHOT_PALETTE.with(std::cell::Cell::get)
}

#[cfg(not(test))]
fn shot_palette() -> Option<window_style::WindowPalette> {
    None
}

/// Rótulo, página e termos da âncora para a busca de ajustes.
fn search_index() -> &'static [(&'static str, Section, &'static str)] {
    &[
        ("Velocidade", Section::Themes, "velocidade"),
        ("Fundo do menu", Section::Themes, "fundo disco anel pilulas"),
        (
            "Fundo padrão",
            Section::Themes,
            "padrao fundo disco anel pilulas",
        ),
        ("Intensidade", Section::Themes, "intensidade"),
        ("Pacote de animação", Section::Themes, "pacote"),
        ("Loop com o menu aberto", Section::Themes, "loop movimento"),
        (
            "Respeitar reduzir movimento do KDE",
            Section::Themes,
            "reduzir movimento kde",
        ),
        ("Mostrar descrições", Section::Themes, "descricoes"),
        ("Menu", Section::Menu, "menu"),
        (
            "Temas dos itens e botões",
            Section::Menu,
            "gaveta pilula historico clipboard botao",
        ),
        ("Exportar e importar", Section::General, "exportar importar"),
        (
            "Controle (gamepad)",
            Section::Menu,
            "controle gamepad joystick",
        ),
        ("Frases", Section::Phrases, "frases snippet assinatura"),
        (
            "Prévia do Texto com IA",
            Section::General,
            "previa ia substituir",
        ),
        (
            "Ferramentas do Estúdio",
            Section::Studio,
            "estudio ferramenta favorita variante",
        ),
        (
            "Opções de fábrica",
            Section::Studio,
            "fabrica padrao opcoes",
        ),
        ("Receitas e conjuntos", Section::Studio, "receita conjunto"),
        (
            "Comportamento do Estúdio",
            Section::Studio,
            "comportamento estudio",
        ),
    ]
}

/// Resultados usados tanto pela busca visível quanto pelos testes.
fn search(query: &str) -> Vec<(&'static str, Section, &'static str)> {
    let query = fold(query);
    if query.is_empty() {
        return Vec::new();
    }
    search_index()
        .iter()
        .copied()
        .filter(|(label, _, anchor)| fold(label).contains(&query) || fold(anchor).contains(&query))
        .collect()
}

/// Largura mínima e máxima da busca na linha das abas.
const SEARCH_MIN: f32 = 200.0;
const SEARCH_MAX: f32 = 280.0;

/// Começo do aviso de um salvar que deixou uma aba de fora.
const PARTIAL_SAVE: &str = "Salvo, menos ";

/// Estado mostrado à esquerda do rodapé; `saved`: o último salvar deu certo.
fn pending_text(count: usize, saved: bool) -> String {
    match count {
        0 if saved => "Salvo.".into(),
        0 => "Tudo salvo".into(),
        1 => "1 mudança não salva".into(),
        n => format!("{n} mudanças não salvas"),
    }
}

/// Conta diferenças reais por campo, incluindo tabelas e itens de menus.
fn changed_fields(old: Option<&toml::Value>, new: Option<&toml::Value>) -> usize {
    use toml::Value;
    if old == new {
        return 0;
    }
    match (old, new) {
        (Some(Value::Table(a)), Some(Value::Table(b))) => {
            let keys: std::collections::BTreeSet<_> = a.keys().chain(b.keys()).collect();
            keys.into_iter()
                .map(|key| changed_fields(a.get(key), b.get(key)))
                .sum()
        }
        (Some(Value::Array(a)), Some(Value::Array(b))) => (0..a.len().max(b.len()))
            .map(|i| changed_fields(a.get(i), b.get(i)))
            .sum(),
        (None, Some(Value::Table(t))) | (Some(Value::Table(t)), None) => t
            .values()
            .map(|v| changed_fields(None, Some(v)))
            .sum::<usize>()
            .max(1),
        (None, Some(Value::Array(a))) | (Some(Value::Array(a)), None) => a
            .iter()
            .map(|v| changed_fields(None, Some(v)))
            .sum::<usize>()
            .max(1),
        _ => 1,
    }
}

/// Minúsculas sem acento, para a busca não depender de como o usuário digita.
fn fold(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            other => other,
        })
        .collect()
}

/// Tema gravado pelo salvar comum, com o que é preciso para desfazê-lo.
struct WrittenTheme {
    name: String,
    path: PathBuf,
    source: String,
    /// Conteúdo anterior do arquivo regravado; `None` num arquivo novo.
    previous: Option<String>,
    /// "Mudar o X": o arquivo tem o nome de um tema pronto.
    alters_builtin: bool,
}

struct Settings {
    path: PathBuf,
    source: String,
    config: Config,
    catalog: ThemeCatalog,
    /// Muda sempre que `catalog` muda: a galeria de temas só se refaz então.
    catalog_version: u64,
    section: Section,
    search: String,
    /// A lista de resultados está aberta: fecha com Esc ou clique fora, sem apagar a busca.
    search_open: bool,
    /// Retorno das operações da janela, mostrado no rodapé.
    status: String,
    status_error: bool,
    theme_page: theme_page::ThemePage,
    menu_page: menu_page::MenuPage,
    phrases_page: phrases_page::PhrasesPage,
    /// Página do Estúdio, com o `studio.toml` em rascunho.
    studio_page: studio_page::StudioPage,
    welcome_page: welcome_page::WelcomePage,
    confirm_close: bool,
    confirm_undo: bool,
    anchor: Option<String>,
    allow_close: bool,
    transfer: export::TransferUi,
    pending_deletions: Vec<String>,
    /// Pede ao daemon que releia a configuração. Um campo para os testes trocarem por uma
    /// falsa: nenhum teste fala com o daemon de verdade.
    reload: fn() -> io::Result<()>,
    /// Entrega o arquivo do "Testar na tela" ao daemon; os testes trocam por um falso.
    test_theme: fn(&str) -> io::Result<()>,
    /// `source` já lido: refeito só quando o arquivo é gravado, nunca por quadro.
    saved: Option<SavedConfig>,
    /// Campos do config que diferem do salvo, para o rascunho guardado ao lado. Refeito só
    /// quando o rascunho muda.
    changes_cache: std::cell::RefCell<Option<(Config, usize)>>,
    /// `AnimationDurationFactor` do KDE, lido ao abrir a página Temas e esquecido ao sair.
    kde_factor: Option<Option<f32>>,
    /// Leitor do fator do KDE. Um campo para os testes nunca lerem o `kdeglobals` real.
    read_kde_factor: fn() -> Option<f32>,
    /// Esquema claro ou escuro do sistema, relido só quando a janela ganha o foco.
    scheme: window_style::SchemeWatch,
}

/// O `config.toml` gravado, como `Config` e como valor TOML (para contar campos).
struct SavedConfig {
    config: Config,
    value: toml::Value,
}

impl SavedConfig {
    fn parse(source: &str) -> Option<Self> {
        let config = Config::from_toml_str(source).ok()?;
        let value = toml::Value::try_from(&config).ok()?;
        Some(Self { config, value })
    }
}

impl Settings {
    fn load(path: PathBuf) -> io::Result<Self> {
        let source = storage::read_config(&path)?;
        let config = Config::from_toml_str(&source)
            .map_err(|_| io::Error::other("Configuração inválida"))?;
        let (catalog, rejected) = storage::catalog(&path.with_file_name("themes"))?;
        let mut theme_page =
            theme_page::ThemePage::new(&catalog, &config.theme, &config.menu.items);
        if !catalog.contains(&config.theme) || catalog.resolve(&config.theme).is_err() {
            theme_page.set_status("Tema ativo indisponível; exibindo ToolBox");
        }
        let status = if rejected > 0 {
            format!("{rejected} temas inválidos ou excedentes foram ignorados.")
        } else {
            String::new()
        };
        let mut menu_page = menu_page::MenuPage::new(
            config.menu.clone(),
            config.dictation.default_mode,
            config.show_descriptions,
        );
        menu_page.load_theme_preferences(&config);
        let studio_page = studio_page::StudioPage::load(&path);
        Ok(Self {
            studio_page,
            welcome_page: welcome_page::WelcomePage::new(),
            reload: storage::reload,
            test_theme: storage::test_theme,
            saved: SavedConfig::parse(&source),
            changes_cache: std::cell::RefCell::new(None),
            kde_factor: None,
            read_kde_factor: toolbox_linux::kde::animation_factor,
            scheme: window_style::SchemeWatch::system(),
            pending_deletions: Vec::new(),
            confirm_close: false,
            confirm_undo: false,
            anchor: None,
            allow_close: false,
            transfer: export::TransferUi::default(),
            menu_page,
            phrases_page: phrases_page::PhrasesPage::default(),
            theme_page,
            path,
            source,
            config,
            catalog,
            catalog_version: 0,
            section: Section::Themes,
            search: String::new(),
            search_open: false,
            status,
            status_error: false,
        })
    }

    /// Grava o `config.toml` já validado e pede a recarga ao daemon.
    fn write_config(&mut self, source: String, reload: bool) -> Result<String, String> {
        storage::atomic_write(&self.path, Some(&self.source), &source)
            .map_err(|e| format!("Não foi possível salvar: {e}"))?;
        self.set_source(source);
        if !reload {
            return Ok("Salvo.".into());
        }
        Ok(match (self.reload)() {
            Ok(()) => "Salvo. Recarga solicitada ao daemon.".into(),
            Err(e) => format!("Arquivo salvo, mas o daemon não confirmou a recarga: {e}"),
        })
    }

    /// A escolha fica no rascunho até a barra comum salvar.
    fn use_theme(&mut self, name: &str) {
        self.config.theme = name.to_owned();
    }

    fn queue_delete(&mut self, name: &str) -> Result<(), String> {
        if !self
            .catalog
            .names()
            .any(|(n, origin)| n == name && origin == toolbox_core::theme::ThemeOrigin::User)
        {
            return Err("Só é possível apagar temas do usuário".into());
        }
        let dependents = storage::theme_dependents(&self.catalog, name);
        if !dependents.is_empty() {
            return Err(format!(
                "{} herda deste tema; apague-o antes ou troque a base.",
                dependents.join(", ")
            ));
        }
        if !self.pending_deletions.iter().any(|n| n == name) {
            self.pending_deletions.push(name.to_owned());
            self.theme_page.discard_deleted(name, &self.catalog);
        }
        Ok(())
    }

    /// O texto gravado do `config.toml`, já lido uma vez.
    fn set_source(&mut self, source: String) {
        self.saved = SavedConfig::parse(&source);
        self.source = source;
        self.changes_cache.replace(None);
    }

    fn pending_count(&self) -> usize {
        self.pending_deletions.len()
            + self.theme_page.pending_count()
            + self.config_changes()
            + self.menu_page.pending_draft_count()
            + self.studio_page.pending_count()
    }

    /// Campos do config diferentes do salvo. Só serializa quando o rascunho mudou desde a
    /// última contagem; um config salvo ilegível conta como uma mudança.
    fn config_changes(&self) -> usize {
        let Some(saved) = &self.saved else {
            return 1;
        };
        let mut current = self.config.clone();
        self.menu_page.apply_theme_preferences(&mut current);
        current.menu = self.menu_page.menu().clone();
        current.show_descriptions = self.menu_page.show_descriptions();
        if let Some((cached, count)) = &*self.changes_cache.borrow()
            && *cached == current
        {
            return *count;
        }
        let count = toml::Value::try_from(&current)
            .map_or(1, |value| changed_fields(Some(&saved.value), Some(&value)));
        self.changes_cache.replace(Some((current, count)));
        count
    }

    fn request_undo_all(&mut self) {
        if self.has_pending() {
            self.confirm_undo = true;
        }
    }

    fn navigate_to(&mut self, section: Section, anchor: &str) {
        if self.section == Section::Studio
            && let Ok(Some(event)) = self.studio_page.commit_rename()
        {
            self.handle_studio(event);
        }
        self.section = section;
        if section == Section::Themes {
            self.theme_page.navigate_to(anchor);
        } else if section == Section::Studio {
            self.studio_page.navigate_to(anchor);
        } else if section != Section::Phrases {
            self.anchor = Some(anchor.to_owned());
        }
    }

    fn set_error(&mut self, error: String) {
        self.status = error;
        self.status_error = true;
    }

    fn undo_all(&mut self) {
        match Self::load(self.path.clone()) {
            Ok(mut loaded) => {
                loaded.section = self.section;
                loaded.reload = self.reload;
                loaded.test_theme = self.test_theme;
                loaded.read_kde_factor = self.read_kde_factor;
                std::mem::swap(&mut self.scheme, &mut loaded.scheme);
                *self = loaded;
            }
            Err(e) => self.set_error(format!("Não foi possível desfazer: {e}")),
        }
    }

    fn save_all(&mut self) {
        // Nome inválido numa aba escondida não bloqueia o resto, mas o rodapé conta.
        let mut left_out = None;
        match self.studio_page.commit_rename() {
            Ok(Some(event)) => self.handle_studio(event),
            Ok(None) => {}
            Err(problem) => {
                if self.section == Section::Studio && self.studio_page.rename_visible() {
                    self.set_error(format!("Falta corrigir: {problem}"));
                    return;
                }
                left_out = Some(problem);
            }
        }
        if let Some(problem) = self
            .menu_page
            .save_problem()
            .or_else(|| self.studio_page.save_problem())
        {
            self.set_error(format!("Falta corrigir: {problem}"));
            return;
        }
        if self.theme_page.ask_before_save(&self.catalog) {
            return;
        }
        let dir = self.path.with_file_name("themes");
        let pending_theme = if self.theme_page.has_pending() {
            match self.prepare_theme(&dir) {
                Some(theme) => Some(theme),
                None => {
                    self.set_error(self.theme_page.status().to_owned());
                    return;
                }
            }
        } else {
            None
        };
        let mut config = self.config.clone();
        self.menu_page.apply_theme_preferences(&mut config);
        config.menu = self.menu_page.menu().clone();
        config.show_descriptions = self.menu_page.show_descriptions();
        if let Some(theme) = &pending_theme {
            config.theme.clone_from(&theme.name);
        }
        for name in &self.pending_deletions {
            config.forget_theme(name);
        }
        // Limpa referências de temas apagados nos perfis e em [menus.*] antes de gravar as
        // preferências, para que `update_preferences` compare contra o texto já limpo e não
        // reserialize menus extras que a página Menu não alterou.
        // Menu, limpeza de temas e preferências no mesmo documento, validados juntos no fim.
        let result = storage::save_joint(|| {
            storage::update_config(&self.source, None, Some(&config.menu), None, None)
                .and_then(|source| {
                    storage::clear_profile_theme_references(&source, &self.pending_deletions)
                })
                .and_then(|source| storage::update_preferences(&source, &config))
        })
        .map_err(|e| e.to_string());
        let source = match result {
            Ok(source) => source,
            Err(error) => {
                self.set_error(error);
                return;
            }
        };
        let created = if let Some(theme) = pending_theme {
            let result = match &theme.previous {
                // Cópia nova: nunca por cima de um arquivo ou de um tema que já existe.
                None if theme.path.exists()
                    || (!theme.alters_builtin && self.catalog.contains(&theme.name)) =>
                {
                    Err(io::Error::other("Já existe um tema com esse nome"))
                }
                // O próprio arquivo, só se ninguém o mudou desde a leitura.
                previous => storage::atomic_write(&theme.path, previous.as_deref(), &theme.source),
            };
            if let Err(e) = result {
                self.set_error(format!("Não foi possível salvar o tema: {e}"));
                return;
            }
            Some(theme)
        } else {
            None
        };
        // Primeiro preparamos o tema novo, que ainda não é referenciado. Depois gravamos
        // o config sem recarga; só então movemos temas apagados. Assim o config nunca
        // aponta para um tema que já foi removido. A recarga ocorre após toda a transação.
        // O `studio.toml` vai antes do config: uma pílula renomeada nunca aponta para um
        // nome que ainda não foi gravado. Se o resto falhar, ele volta ao texto anterior.
        let studio_previous = if self.studio_page.has_pending() {
            match self.studio_page.save() {
                Ok(previous) => Some(previous),
                Err(error) => {
                    self.set_error(error);
                    self.remove_created_theme(created);
                    return;
                }
            }
        } else {
            None
        };
        let previous_source = self.source.clone();
        if let Err(error) = self.write_config(source, false) {
            self.set_error(error);
            self.remove_created_theme(created);
            self.restore_studio(studio_previous);
            return;
        }
        let mut moved = Vec::new();
        for name in &self.pending_deletions {
            match storage::delete_user_theme(&dir, name) {
                Ok(backup) => moved.push((backup, dir.join(format!("{name}.toml")))),
                Err(error) => {
                    self.set_error(format!("Não foi possível apagar: {error}"));
                    self.restore_themes(moved);
                    match storage::atomic_write(&self.path, Some(&self.source), &previous_source) {
                        Ok(()) => {
                            self.set_source(previous_source);
                            self.remove_created_theme(created);
                            self.restore_studio(studio_previous);
                        }
                        Err(error) => self
                            .status
                            .push_str(&format!("; falha ao restaurar configuração: {error}")),
                    }
                    return;
                }
            }
        }
        self.config = config;
        let deleted_themes = std::mem::take(&mut self.pending_deletions);
        for name in &deleted_themes {
            self.menu_page.forget_theme(name);
        }
        // A página guarda a gaveta aberta e a seleção: só o ponto de referência muda. Se o
        // salvar ainda diferir do mostrado, a página é refeita a partir do config salvo.
        let mut shown = self.config.clone();
        self.menu_page.apply_theme_preferences(&mut shown);
        if *self.menu_page.menu() == self.config.menu
            && self.menu_page.menus() == &self.config.menus
            && shown == self.config
        {
            self.menu_page.mark_saved();
        } else {
            self.menu_page = menu_page::MenuPage::new(
                self.config.menu.clone(),
                self.config.dictation.default_mode,
                self.config.show_descriptions,
            );
            self.menu_page.load_theme_preferences(&self.config);
        }
        self.theme_page.set_menu(&self.config.menu.items);
        // A persistência já terminou: uma falha de releitura não pode deixar o rascunho sujo.
        self.finish_saved_catalog(storage::catalog(&dir));
        if let Some(problem) = left_out
            && !self.status_error
        {
            self.status = format!("{PARTIAL_SAVE}{}: {problem}", Section::Studio.label());
        }
        let reload = (self.reload)();
        if let Err(error) = reload {
            self.status_error = true;
            self.status
                .push_str(&format!(" Recarga não confirmada pelo daemon: {error}"));
        }
    }

    /// Desfaz a gravação do `studio.toml` de um salvar que falhou depois; o rascunho fica.
    fn restore_studio(&mut self, previous: Option<String>) {
        if let Some(previous) = previous
            && let Err(error) = self.studio_page.restore(previous)
        {
            self.status
                .push_str(&format!("; falha ao restaurar o Estúdio: {error}"));
        }
    }

    /// Conjunto ou receita apagado ou renomeado na página do Estúdio: as pílulas do menu que
    /// o abriam seguem o nome novo ou passam a abrir "Última", sem nunca ficar inválidas.
    fn handle_studio(&mut self, event: studio_page::StudioEvent) {
        let (from, to) = match event {
            studio_page::StudioEvent::Deleted(from) => {
                (from, toolbox_core::studio::StudioOpen::Last)
            }
            studio_page::StudioEvent::Renamed { from, to } => (from, to),
            studio_page::StudioEvent::SetPill { name, on } => {
                let result = self.menu_page.set_studio_pill(name, on);
                self.status_error = result.is_err();
                self.status = match result {
                    Ok(0) => String::new(),
                    Ok(_) if on => "Pílula adicionada ao menu principal.".into(),
                    Ok(1) => "Pílula tirada do menu.".into(),
                    Ok(n) => format!("{n} pílulas tiradas do menu."),
                    Err(menu_model::AddError::Full) => {
                        "O menu principal já tem 8 itens. Libere uma vaga para adicionar a pílula."
                            .into()
                    }
                };
                return;
            }
        };
        let changed = self.menu_page.retarget_studio(&from, &to);
        self.status_error = false;
        self.status = match changed {
            0 => String::new(),
            1 => "1 pílula do menu foi ajustada.".into(),
            n => format!("{n} pílulas do menu foram ajustadas."),
        };
    }

    fn finish_saved_catalog(&mut self, result: io::Result<(ThemeCatalog, usize)>) {
        self.theme_page.accept_saved();
        match result {
            Ok((catalog, _)) => {
                self.catalog = catalog;
                self.catalog_version += 1;
                self.theme_page.saved(&self.catalog, &self.config.theme);
                self.status = "Salvo.".into();
                self.status_error = false;
            }
            Err(error) => self.set_error(format!("Salvo; falha ao reler temas: {error}")),
        }
    }

    /// Desfaz o tema gravado por um salvar que falhou depois: a cópia nova sai; o arquivo
    /// regravado volta ao conteúdo anterior.
    fn remove_created_theme(&mut self, created: Option<WrittenTheme>) {
        let Some(theme) = created else {
            return;
        };
        let result = match &theme.previous {
            None => std::fs::remove_file(&theme.path),
            Some(previous) => storage::atomic_write(&theme.path, Some(&theme.source), previous),
        };
        if let Err(error) = result {
            self.status
                .push_str(&format!("; falha ao desfazer o tema não aplicado: {error}"));
        }
    }

    /// O arquivo de tema que o salvar comum vai gravar. `None` deixa o motivo no aviso da
    /// página de temas.
    fn prepare_theme(&mut self, dir: &std::path::Path) -> Option<WrittenTheme> {
        match self.theme_page.pending_save(&self.catalog)? {
            theme_page::PendingTheme::New { name, source } => Some(WrittenTheme {
                path: dir.join(format!("{name}.toml")),
                name,
                source,
                previous: None,
                alters_builtin: false,
            }),
            theme_page::PendingTheme::Override { name } => {
                let path = dir.join(format!("{name}.toml"));
                let previous = match std::fs::read_to_string(&path) {
                    Ok(previous) => Some(previous),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                    Err(e) => {
                        self.theme_page
                            .set_status(format!("Não foi possível ler o tema: {e}"));
                        return None;
                    }
                };
                let source = self
                    .theme_page
                    .override_source(&self.catalog, previous.as_deref())?;
                Some(WrittenTheme {
                    name,
                    path,
                    source,
                    previous,
                    alters_builtin: true,
                })
            }
            theme_page::PendingTheme::Replace { name } => {
                let path = dir.join(format!("{name}.toml"));
                let previous = match std::fs::read_to_string(&path) {
                    Ok(previous) => previous,
                    Err(e) => {
                        self.theme_page
                            .set_status(format!("Não foi possível ler o tema: {e}"));
                        return None;
                    }
                };
                let source = self
                    .theme_page
                    .merged_source(&self.catalog, &name, &previous)?;
                Some(WrittenTheme {
                    name,
                    path,
                    source,
                    previous: Some(previous),
                    alters_builtin: false,
                })
            }
        }
    }

    fn restore_themes(&mut self, moved: Vec<(PathBuf, PathBuf)>) {
        for (backup, original) in moved.into_iter().rev() {
            if let Err(e) = std::fs::rename(backup, original) {
                self.status
                    .push_str(&format!("; falha ao restaurar tema: {e}"));
            }
        }
    }

    /// Apaga (para o backup) as mudanças de um tema pronto; já confirmado pela pessoa.
    fn restore_original(&mut self, name: &str) {
        let dir = self.path.with_file_name("themes");
        if let Err(error) = storage::restore_builtin_theme(&dir, name) {
            self.set_error(format!("Não foi possível restaurar: {error}"));
            return;
        }
        match storage::catalog(&dir) {
            Ok((catalog, _)) => {
                self.catalog = catalog;
                self.catalog_version += 1;
                self.theme_page.saved(&self.catalog, name);
                self.status = "Original restaurado.".into();
                self.status_error = false;
            }
            Err(error) => self.set_error(format!("Restaurado; falha ao reler temas: {error}")),
        }
        if let Err(error) = (self.reload)() {
            self.status_error = true;
            self.status
                .push_str(&format!(" Recarga não confirmada pelo daemon: {error}"));
        }
    }

    /// Grava um tema do usuário novo, sem nunca substituir um existente.
    fn save_theme(&mut self, name: &str, source: &str) -> Result<(), String> {
        let path = self
            .path
            .with_file_name("themes")
            .join(format!("{name}.toml"));
        if path.exists() || self.catalog.contains(name) {
            return Err("Já existe um tema com esse nome".into());
        }
        storage::atomic_write(&path, None, source)
            .map_err(|e| format!("Não foi possível salvar o tema: {e}"))?;
        self.catalog
            .add_user(name, source)
            .map_err(|_| "Tema inválido".to_owned())?;
        self.catalog_version += 1;
        self.theme_page.saved(&self.catalog, name);
        Ok(())
    }

    fn handle(&mut self, request: theme_page::Request) {
        match request {
            theme_page::Request::Delete(name) => {
                if let Err(e) = self.queue_delete(&name) {
                    self.theme_page.set_status(e);
                }
            }
            theme_page::Request::Use(name) => self.use_theme(&name),
            theme_page::Request::Restore(name) => self.restore_original(&name),
            theme_page::Request::Save {
                name,
                source,
                then_use,
            } => match self.save_theme(&name, &source) {
                Ok(()) if then_use => self.use_theme(&name),
                Ok(()) => self
                    .theme_page
                    .set_status("Tema salvo. Use \"Usar este tema\" para ativá-lo."),
                Err(e) => self.theme_page.set_status(e),
            },
            theme_page::Request::Test(source) => {
                // As preferências globais em edição vão junto: o menu de teste anima como a
                // prévia, mesmo antes de salvar "Todos os temas".
                let file = toolbox_core::config::join_test_theme(
                    &source,
                    &self.config.motion_preferences(),
                )
                .map_err(io::Error::other);
                let status = match file.and_then(|file| (self.test_theme)(&file)) {
                    Ok(()) => "Menu aberto na tela por 5 segundos com este tema.".to_owned(),
                    Err(e) if e.kind() == io::ErrorKind::ResourceBusy => {
                        "Já há um menu aberto na tela. Feche-o e tente de novo.".to_owned()
                    }
                    Err(e) => format!("Não foi possível testar na tela: {e}"),
                };
                self.theme_page.set_status(status);
            }
        }
    }

    fn refresh_after_import(&mut self) {
        // Reabre os dados gravados, incluindo catálogo e estado dos editores.
        let result = Self::load(self.path.clone());
        let reload = (self.reload)();
        match result {
            Ok(mut loaded) => {
                std::mem::swap(&mut self.transfer, &mut loaded.transfer);
                loaded.section = self.section;
                loaded.reload = self.reload;
                loaded.test_theme = self.test_theme;
                loaded.read_kde_factor = self.read_kde_factor;
                std::mem::swap(&mut self.scheme, &mut loaded.scheme);
                loaded.status_error = reload.is_err();
                loaded.status = match reload {
                    Ok(()) => "Importado. Recarga solicitada ao daemon.".into(),
                    Err(e) => format!("Importado, mas o daemon não confirmou a recarga: {e}"),
                };
                *self = loaded;
            }
            Err(e) => self.set_error(format!("Importado, mas não foi possível reler: {e}")),
        }
    }

    fn section_pending(&self, section: Section) -> bool {
        match section {
            Section::Themes => {
                let Some(SavedConfig { config: saved, .. }) = &self.saved else {
                    return true;
                };
                !self.pending_deletions.is_empty()
                    || self.theme_page.has_pending()
                    || saved.theme != self.config.theme
                    || saved.motion_speed != self.config.motion_speed
                    || saved.menu_backdrop != self.config.menu_backdrop
                    || saved.motion_intensity != self.config.motion_intensity
                    || saved.motion_loop != self.config.motion_loop
                    || saved.respect_reduced_motion != self.config.respect_reduced_motion
                    || saved.show_descriptions != self.menu_page.show_descriptions()
            }
            Section::Menu => {
                self.menu_page.has_pending()
                    || self
                        .saved
                        .as_ref()
                        .is_none_or(|saved| saved.config.gamepad != self.config.gamepad)
            }
            Section::Studio => {
                self.studio_page.has_pending() || self.studio_page.has_pending_rename()
            }
            Section::Welcome => false,
            Section::Phrases => self
                .saved
                .as_ref()
                .is_none_or(|saved| saved.config.snippets != self.config.snippets),
            Section::General => {
                let Some(SavedConfig { config: saved, .. }) = &self.saved else {
                    return true;
                };
                saved.text_ai != self.config.text_ai
            }
        }
    }

    fn has_pending(&self) -> bool {
        self.pending_count() > 0
    }

    fn page(&mut self, ui: &mut egui::Ui) {
        match self.section {
            Section::Themes => {
                self.config.show_descriptions = self.menu_page.show_descriptions();
                // Lido uma vez ao abrir a página, nunca por quadro.
                let kde = *self.kde_factor.get_or_insert_with(self.read_kde_factor);
                let request = self.theme_page.ui(
                    ui,
                    &self.catalog,
                    self.catalog_version,
                    &mut self.config,
                    &self.pending_deletions,
                    kde,
                );
                self.menu_page
                    .set_show_descriptions(self.config.show_descriptions);
                if let Some(request) = request {
                    self.handle(request);
                }
            }
            Section::Menu => {
                if let Some(anchor) = self.anchor.take() {
                    ui.scroll_to_cursor(Some(egui::Align::Min));
                    // Os ajustes do controle ficam na aba Controle.
                    if anchor.starts_with("controle") {
                        self.menu_page.show_device(menu_model::Device::Pad);
                    }
                }
                self.menu_page.set_pad_trigger(self.config.gamepad.trigger);
                self.menu_page
                    .set_pad_switcher(self.config.gamepad.switcher);
                self.menu_page
                    .set_pad_toggle(self.config.gamepad.mouse.toggle);
                let general = self.config.theme.clone();
                self.menu_page.ui(
                    ui,
                    &self.catalog,
                    &general,
                    self.studio_page.config(),
                    &mut self.config,
                );
                if let Some(name) = self.menu_page.take_edit_phrases() {
                    self.phrases_page
                        .select_named(&self.config.snippets, name.as_deref());
                    self.section = Section::Phrases;
                    ui.ctx().request_repaint();
                }
            }
            Section::Phrases => self.phrases_page.ui(ui, &mut self.config.snippets),
            Section::Studio => {
                for event in self.studio_page.ui(ui, &self.menu_page.menu().items) {
                    self.handle_studio(event);
                }
            }
            Section::Welcome => {
                if self.welcome_page.ui(ui) {
                    self.section = Section::Themes;
                }
            }
            Section::General => {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let pending = self.has_pending();
                    let mut imported = false;
                    general_page::general_ui(ui, &mut self.config, &mut self.anchor, |ui| {
                        imported = self.transfer.ui(ui, &self.source, pending, &self.path);
                    });
                    if imported {
                        self.refresh_after_import();
                    }
                });
            }
        }
    }

    /// Linha do topo: o ícone, as abas das seções (quebrando a linha se faltar largura) e a
    /// busca no fim. Os resultados da busca abrem num cartão sob o campo.
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let p = window_style::current();
        let panel = ui.max_rect() + egui::Margin::symmetric(20, 12);
        ui.painter().hline(
            panel.x_range(),
            panel.bottom() - p.border_width / 2.0,
            Stroke::new(p.border_width, p.border),
        );
        let shortcut = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K));
        let search = ui
            .horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 10.0);
                widgets_shell::app_icon(ui, widgets_shell::ICON).on_hover_text("ToolBox");
                ui.add_space(8.0);
                for section in Section::ALL {
                    if self.nav_button(ui, section).clicked() {
                        self.section = section;
                    }
                }
                // A busca fica no fim da linha, encostada à direita; sem lugar, desce para a
                // seguinte. Numa linha com quebra, o que sobra vai do cursor até a borda.
                let gap = ui.spacing().item_spacing.x;
                let free = |ui: &egui::Ui| ui.max_rect().right() - ui.cursor().min.x - gap;
                if free(ui) < SEARCH_MIN {
                    ui.end_row();
                }
                let width = free(ui).clamp(SEARCH_MIN, SEARCH_MAX);
                let space = free(ui) - width - gap - 1.0;
                if space > 0.0 {
                    ui.add_space(space);
                }
                ui.allocate_ui_with_layout(
                    egui::vec2(width, widgets_shell::TAB_HEIGHT),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(width);
                        widgets::search_field(ui, &mut self.search, "Buscar ajuste… · Ctrl K")
                    },
                )
                .inner
            })
            .inner;
        if shortcut {
            search.request_focus();
        }
        if search.changed() || search.gained_focus() || search.clicked() {
            self.search_open = true;
        }
        let query = fold(&self.search);
        if !self.search_open || query.is_empty() {
            return;
        }
        let width = search.rect.width().max(320.0);
        let left = (search.rect.right() - width).max(ui.max_rect().left());
        let top = search.rect.bottom() + 8.0;
        // Sempre abaixo do campo: a lista rola dentro do que sobra da janela.
        let bottom = ui.ctx().content_rect().bottom() - 12.0;
        let list_height = (bottom - top - 20.0 - p.border_width * 2.0).max(80.0);
        let card = egui::Area::new(egui::Id::unique("settings-search-results"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(left, top))
            .constrain(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke(Stroke::new(p.border_width, p.border))
                    .corner_radius(p.radius_card)
                    .shadow(p.shadow.unwrap_or(egui::Shadow::NONE))
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_width(width - 20.0);
                        egui::ScrollArea::vertical()
                            .id_salt("settings-search-scroll")
                            .max_height(list_height)
                            .show(ui, |ui| self.search_results(ui, &query));
                    });
            })
            .response
            .rect;
        let escape = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let outside = ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|pos| !card.contains(pos) && !search.rect.contains(pos))
        });
        if escape || outside {
            self.search_open = false;
        }
    }

    fn search_results(&mut self, ui: &mut egui::Ui, query: &str) {
        let p = window_style::current();
        ui.colored_label(
            p.muted,
            egui::RichText::new("Resultados").size(12.0).strong(),
        );
        let results = search(&self.search);
        for &(label, page, anchor) in &results {
            if result_row(ui, label, page.label()).clicked() {
                self.navigate_to(page, anchor);
                self.search.clear();
                return;
            }
        }
        let mut any = !results.is_empty();
        for section in Section::ALL {
            if section.matches(query) && !results.iter().any(|&(_, page, _)| section == page) {
                any = true;
                if result_row(ui, section.label(), "").clicked() {
                    self.section = section;
                    self.search.clear();
                    return;
                }
            }
        }
        if !any {
            ui.colored_label(p.muted, "Nada encontrado.");
        }
    }

    fn nav_button(&mut self, ui: &mut egui::Ui, section: Section) -> egui::Response {
        let pending = self.section_pending(section);
        widgets_shell::tab_item(ui, section.label(), self.section == section, pending)
    }

    fn save_footer(&mut self, ui: &mut egui::Ui) -> bool {
        let p = window_style::current();
        let panel = ui.max_rect();
        ui.painter().hline(
            panel.x_range(),
            panel.top() + 0.5,
            Stroke::new(1.0, p.border),
        );
        let count = self.pending_count();
        let pending = count > 0;
        if !pending && self.status.starts_with(PARTIAL_SAVE) {
            self.status.clear();
        }
        let shortcut = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S));
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(24, 0))
            .show(ui, |ui| {
                ui.set_height(widgets_shell::FOOTER);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save = ui
                        .add_enabled_ui(pending, |ui| {
                            widgets::action_button(ui, "Salvar", true, 0.0)
                        })
                        .inner
                        .on_hover_text("Ctrl S")
                        .clicked();
                    if ui
                        .add_enabled_ui(pending, |ui| {
                            widgets::action_button(ui, "Descartar", false, 0.0)
                        })
                        .inner
                        .clicked()
                    {
                        self.request_undo_all();
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let status = if !self.status_error
                            && self.section == Section::Themes
                            && !self.theme_page.status().is_empty()
                        {
                            self.theme_page.status()
                        } else {
                            &self.status
                        };
                        let saved = !self.status_error && status == "Salvo.";
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(pending_text(count, saved))
                                    .size(13.0)
                                    .color(if pending { p.text } else { p.muted }),
                            )
                            .truncate(),
                        );
                        // "Salvo." já é o próprio estado: não repetir ao lado.
                        if !status.is_empty() && status != "Salvo." {
                            let color = if self.status_error {
                                p.danger_text
                            } else {
                                p.muted
                            };
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(status.lines().next().unwrap_or_default())
                                        .color(color),
                                )
                                .truncate(),
                            )
                            .on_hover_text(status);
                        }
                    });
                    pending && (save || shortcut)
                })
                .inner
            })
            .inner
    }
}

fn result_frame(ui: &mut egui::Ui, height: f32, selected: bool) -> (egui::Rect, egui::Response) {
    let p = window_style::current();
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    if response.clicked() {
        response.request_focus();
    }
    if selected {
        ui.painter()
            .rect_filled(rect, 8, window_style::selected_overlay(&p));
    }
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 8, window_style::hover_overlay(&p));
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            8,
            window_style::focus_stroke(&p),
            egui::StrokeKind::Inside,
        );
    }
    (
        rect,
        response.on_hover_cursor(egui::CursorIcon::PointingHand),
    )
}

fn result_row(ui: &mut egui::Ui, label: &str, page: &str) -> egui::Response {
    let p = window_style::current();
    let (rect, response) = result_frame(ui, 40.0, false);
    let text = rect.shrink2(egui::vec2(10.0, 0.0));
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text)
            .layout(egui::Layout::top_down(egui::Align::Min).with_main_align(egui::Align::Center)),
    );
    row.add(
        egui::Label::new(egui::RichText::new(label).color(p.text))
            .truncate()
            .selectable(false),
    );
    if !page.is_empty() {
        row.add(
            egui::Label::new(egui::RichText::new(page).size(12.0).color(p.muted))
                .truncate()
                .selectable(false),
        );
    }
    let name = if page.is_empty() {
        label.to_owned()
    } else {
        format!("{label} · {page}")
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    response
}

impl eframe::App for Settings {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.section != Section::Themes {
            // Reler ao voltar: a preferência do KDE pode ter mudado nesse meio-tempo.
            self.kde_factor = None;
        }
        // Gravando um atalho, as teclas não podem salvar nem abrir a busca.
        if self.section == Section::Menu {
            self.menu_page.capture_keys(ui.ctx());
        } else {
            self.menu_page.cancel_recording();
        }
        if ui.ctx().input(|i| i.viewport().close_requested())
            && self.has_pending()
            && !self.allow_close
        {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }
        if self.confirm_undo {
            match confirm(
                ui.ctx(),
                "undo-all-confirm",
                "Descartar todas as alterações?",
                "Todos os ajustes sem salvar serão desfeitos.",
                "Descartar alterações",
            ) {
                Some(true) => self.undo_all(),
                Some(false) => self.confirm_undo = false,
                None => {}
            }
        }
        if self.confirm_close {
            match confirm(
                ui.ctx(),
                "close-confirm",
                "Descartar alterações pendentes?",
                "Há alterações sem salvar. Deseja fechar e descartá-las?",
                "Descartar e fechar",
            ) {
                Some(true) => {
                    self.allow_close = true;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Some(false) => self.confirm_close = false,
                None => {}
            }
        }
        let palette = shot_palette().unwrap_or_else(|| self.scheme.palette(ui.ctx()));
        window_style::set_current(ui.ctx(), palette);
        let previous_section = self.section;
        egui::Panel::top("settings-nav")
            .resizable(false)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(palette.panel)
                    .inner_margin(egui::Margin::symmetric(20, 12)),
            )
            .show(ui, |ui| self.top_bar(ui));
        if previous_section == Section::Studio
            && self.section != Section::Studio
            && let Ok(Some(event)) = self.studio_page.commit_rename()
        {
            self.handle_studio(event);
        }
        let save_requested = egui::Panel::bottom("settings-save")
            .resizable(false)
            .exact_size(widgets_shell::FOOTER)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(palette.panel))
            .show(ui, |ui| self.save_footer(ui))
            .inner;
        // As páginas Menu e Temas usam a largura toda; as outras, a coluna central da versão A.
        let wide = matches!(self.section, Section::Menu | Section::Themes);
        let side = if wide { 24 } else { 0 };
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(palette.panel)
                    .inner_margin(egui::Margin::symmetric(side, 20)),
            )
            .show(ui, |ui| {
                if wide {
                    self.page(ui);
                } else {
                    widgets_shell::page_column(ui, |ui| self.page(ui));
                }
            });
        // O editor do Estúdio resolve a perda de foco antes de gravar os rascunhos.
        if save_requested {
            self.save_all();
            ui.ctx().request_repaint();
        }
        if self.theme_page.save_dialog_ui(ui.ctx(), &self.catalog) {
            self.save_all();
            ui.ctx().request_repaint();
        }
    }
}

/// Confirmação de descarte da janela, no mesmo `Modal` e com os botões da janela.
/// `Some(true)`: descartar; `Some(false)`: continuar editando (também com Esc ou clique fora).
fn confirm(
    ctx: &egui::Context,
    id: &str,
    heading: &str,
    text: &str,
    discard: &str,
) -> Option<bool> {
    let p = window_style::current();
    let mut decision = None;
    let modal = egui::Modal::new(egui::Id::unique(id))
        .frame(window_style::card_frame(&p).inner_margin(20))
        .show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(heading);
            ui.colored_label(p.muted, text);
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::danger_button(ui, discard).clicked() {
                    decision = Some(true);
                }
                if widgets::secondary_button(ui, "Continuar editando").clicked() {
                    decision = Some(false);
                }
            });
        });
    if modal.should_close() && decision.is_none() {
        decision = Some(false);
    }
    decision
}

fn label(key: &str) -> &str {
    match key {
        "inner_color" => "Cor interna",
        "dash" => "Traços",
        "focus" => "Foco",
        "tint_icons" => "Tingir ícones",
        "icon" => "Ícone",
        "icon_size" => "Tamanho do ícone",
        "shade" => "Sombreado",
        "shadow" => "Sombra",
        "x" => "Deslocamento horizontal",
        "y" => "Deslocamento vertical",
        "badge" => "Distintivo",
        "show" => "Mostrar",
        "scale" => "Escala",
        "lift" => "Elevação",
        "halo" => "Auréola",
        "halo_width" => "Largura da auréola",
        "border_width" => "Largura da borda",
        "content" => "Conteúdo",
        "position" => "Posição",
        "case" => "Capitalização",
        "color" => "Cor",
        "focus_color" => "Cor em foco",
        "pattern" => "Padrão",
        "pattern_color" => "Cor do padrão",
        "field" => "Campo",
        "dim" => "Texto secundário",
        "highlight" => "Seleção",
        "star" => "Estrela",
        "title" => "Título",
        "palette" => "Paleta",
        "background" => "Fundo",
        "surface" => "Superfície",
        "text" => "Texto",
        "muted" => "Texto secundário",
        "accent" => "Destaque",
        "accent_text" => "Texto do destaque",
        "border" => "Borda",
        "font" => "Fonte",
        "family" => "Família",
        "weight" => "Peso",
        "size" => "Tamanho",
        "ring" => "Anel",
        "style" => "Estilo",
        "width" => "Largura",
        "radius" => "Raio",
        "item" => "Item",
        "shape" => "Forma",
        "fill" => "Preenchimento",
        "item_focus" => "Item em foco",
        "animation" => "Animação",
        "open" => "Abertura",
        "duration_ms" => "Duração (ms)",
        "stagger_ms" => "Intervalo entre itens (ms)",
        "label" => "Rótulo",
        "center" => "Centro",
        "pill" => "Pílula",
        "recording" => "Gravação",
        "notice" => "Aviso",
        "info" => "Informação",
        "window" => "Janela",
        "backdrop" => "Plano de fundo",
        "command" => "Programa e argumentos (um por campo)",
        "url" => "URL",
        "path" => "Caminho",
        "combo" => "Combinação de teclas",
        "mode" => "Modo de ditado",
        "op" => "Operação",
        "instruction" => "Instrução",
        "length" => "Comprimento",
        "format" => "Formato",
        "quality" => "Qualidade",
        "max_width" => "Largura máxima",
        "percent" => "Percentual",
        "region" => "Selecionar região",
        "directory" => "Pasta de destino",
        "cloud_consent" => "Permitir OCR na nuvem",
        "language" => "Idioma",
        "model" => "Modelo",
        "type" => "Tipo",
        _ => key,
    }
}

fn option_label(value: &str) -> &str {
    if let Some(op) = toolbox_core::transform::TransformOp::ALL
        .iter()
        .find(|op| op.as_str() == value)
    {
        return op.label();
    }
    match value {
        "circle" => "Círculo",
        "rounded" => "Arredondado",
        "square" => "Quadrado",
        "diamond" => "Losango",
        "blob" => "Bolha",
        "cut_corners" => "Cantos cortados",
        "pixel" => "Pixel",
        "arch" => "Arco",
        "brick" => "Bloco de montar",
        "none" => "Nenhum",
        "ring" => "Anel",
        "slices" => "Fatias",
        "dots" => "Pontos",
        "cross" => "Cruz",
        "disc" => "Disco",
        "panel" => "Painel",
        "pop" => "Crescer",
        "elastic" => "Elástico",
        "fade" => "Esmaecer",
        "drop" => "Queda",
        "spin" => "Giro",
        "type" => "Digitação",
        "glitch" => "Falha",
        "orbit" => "Órbita",
        "convert" => "Converter",
        "compress" => "Comprimir",
        "resize" => "Redimensionar",
        "strip_metadata" => "Remover metadados",
        "merge" => "Juntar",
        "split" => "Separar páginas",
        "rotate" => "Girar",
        "corrigir" => "Corrigir",
        "traduzir" => "Traduzir",
        "traduzir_en" => "Traduzir para inglês",
        "traduzir_pt" => "Traduzir para português",
        "resumir" => "Resumir",
        "formal" => "Formal",
        "informal" => "Informal",
        "mais_curto" => "Mais curto",
        "custom" => "Instrução própria",
        _ => value,
    }
}

/// Valores aceitos por um campo de texto com escolhas fixas; vazio para texto livre.
fn string_choices(key: &str) -> &'static [&'static str] {
    match key {
        "shape" => &[
            "circle",
            "rounded",
            "square",
            "diamond",
            "blob",
            "cut_corners",
            "pixel",
            "arch",
            "brick",
            "none",
        ],
        "style" => &["ring", "slices", "dots", "cross", "disc", "panel", "none"],
        "open" => &[
            "pop", "elastic", "fade", "drop", "spin", "type", "glitch", "orbit",
        ],
        _ => &[],
    }
}

/// Inteiros com faixa conhecida pelo núcleo ganham um trilho; os outros, um campo numérico.
fn integer_slider(key: &str) -> Option<std::ops::RangeInclusive<i64>> {
    match key {
        "quality" | "percent" => Some(1..=100),
        _ => None,
    }
}

/// Escolhe `text` entre `choices` com o seletor segmentado da janela (quebrando a linha).
/// Um valor fora da lista fica sem opção marcada até o usuário escolher uma.
fn choose_text(ui: &mut egui::Ui, id: &str, text: &mut String, choices: &[&str]) -> bool {
    let options: Vec<(&str, &str)> = choices
        .iter()
        .map(|choice| (*choice, option_label(choice)))
        .collect();
    let mut current = choices
        .iter()
        .copied()
        .find(|choice| *choice == text.as_str())
        .unwrap_or("");
    if widgets::segmented_wrapped(ui, id, &mut current, &options).changed() {
        *text = current.to_owned();
        true
    } else {
        false
    }
}

/// Formulários sobre os valores serializados: todos os campos continuam validados pelo núcleo.
fn value_form(ui: &mut egui::Ui, key: &str, value: &mut toml::Value) -> bool {
    let mut changed = false;
    ui.push_id(key, |ui| match value {
        toml::Value::Table(table) => {
            egui::CollapsingHeader::new(label(key))
                .default_open(matches!(key, "Ação" | "Tema"))
                .show(ui, |ui| {
                    for (child, value) in table {
                        // As versões de animação são do tema de origem: um tema do usuário não
                        // pode declará-las, então não viram campos editáveis.
                        if key == "motion" && child == "variant" {
                            continue;
                        }
                        changed |= value_form(ui, child, value);
                    }
                });
        }
        toml::Value::Array(values) => {
            ui.label(label(key));
            for (i, value) in values.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    changed |= value_form(ui, key, value);
                });
            }
            if key == "command" {
                if widgets::secondary_button(ui, "Adicionar argumento").clicked() {
                    values.push(toml::Value::String(String::new()));
                    changed = true;
                }
                if values.len() > 1
                    && widgets::danger_button(ui, "Remover último argumento").clicked()
                {
                    values.pop();
                    changed = true;
                }
            }
        }
        toml::Value::String(text) => {
            let choices = string_choices(key);
            if choices.is_empty() {
                ui.horizontal(|ui| {
                    let caption = ui.label(label(key));
                    if text.starts_with('#')
                        && let Ok(color) = toolbox_core::theme::Rgba::parse(text)
                    {
                        let mut rgba = color.rgba();
                        if ui
                            .color_edit_button_srgba_unmultiplied(&mut rgba)
                            .labelled_by(caption.id)
                            .changed()
                        {
                            *text = format!(
                                "#{:02x}{:02x}{:02x}{:02x}",
                                rgba[0], rgba[1], rgba[2], rgba[3]
                            );
                            changed = true;
                        }
                    }
                    changed |= ui
                        .text_edit_singleline(text)
                        .labelled_by(caption.id)
                        .changed();
                });
            } else {
                ui.label(label(key));
                changed |= choose_text(ui, "choice", text, choices);
            }
        }
        toml::Value::Integer(value) => {
            ui.horizontal(|ui| {
                ui.label(label(key));
                if let Some(range) = integer_slider(key) {
                    let mut current = (*value).clamp(*range.start(), *range.end()) as f32;
                    let chip = format!("{current:.0}");
                    if widgets::slider_with_chip(
                        ui,
                        &mut current,
                        *range.start() as f32..=*range.end() as f32,
                        chip,
                    )
                    .changed()
                        && current.round() as i64 != *value
                    {
                        *value = current.round() as i64;
                        changed = true;
                    }
                } else {
                    // Fora de ±2^53 o `f64` perderia precisão: o campo nem tenta.
                    let mut number = *value as f64;
                    if widgets::number_field(ui, key, &mut number, true)
                        && number.abs() <= 9_007_199_254_740_992.0
                    {
                        *value = number as i64;
                        changed = true;
                    }
                }
            });
        }
        toml::Value::Float(value) => {
            ui.horizontal(|ui| {
                ui.label(label(key));
                changed |= widgets::number_field(ui, key, value, false);
            });
        }
        toml::Value::Boolean(value) => {
            changed |= widgets::switch(ui, value, label(key), None).changed();
        }
        toml::Value::Datetime(_) => {}
    });
    changed
}

fn action_form(ui: &mut egui::Ui, fields: &mut toml::Value) -> bool {
    let kind = fields
        .get("type")
        .and_then(toml::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let operations: Vec<String> = match kind.as_str() {
        "transform" => toolbox_core::transform::TransformOp::ALL
            .iter()
            .map(|op| op.as_str().to_owned())
            .collect(),
        "image_tool" => ["convert", "compress", "resize", "strip_metadata"]
            .map(str::to_owned)
            .to_vec(),
        "pdf_tool" => ["merge", "split", "rotate"].map(str::to_owned).to_vec(),
        "text_ai" => [
            "corrigir",
            "traduzir",
            "traduzir_en",
            "traduzir_pt",
            "resumir",
            "formal",
            "informal",
            "mais_curto",
            "custom",
        ]
        .map(str::to_owned)
        .to_vec(),
        _ => Vec::new(),
    };
    if !operations.is_empty() {
        let mut op = fields
            .get("op")
            .and_then(toml::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let old = op.clone();
        let choices: Vec<&str> = operations.iter().map(String::as_str).collect();
        ui.label("Operação");
        choose_text(ui, "operation", &mut op, &choices);
        if op != old
            && let Some(table) = fields.as_table_mut()
        {
            for key in [
                "op",
                "length",
                "instruction",
                "format",
                "quality",
                "max_width",
                "percent",
            ] {
                table.remove(key);
            }
            table.insert("op".into(), toml::Value::String(op.clone()));
            let extra = match (kind.as_str(), op.as_str()) {
                ("transform", "password") => Some(("length", toml::Value::Integer(20))),
                ("text_ai", "custom") => Some((
                    "instruction",
                    toml::Value::String("Reescreva o texto".into()),
                )),
                ("image_tool", "convert") => Some(("format", toml::Value::String("png".into()))),
                ("image_tool", "compress") => Some(("quality", toml::Value::Integer(80))),
                ("image_tool", "resize") => Some(("percent", toml::Value::Integer(50))),
                _ => None,
            };
            if let Some((key, value)) = extra {
                table.insert(key.into(), value);
            }
        }
    }
    if let Some(table) = fields.as_table_mut() {
        if kind == "image_tool" {
            let op = table
                .get("op")
                .and_then(toml::Value::as_str)
                .unwrap_or_default();
            if op == "resize" {
                let mut width = table.contains_key("max_width");
                if widgets::segmented(
                    ui,
                    "resize-by",
                    &mut width,
                    &[(false, "Percentual"), (true, "Largura máxima")],
                )
                .changed()
                {
                    table.remove("max_width");
                    table.remove("percent");
                    if width {
                        table.insert("max_width".into(), toml::Value::Integer(1920));
                    } else {
                        table.insert("percent".into(), toml::Value::Integer(50));
                    }
                }
            }
            if table.get("format").and_then(toml::Value::as_str) == Some("jpeg") {
                let mut quality = table.contains_key("quality");
                if widgets::switch(ui, &mut quality, "Definir qualidade JPEG", None).changed() {
                    if quality {
                        table.insert("quality".into(), toml::Value::Integer(80));
                    } else {
                        table.remove("quality");
                    }
                }
            }
        }
        let keys: Vec<_> = table
            .keys()
            .filter(|key| !matches!(key.as_str(), "type" | "op"))
            .cloned()
            .collect();
        for key in keys {
            if let Some(value) = table.get_mut(&key) {
                if key == "format" {
                    if let toml::Value::String(format) = value {
                        let options: &[&str] = if kind == "image_tool" {
                            &["png", "jpeg", "webp"]
                        } else {
                            &["hex", "rgb", "hsl"]
                        };
                        ui.label(label("format"));
                        choose_text(ui, "format", format, options);
                    }
                } else {
                    value_form(ui, &key, value);
                }
            }
        }
        // Campos opcionais não precisam de TOML manual para serem incluídos ou removidos.
        // A pasta sugerida é a de imagens do usuário (XDG_PICTURES_DIR), como no salvamento.
        let pictures = toolbox_linux::capture::pictures_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "~/Pictures".into());
        let optional: &[(&str, &str)] = match kind.as_str() {
            "screenshot" => &[("directory", pictures.as_str())],
            "ocr" => &[("model", "vision")],
            _ => &[],
        };
        for (key, default) in optional {
            let mut enabled = table.contains_key(*key);
            if widgets::switch(ui, &mut enabled, &format!("Definir {}", label(key)), None).changed()
            {
                if enabled {
                    table.insert((*key).into(), toml::Value::String((*default).into()));
                } else {
                    table.remove(*key);
                }
            }
        }
    }
    match fields.clone().try_into::<Action>() {
        Ok(action) if action.validate().is_ok() => true,
        _ => {
            ui.colored_label(egui::Color32::RED, "Ação inválida; confira os campos.");
            false
        }
    }
}

fn instance_lock(runtime: &std::path::Path) -> io::Result<Option<File>> {
    // Nunca apagar o lock: uma nova instância precisa abrir o mesmo inode.
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(runtime.join("toolbox-settings.lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

fn window_fonts() -> egui::FontDefinitions {
    // Fontes Latin-1 já distribuídas pelo ToolBox, com licença OFL (o `OFL.txt` de cada uma
    // vai no pacote, em `licenses/fonts/`): só as que as janelas usam. As prévias dos temas do menu saem do `toolbox_radial`, com as fontes dele.
    let mut fonts = egui::FontDefinitions::empty();
    for (name, bytes) in [
        // Corpo do visual Adesivo.
        (
            "Inter",
            &include_bytes!("../../../crates/toolbox-radial/fonts/inter/Inter-latin1.ttf")[..],
        ),
        // Títulos do visual Adesivo.
        (
            "Rubik",
            &include_bytes!("../../../crates/toolbox-radial/fonts/rubik/Rubik-latin1.ttf")[..],
        ),
        // Título da janela do Estúdio.
        (
            "Jost",
            &include_bytes!("../../../crates/toolbox-radial/fonts/jost/Jost-latin1.ttf")[..],
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), egui::FontData::from_static(bytes).into());
        let mut chain = vec![name.to_owned()];
        if name != "Inter" {
            chain.push("Inter".into());
        }
        fonts
            .families
            .insert(egui::FontFamily::Name(name.into()), chain);
    }
    fonts.font_data.insert(
        "JetBrains Mono".into(),
        egui::FontData::from_static(include_bytes!(
            "../../../crates/toolbox-radial/fonts/jetbrains-mono/JetBrainsMono-latin1.ttf"
        ))
        .into(),
    );
    fonts
        .families
        .insert(egui::FontFamily::Proportional, vec!["Inter".into()]);
    fonts
        .families
        .insert(egui::FontFamily::Monospace, vec!["JetBrains Mono".into()]);
    fonts
}

pub use studio::run_studio;

/// A janela com o ícone do ToolBox, se o PNG embutido decodificar.
fn with_app_icon(viewport: egui::ViewportBuilder) -> egui::ViewportBuilder {
    match window_style::app_window_icon() {
        Some(icon) => viewport.with_icon(icon),
        None => viewport,
    }
}

/// Ponto de entrada do binário `toolbox-settings`.
const USAGE: &str = "Uso: toolbox-settings [--config caminho] [--page página]\n\
     Páginas: temas, menu, frases, geral, estudio, primeiros";

/// Os argumentos da linha de comando, em qualquer ordem.
#[derive(Debug, Default, PartialEq)]
struct Args {
    config: Option<PathBuf>,
    /// `--page primeiros`: abre direto numa página (o instalador abre nos primeiros passos).
    page: Option<Section>,
}

impl Section {
    /// O nome da página em `--page`.
    fn from_arg(name: &str) -> Option<Self> {
        Some(match name {
            "temas" => Section::Themes,
            "menu" => Section::Menu,
            "frases" => Section::Phrases,
            "geral" => Section::General,
            "estudio" => Section::Studio,
            "primeiros" => Section::Welcome,
            _ => return None,
        })
    }
}

fn parse_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Args, String> {
    let mut parsed = Args::default();
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        let value = || format!("Falta o valor de {}\n{USAGE}", flag.to_string_lossy());
        if flag == "--config" && parsed.config.is_none() {
            parsed.config = Some(args.next().map(PathBuf::from).ok_or_else(value)?);
        } else if flag == "--page" && parsed.page.is_none() {
            let name = args.next().ok_or_else(value)?;
            let page = name.to_str().and_then(Section::from_arg).ok_or_else(|| {
                format!("Página desconhecida: {}\n{USAGE}", name.to_string_lossy())
            })?;
            parsed.page = Some(page);
        } else {
            return Err(USAGE.into());
        }
    }
    Ok(parsed)
}

pub fn run_settings() -> Result<(), Box<dyn std::error::Error>> {
    let args = parse_args(std::env::args_os().skip(1))?;
    let path = match args.config {
        Some(path) => path,
        None => storage::config_path()?,
    };
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("XDG_RUNTIME_DIR indisponível")?;
    let Some(lock) = instance_lock(&runtime)? else {
        return Ok(());
    };
    let mut app = Settings::load(path)?;
    // Na primeira execução a janela abre nos primeiros passos (nunca nos testes, que não
    // passam por aqui).
    if let Some(page) = args.page {
        app.section = page;
    } else if app.welcome_page.first_run() {
        app.section = Section::Welcome;
    }
    eframe::run_native(
        "toolbox-settings",
        eframe::NativeOptions {
            event_loop_builder: Some(Box::new(|builder| {
                builder.with_wayland();
            })),
            viewport: with_app_icon(
                egui::ViewportBuilder::default()
                    .with_title("ToolBox — Configurações")
                    .with_app_id("toolbox-settings")
                    .with_inner_size([1280.0, 820.0]),
            ),
            ..Default::default()
        },
        Box::new(move |cc| {
            cc.egui_ctx.set_fonts(window_fonts());
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| e.to_string())?;
    drop(lock);
    Ok(())
}

#[cfg(test)]
mod args_tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        parse_args(args.iter().map(std::ffi::OsString::from))
    }

    #[test]
    fn settings_args_open_page_and_config() {
        assert_eq!(parse(&[]).unwrap(), Args::default());
        assert_eq!(
            parse(&["--page", "primeiros"]).unwrap().page,
            Some(Section::Welcome)
        );
        let both = parse(&["--page", "primeiros", "--config", "/x/config.toml"]).unwrap();
        assert_eq!(both.page, Some(Section::Welcome));
        assert_eq!(both.config, Some(PathBuf::from("/x/config.toml")));
        let swapped = parse(&["--config", "/x/c.toml", "--page", "temas"]).unwrap();
        assert_eq!(swapped.page, Some(Section::Themes));
        assert!(
            parse(&["--page"])
                .unwrap_err()
                .contains("Falta o valor de --page")
        );
        assert!(
            parse(&["--page", "nada"])
                .unwrap_err()
                .contains("Página desconhecida")
        );
        assert!(parse(&["--page", "menu", "--page", "menu"]).is_err());
        assert!(parse(&["--outro"]).unwrap_err().contains("primeiros"));
    }
}

/// Para os testes: a janela sobre `path`, com uma recarga falsa que só conta os pedidos.
#[cfg(test)]
pub(crate) fn test_settings(path: PathBuf) -> io::Result<Settings> {
    let mut settings = Settings::load(path)?;
    settings.reload = fake_reload;
    settings.test_theme = fake_test_theme;
    // Nenhum teste lê o `kdeglobals` de verdade.
    settings.read_kde_factor = || None;
    Ok(settings)
}

#[cfg(test)]
thread_local! {
    static FAKE_RELOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// Arquivos que o "Testar na tela" mandaria ao daemon nos testes.
    static TESTED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn fake_test_theme(source: &str) -> io::Result<()> {
    TESTED.with(|t| t.borrow_mut().push(source.to_owned()));
    Ok(())
}

#[cfg(test)]
fn fake_reload() -> io::Result<()> {
    FAKE_RELOADS.with(|count| count.set(count.get() + 1));
    Ok(())
}

#[cfg(test)]
pub(crate) fn fake_reloads() -> usize {
    FAKE_RELOADS.with(std::cell::Cell::get)
}

#[cfg(test)]
mod ui_test {
    use super::*;

    pub fn context() -> egui::Context {
        let ctx = egui::Context::default();
        ctx.set_fonts(window_fonts());
        ctx.enable_accesskit();
        ctx
    }

    pub fn frame(
        ctx: &egui::Context,
        width: f32,
        events: Vec<egui::Event>,
        draw: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 1200.0),
                )),
                events,
                ..Default::default()
            },
            draw,
        );
        output.textures_delta.clear();
        output
    }

    pub fn node<'a>(output: &'a egui::FullOutput, text: &str) -> Option<&'a egui::accesskit::Node> {
        output
            .platform_output
            .accesskit_update
            .as_ref()?
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label() == Some(text) || node.value() == Some(text)).then_some(node)
            })
    }

    pub fn nodes<'a>(
        output: &'a egui::FullOutput,
        text: &'a str,
    ) -> impl Iterator<Item = &'a egui::accesskit::Node> {
        output
            .platform_output
            .accesskit_update
            .iter()
            .flat_map(|tree| &tree.nodes)
            .filter_map(move |(_, node)| {
                (node.label() == Some(text) || node.value() == Some(text)).then_some(node)
            })
    }

    pub fn bounds(output: &egui::FullOutput, text: &str) -> egui::Rect {
        node_rect(node(output, text).unwrap_or_else(|| panic!("Controle ausente: {text}")))
    }

    pub fn node_rect(node: &egui::accesskit::Node) -> egui::Rect {
        let b = node.bounds().expect("controle com área");
        egui::Rect::from_min_max(
            egui::pos2(b.x0 as f32, b.y0 as f32),
            egui::pos2(b.x1 as f32, b.y1 as f32),
        )
    }

    pub fn click(
        pos: egui::Pos2,
        mut frame: impl FnMut(Vec<egui::Event>) -> egui::FullOutput,
    ) -> egui::FullOutput {
        frame(vec![egui::Event::PointerMoved(pos)]);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![button(true)]);
        frame(vec![button(false)])
    }

    /// Todos os retângulos, também os de dentro de grupos (`Shape::Vec`): um quadro com
    /// sombra desenha a sombra e o cartão juntos num grupo.
    pub fn rectangles(output: &egui::FullOutput) -> impl Iterator<Item = &egui::epaint::RectShape> {
        fn walk<'a>(shape: &'a egui::Shape, out: &mut Vec<&'a egui::epaint::RectShape>) {
            match shape {
                egui::Shape::Rect(rect) => out.push(rect),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut out);
        }
        out.into_iter()
    }

    pub fn texts(output: &egui::FullOutput) -> impl Iterator<Item = &egui::epaint::TextShape> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text),
                _ => None,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_and_studio_windows_carry_the_app_icon() {
        let icon = window_style::app_window_icon().expect("ícone embutido");
        assert_eq!((icon.width, icon.height), (128, 128));
        assert_eq!(icon.rgba.len(), 128 * 128 * 4);
        let viewport = with_app_icon(egui::ViewportBuilder::default());
        assert_eq!(viewport.icon.as_deref(), Some(&icon));
    }

    #[test]
    fn top_tabs_active_marker_focus_and_search() {
        let dir = std::env::temp_dir().join(format!("toolbox-tabs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[settings]\nwindow_theme = 'bege'").unwrap();
        let mut app = test_settings(path).unwrap();
        app.section = Section::Phrases;
        app.kde_factor = Some(Some(0.0));
        let ctx = ui_test::context();
        let mut frame = |events| {
            ui_test::frame(&ctx, 900.0, events, |ui| {
                eframe::App::ui(&mut app, ui, &mut eframe::Frame::_new_kittest());
            })
        };
        frame(vec![]);
        let out = frame(vec![]);
        let target = ui_test::bounds(&out, "Geral");
        let hover = frame(vec![egui::Event::PointerMoved(target.center())]);
        assert_eq!(
            hover.platform_output.cursor_icon,
            egui::CursorIcon::PointingHand
        );
        ui_test::click(target.center(), &mut frame);
        let out = frame(vec![]);
        let p = window_style::current();
        let active = ui_test::nodes(&out, "Geral")
            .find(|node| node.role() == egui::Role::Tab)
            .unwrap();
        assert_eq!(ui_test::node_rect(active), target);
        assert_eq!(target.height(), widgets_shell::TAB_HEIGHT);
        assert!(target.top() < 80.0, "aba no topo: {target:?}");
        // Adesivo âmbar com borda, sombra dura deslocada e anel de foco por fora.
        assert!(ui_test::rectangles(&out).any(|r| r.fill == p.accent
            && r.rect == target
            && r.stroke == Stroke::new(p.border_width, p.border)));
        assert!(
            ui_test::rectangles(&out)
                .any(|r| r.fill == p.border && r.rect == target.translate(egui::vec2(3.0, 3.0)))
        );
        assert!(
            ui_test::rectangles(&out)
                .any(|r| r.stroke == window_style::focus_stroke(&p) && r.rect == target.expand(3.0))
        );
        let search = ui_test::bounds(&out, "Buscar ajuste… · Ctrl K");
        assert!(
            search.right() <= 900.0 && search.top() < 140.0,
            "{search:?}"
        );
        ui_test::click(search.center(), &mut frame);
        frame(vec![egui::Event::Text("frases".into())]);
        let results = frame(vec![]);
        assert!(ui_test::node(&results, "Resultados").is_some());
        // As abas continuam lá; os resultados abrem por cima da página.
        assert!(ui_test::nodes(&results, "Geral").any(|n| n.role() == egui::Role::Tab));
        let result = ui_test::bounds(&results, "Frases · Frases");
        assert_eq!(result.height(), 40.0);
        assert!(result.top() > search.bottom());
        ui_test::click(result.center(), &mut frame);
        let after = frame(vec![]);
        assert!(ui_test::node(&after, "Resultados").is_none());
        assert_eq!(app.section, Section::Phrases);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn search_results_scroll_below_the_field_and_close() {
        let dir = std::env::temp_dir().join(format!("toolbox-search-low-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "# vazio\n").unwrap();
        let mut app = test_settings(path).unwrap();
        app.section = Section::Phrases;
        let ctx = ui_test::context();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0));
        let mut frame = |events: Vec<egui::Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| eframe::App::ui(&mut app, ui, &mut eframe::Frame::_new_kittest()),
            );
            output.textures_delta.clear();
            output
        };
        frame(vec![]);
        let out = frame(vec![]);
        let search = ui_test::bounds(&out, "Buscar ajuste… · Ctrl K");
        ui_test::click(search.center(), &mut frame);
        frame(vec![egui::Event::Text("e".into())]);
        let out = frame(vec![]);
        let heading = ui_test::bounds(&out, "Resultados");
        assert!(heading.top() > search.bottom(), "{heading:?} {search:?}");
        // A lista não cabe: rola dentro do cartão, que termina dentro da janela.
        // A lista não cabe: rola num recorte que começa abaixo do campo e termina na janela.
        let clip = out
            .shapes
            .iter()
            .find(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Resultados"))
            .expect("sem o texto Resultados")
            .clip_rect;
        assert!(clip.top() > search.bottom(), "{clip:?} cobre {search:?}");
        assert!(clip.bottom() <= screen.bottom(), "{clip:?}");
        let results = out
            .platform_output
            .accesskit_update
            .iter()
            .flat_map(|tree| &tree.nodes)
            .filter(|(_, n)| n.label().is_some_and(|l| l.contains(" · ")))
            .count();
        assert!(
            results > 8,
            "a busca 'e' devia achar muitos ajustes: {results}"
        );
        // Esc fecha e mantém o texto; digitar abre de novo; clicar fora fecha.
        frame(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let out = frame(vec![]);
        assert!(ui_test::node(&out, "Resultados").is_none());
        // O texto ficou: clicar no campo reabre os mesmos resultados.
        ui_test::click(search.center(), &mut frame);
        let out = frame(vec![]);
        assert!(ui_test::node(&out, "Resultados").is_some());
        ui_test::click(egui::pos2(450.0, 560.0), &mut frame);
        let out = frame(vec![]);
        assert!(ui_test::node(&out, "Resultados").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_footer_fixed_height_with_error() {
        for theme in ["toolbox", "bege"] {
            let dir =
                std::env::temp_dir().join(format!("toolbox-footer-{theme}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("config.toml");
            std::fs::write(&path, "# original").unwrap();
            let mut app = test_settings(path.clone()).unwrap();
            app.section = Section::Phrases;
            app.config.settings.window_theme = theme.into();
            let ctx = ui_test::context();
            let mut frame = |events| {
                ui_test::frame(&ctx, 900.0, events, |ui| {
                    eframe::App::ui(&mut app, ui, &mut eframe::Frame::_new_kittest());
                })
            };
            frame(vec![]);
            let out = frame(vec![]);
            let save = ui_test::bounds(&out, "Salvar");
            let phrases = ui_test::bounds(&out, "Frases");
            // Uma alteração externa força o salvar real a reportar erro e preservar o arquivo.
            std::fs::write(&path, "# alterado fora da janela").unwrap();
            ui_test::click(save.center(), &mut frame);
            let out = frame(vec![]);
            let after = ui_test::bounds(&out, "Salvar");
            let p = window_style::current();
            let error = ui_test::texts(&out)
                .find(|t| t.galley.text().starts_with("Não foi possível salvar:"))
                .unwrap();
            assert_eq!(after, save);
            assert_eq!(ui_test::bounds(&out, "Frases"), phrases);
            assert!(ui_test::rectangles(&out).any(|r| r.fill == p.panel
                && r.rect.height() == 64.0
                && r.rect.contains_rect(after)));
            assert!(
                error.visual_bounding_rect().right() <= ui_test::bounds(&out, "Descartar").left()
            );
            assert_eq!(error.galley.job.sections[0].format.color, p.danger_text);
            assert!(app.has_pending());
            assert_eq!(
                std::fs::read_to_string(path).unwrap(),
                "# alterado fora da janela"
            );
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn review_pages_use_only_the_window_widgets() {
        // Os padrões são montados aqui para que este próprio teste não os contenha.
        let banned = [
            ["Combo", "Box"].concat(),
            [".check", "box("].concat(),
            ["Check", "box::"].concat(),
            ["Drag", "Value"].concat(),
            ["ui.", "button("].concat(),
            [".small_", "button("].concat(),
            ["egui::", "Slider"].concat(),
        ];
        let pages = [
            ("main.rs", include_str!("main.rs")),
            ("menu_page.rs", include_str!("menu_page.rs")),
            ("general_page.rs", include_str!("general_page.rs")),
            ("phrases_page.rs", include_str!("phrases_page.rs")),
            ("theme_page.rs", include_str!("theme_page.rs")),
            ("export.rs", include_str!("export.rs")),
            ("widgets_shell.rs", include_str!("widgets_shell.rs")),
            ("studio_page.rs", include_str!("studio_page.rs")),
            ("welcome_page.rs", include_str!("welcome_page.rs")),
        ];
        for (file, source) in pages {
            for (number, line) in source.lines().enumerate() {
                for pattern in &banned {
                    assert!(
                        !line.contains(pattern.as_str()),
                        "{file}:{}: widget de série `{pattern}`",
                        number + 1
                    );
                }
            }
        }
    }

    #[test]
    fn search_finds_speed_and_backdrop() {
        // Velocidade, fundo padrão, loop e "Reduzir movimento" agora só existem em Temas.
        for query in ["velo", "fundo padrão", "loop", "reduzir"] {
            let pages: Vec<_> = search(query).iter().map(|(_, page, _)| *page).collect();
            assert!(!pages.is_empty(), "{query}");
            assert!(pages.iter().all(|p| *p == Section::Themes), "{query}");
        }
        assert!(
            search("anel")
                .iter()
                .any(|(label, page, _)| *page == Section::Themes && *label == "Fundo do menu")
        );
    }

    #[test]
    fn deleting_own_theme_is_pending_until_save_and_undoable() {
        let dir = std::env::temp_dir().join(format!("toolbox-t10-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, toml::to_string(&Config::default()).unwrap()).unwrap();
        let theme = dir.join("themes/meu.toml");
        std::fs::write(
            &theme,
            r#"base = "toolbox"
title = "Meu"
"#,
        )
        .unwrap();
        let mut app = test_settings(path).unwrap();
        app.queue_delete("meu").unwrap();
        assert_eq!(app.pending_count(), 1);
        assert!(theme.exists());
        app.undo_all();
        assert_eq!(app.pending_count(), 0);
        assert!(theme.exists());
        app.queue_delete("meu").unwrap();
        app.save_all();
        assert!(!theme.exists(), "{}", app.status);
        assert_eq!(app.pending_count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_save_restores_deleted_themes_and_keeps_the_draft() {
        let dir = std::env::temp_dir().join(format!("toolbox-t10-rollback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "# original
",
        )
        .unwrap();
        let theme = dir.join("themes/meu.toml");
        let theme_source = r#"base = "toolbox"
title = "Meu"
"#;
        std::fs::write(&theme, theme_source).unwrap();
        let mut app = test_settings(path.clone()).unwrap();
        app.queue_delete("meu").unwrap();
        std::fs::write(
            &path,
            "# mudança externa
",
        )
        .unwrap();
        app.save_all();
        assert_eq!(std::fs::read_to_string(theme).unwrap(), theme_source);
        assert_eq!(app.pending_count(), 1);
        assert!(!dir.join("themes/.apagados").exists());
        assert!(
            app.status.contains("Não foi possível salvar"),
            "{}",
            app.status
        );
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "# mudança externa
"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deleting_active_theme_clears_references_and_preserves_menu_edits() {
        let dir =
            std::env::temp_dir().join(format!("toolbox-t10-references-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        let path = dir.join("config.toml");
        let mut config = Config {
            theme: "meu".into(),
            ..Config::default()
        };
        config.menu.items[0].theme = Some("meu".into());
        config.clipboard.theme = "meu".into();
        let profile = Config::from_toml_str(
            r#"
[[profiles]]
name = "Teste"
apps = ["teste"]
[[profiles.menu.items]]
label = "Gaveta"
theme = "meu"
[[profiles.menu.items.items]]
label = "Captura"
action = { type = "screenshot", region = true }
"#,
        )
        .unwrap();
        config.profiles = profile.profiles;
        std::fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
        std::fs::write(
            dir.join("themes/meu.toml"),
            r#"base = "toolbox"
title = "Meu"
"#,
        )
        .unwrap();
        let mut app = test_settings(path.clone()).unwrap();
        app.menu_page
            .set_show_descriptions(!config.show_descriptions);
        app.queue_delete("meu").unwrap();
        app.save_all();
        let saved = Config::from_toml_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(saved.theme, "toolbox");
        assert_eq!(saved.menu.items[0].theme, None);
        assert!(saved.clipboard.theme.is_empty());
        assert_eq!(
            saved.profiles[0].menu.as_ref().unwrap().items[0].theme,
            None
        );
        assert_eq!(saved.show_descriptions, !config.show_descriptions);
        assert_eq!(app.menu_page.menu().items[0].theme, None);
        assert_eq!(app.pending_count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deleting_theme_updates_named_menus() {
        let dir = std::env::temp_dir().join(format!("toolbox-named-menus-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            r#"# menu do botão da frente
[[menus.frente.items]]
label = "Gaveta"
theme = "meu" # some junto com o tema
[[menus.frente.items.items]]
label = "Captura"
theme = "pixel"
action = { type = "screenshot", region = true }
"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("themes/meu.toml"),
            "base = \"toolbox\"\ntitle = \"Meu\"\n",
        )
        .unwrap();
        let mut app = test_settings(path.clone()).unwrap();
        app.queue_delete("meu").unwrap();
        app.save_all();
        let source = std::fs::read_to_string(path).unwrap();
        let saved = Config::from_toml_str(&source).unwrap();
        let drawer = &saved.menus["frente"].items[0];
        assert_eq!(drawer.theme, None, "{source}");
        assert_eq!(drawer.items[0].theme.as_deref(), Some("pixel"));
        assert!(source.contains("# menu do botão da frente"), "{source}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deleting_theme_keeps_item_comments_in_named_menus() {
        let dir = std::env::temp_dir().join(format!(
            "toolbox-named-menus-comments-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            r#"# menu do botão da frente
[[menus.frente.items]]
label = "Gaveta"
theme = "meu" # some junto com o tema
# comentário do subitem
[[menus.frente.items.items]]
label = "Captura"
theme = "pixel" # tema mantido
action = { type = "screenshot", region = true }

[menus.outro] # outro menu
# item outro
[[menus.outro.items]]
label = "Colar" # rótulo
theme = "meu"
action = { type = "keys", combo = "ctrl+v" }
"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("themes/meu.toml"),
            "base = \"toolbox\"\ntitle = \"Meu\"\n",
        )
        .unwrap();
        let mut app = test_settings(path.clone()).unwrap();
        app.queue_delete("meu").unwrap();
        app.save_all();

        let source = std::fs::read_to_string(&path).unwrap();
        let saved = Config::from_toml_str(&source).unwrap();
        assert_eq!(saved.menus["frente"].items[0].theme, None, "{source}");
        assert_eq!(saved.menus["outro"].items[0].theme, None, "{source}");
        for comment in [
            "# menu do botão da frente",
            "# comentário do subitem",
            "# tema mantido",
            "# outro menu",
            "# item outro",
            "# rótulo",
        ] {
            assert!(
                source.contains(comment),
                "comentário perdido {comment}:\n{source}"
            );
        }
        assert_eq!(app.pending_count(), 0);

        // Um segundo salvamento após mudar outra preferência não pode ressuscitar o tema
        // apagado nem reserializar os menus extras intocados.
        app.menu_page
            .set_show_descriptions(!saved.show_descriptions);
        app.save_all();
        let source2 = std::fs::read_to_string(&path).unwrap();
        let saved2 = Config::from_toml_str(&source2).unwrap();
        assert_eq!(saved2.menus["frente"].items[0].theme, None, "{source2}");
        assert_eq!(saved2.menus["outro"].items[0].theme, None, "{source2}");
        for comment in [
            "# menu do botão da frente",
            "# comentário do subitem",
            "# tema mantido",
            "# outro menu",
            "# item outro",
            "# rótulo",
        ] {
            assert!(
                source2.contains(comment),
                "comentário perdido no 2º salvar {comment}:\n{source2}"
            );
        }
        assert_eq!(app.pending_count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn selecting_theme_is_pending_until_common_save() {
        let dir =
            std::env::temp_dir().join(format!("toolbox-t10-selection-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "# config
",
        )
        .unwrap();
        let mut app = test_settings(path.clone()).unwrap();
        app.use_theme("pixel");
        assert_eq!(app.pending_count(), 1);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# config
"
        );
        app.save_all();
        assert_eq!(
            Config::from_toml_str(&std::fs::read_to_string(path).unwrap())
                .unwrap()
                .theme,
            "pixel"
        );
        assert_eq!(app.pending_count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn window_is_adesivo_whatever_the_legacy_window_theme_or_menu_theme() {
        for (window, menu) in [
            ("seguir", "jellykit"),
            ("noturno", "toolbox"),
            ("anotado", "bege"),
            ("tema-que-sumiu", "toolbox"),
            ("", "toolbox"),
        ] {
            let dir = std::env::temp_dir().join(format!(
                "toolbox-window-adesivo-{window}-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("config.toml");
            std::fs::write(
                &path,
                format!("theme = '{menu}'\n[settings]\nwindow_theme = '{window}'\n"),
            )
            .unwrap();
            let app = test_settings(path.clone()).unwrap();
            assert_eq!(app.config.settings.window_theme, window);
            // Nenhum aviso: nem erro, nem nota.
            assert!(app.status.is_empty(), "{window}: {}", app.status);
            // O Backup leva e traz o valor legado sem exigir o tema.
            let package = dir.join("backup.toml");
            assert_eq!(
                export::export_file(&package, &app.config, &dir.join("themes")).unwrap(),
                Vec::<String>::new(),
                "{window}"
            );
            assert!(matches!(
                export::import_file(&package, &path, true).unwrap(),
                export::ImportResult::Imported(_)
            ));
            let mut app = test_settings(path).unwrap();
            assert!(app.status.is_empty(), "{window}: {}", app.status);
            assert_eq!(app.config.settings.window_theme, window);
            let ctx = ui_test::context();
            ui_test::frame(&ctx, 900.0, vec![], |ui| {
                eframe::App::ui(&mut app, ui, &mut eframe::Frame::_new_kittest());
            });
            assert_eq!(window_style::current(), window_style::ADESIVO, "{window}");
            assert_eq!(app.pending_count(), 0, "{window}");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn window_fonts_keep_only_what_the_windows_draw_with() {
        // Inter (corpo), Rubik (títulos), Jost (título do Estúdio) e a monoespaçada.
        let fonts = window_fonts();
        let mut data: Vec<&str> = fonts.font_data.keys().map(String::as_str).collect();
        data.sort_unstable();
        assert_eq!(data, ["Inter", "JetBrains Mono", "Jost", "Rubik"]);
        let mut named: Vec<String> = fonts
            .families
            .keys()
            .filter_map(|f| match f {
                egui::FontFamily::Name(name) => Some(name.to_string()),
                _ => None,
            })
            .collect();
        named.sort_unstable();
        assert_eq!(named, ["Inter", "Jost", "Rubik"]);
    }

    #[test]
    fn window_palette_uses_embedded_fonts() {
        let ctx = egui::Context::default();
        ctx.set_fonts(window_fonts());
        window_style::set_current(&ctx, window_style::WindowPalette::active(false));
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.heading("Título com acentos");
            ui.label("Configuração e descrição");
        });
        output.textures_delta.clear();
    }

    #[test]
    fn search_finds_sections_by_name_and_keyword_without_accents() {
        let found = |q: &str| -> Vec<Section> {
            let q = fold(q);
            Section::ALL.into_iter().filter(|s| s.matches(&q)).collect()
        };
        assert_eq!(found(""), Section::ALL);
        assert_eq!(found("  "), Section::ALL);
        assert_eq!(found("Ícone"), [Section::Menu]);
        assert_eq!(found("prévia"), [Section::Themes]);
        assert!(found("ONDE").is_empty());
        assert_eq!(found("animação"), [Section::Themes]);
        assert!(found("geral").contains(&Section::General));
        assert!(found("backup").contains(&Section::General));
        assert!(found("zzz").is_empty());
    }

    #[test]
    fn recording_ctrl_s_records_instead_of_saving() {
        let dir =
            std::env::temp_dir().join(format!("toolbox-settings-record-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "# original\n").unwrap();
        let mut app = test_settings(path.clone()).unwrap();
        app.section = Section::Menu;
        let ctx = ui_test::context();
        let frame = |app: &mut Settings, events| {
            ui_test::frame(&ctx, 1400.0, events, |ui| {
                eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest());
            })
        };
        frame(&mut app, vec![]);
        let mut out = frame(&mut app, vec![]);
        for label in ["Botão da frente", "Atalho", "Gravar atalho"] {
            let target = ui_test::bounds(&out, label).center();
            ui_test::click(target, |events| frame(&mut app, events));
            out = frame(&mut app, vec![]);
        }
        let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
        frame(
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: Some(egui::Key::S),
                pressed: true,
                repeat: false,
                modifiers: ctrl,
            }],
        );
        assert_eq!(storage::read_config(&path).unwrap(), "# original\n");
        app.save_all();
        let saved = Config::from_toml_str(&storage::read_config(&path).unwrap()).unwrap();
        assert_eq!(saved.settings.shortcuts, ["Ctrl+S"]);
        assert!(!app.section_pending(Section::Menu));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn general_save_and_menu_edits_share_descriptions() {
        let dir =
            std::env::temp_dir().join(format!("toolbox-settings-sync-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "show_descriptions = true\n").unwrap();
        let mut app = test_settings(path.clone()).unwrap();
        app.menu_page.set_show_descriptions(false);
        assert!(app.section_pending(Section::Menu));
        assert!(app.section_pending(Section::Themes));
        app.save_all();
        assert!(!app.section_pending(Section::Menu));
        assert!(!app.section_pending(Section::Themes));
        assert!(
            !Config::from_toml_str(&storage::read_config(&path).unwrap())
                .unwrap()
                .show_descriptions
        );
        app.menu_page.set_show_descriptions(true);
        app.config.show_descriptions = app.menu_page.show_descriptions();
        assert!(app.config.show_descriptions);
        assert!(
            !Config::from_toml_str(&app.source)
                .unwrap()
                .show_descriptions
        );
        app.config.motion_loop = !app.config.motion_loop;
        assert!(app.section_pending(Section::Themes));
        assert!(!app.section_pending(Section::General));
        assert!(app.has_pending());
        app.config.text_ai.preview = !app.config.text_ai.preview;
        assert!(app.section_pending(Section::General));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_instance_until_the_window_exits() {
        let dir =
            std::env::temp_dir().join(format!("toolbox-settings-instance-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = instance_lock(&dir).unwrap().unwrap();
        assert!(instance_lock(&dir).unwrap().is_none());
        drop(first);
        assert!(instance_lock(&dir).unwrap().is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;
    #[test]
    fn review_pending_fields_and_singular_plural() {
        let mut app =
            test_settings(std::env::temp_dir().join("toolbox-review-count/config.toml")).unwrap();
        assert_eq!(app.pending_count(), 0);
        app.config.motion_speed = 0.5;
        assert_eq!(app.pending_count(), 1);
        assert_eq!(pending_text(1, false), "1 mudança não salva");
        app.config.motion_loop = false;
        app.config.respect_reduced_motion = !app.config.respect_reduced_motion;
        assert_eq!(app.pending_count(), 3);
        assert_eq!(pending_text(3, false), "3 mudanças não salvas");
        assert_eq!(pending_text(0, false), "Tudo salvo");
        assert_eq!(pending_text(0, true), "Salvo.");
    }
    #[test]
    fn review_search_uses_the_same_results_as_navigation() {
        let speed = search("velo");
        assert!(speed.iter().any(|(_, page, _)| *page == Section::Themes));
        assert!(!speed.iter().any(|(_, page, _)| *page == Section::General));
        assert!(
            search("anel")
                .iter()
                .any(|(label, page, _)| *label == "Fundo do menu" && *page == Section::Themes)
        );
        let mut app =
            test_settings(std::env::temp_dir().join("toolbox-review-search/config.toml")).unwrap();
        app.navigate_to(Section::General, "exportar importar");
        assert_eq!(app.section, Section::General);
        assert_eq!(app.anchor.as_deref(), Some("exportar importar"));
        // "Fundo padrão" leva a Temas, já em "Todos os temas".
        let (_, page, anchor) = search("fundo padrão")[0];
        app.navigate_to(page, anchor);
        assert_eq!(app.section, Section::Themes);
    }
    #[test]
    fn review_failed_theme_move_restores_config_and_keeps_the_draft() {
        let dir = std::env::temp_dir().join(format!("toolbox-review-move-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        let source = "theme = 'meu' # original\n";
        let path = dir.join("config.toml");
        std::fs::write(&path, source).unwrap();
        std::fs::write(
            dir.join("themes/meu.toml"),
            "base = 'toolbox'\ntitle = 'Meu'\n",
        )
        .unwrap();
        std::fs::write(dir.join("themes/.apagados"), "bloqueio de teste").unwrap();
        let mut app = test_settings(path.clone()).unwrap();
        app.queue_delete("meu").unwrap();
        app.save_all();
        assert_eq!(std::fs::read_to_string(path).unwrap(), source);
        assert!(dir.join("themes/meu.toml").exists());
        assert_eq!(app.pending_count(), 1);
        assert!(app.status.contains("Não foi possível apagar"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn review_global_undo_waits_for_confirmation() {
        let mut app =
            test_settings(std::env::temp_dir().join("toolbox-review-undo/config.toml")).unwrap();
        app.request_undo_all();
        assert!(!app.confirm_undo);
        app.config.motion_speed = 0.5;
        app.request_undo_all();
        assert!(app.confirm_undo);
        assert_eq!(app.config.motion_speed, 0.5);
    }
}

#[cfg(test)]
mod versao_a_tests {
    use super::*;
    use eframe::egui::Color32;
    use ui_test::{bounds, click, node_rect, nodes, rectangles, texts};

    /// A janela inteira, quadro a quadro, sobre um `config.toml` temporário.
    struct Window {
        ctx: egui::Context,
        app: Settings,
        dir: PathBuf,
        width: f32,
    }

    impl Window {
        fn open(name: &str, theme: &str, section: Section, width: f32) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "toolbox-versao-a-{name}-{theme}-{}-{width}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("config.toml");
            std::fs::write(&path, format!("[settings]\nwindow_theme = '{theme}'\n")).unwrap();
            let mut app = test_settings(path).unwrap();
            app.section = section;
            app.kde_factor = Some(Some(0.0));
            app.welcome_page = welcome_page::WelcomePage::with(
                std::sync::Arc::new(|| Ok(Vec::new())),
                std::sync::Arc::new(|_, _| Ok(())),
                None,
            );
            let mut window = Self {
                ctx: ui_test::context(),
                app,
                dir,
                width,
            };
            window.frame(vec![]);
            window.frame(vec![]);
            window
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let app = &mut self.app;
            ui_test::frame(&self.ctx, self.width, events, |ui| {
                eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest());
            })
        }

        fn click(&mut self, pos: egui::Pos2) -> egui::FullOutput {
            click(pos, |events| self.frame(events));
            self.frame(vec![])
        }

        fn tab(&mut self, label: &str) -> egui::Rect {
            let out = self.frame(vec![]);
            node_rect(
                nodes(&out, label)
                    .find(|n| n.role() == egui::Role::Tab)
                    .unwrap_or_else(|| panic!("sem a aba {label}")),
            )
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn text<'a>(out: &'a egui::FullOutput, wanted: &str, size: f32) -> &'a egui::epaint::TextShape {
        texts(out)
            .find(|t| {
                t.galley.text() == wanted && t.galley.job.sections[0].format.font_id.size == size
            })
            .unwrap_or_else(|| panic!("sem o texto {wanted:?} em {size} px"))
    }

    fn ink(shape: &egui::epaint::TextShape) -> Color32 {
        let color = shape
            .override_text_color
            .unwrap_or(shape.galley.job.sections[0].format.color);
        if color == Color32::PLACEHOLDER {
            shape.fallback_color
        } else {
            color
        }
    }

    fn weight(shape: &egui::epaint::TextShape) -> bool {
        let coords = &shape.galley.job.sections[0].format.coords;
        *coords == egui::epaint::text::VariationCoords::new([("wght", 600.0)])
    }

    #[test]
    fn the_pad_settings_leave_general_for_the_menu_controle_tab() {
        let mut w = Window::open("controle", "anotado", Section::General, 1280.0);
        let out = w.frame(vec![]);
        assert!(texts(&out).all(|t| t.galley.text() != "Usar o controle"));
        let found = search("gamepad");
        let &(_, section, anchor) = found
            .iter()
            .find(|r| r.1 == Section::Menu)
            .expect("a busca leva o controle à página Menu");
        w.app.navigate_to(section, anchor);
        w.frame(vec![]);
        let out = w.frame(vec![]);
        assert_eq!(w.app.menu_page.device(), menu_model::Device::Pad);
        assert!(texts(&out).any(|t| t.galley.text() == "Usar o controle"));
        // Mudar o controle marca a página Menu, onde ele está agora.
        assert!(!w.app.section_pending(Section::Menu));
        w.app.config.gamepad.stay_open = !w.app.config.gamepad.stay_open;
        assert!(w.app.section_pending(Section::Menu));
    }

    #[test]
    fn top_tabs_fit_with_icon_and_pending_marker() {
        for width in [900.0, 1280.0] {
            let mut w = Window::open("tabs", "anotado", Section::Phrases, width);
            for (label, section) in [("Frases", Section::Phrases), ("Temas", Section::Themes)] {
                let target = w.tab(label);
                let out = w.click(target.center());
                assert_eq!(w.app.section, section);
                let p = window_style::current();
                let name = text(&out, label, 14.0);
                assert_eq!(ink(name), p.accent_text);
                assert!(weight(name), "ativa em peso 600");
                // Inativa em texto normal; o passar do mouse só realça o fundo.
                let other = w.tab("Estúdio");
                let out = w.frame(vec![egui::Event::PointerGone]);
                let idle = text(&out, "Estúdio", 14.0);
                assert_eq!(ink(idle), p.text);
                assert!(!weight(idle));
                w.frame(vec![egui::Event::PointerMoved(other.center())]);
                let out = w.frame(vec![]);
                assert!(
                    rectangles(&out)
                        .any(|r| r.rect == other && r.fill == window_style::hover_overlay(&p))
                );
                w.frame(vec![egui::Event::PointerGone]);
            }
            // Todas as abas no alto, dentro da janela e sem se sobrepor.
            let tabs: Vec<egui::Rect> = Section::ALL
                .iter()
                .map(|section| w.tab(section.label()))
                .collect();
            for (i, a) in tabs.iter().enumerate() {
                assert!(a.top() >= 0.0 && a.bottom() < 140.0, "{width}: {a:?}");
                assert!(a.right() <= width, "{width}: {a:?}");
                for b in &tabs[i + 1..] {
                    assert!(!a.intersects(*b), "{width}: {a:?} {b:?}");
                }
            }
            // A busca no fim da linha, dentro da janela; com largura de sobra, na mesma
            // linha das abas e encostada à direita.
            let out = w.frame(vec![]);
            let search = bounds(&out, "Buscar ajuste… · Ctrl K");
            assert!(search.right() <= width - 19.0, "{width}: {search:?}");
            assert!(
                tabs.iter().all(|t| !t.intersects(search)),
                "{width}: {search:?}"
            );
            if width >= 1280.0 {
                assert!(
                    (search.center().y - tabs[0].center().y).abs() < 4.0,
                    "{search:?}"
                );
                // O nó é o campo de texto, dentro da moldura de 8 px.
                assert!(search.right() > width - 50.0, "{search:?}");
            }
            // O ícone (ladrilho verde-água) à esquerda da primeira aba, na mesma linha.
            let icon = rectangles(&out)
                .find(|r| r.fill == egui::Color32::from_rgb(0x2b, 0xb3, 0xa3))
                .expect("sem o ícone")
                .rect;
            assert_eq!(icon.size(), egui::Vec2::splat(widgets_shell::ICON));
            assert!(icon.right() <= tabs[0].left());
            assert!((icon.center().y - tabs[0].center().y).abs() < 1.0);
            // Alteração pendente: a aba avisa no nome e com um ponto.
            w.app.config.motion_speed = 0.5;
            let out = w.frame(vec![]);
            assert!(
                nodes(&out, "Temas, alterações não salvas").any(|n| n.role() == egui::Role::Tab)
            );
            let general = w.tab("Temas, alterações não salvas");
            let out = w.frame(vec![]);
            assert!(out.shapes.iter().any(|s| matches!(
                &s.shape,
                egui::Shape::Circle(c) if general.contains(c.center)
            )));
        }
    }

    #[test]
    fn page_header_title_and_sentence() {
        for (section, title) in [
            (Section::Themes, "Temas"),
            (Section::Phrases, "Frases"),
            (Section::General, "Geral"),
            (Section::Studio, "Estúdio"),
            (Section::Welcome, "Está tudo pronto para usar."),
        ] {
            let mut w = Window::open("header", "anotado", section, 1280.0);
            // O diagnóstico dos primeiros passos chega de outra thread.
            let mut out = w.frame(vec![]);
            for _ in 0..200 {
                if texts(&out).any(|t| t.galley.text() == title) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
                out = w.frame(vec![]);
            }
            let p = window_style::current();
            let heading = text(&out, title, 26.0);
            assert!(weight(heading), "{title}");
            assert_eq!(ink(heading), p.text);
            let heading = heading.visual_bounding_rect();
            // Coluna de até 860 px, centrada na janela inteira: não há barra lateral. Temas,
            // com a prévia ao lado dos ajustes, usa a largura toda, como Menu.
            let left = if section == Section::Themes {
                24.0
            } else {
                (1280.0 - 860.0) / 2.0
            };
            assert!((heading.left() - left).abs() < 3.0, "{title}: {heading:?}");
            let sentence = texts(&out)
                .filter(|t| {
                    let rect = t.visual_bounding_rect();
                    (rect.left() - heading.left()).abs() < 3.0
                        && rect.top() > heading.bottom()
                        && rect.top() - heading.bottom() < 20.0
                })
                .find(|t| ink(t) == p.muted)
                .unwrap_or_else(|| panic!("{title}: sem a frase"))
                .visual_bounding_rect();
            assert!(
                out.shapes.iter().any(|s| matches!(
                    &s.shape,
                    egui::Shape::LineSegment { points, stroke }
                        if stroke.color == p.border
                            && points[0].y == points[1].y
                            && points[0].y > sentence.bottom()
                            && points[0].y - sentence.bottom() < 28.0
                )),
                "{title}: sem a linha divisória"
            );
        }
    }

    #[test]
    fn setting_rows_min_height_and_control_right() {
        for theme in ["anotado", "bege"] {
            for width in [900.0, 1280.0] {
                let mut w = Window::open("rows", theme, Section::General, width);
                let out = w.frame(vec![]);
                {
                    let (title, help) = (
                        "Mostrar prévia antes de substituir",
                        "Um cartão compara antes e depois; nada muda sem você confirmar.",
                    );
                    let row = bounds(&out, title);
                    assert!(row.height() >= 56.0, "{theme}/{width}: {row:?}");
                    assert!(row.right() <= width && row.width() <= 860.0);
                    let name = text(&out, title, 14.0).visual_bounding_rect();
                    let hint = text(&out, help, 12.0);
                    assert_eq!(ink(hint), window_style::current().muted);
                    let hint = hint.visual_bounding_rect();
                    assert!(row.contains_rect(name) && row.contains_rect(hint));
                    assert!(hint.top() >= name.bottom() - 1.0);
                    // O interruptor fica na ponta direita da linha.
                    assert!(
                        rectangles(&out).any(|r| r.rect.size() == egui::vec2(38.0, 22.0)
                            && row.contains_rect(r.rect)
                            && row.right() - r.rect.right() <= 16.0
                            && r.rect.left() > name.right().max(hint.right()))
                    );
                }
                let before = w.app.config.text_ai.preview;
                let row = bounds(&out, "Mostrar prévia antes de substituir");
                w.frame(vec![egui::Event::PointerMoved(row.center())]);
                let hovered = w.frame(vec![]);
                let overlay = window_style::row_overlay(&window_style::current());
                assert!(rectangles(&hovered).any(|r| r.fill == overlay
                    && r.rect == row
                    && r.corner_radius == egui::CornerRadius::same(10)));
                w.click(row.center());
                assert_ne!(w.app.config.text_ai.preview, before);
                // Seções em 15 px, peso 600, sem caixa em volta.
                let out = w.frame(vec![]);
                for title in ["Texto com IA", "Cópia de segurança"] {
                    let shape = text(&out, title, 15.0);
                    assert!(weight(shape), "{title}");
                    let at = shape.visual_bounding_rect().center();
                    assert!(
                        !rectangles(&out).any(|r| r.stroke.width > 0.0
                            && r.rect.left() > 232.0
                            && r.rect.contains(at)),
                        "{title} dentro de uma caixa"
                    );
                }
            }
        }
    }

    #[test]
    fn footer_states_text() {
        let mut w = Window::open("footer", "anotado", Section::General, 1280.0);
        let out = w.frame(vec![]);
        text(&out, "Tudo salvo", 13.0);
        let save = bounds(&out, "Salvar");
        let discard = bounds(&out, "Descartar");
        assert!(discard.right() < save.left());
        assert!((save.bottom() - (1200.0 - 64.0 / 2.0) - save.height() / 2.0).abs() < 1.0);
        let p = window_style::current();
        assert!(out.shapes.iter().any(|s| matches!(
            &s.shape,
            egui::Shape::LineSegment { points, stroke }
                if stroke.color == p.border && (points[0].y - (1200.0 - 63.5)).abs() < 1.0
        )));
        w.app.config.motion_speed = 0.5;
        let out = w.frame(vec![]);
        text(&out, "1 mudança não salva", 13.0);
        w.app.config.motion_loop = !w.app.config.motion_loop;
        let out = w.frame(vec![]);
        text(&out, "2 mudanças não salvas", 13.0);
        let out = w.click(bounds(&out, "Salvar").center());
        text(&out, "Salvo.", 13.0);
        assert!(!w.app.has_pending());
        // "Descartar" ainda pergunta antes.
        w.app.config.motion_speed = 0.75;
        let out = w.frame(vec![]);
        w.click(bounds(&out, "Descartar").center());
        // O primeiro quadro do diálogo só mede o tamanho dele.
        let out = w.frame(vec![]);
        w.click(bounds(&out, "Descartar alterações").center());
        let out = w.frame(vec![]);
        text(&out, "Tudo salvo", 13.0);
    }

    #[test]
    fn setting_groups_sit_in_white_cards_with_hard_shadow() {
        for width in [900.0, 1280.0] {
            let mut w = Window::open("groups", "anotado", Section::General, width);
            let out = w.frame(vec![]);
            let p = window_style::current();
            let shadow = p.shadow.unwrap();
            let offset = egui::vec2(f32::from(shadow.offset[0]), f32::from(shadow.offset[1]));
            {
                let (title, row) = ("Texto com IA", "Mostrar prévia antes de substituir");
                let title_rect = text(&out, title, 15.0).visual_bounding_rect();
                let row_rect = text(&out, row, 14.0).visual_bounding_rect();
                let card = rectangles(&out)
                    .filter(|r| {
                        r.fill == p.surface
                            && r.stroke == Stroke::new(p.border_width, p.border)
                            && r.rect.contains_rect(row_rect)
                    })
                    .map(|r| r.rect)
                    .min_by(|a, b| a.area().total_cmp(&b.area()))
                    .unwrap_or_else(|| panic!("{width}: {row} fora de um cartão"));
                // O título fica fora, logo acima do cartão.
                assert!(title_rect.bottom() <= card.top(), "{width}: {title}");
                assert!(card.right() + offset.x <= width, "{width}: sombra cortada");
                assert!(
                    rectangles(&out)
                        .any(|r| r.fill == shadow.color && r.rect == card.translate(offset)),
                    "{width}: {title} sem a sombra dura de 5 px"
                );
            }
        }
    }

    #[test]
    fn no_page_paints_amber_text_or_amber_lines() {
        let amber = window_style::ADESIVO.accent;
        for section in Section::ALL {
            let mut w = Window::open("amber", "anotado", section, 1280.0);
            // Busca aberta também: resultados, foco e seleção passam pelo mesmo crivo.
            let out = w.frame(vec![]);
            for t in texts(&out) {
                assert_ne!(
                    ink(t),
                    amber,
                    "{section:?}: texto {:?} em âmbar",
                    t.galley.text()
                );
            }
            for r in rectangles(&out) {
                assert!(
                    r.stroke.width == 0.0 || r.stroke.color != amber,
                    "{section:?}: traço âmbar em {:?}",
                    r.rect
                );
            }
            for s in &out.shapes {
                if let egui::Shape::LineSegment { stroke, .. } = &s.shape {
                    assert_ne!(stroke.color, amber, "{section:?}: linha âmbar");
                }
            }
        }
    }

    #[test]
    fn general_page_has_no_window_theme_choice() {
        let mut w = Window::open("choose", "comando", Section::General, 1280.0);
        assert_eq!(window_style::current(), window_style::ADESIVO);
        let out = w.frame(vec![]);
        for gone in [
            "Tema desta janela",
            "Visual desta janela",
            "Seguir o menu",
            "Anotado",
        ] {
            assert!(ui_test::node(&out, gone).is_none(), "{gone}");
        }
        assert!(search("janela").is_empty());
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let lum = |c: Color32| {
            let c = egui::Rgba::from(c);
            0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b()
        };
        let (a, b) = (lum(a), lum(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn dark_scheme_paints_every_page_without_light_ink() {
        // Com o sistema escuro, todas as abas usam a Adesivo escura: painel azul-noite e
        // nenhum texto com o azul-noite ou o cinza da clara (que sumiriam no fundo escuro).
        let mut w = Window::open("dark", "anotado", Section::Themes, 1280.0);
        w.app.scheme.force(Some(true));
        let light = window_style::ADESIVO;
        for section in Section::ALL {
            w.app.section = section;
            w.frame(vec![]);
            let out = w.frame(vec![]);
            let p = window_style::current();
            assert_eq!(p, window_style::ADESIVO_ESCURO, "{section:?}");
            assert!(
                rectangles(&out).any(|r| r.fill == p.panel && r.rect.width() >= 1000.0),
                "{section:?}: painel"
            );
            let mut seen = 0;
            for shape in texts(&out) {
                let color = ink(shape);
                if shape.galley.text().trim().is_empty() {
                    continue;
                }
                seen += 1;
                assert!(
                    color != light.text && color != light.muted,
                    "{section:?}: {:?} com a tinta da clara",
                    shape.galley.text()
                );
            }
            assert!(seen > 5, "{section:?}: {seen} textos");
            // O título da página (a de Primeiros passos tem outro título).
            if section != Section::Welcome {
                let heading = ink(text(&out, section.label(), 26.0));
                assert!(contrast(heading, p.panel) >= 4.5, "{section:?}");
            }
        }
        // Voltando ao claro, a paleta troca no quadro seguinte.
        w.app.scheme.force(Some(false));
        w.frame(vec![]);
        assert_eq!(window_style::current(), light);
    }

    #[test]
    fn test_on_screen_sends_the_global_preferences_being_edited() {
        // "Todos os temas" em "Só pílulas", sem salvar: o clique em "Testar na tela" leva as
        // preferências em edição junto com o tema, para o daemon testar o que a prévia mostra.
        let mut w = Window::open("testar", "anotado", Section::Themes, 1280.0);
        w.app.config.menu_backdrop = toolbox_core::theme::BackdropMode::Pilulas;
        w.app.config.respect_reduced_motion = false;
        w.app.config.motion_speed = 0.5;
        let out = w.frame(vec![]);
        TESTED.with(|t| t.borrow_mut().clear());
        w.click(bounds(&out, "Testar na tela").center());
        let sent = TESTED.with(|t| t.borrow().clone());
        assert_eq!(sent.len(), 1, "um pedido ao daemon");
        let (theme, prefs) = toolbox_core::config::split_test_theme(&sent[0]).unwrap();
        assert_eq!(prefs, Some(w.app.config.motion_preferences()));
        assert!(theme.contains("toolbox"), "{theme}");
    }

    #[test]
    fn adesivo_contrast_in_shell() {
        let mut w = Window::open("contrast", "bege", Section::General, 1280.0);
        w.app.config.text_ai.preview = true;
        // O interruptor desliza ao ligar; os quadros seguintes mostram o estado final.
        let mut out = w.frame(vec![]);
        for _ in 0..30 {
            out = w.frame(vec![]);
        }
        let p = window_style::current();
        // O topo, o conteúdo e o rodapé usam o creme do painel.
        assert!(
            rectangles(&out)
                .filter(|r| r.fill == p.panel && r.rect.width() >= 1000.0)
                .count()
                >= 2
        );
        for (words, size, fill) in [
            ("Geral", 14.0, p.accent),
            ("Temas", 14.0, p.panel),
            ("Geral", 26.0, p.panel),
            ("Texto com IA", 15.0, p.panel),
            ("Mostrar prévia antes de substituir", 14.0, p.panel),
            (
                "Um cartão compara antes e depois; nada muda sem você confirmar.",
                12.0,
                p.panel,
            ),
            ("1 mudança não salva", 13.0, p.panel),
        ] {
            let color = ink(text(&out, words, size));
            assert!(
                contrast(color, fill) >= 4.5,
                "{words}: {}",
                contrast(color, fill)
            );
        }
        // Interruptor ligado em verde-água, com a borda azul-noite.
        assert!(w.app.config.text_ai.preview);
        let switches: Vec<_> = rectangles(&out)
            .filter(|r| r.rect.size() == egui::vec2(38.0, 22.0))
            .map(|r| (r.fill, r.stroke.color))
            .collect();
        assert!(
            switches
                .iter()
                .any(|(fill, stroke)| *fill == p.accent_2 && *stroke == p.border),
            "{switches:?} {:?} {:?}",
            p.accent_2,
            p.border
        );
    }
}

/// Conferência visual ao vivo, só num KWin isolado: abre a janela real numa página e numa
/// largura, captura o quadro pelo próprio egui e fecha. Um processo por captura (o laço de
/// eventos só abre uma vez). Exemplo, dentro de um `kwin_wayland --virtual` com barramento,
/// HOME e XDG próprios:
///
/// ```text
/// TOOLBOX_ISOLATED_KWIN=1 TOOLBOX_SHOT_CONFIG=/tmp/x/config.toml TOOLBOX_SHOT_SECTION=menu \
///   TOOLBOX_SHOT_WIDTH=900 TOOLBOX_SHOT_OUT=/tmp/x/menu-900.rgba \
///   cargo test -p toolbox-settings --lib live_shot -- --ignored --exact live_tests::live_shot
/// ```
///
/// `TOOLBOX_SHOT_HEIGHT` troca a altura, `TOOLBOX_SHOT_SEARCH` abre a busca com esse texto e
/// `TOOLBOX_WINDOW_SCHEME=escuro` (ou `claro`) impõe o esquema da janela e
/// `TOOLBOX_SHOT_ANCHOR` vai à âncora da busca na página (ex.: `padrao` em Temas).
/// A saída é RGBA cru, precedida de largura e altura em `u32` little-endian.
#[cfg(test)]
mod live_tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Shot {
        app: Settings,
        frames: u32,
        out: PathBuf,
        done: Arc<AtomicBool>,
    }

    impl eframe::App for Shot {
        fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
            eframe::App::ui(&mut self.app, ui, frame);
            self.frames += 1;
            if self.done.load(Ordering::SeqCst) {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            } else if self.frames == 30 {
                let (out, done) = (self.out.clone(), self.done.clone());
                let callback = egui::ScreenshotCallback::new(move |image| {
                    let [w, h] = image.resolution();
                    let mut bytes = Vec::with_capacity(8 + w * h * 4);
                    bytes.extend_from_slice(&(w as u32).to_le_bytes());
                    bytes.extend_from_slice(&(h as u32).to_le_bytes());
                    for pixel in image.pixels() {
                        bytes.extend_from_slice(&pixel.to_array());
                    }
                    std::fs::write(&out, bytes).unwrap();
                    done.store(true, Ordering::SeqCst);
                });
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Screenshot(callback));
            }
            ui.ctx().request_repaint();
        }
    }

    #[test]
    #[ignore = "só no KWin isolado: abre uma janela de verdade"]
    fn live_shot() {
        assert!(
            std::env::var_os("TOOLBOX_ISOLATED_KWIN").is_some(),
            "live_shot só roda no KWin isolado (TOOLBOX_ISOLATED_KWIN=1)"
        );
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("falta {name}"));
        let mut app = test_settings(PathBuf::from(var("TOOLBOX_SHOT_CONFIG"))).unwrap();
        let section = var("TOOLBOX_SHOT_SECTION");
        app.section =
            Section::from_arg(&section).unwrap_or_else(|| panic!("página desconhecida: {section}"));
        match std::env::var("TOOLBOX_WINDOW_SCHEME").as_deref() {
            Ok("escuro") => app.scheme.force(Some(true)),
            Ok("claro") => app.scheme.force(Some(false)),
            Ok(other) => panic!("esquema desconhecido: {other}"),
            Err(_) => {}
        }
        if let Ok(anchor) = std::env::var("TOOLBOX_SHOT_ANCHOR")
            && !anchor.is_empty()
        {
            app.navigate_to(app.section, &anchor);
        }
        // Diagnóstico falso (opcional, de um JSON) e executor que nunca roda nada: a captura
        // não executa o `toolboxd` nem o `pkexec`.
        let doctor_json = std::env::var("TOOLBOX_SHOT_DOCTOR")
            .map(|p| std::fs::read_to_string(p).unwrap())
            .unwrap_or_else(|_| "[]".into());
        app.welcome_page = welcome_page::WelcomePage::with(
            std::sync::Arc::new(move || welcome_page::parse(&doctor_json)),
            std::sync::Arc::new(|_, _| Err("captura: nada roda".into())),
            None,
        );
        app.welcome_page
            .shot_options(std::env::var("TOOLBOX_SHOT_WELCOME").as_deref() == Ok("confirmar"));
        app.kde_factor = Some(Some(0.0));
        let width: f32 = var("TOOLBOX_SHOT_WIDTH").parse().unwrap();
        let height = std::env::var("TOOLBOX_SHOT_HEIGHT")
            .ok()
            .and_then(|h| h.parse().ok())
            .unwrap_or(if width < 1000.0 { 700.0 } else { 820.0 });
        // Opcional: a paleta escura (a da janela antiga, enquanto a Adesivo escura não chega).
        if std::env::var("TOOLBOX_SHOT_SCHEME").as_deref() == Ok("escuro") {
            SHOT_PALETTE.with(|p| p.set(Some(window_style::TOOLBOX)));
        }
        // Opcional (página Menu): a aba Controle e um item escolhido no anel.
        if std::env::var("TOOLBOX_SHOT_DEVICE").as_deref() == Ok("controle") {
            app.menu_page.show_device(menu_model::Device::Pad);
        }
        if let Some(index) = std::env::var("TOOLBOX_SHOT_SELECT")
            .ok()
            .and_then(|i| i.parse().ok())
        {
            app.menu_page.select_for_tests(index);
        }
        // Opcional: a busca já digitada e com a lista aberta.
        if let Ok(query) = std::env::var("TOOLBOX_SHOT_SEARCH") {
            app.search = query;
            app.search_open = true;
        }
        let out = PathBuf::from(var("TOOLBOX_SHOT_OUT"));
        eframe::run_native(
            "toolbox-settings-shot",
            eframe::NativeOptions {
                event_loop_builder: Some(Box::new(|builder| {
                    builder.with_wayland().with_any_thread(true);
                })),
                viewport: egui::ViewportBuilder::default()
                    .with_title("ToolBox — Configurações")
                    .with_app_id("toolbox-settings-shot")
                    .with_inner_size([width, height]),
                ..Default::default()
            },
            Box::new(move |cc| {
                cc.egui_ctx.set_fonts(window_fonts());
                Ok(Box::new(Shot {
                    app,
                    frames: 0,
                    out,
                    done: Arc::new(AtomicBool::new(false)),
                }))
            }),
        )
        .unwrap();
    }
}
