//! Persistência validada, sem registrar conteúdo da configuração.
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use toolbox_core::snippets::Snippet;
use toolbox_core::studio::StudioConfig;
use toolbox_core::{Config, Menu, ThemeCatalog};

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub fn config_path() -> io::Result<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
        .ok_or_else(|| invalid("Pasta de configuração indisponível"))?;
    Ok(base.join("toolbox/config.toml"))
}

pub fn read_config(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Ok(source) => Ok(source),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

pub fn catalog(dir: &Path) -> io::Result<(ThemeCatalog, usize)> {
    let mut catalog = ThemeCatalog::new();
    for (name, source) in toolbox_radial::BUILTIN_THEMES {
        catalog
            .add_builtin(name, source)
            .map_err(|_| invalid("Tema embutido inválido"))?;
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((catalog, 0)),
        Err(e) => return Err(e),
    };
    let mut paths = std::collections::BTreeSet::new();
    let mut rejected = 0;
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                rejected += 1;
                continue;
            }
        };
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "toml") {
            paths.insert(path);
            if paths.len() > 64 {
                paths.pop_last();
                rejected += 1;
            }
        }
    }
    let mut files = Vec::new();
    for path in paths {
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            rejected += 1;
            continue;
        };
        let read = || -> io::Result<String> {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&path)?;
            let metadata = file.metadata()?;
            if !metadata.is_file() || metadata.len() > 65536 {
                return Err(invalid("Tema inválido"));
            }
            let mut source = String::new();
            file.take(65537).read_to_string(&mut source)?;
            if source.len() > 65536 {
                return Err(invalid("Tema maior que 64 KiB"));
            }
            Ok(source)
        };
        match read() {
            Ok(source) => files.push((name.to_owned(), source)),
            Err(_) => rejected += 1,
        }
    }
    rejected += catalog
        .add_user_files(files.iter().map(|(n, s)| (n.as_str(), s.as_str())))
        .len();
    Ok((catalog, rejected))
}

/// Temas próprios cuja cadeia de herança passa pelo tema indicado.
#[allow(dead_code)] // A Task 10 usa a lista para explicar a recusa na interface.
pub fn theme_dependents(catalog: &ThemeCatalog, name: &str) -> Vec<String> {
    catalog
        .names()
        .filter_map(|(candidate, origin)| {
            if origin != toolbox_core::theme::ThemeOrigin::User || candidate == name {
                return None;
            }
            let mut seen = std::collections::BTreeSet::new();
            let mut current = candidate;
            while seen.insert(current) {
                let Some(base) = catalog.base_theme(current) else {
                    break;
                };
                if base == name {
                    return Some(candidate.to_owned());
                }
                current = base;
            }
            None
        })
        .collect()
}

/// Guarda um tema próprio em backup; nunca sobrescreve um backup já existente.
#[allow(dead_code)] // usado pelas Tasks 10 e 11
pub fn delete_user_theme(dir: &Path, name: &str) -> io::Result<PathBuf> {
    if !toolbox_core::theme::is_valid_theme_name(name)
        || name.contains(['/', '\\'])
        || name == "toolbox"
        || toolbox_radial::BUILTIN_THEMES
            .iter()
            .any(|(builtin, _)| *builtin == name)
    {
        return Err(invalid("Nome de tema próprio inválido"));
    }
    let (themes, rejected) = catalog(dir)?;
    if rejected != 0 {
        return Err(invalid(
            "Há temas inválidos; corrija-os antes de apagar uma possível base",
        ));
    }
    let dependents = theme_dependents(&themes, name);
    if !dependents.is_empty() {
        return Err(invalid(&format!(
            "{} herda deste tema; apague-o antes ou troque a base",
            dependents.join(", ")
        )));
    }
    move_to_backup(dir, name)
}

/// "Restaurar o original": o arquivo que altera um tema pronto vai para o backup. Quem herda
/// do tema continua valendo, agora sobre o original.
pub fn restore_builtin_theme(dir: &Path, name: &str) -> io::Result<PathBuf> {
    // `toolbox` e os embutidos; qualquer outro nome é tema do usuário.
    if !toolbox_radial::builtin_catalog().contains(name) {
        return Err(invalid("Só um tema pronto pode ser restaurado"));
    }
    move_to_backup(dir, name)
}

fn move_to_backup(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let source = dir.join(format!("{name}.toml"));
    if !fs::symlink_metadata(&source)?.file_type().is_file() {
        return Err(invalid("O tema precisa ser um arquivo regular"));
    }
    let backups = dir.join(".apagados");
    match fs::DirBuilder::new().mode(0o700).create(&backups) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(&backups)?;
            if !metadata.file_type().is_dir() {
                return Err(invalid("Pasta de backup inválida"));
            }
            if metadata.permissions().mode() & 0o077 != 0 {
                // /proc/self pertence ao usuário efetivo do processo no Linux.
                if metadata.uid() != fs::metadata("/proc/self")?.uid() {
                    return Err(invalid("A pasta de backup não pertence ao usuário"));
                }
                fs::set_permissions(&backups, fs::Permissions::from_mode(0o700))?;
            }
        }
        Err(e) => return Err(e),
    }
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| invalid("Relógio anterior à época Unix"))?
        .as_secs();
    let backup = backups.join(format!("{name}-{}.toml", deletion_stamp(seconds)));
    // Link + remoção no mesmo sistema de arquivos impede sobrescrever um backup.
    fs::hard_link(&source, &backup)?;
    remove_theme_and_cleanup(&source, &backup, |path| fs::remove_file(path))?;
    Ok(backup)
}

fn remove_theme_and_cleanup(
    source: &Path,
    backup: &Path,
    mut remove: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    if let Err(error) = remove(source) {
        if let Err(cleanup) = remove(backup) {
            tracing::warn!(error = %cleanup, "Falha ao limpar backup após erro de exclusão");
        }
        return Err(error);
    }
    Ok(())
}

/// Data UTC pelo calendário gregoriano, sem dependência de fuso nem código unsafe.
fn deletion_stamp(seconds: u64) -> String {
    let days = (seconds / 86400) as i64 + 719468;
    let era = days / 146097;
    let day = days - era * 146097;
    let year_in_era = (day - day / 1460 + day / 36524 - day / 146096) / 365;
    let mut year = year_in_era + era * 400;
    let day_of_year = day - (365 * year_in_era + year_in_era / 4 - year_in_era / 100);
    let month_march = (5 * day_of_year + 2) / 153;
    let date = day_of_year - (153 * month_march + 2) / 5 + 1;
    let month = month_march + if month_march < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    let time = seconds % 86400;
    format!(
        "{year:04}{month:02}{date:02}-{:02}{:02}{:02}",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

thread_local! {
    /// Dentro de [`save_joint`], as validações dos passos intermediários ficam para o fim.
    static DEFER_VALIDATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Valida o texto, a não ser dentro de [`save_joint`] (que valida o resultado final).
fn validate_step(text: &str, message: &str) -> io::Result<()> {
    if DEFER_VALIDATION.with(std::cell::Cell::get) {
        return Ok(());
    }
    Config::from_toml_str(text)
        .map(|_| ())
        .map_err(|_| invalid(message))
}

/// Aplica vários passos (menu, limpeza de temas, preferências) ao mesmo documento e valida só o
/// resultado conjunto. Sem isso, uma troca que só é válida no conjunto (um botão sai do
/// Alt+Tab e vira atalho de item no mesmo "Salvar") seria recusada num passo intermediário.
pub fn save_joint(steps: impl FnOnce() -> io::Result<String>) -> io::Result<String> {
    DEFER_VALIDATION.with(|d| d.set(true));
    let result = steps();
    DEFER_VALIDATION.with(|d| d.set(false));
    let text = result?;
    Config::from_toml_str(&text).map_err(|_| {
        invalid("Configuração inválida; confira o menu, as preferências e o ditado")
    })?;
    Ok(text)
}

/// Troca somente o campo solicitado; o restante mantém seus comentários.
pub fn update_config(
    source: &str,
    theme: Option<&str>,
    menu: Option<&Menu>,
    show_descriptions: Option<bool>,
    preferences: Option<&Config>,
) -> io::Result<String> {
    if let Some(config) = preferences {
        return update_preferences(source, config);
    }
    let mut document = source
        .parse::<toml_edit::DocumentMut>()
        .map_err(|_| invalid("TOML inválido"))?;
    if let Some(theme) = theme {
        set_root_value(&mut document, "theme", toml_edit::value(theme));
    }
    if let Some(show) = show_descriptions {
        set_root_value(&mut document, "show_descriptions", toml_edit::value(show));
    }
    if let Some(menu) = menu {
        let text = toml::to_string(menu).map_err(|_| invalid("Menu inválido"))?;
        let parsed = text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|_| invalid("Menu inválido"))?;
        document.insert("menu", toml_edit::Item::Table(parsed.as_table().clone()));
    }
    let text = document.to_string();
    validate_step(
        &text,
        "Configuração inválida; confira o menu e os modos de ditado",
    )?;
    Ok(text)
}

/// Persiste somente as preferências globais, mantendo os demais campos e comentários.
pub fn update_preferences(source: &str, config: &Config) -> io::Result<String> {
    let text = update_config(
        source,
        Some(&config.theme),
        None,
        Some(config.show_descriptions),
        None,
    )?;
    let mut document = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|_| invalid("TOML inválido"))?;
    let serialized = toml::to_string(config).map_err(|_| invalid("Configuração inválida"))?;
    let values = serialized
        .parse::<toml_edit::DocumentMut>()
        .map_err(|_| invalid("TOML inválido"))?;
    for key in [
        "motion_intensity",
        "motion_loop",
        "respect_reduced_motion",
        "motion_speed",
        "menu_backdrop",
    ] {
        let value = values
            .get(key)
            .ok_or_else(|| invalid("Preferência ausente"))?;
        set_root_value(&mut document, key, value.clone());
    }
    for path in [
        &["buttons", "back", "theme"][..],
        &["buttons", "forward", "theme"],
        &["buttons", "back", "window_switcher"],
        &["buttons", "forward", "window_switcher"],
        &["clipboard", "theme"],
        &["settings", "window_theme"],
    ] {
        let mut target = document.as_item_mut();
        let mut value = values.as_item();
        for key in &path[..path.len() - 1] {
            let source = value
                .get(key)
                .ok_or_else(|| invalid("Tabela de preferência ausente"))?;
            if target.get(key).is_none() {
                let new = if *key == "back" || *key == "forward" {
                    source.clone()
                } else {
                    toml_edit::Item::Table(toml_edit::Table::new())
                };
                target
                    .as_table_like_mut()
                    .ok_or_else(|| invalid("Tabela de preferência inválida"))?
                    .insert(key, new);
            }
            target = target
                .get_mut(key)
                .ok_or_else(|| invalid("Tabela de preferência inválida"))?;
            value = source;
        }
        let key = path
            .last()
            .ok_or_else(|| invalid("Caminho de preferência vazio"))?;
        let table = target
            .as_table_like_mut()
            .ok_or_else(|| invalid("Tabela de preferência inválida"))?;
        if let Some(new) = value.get(key) {
            let decor = table
                .get(key)
                .and_then(toml_edit::Item::as_value)
                .map(|v| v.decor().clone());
            if let Some(existing) = table.get_mut(key) {
                *existing = new.clone();
            } else {
                table.insert(key, new.clone());
            }
            if let (Some(decor), Some(value)) = (
                decor,
                table.get_mut(key).and_then(toml_edit::Item::as_value_mut),
            ) {
                *value.decor_mut() = decor;
            }
        } else {
            table.remove(key);
        }
    }
    // Dentro de `save_joint` o texto do passo anterior pode estar válido só no conjunto.
    let on_disk = if DEFER_VALIDATION.with(std::cell::Cell::get) {
        toml::from_str::<Config>(source).map_err(|_| invalid("Configuração inválida"))?
    } else {
        Config::from_toml_str(source).map_err(|_| invalid("Configuração inválida"))?
    };
    if on_disk.buttons.back != config.buttons.back {
        set_button_role(&mut document, &values, "back")?;
    }
    if on_disk.buttons.forward != config.buttons.forward {
        set_button_role(&mut document, &values, "forward")?;
    }
    if on_disk.menus != config.menus {
        set_named_menus(&mut document, &on_disk.menus, &config.menus)?;
    }
    if on_disk.snippets != config.snippets {
        set_snippets(&mut document, &config.snippets);
    }
    if on_disk.input.long_press_ms != config.input.long_press_ms {
        let table = document
            .entry("input")
            .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()))
            .as_table_like_mut()
            .ok_or_else(|| invalid("Tabela de preferência inválida"))?;
        let mut new = toml_edit::Value::from(i64::from(config.input.long_press_ms));
        match table.get_mut("long_press_ms") {
            Some(item) => {
                if let Some(old) = item.as_value() {
                    *new.decor_mut() = old.decor().clone();
                }
                *item = toml_edit::Item::Value(new);
            }
            None => {
                table.insert("long_press_ms", toml_edit::Item::Value(new));
            }
        }
    }
    if on_disk.input.window_to_mouse_monitor != config.input.window_to_mouse_monitor {
        let table = document
            .entry("input")
            .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()))
            .as_table_like_mut()
            .ok_or_else(|| invalid("Tabela de preferência inválida"))?;
        let mut new = toml_edit::Value::from(config.input.window_to_mouse_monitor);
        match table.get_mut("window_to_mouse_monitor") {
            Some(item) => {
                if let Some(old) = item.as_value() {
                    *new.decor_mut() = old.decor().clone();
                }
                *item = toml_edit::Item::Value(new);
            }
            None => {
                table.insert("window_to_mouse_monitor", toml_edit::Item::Value(new));
            }
        }
    }
    if on_disk.gamepad != config.gamepad {
        let table = document
            .entry("gamepad")
            .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()))
            .as_table_like_mut()
            .ok_or_else(|| invalid("Tabela de preferência inválida"))?;
        // Chaves opcionais: some do arquivo quando voltam a "não definido".
        for (key, value) in [
            ("long_press_ms", config.gamepad.long_press_ms),
            ("switcher", config.gamepad.switcher.map(u32::from)),
        ] {
            match value {
                Some(n) => {
                    let mut new = toml_edit::Value::from(i64::from(n));
                    if let Some(old) = table.get(key).and_then(|i| i.as_value()) {
                        *new.decor_mut() = old.decor().clone();
                    }
                    table.insert(key, toml_edit::Item::Value(new));
                }
                None => {
                    table.remove(key);
                }
            }
        }
        let mut set = |key: &str, mut new: toml_edit::Value| match table.get_mut(key) {
            Some(item) => {
                if let Some(old) = item.as_value() {
                    *new.decor_mut() = old.decor().clone();
                }
                *item = toml_edit::Item::Value(new);
            }
            None => {
                table.insert(key, toml_edit::Item::Value(new));
            }
        };
        set("enabled", toml_edit::Value::from(config.gamepad.enabled));
        set(
            "trigger",
            toml_edit::Value::from(i64::from(config.gamepad.trigger)),
        );
        // `f32` → `f64` gravaria 0.3499999940395355; passa pelo texto curto do `f32`.
        let deadzone = format!("{}", config.gamepad.deadzone)
            .parse::<f64>()
            .unwrap_or(0.35);
        set("deadzone", toml_edit::Value::from(deadzone));
        set(
            "stay_open",
            toml_edit::Value::from(config.gamepad.stay_open),
        );
        set(
            "block_game",
            toml_edit::Value::from(config.gamepad.block_game),
        );
        // `[gamepad.mouse]` inteiro: some do arquivo quando volta ao padrão.
        if config.gamepad.mouse == toolbox_core::config::PadMouseConfig::default() {
            table.remove("mouse");
        } else if let Some(new) = values.get("gamepad").and_then(|g| g.get("mouse")) {
            table.insert("mouse", new.clone());
        }
    }
    if on_disk.settings.shortcuts != config.settings.shortcuts {
        let table = document
            .entry("settings")
            .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()))
            .as_table_like_mut()
            .ok_or_else(|| invalid("Tabela de preferência inválida"))?;
        match values.get("settings").and_then(|s| s.get("shortcuts")) {
            Some(new) => {
                table.insert("shortcuts", new.clone());
            }
            None => {
                table.remove("shortcuts");
            }
        }
    }
    if on_disk.text_ai != config.text_ai {
        let table = document
            .entry("text_ai")
            .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()))
            .as_table_like_mut()
            .ok_or_else(|| invalid("Tabela de preferência inválida"))?;
        table.insert("preview", toml_edit::value(config.text_ai.preview));
    }
    let text = document.to_string();
    validate_step(&text, "Configuração inválida")?;
    Ok(text)
}

/// Atualiza só o papel (`type`, `menu`, `action`, `mode`) de `[buttons.<side>]`, preservando
/// o `theme` e os comentários existentes na tabela e nas chaves.
fn set_button_role(
    document: &mut toml_edit::DocumentMut,
    values: &toml_edit::DocumentMut,
    side: &str,
) -> io::Result<()> {
    let source = values
        .get("buttons")
        .and_then(|item| item.get(side))
        .and_then(toml_edit::Item::as_table_like)
        .ok_or_else(|| invalid("Papel do botão ausente"))?;
    if document.get("buttons").is_none() {
        let mut buttons = toml_edit::Table::new();
        buttons.set_implicit(true);
        document.insert("buttons", toml_edit::Item::Table(buttons));
    }
    let buttons = document
        .get_mut("buttons")
        .and_then(toml_edit::Item::as_table_like_mut)
        .ok_or_else(|| invalid("Tabela de botões inválida"))?;
    if buttons.get(side).is_none() {
        buttons.insert(side, toml_edit::Item::Table(toml_edit::Table::new()));
    }
    let target = buttons
        .get_mut(side)
        .and_then(toml_edit::Item::as_table_like_mut)
        .ok_or_else(|| invalid("Tabela do botão inválida"))?;
    for key in ["type", "menu", "action", "mode"] {
        if let Some(item) = source.get(key) {
            let replacement = if key == "action" {
                item_to_inline_value(item)
                    .map(toml_edit::Item::Value)
                    .unwrap_or_else(|| item.clone())
            } else {
                item.clone()
            };
            let decor = target
                .get(key)
                .and_then(toml_edit::Item::as_value)
                .map(|v| v.decor().clone());
            if let Some(existing) = target.get_mut(key) {
                *existing = replacement;
            } else {
                target.insert(key, replacement);
            }
            if let (Some(decor), Some(value)) = (
                decor,
                target.get_mut(key).and_then(toml_edit::Item::as_value_mut),
            ) {
                *value.decor_mut() = decor;
            }
        } else {
            target.remove(key);
        }
    }
    Ok(())
}

/// Converte uma tabela TOML (`action`) para tabela inline (`{ type = "keys", combo = "Alt+Tab" }`)
/// para gravar igual dentro de tabelas normais ou inline de `[buttons.<side>]`.
fn item_to_inline_value(item: &toml_edit::Item) -> Option<toml_edit::Value> {
    match item {
        toml_edit::Item::Value(v) => Some(v.clone()),
        toml_edit::Item::Table(table) => {
            let mut inline = toml_edit::InlineTable::new();
            for (k, v) in table.iter() {
                inline.insert(k, item_to_inline_value(v)?);
            }
            Some(toml_edit::Value::InlineTable(inline))
        }
        toml_edit::Item::ArrayOfTables(tables) => {
            let mut array = toml_edit::Array::new();
            for table in tables.iter() {
                array.push(item_to_inline_value(&toml_edit::Item::Table(
                    table.clone(),
                ))?);
            }
            Some(toml_edit::Value::Array(array))
        }
        toml_edit::Item::None => None,
    }
}

/// Atualiza só os menus extras `[menus.<nome>]` que mudaram, mantendo intactos os demais e
/// os comentários das cabeças de tabela e dos arrays de itens existentes.
fn set_named_menus(
    document: &mut toml_edit::DocumentMut,
    on_disk: &std::collections::BTreeMap<String, Menu>,
    menus: &std::collections::BTreeMap<String, Menu>,
) -> io::Result<()> {
    if menus.is_empty() {
        document.remove("menus");
        return Ok(());
    }
    if document.get("menus").is_none() {
        let mut table = toml_edit::Table::new();
        table.set_implicit(true);
        document.insert("menus", toml_edit::Item::Table(table));
    }
    let mut next_position = max_table_position(document.as_table()).saturating_add(1);
    let root = document
        .get_mut("menus")
        .and_then(toml_edit::Item::as_table_mut)
        .ok_or_else(|| invalid("Tabela de menus inválida"))?;
    let stale: Vec<String> = root
        .iter()
        .map(|(k, _)| k.to_owned())
        .filter(|k| !menus.contains_key(k))
        .collect();
    for key in stale {
        root.remove(&key);
    }
    for (name, menu) in menus {
        if on_disk.get(name) == Some(menu) && root.contains_key(name) {
            continue;
        }
        let text = toml::to_string(menu).map_err(|_| invalid("Menu inválido"))?;
        let parsed = text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|_| invalid("Menu inválido"))?;
        let mut table = parsed.as_table().clone();
        let position = if let Some(existing) = root.get(name).and_then(toml_edit::Item::as_table) {
            *table.decor_mut() = existing.decor().clone();
            copy_items_decor(existing, &mut table);
            if existing.is_implicit()
                && table.len() == 1
                && table
                    .get("items")
                    .is_some_and(toml_edit::Item::is_array_of_tables)
            {
                table.set_implicit(true);
            }
            existing
                .position()
                .or_else(|| first_item_position(existing))
                .unwrap_or_else(|| {
                    let pos = next_position;
                    next_position = next_position.saturating_add(1);
                    pos
                })
        } else {
            let pos = next_position;
            next_position = next_position.saturating_add(1);
            pos
        };
        set_table_positions(&mut table, position);
        root.insert(name, toml_edit::Item::Table(table));
    }
    Ok(())
}

/// Maior posição usada em qualquer tabela do documento (ou 0 se não houver).
fn max_table_position(table: &toml_edit::Table) -> isize {
    let mut max = table.position().unwrap_or(0);
    for (_, item) in table.iter() {
        match item {
            toml_edit::Item::Table(sub) => max = max.max(max_table_position(sub)),
            toml_edit::Item::ArrayOfTables(tables) => {
                for sub in tables.iter() {
                    max = max.max(max_table_position(sub));
                }
            }
            toml_edit::Item::Value(_) | toml_edit::Item::None => {}
        }
    }
    max
}

/// Posição da primeira sub-tabela de `items` (quando a tabela pai é implícita e não tem posição).
fn first_item_position(table: &toml_edit::Table) -> Option<isize> {
    table
        .get("items")
        .and_then(toml_edit::Item::as_array_of_tables)
        .and_then(|items| items.get(0))
        .and_then(toml_edit::Table::position)
}

/// Aplica a mesma posição a uma tabela e a todas as suas sub-tabelas, evitando que tabelas
/// recém-parseadas se misturem com outras seções do documento ao serializar.
fn set_table_positions(table: &mut toml_edit::Table, position: isize) {
    table.set_position(position);
    for (_, item) in table.iter_mut() {
        match item {
            toml_edit::Item::Table(sub) => set_table_positions(sub, position),
            toml_edit::Item::ArrayOfTables(tables) => {
                for sub in tables.iter_mut() {
                    set_table_positions(sub, position);
                }
            }
            toml_edit::Item::Value(_) | toml_edit::Item::None => {}
        }
    }
}

/// Copia as decorações (comentários e espaçamento) dos arrays `items` de `existing` para
/// `updated`, casando itens primeiro pelo rótulo e depois pela posição, recursivamente.
fn copy_items_decor(existing: &toml_edit::Table, updated: &mut toml_edit::Table) {
    let label_of = |table: &toml_edit::Table| {
        table
            .get("label")
            .and_then(toml_edit::Item::as_str)
            .map(str::to_owned)
    };
    let has_comment = |table: &toml_edit::Table| {
        table
            .decor()
            .prefix()
            .and_then(toml_edit::RawString::as_str)
            .is_some_and(|s| s.contains('#'))
    };
    match (existing.get("items"), updated.get_mut("items")) {
        (
            Some(toml_edit::Item::ArrayOfTables(old_items)),
            Some(toml_edit::Item::ArrayOfTables(new_items)),
        ) => {
            let old: Vec<&toml_edit::Table> = old_items.iter().collect();
            let new_labels: Vec<Option<String>> = new_items.iter().map(label_of).collect();
            let mut used = vec![false; old.len()];
            let mut matched = vec![None; new_items.len()];
            for (ni, label) in new_labels.iter().enumerate() {
                let Some(label) = label.as_deref() else {
                    continue;
                };
                if let Some(oi) = old.iter().enumerate().find_map(|(oi, table)| {
                    (!used[oi] && label_of(table).as_deref() == Some(label)).then_some(oi)
                }) {
                    used[oi] = true;
                    matched[ni] = Some(oi);
                }
            }
            for (ni, slot) in matched.iter_mut().enumerate() {
                if slot.is_none() && ni < old.len() && !used[ni] {
                    used[ni] = true;
                    *slot = Some(ni);
                }
            }
            for (ni, new_item) in new_items.iter_mut().enumerate() {
                if let Some(oi) = matched[ni] {
                    let old_item = old[oi];
                    *new_item.decor_mut() = old_item.decor().clone();
                    copy_items_decor(old_item, new_item);
                }
            }
            if !used.is_empty()
                && !used[0]
                && has_comment(old[0])
                && let Some(first_new) = new_items.get_mut(0)
                && !has_comment(first_new)
            {
                *first_new.decor_mut() = old[0].decor().clone();
            }
        }
        (Some(toml_edit::Item::Value(old_val)), Some(toml_edit::Item::Value(new_val))) => {
            *new_val.decor_mut() = old_val.decor().clone();
        }
        (Some(toml_edit::Item::ArrayOfTables(old_items)), Some(toml_edit::Item::Value(_))) => {
            if existing.is_implicit()
                && !has_comment(updated)
                && let Some(first_old) = old_items.get(0)
                && has_comment(first_old)
            {
                *updated.decor_mut() = first_old.decor().clone();
            }
        }
        _ => {}
    }
}

/// Grava as frases reaproveitando a tabela de cada uma (pelo nome; renomeada, pela posição),
/// para os comentários ficarem. Sem nenhuma, `snippets = []`: sem a chave voltariam os exemplos.
fn set_snippets(document: &mut toml_edit::DocumentMut, snippets: &[Snippet]) {
    let old: Vec<toml_edit::Table> = document
        .get("snippets")
        .and_then(toml_edit::Item::as_array_of_tables)
        .map(|tables| tables.iter().cloned().collect())
        .unwrap_or_default();
    let name_of = |table: &toml_edit::Table| {
        table
            .get("name")
            .and_then(toml_edit::Item::as_str)
            .map(str::to_owned)
    };
    if snippets.is_empty() {
        document.remove("snippets");
        document.insert("snippets", toml_edit::value(toml_edit::Array::new()));
        return;
    }
    // Os lugares que as frases ocupavam no arquivo, para a ordem nova valer: cada tabela
    // clonada ainda traz a posição antiga.
    let mut positions: Vec<_> = old.iter().filter_map(toml_edit::Table::position).collect();
    positions.sort_unstable();
    let mut tables = toml_edit::ArrayOfTables::new();
    for (i, snippet) in snippets.iter().enumerate() {
        let mut table = old
            .iter()
            .find(|t| name_of(t).as_deref() == Some(&snippet.name))
            .or_else(|| {
                old.get(i)
                    .filter(|t| name_of(t).is_none_or(|n| snippets.iter().all(|s| s.name != n)))
            })
            .cloned()
            .unwrap_or_default();
        for (key, value) in [("name", &snippet.name), ("text", &snippet.text)] {
            if table.get(key).and_then(toml_edit::Item::as_str) == Some(value) {
                continue;
            }
            match table.get_mut(key).and_then(toml_edit::Item::as_value_mut) {
                Some(existing) => {
                    let decor = existing.decor().clone();
                    *existing = toml_edit::Value::from(value.as_str());
                    *existing.decor_mut() = decor;
                }
                None => {
                    table.insert(key, toml_edit::value(value.as_str()));
                }
            }
        }
        if let Some(&position) = positions.get(i).or(positions.last()) {
            table.set_position(position);
        }
        tables.push(table);
    }
    document.remove("snippets");
    document.insert("snippets", toml_edit::Item::ArrayOfTables(tables));
}

/// Remove só referências de tema nos perfis e nos menus extras (`[menus.*]`), sem reserializar
/// menus, ações ou comentários. O `[menu]` principal é regravado por [`update_config`].
pub fn clear_profile_theme_references(source: &str, names: &[String]) -> io::Result<String> {
    validate_step(source, "Configuração inválida")?;
    let mut document = source
        .parse::<toml_edit::DocumentMut>()
        .map_err(|_| invalid("TOML inválido"))?;
    fn clear_value(value: &mut toml_edit::Value, names: &[String]) {
        match value {
            toml_edit::Value::InlineTable(table) => {
                if table
                    .get("theme")
                    .and_then(toml_edit::Value::as_str)
                    .is_some_and(|name| names.iter().any(|n| n == name))
                {
                    table.remove("theme");
                }
                for (_, value) in table.iter_mut() {
                    clear_value(value, names);
                }
            }
            toml_edit::Value::Array(array) => {
                for value in array.iter_mut() {
                    clear_value(value, names);
                }
            }
            _ => {}
        }
    }
    fn clear_table(table: &mut toml_edit::Table, names: &[String]) {
        if table
            .get("theme")
            .and_then(toml_edit::Item::as_str)
            .is_some_and(|name| names.iter().any(|n| n == name))
        {
            table.remove("theme");
        }
        for (_, item) in table.iter_mut() {
            clear_item(item, names);
        }
    }
    fn clear_item(item: &mut toml_edit::Item, names: &[String]) {
        match item {
            toml_edit::Item::Table(table) => clear_table(table, names),
            toml_edit::Item::ArrayOfTables(tables) => {
                for table in tables.iter_mut() {
                    clear_table(table, names);
                }
            }
            toml_edit::Item::Value(value) => clear_value(value, names),
            toml_edit::Item::None => {}
        }
    }
    for key in ["profiles", "menus"] {
        if let Some(item) = document.get_mut(key) {
            clear_item(item, names);
        }
    }
    let result = document.to_string();
    validate_step(&result, "Perfis inválidos")?;
    Ok(result)
}

/// Troca uma chave do topo do arquivo mantendo o comentário que estava junto dela.
fn set_root_value(document: &mut toml_edit::DocumentMut, key: &str, item: toml_edit::Item) {
    let decor = document
        .get(key)
        .and_then(|item| item.as_value())
        .map(|value| value.decor().clone());
    if let Some(existing) = document.get_mut(key) {
        *existing = item;
    } else {
        document.insert(key, item);
    }
    if let Some(decor) = decor
        && let Some(value) = document
            .get_mut(key)
            .and_then(toml_edit::Item::as_value_mut)
    {
        *value.decor_mut() = decor;
    }
}

/// O `studio.toml`, na mesma pasta do `config.toml`.
pub fn studio_path(config: &Path) -> PathBuf {
    config.with_file_name(toolbox_core::studio::config::STUDIO_FILE)
}

/// Texto do `studio.toml`; arquivo ausente é texto vazio (vale o padrão).
pub fn read_studio(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// Copia o `studio.toml` que não pôde ser lido para `studio.toml.bak` (ou `.bak.1`,
/// `.bak.2`…, nunca por cima de uma cópia que já existe) antes que salvar o substitua.
/// Arquivo ausente: nada a copiar. Os nomes não seguem o formato `.bak-<nanos>`, então a
/// limpeza dos backups automáticos não os apaga.
pub fn backup_studio(path: &Path) -> io::Result<Option<PathBuf>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let name = path
        .file_name()
        .ok_or_else(|| invalid("Caminho inválido"))?
        .to_string_lossy()
        .into_owned();
    for n in 0..100 {
        let candidate = if n == 0 {
            path.with_file_name(format!("{name}.bak"))
        } else {
            path.with_file_name(format!("{name}.bak.{n}"))
        };
        match OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&candidate)
        {
            Ok(mut file) => {
                file.write_all(&bytes)?;
                file.sync_all()?;
                return Ok(Some(candidate));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(invalid(
        "Cópias demais do studio.toml; apague as antigas (studio.toml.bak*)",
    ))
}

/// O `studio.toml` com `cfg`, trocando só o que mudou: comentários, ordem e formato do
/// resto ficam como a pessoa escreveu. O resultado é validado pelo núcleo.
pub fn update_studio(source: &str, cfg: &StudioConfig) -> io::Result<String> {
    let (mut document, migrated) = migrate_studio_document(source)?;
    let fresh = studio_document(cfg)?;
    // Ao migrar um arquivo válido, preserve os campos que a pessoa deixou com o padrão implícito.
    let previous = if migrated
        && let Ok((previous, warnings)) = StudioConfig::parse(source)
        && warnings.is_empty()
    {
        Some(studio_document(&previous)?)
    } else {
        None
    };
    merge_table(
        document.as_table_mut(),
        fresh.as_table(),
        previous.as_ref().map(toml_edit::DocumentMut::as_table),
    );
    validate_studio(document, cfg)
}

/// Aplica ao texto relido só as chaves alteradas pela janela, sem preencher os padrões
/// omitidos no arquivo. A escrita confere que o texto relido ainda é o mesmo no disco.
pub fn update_studio_window(
    path: &Path,
    source: &str,
    before: &StudioConfig,
    after: &StudioConfig,
) -> io::Result<()> {
    let (mut document, migrated) = migrate_studio_document(source)?;
    if before == after {
        if migrated {
            let text = validate_studio(document, after)?;
            atomic_write(path, Some(source), &text)?;
        }
        return Ok(());
    }
    let previous = studio_document(before)?;
    let updated = studio_document(after)?;
    for (key, item) in updated.iter() {
        if previous
            .get(key)
            .is_none_or(|old| plain(old) != plain(item))
        {
            let old = document.get_mut(key);
            if let Some(old) = old.and_then(|old| old.as_array_mut())
                && (item.is_array() || item.is_array_of_tables())
                && let Ok(toml_edit::Value::Array(new)) = item.clone().into_value()
            {
                merge_studio_array(old, &new);
            } else if key == "recipes"
                && let Some(old) = document
                    .get_mut(key)
                    .and_then(|old| old.as_array_of_tables_mut())
                && let Some(new) = item.as_array_of_tables()
            {
                merge_studio_named_tables(old, new);
            } else {
                set_root_value(&mut document, key, item.clone());
            }
        }
    }
    let text = validate_studio(document, after)?;
    atomic_write(path, Some(source), &text)
}

/// Reaproveita os itens da lista com os comentários e a formatação originais.
fn merge_studio_array(old: &mut toml_edit::Array, new: &toml_edit::Array) {
    let plain_value = |value: &toml_edit::Value| {
        let mut value = value.clone();
        value.decor_mut().clear();
        plain(&toml_edit::Item::Value(value))
    };
    let old_items: Vec<_> = old
        .iter()
        .map(|value| (plain_value(value), value))
        .collect();
    let mut merged = old.clone();
    merged.clear();
    for (index, item) in new.iter().enumerate() {
        let value = plain_value(item);
        if let Some((_, kept)) = old_items.iter().find(|(key, _)| key == &value) {
            merged.push_formatted((*kept).clone());
        } else {
            let mut item = item.clone();
            item.decor_mut().clear();
            // O comentário depois da última vírgula pertence ao item anterior.
            let trailing = old.trailing().as_str().unwrap_or_default();
            if index == old.len()
                && old.trailing_comma()
                && let Some((line, _)) = trailing.split_once('\n')
                && line.contains('#')
            {
                item.decor_mut().set_prefix(format!("{line}\n  "));
                merged.set_trailing(&trailing[line.len()..]);
            }
            merged.push(item);
        }
    }
    *old = merged;
}

/// Mantém as tabelas nomeadas já existentes e acrescenta as novas na ordem pedida.
fn merge_studio_named_tables(old: &mut toml_edit::ArrayOfTables, new: &toml_edit::ArrayOfTables) {
    use toml_edit::visit_mut::{self, VisitMut};

    // O editor também ordena as subtabelas pela posição no documento original.
    struct MoveToEnd;
    impl VisitMut for MoveToEnd {
        fn visit_table_mut(&mut self, table: &mut toml_edit::Table) {
            table.set_position(isize::MAX);
            visit_mut::visit_table_mut(self, table);
        }
    }

    let previous = std::mem::take(old);
    let mut next_position = 0;
    for entry in new.iter() {
        let original = previous.iter().enumerate().find(|(_, table)| {
            table.get("name").and_then(toml_edit::Item::as_str)
                == entry.get("name").and_then(toml_edit::Item::as_str)
        });
        let (mut table, position) = if let Some((position, original)) = original {
            let mut table = original.clone();
            if plain(&toml_edit::Item::Table(table.clone()))
                == plain(&toml_edit::Item::Table(entry.clone()))
            {
                (table, position)
            } else {
                merge_table(&mut table, entry, None);
                (table, previous.len())
            }
        } else {
            (entry.clone(), previous.len())
        };
        if (next_position..previous.len()).contains(&position) {
            next_position = position + 1;
        } else {
            MoveToEnd.visit_table_mut(&mut table);
            next_position = previous.len();
        }
        old.push(table);
    }
}

fn parse_studio_document(source: &str) -> io::Result<toml_edit::DocumentMut> {
    source
        .parse()
        .map_err(|_| invalid("studio.toml com TOML inválido"))
}

fn migrate_studio_document(source: &str) -> io::Result<(toml_edit::DocumentMut, bool)> {
    let original =
        toml_edit::Document::parse(source).map_err(|_| invalid("studio.toml com TOML inválido"))?;
    let root = original.as_table();
    let Some(mode) = root.get("modo") else {
        return Ok((original.into_mut(), false));
    };
    if let Some(key) = root.key("modo").and_then(toml_edit::Key::span)
        && let Some(value) = mode.as_value().and_then(toml_edit::Value::span)
    {
        // O editor associa os comentários anteriores à chave. Remova só a atribuição antiga.
        let start = source[..key.start].rfind('\n').map_or(0, |i| i + 1);
        let end = source[value.end..]
            .find('\n')
            .map_or(source.len(), |i| value.end + i + 1);
        let migrated = [&source[..start], &source[end..]].concat();
        return Ok((parse_studio_document(&migrated)?, true));
    }
    let mut document = original.into_mut();
    document.remove("modo");
    Ok((document, true))
}

fn studio_document(cfg: &StudioConfig) -> io::Result<toml_edit::DocumentMut> {
    let source = toml::to_string(cfg).map_err(|_| invalid("Estúdio inválido"))?;
    parse_studio_document(&source)
}

fn validate_studio(document: toml_edit::DocumentMut, cfg: &StudioConfig) -> io::Result<String> {
    let text = document.to_string();
    match StudioConfig::parse(&text) {
        Ok((parsed, _)) if parsed == *cfg => Ok(text),
        _ => Err(invalid(
            "Estúdio inválido; confira ferramentas, receitas e conjuntos",
        )),
    }
}

/// Leva `src` para `dst`: tira as chaves que sumiram, entra nas tabelas e só troca os
/// valores diferentes, mantendo o comentário que vinha na mesma linha. Com `previous`,
/// só aplica os campos que mudaram desde a leitura.
fn merge_table(
    dst: &mut toml_edit::Table,
    src: &toml_edit::Table,
    previous: Option<&toml_edit::Table>,
) {
    let stale: Vec<String> = dst
        .iter()
        .map(|(key, _)| key.to_owned())
        .filter(|key| !src.contains_key(key))
        .collect();
    for key in stale {
        dst.remove(&key);
    }
    for (key, item) in src.iter() {
        let previous = previous.and_then(|table| table.get(key));
        if previous.is_some_and(|old| plain(old) == plain(item)) {
            continue;
        }
        match (dst.get_mut(key), item) {
            (Some(toml_edit::Item::Table(old)), toml_edit::Item::Table(new)) => {
                merge_table(old, new, previous.and_then(toml_edit::Item::as_table));
            }
            (Some(old), new) if plain(old) == plain(new) => {}
            (Some(toml_edit::Item::ArrayOfTables(old)), toml_edit::Item::ArrayOfTables(new))
                if key == "sets" =>
            {
                merge_studio_named_tables(old, new)
            }
            (
                Some(toml_edit::Item::Value(toml_edit::Value::Array(old))),
                toml_edit::Item::Value(toml_edit::Value::Array(new)),
            ) if key == "tools" => merge_studio_array(old, new),
            (Some(old), new) => {
                let suffix = old.as_value().and_then(|v| v.decor().suffix()).cloned();
                *old = new.clone();
                if let (Some(suffix), Some(value)) = (suffix, old.as_value_mut()) {
                    value.decor_mut().set_suffix(suffix);
                }
            }
            (None, new) => {
                dst.insert(key, new.clone());
            }
        }
    }
}

/// O valor de um item sem formato nem comentários, para comparar.
fn plain(item: &toml_edit::Item) -> Option<toml::Value> {
    let mut document = toml_edit::DocumentMut::new();
    document.insert("v", item.clone());
    toml::from_str::<toml::Table>(&document.to_string())
        .ok()?
        .remove("v")
}

/// Escrita no mesmo diretório: sync do arquivo, rename atômico e sync do diretório.
/// O chamador fornece a versão lida para detectar alterações externas antes de salvar.
/// Um `config.toml` que é link simbólico (dotfiles) é gravado no alvo: o rename não pode
/// trocar o link por um arquivo comum e desligar o usuário do próprio repositório.
pub fn atomic_write(path: &Path, expected: Option<&str>, source: &str) -> io::Result<()> {
    write_locked(path, expected, source, true)
}

/// Destinos de importação já resolvidos nunca seguem um link inserido depois da prévia.
pub fn atomic_write_destination(
    path: &Path,
    expected: Option<&str>,
    source: &str,
) -> io::Result<()> {
    write_locked(path, expected, source, false)
}

fn write_locked(
    path: &Path,
    expected: Option<&str>,
    source: &str,
    follow_link: bool,
) -> io::Result<()> {
    let resolved;
    let path = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            if !follow_link {
                return Err(invalid("Link simbólico recusado"));
            }
            resolved = fs::canonicalize(path)?;
            resolved.as_path()
        }
        _ => path,
    };
    let parent = path.parent().ok_or_else(|| invalid("Caminho inválido"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(parent.join(".settings-write.lock"))?;
    lock.lock()?;
    if !follow_link && fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(invalid("Link simbólico recusado"));
    }
    let current = match fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if current.as_deref().unwrap_or_default() != expected.unwrap_or_default() {
        return Err(invalid(
            "O arquivo mudou externamente; reabra as configurações",
        ));
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| invalid("Relógio inválido"))?
        .as_nanos();
    let filename = path
        .file_name()
        .ok_or_else(|| invalid("Caminho inválido"))?
        .to_string_lossy();
    if let Some(current) = current {
        let backup = parent.join(format!("{filename}.bak-{stamp}"));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(backup)?;
        file.write_all(current.as_bytes())?;
        file.sync_all()?;
        prune_backups(parent, &filename, BACKUPS_KEPT);
    }
    let temporary = parent.join(format!(".{filename}-{}-{stamp}.tmp", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(source.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        File::open(parent)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

/// Quantos backups `<arquivo>.bak-<nanos>` ficam ao lado do original.
const BACKUPS_KEPT: usize = 10;

/// Remove os backups mais antigos além de `keep`. Só toca nomes no formato exato
/// `<arquivo>.bak-<dígitos>`; falhas não impedem a gravação, que já tem backup novo.
fn prune_backups(dir: &Path, filename: &str, keep: usize) {
    let prefix = format!("{filename}.bak-");
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut backups: Vec<(u128, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let stamp = name.to_str()?.strip_prefix(&prefix)?;
            if stamp.is_empty() || !stamp.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some((stamp.parse().ok()?, entry.path()))
        })
        .collect();
    if backups.len() <= keep {
        return;
    }
    backups.sort_unstable_by_key(|(stamp, _)| std::cmp::Reverse(*stamp));
    for (_, path) in backups.drain(keep..) {
        let _ = fs::remove_file(path);
    }
}

fn runtime_dir() -> io::Result<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| invalid("XDG_RUNTIME_DIR indisponível"))
}

pub fn reload() -> io::Result<()> {
    request_reload(&runtime_dir()?.join("toolbox.sock"))
}

fn request_reload(path: &Path) -> io::Result<()> {
    if request(path, "reload")? == "ok" {
        Ok(())
    } else {
        Err(invalid("Daemon recusou a recarga"))
    }
}

/// Arquivo do tema em teste, o mesmo que o daemon lê (`ipc::TEST_THEME_FILE` do `toolboxd`).
const TEST_THEME_FILE: &str = "toolbox-test-theme.toml";

/// Resposta do daemon com um menu já aberto (`ipc::MENU_ALREADY_OPEN` do `toolboxd`).
const MENU_ALREADY_OPEN: &str = "já há um menu aberto";

/// "Testar na tela": grava o tema em edição em `$XDG_RUNTIME_DIR` (0600) e pede ao daemon
/// que abra o menu com ele. O daemon apaga o arquivo depois de lê-lo. A resposta de erro do
/// daemon volta como erro; com um menu já aberto, com o tipo `ResourceBusy`.
pub fn test_theme(source: &str) -> io::Result<()> {
    let runtime = runtime_dir()?;
    let file = runtime.join(TEST_THEME_FILE);
    write_private(&file, source)?;
    let result = request_test_theme(&runtime.join("toolbox.sock"));
    if result.is_err() {
        // Sem daemon para lê-lo, o arquivo não fica para um pedido posterior.
        let _ = fs::remove_file(&file);
    }
    result
}

fn request_test_theme(socket: &Path) -> io::Result<()> {
    let reply = request(socket, "test-theme")?;
    match reply.strip_prefix("erro: ") {
        None if reply == "ok" => Ok(()),
        Some(MENU_ALREADY_OPEN) => Err(io::Error::new(
            io::ErrorKind::ResourceBusy,
            MENU_ALREADY_OPEN,
        )),
        Some(reason) => Err(io::Error::other(reason.to_owned())),
        None => Err(invalid("Resposta inesperada do daemon")),
    }
}

/// Grava `source` em `path` com permissão 0600, por um temporário no mesmo diretório e um
/// rename: quem lê nunca vê o arquivo pela metade, e um link no lugar é trocado, não seguido.
fn write_private(path: &Path, source: &str) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| invalid("Caminho inválido"))?;
    let filename = path
        .file_name()
        .ok_or_else(|| invalid("Caminho inválido"))?
        .to_string_lossy();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| invalid("Relógio inválido"))?
        .as_nanos();
    let temporary = parent.join(format!(".{filename}-{}-{stamp}.tmp", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(source.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Uma linha de comando ao daemon, pelo socket 0600, com prazo; devolve a resposta.
fn request(path: &Path, command: &str) -> io::Result<String> {
    if fs::metadata(path)?.permissions().mode() & 0o777 != 0o600 {
        return Err(invalid("Socket do daemon sem permissão 0600"));
    }
    let mut stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(format!("{command}\n").as_bytes())?;
    let mut response = String::new();
    BufReader::new(stream).take(256).read_line(&mut response)?;
    Ok(response.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preferences_write_speed_and_backdrop_keeping_comments() {
        let source =
            "# Config antigo\nmotion_speed = 1.0 # velocidade\nmenu_backdrop = \"disco\" # fundo\n";
        let mut config = Config::from_toml_str(source).unwrap();
        config.motion_speed = 0.6;
        config.menu_backdrop = toolbox_core::theme::BackdropMode::Pilulas;
        let saved = update_preferences(source, &config).unwrap();
        assert!(saved.contains("# Config antigo"));
        assert!(saved.contains("# velocidade"));
        assert!(saved.contains("# fundo"));
        assert!(
            saved.contains("motion_speed = 0.6 "),
            "sem ruído de f32: {saved}"
        );
        let loaded = Config::from_toml_str(&saved).unwrap();
        assert_eq!(loaded.motion_speed, 0.6);
        assert_eq!(
            loaded.menu_backdrop,
            toolbox_core::theme::BackdropMode::Pilulas
        );
    }

    #[test]
    fn cleanup_failure_preserves_original_removal_error() {
        let mut calls = 0;
        let error = remove_theme_and_cleanup(Path::new("source"), Path::new("backup"), |path| {
            calls += 1;
            if path == Path::new("source") {
                Err(io::Error::from_raw_os_error(libc::EACCES))
            } else {
                Err(io::Error::from_raw_os_error(libc::EIO))
            }
        })
        .unwrap_err();
        assert_eq!(calls, 2);
        assert_eq!(error.raw_os_error(), Some(libc::EACCES));
    }

    #[test]
    fn deletion_refuses_transitive_user_dependents() {
        let dir = std::env::temp_dir().join(format!("toolbox-dependents-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (name, base) in [("pai", "toolbox"), ("filho", "pai"), ("neto", "filho")] {
            fs::write(dir.join(format!("{name}.toml")), format!("base = '{base}'")).unwrap();
        }
        let (themes, rejected) = catalog(&dir).unwrap();
        assert_eq!(rejected, 0);
        assert_eq!(theme_dependents(&themes, "pai"), vec!["filho", "neto"]);
        assert!(theme_dependents(&themes, "neto").is_empty());
        let error = delete_user_theme(&dir, "pai").unwrap_err();
        assert!(error.to_string().contains("filho"));
        assert!(dir.join("pai.toml").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn delete_user_theme_moves_to_backup_and_refuses_builtin() {
        let dir = std::env::temp_dir().join(format!("toolbox-delete-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("meu.toml"), "base = 'toolbox'").unwrap();
        assert!(delete_user_theme(&dir, "pixel").is_err());
        assert!(delete_user_theme(&dir, "../x").is_err());
        fs::create_dir_all(dir.join(".apagados")).unwrap();
        fs::set_permissions(dir.join(".apagados"), fs::Permissions::from_mode(0o755)).unwrap();
        let backup = delete_user_theme(&dir, "meu").unwrap();
        assert_eq!(
            fs::metadata(dir.join(".apagados"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert!(backup.starts_with(dir.join(".apagados")));
        assert!(!dir.join("meu.toml").exists());
        assert_eq!(fs::read_to_string(backup).unwrap(), "base = 'toolbox'");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deletion_timestamp_is_utc_calendar_time() {
        assert_eq!(deletion_stamp(0), "19700101-000000");
        assert_eq!(deletion_stamp(1709251199), "20240229-235959");
    }

    #[test]
    fn deleting_a_symlink_never_moves_its_target() {
        let dir = std::env::temp_dir().join(format!("toolbox-delete-link-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let outside = dir.join("outside.toml");
        fs::write(&outside, "preservar").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("meu.toml")).unwrap();
        assert!(delete_user_theme(&dir, "meu").is_err());
        assert_eq!(fs::read_to_string(outside).unwrap(), "preservar");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_theme_directory_is_private() {
        let dir = std::env::temp_dir().join(format!("toolbox-private-{}", std::process::id()));
        atomic_write(&dir.join("themes/meu.toml"), None, "base = 'toolbox'").unwrap();
        assert_eq!(
            fs::metadata(dir.join("themes"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn preferences_keep_comments_and_button_roles() {
        let source = "# topo\nmotion_loop = true # loop\nrespect_reduced_motion = true # sistema\nmotion_intensity = 'medio' # intensidade\n[buttons.back] # botão\ntype = 'radial_menu' # papel\ntheme = 'toolbox' # tema\n[clipboard]\ntheme = '' # histórico\n[settings]\nwindow_theme = 'comando' # janela\n";
        let mut config = Config::from_toml_str(source).unwrap();
        config.motion_loop = false;
        config.respect_reduced_motion = false;
        config.motion_intensity = toolbox_core::theme::MotionIntensity::Sutil;
        config.buttons.theme.back = Some("jellykit".into());
        config.buttons.theme.forward = Some("noturno".into());
        config.clipboard.theme = "jellykit".into();
        config.settings.window_theme = "seguir".into();
        let updated = update_config(source, None, None, None, Some(&config)).unwrap();
        for comment in [
            "topo",
            "loop",
            "sistema",
            "intensidade",
            "botão",
            "papel",
            "tema",
            "histórico",
            "janela",
        ] {
            assert!(updated.contains(&format!("# {comment}")), "{comment}");
        }
        assert_eq!(Config::from_toml_str(&updated).unwrap(), config);
    }

    #[test]
    fn comments_and_validation() {
        let source = "# comentário\ntheme = \"toolbox\" # ativo\n";
        let changed = update_config(source, Some("jellykit"), None, None, None).unwrap();
        assert!(changed.contains("# comentário"));
        assert!(changed.contains("# ativo"));
        assert!(update_config(source, Some("../fora"), None, None, None).is_err());
        assert!(update_config(source, None, Some(&Menu::default()), None, None).is_err());
    }
    #[test]
    fn show_descriptions_is_written_at_the_top_keeping_comments() {
        let source = include_str!("../../toolboxd/src/default_config.toml");
        let off = update_config(source, None, None, Some(false), None).unwrap();
        assert!(!Config::from_toml_str(&off).unwrap().show_descriptions);
        assert!(off.contains("# Frase ao lado do item em foco"));
        let keys = off
            .lines()
            .filter(|line| line.starts_with("show_descriptions"));
        assert_eq!(keys.collect::<Vec<_>>(), ["show_descriptions = false"]);
        // Sem a chave no arquivo: entra no topo, antes das tabelas, e continua válida.
        let bare = "[input]\nlong_press_ms = 300\n";
        let added = update_config(bare, None, None, Some(false), None).unwrap();
        let parsed = Config::from_toml_str(&added).unwrap();
        assert!(!parsed.show_descriptions);
        assert_eq!(parsed.input.long_press_ms, 300);
        let on = update_config(&added, None, None, Some(true), None).unwrap();
        assert!(Config::from_toml_str(&on).unwrap().show_descriptions);
    }
    #[test]
    fn gamepad_preferences_are_saved_and_keep_comments() {
        let source = include_str!("../../toolboxd/src/default_config.toml");
        let mut config = Config::from_toml_str(source).unwrap();
        assert!(config.gamepad.enabled);
        config.gamepad.enabled = false;
        config.gamepad.trigger = 0x2c0;
        config.gamepad.deadzone = 0.5;
        let text = update_preferences(source, &config).unwrap();
        let parsed = Config::from_toml_str(&text).unwrap();
        assert_eq!(parsed.gamepad, config.gamepad);
        assert!(
            text.contains("# Zona morta do analógico"),
            "comentário mantido"
        );
        // Sem mudança, o texto não muda.
        let again = update_preferences(&text, &parsed).unwrap();
        assert_eq!(again, text);
        // Arquivo sem a seção: ela é criada só quando algo mudou.
        let bare = "[input]\nlong_press_ms = 300\n";
        let untouched = update_preferences(bare, &Config::from_toml_str(bare).unwrap()).unwrap();
        assert!(!untouched.contains("[gamepad]"));
        let mut changed = Config::from_toml_str(bare).unwrap();
        changed.gamepad.trigger = 289;
        let saved = update_preferences(bare, &changed).unwrap();
        assert_eq!(Config::from_toml_str(&saved).unwrap().gamepad.trigger, 289);
    }
    #[test]
    fn gamepad_stay_open_survives_the_preferences_round_trip_on_and_off() {
        let source = include_str!("../../toolboxd/src/default_config.toml");
        let mut config = Config::from_toml_str(source).unwrap();
        assert!(!config.gamepad.stay_open);
        config.gamepad.stay_open = true;
        let on = update_preferences(source, &config).unwrap();
        assert!(Config::from_toml_str(&on).unwrap().gamepad.stay_open);
        // Desligar de novo também persiste (o arquivo já tem a chave).
        config.gamepad.stay_open = false;
        let off = update_preferences(&on, &config).unwrap();
        assert!(!Config::from_toml_str(&off).unwrap().gamepad.stay_open);
        // Só a chave mudou: nada mais do arquivo é reescrito.
        let again = update_preferences(&off, &Config::from_toml_str(&off).unwrap()).unwrap();
        assert_eq!(again, off);
        // Arquivo sem a seção: ela nasce só quando algo muda.
        let bare = "[input]\nlong_press_ms = 300\n";
        let mut c = Config::from_toml_str(bare).unwrap();
        c.gamepad.stay_open = true;
        let saved = update_preferences(bare, &c).unwrap();
        assert!(Config::from_toml_str(&saved).unwrap().gamepad.stay_open);
    }
    #[test]
    fn one_save_can_move_a_button_between_the_switcher_and_a_menu_item_in_both_directions() {
        let source = include_str!("../../toolboxd/src/default_config.toml");
        let base = Config::from_toml_str(source).unwrap();
        let item = |pad: Option<u16>| -> Menu {
            let mut menu = base.menu.clone();
            menu.items[0].pad_button = pad;
            menu
        };
        let joint = |from: &str, config: &Config| {
            save_joint(|| {
                update_config(from, None, Some(&config.menu), None, None)
                    .and_then(|text| clear_profile_theme_references(&text, &[]))
                    .and_then(|text| update_preferences(&text, config))
            })
        };
        // A: X era o Alt+Tab; vira atalho do item num só Salvar.
        let mut with_switcher = base.clone();
        with_switcher.gamepad.switcher = Some(0x133);
        let disk_a = joint(source, &with_switcher).unwrap();
        let mut to_item = with_switcher.clone();
        to_item.gamepad.switcher = None;
        to_item.menu = item(Some(0x133));
        assert!(
            update_config(&disk_a, None, Some(&to_item.menu), None, None).is_err(),
            "passo a passo, o conflito intermediário seria recusado"
        );
        let saved = joint(&disk_a, &to_item).unwrap();
        let loaded = Config::from_toml_str(&saved).unwrap();
        assert_eq!(loaded.gamepad.switcher, None);
        assert_eq!(loaded.menu.items[0].pad_button, Some(0x133));
        // B: X era atalho do item; vira o Alt+Tab.
        let mut to_switcher = loaded.clone();
        to_switcher.gamepad.switcher = Some(0x133);
        to_switcher.menu = item(None);
        let saved = joint(&saved, &to_switcher).unwrap();
        let loaded = Config::from_toml_str(&saved).unwrap();
        assert_eq!(loaded.gamepad.switcher, Some(0x133));
        assert_eq!(loaded.menu.items[0].pad_button, None);
        // O conflito de verdade (os dois no resultado final) segue recusado.
        let mut both = loaded.clone();
        both.menu = item(Some(0x133));
        assert!(joint(&saved, &both).is_err());
        // E a validação volta ao normal fora do salvamento conjunto.
        assert!(update_config(&saved, None, Some(&both.menu), None, None).is_err());
    }

    #[test]
    fn gamepad_switcher_button_round_trips_and_goes_away_when_cleared() {
        let source = include_str!("../../toolboxd/src/default_config.toml");
        let mut config = Config::from_toml_str(source).unwrap();
        config.gamepad.switcher = Some(0x13c);
        let saved = update_preferences(source, &config).unwrap();
        assert_eq!(
            Config::from_toml_str(&saved).unwrap().gamepad.switcher,
            Some(0x13c)
        );
        assert_eq!(
            update_preferences(&saved, &Config::from_toml_str(&saved).unwrap()).unwrap(),
            saved
        );
        config.gamepad.switcher = None;
        let reset = update_preferences(&saved, &config).unwrap();
        assert_eq!(
            Config::from_toml_str(&reset).unwrap().gamepad.switcher,
            None
        );
        assert!(!reset.lines().any(|l| l.starts_with("switcher")), "{reset}");
    }
    #[test]
    fn gamepad_hold_time_round_trips_and_goes_away_when_cleared() {
        let source = include_str!("../../toolboxd/src/default_config.toml");
        let mut config = Config::from_toml_str(source).unwrap();
        assert_eq!(config.gamepad.long_press_ms, None);
        config.gamepad.long_press_ms = Some(700);
        let saved = update_preferences(source, &config).unwrap();
        let loaded = Config::from_toml_str(&saved).unwrap();
        assert_eq!(loaded.gamepad.long_press_ms, Some(700));
        // O tempo do mouse não é tocado.
        assert_eq!(loaded.input.long_press_ms, config.input.long_press_ms);
        assert_eq!(update_preferences(&saved, &loaded).unwrap(), saved);
        // Voltar a herdar tira a chave do arquivo.
        config.gamepad.long_press_ms = None;
        let reset = update_preferences(&saved, &config).unwrap();
        assert_eq!(
            Config::from_toml_str(&reset).unwrap().gamepad.long_press_ms,
            None
        );
        let keys = reset
            .lines()
            .filter(|l| l.starts_with("long_press_ms"))
            .count();
        assert_eq!(keys, 1, "só a chave de [input] fica: {reset}");
    }
    #[test]
    fn gamepad_mouse_and_block_game_survive_the_preferences_round_trip() {
        use toolbox_core::Action;
        use toolbox_core::config::PadMouseBinding as B;
        let source = include_str!("../../toolboxd/src/default_config.toml");
        let mut config = Config::from_toml_str(source).unwrap();
        config.gamepad.block_game = !config.gamepad.block_game;
        let m = &mut config.gamepad.mouse;
        m.toggle = Some(0x13b);
        m.pointer_speed = 2400;
        m.scroll_speed = 1.5;
        m.auto = false;
        m.buttons.insert(0x133, B::Nothing);
        m.buttons.insert(
            0x136,
            B::Key {
                combo: "ctrl+c".into(),
            },
        );
        m.buttons.insert(
            0x137,
            B::Action {
                action: Action::Repeat,
            },
        );
        let saved = update_preferences(source, &config).unwrap();
        let loaded = Config::from_toml_str(&saved).unwrap();
        assert_eq!(loaded.gamepad.mouse, config.gamepad.mouse);
        assert_eq!(loaded.gamepad.block_game, config.gamepad.block_game);
        // Nada mudou: o arquivo fica igual.
        assert_eq!(update_preferences(&saved, &loaded).unwrap(), saved);
        // Voltar ao padrão tira a seção do arquivo.
        config.gamepad.mouse = Default::default();
        let reset = update_preferences(&saved, &config).unwrap();
        assert!(!reset.contains("gamepad.mouse"), "{reset}");
        assert_eq!(
            Config::from_toml_str(&reset).unwrap().gamepad.mouse,
            Default::default()
        );
    }
    #[test]
    fn item_description_roundtrips_and_blank_is_not_written() {
        let source = include_str!("../../toolboxd/src/default_config.toml");
        let mut menu = Config::from_toml_str(source).unwrap().menu;
        menu.items[1].items[2].description = Some("Apaga o que estiver selecionado".into());
        let text = update_config(source, None, Some(&menu), None, None).unwrap();
        let parsed = Config::from_toml_str(&text).unwrap();
        assert_eq!(
            parsed.menu.items[1].items[2].description(),
            "Apaga o que estiver selecionado"
        );
        menu.items[1].items[2].description = None;
        let text = update_config(source, None, Some(&menu), None, None).unwrap();
        assert!(!text.contains("description ="));
    }
    #[test]
    fn menu_roundtrip_preserves_unrelated_comments_and_fields() {
        let source = include_str!("../../toolboxd/src/default_config.toml");
        let original = Config::from_toml_str(source).unwrap();
        let mut menu = original.menu.clone();
        menu.items.swap(0, 1);
        let text = update_config(source, None, Some(&menu), None, None).unwrap();
        let parsed = Config::from_toml_str(&text).unwrap();
        assert_eq!(parsed.menu, menu);
        assert_eq!(parsed.input, original.input);
        assert_eq!(parsed.dictation, original.dictation);
        assert!(text.contains("# Exemplo: excluded_apps"));
        assert_eq!(parsed.theme, original.theme);
    }

    #[test]
    fn reload_uses_existing_protocol_and_checks_socket_permissions() {
        use std::os::unix::net::UnixListener;
        let dir = std::env::temp_dir().join(format!("toolbox-settings-ipc-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("toolbox.sock");
        let listener = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(request_reload(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            assert_eq!(line, "reload\n");
            stream.write_all(b"ok\n").unwrap();
        });
        request_reload(&path).unwrap();
        server.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn window_theme_is_written_under_settings_keeping_comments() {
        let source = include_str!("../../toolboxd/src/default_config.toml");
        let mut config = Config::from_toml_str(source).unwrap();
        config.settings.window_theme = "jellykit".into();
        let text = update_preferences(source, &config).unwrap();
        assert_eq!(
            Config::from_toml_str(&text).unwrap().settings.window_theme,
            "jellykit"
        );
        assert!(text.contains("# Exemplo: excluded_apps"));
        config.settings.window_theme = "seguir".into();
        let again = update_preferences(&text, &config).unwrap();
        assert_eq!(again.matches("window_theme").count(), 1, "{again}");
        config.settings.window_theme = "noturno".into();
        let bare = update_preferences("", &config).unwrap();
        assert!(bare.contains("[settings]"), "{bare}");
        // Legado: qualquer valor é guardado como veio, sem validação.
        config.settings.window_theme = "../fora".into();
        let odd = update_preferences(source, &config).unwrap();
        assert_eq!(
            Config::from_toml_str(&odd).unwrap().settings.window_theme,
            "../fora"
        );
    }

    #[test]
    fn test_theme_file_is_private_and_the_daemon_reply_is_reported() {
        use std::os::unix::net::UnixListener;
        let dir = std::env::temp_dir().join(format!(
            "toolbox-settings-test-theme-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(TEST_THEME_FILE);
        // Um link no lugar é trocado pelo arquivo, nunca seguido.
        let outside = dir.join("fora.toml");
        fs::write(&outside, "intocado").unwrap();
        std::os::unix::fs::symlink(&outside, &file).unwrap();
        write_private(&file, "base = \"toolbox\"\n").unwrap();
        assert_eq!(fs::read_to_string(&outside).unwrap(), "intocado");
        let meta = fs::symlink_metadata(&file).unwrap();
        assert!(meta.file_type().is_file());
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let socket = dir.join("toolbox.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
        let server = std::thread::spawn(move || {
            for reply in [
                "ok\n",
                "erro: tema inválido: x\n",
                "erro: já há um menu aberto\n",
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                assert_eq!(line, "test-theme\n");
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        request_test_theme(&socket).unwrap();
        let error = request_test_theme(&socket).unwrap_err();
        assert_eq!(error.to_string(), "tema inválido: x");
        assert_ne!(error.kind(), io::ErrorKind::ResourceBusy);
        let busy = request_test_theme(&socket).unwrap_err();
        assert_eq!(busy.kind(), io::ErrorKind::ResourceBusy);
        server.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn catalog_skips_invalid_files_and_resolves_user_inheritance() {
        let dir =
            std::env::temp_dir().join(format!("toolbox-settings-catalog-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("valido.toml"),
            "base = 'toolbox'\ntitle = 'Meu tema'\n",
        )
        .unwrap();
        fs::write(dir.join("invalido.toml"), "base = 'inexistente'").unwrap();
        std::os::unix::fs::symlink(dir.join("valido.toml"), dir.join("link.toml")).unwrap();
        let (catalog, rejected) = catalog(&dir).unwrap();
        assert_eq!(rejected, 2);
        assert_eq!(catalog.resolve("valido").unwrap().title, "Meu tema");
        assert_eq!(catalog.names().count(), 12);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn parse_errors_never_include_configuration_content() {
        let error =
            update_config("theme = 'SENTINELA-PRIVADA'\n???", None, None, None, None).unwrap_err();
        assert!(!error.to_string().contains("SENTINELA-PRIVADA"));
    }

    #[test]
    fn symlinked_config_is_written_through_and_backups_are_pruned() {
        let dir =
            std::env::temp_dir().join(format!("toolbox-settings-link-{}", std::process::id()));
        let real = dir.join("dotfiles");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("config.toml"), "# original\n").unwrap();
        let link = dir.join("config.toml");
        std::os::unix::fs::symlink(real.join("config.toml"), &link).unwrap();
        atomic_write(&link, Some("# original\n"), "# novo\n").unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read_to_string(real.join("config.toml")).unwrap(),
            "# novo\n"
        );

        fs::write(real.join("config.toml.bak-notas"), "do usuário").unwrap();
        for stamp in 1..=15u32 {
            fs::write(real.join(format!("config.toml.bak-{stamp}")), "").unwrap();
        }
        prune_backups(&real, "config.toml", BACKUPS_KEPT);
        let mut left: Vec<_> = fs::read_dir(&real)
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.starts_with("config.toml.bak-"))
            .collect();
        left.sort();
        assert!(left.contains(&"config.toml.bak-notas".to_owned()));
        assert!(left.contains(&"config.toml.bak-15".to_owned()));
        assert!(!left.contains(&"config.toml.bak-1".to_owned()));
        // 10 mantidos (o do atomic_write tem o carimbo maior) + o arquivo do usuário.
        assert_eq!(left.len(), BACKUPS_KEPT + 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn atomic_backup_conflict_and_permissions() {
        let dir =
            std::env::temp_dir().join(format!("toolbox-settings-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        atomic_write(&path, None, "# original\n").unwrap();
        atomic_write(&path, Some("# original\n"), "# novo\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "# novo\n");
        let backups: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.toml.bak-")
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            fs::read_to_string(backups[0].path()).unwrap(),
            "# original\n"
        );
        assert!(atomic_write(&path, Some("# original\n"), "erro").is_err());
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;
    #[test]
    fn review_profile_theme_cleanup_preserves_other_comments_and_values() {
        let source = r#"# topo
[[profiles]] # meu perfil
name = "Editor" # nome
apps = ["editor"] # apps
[profiles.menu] # menu
[[profiles.menu.items]] # gaveta
label = "Apps" # rótulo
theme = "meu"
[[profiles.menu.items.items]] # ação
label = "Copiar" # nome da ação
theme = "outro" # tema mantido
action = { type = "keys", combo = "ctrl+c" } # comando
"#;
        let result = clear_profile_theme_references(source, &["meu".into()]).unwrap();
        assert_eq!(result, source.replace("theme = \"meu\"\n", ""));
        assert!(clear_profile_theme_references("profiles = [12]", &["meu".into()]).is_err());
    }

    #[test]
    fn saving_drops_only_the_mode_key() {
        let header = "# minhas notas\n";
        let settings = "favorites = ['text.clean'] # manter\n\n\
                        [behavior]\nsuggestions = false # manter também\n";
        let expected = format!("{header}{settings}");
        let source = format!("{header}modo = 'simples' # estilo antigo\n{settings}");
        let (cfg, warnings) = StudioConfig::parse(&source).unwrap();
        assert!(warnings.is_empty());

        let dir = std::env::temp_dir().join(format!("studio-legacy-mode-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("studio.toml");
        fs::write(&path, &source).unwrap();
        update_studio_window(&path, &source, &cfg, &cfg).unwrap();
        let window = fs::read_to_string(&path).unwrap();
        let page = update_studio(&source, &cfg).unwrap();
        fs::remove_dir_all(dir).unwrap();

        assert_eq!(window, expected, "gravação pela janela");
        assert_eq!(page, expected, "gravação pelas configurações");

        let mut edited = cfg;
        edited.behavior.suggestions = true;
        let saved = update_studio(&source, &edited).unwrap();
        assert_eq!(
            saved,
            expected.replace("suggestions = false", "suggestions = true")
        );
    }

    #[test]
    fn studio_toml_preserves_comments() {
        use toolbox_core::studio::{StudioConfig, ToolRef};
        let source = "# meus ajustes do Estúdio\n\
favorites = [\"text.clean\"] # a primeira\n\
\n\
[behavior]\n\
# sem sugestões\n\
suggestions = false\n";
        let (mut cfg, warnings) = StudioConfig::parse(source).unwrap();
        assert!(warnings.is_empty());
        cfg.favorites.push(ToolRef("text.case#camel".into()));
        cfg.behavior.copy_and_close = false;
        let text = update_studio(source, &cfg).unwrap();
        assert!(text.contains("# meus ajustes do Estúdio"), "{text}");
        assert!(text.contains("# a primeira"), "{text}");
        assert!(text.contains("# sem sugestões"), "{text}");
        assert_eq!(StudioConfig::parse(&text).unwrap().0, cfg);
        // Sem mudança, o texto volta igual.
        assert_eq!(update_studio(&text, &cfg).unwrap(), text);
    }
    #[test]
    fn snippet_config_round_trip_keeps_comments() {
        let source = "# topo\n[[snippets]]\n# minha frase\nname = \"Oi\"\ntext = \"olá\"\n";
        let mut config = Config::from_toml_str(source).unwrap();
        config.snippets[0].text = "olá!\n{data}".into();
        config.snippets.push(toolbox_core::snippets::Snippet {
            name: "Nova".into(),
            text: "x".into(),
        });
        let out = update_preferences(source, &config).unwrap();
        assert!(
            out.contains("# topo") && out.contains("# minha frase"),
            "{out}"
        );
        assert_eq!(
            Config::from_toml_str(&out).unwrap().snippets,
            config.snippets
        );
        config.snippets.clear();
        let empty = update_preferences(&out, &config).unwrap();
        assert!(Config::from_toml_str(&empty).unwrap().snippets.is_empty());
        config.snippets.push(toolbox_core::snippets::Snippet {
            name: "De volta".into(),
            text: "y".into(),
        });
        let back = update_preferences(&empty, &config).unwrap();
        assert_eq!(
            Config::from_toml_str(&back).unwrap().snippets,
            config.snippets
        );
        // Sem mexer nas frases, os exemplos não são gravados no arquivo.
        let untouched = update_preferences("", &Config::default()).unwrap();
        assert!(!untouched.contains("snippets"), "{untouched}");
    }
    #[test]
    fn preview_switch_is_saved_only_when_changed() {
        let mut config = Config::default();
        let untouched = update_preferences("", &config).unwrap();
        assert!(!untouched.contains("text_ai"), "{untouched}");
        config.text_ai.preview = true;
        let on = update_preferences("# topo\n", &config).unwrap();
        assert!(Config::from_toml_str(&on).unwrap().text_ai.preview, "{on}");
        config.text_ai.preview = false;
        let off = update_preferences(&on, &config).unwrap();
        assert!(!Config::from_toml_str(&off).unwrap().text_ai.preview);
    }

    #[test]
    fn window_to_mouse_monitor_is_saved_keeping_comments() {
        let source = "[input] # entrada\nlong_press_ms = 250 # tempo\n";
        let mut config = Config::from_toml_str(source).unwrap();
        config.input.window_to_mouse_monitor = true;
        let on = update_preferences(source, &config).unwrap();
        assert!(on.contains("# entrada") && on.contains("# tempo"), "{on}");
        assert!(
            Config::from_toml_str(&on)
                .unwrap()
                .input
                .window_to_mouse_monitor
        );
        config.input.window_to_mouse_monitor = false;
        let off = update_preferences(&on, &config).unwrap();
        assert!(
            !Config::from_toml_str(&off)
                .unwrap()
                .input
                .window_to_mouse_monitor
        );
    }

    #[test]
    fn save_roles_and_named_menus_keeps_comments() {
        use toolbox_core::config::ButtonRole;
        use toolbox_core::{Action, Menu, MenuItem};

        let source = r#"# topo do arquivo
[input] # entrada
long_press_ms = 250

[buttons.back] # botão de trás
type = "radial_menu" # papel de trás
theme = "toolbox" # tema de trás

[buttons.forward] # botão da frente
type = "dictation" # papel da frente

[menus.outro] # menu preservado
[[menus.outro.items]]
label = "Colar" # item preservado
action = { type = "keys", combo = "ctrl+v" }
"#;
        let mut config = Config::from_toml_str(source).unwrap();
        // 1. Botão da frente ganha menu próprio [menus.frente] vazio; botão de trás vira atalho.
        config.buttons.back = ButtonRole::Action {
            action: Action::Keys {
                combo: "Alt+Tab".into(),
            },
        };
        config.buttons.forward = ButtonRole::RadialMenu {
            menu: Some("frente".into()),
        };
        config.menus.insert("frente".into(), Menu::default());

        let saved = update_preferences(source, &config).unwrap();
        for comment in [
            "# topo do arquivo",
            "# entrada",
            "# botão de trás",
            "# papel de trás",
            "# tema de trás",
            "# botão da frente",
            "# papel da frente",
            "# menu preservado",
            "# item preservado",
        ] {
            assert!(
                saved.contains(comment),
                "comentário perdido {comment}:\n{saved}"
            );
        }
        assert_eq!(
            Config::from_toml_str(&saved).unwrap(),
            config,
            "round-trip 1 falhou:\n{saved}"
        );

        // 2. Adiciona item em [menus.frente] e troca botão de trás para outra ação (sem menu/mode).
        config
            .menus
            .get_mut("frente")
            .unwrap()
            .items
            .push(MenuItem {
                label: "Copiar".into(),
                icon: Some("edit-copy".into()),
                action: Some(Action::Keys {
                    combo: "ctrl+c".into(),
                }),
                items: Vec::new(),
                description: None,
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            });
        config.buttons.back = ButtonRole::Action {
            action: Action::Screenshot {
                region: true,
                directory: None,
            },
        };
        let saved2 = update_preferences(&saved, &config).unwrap();
        assert!(saved2.contains("# topo do arquivo"), "{saved2}");
        assert!(saved2.contains("# menu preservado"), "{saved2}");
        assert!(saved2.contains("# item preservado"), "{saved2}");
        assert_eq!(
            Config::from_toml_str(&saved2).unwrap(),
            config,
            "round-trip 2 falhou:\n{saved2}"
        );

        // 3. Volta botão da frente para atalho: chave `menu` deve sumir de [buttons.forward].
        config.buttons.forward = ButtonRole::Action {
            action: Action::Keys {
                combo: "Meta+D".into(),
            },
        };
        let saved3 = update_preferences(&saved2, &config).unwrap();
        assert!(saved3.contains("# botão da frente"), "{saved3}");
        assert_eq!(
            Config::from_toml_str(&saved3).unwrap(),
            config,
            "round-trip 3 falhou:\n{saved3}"
        );
    }

    #[test]
    fn rewriting_named_menu_keeps_item_array_comments() {
        use toolbox_core::{Action, MenuItem};

        let source = r#"# menu do botão da frente
[[menus.frente.items]]
label = "Gaveta"
# comentário do subitem
[[menus.frente.items.items]]
label = "Captura"
theme = "pixel"
action = { type = "screenshot", region = true }
"#;
        let mut config = Config::from_toml_str(source).unwrap();
        config
            .menus
            .get_mut("frente")
            .unwrap()
            .items
            .push(MenuItem {
                label: "Copiar".into(),
                icon: Some("edit-copy".into()),
                action: Some(Action::Keys {
                    combo: "ctrl+c".into(),
                }),
                items: Vec::new(),
                description: None,
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            });
        let saved = update_preferences(source, &config).unwrap();
        assert!(saved.contains("# menu do botão da frente"), "{saved}");
        assert!(saved.contains("# comentário do subitem"), "{saved}");
        assert!(!saved.contains("[menus.frente]\n"), "{saved}");
        assert_eq!(Config::from_toml_str(&saved).unwrap(), config, "{saved}");
    }
}
