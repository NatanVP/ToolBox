//! Montagem em lógica pura do menu radial de janelas (Leva 3b, Task 12 — jeito A).
//!
//! Teste manual (com o daemon e KWin rodando):
//! 1. Abra `toolbox-settings` → página Menu → escolha o botão desejado → modo "Atalho" →
//!    combo `Alt+Tab` (ou `Meta+Tab`) → "Seletor de janelas: Radial do ToolBox" → Salvar.
//! 2. Segure o botão: a roda abre no cursor com os apps abertos por ordem de uso.
//! 3. App com 1 janela: arraste e solte em cima para focar. App com várias janelas (número no
//!    canto): empurre para fora além do anel para abrir a segunda roda com as janelas dele e
//!    solte na janela desejada. Segurar e soltar sem mover foca a janela anterior.
//!
//! Privacidade: [`OpenWindow::title`] só é usado para montar rótulos em memória na tela e
//! nunca aparece em `Debug`, logs ou disco.

use std::{cmp::Reverse, fmt};

use crate::action::{Action, WINDOW_ID_MAX};
use crate::menu::{MAX_ITEMS_PER_LEVEL, Menu, MenuItem};

/// Comprimento máximo do título de uma janela na segunda roda, em caracteres.
pub const MAX_WINDOW_TITLE_CHARS: usize = 24;

/// Rótulo e ícone da 8ª fatia quando há mais de 8 apps (ou mais de 8 janelas do mesmo app).
pub const MORE_LABEL: &str = "Mais…";
pub const MORE_ICON: &str = "applications-other";

/// Uma janela aberta informada pela plataforma. Existe só em memória durante a montagem do menu.
#[derive(Clone, PartialEq, Eq)]
pub struct OpenWindow {
    /// Identificador opaco da janela no compositor (`internalId` no KWin).
    pub id: String,
    /// Classe do aplicativo (`resourceClass` no KWin).
    pub app_id: String,
    /// Nome do arquivo `.desktop` (`desktopFileName` no KWin), se houver.
    pub desktop_file: String,
    /// Título atual da janela (só na tela; omitido no `Debug` para nunca vazar em logs).
    pub title: String,
    pub minimized: bool,
    pub active: bool,
}

impl fmt::Debug for OpenWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenWindow")
            .field("id", &self.id)
            .field("app_id", &self.app_id)
            .field("desktop_file", &self.desktop_file)
            .field("title", &"<redacted>")
            .field("minimized", &self.minimized)
            .field("active", &self.active)
            .finish()
    }
}

/// Nome amigável e ícone resolvidos para um app (ex.: a partir do `.desktop`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppMeta {
    pub name: String,
    pub icon: Option<String>,
}

/// Normaliza espaços/controles e corta o título em no máximo `max_chars` caracteres.
pub fn truncate_title(title: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut normalized = String::new();
    let mut prev_space = true;
    for ch in title.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space {
                normalized.push(' ');
                prev_space = true;
            }
        } else {
            normalized.push(ch);
            prev_space = false;
        }
    }
    let clean = normalized.trim();
    if clean.is_empty() {
        return String::new();
    }
    let count = clean.chars().count();
    if count <= max_chars {
        return clean.to_owned();
    }
    if max_chars == 1 {
        return "…".into();
    }
    let mut out: String = clean.chars().take(max_chars - 1).collect();
    while out.ends_with(' ') {
        out.pop();
    }
    out.push('…');
    out
}

/// Nome legível de reserva quando o `.desktop` não é encontrado.
pub fn fallback_app_name(desktop_file: &str, app_id: &str) -> String {
    let raw = if !desktop_file.trim().is_empty() {
        desktop_file.trim()
    } else if !app_id.trim().is_empty() {
        app_id.trim()
    } else {
        return "Janela".into();
    };
    let file = raw.rsplit('/').next().unwrap_or(raw);
    let stem = file.strip_suffix(".desktop").unwrap_or(file);
    let last = stem
        .rsplit('.')
        .find(|part| !part.trim().is_empty())
        .unwrap_or(stem)
        .trim();
    let cleaned = truncate_title(last, MAX_WINDOW_TITLE_CHARS);
    if cleaned.is_empty() {
        return "Janela".into();
    }
    let mut chars = cleaned.chars();
    let Some(first) = chars.next() else {
        return "Janela".into();
    };
    let mut out = String::new();
    for ch in first.to_uppercase() {
        out.push(ch);
    }
    out.push_str(chars.as_str());
    out
}

fn valid_window_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= WINDOW_ID_MAX && !id.chars().any(char::is_control)
}

fn app_group_key(w: &OpenWindow) -> String {
    let desktop = w.desktop_file.trim();
    if !desktop.is_empty() {
        let file = desktop.rsplit('/').next().unwrap_or(desktop);
        let stem = file.strip_suffix(".desktop").unwrap_or(file);
        if !stem.is_empty() {
            return stem.to_ascii_lowercase();
        }
    }
    let app = w.app_id.trim();
    if !app.is_empty() {
        return app.to_ascii_lowercase();
    }
    w.id.clone()
}

fn chunk_level(mut items: Vec<MenuItem>, more_noun: &str) -> Vec<MenuItem> {
    if items.len() <= MAX_ITEMS_PER_LEVEL {
        return items;
    }
    let rest = items.split_off(MAX_ITEMS_PER_LEVEL - 1);
    let total_rest = rest.len();
    let children = chunk_level(rest, more_noun);
    items.push(MenuItem {
        label: MORE_LABEL.into(),
        icon: Some(MORE_ICON.into()),
        action: None,
        items: children,
        description: Some(format!("Mais {total_rest} {more_noun} — empurre para fora")),
        theme: None,
        highlight: None,
        key: None,
        pad_button: None,
    });
    items
}

/// Botão do controle que fecha a janela em foco no seletor: o `X` (`BTN_NORTH`) ou, se ele
/// abre um gesto (gatilho do menu ou botão do seletor) e por isso nunca chega como atalho, o `Y`
/// (`BTN_WEST`). Com os dois ocupados, `None`: no controle nenhum botão fecha; o mouse segue
/// fechando com o botão direito.
pub fn pad_close_button(trigger: u16, switcher: Option<u16>) -> Option<u16> {
    const BTN_NORTH: u16 = 0x133;
    const BTN_WEST: u16 = 0x134;
    [BTN_NORTH, BTN_WEST]
        .into_iter()
        .find(|&code| code != trigger && Some(code) != switcher)
}

/// Dica de como fechar a janela apontada no seletor: o botão direito do mouse e, se houver, o
/// botão do controle que fecha ([`pad_close_button`]).
pub fn close_hint(pad_button: Option<u16>) -> String {
    match pad_button {
        Some(code) => format!(
            "Botão direito / {}: fechar janela",
            crate::menu::pad_button_name(code)
        ),
        None => "Botão direito: fechar janela".into(),
    }
}

/// Ordena a lista já filtrada da plataforma. A janela ativa vem primeiro; com a mesma
/// posição no histórico (zero para janelas ainda não observadas), mantém o empilhamento.
pub fn mru_order_windows(windows: &mut [OpenWindow], last_focus: impl Fn(&str) -> u64) {
    windows.sort_by_cached_key(|window| Reverse((window.active, last_focus(&window.id))));
}

/// Caminho da janela anterior no menu. A janela pode estar dentro da gaveta do mesmo app.
pub fn mru_previous_path(menu: &Menu, windows: &[OpenWindow]) -> Option<Vec<usize>> {
    fn find(items: &[MenuItem], target: &str, path: &mut Vec<usize>) -> bool {
        for (index, item) in items.iter().enumerate() {
            path.push(index);
            if matches!(&item.action, Some(Action::FocusWindow { id }) if id == target)
                || find(&item.items, target, path)
            {
                return true;
            }
            path.pop();
        }
        false
    }

    let previous = windows
        .iter()
        .find(|window| !window.active && valid_window_id(&window.id))?;
    let mut path = Vec::new();
    find(&menu.items, &previous.id, &mut path).then_some(path)
}

/// Monta o [`Menu`] do seletor radial (jeito A): apps na raiz por ordem de uso; app com várias
/// janelas vira gaveta; acima de 8 itens vira 7 + gaveta `"Mais…"`.
pub fn build_window_menu<F>(windows: &[OpenWindow], mut resolve_app: F) -> Option<Menu>
where
    F: FnMut(&OpenWindow) -> AppMeta,
{
    struct AppGroup<'a> {
        key: String,
        meta: AppMeta,
        windows: Vec<&'a OpenWindow>,
    }

    let mut groups: Vec<AppGroup<'_>> = Vec::new();
    for window in windows {
        if !valid_window_id(&window.id) {
            continue;
        }
        let key = app_group_key(window);
        if let Some(group) = groups.iter_mut().find(|g| g.key == key) {
            group.windows.push(window);
        } else {
            let mut meta = resolve_app(window);
            let clean_name = truncate_title(&meta.name, MAX_WINDOW_TITLE_CHARS);
            meta.name = if clean_name.is_empty() {
                fallback_app_name(&window.desktop_file, &window.app_id)
            } else {
                clean_name
            };
            groups.push(AppGroup {
                key,
                meta,
                windows: vec![window],
            });
        }
    }

    if groups.is_empty() {
        return None;
    }

    let mut app_items = Vec::with_capacity(groups.len());
    for group in groups {
        if group.windows.len() == 1 {
            let window = group.windows[0];
            app_items.push(MenuItem {
                label: group.meta.name,
                icon: group.meta.icon,
                action: Some(Action::FocusWindow {
                    id: window.id.clone(),
                }),
                items: Vec::new(),
                description: None,
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            });
        } else {
            let total = group.windows.len();
            let children: Vec<MenuItem> = group
                .windows
                .iter()
                .enumerate()
                .map(|(i, window)| {
                    let cut = truncate_title(&window.title, MAX_WINDOW_TITLE_CHARS);
                    let label = if cut.is_empty() {
                        format!("{} {}", group.meta.name, i + 1)
                    } else {
                        cut
                    };
                    MenuItem {
                        label,
                        icon: group.meta.icon.clone(),
                        action: Some(Action::FocusWindow {
                            id: window.id.clone(),
                        }),
                        items: Vec::new(),
                        description: None,
                        theme: None,
                        highlight: None,
                        key: None,
                        pad_button: None,
                    }
                })
                .collect();
            app_items.push(MenuItem {
                label: group.meta.name,
                icon: group.meta.icon,
                action: None,
                items: chunk_level(children, "janelas"),
                description: Some(format!("{total} janelas — empurre para fora")),
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            });
        }
    }

    Some(Menu {
        items: chunk_level(app_items, "aplicativos"),
    })
}

/// Cartões planos em ordem de uso. O overlay exibe até 20 por página e devolve o índice
/// na lista completa, preservando o caminho usado pelo daemon para focar a janela.
pub fn build_thumbnail_menu(
    windows: &[OpenWindow],
    mut resolve_app: impl FnMut(&OpenWindow) -> AppMeta,
) -> Option<Menu> {
    let items: Vec<_> = windows
        .iter()
        .filter(|window| valid_window_id(&window.id))
        .map(|window| {
            let meta = resolve_app(window);
            let app = truncate_title(&meta.name, MAX_WINDOW_TITLE_CHARS);
            let app = if app.is_empty() {
                fallback_app_name(&window.desktop_file, &window.app_id)
            } else {
                app
            };
            let title = truncate_title(&window.title, 100);
            MenuItem {
                label: if title.is_empty() { app.clone() } else { title },
                icon: meta.icon,
                action: Some(Action::FocusWindow {
                    id: window.id.clone(),
                }),
                items: Vec::new(),
                description: Some(app),
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            }
        })
        .collect();
    (!items.is_empty()).then_some(Menu { items })
}

/// Conta quantas folhas `FocusWindow` existem na subárvore.
fn count_focus_leaves(items: &[MenuItem]) -> usize {
    items
        .iter()
        .map(|item| {
            if matches!(item.action, Some(Action::FocusWindow { .. })) {
                1
            } else {
                count_focus_leaves(&item.items)
            }
        })
        .sum()
}

/// Conta quantos itens de app existem sob uma gaveta `"Mais…"` (desdobrando `"Mais…"` aninhadas).
fn count_more_entries(items: &[MenuItem]) -> usize {
    items
        .iter()
        .map(|item| {
            if is_more_drawer(item) {
                count_more_entries(&item.items)
            } else {
                1
            }
        })
        .sum()
}

/// `true` quando o item é a fatia `"Mais…"` montada por [`build_window_menu`].
pub fn is_more_drawer(item: &MenuItem) -> bool {
    item.is_submenu()
        && item.label == MORE_LABEL
        && item.icon.as_deref() == Some(MORE_ICON)
        && count_focus_leaves(&item.items) > 0
}

/// `true` se o item ou sua subárvore pertence ao seletor radial de janelas.
pub fn has_focus_window(items: &[MenuItem]) -> bool {
    count_focus_leaves(items) > 0
}

/// Texto do selo no canto superior direito de um item do seletor radial (quantidade de janelas
/// para um app com várias janelas, `"+N"` para `"Mais…"`, ou `None` para folhas).
pub fn window_count_badge(item: &MenuItem) -> Option<String> {
    if !item.is_submenu() {
        return None;
    }
    let leaves = count_focus_leaves(&item.items);
    if leaves == 0 {
        return None;
    }
    if is_more_drawer(item) {
        Some(format!("+{}", count_more_entries(&item.items)))
    } else {
        Some(leaves.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(id: &str, app_id: &str, desktop: &str, title: &str) -> OpenWindow {
        OpenWindow {
            id: id.into(),
            app_id: app_id.into(),
            desktop_file: desktop.into(),
            title: title.into(),
            minimized: false,
            active: false,
        }
    }

    #[test]
    fn the_pad_close_button_is_x_unless_x_opens_a_gesture_then_y() {
        const X: u16 = 0x133;
        const Y: u16 = 0x134;
        const SELECT: u16 = 0x13a;
        const R3: u16 = 0x13e;
        assert_eq!(pad_close_button(SELECT, None), Some(X));
        assert_eq!(pad_close_button(SELECT, Some(R3)), Some(X));
        // X é o botão do seletor (ou o gatilho do menu): quem fecha é o Y.
        assert_eq!(pad_close_button(SELECT, Some(X)), Some(Y));
        assert_eq!(pad_close_button(X, Some(R3)), Some(Y));
        // X e Y ocupados pelos gestos: no controle, nenhum botão fecha; só o mouse.
        assert_eq!(pad_close_button(X, Some(Y)), None);
        assert_eq!(pad_close_button(Y, Some(X)), None);
    }

    #[test]
    fn the_close_hint_names_the_button_that_really_closes() {
        assert_eq!(close_hint(Some(0x133)), "Botão direito / X: fechar janela");
        assert_eq!(close_hint(Some(0x134)), "Botão direito / Y: fechar janela");
        assert_eq!(close_hint(None), "Botão direito: fechar janela");
        // A descrição dos itens de janela não repete a dica: ela é uma linha fixa do seletor.
        let windows = [win("a", "app.one", "", "Um")];
        let apps = build_window_menu(&windows, simple_meta).unwrap();
        assert_eq!(apps.items[0].description(), "Foca esta janela");
    }

    fn simple_meta(w: &OpenWindow) -> AppMeta {
        let name = fallback_app_name(&w.desktop_file, &w.app_id);
        let icon = if !w.desktop_file.is_empty() {
            Some(w.desktop_file.clone())
        } else if !w.app_id.is_empty() {
            Some(w.app_id.clone())
        } else {
            None
        };
        AppMeta { name, icon }
    }

    #[test]
    fn mru_uses_focus_then_stacking_only_for_unseen_windows_in_the_snapshot() {
        let mut stacked = [
            win("unseen-top", "a", "", ""),
            win("older", "b", "", ""),
            win("new", "c", "", ""),
            win("unseen-bottom", "d", "", ""),
            win("current", "e", "", ""),
        ];
        stacked[4].active = true;
        // O histórico ainda cita uma janela fechada e outra Atividade. Nenhuma delas
        // está na lista atual; uma janela nova só sobe quando recebe foco.
        let mut history = std::collections::HashMap::from([
            ("closed", 5),
            ("other-activity", 4),
            ("older", 2),
            ("current", 1),
        ]);
        mru_order_windows(&mut stacked, |id| history.get(id).copied().unwrap_or(0));
        assert_eq!(
            stacked.each_ref().map(|w| w.id.as_str()),
            ["current", "older", "unseen-top", "new", "unseen-bottom"]
        );

        stacked[0].active = false;
        stacked[3].active = true;
        history.insert("current", 3);
        history.insert("new", 6);
        mru_order_windows(&mut stacked, |id| history.get(id).copied().unwrap_or(0));
        assert_eq!(
            stacked.each_ref().map(|w| w.id.as_str()),
            ["new", "current", "older", "unseen-top", "unseen-bottom"]
        );
    }

    #[test]
    fn mru_previous_window_is_found_inside_the_active_app() {
        let mut windows = [
            win("current", "a", "", ""),
            win("previous", "a", "", ""),
            win("other", "b", "", ""),
        ];
        windows[0].active = true;
        let apps = build_window_menu(&windows, simple_meta).unwrap();
        let thumbnails = build_thumbnail_menu(&windows, simple_meta).unwrap();
        assert_eq!(mru_previous_path(&apps, &windows), Some(vec![0, 1]));
        assert_eq!(mru_previous_path(&thumbnails, &windows), Some(vec![1]));
        assert_eq!(mru_previous_path(&apps, &windows[..1]), None);
        windows[0].active = false;
        assert_eq!(mru_previous_path(&apps, &windows), Some(vec![0, 0]));
    }

    #[test]
    fn debug_never_exposes_window_title() {
        let w = win("{1}", "firefox", "firefox", "Banco Secreto - Senha 123");
        let debug = format!("{w:?}");
        assert!(!debug.contains("Banco"), "{debug}");
        assert!(!debug.contains("Secreto"), "{debug}");
        assert!(!debug.contains("123"), "{debug}");
        assert!(debug.contains("firefox"), "{debug}");
    }

    #[test]
    fn truncates_titles_safely_in_utf8_and_strips_controls() {
        assert_eq!(truncate_title("Curto", 24), "Curto");
        assert_eq!(
            truncate_title("  Linha 1\n\tLinha 2  ", 24),
            "Linha 1 Linha 2"
        );
        let cut = truncate_title("Ação muito longa com acentuação e palavras demais", 12);
        assert!(cut.chars().count() <= 12, "{cut}");
        assert_eq!(cut, "Ação muito…");
        assert!(cut.ends_with('…'), "{cut}");
        assert_eq!(truncate_title("   \n\t  ", 24), "");
    }

    #[test]
    fn fallback_app_name_reads_last_segment_and_capitalizes() {
        assert_eq!(fallback_app_name("org.kde.konsole", "konsole"), "Konsole");
        assert_eq!(
            fallback_app_name("/usr/share/applications/org.kde.dolphin.desktop", "dolphin"),
            "Dolphin"
        );
        assert_eq!(fallback_app_name("", "firefox"), "Firefox");
        assert_eq!(fallback_app_name("", ""), "Janela");
    }

    #[test]
    fn empty_or_invalid_windows_produce_no_menu() {
        assert!(build_window_menu(&[], simple_meta).is_none());
        let bad = [
            win("", "firefox", "firefox", "A"),
            win("a\nb", "x", "x", "B"),
        ];
        assert!(build_window_menu(&bad, simple_meta).is_none());
    }

    #[test]
    fn groups_windows_by_app_in_usage_order_with_single_leaf_and_multi_drawer() {
        let windows = [
            win("{1}", "firefox", "firefox", "Docs Rust"),
            win(
                "{2}",
                "org.kde.konsole",
                "org.kde.konsole",
                "bash — ~/Projetos",
            ),
            win(
                "{3}",
                "firefox",
                "firefox",
                "Email particular muito longo mesmo para testar corte",
            ),
            win("{4}", "org.kde.dolphin", "org.kde.dolphin", "Downloads"),
            win("{5}", "firefox", "firefox", ""),
        ];
        let menu = build_window_menu(&windows, simple_meta).expect("menu");
        assert!(menu.validate().is_ok(), "{:?}", menu.validate());

        // Ordem de uso: Firefox (apareceu primeiro), Konsole, Dolphin.
        let labels: Vec<&str> = menu.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["Firefox", "Konsole", "Dolphin"]);

        // Firefox tem 3 janelas -> gaveta com badge "3" e títulos cortados na ordem de uso.
        let ff = &menu.items[0];
        assert!(ff.is_submenu());
        assert_eq!(ff.action, None);
        assert_eq!(ff.icon.as_deref(), Some("firefox"));
        assert_eq!(window_count_badge(ff).as_deref(), Some("3"));
        assert_eq!(ff.items.len(), 3);
        assert_eq!(ff.items[0].label, "Docs Rust");
        assert_eq!(
            ff.items[0].action,
            Some(Action::FocusWindow { id: "{1}".into() })
        );
        assert!(ff.items[1].label.chars().count() <= MAX_WINDOW_TITLE_CHARS);
        assert!(ff.items[1].label.ends_with('…'));
        assert_eq!(
            ff.items[1].action,
            Some(Action::FocusWindow { id: "{3}".into() })
        );
        // Título vazio vira nome do app numerado.
        assert_eq!(ff.items[2].label, "Firefox 3");
        assert_eq!(
            ff.items[2].action,
            Some(Action::FocusWindow { id: "{5}".into() })
        );

        // Konsole e Dolphin têm 1 janela cada -> folhas diretas, sem badge.
        assert!(!menu.items[1].is_submenu());
        assert_eq!(window_count_badge(&menu.items[1]), None);
        assert_eq!(
            menu.items[1].action,
            Some(Action::FocusWindow { id: "{2}".into() })
        );
        assert_eq!(
            menu.items[2].action,
            Some(Action::FocusWindow { id: "{4}".into() })
        );
    }

    #[test]
    fn more_than_eight_apps_keeps_seven_recent_plus_more_drawer() {
        let windows: Vec<OpenWindow> = (1..=10)
            .map(|i| {
                win(
                    &format!("w{i}"),
                    &format!("app{i}"),
                    &format!("app{i}"),
                    &format!("Janela {i}"),
                )
            })
            .collect();
        let menu = build_window_menu(&windows, simple_meta).expect("menu");
        assert!(menu.validate().is_ok(), "{:?}", menu.validate());
        assert_eq!(menu.items.len(), 8);
        assert_eq!(menu.items[0].label, "App1");
        assert_eq!(menu.items[6].label, "App7");

        let more = &menu.items[7];
        assert_eq!(more.label, MORE_LABEL);
        assert_eq!(more.icon.as_deref(), Some(MORE_ICON));
        assert!(more.is_submenu());
        assert_eq!(more.items.len(), 3);
        assert_eq!(more.items[0].label, "App8");
        assert_eq!(more.items[2].label, "App10");
        assert_eq!(window_count_badge(more).as_deref(), Some("+3"));
    }

    #[test]
    fn more_than_eight_windows_in_same_app_also_chunks_with_more_drawer() {
        let windows: Vec<OpenWindow> = (1..=10)
            .map(|i| win(&format!("w{i}"), "firefox", "firefox", &format!("Aba {i}")))
            .collect();
        let menu = build_window_menu(&windows, simple_meta).expect("menu");
        assert!(menu.validate().is_ok(), "{:?}", menu.validate());
        assert_eq!(menu.items.len(), 1);
        let ff = &menu.items[0];
        assert_eq!(ff.items.len(), 8);
        assert_eq!(ff.items[7].label, MORE_LABEL);
        assert_eq!(ff.items[7].items.len(), 3);
        // Contagem no canto do app reflete todas as 10 janelas, não só 8.
        assert_eq!(window_count_badge(ff).as_deref(), Some("10"));
    }

    #[test]
    fn build_thumbnail_menu_keeps_usage_order_filters_invalid_and_formats_labels() {
        assert!(build_thumbnail_menu(&[], simple_meta).is_none());
        let bad = [
            win("", "firefox", "firefox", "Sem id"),
            win("a\nb", "firefox", "firefox", "Controle no id"),
        ];
        assert!(build_thumbnail_menu(&bad, simple_meta).is_none());

        let long_title = format!("{} FIM", "A".repeat(120));
        let windows = [
            win("{1}", "firefox", "firefox", "Docs Rust"),
            win("{2}", "org.kde.konsole", "org.kde.konsole", ""),
            win("{3}", "firefox", "firefox", &long_title),
            win("", "bad", "bad", "Ignorada"),
            win("{4}", "", "", "   \t\n  "),
        ];
        let menu = build_thumbnail_menu(&windows, |w| {
            if w.id == "{4}" {
                AppMeta {
                    name: String::new(),
                    icon: None,
                }
            } else {
                simple_meta(w)
            }
        })
        .expect("menu P2");

        // Ordem plana preservada, sem agrupar as duas janelas do Firefox.
        assert_eq!(menu.items.len(), 4);
        assert_eq!(menu.items[0].label, "Docs Rust");
        assert_eq!(menu.items[0].description.as_deref(), Some("Firefox"));
        assert_eq!(
            menu.items[0].action,
            Some(Action::FocusWindow { id: "{1}".into() })
        );
        // Título vazio cai no nome do app.
        assert_eq!(menu.items[1].label, "Konsole");
        assert_eq!(menu.items[1].description.as_deref(), Some("Konsole"));
        // Título longo é cortado em <= 100 caracteres com reticências.
        assert!(menu.items[2].label.chars().count() <= 100);
        assert!(menu.items[2].label.ends_with('…'));
        assert_eq!(menu.items[2].description.as_deref(), Some("Firefox"));
        // App e título vazios caem no reserva "Janela".
        assert_eq!(menu.items[3].label, "Janela");
        assert_eq!(menu.items[3].description.as_deref(), Some("Janela"));
    }
}
