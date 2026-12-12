//! KRunner: o que a busca do Plasma acha no ToolBox (itens do menu e ferramentas do Estúdio)
//! e o que acontece ao escolher. O serviço D-Bus fica em `toolbox_linux::krunner`.
//!
//! Também aplica uma ferramenta do Estúdio no clipboard (`toolboxd ctl estudio-aplicar`).
//! Nenhum texto do clipboard, nem a busca digitada, vai para o log.

use std::collections::BTreeMap;
use std::io;

use toolbox_core::menu::{Menu, MenuItem};
use toolbox_core::studio::{
    ToolCtx, ToolOutput, ToolRef, ToolShape, ToolSpec, fold, run_tool, system_random, tool, tools,
};
use toolbox_core::{Action, Config};

/// Máximo de resultados por busca.
pub const MAX_MATCHES: usize = 10;

/// Um resultado da busca.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// `menu:<índices>:<rótulo>`, `menus:<nome>:<índices>:<rótulo>` (menu extra) ou
    /// `studio:<ferramenta>[#variante]`.
    pub id: String,
    pub title: String,
    pub subtitle: &'static str,
    pub icon: String,
    pub relevance: f64,
}

pub const SUBTITLE_STUDIO: &str = "ToolBox · Estúdio · aplica no clipboard";
pub const SUBTITLE_ACTION: &str = "ToolBox · ação";

/// Os menus em que a busca procura: o principal e os extras (`[menus.*]`).
#[derive(Debug, Clone, PartialEq)]
pub struct Menus {
    pub main: Menu,
    pub named: BTreeMap<String, Menu>,
    /// Tema geral (`theme`): o dos níveis sem tema próprio.
    pub theme: String,
}

impl From<&Config> for Menus {
    fn from(config: &Config) -> Self {
        Menus {
            main: config.menu.clone(),
            named: config.menus.clone(),
            theme: config.theme.clone(),
        }
    }
}

/// O que um resultado escolhido faz.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// A ação do item e o tema do nível em que ele está: o do item, senão o da gaveta mais
    /// funda com tema, senão o geral. A busca não vem de um botão, então o tema do botão não
    /// entra.
    Action(Action, String),
    Studio(ToolRef),
}

/// Por que a ferramenta não foi aplicada. Nenhuma variante carrega o texto da pessoa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyError {
    UnknownTool,
    NoClipboardText,
    Tool(String),
    NotText,
    TooLarge,
    Clipboard(String),
}

/// Posição do `needle` no texto já dobrado: começo (0) ou meio (1).
fn rank(text: &str, needle: &str) -> Option<u8> {
    let text = fold(text);
    if text.starts_with(needle) {
        Some(0)
    } else {
        text.contains(needle).then_some(1)
    }
}

fn found(rank: u8, id: String, title: String, subtitle: &'static str, icon: &str) -> (u8, Found) {
    let relevance = match rank {
        0 => 0.9,
        1 => 0.7,
        _ => 0.5,
    };
    let found = Found {
        id,
        title,
        subtitle,
        icon: icon.to_owned(),
        relevance,
    };
    (rank, found)
}

/// `prefix` é o começo do id: `menu` ou `menus:<nome>`.
fn menu_matches(
    items: &[MenuItem],
    prefix: &str,
    path: &str,
    needle: &str,
    out: &mut Vec<(u8, Found)>,
) {
    for (i, item) in items.iter().enumerate() {
        let here = if path.is_empty() {
            i.to_string()
        } else {
            format!("{path}.{i}")
        };
        if item.action.is_none() {
            menu_matches(&item.items, prefix, &here, needle, out);
        } else if let Some(r) = rank(&item.label, needle) {
            let icon = item
                .icon
                .as_deref()
                .unwrap_or(toolbox_linux::app_icon::NAME);
            let id = format!("{prefix}:{here}:{}", item.label);
            out.push(found(r, id, item.label.clone(), SUBTITLE_ACTION, icon));
        }
    }
}

/// Só o que dá para aplicar no clipboard: comparar pede um segundo texto.
/// Fora do KRunner: comparar (precisa de dois textos) e as ferramentas manuais, como o
/// "Pedir à IA", que só rodam por um clique dentro do Estúdio.
fn applicable(spec: &ToolSpec) -> bool {
    spec.shape != ToolShape::Compare && !spec.is_manual()
}

fn studio_matches(needle: &str, out: &mut Vec<(u8, Found)>) {
    const ICON: &str = "accessories-text-editor";
    for spec in tools().iter().filter(|t| applicable(t)) {
        let by_name = rank(spec.name, needle).or_else(|| {
            spec.keywords
                .iter()
                .any(|k| fold(k).contains(needle))
                .then_some(2)
        });
        if let Some(r) = by_name {
            let id = format!("studio:{}", spec.id);
            out.push(found(r, id, spec.name.to_owned(), SUBTITLE_STUDIO, ICON));
        }
        for v in spec.variants {
            if let Some(r) = rank(v.label, needle) {
                let id = format!("studio:{}#{}", spec.id, v.id);
                let title = format!("{} → {}", spec.name, v.label);
                out.push(found(r, id, title, SUBTITLE_STUDIO, ICON));
            }
        }
    }
}

/// Itens do menu e ferramentas que casam com `query`, sem diferenciar acento nem maiúscula:
/// primeiro os que começam com ela. Menos de 2 caracteres não busca nada (o KRunner chama a
/// cada tecla).
pub fn matches(menus: &Menus, query: &str) -> Vec<Found> {
    let needle = fold(query.trim());
    if needle.chars().count() < 2 {
        return Vec::new();
    }
    let mut out = Vec::new();
    menu_matches(&menus.main.items, "menu", "", &needle, &mut out);
    for (name, menu) in &menus.named {
        let prefix = format!("menus:{name}");
        menu_matches(&menu.items, &prefix, "", &needle, &mut out);
    }
    studio_matches(&needle, &mut out);
    // Estável: no empate ficam o menu e depois a ordem de fábrica.
    out.sort_by_key(|(r, _)| *r);
    out.into_iter().take(MAX_MATCHES).map(|(_, f)| f).collect()
}

/// A ação de `<índices>:<rótulo>` em `menu`, se o item ainda for o mesmo, com o tema do nível
/// dele ([`Target::Action`]).
fn menu_action(menu: &Menu, rest: &str, general: &str) -> Option<Target> {
    let (path, label) = rest.split_once(':')?;
    let path: Vec<usize> = path
        .split('.')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let item = menu.item_at(&path)?;
    let action = (item.label == label)
        .then(|| item.action.clone())
        .flatten()?;
    let drawer = &path[..path.len().saturating_sub(1)];
    let theme = item
        .theme
        .as_deref()
        .unwrap_or_else(|| toolbox_core::menu::effective_theme(menu, drawer, None, general));
    Some(Target::Action(action, theme.to_owned()))
}

/// O alvo de um resultado nos menus em vigor agora. Um item que mudou de lugar ou de rótulo
/// desde a busca não vale: melhor nada do que a ação errada.
pub fn resolve(menus: &Menus, id: &str) -> Option<Target> {
    if let Some(rest) = id.strip_prefix("menu:") {
        menu_action(&menus.main, rest, &menus.theme)
    } else if let Some(rest) = id.strip_prefix("menus:") {
        // O nome do menu é livre (pode ter `:`): casa pelos nomes que existem.
        menus.named.iter().find_map(|(name, menu)| {
            let rest = rest.strip_prefix(name.as_str())?.strip_prefix(':')?;
            menu_action(menu, rest, &menus.theme)
        })
    } else {
        let tool = ToolRef(id.strip_prefix("studio:")?.to_owned());
        tool.resolve()
            .is_some_and(applicable)
            .then_some(Target::Studio(tool))
    }
}

impl ApplyError {
    /// Frase curta para a pílula e para o terminal.
    pub fn message(&self) -> String {
        match self {
            ApplyError::UnknownTool => "ferramenta desconhecida".into(),
            ApplyError::NoClipboardText => "o clipboard não tem um texto que dê para usar".into(),
            ApplyError::Tool(m) | ApplyError::Clipboard(m) => m.clone(),
            ApplyError::NotText => "essa ferramenta só mostra um relatório; abra o Estúdio".into(),
            ApplyError::TooLarge => "o resultado é grande demais para o clipboard".into(),
        }
    }

    /// Só o tipo, para o log.
    pub fn kind(&self) -> &'static str {
        match self {
            ApplyError::UnknownTool => "ferramenta",
            ApplyError::NoClipboardText => "sem_texto",
            ApplyError::Tool(_) => "erro_da_ferramenta",
            ApplyError::NotText => "sem_resultado",
            ApplyError::TooLarge => "grande_demais",
            ApplyError::Clipboard(_) => "clipboard",
        }
    }
}

/// Roda a ferramenta (com a variante) no texto do clipboard e devolve o resultado a ele. Em
/// qualquer falha o clipboard fica como estava. `read` devolve `None` para imagem, segredo ou
/// texto acima do limite.
pub fn apply(
    reference: &ToolRef,
    read: impl FnOnce() -> io::Result<Option<String>>,
    copy: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), ApplyError> {
    let spec = reference
        .resolve()
        .filter(|s| applicable(s))
        .and_then(|_| tool(reference.tool_id()))
        .ok_or(ApplyError::UnknownTool)?;
    let values = match reference.variant() {
        Some(v) => spec.values_for_variant(v).ok_or(ApplyError::UnknownTool)?,
        None => spec.default_values(),
    };
    let input = if spec.shape == ToolShape::Generate {
        String::new()
    } else {
        read()
            .map_err(|_| ApplyError::Clipboard("não consegui ler o clipboard".into()))?
            .filter(|t| !t.is_empty())
            .ok_or(ApplyError::NoClipboardText)?
    };
    let ctx = ToolCtx {
        original: &input,
        second: None,
        now_unix: toolbox_core::studio::run_ctx_fns().0,
        utc_offset: toolbox_linux::localtime::utc_offset,
        random: system_random,
    };
    match run_tool(spec, &ctx, &input, &values) {
        Ok(ToolOutput::Text(out)) if out.len() > toolbox_linux::clipboard::MAX_TEXT_BYTES => {
            Err(ApplyError::TooLarge)
        }
        Ok(ToolOutput::Text(out)) => copy(&out).map_err(ApplyError::Clipboard),
        Ok(_) => Err(ApplyError::NotText),
        Err(e) => Err(ApplyError::Tool(e.message())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_ai_tool_never_offered() {
        let ai = tools()
            .iter()
            .find(|t| t.is_manual())
            .expect("o Estúdio tem ao menos uma ferramenta manual (Pedir à IA)");
        assert!(!applicable(ai));
        let mut out = Vec::new();
        studio_matches(&fold(ai.name), &mut out);
        assert!(out.iter().all(|(_, f)| f.title != ai.name));
    }

    fn item(label: &str, action: Action) -> MenuItem {
        MenuItem {
            label: label.into(),
            icon: None,
            action: Some(action),
            items: Vec::new(),
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        }
    }

    fn menu() -> Menu {
        let mut drawer = item("Gaveta de transferência", Action::ClipboardHistory);
        drawer.action = None;
        drawer.items = vec![item("Área de transferência", Action::ClipboardHistory)];
        Menu {
            items: vec![item("Cancelar ditado", Action::DictationCancel), drawer],
        }
    }

    #[test]
    fn menu_item_without_icon_shows_the_toolbox_icon() {
        let found = matches(&only(menu()), "cancelar ditado");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].icon, "toolbox");
        let mut with_icon = menu();
        with_icon.items[0].icon = Some("media-record".into());
        assert_eq!(
            matches(&only(with_icon), "cancelar ditado")[0].icon,
            "media-record"
        );
    }

    #[test]
    fn match_finds_menu_items_and_studio_tools_without_accents() {
        let found = matches(&only(menu()), "area de transferencia");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].title, "Área de transferência");
        assert_eq!(found[0].subtitle, SUBTITLE_ACTION);
        assert_eq!(found[0].id, "menu:1.0:Área de transferência");

        let found = matches(&only(menu()), "maiusculas");
        let upper = found.iter().find(|f| f.id == "studio:text.case#upper");
        assert_eq!(
            upper.map(|f| (f.title.as_str(), f.subtitle)),
            Some(("Caixa → MAIÚSCULAS", SUBTITLE_STUDIO)),
            "{found:?}"
        );
        // Gaveta não é ação; busca curta demais não devolve nada.
        assert!(matches(&only(menu()), "gaveta").is_empty());
        assert!(matches(&only(menu()), "a").is_empty());
        assert!(matches(&only(menu()), "   ").is_empty());
        // Ferramentas que comparam dois textos não dão para aplicar no clipboard.
        for t in tools().iter().filter(|t| t.shape == ToolShape::Compare) {
            assert!(
                matches(&only(menu()), t.name)
                    .iter()
                    .all(|f| f.id != format!("studio:{}", t.id)),
                "{}",
                t.id
            );
        }
    }

    fn only(main: Menu) -> Menus {
        Menus {
            main,
            named: Default::default(),
            theme: "geral".into(),
        }
    }

    /// O resultado de um item leva o tema do nível em que ele está (o dele, senão o da gaveta,
    /// senão o geral): a janela que ele abre fica no mesmo tema que teria pelo radial.
    #[test]
    fn menu_result_keeps_the_theme_of_its_drawer() {
        let mut m = menu();
        m.items[1].theme = Some("pixel".into());
        m.items[1]
            .items
            .push(item("Frases da gaveta", Action::Snippets));
        m.items[1].items[1].theme = Some("memphis".into());
        let mut menus = only(m.clone());
        assert_eq!(
            resolve(&menus, "menu:1.0:Área de transferência"),
            Some(Target::Action(Action::ClipboardHistory, "pixel".into()))
        );
        assert_eq!(
            resolve(&menus, "menu:1.1:Frases da gaveta"),
            Some(Target::Action(Action::Snippets, "memphis".into()))
        );
        assert_eq!(
            resolve(&menus, "menu:0:Cancelar ditado"),
            Some(Target::Action(Action::DictationCancel, "geral".into()))
        );
        // Menu extra: a mesma regra dentro dele.
        menus.named.insert("frente".into(), m);
        assert_eq!(
            resolve(&menus, "menus:frente:1.0:Área de transferência"),
            Some(Target::Action(Action::ClipboardHistory, "pixel".into()))
        );
    }

    #[test]
    fn krunner_finds_items_in_named_menus() {
        let mut menus = only(menu());
        let front = |label: &str, action| Menu {
            items: vec![item(label, action)],
        };
        menus.named.insert(
            "frente".into(),
            front("Histórico da frente", Action::ClipboardHistory),
        );
        menus.named.insert(
            "outro: menu".into(),
            front("Parar: ditado", Action::DictationCancel),
        );
        for (query, expected) in [
            ("historico da frente", Action::ClipboardHistory),
            ("parar: ditado", Action::DictationCancel),
        ] {
            let found = matches(&menus, query);
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(
                resolve(&menus, &found[0].id),
                Some(Target::Action(expected, "geral".into()))
            );
        }
        // O menu extra sumiu entre a busca e a escolha: nada roda, nem pelo principal.
        let id = matches(&menus, "historico da frente")[0].id.clone();
        menus.named.clear();
        assert_eq!(resolve(&menus, &id), None);
    }

    #[test]
    fn match_limits_results_to_10() {
        let found = matches(&only(menu()), "ar");
        assert_eq!(found.len(), MAX_MATCHES);
        assert!(found.windows(2).all(|w| w[0].relevance >= w[1].relevance));
    }

    #[test]
    fn run_dispatches_action() {
        let m = only(menu());
        assert_eq!(
            resolve(&m, "menu:0:Cancelar ditado"),
            Some(Target::Action(Action::DictationCancel, "geral".into()))
        );
        assert_eq!(
            resolve(&m, "menu:1.0:Área de transferência"),
            Some(Target::Action(Action::ClipboardHistory, "geral".into()))
        );
        assert_eq!(
            resolve(&m, "studio:text.case#upper"),
            Some(Target::Studio(ToolRef("text.case#upper".into())))
        );
        // O menu mudou entre a busca e a escolha: nada roda.
        assert_eq!(resolve(&m, "menu:0:Outro rótulo"), None);
        assert_eq!(resolve(&m, "menu:9:Cancelar ditado"), None);
        assert_eq!(resolve(&m, "studio:nao.existe"), None);
        assert_eq!(resolve(&m, "lixo"), None);
    }

    #[test]
    fn apply_puts_the_result_in_the_clipboard() {
        let mut copied = String::new();
        let result = apply(
            &ToolRef("text.case#upper".into()),
            || Ok(Some("olá".into())),
            |t| {
                copied = t.to_owned();
                Ok(())
            },
        );
        assert_eq!(result, Ok(()));
        assert_eq!(copied, "OLÁ");
    }

    #[test]
    fn apply_leaves_the_clipboard_alone_on_binary_big_or_secret_content() {
        // `read_clipboard_text` devolve `None` para imagem, segredo ou acima do limite.
        let result = apply(
            &ToolRef("text.case#upper".into()),
            || Ok(None),
            |_| panic!("não pode copiar"),
        );
        assert_eq!(result, Err(ApplyError::NoClipboardText));
        // Resultado acima do teto do clipboard também não é copiado.
        let big = "a".repeat(toolbox_linux::clipboard::MAX_TEXT_BYTES + 1);
        let result = apply(
            &ToolRef("text.case#upper".into()),
            || Ok(Some(big)),
            |_| panic!("não pode copiar"),
        );
        assert_eq!(result, Err(ApplyError::TooLarge));
    }
}
