//! Resolução sob demanda de metadados de `.desktop` (nome localizado e ícone) a partir do
//! `desktopFileName` ou `app_id` de uma janela aberta (Leva 3b, Task 12).
//!
//! Teste manual (ponte KWin + resolução real):
//! ```bash
//! timeout 15 cargo test -p toolbox-linux kwin::tests::live_list_windows -- --ignored --exact --nocapture
//! ```
//!
//! Sem vigiar pastas: cada arquivo `.desktop` só é lido quando o seletor radial pede um app que
//! ainda não está no cache (até [`CACHE_MAX`] entradas).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use toolbox_core::window_switcher::{AppMeta, OpenWindow, fallback_app_name};

/// Maior `.desktop` lido (os reais têm poucos KiB).
const MAX_DESKTOP_BYTES: u64 = 256 * 1024;
/// Limite de entradas no cache em memória.
const CACHE_MAX: usize = 256;

/// Cache sob demanda de `desktopFileName` / `app_id` → nome e ícone do app.
#[derive(Debug)]
pub struct DesktopAppCache {
    dirs: Vec<PathBuf>,
    locales: Vec<String>,
    cache: HashMap<String, Option<AppMeta>>,
}

impl Default for DesktopAppCache {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopAppCache {
    /// Pastas XDG `applications` (usuário primeiro) e locale atual do ambiente.
    pub fn new() -> Self {
        let var = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(var);
        Self::with_dirs(
            xdg_application_dirs(
                var("XDG_DATA_HOME").as_deref(),
                var("HOME").as_deref(),
                var("XDG_DATA_DIRS").as_deref(),
            ),
            parse_locales(&locale.unwrap_or_default()),
        )
    }

    pub fn with_dirs(dirs: Vec<PathBuf>, locales: Vec<String>) -> Self {
        Self {
            dirs,
            locales,
            cache: HashMap::new(),
        }
    }

    /// Resolve o nome amigável e o ícone de `window`, usando `.desktop` em cache ou fallback.
    pub fn resolve(&mut self, window: &OpenWindow) -> AppMeta {
        let key = cache_key(&window.desktop_file, &window.app_id);
        if !key.is_empty()
            && let Some(cached) = self.cache.get(&key)
        {
            return cached
                .clone()
                .unwrap_or_else(|| fallback_meta(&window.desktop_file, &window.app_id));
        }

        let found = self
            .lookup(&window.desktop_file)
            .or_else(|| self.lookup(&window.app_id));

        if !key.is_empty() {
            if self.cache.len() >= CACHE_MAX {
                self.cache.clear();
            }
            self.cache.insert(key, found.clone());
        }

        found.unwrap_or_else(|| fallback_meta(&window.desktop_file, &window.app_id))
    }

    fn lookup(&self, raw: &str) -> Option<AppMeta> {
        let raw = raw.trim();
        if raw.is_empty() || raw.contains('\0') {
            return None;
        }
        let path = Path::new(raw);
        if path.is_absolute() {
            if raw.ends_with(".desktop") {
                return read_desktop_meta(path, &self.locales);
            }
            return None;
        }
        if !safe_desktop_name(raw) {
            return None;
        }
        let stem = raw.strip_suffix(".desktop").unwrap_or(raw);
        let lower = stem.to_ascii_lowercase();
        let candidates: Vec<String> = if lower == stem {
            vec![format!("{stem}.desktop")]
        } else {
            vec![format!("{stem}.desktop"), format!("{lower}.desktop")]
        };
        for dir in &self.dirs {
            for file in &candidates {
                if let Some(meta) = read_desktop_meta(&dir.join(file), &self.locales) {
                    return Some(meta);
                }
            }
        }
        None
    }
}

fn cache_key(desktop_file: &str, app_id: &str) -> String {
    let d = desktop_file.trim();
    if !d.is_empty() {
        return d.to_ascii_lowercase();
    }
    app_id.trim().to_ascii_lowercase()
}

fn safe_desktop_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('/') && !name.contains("..") && !name.contains('\0')
}

fn fallback_meta(desktop_file: &str, app_id: &str) -> AppMeta {
    let safe_desktop = {
        let d = desktop_file.trim();
        if !d.is_empty() && !d.contains("..") && !d.contains('\0') {
            d
        } else {
            ""
        }
    };
    let icon_raw = if !safe_desktop.is_empty() {
        let file = safe_desktop.rsplit('/').next().unwrap_or(safe_desktop);
        file.strip_suffix(".desktop").unwrap_or(file)
    } else {
        app_id.trim()
    };
    let icon = safe_desktop_name(icon_raw).then(|| icon_raw.to_ascii_lowercase());
    AppMeta {
        name: fallback_app_name(safe_desktop, app_id),
        icon,
    }
}

fn read_desktop_meta(path: &Path, locales: &[String]) -> Option<AppMeta> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_DESKTOP_BYTES {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    if text.len() as u64 > MAX_DESKTOP_BYTES {
        return None;
    }
    parse_desktop_meta(&text, locales)
}

fn parse_desktop_meta(text: &str, locales: &[String]) -> Option<AppMeta> {
    let mut keys: HashMap<&str, &str> = HashMap::new();
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[Desktop Entry]";
        } else if inside
            && !line.starts_with('#')
            && let Some((key, value)) = line.split_once('=')
        {
            keys.entry(key.trim_end()).or_insert(value.trim_start());
        }
    }
    let name = locales
        .iter()
        .find_map(|loc| keys.get(format!("Name[{loc}]").as_str()))
        .or_else(|| keys.get("Name"))
        .map(|v| unescape_desktop(v))
        .filter(|n| !n.trim().is_empty())?;
    let icon = keys
        .get("Icon")
        .map(|v| unescape_desktop(v))
        .filter(|i| !i.trim().is_empty());
    Some(AppMeta { name, icon })
}

fn unescape_desktop(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}

fn xdg_application_dirs(
    data_home: Option<&str>,
    home: Option<&str>,
    data_dirs: Option<&str>,
) -> Vec<PathBuf> {
    let absolute = |text: &str| Some(PathBuf::from(text)).filter(|p| p.is_absolute());
    let user = data_home
        .and_then(absolute)
        .or_else(|| home.and_then(absolute).map(|h| h.join(".local/share")));
    let data_dirs = data_dirs
        .filter(|d| !d.is_empty())
        .unwrap_or("/usr/local/share:/usr/share");
    user.into_iter()
        .chain(data_dirs.split(':').filter_map(absolute))
        .map(|dir| dir.join("applications"))
        .collect()
}

fn parse_locales(locale: &str) -> Vec<String> {
    let (base, modifier) = match locale.split_once('@') {
        Some((b, m)) => (b, Some(m)),
        None => (locale, None),
    };
    let base = base.split('.').next().unwrap_or_default();
    if matches!(base, "" | "C" | "POSIX") {
        return Vec::new();
    }
    let lang = base.split('_').next().unwrap_or(base);
    let mut out = Vec::new();
    for name in [base, lang] {
        if let Some(m) = modifier {
            out.push(format!("{name}@{m}"));
        }
        out.push(name.to_owned());
    }
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(desktop: &str, app_id: &str) -> OpenWindow {
        OpenWindow {
            id: "{1}".into(),
            app_id: app_id.into(),
            desktop_file: desktop.into(),
            title: "Privado".into(),
            minimized: false,
            active: false,
        }
    }

    #[test]
    fn resolves_localized_name_and_icon_with_user_priority() {
        let dir = tempfile::tempdir().expect("tmp");
        let user = dir.path().join("user");
        let sys = dir.path().join("sys");
        fs::create_dir_all(&user).expect("user");
        fs::create_dir_all(&sys).expect("sys");
        fs::write(
            sys.join("org.kde.konsole.desktop"),
            "[Desktop Entry]\nType=Application\nName=Konsole\nName[pt_BR]=Terminal Konsole\nIcon=utilities-terminal\n",
        )
        .expect("sys desktop");
        fs::write(
            user.join("org.kde.konsole.desktop"),
            "[Desktop Entry]\nType=Application\nName=Meu Terminal\nIcon=meu-terminal\n",
        )
        .expect("user desktop");
        fs::write(
            sys.join("org.kde.dolphin.desktop"),
            "[Desktop Entry]\nType=Application\nName=Dolphin\nName[pt]=Arquivos\nIcon=system-file-manager\n",
        )
        .expect("dolphin");

        let mut cache =
            DesktopAppCache::with_dirs(vec![user, sys], vec!["pt_BR".into(), "pt".into()]);
        let konsole = cache.resolve(&win("org.kde.konsole", "konsole"));
        assert_eq!(konsole.name, "Meu Terminal");
        assert_eq!(konsole.icon.as_deref(), Some("meu-terminal"));

        let dolphin = cache.resolve(&win("org.kde.dolphin", "dolphin"));
        assert_eq!(dolphin.name, "Arquivos");
        assert_eq!(dolphin.icon.as_deref(), Some("system-file-manager"));
    }

    #[test]
    fn falls_back_to_app_id_and_rejects_path_traversal() {
        let dir = tempfile::tempdir().expect("tmp");
        let apps = dir.path().join("applications");
        fs::create_dir_all(&apps).expect("apps");
        fs::write(
            dir.path().join("fora.desktop"),
            "[Desktop Entry]\nName=Fora\nIcon=ruim\n",
        )
        .expect("fora");
        fs::write(
            apps.join("firefox.desktop"),
            "[Desktop Entry]\nName=Firefox\nIcon=firefox-icon\n",
        )
        .expect("ff");

        let mut cache = DesktopAppCache::with_dirs(vec![apps], vec![]);
        // Sem desktopFileName, encontra pelo app_id.
        let ff = cache.resolve(&win("", "Firefox"));
        assert_eq!(ff.name, "Firefox");
        assert_eq!(ff.icon.as_deref(), Some("firefox-icon"));

        // Path traversal não lê arquivo fora da pasta.
        let escaped = cache.resolve(&win("../fora", "seguro"));
        assert_ne!(escaped.name, "Fora");
        assert_ne!(escaped.icon.as_deref(), Some("ruim"));

        // Sem .desktop encontrado, devolve nome e ícone de reserva.
        let unknown = cache.resolve(&win("com.exemplo.app", "app"));
        assert_eq!(unknown.name, "App");
        assert_eq!(unknown.icon.as_deref(), Some("com.exemplo.app"));
    }
}
