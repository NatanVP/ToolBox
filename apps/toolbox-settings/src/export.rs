//! Pacote TOML validado antes de qualquer alteração no destino.
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};
use toolbox_core::{Config, ThemeCatalog};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

/// Ancestrais podem ser links (dotfiles); só o componente final é recusado.
fn safe_path(path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(invalid("Use um caminho absoluto"));
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(invalid("Link simbólico recusado")),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}
fn read(path: &Path, limit: u64) -> io::Result<String> {
    safe_path(path)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > limit {
        return Err(invalid("Arquivo inválido ou grande demais"));
    }
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text)?;
    if text.len() as u64 > limit {
        return Err(invalid("Arquivo grande demais"));
    }
    Ok(text)
}

fn validate(config: &str, themes: &BTreeMap<String, String>) -> io::Result<Config> {
    let config = Config::from_toml_str(config).map_err(invalid)?;
    if themes.len() > 64 {
        return Err(invalid("Máximo de 64 temas"));
    }
    let mut catalog = ThemeCatalog::new();
    for (name, source) in toolbox_radial::BUILTIN_THEMES {
        catalog.add_builtin(name, source).map_err(invalid)?;
    }
    for (name, source) in themes {
        if !toolbox_core::theme::is_valid_theme_name(name) || source.len() > 65536 {
            return Err(invalid("Nome ou tamanho de tema inválido"));
        }
    }
    let errors = catalog.add_user_files(themes.iter().map(|(n, s)| (n.as_str(), s.as_str())));
    if !errors.is_empty() {
        return Err(invalid(format!("Temas inválidos: {errors:?}")));
    }
    for name in themes.keys() {
        catalog.resolve(name).map_err(invalid)?;
    }
    for (field, name) in config.referenced_themes() {
        catalog
            .resolve(name)
            .map_err(|e| invalid(format!("{field}: {e}")))?;
    }
    Ok(config)
}

/// Exporta a configuração inteira e os arquivos originais dos temas do usuário.
pub fn export_file(path: &Path, config: &Config, themes_dir: &Path) -> io::Result<Vec<String>> {
    safe_path(path)?;
    let mut rejected = Vec::new();
    let mut themes = BTreeMap::new();
    let resolved = match fs::canonicalize(themes_dir) {
        Ok(path) => path,
        Err(e) if e.kind() == io::ErrorKind::NotFound => themes_dir.to_owned(),
        Err(e) => return Err(e),
    };
    let themes_dir = resolved.as_path();
    match fs::read_dir(themes_dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                let file = entry.path();
                if file.extension().is_some_and(|ext| ext == "toml") {
                    let Some(name) = file.file_stem().and_then(|s| s.to_str()) else {
                        rejected.push(entry.file_name().to_string_lossy().into_owned());
                        continue;
                    };
                    match read(&file, 65536) {
                        Ok(source) if toolbox_core::theme::is_valid_theme_name(name) => {
                            themes.insert(name.to_owned(), source);
                        }
                        _ => {
                            rejected.push(entry.file_name().to_string_lossy().into_owned());
                        }
                    }
                    if themes.len() > 64 {
                        return Err(invalid("Máximo de 64 temas"));
                    }
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let catalog = crate::storage::catalog(themes_dir)?.0;
    themes.retain(|name, _| {
        // Entram os temas do usuário e os prontos alterados.
        let own = catalog.override_of(name).is_some()
            || catalog.names().any(|(key, origin)| {
                key == name && origin == toolbox_core::theme::ThemeOrigin::User
            });
        if !own || catalog.resolve(name).is_err() {
            rejected.push(format!("{name}.toml"));
            false
        } else {
            true
        }
    });
    // O catálogo já resolveu heranças; a validação abaixo confere referências do pacote.
    let config = toml::to_string_pretty(config).map_err(invalid)?;
    validate(&config, &themes)?;
    let mut table = toml::Table::new();
    table.insert("config".into(), toml::Value::String(config));
    table.insert(
        "themes".into(),
        toml::Value::Table(
            themes
                .into_iter()
                .map(|(n, s)| (n, toml::Value::String(s)))
                .collect(),
        ),
    );
    let source = toml::to_string_pretty(&table).map_err(invalid)?;
    if source.len() as u64 > MAX_BYTES {
        return Err(invalid("Pacote grande demais"));
    }
    // Não sobrescreve um arquivo existente por acidente.
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    file.write_all(source.as_bytes())?;
    file.sync_all()?;
    Ok(rejected)
}

/// Valida tudo antes de tocar no destino; atomic_write cria backup de cada substituição.
/// Temas locais adicionais são preservados.
#[derive(Debug, PartialEq)]
pub enum ImportResult {
    ConfirmationRequired(Vec<String>),
    Imported(Box<Config>),
}

/// Lista apenas mudanças de execução e envio; percorre também menus de perfis e gavetas.
fn sensitive_changes(old: &Config, new: &Config) -> io::Result<Vec<String>> {
    fn collect(value: &toml::Value, path: &str, out: &mut BTreeMap<String, String>) {
        match value {
            toml::Value::Table(table) => {
                let action = table.get("type").and_then(toml::Value::as_str);
                if matches!(action, Some("launch" | "open_url")) {
                    out.insert(path.into(), value.to_string());
                }
                for (key, value) in table {
                    let at = format!("{path}.{key}");
                    if (key == "binary" && path == "config.handy") || key == "base_url" {
                        out.insert(at.clone(), value.to_string());
                    }
                    collect(value, &at, out);
                }
            }
            toml::Value::Array(values) => {
                for (i, value) in values.iter().enumerate() {
                    collect(value, &format!("{path}[{i}]"), out);
                }
            }
            _ => (),
        }
    }
    let mut before = BTreeMap::new();
    let mut after = BTreeMap::new();
    collect(
        &toml::Value::try_from(old).map_err(invalid)?,
        "config",
        &mut before,
    );
    collect(
        &toml::Value::try_from(new).map_err(invalid)?,
        "config",
        &mut after,
    );
    let mut result = Vec::new();
    for key in before.keys().chain(after.keys()) {
        if before.get(key) != after.get(key) {
            let line = format!(
                "{key}: {} → {}",
                before.get(key).map(String::as_str).unwrap_or("ausente"),
                after.get(key).map(String::as_str).unwrap_or("removido")
            );
            if !result.contains(&line) {
                result.push(line);
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
pub(crate) fn import_file(
    path: &Path,
    config_path: &Path,
    confirmed: bool,
) -> io::Result<ImportResult> {
    import_file_checking(path, config_path, |_| confirmed)
}

fn import_file_checking(
    path: &Path,
    config_path: &Path,
    confirmed: impl FnOnce(&[String]) -> bool,
) -> io::Result<ImportResult> {
    let source = read(path, MAX_BYTES)?;
    let mut table: toml::Table = toml::from_str(&source).map_err(invalid)?;
    let config = table
        .remove("config")
        .and_then(|v| v.as_str().map(str::to_owned))
        .ok_or_else(|| invalid("Pacote sem configuração"))?;
    let theme_table = table
        .remove("themes")
        .and_then(|v| v.as_table().cloned())
        .ok_or_else(|| invalid("Pacote sem temas"))?;
    if !table.is_empty() {
        return Err(invalid("Campos desconhecidos no pacote"));
    }
    let themes = theme_table
        .into_iter()
        .map(|(n, v)| {
            v.as_str()
                .map(|s| (n, s.to_owned()))
                .ok_or_else(|| invalid("Tema deve ser texto TOML"))
        })
        .collect::<io::Result<BTreeMap<_, _>>>()?;
    let parsed = validate(&config, &themes)?;
    let base = fs::canonicalize(
        config_path
            .parent()
            .ok_or_else(|| invalid("Pasta base ausente"))?,
    )?;
    let target = base.join("config.toml");
    let resolved = if target.is_symlink() {
        fs::canonicalize(&target)?
    } else {
        target
    };
    let config_path = resolved.as_path();
    let current = crate::storage::read_config(config_path)?;
    let old =
        Config::from_toml_str(&current).map_err(|_| invalid("Configuração atual inválida"))?;
    let changes = sensitive_changes(&old, &parsed)?;
    if !changes.is_empty() && !confirmed(&changes) {
        return Ok(ImportResult::ConfirmationRequired(changes));
    }
    let dir = base.join("themes");
    // Lê e verifica todos os destinos antes de iniciar backups ou gravações.
    let existing = |path: &Path| -> io::Result<Option<String>> {
        safe_path(path)?;
        match read(path, MAX_BYTES) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    };
    let old_config = existing(config_path)?;
    let mut writes = Vec::new();
    for (name, source) in themes {
        let target = dir.join(format!("{name}.toml"));
        let old = existing(&target)?;
        writes.push((target, old, source));
    }
    // Revalida e mantém as versões anteriores para desfazer uma gravação parcial.
    let mut completed: Vec<(std::path::PathBuf, Option<String>, String)> = Vec::new();
    writes.push((config_path.to_owned(), old_config, config));
    for (target, old, _) in &writes {
        safe_path(target)?;
        if existing(target)? != *old {
            return Err(invalid("Destino mudou externamente"));
        }
    }
    for (target, old, source) in writes {
        if let Err(error) = safe_path(&target).and_then(|()| {
            crate::storage::atomic_write_destination(&target, old.as_deref(), &source)
        }) {
            for (target, old, written) in completed.into_iter().rev() {
                let rollback = match old {
                    Some(old) => {
                        crate::storage::atomic_write_destination(&target, Some(&written), &old)
                    }
                    None => fs::remove_file(&target),
                };
                if let Err(rollback) = rollback {
                    return Err(invalid(format!("{error}; falha ao desfazer: {rollback}")));
                }
            }
            return Err(error);
        }
        completed.push((target, old, source));
    }
    Ok(ImportResult::Imported(Box::new(parsed)))
}

/// O formulário do Backup mantém a lista de mudanças aguardando aprovação.
#[derive(Debug)]
pub struct TransferUi {
    path: String,
    status: String,
    changes: Vec<String>,
    confirmed: bool,
    discard_confirmed: bool,
    error: bool,
}

impl Default for TransferUi {
    fn default() -> Self {
        let path = std::env::var_os("HOME")
            .map(|home| {
                Path::new(&home)
                    .join("toolbox-config.toml")
                    .to_string_lossy()
                    .into_owned()
            })
            .unwrap_or_default();
        Self {
            path,
            status: String::new(),
            changes: Vec::new(),
            confirmed: false,
            discard_confirmed: false,
            error: false,
        }
    }
}

impl TransferUi {
    /// Retorna true apenas quando uma importação foi concluída. O chamador deve reler
    /// o texto original e o catálogo e solicitar a recarga do daemon nesse caso.
    pub fn ui(
        &mut self,
        ui: &mut eframe::egui::Ui,
        source: &str,
        pending: bool,
        config_path: &Path,
    ) -> bool {
        use crate::{widgets, widgets_shell, window_style};
        use eframe::egui;

        let p = window_style::current();
        let mut imported = false;
        widgets_shell::group(ui, "Cópia de segurança", |ui| {
            ui.colored_label(
                p.muted,
                egui::RichText::new(
                    "Exportar e importar — configuração inteira e temas do usuário (.toml)",
                )
                .size(12.0),
            );
            ui.add_space(8.0);
            let caption = ui.label("Arquivo");
            if widgets::text_field(
                ui,
                egui::TextEdit::singleline(&mut self.path)
                    .hint_text("Caminho absoluto do arquivo .toml")
                    .desired_width(f32::INFINITY)
                    .min_size(egui::vec2(0.0, 36.0)),
            )
            .labelled_by(caption.id)
            .changed()
            {
                self.changes.clear();
                self.confirmed = false;
                self.discard_confirmed = false;
                self.status.clear();
            }
            if pending {
                ui.colored_label(
                    p.muted,
                    egui::RichText::new("Alterações pendentes não entram na exportação.")
                        .size(12.0),
                );
                widgets::switch(
                    ui,
                    &mut self.discard_confirmed,
                    "Descartar alterações pendentes ao importar",
                    None,
                );
            } else {
                self.discard_confirmed = false;
            }
            ui.add_space(8.0);
            let (export, import) = ui.columns_const(|[left, right]| {
                let export =
                    widgets::action_button(left, "Exportar", false, left.available_width())
                        .clicked();
                let import = right
                    .add_enabled_ui(!pending || self.discard_confirmed, |ui| {
                        widgets::action_button(ui, "Importar", false, ui.available_width())
                    })
                    .inner
                    .clicked();
                (export, import)
            });
            if export || import {
                let path = Path::new(&self.path);
                if export {
                    self.changes.clear();
                    self.confirmed = false;
                    let result = Config::from_toml_str(source)
                        .map_err(|_| invalid("Configuração salva inválida"))
                        .and_then(|config| {
                            export_file(path, &config, &config_path.with_file_name("themes"))
                        });
                    self.error = result.is_err();
                    self.status = match result {
                        Ok(rejected) => format!(
                            "Configuração exportada. Temas recusados: {}",
                            rejected.join(", ")
                        ),
                        Err(e) => format!("Não foi possível exportar: {e}"),
                    };
                } else {
                    let result = import_file_checking(path, config_path, |changes| {
                        self.confirmed && self.changes == changes
                    });
                    self.confirmed = false;
                    self.changes.clear();
                    self.error = result.is_err();
                    self.status = match result {
                        Ok(ImportResult::ConfirmationRequired(changes)) => {
                            self.changes = changes;
                            String::new()
                        }
                        Ok(ImportResult::Imported(_)) => {
                            self.discard_confirmed = false;
                            imported = true;
                            "Configuração importada; backups criados para os arquivos substituídos."
                                .into()
                        }
                        Err(e) => format!("Não foi possível importar: {e}"),
                    };
                }
                ui.ctx().request_repaint();
            }
            if !self.changes.is_empty() {
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke(egui::Stroke::new(1.0, p.danger_text))
                    .corner_radius(8)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.colored_label(p.danger_text, egui::RichText::new("Confirme antes de importar:").strong());
                        widgets::switch(ui, &mut self.confirmed, "Confirmo as mudanças de comandos, URLs, binário e provedores listadas abaixo", None);
                        for change in &self.changes {
                            ui.add(egui::Label::new(change).wrap());
                        }
                    });
            }
            if !self.status.is_empty() {
                ui.colored_label(
                    if self.error { p.danger_text } else { p.muted },
                    &self.status,
                );
            }
        });
        imported
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dir() -> std::path::PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("toolbox-transfer-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }
    #[test]
    fn backup_confirmation_only_with_list() {
        use crate::{ui_test, window_style};

        let confirmation =
            "Confirmo as mudanças de comandos, URLs, binário e provedores listadas abaixo";
        for palette in [window_style::TOOLBOX, window_style::BEGE] {
            let dir = dir();
            let target = dir.join("config.toml");
            let source = "# original";
            fs::write(&target, source).unwrap();
            let package = dir.join("backup.toml");
            let mut config = Config::default();
            config.handy.binary = "handy-alternativo".into();
            export_file(&package, &config, &dir.join("themes")).unwrap();
            let ctx = ui_test::context();
            let mut transfer = TransferUi {
                path: package.to_string_lossy().into_owned(),
                ..TransferUi::default()
            };
            let mut frame = |events| {
                ui_test::frame(&ctx, 600.0, events, |ui| {
                    window_style::set_current(ui.ctx(), palette);
                    transfer.ui(ui, source, false, &target);
                })
            };
            frame(vec![]);
            let out = frame(vec![]);
            assert!(ui_test::node(&out, confirmation).is_none());
            ui_test::click(ui_test::bounds(&out, "Importar").center(), &mut frame);
            let out = frame(vec![]);
            assert!(ui_test::texts(&out).any(|t| t.galley.text().contains("handy-alternativo")));
            assert_eq!(fs::read_to_string(&target).unwrap(), source);
            ui_test::click(ui_test::bounds(&out, confirmation).center(), &mut frame);

            // Uma troca no mesmo caminho exige nova aprovação da lista atual.
            config.handy.binary = "handy-trocado".into();
            fs::remove_file(&package).unwrap();
            export_file(&package, &config, &dir.join("themes")).unwrap();
            let out = frame(vec![]);
            ui_test::click(ui_test::bounds(&out, "Importar").center(), &mut frame);
            let out = frame(vec![]);
            assert!(ui_test::texts(&out).any(|t| t.galley.text().contains("handy-trocado")));
            assert_eq!(fs::read_to_string(&target).unwrap(), source);
            ui_test::click(ui_test::bounds(&out, confirmation).center(), &mut frame);
            let out = frame(vec![]);
            ui_test::click(ui_test::bounds(&out, "Importar").center(), &mut frame);
            let out = frame(vec![]);
            assert!(ui_test::node(&out, confirmation).is_none());
            assert_eq!(
                Config::from_toml_str(&fs::read_to_string(&target).unwrap())
                    .unwrap()
                    .handy
                    .binary,
                "handy-trocado"
            );
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn failed_config_write_rolls_back_themes() {
        let dir = dir();
        let themes = dir.join("source-themes");
        fs::create_dir(&themes).unwrap();
        fs::write(themes.join("meu.toml"), "base = 'toolbox'").unwrap();
        let package = dir.join("package.toml");
        export_file(&package, &Config::default(), &themes).unwrap();
        let destination = dir.join("destination");
        fs::create_dir_all(destination.join("themes")).unwrap();
        let target = destination.join("config.toml");
        fs::write(&target, "# original").unwrap();
        fs::write(destination.join("themes/meu.toml"), "# tema anterior").unwrap();
        // Impede só a gravação final, depois de o tema ter sido substituído.
        fs::create_dir(destination.join(".settings-write.lock")).unwrap();
        assert!(import_file(&package, &target, true).is_err());
        assert_eq!(
            fs::read_to_string(destination.join("themes/meu.toml")).unwrap(),
            "# tema anterior"
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "# original");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn import_refuses_theme_file_link() {
        let dir = dir();
        let themes = dir.join("themes");
        fs::create_dir(&themes).unwrap();
        fs::write(themes.join("meu.toml"), "base = 'toolbox'").unwrap();
        let package = dir.join("package.toml");
        export_file(&package, &Config::default(), &themes).unwrap();
        let target = dir.join("config.toml");
        fs::write(&target, "# original").unwrap();
        fs::remove_file(themes.join("meu.toml")).unwrap();
        std::os::unix::fs::symlink(&target, themes.join("meu.toml")).unwrap();
        assert!(import_file(&package, &target, true).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "# original");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn export_skips_bad_local_files_and_names_them() {
        let dir = dir();
        let themes = dir.join("themes");
        fs::create_dir(&themes).unwrap();
        for (name, source) in [
            ("Meu", "base = 'toolbox'"),
            ("quebrado", "???"),
            ("toolbox", "base = 'toolbox'"),
        ] {
            fs::write(themes.join(format!("{name}.toml")), source).unwrap();
        }
        fs::write(themes.join("grande.toml"), " ".repeat(65537)).unwrap();
        fs::write(themes.join("bom.toml"), "base = 'toolbox'").unwrap();
        std::os::unix::fs::symlink(themes.join("bom.toml"), themes.join("link.toml")).unwrap();
        let rejected = export_file(&dir.join("package.toml"), &Config::default(), &themes).unwrap();
        for name in ["Meu", "quebrado", "grande", "link"] {
            assert!(rejected.contains(&format!("{name}.toml")), "{name}");
        }
        // Com o nome de um tema pronto, o arquivo é a alteração dele e vai no pacote.
        assert!(!rejected.contains(&"toolbox.toml".to_owned()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sensitive_summary_covers_commands_urls_and_remote_providers() {
        let old = Config::default();
        let mut new = old.clone();
        new.menu.items[0].action = Some(toolbox_core::Action::Launch {
            command: vec!["programa".into(), "argumento".into()],
        });
        new.menu.items[0].items.clear();
        new.menu.items[1].action = Some(toolbox_core::Action::OpenUrl {
            url: "https://example.org".into(),
        });
        new.menu.items[1].items.clear();
        let text = toml::to_string(&new).unwrap()
            + "\n[dictation.providers.remoto]\nkind = 'ollama'\nconsent = true\nbase_url = 'https://example.org'\nmodel = 'modelo'\n";
        let new = Config::from_toml_str(&text).unwrap();
        let summary = sensitive_changes(&old, &new).unwrap().join("\n");
        for field in [
            "programa",
            "argumento",
            "open_url",
            "base_url",
            "https://example.org",
        ] {
            assert!(summary.contains(field), "{field}");
        }
    }

    #[test]
    fn sensitive_import_requires_confirmation_before_writing() {
        let dir = dir();
        let target = dir.join("config.toml");
        let original = toml::to_string(&Config::default()).unwrap();
        fs::write(&target, &original).unwrap();
        let mut changed = Config::default();
        changed.handy.binary = "/tmp/outro-handy".into();
        let package = dir.join("package.toml");
        export_file(&package, &changed, &dir.join("empty")).unwrap();
        let ImportResult::ConfirmationRequired(summary) =
            import_file(&package, &target, false).unwrap()
        else {
            panic!("faltou confirmação")
        };
        assert!(
            summary
                .iter()
                .any(|s| s.contains("handy.binary") && s.contains("outro-handy"))
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), original);
        assert!(matches!(
            import_file(&package, &target, true).unwrap(),
            ImportResult::Imported(_)
        ));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn package_limits_reserved_names_missing_themes_and_follow() {
        let config = toml::to_string(&Config::default()).unwrap();
        let mut themes = BTreeMap::new();
        themes.insert("toolbox".into(), "???".into());
        assert!(validate(&config, &themes).is_err());
        themes.clear();
        themes.insert("grande".into(), " ".repeat(65537));
        assert!(validate(&config, &themes).is_err());
        themes = (0..65)
            .map(|i| (format!("tema-{i}"), "base = 'toolbox'".into()))
            .collect();
        assert!(validate(&config, &themes).is_err());
        assert!(validate("theme = 'ausente'", &BTreeMap::new()).is_err());
        assert!(validate("[settings]\nwindow_theme = 'seguir'", &BTreeMap::new()).is_ok());
    }

    #[test]
    fn legacy_window_theme_never_blocks_export_or_import() {
        // A janela tem visual fixo: o nome antigo não precisa existir, nem ter formato válido.
        for legacy in ["tema-que-sumiu", ""] {
            let source = format!("[settings]\nwindow_theme = '{legacy}'\n");
            assert!(validate(&source, &BTreeMap::new()).is_ok(), "{legacy:?}");
            let dir = dir();
            let config = Config::from_toml_str(&source).unwrap();
            let package = dir.join("export.toml");
            assert_eq!(
                export_file(&package, &config, &dir.join("themes")).unwrap(),
                Vec::<String>::new()
            );
            let target = dir.join("dest/config.toml");
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(&target, "theme = \"toolbox\"").unwrap();
            let ImportResult::Imported(imported) = import_file(&package, &target, true).unwrap()
            else {
                panic!("{legacy:?}: importar pediu confirmação");
            };
            assert_eq!(imported.settings.window_theme, legacy);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn roundtrip_and_backup() {
        let dir = dir();
        let themes = dir.join("themes");
        fs::create_dir(&themes).unwrap();
        let theme = "base = \"toolbox\"\n";
        fs::write(themes.join("meu.toml"), theme).unwrap();
        let config =
            Config::from_toml_str("theme = \"meu\"\nrespect_reduced_motion = false").unwrap();
        let package = dir.join("export.toml");
        export_file(&package, &config, &themes).unwrap();
        let target = dir.join("dest/config.toml");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, "theme = \"toolbox\"").unwrap();
        let destination_themes = target.with_file_name("themes");
        fs::create_dir(&destination_themes).unwrap();
        fs::write(destination_themes.join("meu.toml"), "# antigo").unwrap();
        assert_eq!(
            import_file(&package, &target, true).unwrap(),
            ImportResult::Imported(Box::new(config))
        );
        assert_eq!(
            read(&target.with_file_name("themes").join("meu.toml"), MAX_BYTES).unwrap(),
            theme
        );
        assert!(fs::read_dir(&destination_themes).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("meu.toml.bak-")
        }));
        assert!(fs::read_dir(target.parent().unwrap()).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("config.toml.bak-")
        }));
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn import_follows_config_and_ancestor_links() {
        let dir = dir();
        let package = dir.join("export.toml");
        export_file(&package, &Config::default(), &dir.join("empty")).unwrap();
        let outside = dir.join("outside");
        fs::create_dir(&outside).unwrap();
        let original = outside.join("config.toml");
        fs::write(&original, "# intacto").unwrap();
        let link = dir.join("config.toml");
        std::os::unix::fs::symlink(&original, &link).unwrap();
        assert!(import_file(&package, &link, true).is_ok());
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("themes")).unwrap();
        assert!(import_file(&package, &link, true).is_ok());
        assert!(link.exists());
        assert!(Config::from_toml_str(&fs::read_to_string(&original).unwrap()).is_ok());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_malicious_large_and_symlink_leave_destination_untouched() {
        let dir = dir();
        let target = dir.join("config.toml");
        fs::write(&target, "# intacto").unwrap();
        let package = dir.join("bad.toml");
        for text in [
            "inválido",
            "config = 'theme = \"toolbox\"'\n[themes]\n'../fora' = 'base = \"toolbox\"'",
            "config = 'motion_intensity = \"inválido\"'\n[themes]",
        ] {
            fs::write(&package, text).unwrap();
            assert!(import_file(&package, &target, true).is_err());
            assert_eq!(fs::read_to_string(&target).unwrap(), "# intacto");
        }
        fs::File::create(&package)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert!(import_file(&package, &target, true).is_err());
        let link = dir.join("link.toml");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(import_file(&link, &target, true).is_err());
        assert!(export_file(&link, &Config::default(), &dir.join("themes")).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        fs::remove_dir_all(dir).unwrap();
    }
}
