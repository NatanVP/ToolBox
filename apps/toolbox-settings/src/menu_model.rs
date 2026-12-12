//! Lógica do editor do menu, sem interface: árvore, gaveta aberta, seleção, catálogo de ações,
//! desfazer/refazer e contagem de alterações. A página (`menu_page.rs`) só desenha e chama
//! estes métodos, por isso tudo aqui é testável sem janela.
//!
//! O caminho da gaveta aberta é uma lista de índices, como em [`Menu::item_at`]: vazio é o menu
//! principal e não há limite de profundidade. O limite de 8 itens vale para cada nível
//! ([`MAX_ITEMS_PER_LEVEL`]).
use std::collections::BTreeMap;
use toolbox_core::action::{ColorFormat, MediaOp, PasteFormat, TextAiOp, is_window_switch_combo};
use toolbox_core::config::{ButtonRole, ButtonWindowSwitchers, ButtonsConfig};
use toolbox_core::files::{ImageFormat, ImageOp, PdfOp};
use toolbox_core::menu::{Highlight, MAX_ITEMS_PER_LEVEL};
use toolbox_core::transform::TransformOp;

use toolbox_core::studio::{Category as StudioCategory, StudioConfig, StudioOpen};
use toolbox_core::{
    Action, Config, DictationMode, Menu, MenuItem, Rgba, SideButton, WindowSwitcher,
};

/// Passos guardados para desfazer; acima disso os mais antigos saem.
const HISTORY_LIMIT: usize = 200;

/// Nome do nível mais alto no caminho clicável.
pub const ROOT_NAME: &str = "Menu principal";

/// Nome do menu próprio criado para o botão da frente ao escolher "Menu radial".
pub const FORWARD_MENU_NAME: &str = "frente";

/// Atalhos prontos oferecidos em fichas no modo Atalho.
pub const KEY_PRESETS: [&str; 6] = [
    "Alt+Tab",
    "Meta+Tab",
    "Meta",
    "Ctrl+Alt+T",
    "Meta+D",
    "Print",
];

/// Os três modos de um botão lateral na página Menu (D1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonMode {
    RadialMenu,
    Action,
    Keys,
}

impl ButtonMode {
    pub const ALL: [ButtonMode; 3] = [ButtonMode::RadialMenu, ButtonMode::Action, ButtonMode::Keys];

    pub fn label(self) -> &'static str {
        match self {
            ButtonMode::RadialMenu => "Menu radial",
            ButtonMode::Action => "Uma ação",
            ButtonMode::Keys => "Atalho",
        }
    }
}

/// Modo correspondente ao papel do botão (`None` só se estiver desligado).
pub fn button_mode(role: &ButtonRole) -> Option<ButtonMode> {
    match role {
        ButtonRole::RadialMenu { .. } => Some(ButtonMode::RadialMenu),
        ButtonRole::Action {
            action: Action::Keys { .. },
        } => Some(ButtonMode::Keys),
        ButtonRole::Action { .. } | ButtonRole::Dictation { .. } => Some(ButtonMode::Action),
        ButtonRole::Disabled => None,
    }
}

/// Frase exibida sob o rótulo de cada botão no mouse anotado.
pub fn button_sentence(role: &ButtonRole, entries: &[CatalogEntry]) -> String {
    match role {
        ButtonRole::RadialMenu { .. } => "Segurar abre o menu radial".into(),
        ButtonRole::Action {
            action: Action::Keys { combo },
        } => {
            if combo.trim().is_empty() {
                "Segurar aperta um atalho".into()
            } else {
                format!("Segurar aperta {combo}")
            }
        }
        ButtonRole::Action { action } => format!("Segurar faz {}", action_label(action, entries)),
        ButtonRole::Dictation {
            mode: Some(DictationMode::Plain),
        } => "Segurar faz Ditado sem IA".into(),
        ButtonRole::Dictation { mode: Some(m) } if m.is_voice_edit() => {
            "Segurar faz Editar por voz".into()
        }
        ButtonRole::Dictation { .. } => "Segurar faz Ditado".into(),
        ButtonRole::Disabled => "Segurar não faz nada".into(),
    }
}

/// Nome amigável de uma ação (usa o nome do catálogo quando ela corresponde a um cartão).
pub fn action_label(action: &Action, entries: &[CatalogEntry]) -> String {
    if let Some(entry) = entries
        .iter()
        .find(|e| matches!(&e.kind, EntryKind::Action(a) if a == action))
    {
        return entry.item_name().to_owned();
    }
    match action {
        Action::Screenshot { region: true, .. } => "Capturar região".into(),
        Action::Screenshot { region: false, .. } => "Capturar tela".into(),
        Action::Keys { combo } => combo.clone(),
        Action::Dictation {
            mode: DictationMode::Plain,
        } => "Ditado sem IA".into(),
        Action::Dictation { mode } if mode.is_voice_edit() => "Editar por voz".into(),
        Action::Dictation { .. } => "Ditado com IA".into(),
        Action::DictationCancel => "Cancelar ditado".into(),
        Action::ClipboardHistory => "Histórico".into(),
        Action::PasteNext => "Colar o próximo".into(),
        Action::Studio { .. } => "Estúdio".into(),
        Action::Launch { command } => command
            .first()
            .cloned()
            .unwrap_or_else(|| "Abrir aplicativo".into()),
        Action::OpenUrl { .. } => "Abrir site".into(),
        Action::OpenPath { .. } => "Abrir pasta".into(),
        Action::TextAi { op, .. } => op.label().to_owned(),
        Action::AskAi => "Pedir à IA".into(),
        Action::AskScreen => "Perguntar sobre a tela".into(),
        Action::Transform { op, .. } => op.label().to_owned(),
        Action::ImageTool { .. } => "Imagem".into(),
        Action::PdfTool { .. } => "PDF".into(),
        Action::PickColor { .. } => "Conta-gotas".into(),
        Action::Ocr { .. } => "Texto da tela".into(),
        Action::Snippets => "Frases".into(),
        Action::Snippet { name } => name.clone(),
        Action::Repeat => "Repetir".into(),
        Action::PadMouse => "Controle como mouse".into(),
        Action::PasteAs { format } => format.label().to_owned(),
        Action::Media { op } => op.label().to_owned(),
        Action::PinRegion => "Fixar na tela".into(),
        Action::FocusWindow { .. } => "Focar janela".into(),
    }
}

/// Ícone sugerido para uma ação (do catálogo ou por variante).
pub fn action_icon<'a>(action: &Action, entries: &'a [CatalogEntry]) -> Option<&'a str> {
    if let Some(entry) = entries
        .iter()
        .find(|e| matches!(&e.kind, EntryKind::Action(a) if a == action))
    {
        return Some(entry.icon);
    }
    Some(match action {
        Action::Screenshot { region: true, .. } => "transform-crop",
        Action::Screenshot { region: false, .. } => "camera-photo",
        Action::Keys { .. } => "input-keyboard",
        Action::Dictation { .. } => "audio-input-microphone",
        Action::DictationCancel => "dialog-cancel",
        Action::ClipboardHistory => "klipper",
        Action::PasteNext => "edit-paste",
        Action::Studio { .. } => "format-text-code",
        Action::Launch { .. } => "applications-other",
        Action::OpenUrl { .. } => "internet-web-browser",
        Action::OpenPath { .. } => "system-file-manager",
        Action::TextAi { .. } | Action::AskAi => "tools-wizard",
        Action::Transform { op, .. } => transform_icon(*op),
        Action::ImageTool { .. } => "image-x-generic",
        Action::PdfTool { .. } => "application-pdf",
        Action::PickColor { .. } => "color-picker",
        Action::Ocr { .. } => "edit-select-text",
        Action::Snippets | Action::Snippet { .. } => "insert-text",
        Action::Repeat => "view-refresh",
        Action::PadMouse => "input-mouse",
        Action::PasteAs { .. } => "edit-paste",
        Action::Media { op } => media_icon(*op),
        Action::PinRegion => "window-pin",
        Action::AskScreen => "transform-crop",
        Action::FocusWindow { .. } => "applications-other",
    })
}

/// Categoria aproximada de uma ação, para a cor do ícone no cartão de Uma ação.
pub fn action_category(action: &Action, entries: &[CatalogEntry]) -> Category {
    if let Some(entry) = entries
        .iter()
        .find(|e| matches!(&e.kind, EntryKind::Action(a) if a == action))
    {
        return entry.category;
    }
    match action {
        Action::Screenshot { .. }
        | Action::Ocr { .. }
        | Action::PickColor { .. }
        | Action::ImageTool { .. }
        | Action::PinRegion => Category::Capture,
        Action::Dictation { mode } if mode.is_voice_edit() => Category::Ai,
        Action::Dictation { .. } | Action::DictationCancel => Category::Dictation,
        Action::TextAi { .. } | Action::AskAi | Action::AskScreen => Category::Ai,
        Action::Launch { .. }
        | Action::OpenUrl { .. }
        | Action::OpenPath { .. }
        | Action::Keys { .. } => Category::Apps,
        Action::ClipboardHistory
        | Action::PasteNext
        | Action::PdfTool { .. }
        | Action::Repeat
        | Action::PadMouse
        | Action::Media { .. }
        | Action::FocusWindow { .. } => Category::System,
        Action::Transform { .. }
        | Action::Studio { .. }
        | Action::Snippets
        | Action::Snippet { .. }
        | Action::PasteAs { .. } => Category::Text,
    }
}

/// Nome e ícone de uma gaveta recém-criada.
pub const NEW_DRAWER_NAME: &str = "Gaveta nova";
pub const DRAWER_ICON: &str = "folder";

/// Cores do destaque por item, na ordem do seletor. `None` é seguir o tema.
pub const HIGHLIGHTS: [(Option<&str>, &str); 6] = [
    (None, "Seguir o tema"),
    (Some("#e5484d"), "Vermelho"),
    (Some("#f5a623"), "Laranja"),
    (Some("#30a46c"), "Verde"),
    (Some("#3e63dd"), "Azul"),
    (Some("#8e4ec6"), "Roxo"),
];

/// Ícones do seletor: nome do tema de ícones (o mesmo que o `MenuItem.icon` guarda) e as
/// palavras em português usadas na busca e na dica.
pub const ICONS: &[(&str, &str)] = &[
    ("audio-input-microphone", "Microfone, ditado"),
    ("edit-copy", "Copiar"),
    ("edit-paste", "Colar, prancheta"),
    ("edit-cut", "Tesoura, recortar"),
    ("edit-delete", "Lixeira, excluir"),
    ("edit-clear", "Limpar, borracha"),
    ("edit-entry", "Editar, lápis"),
    ("klipper", "Histórico, área de transferência"),
    ("view-refresh", "Repetir, refazer"),
    ("insert-text", "Frases prontas"),
    ("tools-wizard", "Varinha, brilho, IA"),
    ("tools-check-spelling", "Corrigir, ortografia"),
    ("preferences-desktop-locale", "Globo, idioma, traduzir"),
    ("view-list-text", "Linhas, resumo, lista"),
    ("camera-photo", "Câmera, captura, print"),
    ("transform-crop", "Região, seleção, recorte"),
    ("edit-select-text", "Texto da tela, OCR"),
    ("color-picker", "Conta-gotas, cor"),
    ("applications-other", "Apps, grade, aplicativos"),
    ("utilities-terminal", "Terminal, console"),
    ("system-file-manager", "Arquivos, gerenciador"),
    ("folder", "Pasta, gaveta"),
    ("preferences-system", "Engrenagem, configurações"),
    ("input-keyboard", "Teclado, atalho"),
    ("internet-web-browser", "Site, navegador, internet"),
    ("media-playback-start", "Tocar, pausar, mídia, música"),
    ("media-skip-forward", "Próxima faixa, avançar, mídia"),
    ("media-skip-backward", "Faixa anterior, voltar, mídia"),
    ("audio-volume-high", "Aumentar volume, som, áudio"),
    ("audio-volume-low", "Diminuir volume, som, áudio"),
    ("format-text-code", "Código, texto"),
    ("format-text-uppercase", "Maiúsculas, caixa"),
    ("view-calendar", "Calendário, data"),
    ("chronometer", "Relógio, hora"),
    ("document-encrypt", "Cadeado, codificar"),
    ("dialog-password", "Senha, chave"),
    ("view-barcode-qr", "QR code"),
    ("image-x-generic", "Imagem, foto"),
    ("application-pdf", "PDF, documento"),
    ("mail-message-new", "E-mail, mensagem, formal"),
    ("face-smile", "Sorriso, informal"),
    ("text-plain", "Texto simples"),
    ("dialog-cancel", "Cancelar, parar"),
    ("applications-graphics", "Gráficos, desenho"),
    ("window-pin", "Fixar na tela, alfinete, recorte"),
];

/// Ícones cujo nome ou palavras contêm `query` (sem diferenciar maiúsculas nem acentos).
pub fn search_icons(query: &str) -> Vec<(&'static str, &'static str)> {
    let query = fold(query.trim());
    ICONS
        .iter()
        .copied()
        .filter(|(name, words)| {
            query.is_empty() || fold(&format!("{name} {words}")).contains(&query)
        })
        .collect()
}

/// Palavras do ícone, para a dica; `None` se o nome não está no seletor.
pub fn icon_words(name: &str) -> Option<&'static str> {
    ICONS.iter().find(|(n, _)| *n == name).map(|(_, w)| *w)
}

// ------------------------------------------------------------------------------------------
// Catálogo
// ------------------------------------------------------------------------------------------

/// Categorias do catálogo, na ordem das abas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Text,
    Capture,
    Dictation,
    Ai,
    Apps,
    System,
    Drawers,
}

impl Category {
    pub const ALL: [Category; 7] = [
        Category::Text,
        Category::Capture,
        Category::Dictation,
        Category::Ai,
        Category::Apps,
        Category::System,
        Category::Drawers,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Text => "Texto",
            Category::Capture => "Captura",
            Category::Dictation => "Ditado",
            Category::Ai => "IA",
            Category::Apps => "Apps e atalhos",
            Category::System => "Sistema",
            Category::Drawers => "Gavetas",
        }
    }
}

/// O que um cartão do catálogo põe no menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryKind {
    Action(Action),
    Drawer,
}

/// Um cartão do catálogo: nome, ícone, frase do que faz e um exemplo de uso.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntry {
    pub category: Category,
    pub name: String,
    pub icon: &'static str,
    pub phrase: String,
    pub example: String,
    pub kind: EntryKind,
    /// Filhos prontos de uma gaveta do catálogo (vazio para ações e para "Gaveta nova").
    pub items: Vec<MenuItem>,
}

impl CatalogEntry {
    /// Nome que o item recebe no menu: sem as reticências de "Abrir site…".
    pub fn item_name(&self) -> &str {
        self.name.trim_end_matches('…')
    }

    fn matches(&self, category: Option<Category>, query: &str) -> bool {
        category.is_none_or(|c| c == self.category)
            && text_matches(
                query,
                &self.name,
                &self.phrase,
                &self.example,
                self.category,
            )
    }

    /// A entrada genérica "Abrir aplicativo…": escolhê-la pede a lista de apps instalados em
    /// vez de gravar o comando de exemplo do catálogo.
    pub fn is_app_picker(&self) -> bool {
        self.name == OPEN_APP_NAME
    }
}

/// Nome da entrada genérica que abre o seletor de apps.
pub const OPEN_APP_NAME: &str = "Abrir aplicativo…";

/// Predicado de busca do catálogo, único para o editor do menu e para a tabela do modo mouse:
/// `query` (já sem acento nem maiúscula) no nome, na frase, no exemplo ou no nome da categoria.
pub fn text_matches(
    query: &str,
    name: &str,
    phrase: &str,
    example: &str,
    category: Category,
) -> bool {
    // "abrir app" é como se fala; o nome do cartão é "Abrir aplicativo".
    let alias = if name.trim_end_matches('…') == OPEN_APP_NAME.trim_end_matches('…') {
        "abrir app"
    } else {
        ""
    };
    query.is_empty()
        || fold(&format!(
            "{name} {phrase} {example} {} {alias}",
            category.label()
        ))
        .contains(query)
}

/// Monta o catálogo só com ações que o `toolbox-core` tem. `ai_dictation` é o modo do "Ditado
/// com IA" (o `dictation.default_mode` da configuração, que sempre existe).
pub fn catalog(ai_dictation: DictationMode) -> Vec<CatalogEntry> {
    use Category::*;
    let mut out = Vec::new();
    let mut add = |category, name: &str, icon, phrase: &str, example: &str, action| {
        out.push(CatalogEntry {
            category,
            name: name.into(),
            icon,
            phrase: phrase.into(),
            example: example.into(),
            kind: EntryKind::Action(action),
            items: Vec::new(),
        });
    };
    let keys = |combo: &str| Action::Keys {
        combo: combo.into(),
    };
    add(
        Text,
        "Copiar",
        "edit-copy",
        "Copia o que está selecionado.",
        "um trecho de e-mail",
        keys("ctrl+c"),
    );
    add(
        Text,
        "Colar",
        "edit-paste",
        "Cola o que está na área de transferência.",
        "num formulário",
        keys("ctrl+v"),
    );
    for format in PasteFormat::OFFERED {
        let action = Action::PasteAs { format };
        let phrase = format!("{}.", toolbox_core::menu::default_description(&action));
        add(
            Text,
            paste_as_catalog_name(format),
            "edit-paste",
            &phrase,
            paste_as_example(format),
            action,
        );
    }
    add(
        Text,
        "Estúdio",
        "format-text-code",
        "Abre o texto selecionado no Estúdio, com as ferramentas de texto, dev e dados.",
        "limpar, ordenar e formatar um JSON",
        Action::Studio {
            open: StudioOpen::Last,
            tool: None,
        },
    );
    add(
        Text,
        "Excluir",
        "edit-delete",
        "Apaga o texto selecionado, como a tecla Delete.",
        "uma frase inteira sem ir ao teclado",
        keys("delete"),
    );
    add(
        Text,
        "Recortar",
        "edit-cut",
        "Copia e tira o texto selecionado.",
        "mover um parágrafo",
        keys("ctrl+x"),
    );
    for op in TransformOp::ALL {
        let action = Action::Transform { op, length: None };
        let phrase = format!("{}.", toolbox_core::menu::default_description(&action));
        add(
            Text,
            op.label(),
            transform_icon(op),
            &phrase,
            transform_example(op),
            action,
        );
    }

    add(
        Capture,
        "Capturar tela",
        "camera-photo",
        "Tira um print da tela inteira.",
        "mostrar um erro",
        Action::Screenshot {
            region: false,
            directory: None,
        },
    );
    add(
        Capture,
        "Capturar região",
        "transform-crop",
        "Abre a seleção, igual ao Meta+Shift+S.",
        "recortar um gráfico",
        Action::Screenshot {
            region: true,
            directory: None,
        },
    );
    add(
        Capture,
        "Texto da tela",
        "edit-select-text",
        "Copia o texto de uma área que você seleciona.",
        "um código numa imagem",
        Action::Ocr {
            cloud_consent: false,
            language: "auto".into(),
            model: None,
        },
    );
    add(
        Capture,
        "Conta-gotas",
        "color-picker",
        "Copia a cor de qualquer ponto da tela em #hex.",
        "#ff6363 de um botão",
        Action::PickColor {
            format: ColorFormat::Hex,
        },
    );
    let image = |op, format, quality, percent| Action::ImageTool {
        op,
        format,
        quality,
        max_width: None,
        percent,
    };
    add(
        Capture,
        "Imagem para PNG",
        "image-x-generic",
        "Converte as imagens copiadas para PNG.",
        "um print em WebP",
        image(ImageOp::Convert, Some(ImageFormat::Png), None, None),
    );
    add(
        Capture,
        "Imagem para JPEG",
        "image-x-generic",
        "Converte as imagens copiadas para JPEG.",
        "uma foto para anexar",
        image(ImageOp::Convert, Some(ImageFormat::Jpeg), None, None),
    );
    add(
        Capture,
        "Imagem para WebP",
        "image-x-generic",
        "Converte as imagens copiadas para WebP.",
        "imagens de um site",
        image(ImageOp::Convert, Some(ImageFormat::Webp), None, None),
    );
    add(
        Capture,
        "Comprimir imagem",
        "image-x-generic",
        "Comprime as imagens copiadas em JPEG.",
        "uma foto grande demais para o e-mail",
        image(ImageOp::Compress, None, Some(80), None),
    );
    add(
        Capture,
        "Metade do tamanho",
        "image-x-generic",
        "Reduz as imagens copiadas à metade.",
        "um print enorme",
        image(ImageOp::Resize, None, None, Some(50)),
    );
    add(
        Capture,
        "Remover metadados",
        "edit-clear",
        "Tira local e câmera das imagens copiadas.",
        "antes de publicar uma foto",
        image(ImageOp::StripMetadata, None, None, None),
    );
    add(
        Capture,
        "Fixar na tela",
        "window-pin",
        "Recorta uma região e a mantém flutuando sempre por cima.",
        "deixar um código ou tabela visível enquanto trabalha",
        Action::PinRegion,
    );

    add(
        Dictation,
        "Ditado com IA",
        "audio-input-microphone",
        "Escreve o que você fala onde está o cursor, revisado pela IA.",
        "responder uma mensagem",
        Action::Dictation { mode: ai_dictation },
    );
    add(
        Dictation,
        "Ditado sem IA",
        "text-plain",
        "Cola o texto como foi falado, sem nada sair do computador.",
        "uma anotação rápida",
        Action::Dictation {
            mode: DictationMode::Plain,
        },
    );
    add(
        Dictation,
        "Cancelar ditado",
        "dialog-cancel",
        "Para a gravação sem colar nada.",
        "desistir no meio da frase",
        Action::DictationCancel,
    );

    let ai = |op| Action::TextAi {
        op,
        instruction: None,
    };
    add(
        Ai,
        "Corrigir texto",
        "tools-check-spelling",
        "Corrige gramática e digitação do texto selecionado.",
        "antes de enviar",
        ai(TextAiOp::Corrigir),
    );
    add(
        Ai,
        "Traduzir",
        "preferences-desktop-locale",
        "Traduz o texto selecionado e cola no lugar.",
        "português para inglês",
        ai(TextAiOp::Traduzir),
    );
    add(
        Ai,
        "Traduzir para o inglês",
        "preferences-desktop-locale",
        "Traduz sempre para o inglês.",
        "um e-mail para fora",
        ai(TextAiOp::TraduzirEn),
    );
    add(
        Ai,
        "Traduzir para o português",
        "preferences-desktop-locale",
        "Traduz sempre para o português.",
        "uma documentação em inglês",
        ai(TextAiOp::TraduzirPt),
    );
    add(
        Ai,
        "Resumir",
        "view-list-text",
        "Encurta o texto selecionado em poucas linhas.",
        "um artigo longo",
        ai(TextAiOp::Resumir),
    );
    add(
        Ai,
        "Mais formal",
        "mail-message-new",
        "Reescreve o texto selecionado num tom mais formal.",
        "uma mensagem para o chefe",
        ai(TextAiOp::Formal),
    );
    add(
        Ai,
        "Mais informal",
        "face-smile",
        "Reescreve o texto selecionado num tom mais leve.",
        "um recado para amigos",
        ai(TextAiOp::Informal),
    );
    add(
        Ai,
        "Mais curto",
        "view-list-text",
        "Encurta o texto selecionado sem perder o sentido.",
        "um parágrafo que ficou longo",
        ai(TextAiOp::MaisCurto),
    );
    add(
        Ai,
        "Pedir à IA",
        "tools-wizard",
        "Pergunta o que fazer com o texto selecionado e copia o resultado.",
        "\"transforme em e-mail\"",
        Action::AskAi,
    );
    add(
        Ai,
        "Perguntar sobre a tela",
        "transform-crop",
        "Recorta uma área e pergunta à IA: explicar, traduzir, erro ou tabela.",
        "uma mensagem de erro numa janela",
        Action::AskScreen,
    );
    add(
        Ai,
        "Instrução própria…",
        "tools-wizard",
        "Reescreve o texto selecionado do jeito que você pedir.",
        "\"escreva como tópicos\"",
        Action::TextAi {
            op: TextAiOp::Custom,
            instruction: Some("Reescreva o texto de forma mais clara".into()),
        },
    );
    add(
        Ai,
        "Editar por voz",
        "audio-input-microphone",
        "Edita o texto selecionado falando o pedido à IA.",
        "\"deixe mais formal\"",
        Action::Dictation {
            mode: DictationMode::voice_edit(),
        },
    );

    add(
        Apps,
        OPEN_APP_NAME,
        "applications-other",
        "Abre o aplicativo que você escolher.",
        "Firefox",
        Action::Launch {
            command: vec!["konsole".into()],
        },
    );
    add(
        Apps,
        "Abrir site…",
        "internet-web-browser",
        "Abre um endereço no navegador.",
        "seu e-mail",
        Action::OpenUrl {
            url: "https://".into(),
        },
    );
    add(
        Apps,
        "Abrir pasta…",
        "system-file-manager",
        "Abre uma pasta ou um arquivo no aplicativo padrão.",
        "a pasta Downloads",
        Action::OpenPath { path: "/".into() },
    );
    add(
        Apps,
        "Atalho de teclado…",
        "input-keyboard",
        "Aperta uma combinação de teclas por você.",
        "Ctrl+Shift+T reabre a aba",
        keys("ctrl+shift+t"),
    );

    add(
        System,
        "Histórico",
        "klipper",
        "Mostra o que você copiou por último.",
        "colar algo de ontem",
        Action::ClipboardHistory,
    );
    add(
        System,
        "Colar o próximo",
        "edit-paste",
        "Cola o próximo item marcado em sequência no histórico.",
        "preencher um formulário campo a campo",
        Action::PasteNext,
    );
    add(
        System,
        "Tocar ou pausar",
        "media-playback-start",
        "Toca ou pausa a música ou o vídeo.",
        "pausar o Spotify",
        Action::Media {
            op: MediaOp::PlayPause,
        },
    );
    add(
        System,
        "Próxima faixa",
        "media-skip-forward",
        "Passa para a próxima faixa no player ativo.",
        "pular uma música",
        Action::Media { op: MediaOp::Next },
    );
    add(
        System,
        "Faixa anterior",
        "media-skip-backward",
        "Volta para a faixa anterior no player ativo.",
        "ouvir de novo",
        Action::Media {
            op: MediaOp::Previous,
        },
    );
    add(
        System,
        "Aumentar volume",
        "audio-volume-high",
        "Aumenta o volume do sistema ou do player.",
        "subir o som",
        Action::Media {
            op: MediaOp::VolumeUp,
        },
    );
    add(
        System,
        "Diminuir volume",
        "audio-volume-low",
        "Diminui o volume do sistema ou do player.",
        "abaixar o som",
        Action::Media {
            op: MediaOp::VolumeDown,
        },
    );
    add(
        System,
        "Configurações",
        "preferences-system",
        "Abre esta janela.",
        "trocar o tema",
        Action::Launch {
            command: vec!["toolbox-settings".into()],
        },
    );
    add(
        System,
        "Juntar PDFs",
        "application-pdf",
        "Junta os PDFs copiados num só.",
        "notas fiscais do mês",
        Action::PdfTool { op: PdfOp::Merge },
    );
    add(
        System,
        "Dividir PDF",
        "application-pdf",
        "Separa as páginas do PDF copiado.",
        "tirar uma página de um contrato",
        Action::PdfTool { op: PdfOp::Split },
    );
    add(
        System,
        "Girar PDF",
        "application-pdf",
        "Gira as páginas dos PDFs copiados.",
        "um documento escaneado de lado",
        Action::PdfTool { op: PdfOp::Rotate },
    );

    add(
        Text,
        "Frases",
        "insert-text",
        "Abre a lista de frases prontas e cola a escolhida.",
        "sua assinatura de e-mail",
        Action::Snippets,
    );
    add(
        System,
        "Repetir",
        "view-refresh",
        "Refaz a última ação de texto, imagem, PDF ou captura.",
        "corrigir mais um parágrafo",
        Action::Repeat,
    );
    add(
        System,
        "Controle como mouse",
        "input-mouse",
        "Liga ou desliga o controle como mouse: um analógico move o ponteiro, o outro rola.",
        "usar o sofá sem pegar o mouse",
        Action::PadMouse,
    );

    out.push(CatalogEntry {
        category: Drawers,
        name: NEW_DRAWER_NAME.into(),
        icon: DRAWER_ICON,
        phrase: "Agrupa ações com nome, ícone e tema próprios.".into(),
        example: "\"Edição\" com copiar, colar e excluir".into(),
        kind: EntryKind::Drawer,
        items: Vec::new(),
    });
    out.push(CatalogEntry {
        category: Drawers,
        name: "Colar como…".into(),
        icon: "edit-paste",
        phrase: "Gaveta pronta com os 5 formatos para colar da área de transferência.".into(),
        example: "texto puro, uma linha, link limpo, citação e tabela".into(),
        kind: EntryKind::Drawer,
        items: PasteFormat::OFFERED
            .into_iter()
            .map(|format| MenuItem {
                label: format.label().to_owned(),
                icon: Some("edit-paste".into()),
                action: Some(Action::PasteAs { format }),
                items: Vec::new(),
                description: None,
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            })
            .collect(),
    });
    out.push(CatalogEntry {
        category: Drawers,
        name: "Mídia".into(),
        icon: "media-playback-start",
        phrase: "Gaveta pronta com os 5 controles de reprodução e volume.".into(),
        example: "tocar ou pausar, próxima, anterior e volume".into(),
        kind: EntryKind::Drawer,
        items: MediaOp::ALL
            .into_iter()
            .map(|op| MenuItem {
                label: op.label().to_owned(),
                icon: Some(media_icon(op).to_owned()),
                action: Some(Action::Media { op }),
                items: Vec::new(),
                description: None,
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            })
            .collect(),
    });
    out
}

fn paste_as_catalog_name(format: PasteFormat) -> &'static str {
    match format {
        PasteFormat::PlainText => "Colar texto puro",
        PasteFormat::OneLine => "Colar numa linha",
        PasteFormat::CleanUrl => "Colar link limpo",
        PasteFormat::Quote => "Colar como citação",
        PasteFormat::MarkdownTable => "Colar como tabela",
    }
}

fn paste_as_example(format: PasteFormat) -> &'static str {
    match format {
        PasteFormat::PlainText => "um trecho copiado de um site com fonte diferente",
        PasteFormat::OneLine => "várias linhas num campo de busca",
        PasteFormat::CleanUrl => "um link sem utm_source ou fbclid",
        PasteFormat::Quote => "responder um trecho no chat ou e-mail",
        PasteFormat::MarkdownTable => "células copiadas de uma planilha",
    }
}

fn media_icon(op: MediaOp) -> &'static str {
    match op {
        MediaOp::PlayPause => "media-playback-start",
        MediaOp::Next => "media-skip-forward",
        MediaOp::Previous => "media-skip-backward",
        MediaOp::VolumeUp => "audio-volume-high",
        MediaOp::VolumeDown => "audio-volume-low",
    }
}

/// Cartões da categoria (`None` = todas) que contêm `query` no nome, na frase ou no exemplo,
/// sem diferenciar maiúsculas nem acentos.
pub fn search<'a>(
    entries: &'a [CatalogEntry],
    category: Option<Category>,
    query: &str,
) -> Vec<&'a CatalogEntry> {
    let query = fold(query.trim());
    entries
        .iter()
        .filter(|entry| entry.matches(category, &query))
        .collect()
}

fn transform_icon(op: TransformOp) -> &'static str {
    use TransformOp::*;
    match op {
        Upper | Lower | Title => "format-text-uppercase",
        CamelCase | PascalCase | SnakeCase | KebabCase | ConstantCase => "format-text-code",
        SortLines | SortLinesDesc | DedupeLines | ReverseLines | RemoveEmptyLines | Count => {
            "view-list-text"
        }
        JsonFormat | JsonMinify | YamlToJson | JsonToYaml => "format-text-code",
        Base64Encode | Base64Decode | UrlEncode | UrlDecode | Sha256 | Sha1 | Md5 => {
            "document-encrypt"
        }
        Uuid => "format-text-code",
        Password => "dialog-password",
        UnixToDate | UnixToText | DateToUnix => "view-calendar",
        NowUnix | NowIso => "chronometer",
        QrCode => "view-barcode-qr",
    }
}

fn transform_example(op: TransformOp) -> &'static str {
    use TransformOp::*;
    match op {
        Upper => "um título em destaque",
        Lower => "um texto escrito com Caps Lock",
        Title => "o nome de um livro",
        CamelCase => "nomeDaVariavel",
        PascalCase => "NomeDaClasse",
        SnakeCase => "nome_da_coluna",
        KebabCase => "nome-do-arquivo",
        ConstantCase => "LIMITE_MAXIMO",
        SortLines => "uma lista de nomes",
        SortLinesDesc => "uma lista ao contrário",
        DedupeLines => "uma lista de e-mails repetidos",
        ReverseLines => "um log do mais novo ao mais antigo",
        RemoveEmptyLines => "um texto colado da web",
        Count => "um texto com limite de palavras",
        JsonFormat => "uma resposta de API numa linha só",
        JsonMinify => "um JSON para colar num comando",
        YamlToJson => "um arquivo de configuração",
        JsonToYaml => "um manifesto do Kubernetes",
        Base64Encode => "um token para cabeçalho",
        Base64Decode => "um anexo codificado",
        UrlEncode => "um termo de busca com espaços",
        UrlDecode => "um link cheio de %20",
        Sha256 | Sha1 | Md5 => "conferir um download",
        Uuid => "um id para um registro",
        Password => "um cadastro novo",
        UnixToDate | UnixToText => "1700000000 num log",
        DateToUnix => "2026-12-03 para uma consulta",
        NowUnix | NowIso => "carimbar uma anotação",
        QrCode => "um link para abrir no celular",
    }
}

/// Minúsculas e sem acentos, para a busca em português.
pub(crate) fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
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

// ------------------------------------------------------------------------------------------
// Modelo do editor
// ------------------------------------------------------------------------------------------

/// Por que um item não entrou no nível.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddError {
    /// O nível já tem [`MAX_ITEMS_PER_LEVEL`] itens.
    Full,
}

/// Resultado de pedir para tirar um item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
    /// Saiu na hora (ação ou gaveta vazia).
    Removed,
    /// Gaveta com itens: espera [`MenuModel::confirm_removal`] ou [`MenuModel::cancel_removal`].
    NeedsConfirmation { name: String, count: usize },
    /// Índice inexistente.
    Missing,
}

/// Campo editado por digitação: edições seguidas do mesmo campo do mesmo item viram um passo
/// só de desfazer, em vez de um por tecla.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Icon,
    Description,
    Theme,
    Highlight,
    Action,
    Key,
    PadButton,
}

/// Identidade estável de um item no editor. Ao contrário do índice, não muda quando o item
/// sobe, desce ou é arrastado, nem quando outro sai do nível; um item novo nunca reaproveita
/// o id de um que saiu.
pub type ItemId = u64;

/// Ids dos itens, numa árvore paralela à do menu (mesma forma, nó a nó).
#[derive(Debug, Clone, PartialEq, Eq)]
struct IdNode {
    id: ItemId,
    children: Vec<IdNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    button_themes: toolbox_core::config::ButtonThemes,
    button_window_switchers: ButtonWindowSwitchers,
    back_role: ButtonRole,
    forward_role: ButtonRole,
    clipboard_theme: String,
    menu: Menu,
    menus: BTreeMap<String, Menu>,
    ids: Vec<IdNode>,
    named_ids: BTreeMap<String, Vec<IdNode>>,
    active_menu: Option<String>,
    path: Vec<usize>,
    selected: Option<usize>,
    show_descriptions: bool,
    long_press_ms: u32,
    window_to_mouse_monitor: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingRemoval {
    active_menu: Option<String>,
    path: Vec<usize>,
    index: usize,
}

/// Estado do editor do menu.
#[derive(Debug, Clone)]
pub struct MenuModel {
    pub button_themes: toolbox_core::config::ButtonThemes,
    pub button_window_switchers: ButtonWindowSwitchers,
    pub back_role: ButtonRole,
    pub forward_role: ButtonRole,
    pub clipboard_theme: String,
    /// Botão que abre o menu pelo controle (`[gamepad] trigger`): não vale como atalho de item.
    pub pad_trigger: u16,
    /// Botão do Alt+Tab do controle: também não vale como atalho de item.
    pub pad_switcher: Option<u16>,
    /// Botão que liga e desliga o modo mouse (`gamepad.mouse.toggle`): o daemon o consome antes
    /// do menu, então também não vale como atalho de item.
    pad_toggle: Option<u16>,
    menu: Menu,
    menus: BTreeMap<String, Menu>,
    /// Menus extras como foram carregados ou salvos pela página; só os que mudarem entram no
    /// config ao aplicar as preferências.
    saved_menus: BTreeMap<String, Menu>,
    ids: Vec<IdNode>,
    named_ids: BTreeMap<String, Vec<IdNode>>,
    active_menu: Option<String>,
    next_id: ItemId,
    /// Opção "Mostrar descrições", que é salva junto do menu e entra no desfazer.
    show_descriptions: bool,
    /// Valor compartilhado que já foi gravado no arquivo.
    saved_show_descriptions: bool,
    /// Ajustes de ação em edição que ainda não formam uma ação válida, por item. Nunca entram
    /// no menu; enquanto existirem, salvar fica bloqueado.
    drafts: BTreeMap<ItemId, toml::Value>,
    /// Rascunho de atalho inválido (vazio) em edição para (trás, frente).
    combo_drafts: (Option<String>, Option<String>),
    path: Vec<usize>,
    selected: Option<usize>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Último campo editado por digitação, para juntar as teclas num passo só.
    last_edit: Option<(Option<String>, Vec<usize>, usize, Field)>,
    /// Último botão cujo atalho está sendo digitado, para juntar teclas num passo de desfazer.
    last_combo_edit: Option<SideButton>,
    /// `[input] long_press_ms` (vale para os dois botões); entra no desfazer.
    long_press_ms: u32,
    /// `[input] window_to_mouse_monitor` (vale para os dois botões); entra no desfazer.
    window_to_mouse_monitor: bool,
    /// Há um gesto no controle do tempo de segurar já registrado no desfazer.
    long_press_gesture: bool,
    pending: Option<PendingRemoval>,
}

impl MenuModel {
    pub fn new(menu: Menu, show_descriptions: bool) -> Self {
        let mut next_id = 0;
        let ids = build_ids(&menu.items, &mut next_id);
        let default_buttons = ButtonsConfig::default();
        Self {
            button_themes: default_buttons.theme,
            button_window_switchers: default_buttons.window_switcher,
            back_role: default_buttons.back,
            forward_role: default_buttons.forward,
            clipboard_theme: String::new(),
            pad_trigger: toolbox_core::config::GAMEPAD_DEFAULT_TRIGGER,
            pad_switcher: None,
            pad_toggle: None,
            menu,
            menus: BTreeMap::new(),
            saved_menus: BTreeMap::new(),
            ids,
            named_ids: BTreeMap::new(),
            active_menu: None,
            next_id,
            show_descriptions,
            saved_show_descriptions: show_descriptions,
            drafts: BTreeMap::new(),
            combo_drafts: (None, None),
            path: Vec::new(),
            selected: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: None,
            last_combo_edit: None,
            long_press_ms: Config::default().input.long_press_ms,
            window_to_mouse_monitor: false,
            long_press_gesture: false,
            pending: None,
        }
    }

    /// Menu principal (`[menu]`).
    pub fn menu(&self) -> &Menu {
        &self.menu
    }

    /// Menus extras (`[menus.<nome>]`).
    pub fn menus(&self) -> &BTreeMap<String, Menu> {
        &self.menus
    }

    /// Qual menu está aberto para edição (`None` = principal, `Some(nome)` = `[menus.<nome>]`).
    #[cfg(test)]
    pub fn active_menu(&self) -> Option<&str> {
        self.active_menu.as_deref()
    }

    /// Carrega temas, papéis dos botões e menus extras de `config` como linha de base salva.
    /// Troca os menus em edição (o principal e os extras) com os de `config`. A página chama
    /// duas vezes em volta dos ajustes do controle: assim as recusas deles ("esse botão já
    /// escolhe o item…") olham o menu como está no editor, não o salvo, sem copiar nada.
    pub fn swap_menus_with(&mut self, config: &mut Config) {
        std::mem::swap(&mut self.menu, &mut config.menu);
        std::mem::swap(&mut self.menus, &mut config.menus);
    }

    pub fn load_config_extras(&mut self, config: &Config) {
        self.button_themes = config.buttons.theme.clone();
        self.button_window_switchers = config.buttons.window_switcher;
        self.back_role = config.buttons.back.clone();
        self.forward_role = config.buttons.forward.clone();
        self.clipboard_theme = config.clipboard.theme.clone();
        self.menus = config.menus.clone();
        self.long_press_ms = config.input.long_press_ms;
        self.window_to_mouse_monitor = config.input.window_to_mouse_monitor;
        self.named_ids.clear();
        for (name, menu) in &self.menus {
            let ids = build_ids(&menu.items, &mut self.next_id);
            self.named_ids.insert(name.clone(), ids);
        }
        self.combo_drafts = (None, None);
        self.mark_saved();
    }

    /// Aplica temas, papéis dos botões e só os menus extras que esta página mudou, criou ou
    /// apagou desde o último carregamento/salvamento.
    pub fn apply_config_extras(&self, config: &mut Config) {
        config.buttons.theme = self.button_themes.clone();
        config.buttons.window_switcher = self.button_window_switchers;
        config.buttons.back = self.back_role.clone();
        config.buttons.forward = self.forward_role.clone();
        config.clipboard.theme = self.clipboard_theme.clone();
        config.input.long_press_ms = self.long_press_ms;
        config.input.window_to_mouse_monitor = self.window_to_mouse_monitor;
        for (name, menu) in &self.menus {
            if self.saved_menus.get(name) != Some(menu) {
                config.menus.insert(name.clone(), menu.clone());
            }
        }
        for name in self.saved_menus.keys() {
            if !self.menus.contains_key(name) {
                config.menus.remove(name);
            }
        }
    }

    /// Remove referências de um tema apagado do estado em memória (incluindo a linha de base
    /// dos menus extras), sem descartar a seleção ou o nível aberto.
    pub fn forget_theme(&mut self, name: &str) {
        fn clear(items: &mut [MenuItem], name: &str) {
            for item in items {
                if item.theme.as_deref() == Some(name) {
                    item.theme = None;
                }
                clear(&mut item.items, name);
            }
        }
        for theme in [
            &mut self.button_themes.back,
            &mut self.button_themes.forward,
        ] {
            if theme.as_deref() == Some(name) {
                *theme = None;
            }
        }
        if self.clipboard_theme == name {
            self.clipboard_theme.clear();
        }
        clear(&mut self.menu.items, name);
        for menu in self.menus.values_mut() {
            clear(&mut menu.items, name);
        }
        for menu in self.saved_menus.values_mut() {
            clear(&mut menu.items, name);
        }
    }

    pub fn button_role(&self, button: SideButton) -> &ButtonRole {
        match button {
            SideButton::Back => &self.back_role,
            SideButton::Forward => &self.forward_role,
        }
    }

    /// Seletor de janelas em vigor para o botão (Leva 3b, Task 12).
    pub fn button_window_switcher(&self, button: SideButton) -> WindowSwitcher {
        match button {
            SideButton::Back => self.button_window_switchers.back,
            SideButton::Forward => self.button_window_switchers.forward,
        }
    }

    /// Troca o seletor de janelas de `button` (`Radial` só vale com combo de trocar janela).
    pub fn set_button_window_switcher(
        &mut self,
        button: SideButton,
        switcher: WindowSwitcher,
    ) -> bool {
        if switcher.is_radial() {
            let window_switch = matches!(
                self.button_role(button),
                ButtonRole::Action {
                    action: Action::Keys { combo }
                } if is_window_switch_combo(combo)
            );
            if !window_switch {
                return false;
            }
        }
        if self.button_window_switcher(button) == switcher {
            return false;
        }
        self.checkpoint();
        self.set_window_switcher_slot(button, switcher);
        true
    }

    fn set_window_switcher_slot(&mut self, button: SideButton, switcher: WindowSwitcher) {
        match button {
            SideButton::Back => self.button_window_switchers.back = switcher,
            SideButton::Forward => self.button_window_switchers.forward = switcher,
        }
    }

    /// Abre o menu principal (`[menu]`) para edição: é o que o controle abre.
    pub fn show_main_menu(&mut self) {
        if self.active_menu.is_some() {
            self.active_menu = None;
            self.path.clear();
            self.selected = None;
            self.last_edit = None;
            self.pending = None;
        }
    }

    /// Troca qual menu o editor mostra conforme o botão escolhido.
    pub fn sync_active_menu_for(&mut self, button: SideButton) {
        let target = match self.button_role(button) {
            ButtonRole::RadialMenu { menu } => menu.clone(),
            _ => None,
        };
        if self.active_menu != target {
            self.active_menu = target;
            self.path.clear();
            self.selected = None;
            self.last_edit = None;
            self.pending = None;
        }
    }

    /// Troca o modo do botão (`Menu radial`, `Uma ação` ou `Atalho`). Para o botão da frente em
    /// "Menu radial", cria `[menus.frente]` vazio na primeira vez e o abre para edição.
    pub fn set_button_mode(&mut self, button: SideButton, mode: ButtonMode) -> bool {
        let current = self.button_role(button);
        let already = match mode {
            ButtonMode::RadialMenu => matches!(current, ButtonRole::RadialMenu { .. }),
            ButtonMode::Action => {
                matches!(
                    current,
                    ButtonRole::Action { action } if !matches!(action, Action::Keys { .. })
                ) || matches!(current, ButtonRole::Dictation { .. })
            }
            ButtonMode::Keys => matches!(
                current,
                ButtonRole::Action {
                    action: Action::Keys { .. }
                }
            ),
        };
        if already {
            if mode == ButtonMode::RadialMenu {
                self.sync_active_menu_for(button);
            }
            return false;
        }
        self.checkpoint();
        self.clear_combo_draft(button);
        if mode != ButtonMode::Keys {
            self.set_window_switcher_slot(button, WindowSwitcher::Kde);
        }
        match mode {
            ButtonMode::RadialMenu => match button {
                SideButton::Back => {
                    self.back_role = ButtonRole::RadialMenu { menu: None };
                    self.set_active_menu_inner(None);
                }
                SideButton::Forward => {
                    let name = FORWARD_MENU_NAME.to_owned();
                    self.menus.entry(name.clone()).or_default();
                    self.named_ids.entry(name.clone()).or_default();
                    self.forward_role = ButtonRole::RadialMenu {
                        menu: Some(name.clone()),
                    };
                    self.set_active_menu_inner(Some(name));
                }
            },
            ButtonMode::Action => {
                let role = ButtonRole::Action {
                    action: Action::Screenshot {
                        region: true,
                        directory: None,
                    },
                };
                self.set_role_slot(button, role);
            }
            ButtonMode::Keys => {
                let role = ButtonRole::Action {
                    action: Action::Keys {
                        combo: "Alt+Tab".into(),
                    },
                };
                self.set_role_slot(button, role);
            }
        }
        true
    }

    /// Define a ação única do botão (modo "Uma ação").
    pub fn set_button_action(&mut self, button: SideButton, action: Action) -> bool {
        let role = ButtonRole::Action { action };
        if self.button_role(button) == &role && self.combo_draft(button).is_none() {
            return false;
        }
        self.checkpoint();
        self.clear_combo_draft(button);
        if !matches!(&role, ButtonRole::Action { action: Action::Keys { combo } } if is_window_switch_combo(combo))
        {
            self.set_window_switcher_slot(button, WindowSwitcher::Kde);
        }
        self.set_role_slot(button, role);
        true
    }

    /// Edita a combinação de teclas do botão (modo "Atalho"). Texto vazio fica em rascunho
    /// inválido e bloqueia salvar sem perder a edição; devolve `true` se o papel foi atualizado.
    pub fn set_button_combo(&mut self, button: SideButton, combo: &str) -> bool {
        let trimmed = combo.trim();
        if trimmed.is_empty() {
            self.set_combo_draft(button, Some(combo.to_owned()));
            return false;
        }
        let role = ButtonRole::Action {
            action: Action::Keys {
                combo: trimmed.to_owned(),
            },
        };
        let had_draft = self.combo_draft(button).is_some();
        self.clear_combo_draft(button);
        if self.button_role(button) == &role {
            return had_draft;
        }
        if self.last_combo_edit != Some(button) {
            self.checkpoint();
        } else {
            self.redo.clear();
        }
        self.last_combo_edit = Some(button);
        if !is_window_switch_combo(trimmed) {
            self.set_window_switcher_slot(button, WindowSwitcher::Kde);
        }
        self.set_role_slot(button, role);
        true
    }

    /// Texto mostrado no campo de atalho do botão (rascunho em edição ou combo salvo).
    pub fn button_combo_text(&self, button: SideButton) -> String {
        if let Some(draft) = self.combo_draft(button) {
            return draft.to_owned();
        }
        match self.button_role(button) {
            ButtonRole::Action {
                action: Action::Keys { combo },
            } => combo.clone(),
            _ => "Alt+Tab".into(),
        }
    }

    /// Motivo do atalho inválido em edição, se houver.
    pub fn button_combo_problem(&self, button: SideButton) -> Option<&'static str> {
        self.combo_draft(button)
            .map(|_| "Digite uma combinação de teclas (ex.: Alt+Tab)")
    }

    fn set_role_slot(&mut self, button: SideButton, role: ButtonRole) {
        match button {
            SideButton::Back => self.back_role = role,
            SideButton::Forward => self.forward_role = role,
        }
    }

    fn combo_draft(&self, button: SideButton) -> Option<&str> {
        match button {
            SideButton::Back => self.combo_drafts.0.as_deref(),
            SideButton::Forward => self.combo_drafts.1.as_deref(),
        }
    }

    fn set_combo_draft(&mut self, button: SideButton, value: Option<String>) {
        match button {
            SideButton::Back => self.combo_drafts.0 = value,
            SideButton::Forward => self.combo_drafts.1 = value,
        }
    }

    fn clear_combo_draft(&mut self, button: SideButton) {
        self.set_combo_draft(button, None);
    }

    fn set_active_menu_inner(&mut self, name: Option<String>) {
        if self.active_menu != name {
            self.active_menu = name;
            self.path.clear();
            self.selected = None;
            self.last_edit = None;
            self.pending = None;
        }
    }

    fn current_menu(&self) -> Option<&Menu> {
        match &self.active_menu {
            Some(name) => self.menus.get(name),
            None => Some(&self.menu),
        }
    }

    fn current_root_items(&self) -> &[MenuItem] {
        self.current_menu().map_or(&[], |m| m.items.as_slice())
    }

    fn current_root_ids(&self) -> &[IdNode] {
        match &self.active_menu {
            Some(name) => self.named_ids.get(name).map_or(&[], Vec::as_slice),
            None => self.ids.as_slice(),
        }
    }

    /// Índices das gavetas abertas (vazio = menu principal).
    pub fn path(&self) -> &[usize] {
        &self.path
    }

    /// Itens do nível aberto.
    pub fn level(&self) -> &[MenuItem] {
        let mut items = self.current_root_items();
        for &i in &self.path {
            match items.get(i) {
                Some(item) => items = &item.items,
                None => return &[],
            }
        }
        items
    }

    fn level_ids(&self) -> &[IdNode] {
        let mut nodes = self.current_root_ids();
        for &i in &self.path {
            match nodes.get(i) {
                Some(node) => nodes = &node.children,
                None => return &[],
            }
        }
        nodes
    }

    /// Mesma descida de [`Self::level_mut`], na árvore de ids.
    fn level_ids_mut(&mut self) -> &mut Vec<IdNode> {
        let mut nodes = match &self.active_menu {
            Some(name) => self.named_ids.entry(name.clone()).or_default(),
            None => &mut self.ids,
        };
        for &i in &self.path {
            if i >= nodes.len() {
                break;
            }
            nodes = &mut nodes[i].children;
        }
        nodes
    }

    /// Id estável do item `index` do nível aberto.
    pub fn id_of(&self, index: usize) -> Option<ItemId> {
        self.level_ids().get(index).map(|node| node.id)
    }

    fn level_mut(&mut self) -> &mut Vec<MenuItem> {
        let mut items = match &self.active_menu {
            Some(name) => &mut self.menus.entry(name.clone()).or_default().items,
            None => &mut self.menu.items,
        };
        for &i in &self.path {
            // O caminho só aponta gavetas existentes: `open`, `go_to` e o desfazer o mantêm
            // coerente. Se ainda assim falhar, a edição cai no nível já alcançado.
            if i >= items.len() {
                break;
            }
            items = &mut items[i].items;
        }
        items
    }

    pub fn used(&self) -> usize {
        self.level().len()
    }

    pub fn is_full(&self) -> bool {
        self.used() >= MAX_ITEMS_PER_LEVEL
    }

    /// Nomes do caminho clicável: o nome da raiz e cada gaveta aberta.
    pub fn crumbs(&self) -> Vec<String> {
        let root_name = match self.active_menu.as_deref() {
            None => ROOT_NAME.to_owned(),
            Some(FORWARD_MENU_NAME) => "Menu da frente".to_owned(),
            Some(other) => format!("Menu {other}"),
        };
        let mut names = vec![root_name];
        let mut items = self.current_root_items();
        for &i in &self.path {
            let Some(item) = items.get(i) else { break };
            names.push(item.label.clone());
            items = &item.items;
        }
        names
    }

    /// Volta ao nível `depth` do caminho (0 = menu principal).
    pub fn go_to(&mut self, depth: usize) {
        self.path.truncate(depth);
        self.selected = None;
        self.last_edit = None;
    }

    /// Sobe um nível; `false` no menu principal.
    pub fn back(&mut self) -> bool {
        if self.path.is_empty() {
            return false;
        }
        let depth = self.path.len() - 1;
        self.go_to(depth);
        true
    }

    /// Abre a gaveta `index` do nível; `false` se não é gaveta.
    pub fn open(&mut self, index: usize) -> bool {
        if !self.level().get(index).is_some_and(is_drawer) {
            return false;
        }
        self.path.push(index);
        self.selected = None;
        self.last_edit = None;
        true
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Vai até o item em `path` (índices a partir da raiz do menu aberto): abre as gavetas do
    /// caminho e seleciona o item. `false` se o caminho não leva a um item.
    pub fn reveal(&mut self, path: &[usize]) -> bool {
        let Some((&index, drawers)) = path.split_last() else {
            return false;
        };
        self.go_to(0);
        for &drawer in drawers {
            if !self.open(drawer) {
                return false;
            }
        }
        self.select(Some(index));
        self.selected == Some(index)
    }

    pub fn selected_item(&self) -> Option<&MenuItem> {
        self.selected.and_then(|i| self.level().get(i))
    }

    pub fn select(&mut self, index: Option<usize>) {
        self.selected = index.filter(|&i| i < self.used());
        self.last_edit = None;
    }

    /// Guarda o estado atual para desfazer e esquece o refazer.
    fn checkpoint(&mut self) {
        self.undo.push(self.snapshot());
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.last_edit = None;
        self.last_combo_edit = None;
        self.long_press_gesture = false;
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            button_themes: self.button_themes.clone(),
            button_window_switchers: self.button_window_switchers,
            back_role: self.back_role.clone(),
            forward_role: self.forward_role.clone(),
            clipboard_theme: self.clipboard_theme.clone(),
            menu: self.menu.clone(),
            menus: self.menus.clone(),
            ids: self.ids.clone(),
            named_ids: self.named_ids.clone(),
            active_menu: self.active_menu.clone(),
            path: self.path.clone(),
            selected: self.selected,
            show_descriptions: self.show_descriptions,
            long_press_ms: self.long_press_ms,
            window_to_mouse_monitor: self.window_to_mouse_monitor,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.button_themes = snapshot.button_themes;
        self.button_window_switchers = snapshot.button_window_switchers;
        self.back_role = snapshot.back_role;
        self.forward_role = snapshot.forward_role;
        self.clipboard_theme = snapshot.clipboard_theme;
        self.menu = snapshot.menu;
        self.menus = snapshot.menus;
        self.ids = snapshot.ids;
        self.named_ids = snapshot.named_ids;
        self.active_menu = snapshot.active_menu;
        self.path = snapshot.path;
        self.selected = snapshot.selected;
        self.show_descriptions = snapshot.show_descriptions;
        self.long_press_ms = snapshot.long_press_ms;
        self.window_to_mouse_monitor = snapshot.window_to_mouse_monitor;
        self.long_press_gesture = false;
        self.last_edit = None;
        self.last_combo_edit = None;
        self.pending = None;
        // Desfazer e refazer voltam o formulário ao que o item tem de fato: ajustes inválidos
        // ainda não aplicados são descartados.
        self.drafts.clear();
        self.combo_drafts = (None, None);
    }

    /// Põe o cartão do catálogo na próxima vaga livre e o seleciona.
    pub fn add(&mut self, entry: &CatalogEntry) -> Result<usize, AddError> {
        let item = match &entry.kind {
            EntryKind::Drawer if entry.items.is_empty() => new_drawer(),
            EntryKind::Drawer => MenuItem {
                label: entry.item_name().to_owned(),
                icon: Some(entry.icon.to_owned()),
                action: None,
                items: entry.items.clone(),
                description: None,
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            },
            EntryKind::Action(action) => MenuItem {
                label: entry.item_name().to_owned(),
                icon: Some(entry.icon.to_owned()),
                action: Some(action.clone()),
                items: Vec::new(),
                description: None,
                theme: None,
                highlight: None,
                key: None,
                pad_button: None,
            },
        };
        self.push(item)
    }

    /// Põe um app instalado na próxima vaga livre, como item `launch`, e o seleciona.
    pub fn add_app(
        &mut self,
        name: &str,
        icon: &str,
        command: Vec<String>,
    ) -> Result<usize, AddError> {
        self.push(MenuItem {
            label: name.to_owned(),
            icon: Some(icon.to_owned()),
            action: Some(Action::Launch { command }),
            items: Vec::new(),
            description: None,
            theme: None,
            highlight: None,
            key: None,
            pad_button: None,
        })
    }

    /// "+ Gaveta nova aqui".
    pub fn add_drawer(&mut self) -> Result<usize, AddError> {
        self.push(new_drawer())
    }

    fn push(&mut self, item: MenuItem) -> Result<usize, AddError> {
        let active = self.active_menu.clone();
        let path = self.path.clone();
        let index = self.push_in(active.as_deref(), &path, item)?;
        self.selected = Some(index);
        Ok(index)
    }

    fn push_in(
        &mut self,
        menu_name: Option<&str>,
        path: &[usize],
        item: MenuItem,
    ) -> Result<usize, AddError> {
        let used = {
            let root = match menu_name {
                Some(name) => self.menus.get(name),
                None => Some(&self.menu),
            };
            root.map_or(0, |m| {
                m.item_at(path)
                    .map_or(m.items.len(), |parent| parent.items.len())
            })
        };
        if used >= MAX_ITEMS_PER_LEVEL {
            return Err(AddError::Full);
        }
        self.checkpoint();
        let id = self.next_id;
        self.next_id += 1;
        let children = build_ids(&item.items, &mut self.next_id);
        let (items, ids) = self.level_at_mut_in(menu_name, path);
        ids.push(IdNode { id, children });
        items.push(item);
        Ok(used)
    }

    /// Itens e identidades do nível no menu indicado.
    fn level_at_mut_in(
        &mut self,
        menu_name: Option<&str>,
        path: &[usize],
    ) -> (&mut Vec<MenuItem>, &mut Vec<IdNode>) {
        let (mut items, mut ids) = match menu_name {
            Some(name) => (
                &mut self.menus.entry(name.to_owned()).or_default().items,
                self.named_ids.entry(name.to_owned()).or_default(),
            ),
            None => (&mut self.menu.items, &mut self.ids),
        };
        for &index in path {
            items = &mut items[index].items;
            ids = &mut ids[index].children;
        }
        (items, ids)
    }

    /// Troca o item `index` com o de cima; `false` se já é o primeiro.
    pub fn move_up(&mut self, index: usize) -> bool {
        index > 0 && self.swap(index, index - 1)
    }

    /// Troca o item `index` com o de baixo; `false` se já é o último.
    pub fn move_down(&mut self, index: usize) -> bool {
        self.swap(index, index + 1)
    }

    fn swap(&mut self, from: usize, to: usize) -> bool {
        if from >= self.used() || to >= self.used() {
            return false;
        }
        self.checkpoint();
        self.level_mut().swap(from, to);
        self.level_ids_mut().swap(from, to);
        // A seleção acompanha o item, não a vaga.
        self.selected = self.selected.map(|s| match s {
            s if s == from => to,
            s if s == to => from,
            s => s,
        });
        true
    }

    /// Arrasta o item `from` para a posição `to` (índice final, depois de tirá-lo do lugar).
    /// Um passo só de desfazer; a seleção acompanha os itens. `false` se nada muda.
    pub fn move_to(&mut self, from: usize, to: usize) -> bool {
        if from == to || from >= self.used() || to >= self.used() {
            return false;
        }
        self.checkpoint();
        let level = self.level_mut();
        let item = level.remove(from);
        level.insert(to, item);
        let ids = self.level_ids_mut();
        let node = ids.remove(from);
        ids.insert(to, node);
        self.selected = self.selected.map(|s| {
            if s == from {
                to
            } else if from < to && s > from && s <= to {
                s - 1
            } else if to < from && s >= to && s < from {
                s + 1
            } else {
                s
            }
        });
        true
    }

    /// Tira o item `index`. Uma gaveta com itens pede confirmação antes.
    pub fn request_removal(&mut self, index: usize) -> Removal {
        let Some(item) = self.level().get(index) else {
            return Removal::Missing;
        };
        if is_drawer(item) && !item.items.is_empty() {
            let removal = Removal::NeedsConfirmation {
                name: item.label.clone(),
                count: item.items.len(),
            };
            self.pending = Some(PendingRemoval {
                active_menu: self.active_menu.clone(),
                path: self.path.clone(),
                index,
            });
            return removal;
        }
        self.remove(index);
        Removal::Removed
    }

    /// Gaveta esperando confirmação para sair: nome e quantos itens tem.
    pub fn pending_removal(&self) -> Option<(String, usize)> {
        let pending = self.pending.as_ref()?;
        if pending.active_menu != self.active_menu || pending.path != self.path {
            return None;
        }
        self.level()
            .get(pending.index)
            .map(|item| (item.label.clone(), item.items.len()))
    }

    /// Confirma a remoção pedida; `false` se não havia nenhuma (ou o nível mudou).
    pub fn confirm_removal(&mut self) -> bool {
        match self.pending.take() {
            Some(pending)
                if pending.active_menu == self.active_menu
                    && pending.path == self.path
                    && pending.index < self.used() =>
            {
                self.remove(pending.index);
                true
            }
            _ => false,
        }
    }

    pub fn cancel_removal(&mut self) {
        self.pending = None;
    }

    fn remove(&mut self, index: usize) {
        self.checkpoint();
        let active = self.active_menu.clone();
        let path = self.path.clone();
        self.remove_at_in(active.as_deref(), &path, index);
        self.clean_drafts();
    }

    fn remove_at_in(&mut self, menu_name: Option<&str>, path: &[usize], index: usize) {
        let (items, ids) = self.level_at_mut_in(menu_name, path);
        items.remove(index);
        ids.remove(index);
        if self.active_menu.as_deref() == menu_name
            && let Some(rest) = self.path.strip_prefix(path)
        {
            match rest.first().copied() {
                Some(child) if child > index => self.path[path.len()] -= 1,
                Some(child) if child == index => {
                    self.path.truncate(path.len());
                    self.selected = None;
                }
                Some(_) => {}
                None => {
                    self.selected = match self.selected {
                        Some(s) if s == index => None,
                        Some(s) if s > index => Some(s - 1),
                        other => other,
                    };
                }
            }
        }
    }

    fn clean_drafts(&mut self) {
        let ids = &self.ids;
        let named = &self.named_ids;
        self.drafts.retain(|id, _| {
            contains_id(ids, *id) || named.values().any(|tree| contains_id(tree, *id))
        });
    }

    /// Edita um campo do item `index`. Edições seguidas do mesmo campo do mesmo item são um
    /// passo só de desfazer. Nada muda (nem o histórico) se o valor já era esse.
    fn edit(&mut self, index: usize, field: Field, change: impl FnOnce(&mut MenuItem)) -> bool {
        let Some(item) = self.level().get(index) else {
            return false;
        };
        let mut edited = item.clone();
        change(&mut edited);
        if &edited == item {
            return false;
        }
        let key = (self.active_menu.clone(), self.path.clone(), index, field);
        if self.last_edit.as_ref() != Some(&key) {
            self.checkpoint();
        } else {
            self.redo.clear();
        }
        self.last_edit = Some(key);
        self.level_mut()[index] = edited;
        true
    }

    /// Encerra a digitação em curso: a próxima edição do mesmo campo vira outro passo.
    pub fn end_typing(&mut self) {
        self.last_edit = None;
        self.last_combo_edit = None;
    }

    pub fn rename(&mut self, index: usize, name: &str) -> bool {
        self.edit(index, Field::Name, |item| item.label = name.to_owned())
    }

    pub fn set_icon(&mut self, index: usize, icon: Option<&str>) -> bool {
        self.edit(index, Field::Icon, |item| {
            item.icon = icon.filter(|i| !i.trim().is_empty()).map(str::to_owned)
        })
    }

    /// Descrição própria; vazia volta à padrão da ação.
    pub fn set_description(&mut self, index: usize, text: &str) -> bool {
        self.edit(index, Field::Description, |item| {
            item.description = (!text.trim().is_empty()).then(|| text.to_owned())
        })
    }

    /// Tecla que escolhe o item com o menu aberto; `None` tira.
    pub fn set_key(&mut self, index: usize, key: Option<String>) -> bool {
        self.edit(index, Field::Key, |item| item.key = key)
    }

    /// Rótulo do outro item do menu (em qualquer gaveta) que já usa o botão `code` como atalho,
    /// sem contar o item `index` da gaveta aberta. O botão vale para o menu inteiro.
    pub fn pad_button_holder(&self, index: usize, code: u16) -> Option<String> {
        fn walk(
            items: &[MenuItem],
            code: u16,
            here: &mut Vec<usize>,
            skip: &[usize],
        ) -> Option<String> {
            for (i, item) in items.iter().enumerate() {
                here.push(i);
                if item.pad_button == Some(code) && here.as_slice() != skip {
                    return Some(item.label.clone());
                }
                if let Some(found) = walk(&item.items, code, here, skip) {
                    return Some(found);
                }
                here.pop();
            }
            None
        }
        let mut skip = self.path.clone();
        skip.push(index);
        walk(self.current_root_items(), code, &mut Vec::new(), &skip)
    }

    /// Botão do controle que escolhe o item com o menu aberto pelo controle; `None` tira. Recusa
    /// (`false`) um botão que não serve de atalho ou que outro item do menu (de qualquer
    /// gaveta) já usa.
    pub fn set_pad_button(&mut self, index: usize, code: Option<u16>) -> bool {
        if let Some(code) = code {
            let taken = self.pad_button_holder(index, code).is_some();
            if taken
                || code == self.pad_trigger
                || self.pad_switcher == Some(code)
                || self.pad_toggle == Some(code)
                || !toolbox_core::menu::pad_button_allowed(code)
            {
                return false;
            }
        }
        self.edit(index, Field::PadButton, |item| item.pad_button = code)
    }

    pub fn pad_toggle(&self) -> Option<u16> {
        self.pad_toggle
    }

    /// O botão liga/desliga do modo mouse, que nenhum item pode usar.
    pub fn set_pad_toggle(&mut self, code: Option<u16>) {
        self.pad_toggle = code;
    }

    /// Tema de uma gaveta; `None` é herdar. Recusa (`false`) em item que não é gaveta.
    pub fn set_theme(&mut self, index: usize, theme: Option<&str>) -> bool {
        if !self.level().get(index).is_some_and(is_drawer) {
            return false;
        }
        self.edit(index, Field::Theme, |item| {
            item.theme = theme.map(str::to_owned)
        })
    }

    /// Tema por caminho absoluto no menu aberto, inclusive em ação solta e histórico.
    pub fn set_item_theme(&mut self, path: &[usize], theme: Option<String>) {
        let Some(item) = self.current_menu().and_then(|m| m.item_at(path)) else {
            return;
        };
        if matches!(item.action, Some(Action::ClipboardHistory)) {
            let value = theme.unwrap_or_default();
            if self.clipboard_theme != value {
                self.checkpoint();
                self.clipboard_theme = value;
            }
            return;
        }
        if item.theme == theme {
            return;
        }
        self.checkpoint();
        let mut items = match &self.active_menu {
            Some(name) => &mut self.menus.entry(name.clone()).or_default().items,
            None => &mut self.menu.items,
        };
        for (depth, &index) in path.iter().enumerate() {
            let Some(item) = items.get_mut(index) else {
                return;
            };
            if depth + 1 == path.len() {
                item.theme = theme;
                return;
            }
            items = &mut item.items;
        }
    }

    /// Troca só o tema do botão, preservando seu papel e o outro botão.
    pub fn set_button_theme(&mut self, button: toolbox_core::SideButton, theme: Option<String>) {
        let current = match button {
            toolbox_core::SideButton::Back => &self.button_themes.back,
            toolbox_core::SideButton::Forward => &self.button_themes.forward,
        };
        if current == &theme {
            return;
        }
        self.checkpoint();
        match button {
            toolbox_core::SideButton::Back => self.button_themes.back = theme,
            toolbox_core::SideButton::Forward => self.button_themes.forward = theme,
        }
    }

    /// Cor de destaque do item; `None` segue o tema. A forma própria, se houver, fica.
    pub fn set_highlight_color(&mut self, index: usize, color: Option<Rgba>) -> bool {
        self.edit(index, Field::Highlight, |item| {
            let shape = item.highlight.and_then(|h| h.shape);
            item.highlight =
                (color.is_some() || shape.is_some()).then_some(Highlight { color, shape });
        })
    }

    /// Troca a ação de um item que já é ação (ajustes como o programa ou o endereço).
    pub fn set_action(&mut self, index: usize, action: Action) -> bool {
        if self.level().get(index).is_none_or(is_drawer) {
            return false;
        }
        self.edit(index, Field::Action, |item| item.action = Some(action))
    }

    /// Campos do formulário de ajustes da ação do item `index`: o rascunho pendente dele, se
    /// houver, senão a ação que ele tem. `None` em gaveta.
    pub fn action_fields(&self, index: usize) -> Option<toml::Value> {
        let action = self.level().get(index)?.action.as_ref()?;
        let id = self.id_of(index)?;
        match self.drafts.get(&id) {
            Some(fields) => Some(fields.clone()),
            None => toml::Value::try_from(action).ok(),
        }
    }

    /// Recebe os campos editados no formulário. Se formam uma ação válida, ela entra no item
    /// (com desfazer) e o rascunho some; senão ficam como rascunho desse item, fora do menu,
    /// e salvar fica bloqueado. `true` se a ação foi aplicada.
    pub fn edit_action_fields(&mut self, index: usize, fields: toml::Value) -> bool {
        if self.level().get(index).is_none_or(is_drawer) {
            return false;
        }
        let Some(id) = self.id_of(index) else {
            return false;
        };
        match parse_action(&fields) {
            Ok(action) => {
                self.drafts.remove(&id);
                self.set_action(index, action);
                true
            }
            Err(_) => {
                self.drafts.insert(id, fields);
                false
            }
        }
    }

    /// Por que o rascunho do item `index` não vale, se ele tem um.
    pub fn draft_problem(&self, index: usize) -> Option<String> {
        let fields = self.drafts.get(&self.id_of(index)?)?;
        parse_action(fields).err()
    }

    pub fn has_draft(&self, index: usize) -> bool {
        self.id_of(index)
            .is_some_and(|id| self.drafts.contains_key(&id))
    }

    pub fn pending_draft_count(&self) -> usize {
        self.drafts.len()
            + usize::from(self.combo_drafts.0.is_some())
            + usize::from(self.combo_drafts.1.is_some())
    }

    pub fn has_drafts(&self) -> bool {
        self.pending_draft_count() > 0
    }

    /// Pílulas do Estúdio que abrem `from` passam a abrir `to`, em todos os menus e num passo
    /// só de desfazer. Usado quando um conjunto ou uma receita é renomeado ou apagado. Devolve
    /// quantas mudaram.
    pub fn retarget_studio(&mut self, from: &StudioOpen, to: &StudioOpen) -> usize {
        let uses = studio_uses(&self.menu.items, from)
            + self
                .menus
                .values()
                .map(|m| studio_uses(&m.items, from))
                .sum::<usize>();
        if uses == 0 || from == to {
            return 0;
        }
        self.checkpoint();
        retarget(&mut self.menu.items, from, to);
        for menu in self.menus.values_mut() {
            retarget(&mut menu.items, from, to);
        }
        uses
    }

    /// Cria uma pílula no menu principal ou tira as que abrem este conjunto.
    pub fn set_studio_pill(&mut self, name: String, on: bool) -> Result<usize, AddError> {
        let target = StudioOpen::Set { name: name.clone() };
        let mut paths = Vec::new();
        studio_paths(&self.menu.items, &target, &mut Vec::new(), &mut paths);
        if on {
            if !paths.is_empty() {
                return Ok(0);
            }
            self.push_in(
                None,
                &[],
                MenuItem {
                    label: name,
                    icon: Some("resumir".into()),
                    action: Some(Action::Studio {
                        open: target,
                        tool: None,
                    }),
                    items: Vec::new(),
                    description: None,
                    theme: None,
                    highlight: None,
                    key: None,
                    pad_button: None,
                },
            )?;
            return Ok(1);
        }
        if !paths.is_empty() {
            self.checkpoint();
            // De trás para a frente para os índices das outras pílulas continuarem válidos.
            for path in paths.iter().rev() {
                if let Some((&index, level)) = path.split_last() {
                    self.remove_at_in(None, level, index);
                }
            }
            self.clean_drafts();
        }
        Ok(paths.len())
    }

    pub fn show_descriptions(&self) -> bool {
        self.show_descriptions
    }

    /// Liga ou desliga "Mostrar descrições", como um passo de desfazer.
    pub fn set_show_descriptions(&mut self, on: bool) -> bool {
        if self.show_descriptions == on {
            return false;
        }
        self.checkpoint();
        self.show_descriptions = on;
        true
    }

    /// Sincroniza Geral sem criar um passo de desfazer.
    pub fn sync_show_descriptions(&mut self, on: bool) {
        self.show_descriptions = on;
    }

    /// Preferências gravadas: atualiza só a linha de base compartilhada.
    pub fn accept_show_descriptions(&mut self) {
        self.saved_show_descriptions = self.show_descriptions;
        for snapshot in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            snapshot.show_descriptions = self.show_descriptions;
        }
    }

    pub fn window_to_mouse_monitor(&self) -> bool {
        self.window_to_mouse_monitor
    }

    pub fn set_window_to_mouse_monitor(&mut self, on: bool) {
        if on != self.window_to_mouse_monitor {
            self.checkpoint();
            self.redo.clear();
            self.window_to_mouse_monitor = on;
        }
    }

    pub fn long_press_ms(&self) -> u32 {
        self.long_press_ms
    }

    /// Muda o tempo de segurar. Os valores de um mesmo gesto (arraste ou digitação), até
    /// [`Self::end_long_press`], são um passo só de desfazer.
    pub fn set_long_press_ms(&mut self, ms: u32) {
        if ms == self.long_press_ms {
            return;
        }
        if !self.long_press_gesture {
            self.checkpoint();
        }
        self.redo.clear();
        self.long_press_gesture = true;
        self.long_press_ms = ms;
    }

    /// Encerra o gesto; se ele voltou ao valor de partida, não sobra passo para desfazer.
    pub fn end_long_press(&mut self) {
        if std::mem::take(&mut self.long_press_gesture)
            && self
                .undo
                .last()
                .is_some_and(|before| before.long_press_ms == self.long_press_ms)
        {
            self.undo.pop();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.snapshot());
        self.restore(previous);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.restore(next);
        true
    }

    /// Passos de edição do menu e, separadamente, a preferência compartilhada ainda não salva.
    pub fn changes(&self) -> usize {
        let mut buttons = &self.button_themes;
        let mut switchers = self.button_window_switchers;
        let mut back = &self.back_role;
        let mut forward = &self.forward_role;
        let mut clipboard = &self.clipboard_theme;
        let mut next = &self.menu;
        let mut next_menus = &self.menus;
        let mut long_press = self.long_press_ms;
        let mut to_mouse = self.window_to_mouse_monitor;
        let mut count = 0;
        for snapshot in self.undo.iter().rev() {
            if snapshot.menu != *next
                || snapshot.menus != *next_menus
                || snapshot.button_themes != *buttons
                || snapshot.button_window_switchers != switchers
                || snapshot.back_role != *back
                || snapshot.forward_role != *forward
                || snapshot.clipboard_theme != *clipboard
                || snapshot.long_press_ms != long_press
                || snapshot.window_to_mouse_monitor != to_mouse
            {
                count += 1;
            }
            next = &snapshot.menu;
            next_menus = &snapshot.menus;
            buttons = &snapshot.button_themes;
            switchers = snapshot.button_window_switchers;
            back = &snapshot.back_role;
            forward = &snapshot.forward_role;
            clipboard = &snapshot.clipboard_theme;
            long_press = snapshot.long_press_ms;
            to_mouse = snapshot.window_to_mouse_monitor;
        }
        count + usize::from(self.show_descriptions != self.saved_show_descriptions)
    }

    /// Depois de gravar: o que está na tela passa a ser o salvo.
    pub fn mark_saved(&mut self) {
        self.accept_show_descriptions();
        self.saved_menus = self.menus.clone();
        self.undo.clear();
        self.redo.clear();
        self.last_edit = None;
        self.last_combo_edit = None;
        self.long_press_gesture = false;
    }

    /// Tema em vigor no nível aberto, a partir do tema geral.
    /// Mesma regra de `toolbox_core::menu::effective_theme` (a gaveta mais funda com tema
    /// vence), mas uma gaveta recém-criada e ainda vazia também conta: o editor já mostra o
    /// tema dela antes de ela ter itens.
    pub fn level_theme<'a>(&'a self, general: &'a str) -> &'a str {
        let mut theme = general;
        let mut items = self.current_root_items();
        for &i in &self.path {
            let Some(drawer) = items.get(i).filter(|item| is_drawer(item)) else {
                break;
            };
            if let Some(own) = drawer.theme.as_deref() {
                theme = own;
            }
            items = &drawer.items;
        }
        theme
    }

    /// Tema próprio da gaveta aberta (`None` no menu principal ou se ela herda).
    pub fn open_drawer_own_theme(&self) -> Option<&str> {
        let (last, parents) = self.path.split_last()?;
        let mut items = self.current_root_items();
        for &i in parents {
            items = &items.get(i)?.items;
        }
        items.get(*last)?.theme.as_deref()
    }

    /// O que a gaveta selecionada usa ao escolher "Herdar": o tema do nível onde ela está.
    pub fn inherited_theme<'a>(&'a self, general: &'a str) -> &'a str {
        self.level_theme(general)
    }

    /// Problemas que impedem salvar: os do menu principal, dos menus extras não vazios, dos
    /// papéis dos botões e dos rascunhos de ajustes pendentes.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = self.menu.validate().err().unwrap_or_default();
        for (name, menu) in &self.menus {
            if !menu.items.is_empty()
                && let Err(menu_errors) = menu.validate()
            {
                problems.extend(
                    menu_errors
                        .into_iter()
                        .map(|e| format!("menus.{name}{}", e.strip_prefix("menu").unwrap_or(&e))),
                );
            }
        }
        for (label, role) in [
            ("botão de trás", &self.back_role),
            ("botão da frente", &self.forward_role),
        ] {
            match role {
                ButtonRole::RadialMenu { menu: Some(name) } if !self.menus.contains_key(name) => {
                    problems.push(format!("{label}: menu \"{name}\" não existe"));
                }
                ButtonRole::Action { action } => {
                    if let Err(reason) = action.validate() {
                        problems.push(format!("ação do {label} inválida: {reason}"));
                    }
                }
                _ => {}
            }
        }
        if self.combo_drafts.0.is_some() {
            problems.push("atalho do botão de trás vazio".into());
        }
        if self.combo_drafts.1.is_some() {
            problems.push("atalho do botão da frente vazio".into());
        }
        for (id, fields) in &self.drafts {
            let item = find_by_id(&self.ids, &self.menu.items, *id).or_else(|| {
                self.named_ids.iter().find_map(|(name, tree)| {
                    let menu = self.menus.get(name)?;
                    find_by_id(tree, &menu.items, *id)
                })
            });
            let Some(item) = item else {
                continue;
            };
            let reason = parse_action(fields).err().unwrap_or_default();
            problems.push(format!("ajustes de \"{}\" inválidos: {reason}", item.label));
        }
        problems
    }
}

/// Gaveta é item sem ação: com itens ou ainda vazia, recém-criada no editor.
pub fn is_drawer(item: &MenuItem) -> bool {
    item.action.is_none()
}

/// Aparelho mostrado na página Menu: as abas Mouse e Controle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Device {
    #[default]
    Mouse,
    Pad,
}

/// Tipo do selo de atalho de um item: tecla (keycap) ou botão do controle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeKind {
    Key,
    Pad,
}

impl BadgeKind {
    fn of(device: Device) -> Self {
        match device {
            Device::Mouse => Self::Key,
            Device::Pad => Self::Pad,
        }
    }
}

/// Selo de atalho desenhado por fora do item no anel. `strong`: é do aparelho da aba; o outro
/// aparece apagado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    pub kind: BadgeKind,
    pub text: String,
    pub strong: bool,
}

/// Texto do keycap: letra sozinha em maiúscula (`"d"` → `"D"`); combinações e teclas nomeadas
/// na forma canônica (`"Ctrl+Shift+D"`, `"F12"`).
pub fn key_label(key: &str) -> String {
    let canonical = toolbox_core::menu::parse_item_key(key);
    let text = canonical.as_deref().unwrap_or(key);
    if text.len() == 1 && text.as_bytes()[0].is_ascii_alphabetic() {
        text.to_ascii_uppercase()
    } else {
        text.to_owned()
    }
}

/// Selos do próprio item: a tecla e depois o botão do controle. Sem atalho, sem selo.
pub fn item_badges(item: &MenuItem, device: Device) -> Vec<Badge> {
    let strong = BadgeKind::of(device);
    let key = item.key.as_deref().map(|key| Badge {
        kind: BadgeKind::Key,
        text: key_label(key),
        strong: strong == BadgeKind::Key,
    });
    let pad = item.pad_button.map(|code| Badge {
        kind: BadgeKind::Pad,
        text: toolbox_core::menu::pad_button_name(code),
        strong: strong == BadgeKind::Pad,
    });
    key.into_iter().chain(pad).collect()
}

/// Quantos selos pequenos cabem na pílula "dentro:".
pub const INSIDE_BADGES: usize = 3;

/// A pílula "dentro:" de uma gaveta: atalhos dos itens lá dentro (de qualquer profundidade).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inside {
    /// Até [`INSIDE_BADGES`] selos, os do aparelho da aba primeiro.
    pub badges: Vec<Badge>,
    /// Quantos atalhos ficaram de fora ("+N").
    pub extra: usize,
    /// Uma linha por item: "Nome · atalho" (tecla e botão, se tiver os dois).
    pub tooltip: String,
}

/// Atalhos dos itens dentro da gaveta; `None` se não for gaveta ou nada lá dentro tiver atalho.
pub fn inside_shortcuts(drawer: &MenuItem, device: Device) -> Option<Inside> {
    fn walk<'a>(items: &'a [MenuItem], out: &mut Vec<&'a MenuItem>) {
        for item in items {
            if item.key.is_some() || item.pad_button.is_some() {
                out.push(item);
            }
            walk(&item.items, out);
        }
    }
    if !is_drawer(drawer) {
        return None;
    }
    let mut found = Vec::new();
    walk(&drawer.items, &mut found);
    if found.is_empty() {
        return None;
    }
    let all: Vec<Badge> = found
        .iter()
        .flat_map(|item| item_badges(item, device))
        .collect();
    let tooltip = found
        .iter()
        .map(|item| {
            std::iter::once(item.label.clone())
                .chain(item_badges(item, device).into_iter().map(|b| b.text))
                .collect::<Vec<_>>()
                .join(" · ")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let total = all.len();
    let (mut badges, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|b| b.strong);
    badges.extend(rest);
    badges.truncate(INSIDE_BADGES);
    Some(Inside {
        badges,
        extra: total.saturating_sub(INSIDE_BADGES),
        tooltip,
    })
}

/// "Gaveta · 3 itens" ou "Ação".
pub fn kind_label(item: &MenuItem) -> String {
    if is_drawer(item) {
        match item.items.len() {
            1 => "Gaveta · 1 item".into(),
            n => format!("Gaveta · {n} itens"),
        }
    } else {
        "Ação".into()
    }
}

/// "1 alteração ainda não salva" ou "N alterações ainda não salvas".
pub fn changes_text(count: usize) -> String {
    if count == 1 {
        "1 alteração ainda não salva".into()
    } else {
        format!("{count} alterações ainda não salvas")
    }
}

/// Quantas pílulas do Estúdio, em qualquer gaveta, abrem `target`.
pub fn studio_uses(items: &[MenuItem], target: &StudioOpen) -> usize {
    items
        .iter()
        .map(|item| {
            let own = matches!(&item.action, Some(Action::Studio { open, .. }) if open == target);
            usize::from(own) + studio_uses(&item.items, target)
        })
        .sum()
}

fn studio_paths(
    items: &[MenuItem],
    target: &StudioOpen,
    parents: &mut Vec<usize>,
    found: &mut Vec<Vec<usize>>,
) {
    for (index, item) in items.iter().enumerate() {
        parents.push(index);
        if matches!(&item.action, Some(Action::Studio { open, .. }) if open == target) {
            found.push(parents.clone());
        } else {
            studio_paths(&item.items, target, parents, found);
        }
        parents.pop();
    }
}

fn retarget(items: &mut [MenuItem], from: &StudioOpen, to: &StudioOpen) {
    for item in items {
        if let Some(Action::Studio { open, .. }) = &mut item.action
            && open == from
        {
            *open = to.clone();
        }
        retarget(&mut item.items, from, to);
    }
}

/// O que a pílula do Estúdio abre, como o seletor do inspetor mostra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenKind {
    Last,
    Category,
    Set,
    Recipe,
}

impl OpenKind {
    pub const ALL: [OpenKind; 4] = [
        OpenKind::Last,
        OpenKind::Category,
        OpenKind::Set,
        OpenKind::Recipe,
    ];

    pub fn label(self) -> &'static str {
        match self {
            OpenKind::Last => "Última",
            OpenKind::Category => "Categoria",
            OpenKind::Set => "Conjunto",
            OpenKind::Recipe => "Receita",
        }
    }
}

/// Formulário da pílula do Estúdio no inspetor: o que abrir e a ferramenta inicial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudioPill {
    pub open: StudioOpen,
    pub tool: Option<String>,
}

impl StudioPill {
    /// Lê os campos da ação; o que não se entende vira "Última", sem ferramenta.
    pub fn from_fields(fields: &toml::Value) -> Self {
        match fields.clone().try_into::<Action>() {
            Ok(Action::Studio { open, tool }) => Self { open, tool },
            _ => Self {
                open: StudioOpen::Last,
                tool: None,
            },
        }
    }

    pub fn kind(&self) -> OpenKind {
        match self.open {
            StudioOpen::Last => OpenKind::Last,
            StudioOpen::Category { .. } => OpenKind::Category,
            StudioOpen::Set { .. } => OpenKind::Set,
            StudioOpen::Recipe { .. } => OpenKind::Recipe,
        }
    }

    /// Troca o que a pílula abre. Categoria começa em Texto; conjunto e receita começam no
    /// primeiro que existe. Sem nenhum criado, nada muda (`false`): a pílula nunca fica
    /// apontando para um nome vazio.
    pub fn set_kind(&mut self, kind: OpenKind, studio: &StudioConfig) -> bool {
        if kind == self.kind() {
            return true;
        }
        let open = match kind {
            OpenKind::Last => Some(StudioOpen::Last),
            OpenKind::Category => Some(StudioOpen::Category {
                category: StudioCategory::Text,
            }),
            OpenKind::Set => studio.sets.first().map(|set| StudioOpen::Set {
                name: set.name.clone(),
            }),
            OpenKind::Recipe => studio.recipes.first().map(|recipe| StudioOpen::Recipe {
                name: recipe.name.clone(),
            }),
        };
        match open {
            Some(open) => {
                self.open = open;
                true
            }
            None => false,
        }
    }

    /// Campos da ação, no mesmo formato do `config.toml`.
    pub fn fields(&self) -> toml::Value {
        let action = Action::Studio {
            open: self.open.clone(),
            tool: self.tool.clone(),
        };
        toml::Value::try_from(&action).unwrap_or_else(|_| toml::Value::Table(Default::default()))
    }
}

/// Ação dos campos do formulário, já validada pelo núcleo.
fn parse_action(fields: &toml::Value) -> Result<Action, String> {
    let action: Action = fields
        .clone()
        .try_into()
        .map_err(|_| "campos incompletos".to_owned())?;
    action.validate()?;
    Ok(action)
}

fn build_ids(items: &[MenuItem], next: &mut ItemId) -> Vec<IdNode> {
    let mut nodes = Vec::with_capacity(items.len());
    for item in items {
        let id = *next;
        *next += 1;
        nodes.push(IdNode {
            id,
            children: build_ids(&item.items, next),
        });
    }
    nodes
}

fn contains_id(nodes: &[IdNode], id: ItemId) -> bool {
    nodes
        .iter()
        .any(|node| node.id == id || contains_id(&node.children, id))
}

fn find_by_id<'a>(nodes: &[IdNode], items: &'a [MenuItem], id: ItemId) -> Option<&'a MenuItem> {
    nodes.iter().zip(items).find_map(|(node, item)| {
        if node.id == id {
            Some(item)
        } else {
            find_by_id(&node.children, &item.items, id)
        }
    })
}

fn new_drawer() -> MenuItem {
    MenuItem {
        label: NEW_DRAWER_NAME.into(),
        icon: Some(DRAWER_ICON.into()),
        action: None,
        items: Vec::new(),
        description: None,
        theme: None,
        highlight: None,
        key: None,
        pad_button: None,
    }
}

/// O histórico edita sua janela; os demais itens editam o próprio visual.
pub fn inspector_theme_kind(item: &MenuItem) -> &'static str {
    if is_drawer(item) {
        "Tema desta gaveta"
    } else if matches!(item.action, Some(Action::ClipboardHistory)) {
        "Tema da janela do histórico"
    } else {
        "Tema desta pílula"
    }
}

/// O que o tema escolhido no inspetor muda, conforme o item (como no protótipo).
pub fn inspector_theme_hint(item: &MenuItem) -> &'static str {
    if is_drawer(item) {
        "As subgavetas herdam. Ao entrar, o menu funde para este tema."
    } else if matches!(item.action, Some(Action::ClipboardHistory)) {
        "A lista do clipboard que abre ao escolher este item."
    } else {
        "Só esta pílula muda: cor, forma, ícone e foco."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toolbox_core::Config;

    fn entries() -> Vec<CatalogEntry> {
        catalog(DictationMode::parse("natural").unwrap())
    }

    fn entry(name: &str) -> CatalogEntry {
        entries().into_iter().find(|e| e.name == name).unwrap()
    }

    fn empty() -> MenuModel {
        MenuModel::new(Menu { items: vec![] }, true)
    }

    /// Todo ícone que o catálogo, as gavetas prontas, o ícone sugerido por variante e o seletor
    /// de ícones oferecem tem desenho próprio do ToolBox (segue o tema), menos os de abrir
    /// aplicativo, que mantêm o ícone do app.
    #[test]
    fn every_offered_icon_has_its_own_glyph() {
        let mut missing = std::collections::BTreeSet::new();
        let mut check = |name: &str, action: Option<&Action>| {
            if matches!(
                action,
                Some(Action::Launch { .. } | Action::FocusWindow { .. })
            ) {
                return;
            }
            // A mesma regra do radial: o item montado com esse ícone e essa ação tem glifo.
            let item = MenuItem {
                label: "x".into(),
                icon: Some(name.into()),
                action: action.cloned(),
                items: vec![],
                description: None,
                highlight: None,
                theme: None,
                key: None,
                pad_button: None,
            };
            if toolbox_linux::icons::item_glyph(&item).is_none() {
                missing.insert(name.to_owned());
            }
        };
        let entries = entries();
        for entry in &entries {
            match &entry.kind {
                EntryKind::Action(action) => check(entry.icon, Some(action)),
                EntryKind::Drawer => check(entry.icon, None),
            }
            for item in &entry.items {
                if let Some(icon) = item.icon.as_deref() {
                    check(icon, item.action.as_ref());
                }
            }
        }
        let variants = [
            Action::OpenUrl { url: "x".into() },
            Action::OpenPath { path: "x".into() },
            Action::Keys { combo: "x".into() },
            Action::Dictation {
                mode: DictationMode::Plain,
            },
            Action::Dictation {
                mode: DictationMode::PostProcess,
            },
            Action::Dictation {
                mode: DictationMode::voice_edit(),
            },
            Action::DictationCancel,
            Action::ClipboardHistory,
            Action::PasteNext,
            Action::TextAi {
                op: TextAiOp::Corrigir,
                instruction: None,
            },
            Action::AskAi,
            Action::ImageTool {
                op: ImageOp::Convert,
                format: None,
                quality: None,
                max_width: None,
                percent: None,
            },
            Action::PdfTool { op: PdfOp::Merge },
            Action::Screenshot {
                region: true,
                directory: None,
            },
            Action::Screenshot {
                region: false,
                directory: None,
            },
            Action::PickColor {
                format: ColorFormat::Hex,
            },
            Action::Ocr {
                cloud_consent: false,
                language: "auto".into(),
                model: None,
            },
            Action::Studio {
                open: StudioOpen::Last,
                tool: Some("x".into()),
            },
            Action::Repeat,
            Action::PadMouse,
            Action::Snippets,
            Action::Snippet { name: "x".into() },
            Action::PinRegion,
            Action::AskScreen,
            Action::Launch {
                command: vec!["x".into()],
            },
            Action::FocusWindow { id: "x".into() },
        ];
        let paste_as = PasteFormat::ALL.map(|format| Action::PasteAs { format });
        let transforms = TransformOp::ALL.map(|op| Action::Transform { op, length: None });
        let media = MediaOp::ALL.map(|op| Action::Media { op });
        // Toda variante de `Action` entra na lista: o `match` sem curinga deixa de compilar
        // quando surge uma nova, e a conta abaixo falha se ela não for posta em `variants`.
        fn variant(action: &Action) -> usize {
            match action {
                Action::Launch { .. } => 0,
                Action::OpenUrl { .. } => 1,
                Action::OpenPath { .. } => 2,
                Action::Keys { .. } => 3,
                Action::Dictation { .. } => 4,
                Action::DictationCancel => 5,
                Action::ClipboardHistory => 6,
                Action::PasteNext => 7,
                Action::TextAi { .. } => 8,
                Action::AskAi => 9,
                Action::Transform { .. } => 10,
                Action::ImageTool { .. } => 11,
                Action::PdfTool { .. } => 12,
                Action::Screenshot { .. } => 13,
                Action::PickColor { .. } => 14,
                Action::Ocr { .. } => 15,
                Action::Studio { .. } => 16,
                Action::Repeat => 17,
                Action::PadMouse => 18,
                Action::Snippets => 19,
                Action::Snippet { .. } => 20,
                Action::PasteAs { .. } => 21,
                Action::Media { .. } => 22,
                Action::PinRegion => 23,
                Action::FocusWindow { .. } => 24,
                Action::AskScreen => 25,
            }
        }
        let all: Vec<&Action> = variants
            .iter()
            .chain(&transforms)
            .chain(&media)
            .chain(&paste_as)
            .collect();
        let seen: std::collections::BTreeSet<usize> = all.iter().map(|a| variant(a)).collect();
        assert_eq!(
            seen,
            (0..=25).collect(),
            "falta variante de Action no teste"
        );
        for action in all {
            // Sem o catálogo: o ícone que a variante recebe quando não há cartão igual.
            if let Some(icon) = action_icon(action, &[]) {
                check(icon, Some(action));
            }
        }
        // O seletor serve tanto para gaveta quanto para ação (a pasta, por exemplo, num
        // "Abrir pasta"): os dois casos seguem o tema.
        let open_path = Action::OpenPath { path: "~".into() };
        for (icon, _) in ICONS {
            check(icon, None);
            check(icon, Some(&open_path));
        }
        assert!(missing.is_empty(), "sem desenho próprio: {missing:?}");
    }

    #[test]
    fn pad_button_is_set_removed_and_refused_when_taken_or_reserved() {
        let leaf = |label: &str| -> MenuItem {
            toml::from_str(&format!(
                "label = \"{label}\"\naction = {{ type = \"keys\", combo = \"ctrl+c\" }}\n"
            ))
            .unwrap()
        };
        let mut m = MenuModel::new(
            Menu {
                items: vec![leaf("Um"), leaf("Dois")],
            },
            true,
        );
        assert!(m.set_pad_button(0, Some(0x133)));
        assert_eq!(m.level()[0].pad_button, Some(0x133));
        assert!(!m.set_pad_button(0, Some(0x133)), "sem mudança");
        assert!(!m.set_pad_button(1, Some(0x133)), "já usado na gaveta");
        assert_eq!(m.pad_button_holder(1, 0x133).as_deref(), Some("Um"));
        assert_eq!(
            m.pad_button_holder(0, 0x133),
            None,
            "o próprio item não conta"
        );
        assert!(!m.set_pad_button(1, Some(0x130)), "A é do menu");
        assert!(!m.set_pad_button(1, Some(0x13c)), "Guide é do Steam");
        // O botão que abre o menu nunca vira atalho (o gesto o descartaria).
        m.pad_trigger = 0x13b;
        assert!(!m.set_pad_button(1, Some(0x13b)), "Start é o gatilho");
        m.pad_trigger = 0x13a;
        // O botão do Alt+Tab também não.
        m.pad_switcher = Some(0x134);
        assert!(!m.set_pad_button(1, Some(0x134)), "X é o Alt+Tab");
        m.pad_switcher = None;
        assert!(m.set_pad_button(1, Some(0x134)));
        assert!(m.set_pad_button(0, None));
        assert_eq!(m.level()[0].pad_button, None);
        assert!(m.undo(), "a troca entra no desfazer");
    }

    #[test]
    fn pad_button_is_unique_across_drawers_and_accepted_on_a_drawer() {
        let leaf = |label: &str| -> MenuItem {
            toml::from_str(&format!(
                "label = \"{label}\"\naction = {{ type = \"keys\", combo = \"ctrl+c\" }}\n"
            ))
            .unwrap()
        };
        let mut drawer = leaf("Gaveta");
        drawer.action = None;
        drawer.items = vec![leaf("Dentro")];
        let mut m = MenuModel::new(
            Menu {
                items: vec![leaf("Raiz"), drawer],
            },
            true,
        );
        // A gaveta aceita um botão.
        assert!(m.set_pad_button(1, Some(0x134)));
        assert!(m.set_pad_button(0, Some(0x133)));
        // Dentro da gaveta, o botão da raiz e o da própria gaveta estão ocupados.
        m.open(1);
        assert!(!m.set_pad_button(0, Some(0x133)));
        assert_eq!(m.pad_button_holder(0, 0x133).as_deref(), Some("Raiz"));
        assert!(!m.set_pad_button(0, Some(0x134)));
        assert_eq!(m.pad_button_holder(0, 0x134).as_deref(), Some("Gaveta"));
        assert!(m.set_pad_button(0, Some(0x136)));
        // Na raiz, o botão do item de dentro também está ocupado.
        m.back();
        assert!(!m.set_pad_button(0, Some(0x136)));
        assert_eq!(m.pad_button_holder(0, 0x136).as_deref(), Some("Dentro"));
    }

    #[test]
    fn every_catalog_action_is_valid_and_categories_are_covered() {
        let entries = entries();
        for entry in &entries {
            if let EntryKind::Action(action) = &entry.kind {
                assert!(action.validate().is_ok(), "{}", entry.name);
            }
            assert!(!entry.phrase.is_empty() && !entry.example.is_empty());
        }
        for category in Category::ALL {
            assert!(
                entries.iter().any(|e| e.category == category),
                "{category:?}"
            );
        }
        // Gavetas no catálogo: a gaveta vazia e as gavetas prontas ("Colar como…", "Mídia"),
        // todas na categoria Gavetas e com filhos válidos.
        let drawers: Vec<_> = entries
            .iter()
            .filter(|e| e.kind == EntryKind::Drawer)
            .collect();
        assert_eq!(drawers.len(), 3);
        for drawer in drawers {
            assert_eq!(drawer.category, Category::Drawers);
            for child in &drawer.items {
                assert!(
                    child.action.as_ref().is_some_and(|a| a.validate().is_ok()),
                    "filho inválido em {}: {}",
                    drawer.name,
                    child.label
                );
            }
        }
    }

    #[test]
    fn search_ignores_case_and_accents_and_filters_by_category() {
        let entries = entries();
        let names = |found: Vec<&CatalogEntry>| -> Vec<String> {
            found.into_iter().map(|e| e.name.clone()).collect()
        };
        assert!(names(search(&entries, None, "CAPTURAR")).contains(&"Capturar tela".into()));
        assert!(names(search(&entries, None, "regiao")).contains(&"Capturar região".into()));
        // A busca olha também o exemplo.
        assert!(names(search(&entries, None, "spotify")).contains(&"Tocar ou pausar".into()));
        let ai = search(&entries, Some(Category::Ai), "");
        assert!(ai.iter().all(|e| e.category == Category::Ai) && !ai.is_empty());
        assert!(search(&entries, Some(Category::Ai), "copiar").is_empty());
        assert!(
            search_icons("lixeira")
                .iter()
                .any(|(n, _)| *n == "edit-delete")
        );
        assert!(
            search_icons("CAMERA")
                .iter()
                .any(|(n, _)| *n == "camera-photo")
        );
        assert_eq!(search_icons("").len(), ICONS.len());
    }

    #[test]
    fn adds_up_to_eight_and_refuses_the_ninth() {
        let mut model = empty();
        let copy = entry("Copiar");
        for slot in 0..MAX_ITEMS_PER_LEVEL {
            assert_eq!(model.add(&copy), Ok(slot));
            assert_eq!(model.selected(), Some(slot));
        }
        assert!(model.is_full());
        assert_eq!(model.add(&copy), Err(AddError::Full));
        assert_eq!(model.add_drawer(), Err(AddError::Full));
        assert_eq!(model.used(), 8);
        assert_eq!(model.changes(), 8);
        let item = &model.level()[0];
        assert_eq!(item.label, "Copiar");
        assert_eq!(item.icon.as_deref(), Some("edit-copy"));
        // As reticências do cartão não entram no nome do item.
        let mut model = empty();
        model.add(&entry("Abrir site…")).unwrap();
        assert_eq!(model.level()[0].label, "Abrir site");
    }

    #[test]
    fn disabling_set_pill_in_drawer_preserves_navigation_and_undo() {
        let name = "Diário";
        let mut initial = empty();
        initial.set_studio_pill(name.into(), true).unwrap();
        initial.add_drawer().unwrap();
        let mut menu = initial.menu().clone();
        let pill = menu.items[0].clone();
        menu.items[1].items.push(pill);
        let mut model = MenuModel::new(menu.clone(), true);
        assert!(model.open(1));
        let kept = model.add(&entry("Copiar")).unwrap();
        let kept_id = model.id_of(kept).unwrap();

        assert_eq!(model.set_studio_pill(name.into(), false), Ok(2));
        assert_eq!(model.path(), &[0]);
        assert_eq!(model.selected(), Some(0));
        assert_eq!(model.id_of(0), Some(kept_id));
        assert_eq!(model.level()[0].label, "Copiar");
        assert!(model.menu().validate().is_ok());

        assert!(model.undo());
        assert_eq!(model.path(), &[1]);
        assert_eq!(model.selected(), Some(1));
        assert_eq!(model.id_of(1), Some(kept_id));
        assert_eq!(model.menu().items[0], menu.items[0]);
        assert_eq!(model.level()[0], menu.items[1].items[0]);
    }

    #[test]
    fn nests_five_levels_and_navigates_by_crumbs() {
        let mut model = empty();
        for depth in 0..5 {
            let index = model.add_drawer().unwrap();
            assert!(model.rename(index, &format!("Nível {}", depth + 1)));
            assert!(model.open(index));
        }
        assert_eq!(model.path(), &[0, 0, 0, 0, 0]);
        model.add(&entry("Colar")).unwrap();
        assert_eq!(
            model.crumbs(),
            vec![
                ROOT_NAME, "Nível 1", "Nível 2", "Nível 3", "Nível 4", "Nível 5"
            ]
        );
        assert_eq!(
            model
                .menu()
                .item_at(&[0, 0, 0, 0, 0, 0])
                .map(|i| i.label.as_str()),
            Some("Colar")
        );
        assert!(model.problems().is_empty(), "{:?}", model.problems());
        // Uma ação não abre como gaveta.
        assert!(!model.open(0));
        assert!(model.back());
        assert_eq!(model.path().len(), 4);
        model.go_to(1);
        assert_eq!(model.crumbs(), vec![ROOT_NAME, "Nível 1"]);
        model.go_to(0);
        assert!(!model.back());
    }

    #[test]
    fn moves_items_and_selection_follows() {
        let mut model = empty();
        for name in ["Copiar", "Colar", "Excluir"] {
            model.add(&entry(name)).unwrap();
        }
        model.select(Some(0));
        assert!(!model.move_up(0));
        assert!(model.move_down(0));
        assert_eq!(model.selected(), Some(1));
        assert!(!model.move_down(2));
        assert!(model.move_up(2));
        let labels: Vec<_> = model.level().iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["Colar", "Excluir", "Copiar"]);
        assert_eq!(model.selected(), Some(2));
    }

    #[test]
    fn removing_a_drawer_with_items_needs_confirmation() {
        let mut model = empty();
        model.add(&entry("Copiar")).unwrap();
        let drawer = model.add_drawer().unwrap();
        model.open(drawer);
        model.add(&entry("Colar")).unwrap();
        model.add(&entry("Excluir")).unwrap();
        model.back();
        let changes = model.changes();

        assert_eq!(
            model.request_removal(drawer),
            Removal::NeedsConfirmation {
                name: NEW_DRAWER_NAME.into(),
                count: 2
            }
        );
        assert_eq!(model.pending_removal(), Some((NEW_DRAWER_NAME.into(), 2)));
        model.cancel_removal();
        assert!(!model.confirm_removal());
        assert_eq!(model.used(), 2);
        assert_eq!(model.changes(), changes);

        model.request_removal(drawer);
        assert!(model.confirm_removal());
        assert_eq!(model.used(), 1);
        assert_eq!(model.pending_removal(), None);

        // Ação e gaveta vazia saem na hora.
        assert_eq!(model.request_removal(0), Removal::Removed);
        model.add_drawer().unwrap();
        assert_eq!(model.request_removal(0), Removal::Removed);
        assert_eq!(model.request_removal(5), Removal::Missing);
        // Tudo volta com o desfazer.
        while model.undo() {}
        assert_eq!(model.used(), 0);
    }

    #[test]
    fn long_press_is_undone_and_one_gesture_is_one_step() {
        let mut config = Config::default();
        config.input.long_press_ms = 250;
        let mut model = MenuModel::new(config.menu.clone(), true);
        model.load_config_extras(&config);
        assert_eq!((model.long_press_ms(), model.changes()), (250, 0));
        for ms in [300, 500, 900] {
            model.set_long_press_ms(ms);
        }
        model.end_long_press();
        model.set_long_press_ms(1000);
        model.end_long_press();
        assert_eq!(model.changes(), 2);
        let mut saved = Config::default();
        model.apply_config_extras(&mut saved);
        assert_eq!(saved.input.long_press_ms, 1000);
        assert!(model.undo());
        assert_eq!(model.long_press_ms(), 900);
        assert!(model.undo());
        assert_eq!((model.long_press_ms(), model.changes()), (250, 0));
        assert!(!model.can_undo());
        assert!(model.redo());
        assert_eq!(model.long_press_ms(), 900);
    }

    #[test]
    fn long_press_gesture_back_to_the_start_leaves_no_step() {
        let mut model = MenuModel::new(Config::default().menu, true);
        let start = model.long_press_ms();
        model.set_long_press_ms(start + 100);
        model.set_long_press_ms(start);
        model.end_long_press();
        assert!(!model.can_undo());
        assert_eq!(model.changes(), 0);
    }

    #[test]
    fn undo_and_redo_restore_tree_and_typing_is_one_step() {
        let mut model = empty();
        model.add(&entry("Copiar")).unwrap();
        for prefix in ["C", "Co", "Cop"] {
            assert!(model.rename(0, prefix));
        }
        // Três teclas, um passo; repetir o mesmo valor não conta.
        assert!(!model.rename(0, "Cop"));
        assert_eq!(model.changes(), 2);
        model.end_typing();
        model.rename(0, "Copiar texto");
        assert_eq!(model.changes(), 3);

        assert!(model.undo());
        assert_eq!(model.level()[0].label, "Cop");
        assert!(model.undo());
        assert_eq!(model.level()[0].label, "Copiar");
        assert!(model.can_redo());
        assert!(model.redo());
        assert_eq!(model.level()[0].label, "Cop");
        // Editar depois de desfazer descarta o refazer.
        model.set_description(0, "Minha frase");
        assert!(!model.can_redo());
        assert_eq!(model.level()[0].description.as_deref(), Some("Minha frase"));
        model.set_description(0, "   ");
        assert_eq!(model.level()[0].description, None);

        model.mark_saved();
        assert_eq!(model.changes(), 0);
        assert!(!model.can_undo() && !model.undo());
    }

    #[test]
    fn undo_returns_to_the_level_where_the_change_happened() {
        let mut model = empty();
        let drawer = model.add_drawer().unwrap();
        model.open(drawer);
        model.add(&entry("Colar")).unwrap();
        model.go_to(0);
        assert!(model.undo());
        assert_eq!(model.path(), &[0]);
        assert_eq!(model.used(), 0);
    }

    #[test]
    fn drawer_theme_inherits_and_overrides() {
        let mut model = empty();
        let outer = model.add_drawer().unwrap();
        // Tema só vale em gaveta.
        model.add(&entry("Copiar")).unwrap();
        assert!(!model.set_theme(1, Some("bauhaus")));

        assert_eq!(model.inherited_theme("toolbox"), "toolbox");
        assert!(model.set_theme(outer, Some("cyberpunk")));
        model.open(outer);
        assert_eq!(model.level_theme("toolbox"), "cyberpunk");
        assert_eq!(model.open_drawer_own_theme(), Some("cyberpunk"));
        let inner = model.add_drawer().unwrap();
        model.add(&entry("Colar")).unwrap();
        // A de dentro herda a de fora...
        assert_eq!(model.inherited_theme("toolbox"), "cyberpunk");
        model.open(inner);
        model.add(&entry("Excluir")).unwrap();
        assert_eq!(model.level_theme("toolbox"), "cyberpunk");
        assert_eq!(model.open_drawer_own_theme(), None);
        // ...até ter a sua.
        model.back();
        model.set_theme(inner, Some("bauhaus"));
        model.open(inner);
        assert_eq!(model.level_theme("toolbox"), "bauhaus");
        // "Herdar" é `None`.
        model.back();
        model.set_theme(inner, None);
        assert_eq!(model.level()[inner].theme, None);
        model.go_to(0);
        assert_eq!(model.level_theme("toolbox"), "toolbox");
    }

    #[test]
    fn highlight_and_icon_and_action_edits() {
        let mut model = empty();
        model.add(&entry("Abrir site…")).unwrap();
        let red = Rgba::parse("#e5484d").unwrap();
        assert!(model.set_highlight_color(0, Some(red)));
        assert_eq!(model.level()[0].highlight.and_then(|h| h.color), Some(red));
        assert!(model.set_highlight_color(0, None));
        assert_eq!(model.level()[0].highlight, None);
        assert!(model.set_icon(0, Some("klipper")));
        assert!(model.set_icon(0, Some("")));
        assert_eq!(model.level()[0].icon, None);
        let url = Action::OpenUrl {
            url: "https://example.com".into(),
        };
        assert!(model.set_action(0, url.clone()));
        assert_eq!(model.level()[0].action, Some(url));
        let drawer = model.add_drawer().unwrap();
        assert!(!model.set_action(drawer, Action::ClipboardHistory));
        for (color, _) in HIGHLIGHTS.iter().skip(1) {
            assert!(Rgba::parse(color.unwrap()).is_ok());
        }
    }

    fn url_fields(model: &MenuModel, index: usize, url: &str) -> toml::Value {
        let mut fields = model.action_fields(index).unwrap();
        fields
            .as_table_mut()
            .unwrap()
            .insert("url".into(), url.into());
        fields
    }

    fn site(model: &mut MenuModel, url: &str) -> usize {
        let index = model.add(&entry("Abrir site…")).unwrap();
        model.set_action(
            index,
            Action::OpenUrl {
                url: url.to_owned(),
            },
        );
        model.end_typing();
        index
    }

    #[test]
    fn invalid_action_draft_blocks_saving_and_is_kept_across_navigation() {
        let mut model = empty();
        let index = site(&mut model, "https://antes.example");
        let saved = model.level()[index].action.clone();
        let changes = model.changes();

        // Apagar a URL nos ajustes: não entra no menu, fica como rascunho e bloqueia salvar.
        assert!(!model.edit_action_fields(index, url_fields(&model, index, "")));
        assert_eq!(model.level()[index].action, saved);
        assert_eq!(model.changes(), changes);
        assert!(model.has_draft(index) && model.has_drafts());
        assert!(model.draft_problem(index).is_some());
        assert_eq!(model.problems().len(), 1, "{:?}", model.problems());
        assert!(model.problems()[0].contains("Abrir site"));
        // O formulário reabre com o que foi digitado, mesmo depois de navegar.
        let drawer = model.add_drawer().unwrap();
        model.open(drawer);
        assert!(!model.problems().is_empty());
        model.back();
        assert_eq!(
            model.action_fields(index).unwrap().get("url"),
            Some(&toml::Value::from(""))
        );

        // Corrigir aplica a ação (um passo de desfazer) e libera.
        assert!(
            model.edit_action_fields(index, url_fields(&model, index, "https://depois.example"))
        );
        assert!(!model.has_draft(index));
        assert_eq!(
            model.level()[index].action,
            Some(Action::OpenUrl {
                url: "https://depois.example".into()
            })
        );
        model.request_removal(drawer);
        assert!(model.problems().is_empty(), "{:?}", model.problems());
    }

    #[test]
    fn draft_belongs_to_the_item_not_to_the_slot() {
        let mut model = empty();
        site(&mut model, "https://um.example");
        model.add(&entry("Copiar")).unwrap();
        let copy = model.level()[1].action.clone();

        // Rascunho inválido no item 0; o item sai e o Copiar ocupa a vaga 0.
        model.edit_action_fields(0, url_fields(&model, 0, ""));
        assert_eq!(model.request_removal(0), Removal::Removed);
        assert!(!model.has_drafts() && model.problems().is_empty());
        assert!(!model.has_draft(0));
        let fields = model.action_fields(0).unwrap();
        assert_eq!(fields.clone().try_into::<Action>().ok(), copy);
        // Editar o Copiar não vira "Abrir site".
        let mut keys = fields;
        keys.as_table_mut()
            .unwrap()
            .insert("combo".into(), "ctrl+shift+c".into());
        assert!(model.edit_action_fields(0, keys));
        assert!(matches!(model.level()[0].action, Some(Action::Keys { .. })));

        // Reordenar: o rascunho segue o item até a vaga nova.
        let mut model = empty();
        site(&mut model, "https://um.example");
        model.add(&entry("Copiar")).unwrap();
        model.edit_action_fields(0, url_fields(&model, 0, ""));
        let id = model.id_of(0);
        assert!(model.move_down(0));
        assert_eq!(model.id_of(1), id);
        assert!(model.has_draft(1) && !model.has_draft(0));
        assert!(model.move_to(1, 0));
        assert!(model.has_draft(0) && !model.has_draft(1));
        // Um item novo nunca herda o id (nem o rascunho) de um que saiu.
        let old = model.id_of(0);
        model.request_removal(0);
        let fresh = site(&mut model, "https://dois.example");
        assert_ne!(model.id_of(fresh), old);
        assert!(!model.has_draft(fresh));
        // Rascunho de item dentro de uma gaveta tirada sai junto; desfazer descarta rascunhos.
        let drawer = model.add_drawer().unwrap();
        model.open(drawer);
        site(&mut model, "https://tres.example");
        model.edit_action_fields(0, url_fields(&model, 0, ""));
        model.back();
        model.request_removal(drawer);
        assert!(model.confirm_removal());
        assert!(!model.has_drafts());
        model.edit_action_fields(fresh, url_fields(&model, fresh, ""));
        assert!(model.undo());
        assert!(!model.has_drafts());
    }

    #[test]
    fn drag_moves_one_item_in_one_undo_step_and_selection_follows() {
        let mut model = empty();
        for name in ["Copiar", "Colar", "Excluir", "Recortar"] {
            model.add(&entry(name)).unwrap();
        }
        let labels = |model: &MenuModel| -> Vec<String> {
            model.level().iter().map(|i| i.label.clone()).collect()
        };
        model.select(Some(0));
        let changes = model.changes();
        assert!(model.move_to(0, 2));
        assert_eq!(labels(&model), ["Colar", "Excluir", "Copiar", "Recortar"]);
        assert_eq!(model.selected(), Some(2));
        assert_eq!(model.changes(), changes + 1);
        // Seleção num item que só foi empurrado.
        model.select(Some(3));
        assert!(model.move_to(3, 0));
        assert_eq!(labels(&model), ["Recortar", "Colar", "Excluir", "Copiar"]);
        assert_eq!(model.selected(), Some(0));
        model.select(Some(1));
        assert!(model.move_to(0, 3));
        assert_eq!(model.selected(), Some(0));
        assert_eq!(labels(&model), ["Colar", "Excluir", "Copiar", "Recortar"]);
        // Soltar no mesmo lugar ou fora do nível não muda nada.
        assert!(!model.move_to(1, 1));
        assert!(!model.move_to(0, 4));
        // Um desfazer por arrasto.
        assert!(model.undo());
        assert_eq!(labels(&model), ["Recortar", "Colar", "Excluir", "Copiar"]);
        assert!(model.undo());
        assert!(model.undo());
        assert_eq!(labels(&model), ["Copiar", "Colar", "Excluir", "Recortar"]);
    }

    #[test]
    fn general_sync_and_save_accept_only_shared_preference() {
        let mut model = empty();
        model.sync_show_descriptions(false);
        assert!(!model.can_undo());
        assert_eq!(model.changes(), 1);
        model.accept_show_descriptions();
        assert_eq!(model.changes(), 0);
        model.set_show_descriptions(true);
        assert!(model.show_descriptions());
        model.add(&entry("Copiar")).unwrap();
        model.accept_show_descriptions();
        assert_eq!(model.changes(), 1);
        model.undo();
        assert_eq!(model.changes(), 0);
        assert!(model.show_descriptions());
    }

    #[test]
    fn show_descriptions_is_part_of_undo_and_is_saved() {
        let source = "theme = \"toolbox\"\nshow_descriptions = true\n";
        let config = Config::from_toml_str(source).unwrap();
        let mut model = MenuModel::new(config.menu, config.show_descriptions);
        assert!(!model.set_show_descriptions(true));
        assert!(!model.can_undo());

        // Única alteração: conta, e dá para desfazer e refazer.
        assert!(model.set_show_descriptions(false));
        assert_eq!(model.changes(), 1);
        assert!(model.undo());
        assert!(model.show_descriptions());
        assert_eq!(model.changes(), 0);
        assert!(model.redo());
        assert!(!model.show_descriptions());

        // Junto de outra edição: desfazer tira primeiro a mais recente.
        model.add(&entry("Copiar")).unwrap();
        assert!(model.undo());
        assert!(!model.show_descriptions());
        assert!(model.undo());
        assert!(model.show_descriptions());
        assert!(model.redo());

        let saved = crate::storage::update_config(
            source,
            None,
            Some(model.menu()),
            Some(model.show_descriptions()),
            None,
        )
        .unwrap();
        assert!(!Config::from_toml_str(&saved).unwrap().show_descriptions);
        model.mark_saved();
        assert_eq!(model.changes(), 0);
        assert!(!model.show_descriptions());
    }

    #[test]
    fn empty_drawer_is_a_problem_until_it_has_items() {
        let mut model = empty();
        let drawer = model.add_drawer().unwrap();
        assert!(!model.problems().is_empty());
        model.open(drawer);
        model.add(&entry("Copiar")).unwrap();
        assert!(model.problems().is_empty());
    }

    #[test]
    fn saved_toml_is_read_back_by_config() {
        let source = "# meu comentário\ntheme = \"toolbox\"\n";
        let mut model = MenuModel::new(Config::from_toml_str(source).unwrap().menu, true);
        model.go_to(0);
        // Esvazia a raiz e monta um menu com gaveta aninhada, tema e destaque.
        while model.used() > 0 {
            if model.request_removal(0) != Removal::Removed {
                model.confirm_removal();
            }
        }
        model.add(&entry("Copiar")).unwrap();
        let drawer = model.add(&entry(NEW_DRAWER_NAME)).unwrap();
        model.rename(drawer, "Coisas");
        model.set_theme(drawer, Some("cyberpunk"));
        model.set_highlight_color(0, Rgba::parse("#30a46c").ok());
        model.open(drawer);
        model.add(&entry("Ditado com IA")).unwrap();
        model.add(&entry("Traduzir")).unwrap();
        assert!(model.problems().is_empty());

        let saved =
            crate::storage::update_config(source, None, Some(model.menu()), Some(false), None)
                .unwrap();
        assert!(saved.contains("# meu comentário"));
        let config = Config::from_toml_str(&saved).unwrap();
        assert_eq!(&config.menu, model.menu());
        assert!(!config.show_descriptions);
        assert_eq!(config.menu.items[1].theme.as_deref(), Some("cyberpunk"));

        // Um menu inválido (gaveta vazia) nunca vira arquivo.
        model.go_to(0);
        model.add_drawer().unwrap();
        assert!(
            crate::storage::update_config(source, None, Some(model.menu()), None, None).is_err()
        );
    }
}

#[cfg(test)]
mod phase6_tests {
    use super::*;
    use toolbox_core::{Config, SideButton};
    #[test]
    fn inspector_theme_kind_follows_item() {
        let mut item = Config::default().menu.items[0].clone();
        item.items.clear();
        item.action = Some(Action::ClipboardHistory);
        assert_eq!(inspector_theme_kind(&item), "Tema da janela do histórico");
        assert!(inspector_theme_hint(&item).contains("clipboard"));
        item.action = Some(Action::Keys {
            combo: "ctrl+c".into(),
        });
        assert_eq!(inspector_theme_kind(&item), "Tema desta pílula");
        assert_eq!(
            inspector_theme_hint(&item),
            "Só esta pílula muda: cor, forma, ícone e foco."
        );
        item.action = None;
        assert_eq!(inspector_theme_kind(&item), "Tema desta gaveta");
        assert!(inspector_theme_hint(&item).starts_with("As subgavetas herdam"));
    }
    #[test]
    fn item_theme_undo_and_save_round_trip() {
        let mut config = Config::default();
        config.menu.items[0].items.clear();
        config.menu.items[0].action = Some(Action::Keys {
            combo: "ctrl+c".into(),
        });
        let mut model = MenuModel::new(config.menu.clone(), true);
        model.set_item_theme(&[0], Some("pixel".into()));
        assert_eq!(model.menu().items[0].theme.as_deref(), Some("pixel"));
        assert!(model.undo());
        assert_eq!(model.menu(), &config.menu);
        assert!(model.redo());
        config.menu = model.menu().clone();
        assert_eq!(
            Config::from_toml_str(&toml::to_string(&config).unwrap()).unwrap(),
            config
        );
    }
    #[test]
    fn button_theme_switcher_edits_that_button_only() {
        let mut model = MenuModel::new(Config::default().menu, true);
        model.set_button_theme(SideButton::Forward, Some("pixel".into()));
        assert_eq!(model.button_themes.forward.as_deref(), Some("pixel"));
        assert_eq!(model.button_themes.back, None);
        assert!(model.changes() > 0);
        assert!(model.undo());
        assert_eq!(model.button_themes.forward, None);
        assert!(model.redo());
        let mut config = Config::default();
        config.buttons.theme = model.button_themes.clone();
        assert_eq!(
            Config::from_toml_str(&toml::to_string(&config).unwrap()).unwrap(),
            config
        );
    }

    #[test]
    fn menu_inspector_builds_studio_action_toml() {
        use toolbox_core::studio::{Category as StudioCategory, StudioConfig};
        let entries = catalog(DictationMode::Plain);
        let studio = entries
            .iter()
            .find(|e| e.name == "Estúdio")
            .expect("cartão do Estúdio no catálogo");
        let mut model = MenuModel::new(Menu { items: Vec::new() }, true);
        let index = model.add(studio).unwrap();
        let fields = model.action_fields(index).unwrap();
        let mut pill = StudioPill::from_fields(&fields);
        assert_eq!(pill.open, StudioOpen::Last);
        assert!(pill.set_kind(OpenKind::Category, &StudioConfig::default()));
        assert_eq!(
            pill.open,
            StudioOpen::Category {
                category: StudioCategory::Text
            }
        );
        pill.tool = Some("text.clean".into());
        let expected: toml::Table = toml::from_str(
            r#"action = { type = "studio", open = { kind = "category", category = "text" }, tool = "text.clean" }"#,
        )
        .unwrap();
        assert_eq!(pill.fields(), expected["action"]);
        assert!(model.edit_action_fields(index, pill.fields()));
        assert_eq!(
            model.level()[index].action,
            Some(Action::Studio {
                open: StudioOpen::Category {
                    category: StudioCategory::Text
                },
                tool: Some("text.clean".into()),
            })
        );
        // Conjunto sem nenhum criado: a escolha não muda e a pílula continua válida.
        assert!(!pill.set_kind(OpenKind::Set, &StudioConfig::default()));
        assert_eq!(pill.kind(), OpenKind::Category);
    }

    #[test]
    fn forward_radial_mode_creates_and_edits_own_named_menu() {
        use toolbox_core::config::ButtonRole;

        let config = Config::default();
        let mut model = MenuModel::new(config.menu.clone(), true);
        model.load_config_extras(&config);
        assert!(model.menus().is_empty());

        // Trocar botão da frente para Menu radial cria [menus.frente] vazio e muda o menu ativo.
        assert!(model.set_button_mode(SideButton::Forward, ButtonMode::RadialMenu));
        assert_eq!(
            *model.button_role(SideButton::Forward),
            ButtonRole::RadialMenu {
                menu: Some(FORWARD_MENU_NAME.into())
            }
        );
        assert_eq!(model.menus().get(FORWARD_MENU_NAME), Some(&Menu::default()));
        assert_eq!(model.active_menu(), Some(FORWARD_MENU_NAME));
        assert_eq!(model.used(), 0);
        assert!(model.problems().is_empty(), "{:?}", model.problems());

        // Adicionar uma ação entra em [menus.frente], sem tocar no menu principal.
        let main_before = model.menu().clone();
        let copy = catalog(DictationMode::Plain)
            .into_iter()
            .find(|e| e.name == "Copiar")
            .unwrap();
        model.add(&copy).unwrap();
        assert_eq!(model.used(), 1);
        assert_eq!(model.menu(), &main_before);
        assert_eq!(model.menus()[FORWARD_MENU_NAME].items.len(), 1);
        assert_eq!(model.menus()[FORWARD_MENU_NAME].items[0].label, "Copiar");

        // Desfazer tira o item, depois desfaz a troca de modo.
        assert!(model.undo());
        assert!(model.menus()[FORWARD_MENU_NAME].items.is_empty());
        assert!(model.undo());
        assert_eq!(
            *model.button_role(SideButton::Forward),
            config.buttons.forward
        );
        assert!(model.menus().is_empty());
    }

    #[test]
    fn button_roles_switch_modes_and_validate_combo_draft() {
        use toolbox_core::config::ButtonRole;

        let config = Config::default();
        let mut model = MenuModel::new(config.menu.clone(), true);
        model.load_config_extras(&config);

        assert!(model.set_button_mode(SideButton::Forward, ButtonMode::Keys));
        assert_eq!(
            *model.button_role(SideButton::Forward),
            ButtonRole::Action {
                action: Action::Keys {
                    combo: "Alt+Tab".into()
                }
            }
        );
        // Combo vazio vira rascunho inválido e bloqueia salvar.
        assert!(!model.set_button_combo(SideButton::Forward, "  "));
        assert!(model.has_drafts());
        assert!(!model.problems().is_empty());
        // Combo válido limpa o rascunho.
        assert!(model.set_button_combo(SideButton::Forward, "Meta+D"));
        assert!(!model.has_drafts());
        assert_eq!(
            *model.button_role(SideButton::Forward),
            ButtonRole::Action {
                action: Action::Keys {
                    combo: "Meta+D".into()
                }
            }
        );

        // Trocar para Uma ação e escolher ação da lista.
        assert!(model.set_button_mode(SideButton::Forward, ButtonMode::Action));
        let action = Action::ClipboardHistory;
        assert!(model.set_button_action(SideButton::Forward, action.clone()));
        assert_eq!(
            *model.button_role(SideButton::Forward),
            ButtonRole::Action { action }
        );
    }

    #[test]
    fn apply_config_extras_only_rewrites_menus_changed_by_page() {
        let source = r#"
[buttons.forward]
type = "radial_menu"
menu = "frente"

[[menus.frente.items]]
label = "Gaveta"
theme = "meu"
[[menus.frente.items.items]]
label = "Captura"
action = { type = "screenshot", region = true }

[[menus.outro.items]]
label = "Colar"
theme = "meu"
action = { type = "keys", combo = "ctrl+v" }
"#;
        let config = Config::from_toml_str(source).unwrap();
        let mut model = MenuModel::new(config.menu.clone(), true);
        model.load_config_extras(&config);
        // Edita só o menu `frente`; `outro` não foi tocado pela página Menu.
        model.sync_active_menu_for(SideButton::Forward);
        let copy = catalog(DictationMode::Plain)
            .into_iter()
            .find(|e| e.name == "Copiar")
            .unwrap();
        model.add(&copy).unwrap();

        let mut target = config.clone();
        target.forget_theme("meu");
        model.apply_config_extras(&mut target);

        assert_eq!(target.menus["frente"].items.len(), 2);
        assert_eq!(
            target.menus["outro"].items[0].theme, None,
            "menu extra não editado não deve ser sobrescrito pelo modelo"
        );
    }

    #[test]
    fn catalog_has_paste_as_and_media_drawers_with_all_items() {
        let entries = catalog(DictationMode::Plain);
        let paste_drawer = entries
            .iter()
            .find(|e| e.kind == EntryKind::Drawer && e.name == "Colar como…")
            .expect("gaveta Colar como… no catálogo");
        let media_drawer = entries
            .iter()
            .find(|e| e.kind == EntryKind::Drawer && e.name == "Mídia")
            .expect("gaveta Mídia no catálogo");

        let mut model = MenuModel::new(Menu { items: vec![] }, true);
        let p_idx = model.add(paste_drawer).expect("adiciona Colar como");
        let m_idx = model.add(media_drawer).expect("adiciona Mídia");
        assert_eq!(model.level()[p_idx].label, "Colar como");
        assert_eq!(model.level()[p_idx].items.len(), 4);
        for format in PasteFormat::OFFERED {
            assert!(
                model.level()[p_idx]
                    .items
                    .iter()
                    .any(|item| item.action == Some(Action::PasteAs { format })),
                "falta {format:?} na gaveta Colar como"
            );
        }
        assert!(
            !model.level()[p_idx].items.iter().any(|item| item.action
                == Some(Action::PasteAs {
                    format: PasteFormat::CleanUrl
                })),
            "o Link limpo saiu do catálogo"
        );
        assert_eq!(model.level()[m_idx].label, "Mídia");
        assert_eq!(model.level()[m_idx].items.len(), 5);
        for op in MediaOp::ALL {
            assert!(
                model.level()[m_idx]
                    .items
                    .iter()
                    .any(|item| item.action == Some(Action::Media { op })),
                "falta {op:?} na gaveta Mídia"
            );
        }
        // Abrir a gaveta e manipular filhos preserva IdNodes e desfazer.
        assert!(model.open(p_idx));
        assert_eq!(model.level().len(), 4);
        let first_id = model.id_of(0).expect("id do primeiro formato");
        let second_id = model.id_of(1).expect("id do segundo formato");
        assert_ne!(first_id, second_id);
        assert!(model.move_down(0));
        assert_eq!(model.id_of(1), Some(first_id));
        assert!(model.menu().validate().is_ok());
    }

    #[test]
    fn seq_colar_o_proximo_esta_no_catalogo() {
        let entries = catalog(DictationMode::default());
        let entry = entries
            .iter()
            .find(|e| matches!(&e.kind, EntryKind::Action(Action::PasteNext)))
            .expect("entrada no catálogo");
        assert_eq!(entry.item_name(), "Colar o próximo");
        assert_eq!(action_label(&Action::PasteNext, &[]), "Colar o próximo");
    }

    #[test]
    fn catalog_includes_pin_region_in_capture_category() {
        let entries = catalog(DictationMode::Plain);
        let pin = entries
            .iter()
            .find(|e| matches!(e.kind, EntryKind::Action(Action::PinRegion)))
            .expect("Fixar na tela no catálogo");
        assert_eq!(pin.category, Category::Capture);
        assert_eq!(pin.name, "Fixar na tela");
        assert_eq!(pin.icon, "window-pin");
        assert!(!pin.phrase.is_empty());
        assert!(!pin.example.is_empty());
        assert_eq!(action_label(&Action::PinRegion, &entries), "Fixar na tela");
        assert_eq!(
            action_icon(&Action::PinRegion, &entries),
            Some("window-pin")
        );
        assert_eq!(
            action_category(&Action::PinRegion, &entries),
            Category::Capture
        );
        assert!(
            search(&entries, None, "fixar")
                .iter()
                .any(|e| matches!(e.kind, EntryKind::Action(Action::PinRegion)))
        );
        assert!(icon_words("window-pin").is_some());
    }

    // Leva 3b, Task 12: escolha do seletor de janelas no modelo, desfazer e reset ao trocar combo.
    #[test]
    fn button_window_switcher_changes_undoes_and_resets_for_non_held_combos() {
        use toolbox_core::WindowSwitcher;

        let mut cfg = Config::default();
        let mut model = MenuModel::new(cfg.menu.clone(), cfg.show_descriptions);
        model.load_config_extras(&cfg);
        assert_eq!(
            model.button_window_switcher(SideButton::Forward),
            WindowSwitcher::Kde
        );

        // Em modo Ditado, não aceita Radial.
        assert!(!model.set_button_window_switcher(SideButton::Forward, WindowSwitcher::Radial));

        // Em modo Atalho (padrão Alt+Tab), aceita Radial, entra no desfazer e salva no Config.
        assert!(model.set_button_mode(SideButton::Forward, ButtonMode::Keys));
        model.mark_saved();
        assert!(model.set_button_window_switcher(SideButton::Forward, WindowSwitcher::Radial));
        assert_eq!(
            model.button_window_switcher(SideButton::Forward),
            WindowSwitcher::Radial
        );
        assert_eq!(model.changes(), 1);

        model.apply_config_extras(&mut cfg);
        assert_eq!(
            cfg.buttons.window_switcher_for(SideButton::Forward),
            WindowSwitcher::Radial
        );
        assert!(cfg.validate().is_ok());

        // Ctrl+Z volta para Padrão do KDE e Ctrl+Shift+Z refaz.
        assert!(model.undo());
        assert_eq!(
            model.button_window_switcher(SideButton::Forward),
            WindowSwitcher::Kde
        );
        assert!(model.redo());
        assert_eq!(
            model.button_window_switcher(SideButton::Forward),
            WindowSwitcher::Radial
        );

        // Trocar para Ctrl+Tab (troca de aba, não de janela) volta para KDE e recusa Radial.
        assert!(model.set_button_combo(SideButton::Forward, "Ctrl+Tab"));
        assert_eq!(
            model.button_window_switcher(SideButton::Forward),
            WindowSwitcher::Kde
        );
        assert!(!model.set_button_window_switcher(SideButton::Forward, WindowSwitcher::Radial));
        model.apply_config_extras(&mut cfg);
        assert!(cfg.validate().is_ok());

        // Voltar para Alt+Tab aceita Radial de novo, e Meta+D volta para KDE.
        assert!(model.set_button_combo(SideButton::Forward, "Alt+Tab"));
        assert!(model.set_button_window_switcher(SideButton::Forward, WindowSwitcher::Radial));
        assert!(model.set_button_combo(SideButton::Forward, "Meta+D"));
        assert_eq!(
            model.button_window_switcher(SideButton::Forward),
            WindowSwitcher::Kde
        );
        model.apply_config_extras(&mut cfg);
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn ask_screen_is_in_the_ai_category() {
        let entries = catalog(DictationMode::Plain);
        assert!(
            entries
                .iter()
                .any(|e| e.kind == EntryKind::Action(Action::AskScreen))
        );
        assert_eq!(
            action_label(&Action::AskScreen, &entries),
            "Perguntar sobre a tela"
        );
        assert_eq!(action_category(&Action::AskScreen, &entries), Category::Ai);
    }

    #[test]
    fn catalog_includes_voice_edit_in_ai_category() {
        let entries = catalog(DictationMode::parse("natural").unwrap());
        let action = Action::Dictation {
            mode: DictationMode::voice_edit(),
        };
        let entry = entries
            .iter()
            .find(|e| matches!(&e.kind, EntryKind::Action(a) if a == &action))
            .expect("Editar por voz no catálogo");
        assert_eq!(entry.category, Category::Ai);
        assert_eq!(entry.name, "Editar por voz");
        assert_eq!(entry.icon, "audio-input-microphone");
        assert_eq!(action_label(&action, &[]), "Editar por voz");
        assert_eq!(action_category(&action, &[]), Category::Ai);
        assert_eq!(
            button_sentence(
                &ButtonRole::Dictation {
                    mode: Some(DictationMode::voice_edit())
                },
                &entries
            ),
            "Segurar faz Editar por voz"
        );
    }
}

#[cfg(test)]
mod device_tests {
    use super::*;
    use toolbox_core::{Action, Config};

    fn leaf(label: &str, key: Option<&str>, pad: Option<u16>) -> MenuItem {
        MenuItem {
            label: label.into(),
            icon: None,
            action: Some(Action::Keys {
                combo: "ctrl+c".into(),
            }),
            items: Vec::new(),
            description: None,
            theme: None,
            highlight: None,
            key: key.map(str::to_owned),
            pad_button: pad,
        }
    }

    fn drawer(label: &str, items: Vec<MenuItem>) -> MenuItem {
        MenuItem {
            action: None,
            items,
            ..leaf(label, None, None)
        }
    }

    #[test]
    fn item_badges_put_the_device_badge_strong_and_the_other_faded() {
        let item = leaf("Editar", Some("e"), Some(0x133));
        let mouse = item_badges(&item, Device::Mouse);
        assert_eq!(
            mouse,
            vec![
                Badge {
                    kind: BadgeKind::Key,
                    text: "E".into(),
                    strong: true
                },
                Badge {
                    kind: BadgeKind::Pad,
                    text: "X".into(),
                    strong: false
                },
            ]
        );
        let pad = item_badges(&item, Device::Pad);
        assert!(!pad[0].strong && pad[1].strong);
        // Combinação na forma canônica; sem atalho, sem selo.
        let combo = leaf("C", Some("ctrl+shift+d"), None);
        assert_eq!(item_badges(&combo, Device::Pad)[0].text, "Ctrl+Shift+D");
        assert_eq!(item_badges(&combo, Device::Pad).len(), 1);
        assert!(item_badges(&leaf("Nada", None, None), Device::Mouse).is_empty());
    }

    #[test]
    fn inside_shortcuts_list_the_drawer_contents_with_overflow_and_tooltip() {
        assert!(inside_shortcuts(&leaf("a", Some("a"), None), Device::Mouse).is_none());
        assert!(
            inside_shortcuts(&drawer("Vazia", vec![leaf("x", None, None)]), Device::Mouse)
                .is_none()
        );
        let apps = drawer(
            "Apps",
            vec![
                leaf("Firefox", None, Some(0x134)),
                leaf("Terminal", Some("t"), None),
                drawer("Mais", vec![leaf("Arquivos", Some("f"), Some(0x136))]),
                leaf("Editor", Some("ctrl+e"), None),
            ],
        );
        let mouse = inside_shortcuts(&apps, Device::Mouse).expect("tem atalhos dentro");
        // As teclas (o aparelho da aba) vêm antes; no máximo 3 selos, o resto em "+N".
        let texts: Vec<_> = mouse.badges.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(texts, ["T", "F", "Ctrl+E"]);
        assert!(mouse.badges.iter().all(|b| b.strong));
        assert_eq!(mouse.extra, 2);
        assert_eq!(
            mouse.tooltip,
            "Firefox · Y\nTerminal · T\nArquivos · F · LB\nEditor · Ctrl+E"
        );
        let pad = inside_shortcuts(&apps, Device::Pad).unwrap();
        let texts: Vec<_> = pad.badges.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(texts, ["Y", "LB", "T"]);
        assert!(pad.badges[0].strong && !pad.badges[2].strong);
        assert_eq!(pad.extra, 2);
    }

    #[test]
    fn show_main_menu_leaves_a_named_menu_and_keeps_saving_intact() {
        let mut config = Config::from_toml_str(
            "[buttons.forward]\ntype = 'radial_menu'\nmenu = 'frente'\n\
             [[menus.frente.items]]\nlabel = 'F'\naction = { type = 'keys', combo = 'a' }\n",
        )
        .unwrap();
        config.menu.items.truncate(3);
        let mut model = MenuModel::new(config.menu.clone(), true);
        model.load_config_extras(&config);
        model.sync_active_menu_for(toolbox_core::SideButton::Forward);
        assert_eq!(model.active_menu(), Some("frente"));
        model.select(Some(0));
        model.show_main_menu();
        assert_eq!(model.active_menu(), None);
        assert_eq!(model.selected(), None);
        assert_eq!(model.level().len(), 3);
        assert_eq!(model.changes(), 0);
    }
}
