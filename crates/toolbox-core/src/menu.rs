//! Modelo do menu radial: árvore de itens, cada um com ação ou submenu.
//!
//! Cada item tem uma descrição curta, mostrada ao lado dele quando está em foco: a do campo
//! `description` ou, sem ela, a padrão da ação ([`default_description`]).
//!
//! Onde vale cada tema: uma gaveta pode ter `theme`, que vale para ela e para as subgavetas
//! que não tiverem o próprio. A ordem de quem vence é gaveta mais funda com tema, depois o
//! tema do botão que abriu o menu, depois o tema geral ([`effective_theme`]). Uma ação com
//! tema próprio usa esse tema na pílula do trabalho, sem mudar as vizinhas. Um item pode ter
//! `highlight` (cor e/ou forma), que muda só ele, por cima do tema em que está
//! ([`MenuItem::effective_highlight`]). Aqui só o formato do nome é validado; se o tema existe
//! é conferido pelo daemon, que conhece os temas do usuário (`load_themes` em
//! `apps/toolboxd/src/settings.rs`).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::action::{Action, ColorFormat, DictationMode, MediaOp, PasteFormat, TextAiOp};
use crate::files::{ImageOp, PdfOp};
use crate::theme::{ItemShape, Rgba, is_valid_theme_name};
use crate::transform::TransformOp;

/// Máximo de itens por nível. Acima de 8, a seleção por direção perde precisão
/// (Kurtenbach & Buxton; ver docs/research/02-kando.md).
pub const MAX_ITEMS_PER_LEVEL: usize = 8;

/// Maior descrição própria aceita, em caracteres: é uma frase curta ao lado do item.
pub const DESCRIPTION_MAX_CHARS: usize = 160;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Menu {
    #[serde(default)]
    pub items: Vec<MenuItem>,
}

/// Item do menu: tem **ou** `action` **ou** `items` (submenu), nunca os dois.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuItem {
    pub label: String,
    /// Nome de ícone (tema freedesktop) ou caminho; opcional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Action>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<MenuItem>,
    /// Descrição própria, mostrada ao lado do item em foco. Ausente ou só espaços: a padrão da
    /// ação ([`MenuItem::description`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Na gaveta, vale para ela e para as subgavetas sem tema próprio. Na ação, escolhe
    /// o tema da pílula desse trabalho. Ausente: herda da gaveta, do botão ou do geral.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// Destaque só deste item, por cima do tema em que ele está.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlight: Option<Highlight>,
    /// Tecla ou combinação (`a`–`z`, `0`–`9`, `F1`–`F12`, setas, `Space` ou `Enter`, com zero ou
    /// mais modificadores `Ctrl`/`Alt`/`Shift`/`Meta`; exceto `Esc` e `Tab`) para escolher este
    /// item enquanto o menu está aberto, de qualquer gaveta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Botão do controle (código evdev, ver [`pad_button_allowed`]) que escolhe este item na
    /// gaveta atual quando o menu foi aberto pelo controle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pad_button: Option<u16>,
}

/// Botões do controle aceitos como atalho de item: X, Y, LB, RB, LT, RT, L3, R3 e Start, mais os
/// botões do mapa genérico (`BTN_TRIGGER`…, `BTN_TRIGGER_HAPPY*`). `A`, `B`, Guide, Select (o
/// gatilho padrão) e o D-pad ficam de fora: servem ao próprio menu.
pub fn pad_button_allowed(code: u16) -> bool {
    matches!(
        code,
        0x133 // BTN_NORTH (X)
        | 0x134 // BTN_WEST (Y)
        | 0x136 // BTN_TL (LB)
        | 0x137 // BTN_TR (RB)
        | 0x138 // BTN_TL2 (LT)
        | 0x139 // BTN_TR2 (RT)
        | 0x13b // BTN_START
        | 0x13d // BTN_THUMBL (L3)
        | 0x13e // BTN_THUMBR (R3)
    ) || (0x120..=0x12f).contains(&code)
        || (0x2c0..=0x2e7).contains(&code)
}

/// Nome curto do botão do controle para o rótulo do menu (`X`, `LB`…); os genéricos viram `B<n>`.
pub fn pad_button_name(code: u16) -> String {
    match code {
        0x133 => "X".into(),
        0x134 => "Y".into(),
        0x136 => "LB".into(),
        0x137 => "RB".into(),
        0x138 => "LT".into(),
        0x139 => "RT".into(),
        0x13b => "Start".into(),
        0x13d => "L3".into(),
        0x13e => "R3".into(),
        other => format!("B{other}"),
    }
}

/// Valida e normaliza a tecla ou combinação de um item do menu: zero ou mais modificadores
/// (`Ctrl`, `Alt`, `Shift`, `Meta`, normalizados na ordem canônica `Ctrl+Alt+Shift+Meta`) + uma
/// tecla (`a`–`z`, `0`–`9`, `F1`–`F12`, setas `Up`/`Down`/`Left`/`Right`, `Space` ou `Enter`).
///
/// Tecla de letra sozinha continua minúscula (`"d"`), preservando configurações existentes;
/// com modificadores, fica maiúscula (`"Ctrl+Shift+D"`). Rejeita `Esc`/`Escape`, `Tab`,
/// modificadores sozinhos ou repetidos, espaços e teclas fora desse conjunto.
pub fn parse_item_key(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let mut parts = raw.split('+');
    let last = parts.next_back()?;
    if last.is_empty() {
        return None;
    }

    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut meta = false;

    for part in parts {
        if part.is_empty() || part.bytes().any(|b| b.is_ascii_whitespace()) {
            return None;
        }
        let slot = match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => &mut ctrl,
            "alt" => &mut alt,
            "shift" => &mut shift,
            "meta" | "super" | "logo" | "win" => &mut meta,
            _ => return None,
        };
        if *slot {
            return None;
        }
        *slot = true;
    }

    if last.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }

    let has_mod = ctrl || alt || shift || meta;
    let key = parse_item_base_key(last, has_mod)?;

    if !has_mod {
        return Some(key);
    }

    let mut out = String::new();
    for (on, name) in [
        (ctrl, "Ctrl"),
        (alt, "Alt"),
        (shift, "Shift"),
        (meta, "Meta"),
    ] {
        if on {
            out.push_str(name);
            out.push('+');
        }
    }
    out.push_str(&key);
    Some(out)
}

fn parse_item_base_key(raw: &str, with_modifiers: bool) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() == 1 {
        let b = bytes[0];
        if b.is_ascii_alphabetic() {
            let ch = if with_modifiers {
                b.to_ascii_uppercase()
            } else {
                b.to_ascii_lowercase()
            } as char;
            return Some(ch.to_string());
        }
        if b.is_ascii_digit() {
            return Some((b as char).to_string());
        }
        return None;
    }
    if (bytes.len() == 2 || bytes.len() == 3) && matches!(bytes[0], b'f' | b'F') {
        let digits = &raw[1..];
        if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n: u8 = digits.parse().ok()?;
        if (1..=12).contains(&n) {
            return Some(format!("F{n}"));
        }
        return None;
    }
    match raw.to_ascii_lowercase().as_str() {
        "up" | "arrowup" => Some("Up".into()),
        "down" | "arrowdown" => Some("Down".into()),
        "left" | "arrowleft" => Some("Left".into()),
        "right" | "arrowright" => Some("Right".into()),
        "space" => Some("Space".into()),
        "enter" | "return" => Some("Enter".into()),
        _ => None,
    }
}

/// `highlight = { color = "#e5484d", shape = "circle" }`: cor e/ou forma próprias de um item.
/// O ícone próprio já é o campo `icon` do item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Highlight {
    /// Cor de destaque (`#rgb`, `#rrggbb` ou `#rrggbbaa`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Rgba>,
    /// Forma do item no lugar da forma do tema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<ItemShape>,
}

/// O que muda num item por cima do tema: o que for `None` segue o tema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ItemHighlight<'a> {
    pub color: Option<Rgba>,
    pub shape: Option<ItemShape>,
    pub icon: Option<&'a str>,
}

impl ItemHighlight<'_> {
    /// Nada a mudar: o item segue o tema.
    pub fn is_empty(&self) -> bool {
        self.color.is_none() && self.shape.is_none() && self.icon.is_none()
    }
}

/// Nome do tema em vigor num nível do menu. `drawer_path` são os índices das gavetas abertas
/// (vazio = raiz), como em [`Menu::item_at`]; `button_theme` é o tema do botão que abriu o menu.
/// Vence a gaveta mais funda do caminho com tema, depois o botão, depois `general`. Um índice
/// que não existe ou que aponta uma ação encerra o caminho ali.
pub fn effective_theme<'a>(
    menu: &'a Menu,
    drawer_path: &[usize],
    button_theme: Option<&'a str>,
    general: &'a str,
) -> &'a str {
    let mut theme = button_theme.unwrap_or(general);
    let mut level = &menu.items;
    for &index in drawer_path {
        let Some(drawer) = level.get(index).filter(|item| item.is_submenu()) else {
            break;
        };
        if let Some(own) = drawer.theme.as_deref() {
            theme = own;
        }
        level = &drawer.items;
    }
    theme
}

impl MenuItem {
    pub fn is_submenu(&self) -> bool {
        !self.items.is_empty()
    }

    /// `true` quando a ação deste item mantém o menu aberto ao ser acionada (ex.: volume).
    pub fn stays_open_in_menu(&self) -> bool {
        self.action.as_ref().is_some_and(Action::stays_open_in_menu)
    }

    /// Tema da pílula deste item no menu ("Tema desta pílula"): o `theme` de uma ação solta.
    /// Numa gaveta, o tema vale para o que está dentro ([`effective_theme`]); no histórico do
    /// clipboard, para a janela dele. Nos dois, a pílula segue o tema do nível.
    pub fn pill_theme(&self) -> Option<&str> {
        match self.action {
            Some(crate::action::Action::ClipboardHistory) | None => None,
            Some(_) if self.is_submenu() => None,
            Some(_) => self.theme.as_deref(),
        }
    }

    /// Destaque próprio deste item (cor, forma e ícone). Não passa para os filhos de uma
    /// gaveta: cada item tem o seu.
    pub fn effective_highlight(&self) -> ItemHighlight<'_> {
        let highlight = self.highlight.unwrap_or_default();
        ItemHighlight {
            color: highlight.color,
            shape: highlight.shape,
            icon: self.icon.as_deref(),
        }
    }

    /// Descrição a mostrar: a própria, se tiver texto, ou a padrão da ação; num submenu,
    /// "Abre: " e os nomes dos filhos.
    pub fn description(&self) -> String {
        if let Some(own) = self.description.as_deref().map(str::trim)
            && !own.is_empty()
        {
            return own.to_owned();
        }
        if self.is_submenu() {
            let names: Vec<&str> = self.items.iter().map(|i| i.label.trim()).collect();
            return format!("Abre: {}", names.join(", "));
        }
        self.action
            .as_ref()
            .map(default_description)
            .unwrap_or_default()
    }
}

/// Descrição padrão de uma ação, em pt-BR: uma frase curta, sem ponto final.
pub fn default_description(action: &Action) -> String {
    match action {
        Action::Launch { command } => {
            let program = command
                .first()
                .map(|exe| exe.rsplit('/').next().unwrap_or(exe))
                .unwrap_or_default();
            format!("Abre o programa {program}")
        }
        Action::OpenUrl { .. } => "Abre o site no navegador".into(),
        Action::OpenPath { .. } => "Abre a pasta ou o arquivo no aplicativo padrão".into(),
        Action::Keys { combo } => keys_description(combo),
        Action::Dictation { mode } => match mode {
            DictationMode::Plain => "Dita e cola o texto como foi falado, sem IA".into(),
            DictationMode::PostProcess => "Dita com o pós-processamento do Handy".into(),
            mode if mode.is_voice_edit() => {
                "Edita o texto selecionado falando o pedido à IA".into()
            }
            DictationMode::Mode(id) => {
                format!("Dita e cola o texto reescrito pela IA (modo {id})")
            }
        },
        Action::DictationCancel => "Cancela o ditado em andamento sem colar nada".into(),
        Action::ClipboardHistory => "Abre o histórico da área de transferência".into(),
        Action::PasteNext => "Cola o próximo item da sequência".into(),
        Action::TextAi { op, .. } => text_ai_description(*op).into(),
        Action::Transform { op, .. } => transform_description(*op).into(),
        Action::ImageTool { op, .. } => image_description(*op).into(),
        Action::PdfTool { op } => pdf_description(*op).into(),
        Action::Screenshot { region: true, .. } => "Captura uma área da tela".into(),
        Action::Screenshot { region: false, .. } => "Captura a tela inteira".into(),
        Action::PickColor { format } => {
            let name = match format {
                ColorFormat::Hex => "hexadecimal",
                ColorFormat::Rgb => "RGB",
                ColorFormat::Hsl => "HSL",
            };
            format!("Copia a cor de um ponto da tela, em {name}")
        }
        Action::Ocr { .. } => "Copia o texto de um recorte da tela".into(),
        Action::Studio { .. } => "Abre o Estúdio com o texto selecionado".into(),
        Action::AskAi => "Pede à IA o que fazer com o texto selecionado".into(),
        Action::Repeat => "Refaz a última ação".into(),
        Action::PadMouse => "Liga ou desliga o modo mouse do controle".into(),
        Action::Snippets => "Abre a lista de frases prontas".into(),
        Action::Snippet { name } => format!("Cola a frase {name}"),
        Action::PasteAs { format } => paste_as_description(*format).into(),
        Action::Media { op } => media_description(*op).into(),
        Action::PinRegion => "Recorta uma área da tela e a fixa por cima das janelas".into(),
        Action::FocusWindow { .. } => "Foca esta janela".into(),
        Action::AskScreen => "Recorta uma área da tela e pergunta à IA sobre ela".into(),
    }
}

/// Atalhos comuns têm nome; os outros mostram a combinação.
fn keys_description(combo: &str) -> String {
    let normalized: String = combo
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase();
    let known = match normalized.as_str() {
        "ctrl+c" => "Copia a seleção",
        "ctrl+v" => "Cola o conteúdo da área de transferência",
        "ctrl+x" => "Recorta a seleção",
        "delete" | "del" => "Exclui a seleção",
        "ctrl+z" => "Desfaz a última ação",
        "ctrl+shift+z" | "ctrl+y" => "Refaz a ação desfeita",
        "ctrl+a" => "Seleciona tudo",
        "ctrl+s" => "Salva o documento",
        "ctrl+f" => "Procura no documento",
        "ctrl+t" => "Abre uma aba nova",
        "ctrl+w" => "Fecha a aba",
        "ctrl+shift+t" => "Reabre a última aba fechada",
        _ => return format!("Envia o atalho {}", combo.trim()),
    };
    known.into()
}

fn text_ai_description(op: TextAiOp) -> &'static str {
    match op {
        TextAiOp::Corrigir => "Corrige ortografia, acentos e pontuação do texto selecionado",
        TextAiOp::Traduzir => "Traduz o texto selecionado entre português e inglês",
        TextAiOp::TraduzirEn => "Traduz o texto selecionado para o inglês",
        TextAiOp::TraduzirPt => "Traduz o texto selecionado para o português",
        TextAiOp::Resumir => "Resume o texto selecionado com IA",
        TextAiOp::Formal => "Reescreve o texto selecionado num tom mais formal",
        TextAiOp::Informal => "Reescreve o texto selecionado num tom mais informal",
        TextAiOp::MaisCurto => "Encurta o texto selecionado sem perder o sentido",
        TextAiOp::Custom => "Reescreve o texto selecionado com a sua instrução",
    }
}

fn transform_description(op: TransformOp) -> &'static str {
    match op {
        TransformOp::Upper => "Passa o texto selecionado para MAIÚSCULAS",
        TransformOp::Lower => "Passa o texto selecionado para minúsculas",
        TransformOp::Title => "Põe o texto selecionado em formato de título",
        TransformOp::CamelCase => "Converte o texto selecionado para camelCase",
        TransformOp::PascalCase => "Converte o texto selecionado para PascalCase",
        TransformOp::SnakeCase => "Converte o texto selecionado para snake_case",
        TransformOp::KebabCase => "Converte o texto selecionado para kebab-case",
        TransformOp::ConstantCase => "Converte o texto selecionado para CONSTANT_CASE",
        TransformOp::SortLines => "Ordena as linhas selecionadas de A a Z",
        TransformOp::SortLinesDesc => "Ordena as linhas selecionadas de Z a A",
        TransformOp::DedupeLines => "Remove as linhas repetidas da seleção",
        TransformOp::ReverseLines => "Inverte a ordem das linhas selecionadas",
        TransformOp::RemoveEmptyLines => "Remove as linhas vazias da seleção",
        TransformOp::Count => "Conta palavras, caracteres e linhas da seleção",
        TransformOp::JsonFormat => "Formata o JSON selecionado com recuo",
        TransformOp::JsonMinify => "Compacta o JSON selecionado numa linha",
        TransformOp::YamlToJson => "Converte o YAML selecionado em JSON",
        TransformOp::JsonToYaml => "Converte o JSON selecionado em YAML",
        TransformOp::Base64Encode => "Codifica o texto selecionado em Base64",
        TransformOp::Base64Decode => "Decodifica o Base64 selecionado",
        TransformOp::UrlEncode => "Codifica o texto selecionado para usar em URL",
        TransformOp::UrlDecode => "Decodifica o texto de URL selecionado",
        TransformOp::Sha256 => "Calcula o hash SHA-256 do texto selecionado",
        TransformOp::Sha1 => "Calcula o hash SHA-1 do texto selecionado",
        TransformOp::Md5 => "Calcula o hash MD5 do texto selecionado",
        TransformOp::Uuid => "Gera um UUID novo e cola no cursor",
        TransformOp::Password => "Gera uma senha aleatória e cola no cursor",
        TransformOp::UnixToDate => "Converte o horário Unix selecionado em data ISO",
        TransformOp::UnixToText => "Converte o horário Unix selecionado em data por extenso",
        TransformOp::DateToUnix => "Converte a data selecionada em horário Unix",
        TransformOp::NowUnix => "Cola a hora atual em horário Unix",
        TransformOp::NowIso => "Cola a hora atual no formato ISO",
        TransformOp::QrCode => "Gera um QR code do texto selecionado",
    }
}

fn image_description(op: ImageOp) -> &'static str {
    match op {
        ImageOp::Convert => "Converte as imagens copiadas para outro formato",
        ImageOp::Compress => "Comprime as imagens copiadas em JPEG",
        ImageOp::Resize => "Redimensiona as imagens copiadas",
        ImageOp::StripMetadata => "Remove os metadados das imagens copiadas",
    }
}

fn pdf_description(op: PdfOp) -> &'static str {
    match op {
        PdfOp::Merge => "Junta os PDFs copiados num só",
        PdfOp::Split => "Separa as páginas do PDF copiado",
        PdfOp::Rotate => "Gira as páginas dos PDFs copiados",
    }
}

fn paste_as_description(format: PasteFormat) -> &'static str {
    match format {
        PasteFormat::PlainText => "Cola o texto da área de transferência sem formatação",
        PasteFormat::OneLine => "Cola o texto do clipboard numa linha só",
        PasteFormat::CleanUrl => "Cola o link do clipboard sem parâmetros de rastreio",
        PasteFormat::Quote => "Cola o texto do clipboard como citação (>)",
        PasteFormat::MarkdownTable => "Cola os dados do clipboard como tabela Markdown",
    }
}

fn media_description(op: MediaOp) -> &'static str {
    match op {
        MediaOp::PlayPause => "Toca ou pausa a mídia atual",
        MediaOp::Next => "Passa para a próxima faixa",
        MediaOp::Previous => "Volta para a faixa anterior",
        MediaOp::VolumeUp => "Aumenta o volume",
        MediaOp::VolumeDown => "Diminui o volume",
    }
}

impl Menu {
    /// Item no caminho de índices (ver [`crate::MenuOutcome::Selected`]).
    pub fn item_at(&self, path: &[usize]) -> Option<&MenuItem> {
        let (first, rest) = path.split_first()?;
        let mut item = self.items.get(*first)?;
        for &i in rest {
            item = item.items.get(i)?;
        }
        Some(item)
    }

    /// Caminho de índices até o primeiro item cuja `key` coincide com `key` (case-insensitive,
    /// buscando na raiz e em todas as gavetas).
    pub fn find_by_key(&self, key: &str) -> Option<Vec<usize>> {
        let target = parse_item_key(key)?;
        let mut path = Vec::new();
        find_key_in_level(&self.items, &target, &mut path).then_some(path)
    }

    /// Caminho de índices até o item (em qualquer gaveta) cujo atalho de controle é `code`.
    /// O botão vale para o menu inteiro: a validação garante que só um item o usa.
    pub fn find_by_pad_button(&self, code: u16) -> Option<Vec<usize>> {
        fn walk(items: &[MenuItem], code: u16, path: &mut Vec<usize>) -> bool {
            for (i, item) in items.iter().enumerate() {
                path.push(i);
                if item.pad_button == Some(code) || walk(&item.items, code, path) {
                    return true;
                }
                path.pop();
            }
            false
        }
        let mut path = Vec::new();
        walk(&self.items, code, &mut path).then_some(path)
    }

    /// Rótulos dos itens (em qualquer gaveta) cujo atalho de controle é `code`. O botão que abre
    /// o menu (`[gamepad] trigger`) nunca chega como atalho: o gesto o descarta.
    pub fn items_with_pad_button(&self, code: u16) -> Vec<String> {
        fn walk(items: &[MenuItem], code: u16, out: &mut Vec<String>) {
            for item in items {
                if item.pad_button == Some(code) {
                    out.push(item.label.clone());
                }
                walk(&item.items, code, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.items, code, &mut out);
        out
    }

    /// Valida a árvore inteira. Devolve todos os problemas encontrados.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        let mut seen_keys = HashMap::new();
        let mut seen_pad = HashMap::new();
        validate_level(
            &self.items,
            "menu",
            &mut seen_keys,
            &mut seen_pad,
            &mut errors,
        );
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

fn find_key_in_level(items: &[MenuItem], target: &str, path: &mut Vec<usize>) -> bool {
    for (i, item) in items.iter().enumerate() {
        path.push(i);
        if item
            .key
            .as_deref()
            .and_then(parse_item_key)
            .is_some_and(|k| k == target)
        {
            return true;
        }
        if item.is_submenu() && find_key_in_level(&item.items, target, path) {
            return true;
        }
        path.pop();
    }
    false
}

fn validate_level(
    items: &[MenuItem],
    path: &str,
    seen_keys: &mut HashMap<String, String>,
    seen_pad: &mut HashMap<u16, String>,
    errors: &mut Vec<String>,
) {
    if items.is_empty() {
        errors.push(format!("{path}: nenhum item"));
    }
    if items.len() > MAX_ITEMS_PER_LEVEL {
        errors.push(format!(
            "{path}: {} itens (máximo {MAX_ITEMS_PER_LEVEL})",
            items.len()
        ));
    }
    for (i, item) in items.iter().enumerate() {
        let here = format!("{path}[{i}] `{}`", item.label);
        if let Some(code) = item.pad_button {
            if !pad_button_allowed(code) {
                errors.push(format!(
                    "{here}: botão do controle {code} não pode ser atalho (A, B, Guide, Select e o D-pad são do menu)"
                ));
            } else if let Some(first) = seen_pad.insert(code, here.clone()) {
                errors.push(format!(
                    "{here}: botão do controle {} repetido no menu (já usado em {first})",
                    pad_button_name(code)
                ));
            }
        }
        if item.label.trim().is_empty() {
            errors.push(format!("{path}[{i}]: rótulo vazio"));
        }
        if let Some(description) = &item.description
            && description.chars().count() > DESCRIPTION_MAX_CHARS
        {
            errors.push(format!(
                "{here}: descrição com mais de {DESCRIPTION_MAX_CHARS} caracteres"
            ));
        }
        if let Some(theme) = &item.theme
            && !is_valid_theme_name(theme)
        {
            errors.push(format!(
                "{here}: tema `{theme}` inválido: use letras minúsculas, dígitos, - e _"
            ));
        }
        if let Some(raw_key) = &item.key {
            match parse_item_key(raw_key) {
                Some(canonical) => {
                    if let Some(first) = seen_keys.get(&canonical) {
                        errors.push(format!(
                            "{here}: tecla `{canonical}` repetida (já usada em {first})"
                        ));
                    } else {
                        seen_keys.insert(canonical, here.clone());
                    }
                }
                None => errors.push(format!(
                    "{here}: tecla `{raw_key}` inválida: use a–z, 0–9, F1–F12, setas, Space ou Enter, com ou sem Ctrl, Alt, Shift ou Meta (exceto Esc e Tab)"
                )),
            }
        }
        match (&item.action, item.is_submenu()) {
            (Some(_), true) => {
                errors.push(format!("{here}: tem `action` e `items` ao mesmo tempo"))
            }
            (None, false) => errors.push(format!("{here}: sem `action` nem `items`")),
            (Some(action), false) => {
                if let Err(e) = action.validate() {
                    errors.push(format!("{here}: {e}"));
                }
            }
            (None, true) => validate_level(&item.items, &here, seen_keys, seen_pad, errors),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::{Action, DictationMode};

    fn leaf(label: &str) -> MenuItem {
        MenuItem {
            label: label.into(),
            icon: None,
            action: Some(Action::Dictation {
                mode: DictationMode::Plain,
            }),
            items: vec![],
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        }
    }

    #[test]
    fn studio_default_description() {
        let action = Action::Studio {
            open: crate::action::StudioOpen::Last,
            tool: None,
        };
        assert_eq!(
            default_description(&action),
            "Abre o Estúdio com o texto selecionado"
        );
    }

    #[test]
    fn item_at_follows_submenus() {
        let menu = Menu {
            items: vec![
                leaf("a"),
                MenuItem {
                    label: "sub".into(),
                    icon: None,
                    action: None,
                    items: vec![leaf("b"), leaf("c")],
                    description: None,
                    theme: None,
                    highlight: None,
                    key: None,
                    pad_button: None,
                },
            ],
        };
        assert_eq!(menu.item_at(&[1, 1]).map(|i| i.label.as_str()), Some("c"));
        assert!(menu.item_at(&[1, 5]).is_none());
        assert!(menu.item_at(&[]).is_none());
        assert!(menu.validate().is_ok());
    }

    #[test]
    fn rejects_too_many_and_ambiguous_items() {
        let mut menu = Menu {
            items: (0..9).map(|i| leaf(&i.to_string())).collect(),
        };
        menu.items[0].items.push(leaf("x"));
        let errors = menu.validate().unwrap_err();
        assert!(errors.iter().any(|e| e.contains("máximo")));
        assert!(errors.iter().any(|e| e.contains("ao mesmo tempo")));
    }

    fn with_action(action: Action) -> MenuItem {
        MenuItem {
            action: Some(action),
            ..leaf("x")
        }
    }

    #[test]
    fn default_description_follows_the_action_and_op() {
        let d = |a: Action| with_action(a).description();
        assert_eq!(
            d(Action::Keys {
                combo: "ctrl+c".into()
            }),
            "Copia a seleção"
        );
        assert_eq!(
            d(Action::Keys {
                combo: " Delete ".into()
            }),
            "Exclui a seleção"
        );
        assert_eq!(
            d(Action::Keys {
                combo: "ctrl+alt+k".into()
            }),
            "Envia o atalho ctrl+alt+k"
        );
        assert_eq!(
            d(Action::Launch {
                command: vec!["/usr/bin/konsole".into(), "-e".into()]
            }),
            "Abre o programa konsole"
        );
        assert_eq!(
            d(Action::Transform {
                op: TransformOp::Uuid,
                length: None
            }),
            "Gera um UUID novo e cola no cursor"
        );
        assert_eq!(
            d(Action::TextAi {
                op: TextAiOp::Resumir,
                instruction: None
            }),
            "Resume o texto selecionado com IA"
        );
        assert_eq!(
            d(Action::Dictation {
                mode: DictationMode::Plain
            }),
            "Dita e cola o texto como foi falado, sem IA"
        );
        assert_eq!(
            d(Action::Dictation {
                mode: DictationMode::voice_edit()
            }),
            "Edita o texto selecionado falando o pedido à IA"
        );
    }

    #[test]
    fn every_op_has_a_short_distinct_description() {
        let mut all: Vec<String> = TransformOp::ALL
            .iter()
            .map(|op| transform_description(*op).to_owned())
            .collect();
        all.extend(
            [
                TextAiOp::Corrigir,
                TextAiOp::Traduzir,
                TextAiOp::TraduzirEn,
                TextAiOp::TraduzirPt,
                TextAiOp::Resumir,
                TextAiOp::Formal,
                TextAiOp::Informal,
                TextAiOp::MaisCurto,
                TextAiOp::Custom,
            ]
            .map(|op| text_ai_description(op).to_owned()),
        );
        all.extend(
            [
                ImageOp::Convert,
                ImageOp::Compress,
                ImageOp::Resize,
                ImageOp::StripMetadata,
            ]
            .map(|op| image_description(op).to_owned()),
        );
        all.extend(
            [PdfOp::Merge, PdfOp::Split, PdfOp::Rotate].map(|op| pdf_description(op).to_owned()),
        );
        all.extend(PasteFormat::ALL.map(|f| paste_as_description(f).to_owned()));
        all.extend(MediaOp::ALL.map(|op| media_description(op).to_owned()));
        for text in &all {
            assert!(!text.is_empty() && text.chars().count() <= 64, "{text}");
            assert!(!text.ends_with('.'), "sem ponto final: {text}");
        }
        let mut unique = all.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), all.len(), "descrições repetidas");
    }

    #[test]
    fn own_description_wins_and_blank_falls_back_to_the_default() {
        let mut item = with_action(Action::Keys {
            combo: "ctrl+v".into(),
        });
        item.description = Some("  Cola aqui  ".into());
        assert_eq!(item.description(), "Cola aqui");
        item.description = Some("   ".into());
        assert_eq!(
            item.description(),
            "Cola o conteúdo da área de transferência"
        );
    }

    #[test]
    fn submenu_description_lists_the_children() {
        let sub = MenuItem {
            label: "Editar".into(),
            icon: None,
            action: None,
            items: vec![leaf("Copiar"), leaf("Colar"), leaf("Excluir")],
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        };
        assert_eq!(sub.description(), "Abre: Copiar, Colar, Excluir");
    }

    #[test]
    fn rejects_overlong_description() {
        let mut item = leaf("a");
        item.description = Some("x".repeat(DESCRIPTION_MAX_CHARS + 1));
        let menu = Menu { items: vec![item] };
        let errors = menu.validate().unwrap_err();
        assert!(errors[0].contains("descrição"), "{errors:?}");
        let toml_item: MenuItem = toml::from_str(
            "label = \"Excluir\"\ndescription = \"Apaga\"\naction = { type = \"keys\", combo = \"delete\" }\n",
        )
        .expect("TOML válido");
        assert_eq!(toml_item.description(), "Apaga");
    }

    #[test]
    fn item_key_parses_and_validates_single_key() {
        // Letras a-z, dígitos 0-9 e F1-F12 são aceitos (case-insensitive na leitura).
        for (raw, expected) in [
            ("a", "a"),
            ("z", "z"),
            ("A", "a"),
            ("0", "0"),
            ("9", "9"),
            ("F1", "F1"),
            ("F12", "F12"),
            ("f5", "F5"),
        ] {
            assert_eq!(parse_item_key(raw).as_deref(), Some(expected), "{raw}");
            let mut item = leaf("Item");
            item.key = Some(raw.into());
            let menu = Menu { items: vec![item] };
            assert!(menu.validate().is_ok(), "{raw}: {:?}", menu.validate());
        }

        // Teclas fora do conjunto, vazio, Esc/Tab e formatos inválidos são rejeitados e o
        // erro cita o caminho do item.
        for bad in [
            "",
            " ",
            "ab",
            "F0",
            "F01",
            "F13",
            "Escape",
            "Tab",
            "Ctrl+Tab",
            "Ctrl+Escape",
            "ç",
            "+",
            " a",
        ] {
            assert_eq!(parse_item_key(bad), None, "{bad}");
            let mut item = leaf("Copiar");
            item.key = Some(bad.into());
            let menu = Menu { items: vec![item] };
            let errors = menu.validate().expect_err(bad);
            assert!(
                errors.iter().any(|e| e.contains("menu[0] `Copiar`")),
                "{bad}: {errors:?}"
            );
        }

        // Round-trip TOML: `key` é opcional e omitido quando `None`.
        let with_key: MenuItem = toml::from_str(
            "label = \"Copiar\"\nkey = \"c\"\naction = { type = \"keys\", combo = \"ctrl+c\" }\n",
        )
        .expect("TOML válido");
        assert_eq!(with_key.key.as_deref(), Some("c"));
        let without_key = leaf("SemTecla");
        let serialized = toml::to_string(&without_key).expect("serializa");
        assert!(!serialized.contains("key"), "{serialized}");
    }

    #[test]
    fn pad_button_allows_face_shoulder_and_stick_clicks_but_not_a_b_guide_dpad() {
        for ok in [
            0x133, 0x134, 0x136, 0x137, 0x138, 0x139, 0x13b, 0x13d, 0x13e, 0x121, 0x2c0,
        ] {
            assert!(pad_button_allowed(ok), "{ok:#x}");
        }
        // A, B, Select, Guide, D-pad (BTN_DPAD_*) e códigos aleatórios.
        for bad in [
            0x130, 0x131, 0x13a, 0x13c, 0x220, 0x221, 0x222, 0x223, 0x1, 0x110,
        ] {
            assert!(!pad_button_allowed(bad), "{bad:#x}");
        }
        assert_eq!(pad_button_name(0x133), "X");
        assert_eq!(pad_button_name(0x136), "LB");
    }

    #[test]
    fn pad_button_is_validated_and_duplicates_are_errors_in_the_whole_menu() {
        let mut a = leaf("A");
        a.pad_button = Some(0x133);
        let mut b = leaf("B");
        b.pad_button = Some(0x133);
        let dup = Menu {
            items: vec![a.clone(), b],
        };
        let errors = dup.validate().expect_err("botão repetido");
        assert!(errors.iter().any(|e| e.contains("repetido")), "{errors:?}");
        // O botão vale para o menu inteiro: em gavetas diferentes também é conflito, e a
        // mensagem cita os dois rótulos.
        let mut inner = leaf("Dentro");
        inner.pad_button = Some(0x133);
        let mut drawer = leaf("Gaveta");
        drawer.action = None;
        drawer.items = vec![inner];
        let nested = Menu {
            items: vec![a.clone(), drawer.clone()],
        };
        let errors = nested.validate().expect_err("conflito entre gavetas");
        assert!(
            errors
                .iter()
                .any(|e| e.contains("`Dentro`") && e.contains("`A`") && e.contains("repetido")),
            "{errors:?}"
        );
        // Duas gavetas diferentes, cada uma com o mesmo botão num item de dentro.
        let mut other = drawer.clone();
        other.label = "Outra".into();
        other.items[0].label = "Dentro 2".into();
        let mut first = drawer.clone();
        first.items[0].pad_button = Some(0x133);
        let two = Menu {
            items: vec![first, other],
        };
        assert!(two.validate().is_err());
        // A própria gaveta pode ter o botão, desde que ninguém mais o use.
        let mut drawer_with_button = drawer;
        drawer_with_button.items[0].pad_button = None;
        drawer_with_button.pad_button = Some(0x134);
        let ok = Menu {
            items: vec![a.clone(), drawer_with_button],
        };
        assert!(ok.validate().is_ok(), "{:?}", ok.validate());
        let mut bad = leaf("Ruim");
        bad.pad_button = Some(0x130);
        assert!(Menu { items: vec![bad] }.validate().is_err());
        // TOML: opcional e omitido quando `None`.
        assert!(
            !toml::to_string(&leaf("x"))
                .expect("serializa")
                .contains("pad_button")
        );
        let parsed: MenuItem = toml::from_str(
            "label = \"X\"\npad_button = 307\naction = { type = \"keys\", combo = \"ctrl+c\" }\n",
        )
        .expect("lê");
        assert_eq!(parsed.pad_button, Some(307));
    }

    #[test]
    fn find_by_pad_button_searches_every_drawer() {
        let mut inner = leaf("Dentro");
        inner.pad_button = Some(0x134);
        let mut drawer = leaf("Gaveta");
        drawer.action = None;
        drawer.items = vec![leaf("Antes"), inner];
        drawer.pad_button = Some(0x133);
        let menu = Menu {
            items: vec![leaf("Raiz"), drawer],
        };
        assert_eq!(menu.find_by_pad_button(0x133), Some(vec![1]));
        assert_eq!(menu.find_by_pad_button(0x134), Some(vec![1, 1]));
        assert_eq!(menu.find_by_pad_button(0x136), None);
    }
    #[test]
    fn duplicate_item_key_in_same_button_menu_is_error() {
        let mut root_item = leaf("Copiar");
        root_item.key = Some("c".into());
        let mut drawer_item = leaf("Cortar");
        drawer_item.key = Some("C".into());
        let menu = Menu {
            items: vec![
                root_item,
                MenuItem {
                    label: "Editar".into(),
                    icon: None,
                    action: None,
                    items: vec![drawer_item],
                    description: None,
                    theme: None,
                    highlight: None,
                    key: None,
                    pad_button: None,
                },
            ],
        };
        let errors = menu.validate().expect_err("tecla repetida no mesmo menu");
        assert!(
            errors
                .iter()
                .any(|e| e.contains("menu[0] `Copiar`") && e.contains("`Editar`[0] `Cortar`")),
            "{errors:?}"
        );
        assert_eq!(menu.find_by_key("c"), Some(vec![0]));
    }

    #[test]
    fn item_key_accepts_modifier_combos_and_normalizes() {
        for (raw, expected) in [
            ("ctrl+shift+d", "Ctrl+Shift+D"),
            ("shift+ctrl+d", "Ctrl+Shift+D"),
            ("CTRL+SHIFT+D", "Ctrl+Shift+D"),
            ("meta+shift+alt+ctrl+a", "Ctrl+Alt+Shift+Meta+A"),
            ("super+control+f5", "Ctrl+Meta+F5"),
            ("alt+0", "Alt+0"),
            ("ctrl+space", "Ctrl+Space"),
            ("alt+enter", "Alt+Enter"),
            ("ctrl+return", "Ctrl+Enter"),
            ("shift+up", "Shift+Up"),
            ("ctrl+alt+down", "Ctrl+Alt+Down"),
            ("meta+left", "Meta+Left"),
            ("ctrl+right", "Ctrl+Right"),
            ("space", "Space"),
            ("enter", "Enter"),
            ("up", "Up"),
            ("down", "Down"),
            ("left", "Left"),
            ("right", "Right"),
        ] {
            assert_eq!(parse_item_key(raw).as_deref(), Some(expected), "{raw}");
            let mut item = leaf("Ação");
            item.key = Some(raw.into());
            let menu = Menu { items: vec![item] };
            assert!(menu.validate().is_ok(), "{raw}: {:?}", menu.validate());
            assert_eq!(menu.find_by_key(expected), Some(vec![0]), "{raw}");
        }

        // Modificadores sozinhos, duplicados ou fora de posição são rejeitados.
        for bad in [
            "Ctrl",
            "Ctrl+Shift",
            "Ctrl+ctrl+d",
            "Meta+super+a",
            "d+ctrl",
            "ctrl+",
            "+d",
            "ctrl++d",
            "ctrl+a+b",
        ] {
            assert_eq!(parse_item_key(bad), None, "{bad}");
        }
    }

    #[test]
    fn single_key_still_works() {
        for (raw, expected) in [
            ("d", "d"),
            ("D", "d"),
            ("a", "a"),
            ("z", "z"),
            ("0", "0"),
            ("9", "9"),
            ("F1", "F1"),
            ("f12", "F12"),
        ] {
            assert_eq!(parse_item_key(raw).as_deref(), Some(expected), "{raw}");
        }
        let item: MenuItem = toml::from_str(
            "label = \"Ditar\"\nkey = \"d\"\naction = { type = \"keys\", combo = \"ctrl+v\" }\n",
        )
        .expect("TOML existente com key = \"d\" continua válido");
        assert_eq!(item.key.as_deref(), Some("d"));
        let menu = Menu { items: vec![item] };
        assert!(menu.validate().is_ok());
        assert_eq!(menu.find_by_key("d"), Some(vec![0]));
        assert_eq!(menu.find_by_key("D"), Some(vec![0]));
        // `d` não casa com `Ctrl+D`.
        assert_eq!(menu.find_by_key("Ctrl+D"), None);
    }

    #[test]
    fn duplicate_combo_in_same_button_is_error() {
        let mut root_item = leaf("Copiar");
        root_item.key = Some("ctrl+shift+d".into());
        let mut drawer_item = leaf("Duplicar");
        drawer_item.key = Some("Shift+Ctrl+D".into());
        let menu = Menu {
            items: vec![
                root_item,
                MenuItem {
                    label: "Editar".into(),
                    icon: None,
                    action: None,
                    items: vec![drawer_item],
                    description: None,
                    theme: None,
                    highlight: None,
                    key: None,
                    pad_button: None,
                },
            ],
        };
        let errors = menu
            .validate()
            .expect_err("combinação repetida no mesmo menu");
        assert!(
            errors.iter().any(|e| e.contains("Ctrl+Shift+D")
                && e.contains("menu[0] `Copiar`")
                && e.contains("`Editar`[0] `Duplicar`")),
            "{errors:?}"
        );

        // `d` e `Ctrl+D` são combinações distintas: permitidas no mesmo menu.
        let mut a = leaf("Um");
        a.key = Some("d".into());
        let mut b = leaf("Dois");
        b.key = Some("Ctrl+D".into());
        let distinct = Menu { items: vec![a, b] };
        assert!(distinct.validate().is_ok(), "{:?}", distinct.validate());
    }

    #[test]
    fn esc_and_tab_rejected() {
        for bad in [
            "Esc",
            "esc",
            "Escape",
            "Ctrl+Esc",
            "Ctrl+Escape",
            "Shift+Esc",
            "Tab",
            "tab",
            "Ctrl+Tab",
            "Alt+Tab",
            "Shift+Tab",
            "Meta+Tab",
        ] {
            assert_eq!(parse_item_key(bad), None, "{bad}");
            let mut item = leaf("Proibido");
            item.key = Some(bad.into());
            let menu = Menu { items: vec![item] };
            assert!(menu.validate().is_err(), "{bad} deveria ser rejeitado");
        }
    }
}

#[cfg(test)]
mod theme_tests {
    use super::*;
    use crate::action::{Action, DictationMode};
    use crate::theme::{ItemShape, Rgba};

    fn leaf(label: &str) -> MenuItem {
        MenuItem {
            label: label.into(),
            icon: None,
            action: Some(Action::Dictation {
                mode: DictationMode::Plain,
            }),
            items: vec![],
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        }
    }

    fn drawer(label: &str, theme: Option<&str>, items: Vec<MenuItem>) -> MenuItem {
        MenuItem {
            label: label.into(),
            icon: None,
            action: None,
            items,
            description: None,
            theme: theme.map(Into::into),
            highlight: None,
            key: None,
            pad_button: None,
        }
    }

    #[test]
    fn so_a_acao_solta_tem_tema_de_pilula() {
        let mut own = leaf("a");
        own.theme = Some("pixel".into());
        assert_eq!(own.pill_theme(), Some("pixel"));
        assert_eq!(leaf("b").pill_theme(), None);
        assert_eq!(
            drawer("g", Some("pixel"), vec![leaf("c")]).pill_theme(),
            None
        );
        let mut history = leaf("h");
        history.action = Some(Action::ClipboardHistory);
        history.theme = Some("pixel".into());
        assert_eq!(history.pill_theme(), None);
    }

    /// Raiz: [0] folha, [1] gaveta "cyberpunk" com [1,0] subgaveta sem tema e
    /// [1,1] subgaveta "bauhaus"; [2] gaveta sem tema.
    fn menu() -> Menu {
        Menu {
            items: vec![
                leaf("a"),
                drawer(
                    "neon",
                    Some("cyberpunk"),
                    vec![
                        drawer("herda", None, vec![leaf("x")]),
                        drawer("própria", Some("bauhaus"), vec![leaf("y")]),
                    ],
                ),
                drawer("simples", None, vec![leaf("z")]),
            ],
        }
    }

    #[test]
    fn root_uses_button_theme_then_general() {
        let m = menu();
        assert_eq!(effective_theme(&m, &[], None, "toolbox"), "toolbox");
        assert_eq!(
            effective_theme(&m, &[], Some("memphis"), "toolbox"),
            "memphis"
        );
        // Gaveta sem tema não muda nada: o botão continua valendo.
        assert_eq!(
            effective_theme(&m, &[2], Some("memphis"), "toolbox"),
            "memphis"
        );
    }

    #[test]
    fn drawer_theme_is_inherited_by_subdrawers() {
        let m = menu();
        assert_eq!(effective_theme(&m, &[1], None, "toolbox"), "cyberpunk");
        assert_eq!(effective_theme(&m, &[1, 0], None, "toolbox"), "cyberpunk");
    }

    #[test]
    fn subdrawer_own_theme_wins() {
        let m = menu();
        assert_eq!(effective_theme(&m, &[1, 1], None, "toolbox"), "bauhaus");
    }

    #[test]
    fn drawer_wins_over_button() {
        let m = menu();
        assert_eq!(
            effective_theme(&m, &[1], Some("memphis"), "toolbox"),
            "cyberpunk"
        );
        assert_eq!(
            effective_theme(&m, &[1, 1], Some("memphis"), "toolbox"),
            "bauhaus"
        );
    }

    #[test]
    fn path_beyond_the_tree_stops_at_the_last_drawer() {
        let m = menu();
        // Índice inexistente ou folha no caminho: vale a última gaveta encontrada.
        assert_eq!(effective_theme(&m, &[1, 9], None, "toolbox"), "cyberpunk");
        assert_eq!(
            effective_theme(&m, &[0, 0], Some("memphis"), "toolbox"),
            "memphis"
        );
    }

    #[test]
    fn highlight_changes_only_its_item() {
        let mut m = menu();
        m.items[1].items[0].items[0].highlight = Some(Highlight {
            color: Some(Rgba::new(0xe5, 0x48, 0x4d, 255)),
            shape: Some(ItemShape::Circle),
        });
        m.items[1].items[0].items[0].icon = Some("edit-copy".into());
        let marked = m.item_at(&[1, 0, 0]).expect("existe");
        let h = marked.effective_highlight();
        assert_eq!(h.color, Some(Rgba::new(0xe5, 0x48, 0x4d, 255)));
        assert_eq!(h.shape, Some(ItemShape::Circle));
        assert_eq!(h.icon, Some("edit-copy"));
        // A gaveta de cima e os vizinhos ficam como o tema manda.
        assert!(
            m.item_at(&[1, 0])
                .expect("existe")
                .effective_highlight()
                .is_empty()
        );
        assert!(
            m.item_at(&[0])
                .expect("existe")
                .effective_highlight()
                .is_empty()
        );
        // O destaque não muda o tema da gaveta.
        assert_eq!(effective_theme(&m, &[1, 0], None, "toolbox"), "cyberpunk");
    }

    #[test]
    fn toml_accepts_drawer_theme_and_item_highlight() {
        let src = r##"
            [[items]]
            label = "Neon"
            theme = "cyberpunk"
            [[items.items]]
            label = "Copiar"
            highlight = { color = "#e5484d", shape = "circle" }
            action = { type = "keys", combo = "ctrl+c" }
            [[items.items]]
            label = "Colar"
            highlight = { shape = "diamond" }
            action = { type = "keys", combo = "ctrl+v" }
        "##;
        let m: Menu = toml::from_str(src).expect("TOML válido");
        assert!(m.validate().is_ok(), "{:?}", m.validate());
        assert_eq!(m.items[0].theme.as_deref(), Some("cyberpunk"));
        let copiar = m.item_at(&[0, 0]).expect("existe");
        assert_eq!(
            copiar.highlight,
            Some(Highlight {
                color: Some(Rgba::new(0xe5, 0x48, 0x4d, 255)),
                shape: Some(ItemShape::Circle),
            })
        );
        let colar = m.item_at(&[0, 1]).expect("existe").effective_highlight();
        assert_eq!((colar.color, colar.shape), (None, Some(ItemShape::Diamond)));
        // Cor fora do formato e forma desconhecida são erro de leitura.
        let bad_color = "label = \"a\"\nhighlight = { color = \"vermelho\" }\n";
        assert!(toml::from_str::<MenuItem>(bad_color).is_err());
        let bad_shape = "label = \"a\"\nhighlight = { shape = \"estrela\" }\n";
        assert!(toml::from_str::<MenuItem>(bad_shape).is_err());
        let unknown = "label = \"a\"\nhighlight = { cor = \"#fff\" }\n";
        assert!(toml::from_str::<MenuItem>(unknown).is_err());
    }

    #[test]
    fn validation_checks_theme_names_for_drawers_and_actions() {
        let mut m = menu();
        m.items[1].theme = Some("Meu Tema".into());
        m.items[0].theme = Some("cyberpunk".into());
        let errors = m.validate().expect_err("nome inválido");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors.iter().any(|e| e.contains("`Meu Tema`")),
            "{errors:?}"
        );
        m.items[1].theme = Some("pixel".into());
        assert!(m.validate().is_ok(), "{:?}", m.validate());
    }

    /// Cinco níveis de gaveta dentro de gaveta, cada um com `per_level` itens.
    fn nested(depth: usize, per_level: usize) -> Menu {
        let mut level: Vec<MenuItem> = (0..per_level).map(|i| leaf(&format!("f{i}"))).collect();
        for d in (0..depth).rev() {
            let mut items: Vec<MenuItem> =
                (1..per_level).map(|i| leaf(&format!("n{d}-{i}"))).collect();
            let theme = (d == 2).then_some("bauhaus");
            items.insert(0, drawer(&format!("g{d}"), theme, level));
            level = items;
        }
        Menu { items: level }
    }

    #[test]
    fn five_levels_of_drawers_are_valid() {
        let m = nested(5, MAX_ITEMS_PER_LEVEL);
        assert!(m.validate().is_ok(), "{:?}", m.validate());
        let deepest = [0, 0, 0, 0, 0, 0];
        assert_eq!(m.item_at(&deepest).map(|i| i.label.as_str()), Some("f0"));
        // g2 (caminho [0, 0, 0]) tem tema: vale para g3 e g4, abaixo dela.
        assert_eq!(effective_theme(&m, &[0, 0], None, "toolbox"), "toolbox");
        assert_eq!(
            effective_theme(&m, &[0, 0, 0, 0, 0], None, "toolbox"),
            "bauhaus"
        );
        // Mais fundo ainda (8 níveis) continua válido.
        assert!(nested(8, 2).validate().is_ok());
    }

    #[test]
    fn eight_items_limit_applies_to_each_level() {
        let mut m = nested(5, MAX_ITEMS_PER_LEVEL);
        // Nono item só no quarto nível: o erro aponta esse nível e nenhum outro.
        let level4 = &mut m.items[0].items[0].items[0].items[0].items;
        level4.push(leaf("nono"));
        let errors = m.validate().expect_err("nível com 9 itens");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("9 itens"), "{errors:?}");
        assert!(errors[0].contains("`g3`"), "{errors:?}");
    }
}
