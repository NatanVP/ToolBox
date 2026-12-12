//! Apps instalados (`.desktop`) para a seção "Apps instalados" do catálogo da página Menu.
//! As pastas são lidas uma vez ao abrir a seção: nada vigia nem repete a leitura.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, accesskit::Role,
};

use crate::{icon_cache::IconCache, menu_model::fold, window_style};

/// Um app que pode virar um item `launch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    /// ID do Desktop Entry (`kde-konsole.desktop`).
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub command: Vec<String>,
}

/// Maior `.desktop` lido; os reais têm poucos KiB.
const MAX_FILE: u64 = 256 * 1024;
/// Subpastas de `applications` seguidas (também corta ciclos de links).
const MAX_DEPTH: u32 = 4;

/// Separa o valor de `Exec` em argv, sem shell, e tira os códigos de campo. `None` quando a
/// linha não pode ser separada sem adivinhar (aspas simples, escapes soltos, operadores de
/// shell) ou não sobra um executável.
pub fn apps_exec_argv(exec: &str) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut chars = exec.chars().peekable();
    loop {
        while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
        if chars.peek().is_none() {
            break;
        }
        let mut arg = String::new();
        let mut quoted = false;
        let mut in_quotes = false;
        // Código de campo retirado deste argumento (o último visto).
        let mut code = None;
        while let Some(c) = chars.next_if(|c| in_quotes || !matches!(c, ' ' | '\t')) {
            match c {
                '"' => {
                    in_quotes = !in_quotes;
                    quoted = true;
                }
                '\\' if in_quotes => match chars.next()? {
                    next @ ('"' | '`' | '$' | '\\') => arg.push(next),
                    next => arg.extend(['\\', next]),
                },
                '%' => match chars.next()? {
                    '%' => arg.push('%'),
                    next @ ('f' | 'F' | 'u' | 'U' | 'i' | 'c' | 'k' | 'd' | 'D' | 'n' | 'N'
                    | 'v' | 'm') => code = Some(next),
                    _ => return None,
                },
                '\'' | '\\' | '|' | '&' | ';' | '<' | '>' | '`' | '$' if !in_quotes => return None,
                c if c.is_control() => return None,
                c => arg.push(c),
            }
        }
        if in_quotes {
            return None;
        }
        match code {
            // O código era o argumento todo: some. Antes de `%c`, a opção que o receberia
            // some junto, para não engolir o argumento seguinte.
            Some(code) if arg.is_empty() => {
                if code == 'c' && out.len() > 1 && out.last().is_some_and(|a| a.starts_with('-')) {
                    out.pop();
                }
            }
            // `--url=%u` não pode virar `--url=`.
            Some(_) if arg.ends_with('=') => {}
            _ if arg.is_empty() && !quoted => {}
            _ => out.push(arg),
        }
    }
    // Marcadores do Flatpak que ficaram sem nada no meio.
    let mut index = 0;
    while index + 1 < out.len() {
        if matches!(out[index].as_str(), "@@" | "@@u") && out[index + 1] == "@@" {
            out.drain(index..index + 2);
        } else {
            index += 1;
        }
    }
    let program = out.first()?;
    (!program.trim().is_empty() && !program.contains('=')).then_some(out)
}

/// Sufixos de `Name[…]` a tentar para um locale como `pt_BR.UTF-8`, do mais específico.
pub fn apps_locales(locale: &str) -> Vec<String> {
    let (base, modifier) = match locale.split_once('@') {
        Some((base, modifier)) => (base, Some(modifier)),
        None => (locale, None),
    };
    let base = base.split('.').next().unwrap_or_default();
    if matches!(base, "" | "C" | "POSIX") {
        return Vec::new();
    }
    let lang = base.split('_').next().unwrap_or(base);
    let mut out = Vec::new();
    for name in [base, lang] {
        if let Some(modifier) = modifier {
            out.push(format!("{name}@{modifier}"));
        }
        out.push(name.to_owned());
    }
    out.dedup();
    out
}

/// Escapes dos valores do tipo string (`\s`, `\n`, `\t`, `\r`, `\\`).
fn unescape(value: &str) -> String {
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

/// Lê o grupo `[Desktop Entry]`; `None` para o que não deve aparecer na lista no KDE ou não
/// tem como ser aberto.
pub fn apps_parse(id: &str, text: &str, locales: &[String]) -> Option<AppEntry> {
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
    let flag = |key| keys.get(key) == Some(&"true");
    let lists_kde = |value: &str| value.split(';').any(|desktop| desktop == "KDE");
    if keys.get("Type") != Some(&"Application")
        || flag("NoDisplay")
        || flag("Hidden")
        || keys.get("OnlyShowIn").is_some_and(|v| !lists_kde(v))
        || keys.get("NotShowIn").is_some_and(|v| lists_kde(v))
    {
        return None;
    }
    let name = locales
        .iter()
        .find_map(|locale| keys.get(format!("Name[{locale}]").as_str()))
        .or_else(|| keys.get("Name"))
        .map(|value| unescape(value))
        .filter(|name| !name.trim().is_empty())?;
    let mut command = apps_exec_argv(&unescape(keys.get("Exec")?))?;
    // Sem terminal, um app de linha de comando abriria invisível.
    if flag("Terminal") {
        command.splice(0..0, ["konsole".to_owned(), "-e".to_owned()]);
    }
    Some(AppEntry {
        id: id.to_owned(),
        name,
        icon: keys
            .get("Icon")
            .map(|value| unescape(value))
            .filter(|icon| !icon.is_empty()),
        command,
    })
}

/// Pastas `applications` na ordem de prioridade: a do usuário primeiro.
pub fn apps_dirs(
    data_home: Option<&str>,
    home: Option<&str>,
    data_dirs: Option<&str>,
) -> Vec<PathBuf> {
    let absolute = |text: &str| Some(PathBuf::from(text)).filter(|path| path.is_absolute());
    let user = data_home.and_then(absolute).or_else(|| {
        home.and_then(absolute)
            .map(|home| home.join(".local/share"))
    });
    let data_dirs = data_dirs
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or("/usr/local/share:/usr/share");
    user.into_iter()
        .chain(data_dirs.split(':').filter_map(absolute))
        .map(|dir| dir.join("applications"))
        .collect()
}

/// Lê as pastas uma vez. O primeiro arquivo de cada ID vence, mesmo quando é ele que esconde
/// o app. Devolve em ordem alfabética, sem diferenciar acentos.
pub fn apps_scan(dirs: &[PathBuf], locales: &[String]) -> Vec<AppEntry> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        scan_dir(dir, "", 0, locales, &mut seen, &mut out);
    }
    out.sort_by_cached_key(|app| (fold(&app.name), app.id.clone()));
    out
}

fn scan_dir(
    dir: &Path,
    prefix: &str,
    depth: u32,
    locales: &[String],
    seen: &mut HashSet<String>,
    out: &mut Vec<AppEntry>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        // Segue links (os apps Flatpak são links) e nunca abre FIFO nem dispositivo.
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() && depth < MAX_DEPTH {
            let prefix = format!("{prefix}{name}-");
            scan_dir(&path, &prefix, depth + 1, locales, seen, out);
        } else if meta.is_file() && name.ends_with(".desktop") {
            let id = format!("{prefix}{name}");
            if !seen.insert(id.clone()) || meta.len() > MAX_FILE {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path)
                && let Some(app) = apps_parse(&id, &text, locales)
            {
                out.push(app);
            }
        }
    }
}

/// Ícone de quem não tem um.
pub const APPS_GENERIC_ICON: &str = "applications-other";

/// Ícone de um app instalado: o do tema do sistema (nunca o glyph do ToolBox, mesmo que o nome
/// tenha um, como o `utilities-terminal` do Konsole); sem ele, o glyph genérico de apps.
fn app_icon(
    icons: &mut IconCache,
    ctx: &egui::Context,
    icon: Option<&str>,
    side: u32,
    tint: Color32,
) -> Option<crate::icon_cache::IconTexture> {
    icons
        .app_texture(ctx, icon, side)
        .or_else(|| icons.texture(ctx, Some(APPS_GENERIC_ICON), side, tint))
}
/// Rótulo do filtro do catálogo que abre a seção.
pub const APPS_CHIP: &str = "Apps instalados";

/// Estado da seção "Apps instalados". A lista só existe enquanto a seção está aberta.
pub struct AppsSection {
    dirs: Vec<PathBuf>,
    locales: Vec<String>,
    open: bool,
    pub query: String,
    list: Vec<AppEntry>,
    /// ID do app escolhido no primeiro clique.
    selected: Option<String>,
}

impl Default for AppsSection {
    /// Pastas XDG e idioma do ambiente.
    fn default() -> Self {
        let var = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(var);
        Self::with_dirs(
            apps_dirs(
                var("XDG_DATA_HOME").as_deref(),
                var("HOME").as_deref(),
                var("XDG_DATA_DIRS").as_deref(),
            ),
            apps_locales(&locale.unwrap_or_default()),
        )
    }
}

impl AppsSection {
    pub fn with_dirs(dirs: Vec<PathBuf>, locales: Vec<String>) -> Self {
        Self {
            dirs,
            locales,
            open: false,
            query: String::new(),
            list: Vec::new(),
            selected: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Lê as pastas na passagem de fechada para aberta.
    pub fn open(&mut self) {
        if !self.open {
            self.open = true;
            self.list = apps_scan(&self.dirs, &self.locales);
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.query.clear();
        self.list = Vec::new();
        self.selected = None;
    }

    pub fn selected_app(&self) -> Option<AppEntry> {
        let id = self.selected.as_ref()?;
        self.list.iter().find(|app| &app.id == id).cloned()
    }

    pub fn clear_selection(&mut self) {
        self.selected = None;
    }
}

/// Apps cujo nome contém `query`, sem diferenciar maiúsculas nem acentos (vazio = todos).
pub fn filter_apps<'a>(list: &'a [AppEntry], query: &str) -> Vec<&'a AppEntry> {
    let query = fold(query.trim());
    list.iter()
        .filter(|app| query.is_empty() || fold(&app.name).contains(&query))
        .collect()
}

/// Lista da seção: o primeiro clique escolhe o app; devolve o app quando a pessoa pede para
/// adicioná-lo. `single` é o botão em "Uma ação"; `full`, o nível sem vaga.
pub fn apps_panel(
    ui: &mut egui::Ui,
    apps: &mut AppsSection,
    icons: &mut IconCache,
    tint: Color32,
    full: bool,
    single: bool,
) -> Option<AppEntry> {
    let mut chosen = None;
    let mut select = None;
    let mut found = false;
    for app in filter_apps(&apps.list, &apps.query) {
        found = true;
        let selected = apps.selected.as_ref() == Some(&app.id);
        match apps_row(ui, icons, app, tint, selected, full, single) {
            Some(AppsClick::Select) => select = Some(app.id.clone()),
            Some(AppsClick::Add) => chosen = Some(app.clone()),
            None => {}
        }
    }
    if !found {
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new("Nenhum app encontrado")
                .size(12.5)
                .color(window_style::current().muted),
        );
    }
    if select.is_some() {
        apps.selected = select;
    }
    chosen
}

enum AppsClick {
    Select,
    Add,
}

fn apps_row(
    ui: &mut egui::Ui,
    icons: &mut IconCache,
    app: &AppEntry,
    tint: Color32,
    selected: bool,
    full: bool,
    single: bool,
) -> Option<AppsClick> {
    let p = window_style::current();
    let width = ui.available_width().max(120.0);
    let (rect, row) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    let label = format!("Escolher app {}", app.name);
    row.widget_info(|| egui::WidgetInfo::selected(Role::Button, true, selected, &label));
    let add_rect = Rect::from_min_max(
        Pos2::new(rect.right() - 82.0, rect.top() + 5.0),
        Pos2::new(rect.right() - 5.0, rect.bottom() - 5.0),
    );
    let add = selected.then(|| {
        let sense = if full { Sense::hover() } else { Sense::click() };
        let add = ui.interact(add_rect, row.id.with("add"), sense);
        let label = if single {
            format!("Usar {} no botão", app.name)
        } else {
            format!("Adicionar {} ao menu", app.name)
        };
        add.widget_info(|| egui::WidgetInfo::labeled(Role::Button, !full, &label));
        add
    });

    // Fora da área visível não rasteriza ícone nem desenha: a lista pode ter centenas de apps.
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if selected {
            painter.rect_filled(rect, 8.0, window_style::selected_overlay(&p));
            painter.rect_stroke(
                rect,
                8.0,
                Stroke::new(1.5, p.accent_ink),
                StrokeKind::Inside,
            );
        }
        if row.hovered() {
            painter.rect_filled(rect, 8.0, window_style::hover_overlay(&p));
        }
        if row.has_focus() {
            painter.rect_stroke(
                rect,
                8.0,
                window_style::focus_stroke(&p),
                StrokeKind::Inside,
            );
        }
        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 17.0, rect.center().y),
            Vec2::splat(24.0),
        );
        let side = (icon_rect.width() * ui.ctx().pixels_per_point()).round() as u32;
        let texture = app_icon(icons, ui.ctx(), app.icon.as_deref(), side, tint);
        if let Some(texture) = texture {
            painter.image(
                texture.handle.id(),
                icon_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        let right = if selected {
            add_rect.left() - 6.0
        } else {
            rect.right() - 6.0
        };
        let left = icon_rect.right() + 8.0;
        let mut job = egui::text::LayoutJob::simple_singleline(
            app.name.clone(),
            FontId::proportional(13.0),
            p.text,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(0.0));
        let galley = painter.layout_job(job);
        let at = Pos2::new(left, rect.center().y - galley.size().y / 2.0);
        painter.galley(at, galley, p.text);
        if let Some(add) = &add {
            let alpha = if full { 0.4 } else { 1.0 };
            painter.rect_filled(add_rect, 6.0, p.surface_2.gamma_multiply(alpha));
            if add.has_focus() {
                painter.rect_stroke(
                    add_rect,
                    6.0,
                    window_style::focus_stroke(&p),
                    StrokeKind::Inside,
                );
            }
            painter.text(
                add_rect.center(),
                Align2::CENTER_CENTER,
                if single { "Usar" } else { "Adicionar" },
                FontId::proportional(12.0),
                p.accent_ink.gamma_multiply(alpha),
            );
        }
    }

    if add.is_some_and(|add| {
        add.on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    }) {
        return (!full).then_some(AppsClick::Add);
    }
    row.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(app.command.join(" "))
        .clicked()
        .then_some(AppsClick::Select)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_apps_keep_their_own_icon_even_when_it_names_a_glyph() {
        use crate::icon_cache::{IconSource, tests::cache};
        let ctx = egui::Context::default();
        let (mut icons, _) = cache();
        // Konsole: `Icon=utilities-terminal`, que tem glyph; na lista vale o ícone do app.
        let konsole = app_icon(
            &mut icons,
            &ctx,
            Some("utilities-terminal"),
            24,
            Color32::WHITE,
        )
        .expect("ícone");
        assert_eq!(konsole.source, IconSource::System);
        // Sem ícone no sistema (nem nome), cai no glyph genérico de apps.
        for icon in [Some("nao-existe"), None] {
            let generic = app_icon(&mut icons, &ctx, icon, 24, Color32::WHITE).expect("genérico");
            assert_eq!(generic.source, IconSource::Glyph);
        }
    }

    fn argv(exec: &str) -> Option<Vec<String>> {
        apps_exec_argv(exec)
    }

    fn words(list: &[&str]) -> Option<Vec<String>> {
        Some(list.iter().map(|w| (*w).to_owned()).collect())
    }

    fn entry(body: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName=App\nExec=app\n{body}")
    }

    #[test]
    fn filter_apps_ignores_case_and_accents() {
        let app = |name: &str| AppEntry {
            id: format!("{name}.desktop"),
            name: name.into(),
            icon: None,
            command: vec![name.to_lowercase()],
        };
        let list = vec![app("Calculadora"), app("Câmera"), app("Konsole")];
        let names = |q: &str| -> Vec<&str> {
            filter_apps(&list, q)
                .into_iter()
                .map(|a| a.name.as_str())
                .collect()
        };
        assert_eq!(names("CAMERA"), vec!["Câmera"]);
        assert_eq!(names(" ca "), vec!["Calculadora", "Câmera"]);
        assert_eq!(names("").len(), 3);
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn apps_exec_strips_field_codes() {
        assert_eq!(argv("firefox %u"), words(&["firefox"]));
        assert_eq!(
            argv("app %f %F %u %U %i %k %d %D %n %N %v %m"),
            words(&["app"])
        );
        assert_eq!(
            argv("app --new %U --end"),
            words(&["app", "--new", "--end"])
        );
        assert_eq!(argv("app --url=%u"), words(&["app"]));
        assert_eq!(argv("app -caption %c -x"), words(&["app", "-x"]));
        assert_eq!(argv("app --level=100%%"), words(&["app", "--level=100%"]));
        assert_eq!(
            argv("flatpak run --file-forwarding org.x.Y @@u %U @@"),
            words(&["flatpak", "run", "--file-forwarding", "org.x.Y"])
        );
    }

    #[test]
    fn apps_exec_respects_quotes() {
        assert_eq!(
            argv(r#""/opt/My App/run" --name="a b" "" "x\"y\$z""#),
            words(&["/opt/My App/run", "--name=a b", "", "x\"y$z"])
        );
        assert_eq!(argv("env VAR=1 app %f"), words(&["env", "VAR=1", "app"]));
        assert_eq!(argv(r#"sh -c "a && b""#), words(&["sh", "-c", "a && b"]));
    }

    #[test]
    fn apps_exec_refuses_what_cannot_be_split_safely() {
        for exec in [
            "",
            "   ",
            "%U",
            "%f %u",
            r#"app "aberta"#,
            "app 'a b'",
            r"app a\ b",
            "app | less",
            "app && other",
            "app; rm x",
            "app > log",
            "app < in",
            "app $HOME",
            "app `id`",
            "app %z",
            "app 50%",
            "VAR=1 app",
            r#""" app"#,
            "app\u{0}",
        ] {
            assert_eq!(argv(exec), None, "{exec:?}");
        }
    }

    #[test]
    fn apps_locales_follow_the_desktop_entry_order() {
        assert_eq!(apps_locales("pt_BR.UTF-8"), ["pt_BR", "pt"]);
        assert_eq!(
            apps_locales("sr_RS.UTF-8@latin"),
            ["sr_RS@latin", "sr_RS", "sr@latin", "sr"]
        );
        assert!(apps_locales("C").is_empty());
        assert!(apps_locales("").is_empty());
    }

    #[test]
    fn apps_parse_picks_the_localized_name_and_icon() {
        let text = "# c\n[Desktop Entry]\nType=Application\nName=Files\nName[pt]=Ficheiros\n\
                    Name[pt_BR]=Arquivos\nIcon=system-file-manager\nExec=dolphin %u\n\
                    [Desktop Action new]\nName=Outra\nExec=outra\n";
        let app = apps_parse("d.desktop", text, &apps_locales("pt_BR.UTF-8")).expect("app");
        assert_eq!(app.id, "d.desktop");
        assert_eq!(app.name, "Arquivos");
        assert_eq!(app.icon.as_deref(), Some("system-file-manager"));
        assert_eq!(app.command, ["dolphin"]);
        let name = |locale| {
            apps_parse("d", text, &apps_locales(locale))
                .expect("app")
                .name
        };
        assert_eq!(name("pt_PT.UTF-8"), "Ficheiros");
        assert_eq!(name("de_DE.UTF-8"), "Files");
    }

    #[test]
    fn apps_parse_skips_what_should_not_be_listed() {
        for extra in [
            "NoDisplay=true\n",
            "Hidden=true\n",
            "OnlyShowIn=GNOME;XFCE;\n",
            "NotShowIn=KDE;\n",
        ] {
            assert_eq!(apps_parse("a", &entry(extra), &[]), None, "{extra}");
        }
        for extra in [
            "NoDisplay=false\n",
            "OnlyShowIn=KDE;\n",
            "NotShowIn=GNOME;\n",
        ] {
            assert!(apps_parse("a", &entry(extra), &[]).is_some(), "{extra}");
        }
        for text in [
            "[Desktop Entry]\nType=Link\nName=A\nExec=a\n",
            "[Desktop Entry]\nName=A\nExec=a\n",
            "[Desktop Entry]\nType=Application\nName=A\n",
            "[Desktop Entry]\nType=Application\nExec=a\n",
            "[Outro]\nType=Application\nName=A\nExec=a\n",
        ] {
            assert_eq!(apps_parse("a", text, &[]), None, "{text}");
        }
    }

    #[test]
    fn apps_parse_without_icon_and_terminal_apps() {
        let app = apps_parse("a", &entry(""), &[]).expect("app");
        assert_eq!(app.icon, None);
        let app = apps_parse("a", &entry("Terminal=true\n"), &[]).expect("app");
        assert_eq!(app.command, ["konsole", "-e", "app"]);
    }

    #[test]
    fn apps_dirs_put_the_user_first_and_use_the_xdg_defaults() {
        let paths = |dirs: Vec<PathBuf>| -> Vec<String> {
            dirs.iter().map(|d| d.display().to_string()).collect()
        };
        assert_eq!(
            paths(apps_dirs(Some("/u/data"), Some("/u"), Some("/a:rel::/b"))),
            ["/u/data/applications", "/a/applications", "/b/applications"]
        );
        assert_eq!(
            paths(apps_dirs(None, Some("/u"), None)),
            [
                "/u/.local/share/applications",
                "/usr/local/share/applications",
                "/usr/share/applications"
            ]
        );
    }

    #[test]
    fn apps_scan_lets_the_user_file_win_and_hide() {
        let root = std::env::temp_dir().join(format!("toolbox-apps-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (user, system) = (root.join("user"), root.join("system"));
        std::fs::create_dir_all(user.join("kde")).unwrap();
        std::fs::create_dir_all(system.join("kde")).unwrap();
        let write = |path: PathBuf, name: &str, extra: &str| {
            let text = format!("[Desktop Entry]\nType=Application\nName={name}\nExec=x\n{extra}");
            std::fs::write(path, text).unwrap();
        };
        write(system.join("a.desktop"), "Zeta sistema", "");
        write(user.join("a.desktop"), "Zeta usuário", "");
        write(system.join("b.desktop"), "Escondido", "");
        write(user.join("b.desktop"), "Escondido", "Hidden=true\n");
        write(system.join("kde/c.desktop"), "Ábaco", "");
        write(system.join("nao.txt"), "Texto", "");
        let found = apps_scan(&[user, system, root.join("nao-existe")], &[]);
        let got: Vec<_> = found
            .iter()
            .map(|a| (a.id.as_str(), a.name.as_str()))
            .collect();
        assert_eq!(
            got,
            [("kde-c.desktop", "Ábaco"), ("a.desktop", "Zeta usuário")]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod ui_tests {
    use super::*;
    use crate::menu_page::MenuPage;
    use crate::window_style;
    use eframe::egui::{self, Pos2, Rect, Vec2};
    use toolbox_core::{Action, ButtonRole, DictationMode, SideButton, studio::StudioConfig};

    const WIDE: Vec2 = Vec2::new(1280.0, 900.0);
    const NARROW: Vec2 = Vec2::new(700.0, 2400.0);

    struct Harness {
        ctx: egui::Context,
        page: MenuPage,
        dir: PathBuf,
        size: Vec2,
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn write_app(dir: &Path, id: &str, name: &str, extra: &str) {
        let text = format!("[Desktop Entry]\nType=Application\nName={name}\nExec={id} %U\n{extra}");
        std::fs::write(dir.join(format!("{id}.desktop")), text).unwrap();
    }

    impl Harness {
        fn new(test: &str, size: Vec2) -> Self {
            let dir =
                std::env::temp_dir().join(format!("toolbox-apps-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            write_app(&dir, "firefox", "Firefox", "Icon=firefox\n");
            write_app(&dir, "semicone", "Sem Ícone", "");
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::window_fonts());
            ctx.enable_accesskit();
            window_style::set_current(&ctx, window_style::COMANDO);
            let mut menu = toolbox_core::config::default_menu();
            menu.items.truncate(1);
            let mut page = MenuPage::new(menu, DictationMode::parse("natural").unwrap(), true);
            page.apps = AppsSection::with_dirs(vec![dir.clone()], Vec::new());
            Self {
                ctx,
                page,
                dir,
                size,
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let themes = toolbox_radial::builtin_catalog();
            let studio = StudioConfig::default();
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            };
            let page = &mut self.page;
            let mut output = self.ctx.run_ui(input, |ui| {
                page.ui(
                    ui,
                    &themes,
                    "toolbox",
                    &studio,
                    &mut toolbox_core::Config::default(),
                );
            });
            output.textures_delta.clear();
            output
        }

        fn find(&mut self, label: &str) -> Option<Rect> {
            self.frame(Vec::new());
            let output = self.frame(Vec::new());
            let tree = output.platform_output.accesskit_update?;
            tree.nodes.iter().find_map(|(_, node)| {
                let b = node.bounds().filter(|_| node.label() == Some(label))?;
                Some(Rect::from_min_max(
                    Pos2::new(b.x0 as f32, b.y0 as f32),
                    Pos2::new(b.x1 as f32, b.y1 as f32),
                ))
            })
        }

        fn click(&mut self, label: &str) {
            let rect = self
                .find(label)
                .unwrap_or_else(|| panic!("sem {label:?} na tela"));
            let pos = rect.center();
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
            self.frame(Vec::new());
        }

        fn items(&self) -> usize {
            self.page.menu().items.len()
        }

        fn assert_last_is_firefox(&self) {
            let item = self.page.menu().items.last().unwrap();
            assert_eq!(item.label, "Firefox");
            assert_eq!(item.icon.as_deref(), Some("firefox"));
            assert_eq!(
                item.action,
                Some(Action::Launch {
                    command: vec!["firefox".into()]
                })
            );
        }
    }

    #[test]
    fn apps_two_clicks_add_the_app_to_the_menu() {
        for (name, size) in [("wide", WIDE), ("narrow", NARROW)] {
            let mut h = Harness::new(&format!("two-{name}"), size);
            h.click("Apps instalados");
            assert_eq!(h.items(), 1);
            h.click("Escolher app Firefox");
            assert_eq!(h.items(), 1, "o primeiro clique só escolhe");
            h.click("Adicionar Firefox ao menu");
            assert_eq!(h.items(), 2, "{name}");
            h.assert_last_is_firefox();
            h.frame(Vec::new());
            assert_eq!(h.items(), 2, "um clique, um item");
        }
    }

    #[test]
    fn apps_second_click_can_be_an_empty_slot() {
        let mut h = Harness::new("slot", WIDE);
        h.click("Apps instalados");
        h.click("Escolher app Firefox");
        h.click("Vaga livre 4");
        assert_eq!(h.items(), 2);
        h.assert_last_is_firefox();
    }

    #[test]
    fn apps_without_icon_get_the_generic_one() {
        let mut h = Harness::new("generic", WIDE);
        h.click("Apps instalados");
        h.click("Escolher app Sem Ícone");
        h.click("Adicionar Sem Ícone ao menu");
        let item = h.page.menu().items.last().unwrap();
        assert_eq!(item.icon.as_deref(), Some("applications-other"));
    }

    #[test]
    fn apps_search_filters_the_list() {
        let mut h = Harness::new("search", WIDE);
        h.click("Apps instalados");
        h.click("Buscar app instalado");
        h.frame(vec![egui::Event::Text("icone".into())]);
        assert!(h.find("Escolher app Sem Ícone").is_some());
        assert!(h.find("Escolher app Firefox").is_none());
    }

    #[test]
    fn apps_folders_are_read_once_per_opening() {
        let mut h = Harness::new("once", WIDE);
        h.click("Apps instalados");
        write_app(&h.dir, "gimp", "Gimp", "");
        h.click("Apps instalados");
        assert!(h.find("Escolher app Gimp").is_none(), "sem reler aberta");
        h.click("Tudo");
        assert!(h.find("Escolher app Firefox").is_none());
        h.click("Apps instalados");
        assert!(h.find("Escolher app Gimp").is_some());
    }

    #[test]
    fn apps_set_the_single_button_action() {
        let mut h = Harness::new("single", WIDE);
        h.click("Uma ação");
        h.click("Apps instalados");
        h.click("Escolher app Firefox");
        h.click("Usar Firefox no botão");
        assert_eq!(h.items(), 1);
        assert_eq!(
            h.page.button_role_for_tests(SideButton::Back),
            &ButtonRole::Action {
                action: Action::Launch {
                    command: vec!["firefox".into()]
                }
            }
        );
    }

    #[test]
    fn apps_full_level_does_not_add() {
        // Alta: o inspetor do item recém-adicionado empurra o catálogo para baixo.
        let mut h = Harness::new("full", Vec2::new(1280.0, 2400.0));
        h.click("Apps instalados");
        for _ in 0..7 {
            h.click("Escolher app Firefox");
            h.click("Adicionar Firefox ao menu");
        }
        assert_eq!(h.items(), 8);
        h.click("Escolher app Firefox");
        h.click("Adicionar Firefox ao menu");
        assert_eq!(h.items(), 8);
    }
}
