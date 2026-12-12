//! Onde fica e como se lê o `config.toml`.

use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

#[cfg(test)]
use toolbox_core::theme::ThemeOrigin;
use toolbox_core::{Config, ConfigError, Theme, ThemeCatalog, ThemeError};

/// `$XDG_CONFIG_HOME/toolbox/config.toml`, ou `$HOME/.config/toolbox/config.toml`.
pub fn config_path() -> Option<PathBuf> {
    resolve(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

fn resolve(xdg: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    // A especificação XDG manda ignorar valores relativos.
    let base = xdg
        .filter(|p| p.is_absolute())
        .or_else(|| home.filter(|h| h.is_absolute()).map(|h| h.join(".config")))?;
    Some(base.join("toolbox").join("config.toml"))
}

#[derive(Debug)]
pub enum LoadError {
    Io(PathBuf, io::Error),
    Config(PathBuf, ConfigError),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Io(p, e) => write!(f, "{}: {e}", p.display()),
            LoadError::Config(p, e) => write!(f, "{}: {e}", p.display()),
        }
    }
}

impl LoadError {
    /// Resumo de uma linha para a bandeja: o erro do TOML vem em várias linhas, com o trecho do
    /// arquivo; aqui fica só a primeira (linha e coluna) e no máximo [`SUMMARY_MAX`] caracteres.
    pub fn summary(&self) -> String {
        let text = match self {
            LoadError::Io(_, e) => format!("não foi possível ler: {:?}", e.kind()),
            LoadError::Config(_, e) => e.to_string(),
        };
        let first = text.lines().next().unwrap_or_default().trim();
        match first.char_indices().nth(SUMMARY_MAX) {
            Some((cut, _)) => format!("{}…", &first[..cut]),
            None => first.to_owned(),
        }
    }
}

/// Tamanho máximo de [`LoadError::summary`], em caracteres.
pub const SUMMARY_MAX: usize = 160;

/// Modelo comentado gravado por `toolboxd init-config`; equivale a [`Config::default()`].
pub const DEFAULT_CONFIG: &str = include_str!("default_config.toml");

/// Resultado de [`init_config`].
#[derive(Debug, PartialEq, Eq)]
pub enum Init {
    Created,
    AlreadyExists,
}

/// Grava o modelo comentado em `path`, criando a pasta. Nunca sobrescreve: a criação é
/// exclusiva (`O_EXCL`), então nem uma corrida com outro processo apaga um arquivo existente.
pub fn init_config(path: &Path) -> io::Result<Init> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(Init::AlreadyExists),
        Err(e) => return Err(e),
    };
    file.write_all(DEFAULT_CONFIG.as_bytes())?;
    file.sync_all()?;
    Ok(Init::Created)
}

/// Lê a configuração. Arquivo ausente = [`Config::default()`].
pub fn load(path: &Path) -> Result<Config, LoadError> {
    match std::fs::read_to_string(path) {
        Ok(s) => Config::from_toml_str(&s).map_err(|e| LoadError::Config(path.into(), e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(LoadError::Io(path.into(), e)),
    }
}

/// Limite de temas do usuário lidos por recarga.
pub const MAX_USER_THEMES: usize = 64;
/// Tamanho máximo de um arquivo de tema; um tema completo tem poucos KiB.
pub const MAX_THEME_BYTES: u64 = 64 * 1024;

/// Pasta dos temas do usuário: `themes/` ao lado do `config.toml`.
pub fn themes_dir(config_path: &Path) -> Option<PathBuf> {
    config_path.parent().map(|dir| dir.join("themes"))
}

/// Problema num arquivo de tema; nunca carrega o conteúdo do arquivo.
#[derive(Debug)]
pub enum ThemeLoadError {
    Io(PathBuf, io::Error),
    TooBig(PathBuf),
    TooMany(usize),
    Theme(ThemeError),
    /// O tema vale, mas parte do arquivo foi ignorada ([`Theme::warnings`]).
    Ignored(String),
    /// Tema citado numa gaveta, num botão ou numa janela que não está no catálogo. Ali vale o
    /// tema de cima (gaveta acima, botão ou geral), como na falta do campo.
    UnknownReference {
        field: String,
        name: String,
    },
}

impl std::fmt::Display for ThemeLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThemeLoadError::Io(p, e) => write!(f, "{}: {e}", p.display()),
            ThemeLoadError::TooBig(p) => {
                write!(f, "{}: maior que {MAX_THEME_BYTES} bytes", p.display())
            }
            ThemeLoadError::TooMany(n) => {
                write!(
                    f,
                    "{n} temas na pasta; lidos só os {MAX_USER_THEMES} primeiros"
                )
            }
            ThemeLoadError::Theme(e) => e.fmt(f),
            ThemeLoadError::Ignored(warning) => f.write_str(warning),
            ThemeLoadError::UnknownReference { field, name } => {
                write!(f, "{field}: tema `{name}` não existe")
            }
        }
    }
}

/// Lê `dir/*.toml` (em ordem alfabética, até [`MAX_USER_THEMES`]) para o catálogo. Pasta
/// ausente = nenhum tema do usuário; arquivo ruim vira erro sem impedir os outros.
pub fn load_user_themes(dir: &Path, catalog: &mut ThemeCatalog) -> Vec<ThemeLoadError> {
    let mut errors = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return errors,
        Err(e) => {
            errors.push(ThemeLoadError::Io(dir.into(), e));
            return errors;
        }
    };
    // Guarda só os primeiros nomes em ordem, mesmo numa pasta muito grande.
    let mut paths = std::collections::BTreeSet::new();
    let mut count = 0;
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                errors.push(ThemeLoadError::Io(dir.into(), e));
                break;
            }
        };
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "toml") {
            count += 1;
            paths.insert(path);
            if paths.len() > MAX_USER_THEMES {
                paths.pop_last();
            }
        }
    }
    if count > MAX_USER_THEMES {
        errors.push(ThemeLoadError::TooMany(count));
    }
    let mut files = Vec::new();
    for path in paths {
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        match read_theme_source(&path) {
            Ok(source) => files.push((name.to_owned(), source)),
            Err(e) => errors.push(e),
        }
    }
    let theme_errors = catalog.add_user_files(files.iter().map(|(n, s)| (n.as_str(), s.as_str())));
    errors.extend(theme_errors.into_iter().map(ThemeLoadError::Theme));
    errors
}

/// Abre sem seguir links e sem bloquear em FIFOs, confere o descritor e limita a leitura
/// efetiva: o arquivo pode crescer depois de consultar seus metadados.
fn read_theme_source(path: &Path) -> Result<String, ThemeLoadError> {
    let read = || -> io::Result<Option<String>> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "tema não é arquivo regular",
            ));
        }
        if metadata.len() > MAX_THEME_BYTES {
            return Ok(None);
        }
        let mut source = String::new();
        file.take(MAX_THEME_BYTES + 1).read_to_string(&mut source)?;
        Ok((source.len() as u64 <= MAX_THEME_BYTES).then_some(source))
    };
    match read() {
        Ok(Some(source)) => Ok(source),
        Ok(None) => Err(ThemeLoadError::TooBig(path.into())),
        Err(e) => Err(ThemeLoadError::Io(path.into(), e)),
    }
}

/// Tema em vigor para `config`: os prontos (o padrão e os 10 embutidos) mais os do usuário;
/// tema ausente ou inválido cai no padrão, e o motivo volta junto dos erros dos arquivos.
///
/// Aqui também se confere se existem os temas citados por gavetas, botões, histórico e janela
/// de configurações ([`Config::referenced_themes`]): o `config.toml` só valida o formato do
/// nome, porque os temas do usuário ficam fora dele.
///
/// Junto vêm os temas que o menu pode usar além do geral: os dos botões (`buttons.*.theme`) e
/// os das gavetas, do menu global e dos perfis, sem repetir e sem o geral. Os que não existem
/// ficam de fora (com o erro na lista) e o menu cai no geral.
///
/// Por último, a preferência do histórico (`clipboard.theme`), se houver e existir
/// ([`crate::window_theme::WindowThemes`]).
pub fn load_themes(
    config_path: &Path,
    config: &Config,
) -> (Theme, Vec<Theme>, Option<Theme>, Vec<ThemeLoadError>) {
    let mut catalog: ThemeCatalog = toolbox_radial::builtin_catalog();
    let mut errors = match themes_dir(config_path) {
        Some(dir) => load_user_themes(&dir, &mut catalog),
        None => Vec::new(),
    };
    let (theme, error) = catalog.resolve_or_default(&config.theme);
    errors.extend(error.map(ThemeLoadError::Theme));
    errors.extend(theme.warnings.iter().cloned().map(ThemeLoadError::Ignored));
    errors.extend(unknown_references(&catalog, config));
    let mut names: Vec<&str> = Vec::new();
    for (field, name) in config.referenced_themes() {
        let menu = field.starts_with("buttons.")
            || field.starts_with("menu")
            || (field.starts_with("profiles[") && field.contains("].menu"));
        if menu && name != theme.name && !names.contains(&name) {
            names.push(name);
        }
    }
    let others = names
        .into_iter()
        .filter_map(|name| catalog.resolve(name).ok())
        .collect();
    // Preferência do histórico; inexistente, fica de fora (o erro já está na lista).
    let clipboard = Some(config.clipboard.theme.as_str())
        .filter(|name| !name.is_empty())
        .and_then(|name| catalog.resolve(name).ok());
    (theme, others, clipboard, errors)
}

/// Temas citados fora do `theme` geral (que [`ThemeCatalog::resolve_or_default`] já confere)
/// e que não estão no catálogo.
fn unknown_references(catalog: &ThemeCatalog, config: &Config) -> Vec<ThemeLoadError> {
    config
        .referenced_themes()
        .into_iter()
        .skip(1) // O primeiro é o `theme` geral.
        .filter(|(_, name)| !catalog.contains(name))
        .map(|(field, name)| ThemeLoadError::UnknownReference {
            field,
            name: name.to_owned(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Só o tema geral e os erros.
    fn load_theme(config_path: &Path, config: &Config) -> (Theme, Vec<ThemeLoadError>) {
        let (theme, _, _, errors) = load_themes(config_path, config);
        (theme, errors)
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("toolboxd-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn menu_themes_are_the_buttons_and_drawers_without_repeats() {
        let d = scratch("menu-themes");
        let cfg = d.join("config.toml");
        let src = r#"
            theme = "jellykit"
            [buttons]
            back = { type = "radial_menu", theme = "memphis" }
            [clipboard]
            theme = "bege"
            [[menu.items]]
            label = "Neon"
            theme = "cyberpunk"
            [[menu.items.items]]
            label = "Mais"
            theme = "jellykit"
            [[menu.items.items.items]]
            label = "Copiar"
            action = { type = "keys", combo = "ctrl+c" }
            [[menu.items.items]]
            label = "Outra"
            theme = "memphis"
            [[menu.items.items.items]]
            label = "Colar"
            action = { type = "keys", combo = "ctrl+v" }
            [[menu.items.items]]
            label = "Sumiu"
            theme = "nao-existe"
            [[menu.items.items.items]]
            label = "Recortar"
            action = { type = "keys", combo = "ctrl+x" }
        "#;
        let c = Config::from_toml_str(src).expect("válido");
        let (theme, others, clipboard, errors) = load_themes(&cfg, &c);
        assert_eq!(theme.name, "jellykit");
        // O do histórico vem à parte, fora dos temas do menu.
        assert_eq!(clipboard.map(|t| t.name), Some("bege".to_owned()));
        let names: Vec<&str> = others.iter().map(|t| t.name.as_str()).collect();
        // O do histórico e o da janela de configurações não são do menu; o inexistente fica
        // de fora (com erro).
        assert_eq!(names, ["memphis", "cyberpunk"]);
        assert!(errors.iter().any(
            |e| matches!(e, ThemeLoadError::UnknownReference { name, .. } if name == "nao-existe")
        ));
    }

    /// `clipboard.theme` (o "Tema da janela do histórico" das Configurações) chega resolvido
    /// ao daemon; vazio, não há preferência.
    #[test]
    fn clipboard_theme_is_resolved_for_the_history_window() {
        let d = scratch("clipboard-theme");
        let cfg = d.join("config.toml");
        let c = Config::from_toml_str("theme = \"jellykit\"\n[clipboard]\ntheme = \"memphis\"\n")
            .expect("válido");
        let (theme, others, clipboard, _) = load_themes(&cfg, &c);
        assert_eq!(theme.name, "jellykit");
        assert!(others.is_empty());
        assert_eq!(clipboard.map(|t| t.name), Some("memphis".to_owned()));
        let c = Config::from_toml_str("theme = \"jellykit\"\n").expect("válido");
        assert_eq!(load_themes(&cfg, &c).2, None);
        // Um tema que não existe: sem preferência (o erro vai na lista).
        let c = Config::from_toml_str("[clipboard]\ntheme = \"nao-existe\"\n").expect("válido");
        let (_, _, clipboard, errors) = load_themes(&cfg, &c);
        assert_eq!(clipboard, None);
        assert!(errors.iter().any(
            |e| matches!(e, ThemeLoadError::UnknownReference { name, .. } if name == "nao-existe")
        ));
    }

    #[test]
    fn xdg_wins_relative_is_ignored_home_fallback() {
        let p = |s: &str| Some(PathBuf::from(s));
        assert_eq!(
            resolve(p("/x/cfg"), p("/home/u")),
            p("/x/cfg/toolbox/config.toml")
        );
        assert_eq!(
            resolve(p("rel/cfg"), p("/home/u")),
            p("/home/u/.config/toolbox/config.toml")
        );
        assert_eq!(
            resolve(None, p("/home/u")),
            p("/home/u/.config/toolbox/config.toml")
        );
        assert_eq!(resolve(None, None), None);
    }

    #[test]
    fn missing_file_is_default_invalid_is_error() {
        let d = scratch("load");
        let f = d.join("config.toml");
        assert_eq!(load(&f).unwrap(), Config::default());
        std::fs::write(&f, "[input]\nlong_press_ms = 400\n").unwrap();
        assert_eq!(load(&f).unwrap().input.long_press_ms, 400);
        std::fs::write(&f, "[input]\nlong_press_ms = 5\n").unwrap();
        assert!(matches!(load(&f), Err(LoadError::Config(..))));
        std::fs::write(&f, "isto não é toml = = =").unwrap();
        assert!(matches!(load(&f), Err(LoadError::Config(..))));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn summary_is_one_short_line_without_file_content() {
        let d = scratch("summary");
        let f = d.join("config.toml");
        std::fs::write(&f, "[input]\nlong_press_ms = \"segredo-do-arquivo\"\n").unwrap();
        let e = load(&f).unwrap_err();
        let s = e.summary();
        assert!(!s.contains('\n'), "{s}");
        assert!(!s.contains("segredo-do-arquivo"), "{s}");
        assert!(s.contains("line 2") || s.contains("linha 2"), "{s}");
        let long = LoadError::Config(
            f.clone(),
            ConfigError::Invalid(vec!["y".repeat(SUMMARY_MAX * 2)]),
        );
        assert_eq!(long.summary().chars().count(), SUMMARY_MAX + 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn default_template_menu_has_the_phase3_tools() {
        let c = Config::from_toml_str(DEFAULT_CONFIG).expect("modelo válido");
        assert!(c.validate().is_ok());
        let top: Vec<&str> = c.menu.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(
            top,
            [
                "Ditado",
                "Editar",
                "Área de transferência",
                "Texto com IA",
                "Ferramentas de texto",
                "Imagens",
                "Apps"
            ]
        );
        // Copiar, Colar e Excluir ficam na gaveta "Editar" (a raiz aceita no máximo 8 itens).
        let edit: Vec<(&str, Option<&toolbox_core::Action>)> = c.menu.items[1]
            .items
            .iter()
            .map(|i| (i.label.as_str(), i.action.as_ref()))
            .collect();
        let keys = |combo: &str| toolbox_core::Action::Keys {
            combo: combo.into(),
        };
        assert_eq!(
            edit,
            [
                ("Copiar", Some(&keys("ctrl+c"))),
                ("Colar", Some(&keys("ctrl+v"))),
                ("Excluir", Some(&keys("delete"))),
            ]
        );
        assert_eq!(c.menu.items[1], Config::default().menu.items[1]);
        assert!(c.show_descriptions);
        // OCR remoto nunca vem ligado no modelo: só Tesseract local, sem consentimento.
        assert!(!DEFAULT_CONFIG.contains("cloud_consent = true }"));
    }

    #[test]
    fn default_template_parses_to_the_built_in_defaults() {
        let c = Config::from_toml_str(DEFAULT_CONFIG).expect("modelo válido");
        // Todo ditado passa pela IA: o modo padrão tem provedor (não é o `raw`).
        let default = c.dictation.default_mode;
        assert_eq!(default.id(), "natural");
        assert!(c.dictation.mode(default).and_then(|m| m.provider).is_some());
        assert_eq!(c.buttons.forward.dictation_mode(default), Some(default));
        // Só o menu e o ditado diferem: o modelo traz também a "Área de transferência" e
        // declara a assinatura ChatGPT (sem consentimento ativo: o aceite vem do login).
        assert_eq!(
            Config {
                menu: Config::default().menu,
                dictation: Config::default().dictation,
                ..c.clone()
            },
            Config::default()
        );
        let dictation_ids = |items: &[toolbox_core::MenuItem]| -> Vec<String> {
            items
                .iter()
                .flat_map(|i| std::iter::once(i).chain(&i.items))
                .filter_map(|i| match &i.action {
                    Some(toolbox_core::Action::Dictation { mode }) => Some(mode.id().to_owned()),
                    _ => None,
                })
                .collect()
        };
        // O submenu "Ditado" oferece só "Com IA" (o modo padrão) e "Sem IA" (`raw`).
        let choices = ["natural", "raw"];
        assert_eq!(dictation_ids(&c.menu.items), choices);
        assert_eq!(dictation_ids(&Config::default().menu.items), choices);
        assert_eq!(c.menu.items[0].items, Config::default().menu.items[0].items);
        for gone in ["\"post_process\"", "\n# kind = \"ollama\""] {
            assert!(!DEFAULT_CONFIG.contains(gone), "{gone} não é mais sugerido");
        }
    }

    #[test]
    fn dictation_section_uses_the_chatgpt_subscription_without_preset_consent() {
        use toolbox_core::dictation::ProviderKind;
        let c = Config::from_toml_str(DEFAULT_CONFIG).expect("modelo válido");
        let d = &c.dictation;
        assert_eq!(d.default_provider, "chatgpt");
        assert_eq!(d.default_mode.id(), "natural");
        let p = d.providers.get("chatgpt").expect("declarado no modelo");
        assert_eq!(p.kind, ProviderKind::Chatgpt);
        // O modelo não declara o consentimento pelo usuário: ele vem do `chatgpt login`.
        assert_eq!(
            p.consent, None,
            "consent = true não pode vir ativo no modelo"
        );
        assert!(DEFAULT_CONFIG.contains("\n# consent = true\n"));
        assert_eq!(d.providers.len(), 1, "Ollama não é padrão");
        // Todos os modos de IA apontam para a assinatura.
        let ids: Vec<_> = d.modes.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "natural",
                "clean",
                "profissional",
                "conciso",
                "programacao",
                "topicos",
                "prompt"
            ]
        );
        assert!(
            d.modes
                .iter()
                .all(|m| m.provider.as_deref() == Some("chatgpt"))
        );
        // Terminais e glossário ficam nos padrões (comentados no modelo).
        assert_eq!(d.terminal_apps, Config::default().dictation.terminal_apps);
        assert!(d.glossary.is_empty());
        // O comentário avisa para onde vai o texto ditado.
        assert!(DEFAULT_CONFIG.contains("vai para a OpenAI, pela sua conta ChatGPT"));
    }

    #[test]
    fn commented_clipboard_section_matches_the_defaults() {
        let section: String = DEFAULT_CONFIG
            .lines()
            .skip_while(|l| *l != "# [clipboard]")
            .take_while(|l| l.starts_with('#'))
            .map(|l| l.strip_prefix("# ").unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(section.starts_with("[clipboard]"), "{section}");
        let c = Config::from_toml_str(&section).expect("seção [clipboard] válida");
        assert_eq!(
            c.clipboard,
            toolbox_core::clip_history::ClipboardConfig::default()
        );
    }

    #[test]
    fn init_config_creates_dirs_and_never_overwrites() {
        let d = scratch("init");
        let p = d.join("toolbox").join("config.toml");
        assert_eq!(init_config(&p).unwrap(), Init::Created);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), DEFAULT_CONFIG);
        std::fs::write(&p, "# meu\n").unwrap();
        assert_eq!(init_config(&p).unwrap(), Init::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "# meu\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn theme_reader_rejects_links_and_nonregular_files() {
        let d = scratch("theme-reader");
        std::fs::create_dir_all(&d).unwrap();
        let target = d.join("target.toml");
        std::fs::write(&target, "title = \"Teste\"").unwrap();
        let link = d.join("link.toml");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(matches!(
            read_theme_source(&link),
            Err(ThemeLoadError::Io(_, _))
        ));
        assert!(matches!(
            read_theme_source(&d),
            Err(ThemeLoadError::Io(_, _))
        ));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn user_themes_load_from_the_folder_next_to_the_config() {
        let d = scratch("themes");
        let cfg = d.join("config.toml");
        let themes = d.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        std::fs::write(
            themes.join("rosa.toml"),
            "title = \"Rosa\"\n[palette]\naccent = \"#ff8fc7\"\n",
        )
        .unwrap();
        std::fs::write(themes.join("quebrado.toml"), "[item]\nsize = -1.0\n").unwrap();
        std::fs::write(themes.join("leia-me.txt"), "não é tema").unwrap();
        std::fs::write(
            themes.join("grande.toml"),
            "#".repeat(MAX_THEME_BYTES as usize + 1),
        )
        .unwrap();

        let c = Config::from_toml_str("theme = \"rosa\"\n").unwrap();
        let (theme, errors) = load_theme(&cfg, &c);
        assert_eq!(theme.name, "rosa");
        assert_eq!(theme.palette.accent.to_string(), "#ff8fc7");
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, ThemeLoadError::TooBig(_)))
        );
        assert!(
            errors
                .iter()
                .any(|e| e.to_string().contains("tema `quebrado`"))
        );

        // Tema inválido escolhido: cai no padrão, com o motivo.
        let c = Config::from_toml_str("theme = \"quebrado\"\n").unwrap();
        let (theme, errors) = load_theme(&cfg, &c);
        assert_eq!(theme.name, "toolbox");
        assert!(
            errors
                .iter()
                .any(|e| e.to_string() == "tema `quebrado` não existe")
        );

        // Tema pronto embutido, pelo nome; um arquivo do usuário com o mesmo nome é recusado.
        let c = Config::from_toml_str("theme = \"cyberpunk\"\n").unwrap();
        let (theme, _) = load_theme(&cfg, &c);
        assert_eq!(theme.name, "cyberpunk");
        assert_eq!(theme.title, "Cyberpunk");
        let mut catalog = toolbox_radial::builtin_catalog();
        assert_eq!(
            catalog
                .names()
                .filter(|(_, o)| *o == ThemeOrigin::Builtin)
                .count(),
            11
        );
        assert!(catalog.add_user("bauhaus", "").is_err());

        // Temas citados em gaveta, botão e janelas: o do usuário e os prontos valem; os que
        // não existem viram aviso com o campo.
        let c = Config::from_toml_str(
            r#"
            [buttons.back]
            type = "radial_menu"
            theme = "rosa"
            [buttons.forward]
            type = "dictation"
            theme = "sumiu"
            [clipboard]
            theme = "bauhaus"
            [settings]
            # Legado: o daemon não avisa por causa dele.
            window_theme = "fantasma"
            [[menu.items]]
            label = "Neon"
            theme = "quebrado"
            [[menu.items.items]]
            label = "Copiar"
            action = { type = "keys", combo = "ctrl+c" }
            "#,
        )
        .unwrap();
        let (theme, errors) = load_theme(&cfg, &c);
        assert_eq!(theme.name, "toolbox");
        let unknown: Vec<String> = errors
            .iter()
            .filter(|e| matches!(e, ThemeLoadError::UnknownReference { .. }))
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            unknown,
            [
                "buttons.forward.theme: tema `sumiu` não existe",
                "menu `Neon`: tema `quebrado` não existe",
            ]
        );

        // Sem a pasta: só o padrão, sem erro.
        let (theme, errors) = load_theme(&d.join("outro").join("config.toml"), &Config::default());
        assert_eq!(theme.name, "toolbox");
        assert!(errors.is_empty(), "{errors:?}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
