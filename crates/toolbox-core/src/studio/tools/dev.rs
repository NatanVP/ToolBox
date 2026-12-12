//! Ferramentas de Dev do Estúdio (Leva 1). Parte 1: codificar, hash, JSON, YAML, XML, SQL,
//! HTML e CSS, regex e JWT. Parte 2: UUID e Nano ID, timestamp, senha, base numérica, URL,
//! cron, JSON → TypeScript e .gitignore.
//!
//! Comportamento anotado em `docs/research/estudio/jellykit-leva1.md`; o código é próprio.
//! Nenhuma mensagem de erro traz conteúdo: só onde (linha, coluna, posição).

use std::fmt::Write as _;

use regex::{Regex, RegexBuilder};

use crate::studio::{
    Category, InfoRow, OptionKind, OptionSpec, OptionValues, ToolCtx, ToolError, ToolOutput,
    ToolShape, ToolSpec, Variant,
};
use crate::transform::{self, Json, MAX_OUTPUT, TransformError};

pub static TOOLS: &[&ToolSpec] = &[
    &CODEC, &HASH, &JSON, &YAML_JSON, &XML, &SQL, &HTML_CSS, &REGEX, &JWT, &UUID, &TIMESTAMP,
    &PASSWORD, &BASE, &URL, &CRON, &JSON_TS, &GITIGNORE,
];

fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::Invalid {
        message: message.into(),
    }
}

fn from_transform(e: TransformError) -> ToolError {
    match e {
        TransformError::OutputTooLarge => ToolError::TooLarge,
        other => invalid(capitalize(&other.to_string())),
    }
}

/// Primeira letra maiúscula (as mensagens de `transform` começam em minúscula).
fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn row(label: impl Into<String>, value: impl Into<String>) -> InfoRow {
    InfoRow {
        label: label.into(),
        value: value.into(),
    }
}

const fn toggle(key: &'static str, label: &'static str, default: bool) -> OptionSpec {
    OptionSpec {
        key,
        label,
        group: None,
        kind: OptionKind::Toggle { default },
    }
}

const fn choice(
    key: &'static str,
    label: &'static str,
    choices: &'static [(&'static str, &'static str)],
    default: &'static str,
) -> OptionSpec {
    OptionSpec {
        key,
        label,
        group: None,
        kind: OptionKind::Choice { choices, default },
    }
}

const fn line(key: &'static str, label: &'static str, placeholder: &'static str) -> OptionSpec {
    OptionSpec {
        key,
        label,
        group: None,
        kind: OptionKind::Text {
            default: "",
            placeholder,
            multiline: false,
            max_chars: None,
        },
    }
}

const fn in_group(mut option: OptionSpec, group: &'static str) -> OptionSpec {
    option.group = Some(group);
    option
}

const fn variant(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    preset: &'static [(&'static str, &'static str)],
) -> Variant {
    Variant {
        id,
        label,
        icon,
        preset,
    }
}

/// Indentação: dois espaços, quatro ou tab.
const INDENTS: &[(&str, &str)] = &[("2", "2 espaços"), ("4", "4 espaços"), ("tab", "Tab")];

fn indent_unit(id: &str) -> &'static str {
    match id {
        "4" => "    ",
        "tab" => "\t",
        _ => "  ",
    }
}

/// Quebra de linha dominante da entrada: CRLF se aparecer, senão LF.
fn eol_of(s: &str) -> &'static str {
    if s.contains("\r\n") { "\r\n" } else { "\n" }
}

/// Posição em caracteres (1-based) do byte `pos`.
fn char_pos(s: &str, pos: usize) -> usize {
    s.get(..pos).map_or(0, |b| b.chars().count()) + 1
}

/// Erro com linha e coluna do byte `pos`.
fn at(s: &str, pos: usize) -> String {
    let (l, c) = transform::line_col(s, pos);
    format!("linha {l}, coluna {c}")
}

/// Profundidade máxima de HTML e XML: a árvore é desenhada com recursão, e mais níveis que
/// isso estourariam a pilha da janela.
const MAX_MARKUP_DEPTH: usize = 256;

/// Para quando a saída já passou do teto, antes de crescer mais.
fn check_size(out: &str) -> Result<(), ToolError> {
    if out.len() > MAX_OUTPUT {
        Err(ToolError::TooLarge)
    } else {
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// dev.codec
// ---------------------------------------------------------------------------------------------

const FORMATS: &[(&str, &str)] = &[
    ("base64", "Base64"),
    ("base64url", "Base64URL"),
    ("base32", "Base32"),
    ("url", "URL"),
    ("html", "Entidades HTML"),
    ("hex", "Hexadecimal"),
    ("binary", "Binário"),
    ("unicode", "Escapes Unicode (\\u)"),
    ("rot13", "ROT13"),
    ("morse", "Código Morse"),
];

static CODEC: ToolSpec = ToolSpec {
    id: "dev.codec",
    category: Category::Dev,
    also_in: &[],
    name: "Codificar e decodificar",
    icon: "⇄",
    description: "Base64, Base32, URL, entidades HTML, hex, binário, \\u, ROT13 e Morse, nas duas direções.",
    keywords: &[
        "base64",
        "base32",
        "url",
        "encode",
        "decode",
        "html",
        "entidades",
        "hex",
        "binário",
        "unicode",
        "rot13",
        "morse",
        "codificar",
        "decodificar",
        "percent",
    ],
    shape: ToolShape::Transform,
    options: &[
        choice("format", "Formato", FORMATS, "base64"),
        choice(
            "direction",
            "Direção",
            &[("encode", "Codificar"), ("decode", "Decodificar")],
            "encode",
        ),
        in_group(toggle("padding", "Com = no fim", true), "Base64"),
        in_group(
            choice(
                "url_mode",
                "Modo",
                &[
                    ("component", "Componente"),
                    ("full", "URL inteira"),
                    ("form", "Formulário (+)"),
                ],
                "component",
            ),
            "URL",
        ),
        in_group(
            toggle("plus_space", "Ao decodificar, + é espaço", true),
            "URL",
        ),
        in_group(toggle("html_quotes", "Escapar aspas", true), "HTML"),
        in_group(toggle("html_ascii", "Não-ASCII como &#x…;", false), "HTML"),
        in_group(
            choice(
                "separator",
                "Separador",
                &[
                    ("space", "Espaço"),
                    ("none", "Nenhum"),
                    ("comma", "Vírgula"),
                    ("line", "Linha"),
                ],
                "space",
            ),
            "Hex e binário",
        ),
        in_group(
            toggle("uppercase", "Hex em maiúsculas", false),
            "Hex e binário",
        ),
        in_group(
            choice(
                "unicode_style",
                "Estilo",
                &[("u4", "\\uXXXX (JSON, JS)"), ("braces", "\\u{…}")],
                "u4",
            ),
            "Unicode",
        ),
    ],
    variants: &[
        variant(
            "base64_encode",
            "Codificar Base64",
            "64",
            &[("format", "base64")],
        ),
        variant(
            "base64_decode",
            "Decodificar Base64",
            "64→",
            &[("format", "base64"), ("direction", "decode")],
        ),
        variant(
            "base64url_encode",
            "Codificar Base64URL",
            "64u",
            &[("format", "base64url"), ("padding", "false")],
        ),
        variant(
            "base64url_decode",
            "Decodificar Base64URL",
            "64u",
            &[("format", "base64url"), ("direction", "decode")],
        ),
        variant(
            "base32_encode",
            "Codificar Base32",
            "32",
            &[("format", "base32")],
        ),
        variant(
            "base32_decode",
            "Decodificar Base32",
            "32→",
            &[("format", "base32"), ("direction", "decode")],
        ),
        variant("url_encode", "Codificar URL", "%", &[("format", "url")]),
        variant(
            "url_decode",
            "Decodificar URL",
            "%→",
            &[("format", "url"), ("direction", "decode")],
        ),
        variant("html_encode", "Escapar HTML", "&;", &[("format", "html")]),
        variant(
            "html_decode",
            "Desescapar HTML",
            "&→",
            &[("format", "html"), ("direction", "decode")],
        ),
        variant("hex_encode", "Texto → hex", "0x", &[("format", "hex")]),
        variant(
            "hex_decode",
            "Hex → texto",
            "0x→",
            &[("format", "hex"), ("direction", "decode")],
        ),
        variant(
            "binary_encode",
            "Texto → binário",
            "01",
            &[("format", "binary")],
        ),
        variant(
            "binary_decode",
            "Binário → texto",
            "01→",
            &[("format", "binary"), ("direction", "decode")],
        ),
        variant(
            "unicode_encode",
            "Texto → \\u",
            "\\u",
            &[("format", "unicode")],
        ),
        variant(
            "unicode_decode",
            "\\u → texto",
            "\\u→",
            &[("format", "unicode"), ("direction", "decode")],
        ),
        variant("rot13", "ROT13", "13", &[("format", "rot13")]),
        variant(
            "morse_encode",
            "Texto → Morse",
            "·−",
            &[("format", "morse")],
        ),
        variant(
            "morse_decode",
            "Morse → texto",
            "·−→",
            &[("format", "morse"), ("direction", "decode")],
        ),
    ],
    run: run_codec,
};

/// Resultado de decodificar: texto, ou bytes que não são UTF-8 (viram um relatório com hex).
enum Decoded {
    Text(String),
    Bytes(Vec<u8>),
}

impl Decoded {
    fn from_bytes(bytes: Vec<u8>) -> Decoded {
        match String::from_utf8(bytes) {
            Ok(s) => Decoded::Text(s),
            Err(e) => Decoded::Bytes(e.into_bytes()),
        }
    }
}

fn run_codec(_: &ToolCtx<'_>, input: &str, values: &OptionValues) -> Result<ToolOutput, ToolError> {
    if input.is_empty() {
        return Ok(ToolOutput::Text(String::new()));
    }
    let format = CODEC.text(values, "format");
    let decode = CODEC.text(values, "direction") == "decode";
    if !decode {
        return encode(format, input, values).map(ToolOutput::Text);
    }
    match decode_text(format, input, values)? {
        Decoded::Text(s) => Ok(ToolOutput::Text(s)),
        Decoded::Bytes(bytes) => Ok(ToolOutput::Info(vec![
            row(
                "Aviso",
                "O resultado não é texto (UTF-8): pode ser um arquivo.",
            ),
            row("Bytes", bytes.len().to_string()),
            row("Hex", hex_encode(&bytes, " ", false)),
        ])),
    }
}

fn encode(format: &str, input: &str, values: &OptionValues) -> Result<String, ToolError> {
    use base64::Engine as _;
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    let padding = ToolSpec::bool(values, "padding");
    let sep = separator(CODEC.text(values, "separator"));
    Ok(match format {
        "base64" if padding => STANDARD.encode(input),
        "base64" => STANDARD_NO_PAD.encode(input),
        "base64url" if padding => URL_SAFE.encode(input),
        "base64url" => URL_SAFE_NO_PAD.encode(input),
        "base32" => base32_encode(input.as_bytes(), padding),
        "url" => url_encode(input, CODEC.text(values, "url_mode")),
        "html" => html_encode(
            input,
            ToolSpec::bool(values, "html_quotes"),
            ToolSpec::bool(values, "html_ascii"),
        ),
        "hex" => hex_encode(input.as_bytes(), sep, ToolSpec::bool(values, "uppercase")),
        "binary" => {
            let parts: Vec<String> = input.bytes().map(|b| format!("{b:08b}")).collect();
            parts.join(sep)
        }
        "unicode" => unicode_encode(input, CODEC.text(values, "unicode_style") == "braces"),
        "rot13" => rot13(input),
        "morse" => morse_encode(input),
        _ => input.to_owned(),
    })
}

fn decode_text(format: &str, input: &str, values: &OptionValues) -> Result<Decoded, ToolError> {
    Ok(match format {
        "base64" | "base64url" => {
            Decoded::from_bytes(transform::base64_decode_bytes(input).map_err(from_transform)?)
        }
        "base32" => Decoded::from_bytes(base32_decode(input)?),
        "url" => {
            let plus = ToolSpec::bool(values, "plus_space");
            let src = if plus {
                input.replace('+', " ")
            } else {
                input.to_owned()
            };
            Decoded::Text(transform::url_decode(&src).map_err(from_transform)?)
        }
        "html" => Decoded::Text(html_decode(input)),
        "hex" => Decoded::from_bytes(hex_decode(input)?),
        "binary" => Decoded::from_bytes(binary_decode(input)?),
        "unicode" => Decoded::Text(unicode_decode(input)?),
        "rot13" => Decoded::Text(rot13(input)),
        "morse" => Decoded::Text(morse_decode(input)),
        _ => Decoded::Text(input.to_owned()),
    })
}

fn separator(id: &str) -> &'static str {
    match id {
        "none" => "",
        "comma" => ", ",
        "line" => "\n",
        _ => " ",
    }
}

fn hex_encode(bytes: &[u8], sep: &str, upper: bool) -> String {
    let mut out = String::with_capacity(bytes.len() * (2 + sep.len()));
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push_str(sep);
        }
        if upper {
            let _ = write!(out, "{b:02X}");
        } else {
            let _ = write!(out, "{b:02x}");
        }
    }
    out
}

/// Aceita espaços, vírgulas, `:` e prefixos `0x` entre os bytes.
fn hex_decode(input: &str) -> Result<Vec<u8>, ToolError> {
    let mut digits: Vec<u8> = Vec::with_capacity(input.len() / 2);
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'0'
            && matches!(bytes.get(i + 1), Some(b'x' | b'X'))
            && digits.len().is_multiple_of(2)
        {
            i += 2;
            continue;
        }
        if b.is_ascii_hexdigit() {
            digits.push(b);
        } else if !(b.is_ascii_whitespace() || matches!(b, b',' | b':' | b'-')) {
            return Err(invalid(format!(
                "Hex inválido: caractere inesperado na posição {}.",
                char_pos(input, i)
            )));
        }
        i += 1;
    }
    if !digits.len().is_multiple_of(2) {
        return Err(invalid(
            "Hex inválido: número ímpar de dígitos (cada byte tem 2).",
        ));
    }
    Ok(digits
        .chunks(2)
        .map(|p| (hex_val(p[0]) << 4) | hex_val(p[1]))
        .collect())
}

fn hex_val(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

fn binary_decode(input: &str) -> Result<Vec<u8>, ToolError> {
    let mut bits: Vec<u8> = Vec::with_capacity(input.len());
    for (i, b) in input.bytes().enumerate() {
        match b {
            b'0' | b'1' => bits.push(b - b'0'),
            b if b.is_ascii_whitespace() || b == b',' => {}
            _ => {
                return Err(invalid(format!(
                    "Binário inválido: caractere inesperado na posição {}.",
                    char_pos(input, i)
                )));
            }
        }
    }
    if !bits.len().is_multiple_of(8) {
        return Err(invalid(
            "Binário inválido: o total de bits não é múltiplo de 8.",
        ));
    }
    Ok(bits
        .chunks(8)
        .map(|c| c.iter().fold(0u8, |acc, b| (acc << 1) | b))
        .collect())
}

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// Base32 do RFC 4648.
fn base32_encode(bytes: &[u8], padding: bool) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    for chunk in bytes.chunks(5) {
        let mut buf = [0u8; 5];
        buf[..chunk.len()].copy_from_slice(chunk);
        let n = buf.iter().fold(0u64, |acc, b| (acc << 8) | u64::from(*b));
        let chars = (chunk.len() * 8).div_ceil(5);
        for k in 0..8 {
            if k < chars {
                out.push(BASE32[((n >> (35 - 5 * k)) & 31) as usize] as char);
            } else if padding {
                out.push('=');
            }
        }
    }
    out
}

/// Sem diferença de caixa, `=` opcional, espaços ignorados.
fn base32_decode(input: &str) -> Result<Vec<u8>, ToolError> {
    let mut out = Vec::with_capacity(input.len() * 5 / 8);
    let mut acc: u64 = 0;
    let mut bits = 0u32;
    let mut padded = false;
    for (i, c) in input.char_indices() {
        if c.is_whitespace() {
            continue;
        }
        if c == '=' {
            padded = true;
            continue;
        }
        let up = c.to_ascii_uppercase();
        let value = BASE32.iter().position(|&b| char::from(b) == up);
        let Some(v) = value.filter(|_| !padded) else {
            return Err(invalid(format!(
                "Base32 inválido: caractere inesperado na posição {}.",
                char_pos(input, i)
            )));
        };
        acc = (acc << 5) | v as u64;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

/// `component`: só os não reservados do RFC 3986 ficam; `full`: mantém também os
/// separadores da URL; `form`: espaço vira `+`.
fn url_encode(s: &str, mode: &str) -> String {
    match mode {
        "full" => {
            let mut out = String::with_capacity(s.len() * 3);
            for b in s.bytes() {
                if b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*,;=".contains(&b) {
                    out.push(b as char);
                } else {
                    let _ = write!(out, "%{b:02X}");
                }
            }
            out
        }
        "form" => transform::url_encode(s).replace("%20", "+"),
        _ => transform::url_encode(s),
    }
}

fn html_encode(s: &str, quotes: bool, non_ascii: bool) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 8);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if quotes => out.push_str("&quot;"),
            '\'' if quotes => out.push_str("&#39;"),
            c if non_ascii && !c.is_ascii() => {
                let _ = write!(out, "&#x{:X};", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

/// Nomes das entidades de U+00A0 a U+00FF, em ordem.
const LATIN1: [&str; 96] = [
    "nbsp", "iexcl", "cent", "pound", "curren", "yen", "brvbar", "sect", "uml", "copy", "ordf",
    "laquo", "not", "shy", "reg", "macr", "deg", "plusmn", "sup2", "sup3", "acute", "micro",
    "para", "middot", "cedil", "sup1", "ordm", "raquo", "frac14", "frac12", "frac34", "iquest",
    "Agrave", "Aacute", "Acirc", "Atilde", "Auml", "Aring", "AElig", "Ccedil", "Egrave", "Eacute",
    "Ecirc", "Euml", "Igrave", "Iacute", "Icirc", "Iuml", "ETH", "Ntilde", "Ograve", "Oacute",
    "Ocirc", "Otilde", "Ouml", "times", "Oslash", "Ugrave", "Uacute", "Ucirc", "Uuml", "Yacute",
    "THORN", "szlig", "agrave", "aacute", "acirc", "atilde", "auml", "aring", "aelig", "ccedil",
    "egrave", "eacute", "ecirc", "euml", "igrave", "iacute", "icirc", "iuml", "eth", "ntilde",
    "ograve", "oacute", "ocirc", "otilde", "ouml", "divide", "oslash", "ugrave", "uacute", "ucirc",
    "uuml", "yacute", "thorn", "yuml",
];

const OTHER_ENTITIES: &[(&str, char)] = &[
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("euro", '€'),
    ("hellip", '…'),
    ("mdash", '—'),
    ("ndash", '–'),
    ("lsquo", '‘'),
    ("rsquo", '’'),
    ("ldquo", '“'),
    ("rdquo", '”'),
    ("bull", '•'),
    ("trade", '™'),
];

fn entity(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let code = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse::<u32>().ok()?,
        };
        return char::from_u32(code);
    }
    if let Some(i) = LATIN1.iter().position(|n| *n == name) {
        return char::from_u32(0xA0 + i as u32);
    }
    OTHER_ENTITIES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, c)| *c)
}

/// Entidade desconhecida fica como está.
fn html_decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let end = after
            .char_indices()
            .take(32)
            .find(|(_, c)| *c == ';' || c.is_whitespace() || *c == '&')
            .filter(|(_, c)| *c == ';');
        match end.and_then(|(i, _)| entity(&after[..i]).map(|c| (i, c))) {
            Some((i, c)) => {
                out.push(c);
                rest = &after[i + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn unicode_encode(s: &str, braces: bool) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c);
        } else if braces {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
        } else {
            let mut units = [0u16; 2];
            for u in c.encode_utf16(&mut units) {
                let _ = write!(out, "\\u{u:04x}");
            }
        }
    }
    out
}

/// `\uXXXX` (com pares substitutos) e `\u{…}`; o resto do texto fica igual.
fn unicode_decode(s: &str) -> Result<String, ToolError> {
    let bad = |i: usize| {
        invalid(format!(
            "Escape Unicode inválido na posição {}.",
            char_pos(s, i)
        ))
    };
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut last = 0;
    while i + 1 < b.len() {
        if b[i] == b'\\' && b[i + 1] == b'\\' {
            // Barra escapada: as duas ficam como estão e o `u` seguinte é texto comum.
            i += 2;
            continue;
        }
        if b[i] != b'\\' || b[i + 1] != b'u' {
            i += 1;
            continue;
        }
        out.push_str(&s[last..i]);
        let start = i;
        if b.get(i + 2) == Some(&b'{') {
            let close = s[i + 3..].find('}').ok_or_else(|| bad(start))?;
            let hex = &s[i + 3..i + 3 + close];
            let c = u32::from_str_radix(hex, 16)
                .ok()
                .and_then(char::from_u32)
                .ok_or_else(|| bad(start))?;
            out.push(c);
            i += 4 + close;
        } else {
            let unit = |at: usize| {
                s.get(at..at + 4)
                    .filter(|h| h.bytes().all(|x| x.is_ascii_hexdigit()))
                    .and_then(|h| u16::from_str_radix(h, 16).ok())
            };
            let hi = unit(i + 2).ok_or_else(|| bad(start))?;
            i += 6;
            if (0xD800..0xDC00).contains(&hi) {
                let lo = (s.get(i..i + 2) == Some("\\u"))
                    .then(|| unit(i + 2))
                    .flatten()
                    .filter(|lo| (0xDC00..0xE000).contains(lo))
                    .ok_or_else(|| bad(start))?;
                let c = char::decode_utf16([hi, lo])
                    .next()
                    .and_then(Result::ok)
                    .ok_or_else(|| bad(start))?;
                out.push(c);
                i += 6;
            } else {
                out.push(char::from_u32(u32::from(hi)).ok_or_else(|| bad(start))?);
            }
        }
        last = i;
    }
    out.push_str(&s[last..]);
    Ok(out)
}

fn rot13(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'a'..='z' => (((c as u8 - b'a') + 13) % 26 + b'a') as char,
            'A'..='Z' => (((c as u8 - b'A') + 13) % 26 + b'A') as char,
            c => c,
        })
        .collect()
}

const MORSE: &[(char, &str)] = &[
    ('a', ".-"),
    ('b', "-..."),
    ('c', "-.-."),
    ('d', "-.."),
    ('e', "."),
    ('f', "..-."),
    ('g', "--."),
    ('h', "...."),
    ('i', ".."),
    ('j', ".---"),
    ('k', "-.-"),
    ('l', ".-.."),
    ('m', "--"),
    ('n', "-."),
    ('o', "---"),
    ('p', ".--."),
    ('q', "--.-"),
    ('r', ".-."),
    ('s', "..."),
    ('t', "-"),
    ('u', "..-"),
    ('v', "...-"),
    ('w', ".--"),
    ('x', "-..-"),
    ('y', "-.--"),
    ('z', "--.."),
    ('0', "-----"),
    ('1', ".----"),
    ('2', "..---"),
    ('3', "...--"),
    ('4', "....-"),
    ('5', "....."),
    ('6', "-...."),
    ('7', "--..."),
    ('8', "---.."),
    ('9', "----."),
    ('.', ".-.-.-"),
    (',', "--..--"),
    ('?', "..--.."),
    ('\'', ".----."),
    ('!', "-.-.--"),
    ('/', "-..-."),
    ('(', "-.--."),
    (')', "-.--.-"),
    ('&', ".-..."),
    (':', "---..."),
    (';', "-.-.-."),
    ('=', "-...-"),
    ('+', ".-.-."),
    ('-', "-....-"),
    ('_', "..--.-"),
    ('"', ".-..-."),
    ('$', "...-..-"),
    ('@', ".--.-."),
];

/// Marca, no Morse, o caractere sem código (em vez de sumir com ele em silêncio).
const MORSE_UNKNOWN: &str = "#";

/// Letras sem acento; palavras separadas por ` / `.
fn morse_encode(s: &str) -> String {
    let words: Vec<String> = s
        .split_whitespace()
        .map(|word| {
            let codes: Vec<&str> = word
                .chars()
                .map(|c| {
                    let base = transform::fold_char(c);
                    MORSE
                        .iter()
                        .find(|(k, _)| *k == base)
                        .map_or(MORSE_UNKNOWN, |(_, code)| *code)
                })
                .collect();
            codes.join(" ")
        })
        .collect();
    words.join(" / ")
}

/// Letras em maiúsculas; código desconhecido vira `#`.
fn morse_decode(s: &str) -> String {
    let words: Vec<String> = s
        .split('/')
        .map(|word| {
            word.split_whitespace()
                .map(|code| {
                    let code = code.replace(['·', '•'], ".").replace(['−', '–', '_'], "-");
                    MORSE.iter().find(|(_, c)| *c == code).map_or_else(
                        || MORSE_UNKNOWN.to_owned(),
                        |(k, _)| k.to_uppercase().collect(),
                    )
                })
                .collect()
        })
        .filter(|w: &String| !w.is_empty())
        .collect();
    words.join(" ")
}

// ---------------------------------------------------------------------------------------------
// dev.hash
// ---------------------------------------------------------------------------------------------

const ALGORITHMS: &[(&str, &str)] = &[
    ("md5", "MD5 (legado)"),
    ("sha1", "SHA-1 (legado)"),
    ("sha256", "SHA-256"),
    ("sha384", "SHA-384"),
    ("sha512", "SHA-512"),
];

static HASH: ToolSpec = ToolSpec {
    id: "dev.hash",
    category: Category::Dev,
    also_in: &[],
    name: "Hash",
    icon: "#",
    description: "MD5, SHA-1 e SHA-2 em hex ou Base64, com HMAC e comparação com o hash esperado.",
    keywords: &[
        "hash",
        "md5",
        "sha",
        "sha1",
        "sha256",
        "sha512",
        "hmac",
        "checksum",
        "resumo",
        "assinatura",
    ],
    shape: ToolShape::Transform,
    options: &[
        choice(
            "algorithm",
            "Algoritmo",
            &[
                ("md5", "MD5"),
                ("sha1", "SHA-1"),
                ("sha256", "SHA-256"),
                ("sha384", "SHA-384"),
                ("sha512", "SHA-512"),
                ("all", "Todos (relatório)"),
            ],
            "sha256",
        ),
        choice(
            "output",
            "Saída",
            &[("hex", "Hex"), ("base64", "Base64")],
            "hex",
        ),
        toggle("uppercase", "Hex em maiúsculas", false),
        toggle(
            "ignore_final_newline",
            "Ignorar a quebra de linha final",
            false,
        ),
        line("hmac_key", "Chave HMAC", "vazio = hash simples"),
        line("expected", "Hash esperado", "cole para comparar"),
    ],
    variants: &[
        variant("md5", "MD5", "md5", &[("algorithm", "md5")]),
        variant("sha1", "SHA-1", "sh1", &[("algorithm", "sha1")]),
        variant("sha256", "SHA-256", "256", &[("algorithm", "sha256")]),
        variant("sha384", "SHA-384", "384", &[("algorithm", "sha384")]),
        variant("sha512", "SHA-512", "512", &[("algorithm", "sha512")]),
    ],
    run: run_hash,
};

/// Hash (ou HMAC, com chave) de `data`.
fn digest(algorithm: &str, data: &[u8], key: Option<&[u8]>) -> Vec<u8> {
    use hmac::{Mac as _, SimpleHmac};
    use sha2::Digest as _;
    macro_rules! run {
        ($d:ty) => {
            match key {
                // `SimpleHmac` aceita chave de qualquer tamanho; `new_from_slice` não falha.
                Some(k) => match SimpleHmac::<$d>::new_from_slice(k) {
                    Ok(mut mac) => {
                        mac.update(data);
                        mac.finalize().into_bytes().to_vec()
                    }
                    Err(_) => Vec::new(),
                },
                None => <$d>::digest(data).to_vec(),
            }
        };
    }
    match algorithm {
        "md5" => run!(md5::Md5),
        "sha1" => run!(sha1::Sha1),
        "sha384" => run!(sha2::Sha384),
        "sha512" => run!(sha2::Sha512),
        _ => run!(sha2::Sha256),
    }
}

fn render_digest(bytes: &[u8], base64: bool, upper: bool) -> String {
    use base64::Engine as _;
    if base64 {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    } else {
        hex_encode(bytes, "", upper)
    }
}

/// Hash esperado sem espaços e sem diferença de caixa (no hex).
fn normalize_hash(s: &str, base64: bool) -> String {
    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if base64 {
        compact
    } else {
        compact.to_ascii_lowercase()
    }
}

fn run_hash(_: &ToolCtx<'_>, input: &str, values: &OptionValues) -> Result<ToolOutput, ToolError> {
    let data = if ToolSpec::bool(values, "ignore_final_newline") {
        input
            .strip_suffix('\n')
            .map_or(input, |s| s.strip_suffix('\r').unwrap_or(s))
    } else {
        input
    };
    let key = HASH.text(values, "hmac_key");
    let key = (!key.is_empty()).then_some(key.as_bytes());
    let base64 = HASH.text(values, "output") == "base64";
    let upper = ToolSpec::bool(values, "uppercase");
    let algorithm = HASH.text(values, "algorithm");
    let expected = HASH.text(values, "expected").trim();
    let hash_of = |alg: &str| render_digest(&digest(alg, data.as_bytes(), key), base64, upper);

    if algorithm != "all" && expected.is_empty() {
        return Ok(ToolOutput::Text(hash_of(algorithm)));
    }
    let mut rows = Vec::new();
    if algorithm == "all" {
        for (id, label) in ALGORITHMS {
            rows.push(row(*label, hash_of(id)));
        }
    } else {
        let label = ALGORITHMS
            .iter()
            .find(|(id, _)| *id == algorithm)
            .map_or("Hash", |(_, l)| *l);
        rows.push(row(label, hash_of(algorithm)));
    }
    if !expected.is_empty() {
        let want = normalize_hash(expected, base64);
        let found = ALGORITHMS
            .iter()
            .filter(|(id, _)| algorithm == "all" || *id == algorithm)
            .find(|(id, _)| normalize_hash(&hash_of(id), base64) == want);
        rows.push(row(
            "Comparação",
            match found {
                Some((_, label)) => format!("Confere ({label})"),
                None => "Não confere com o hash esperado".into(),
            },
        ));
    }
    if key.is_some() {
        rows.push(row("Modo", "HMAC com a chave dada"));
    }
    rows.push(row("Bytes", format!("{} (UTF-8)", data.len())));
    if data.ends_with('\n') {
        rows.push(row(
            "Aviso",
            "O texto termina em quebra de linha, que entra no hash. Ligue \"Ignorar a quebra de linha final\" se não deveria.",
        ));
    }
    Ok(ToolOutput::Info(rows))
}

// ---------------------------------------------------------------------------------------------
// dev.json
// ---------------------------------------------------------------------------------------------

static JSON: ToolSpec = ToolSpec {
    id: "dev.json",
    category: Category::Dev,
    also_in: &[Category::Data],
    name: "JSON",
    icon: "{}",
    description: "Formata, minifica, valida, ordena chaves e escapa, sem mexer nos números.",
    keywords: &[
        "json",
        "formatar",
        "minificar",
        "validar",
        "beautify",
        "prettify",
        "ordenar chaves",
        "escapar",
        "string",
    ],
    shape: ToolShape::Transform,
    options: &[
        choice(
            "mode",
            "Ação",
            &[
                ("format", "Formatar"),
                ("minify", "Minificar"),
                ("validate", "Validar"),
                ("sort_keys", "Ordenar chaves"),
                ("escape", "Escapar como string"),
                ("unescape", "Desescapar string"),
            ],
            "format",
        ),
        choice(
            "indent",
            "Indentação",
            &[
                ("2", "2 espaços"),
                ("4", "4 espaços"),
                ("tab", "Tab"),
                ("none", "Uma linha"),
            ],
            "2",
        ),
        toggle("escape_ascii", "Ao escapar, não-ASCII como \\uXXXX", false),
    ],
    variants: &[
        variant("format", "Formatar JSON", "{}", &[("mode", "format")]),
        variant("minify", "Minificar JSON", "{·}", &[("mode", "minify")]),
        variant("validate", "Validar JSON", "{✓}", &[("mode", "validate")]),
        variant(
            "sort_keys",
            "Ordenar chaves",
            "{↓}",
            &[("mode", "sort_keys")],
        ),
        variant(
            "escape",
            "Escapar como string",
            "\"\\",
            &[("mode", "escape")],
        ),
        variant(
            "unescape",
            "Desescapar string",
            "\\→",
            &[("mode", "unescape")],
        ),
    ],
    run: run_json,
};

/// Indentação escolhida; `None` = uma linha.
fn json_indent(id: &str) -> Option<&'static str> {
    (id != "none").then(|| indent_unit(id))
}

fn run_json(_: &ToolCtx<'_>, input: &str, values: &OptionValues) -> Result<ToolOutput, ToolError> {
    let indent = json_indent(JSON.text(values, "indent"));
    match JSON.text(values, "mode") {
        "minify" => transform::json_reformat_indent(input, None)
            .map(ToolOutput::Text)
            .map_err(from_transform),
        "validate" => json_report(input).map(ToolOutput::Info),
        "sort_keys" => {
            let mut json = transform::json_parse(input).map_err(from_transform)?;
            sort_keys(&mut json);
            let mut out = String::with_capacity(input.len());
            write_json(&mut out, &json, indent, 0)?;
            Ok(ToolOutput::Text(out))
        }
        "escape" => Ok(ToolOutput::Text(escape_json(
            input,
            ToolSpec::bool(values, "escape_ascii"),
        ))),
        "unescape" => unescape_json(input).map(ToolOutput::Text),
        _ => transform::json_reformat_indent(input, indent)
            .map(ToolOutput::Text)
            .map_err(from_transform),
    }
}

fn sort_keys(json: &mut Json) {
    match json {
        Json::Object(fields) => {
            fields.sort_by(|a, b| a.0.cmp(&b.0));
            for (_, v) in fields {
                sort_keys(v);
            }
        }
        Json::Array(items) => items.iter_mut().for_each(sort_keys),
        _ => {}
    }
}

/// Escreve a árvore; números saem com o texto original.
fn write_json(
    out: &mut String,
    json: &Json,
    indent: Option<&str>,
    depth: usize,
) -> Result<(), ToolError> {
    check_size(out)?;
    let newline = |out: &mut String, d: usize| {
        if let Some(unit) = indent {
            out.push('\n');
            for _ in 0..d {
                out.push_str(unit);
            }
        }
    };
    match json {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Number(n) => out.push_str(n),
        Json::String(s) => out.push_str(&transform::json_string(s)),
        Json::Array(items) if items.is_empty() => out.push_str("[]"),
        Json::Object(fields) if fields.is_empty() => out.push_str("{}"),
        Json::Array(items) => {
            out.push('[');
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                newline(out, depth + 1);
                write_json(out, v, indent, depth + 1)?;
            }
            newline(out, depth);
            out.push(']');
        }
        Json::Object(fields) => {
            out.push('{');
            for (i, (k, v)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                newline(out, depth + 1);
                out.push_str(&transform::json_string(k));
                out.push_str(if indent.is_some() { ": " } else { ":" });
                write_json(out, v, indent, depth + 1)?;
            }
            newline(out, depth);
            out.push('}');
        }
    }
    Ok(())
}

fn json_report(input: &str) -> Result<Vec<InfoRow>, ToolError> {
    let json = transform::json_parse(input).map_err(from_transform)?;
    let (mut keys, mut items, mut depth) = (0usize, 0usize, 0usize);
    let mut stack = vec![(&json, 1usize)];
    while let Some((node, d)) = stack.pop() {
        match node {
            Json::Object(fields) => {
                depth = depth.max(d);
                keys += fields.len();
                stack.extend(fields.iter().map(|(_, v)| (v, d + 1)));
            }
            Json::Array(list) => {
                depth = depth.max(d);
                items += list.len();
                stack.extend(list.iter().map(|v| (v, d + 1)));
            }
            _ => {}
        }
    }
    let root = match json {
        Json::Object(_) => "objeto",
        Json::Array(_) => "lista",
        Json::String(_) => "texto",
        Json::Number(_) => "número",
        Json::Bool(_) => "booleano",
        Json::Null => "nulo",
    };
    Ok(vec![
        row("Resultado", "JSON válido"),
        row("Raiz", root),
        row("Chaves", keys.to_string()),
        row("Itens de lista", items.to_string()),
        row("Profundidade", depth.to_string()),
        row("Bytes", input.len().to_string()),
    ])
}

/// O texto como string JSON, com as aspas.
fn escape_json(s: &str, ascii: bool) -> String {
    let quoted = transform::json_string(s);
    if !ascii {
        return quoted;
    }
    let mut out = String::with_capacity(quoted.len() * 2);
    for c in quoted.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for u in c.encode_utf16(&mut units) {
                let _ = write!(out, "\\u{u:04x}");
            }
        }
    }
    out
}

/// Aceita a string com ou sem as aspas em volta.
fn unescape_json(input: &str) -> Result<String, ToolError> {
    let t = input.trim();
    let quoted = t.len() >= 2 && t.starts_with('"') && t.ends_with('"');
    let (src, shift) = if quoted {
        (t.to_owned(), 0)
    } else {
        (format!("\"{t}\""), 1)
    };
    serde_json::from_str::<String>(&src).map_err(|e| {
        invalid(format!(
            "String JSON inválida na linha {}, coluna {}.",
            e.line(),
            e.column().saturating_sub(shift).max(1)
        ))
    })
}

// ---------------------------------------------------------------------------------------------
// dev.yaml_json
// ---------------------------------------------------------------------------------------------

static YAML_JSON: ToolSpec = ToolSpec {
    id: "dev.yaml_json",
    category: Category::Dev,
    also_in: &[],
    name: "YAML ⇄ JSON",
    icon: "Y⇄J",
    description: "Converte YAML 1.2 em JSON e de volta, com âncoras expandidas e erro com linha e coluna.",
    keywords: &[
        "yaml",
        "yml",
        "json",
        "converter",
        "kubernetes",
        "docker compose",
    ],
    shape: ToolShape::Transform,
    options: &[
        choice(
            "mode",
            "Direção",
            &[("to_json", "YAML → JSON"), ("to_yaml", "JSON → YAML")],
            "to_json",
        ),
        choice("indent", "Indentação do JSON", INDENTS, "2"),
    ],
    variants: &[
        variant("to_json", "YAML → JSON", "Y→J", &[("mode", "to_json")]),
        variant("to_yaml", "JSON → YAML", "J→Y", &[("mode", "to_yaml")]),
    ],
    run: run_yaml_json,
};

fn run_yaml_json(
    _: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    if YAML_JSON.text(values, "mode") == "to_yaml" {
        return transform::json_to_yaml(input)
            .map(ToolOutput::Text)
            .map_err(from_transform);
    }
    let json = transform::yaml_to_json(input).map_err(from_transform)?;
    let indent = indent_unit(YAML_JSON.text(values, "indent"));
    if indent == "  " {
        return Ok(ToolOutput::Text(json));
    }
    transform::json_reformat_indent(&json, Some(indent))
        .map(ToolOutput::Text)
        .map_err(from_transform)
}

// ---------------------------------------------------------------------------------------------
// dev.xml
// ---------------------------------------------------------------------------------------------

static XML: ToolSpec = ToolSpec {
    id: "dev.xml",
    category: Category::Dev,
    also_in: &[],
    name: "Formatar XML",
    icon: "</>",
    description: "Indenta, minifica ou valida XML sem tocar em conteúdo misto, CDATA e xml:space.",
    keywords: &[
        "xml",
        "formatar",
        "indentar",
        "minificar",
        "validar",
        "svg",
        "pom",
        "rss",
    ],
    shape: ToolShape::Transform,
    options: &[
        choice(
            "mode",
            "Ação",
            &[
                ("format", "Formatar"),
                ("minify", "Minificar"),
                ("validate", "Validar"),
            ],
            "format",
        ),
        choice("indent", "Indentação", INDENTS, "2"),
    ],
    variants: &[
        variant("format", "Formatar XML", "</>", &[("mode", "format")]),
        variant("minify", "Minificar XML", "<·>", &[("mode", "minify")]),
        variant("validate", "Validar XML", "<✓>", &[("mode", "validate")]),
    ],
    run: run_xml,
};

/// Nó do XML lido, com os intervalos de bytes da entrada (o texto sai como veio).
enum XmlNode {
    Element {
        /// Do `<` da abertura ao `>` do fechamento (ou da tag vazia).
        span: (usize, usize),
        /// A tag de abertura (ou a vazia `<e/>`).
        open: (usize, usize),
        /// A tag de fechamento; `None` em `<e/>`.
        close: Option<(usize, usize)>,
        children: Vec<XmlNode>,
        /// `xml:space="preserve"`: o conteúdo não é reindentado.
        preserve: bool,
    },
    /// Texto e referências (`&amp;`).
    Text((usize, usize)),
    Comment((usize, usize)),
    /// CDATA, instruções de processamento, declaração e DOCTYPE.
    Other((usize, usize)),
}

struct XmlDoc {
    nodes: Vec<XmlNode>,
    elements: usize,
    depth: usize,
}

fn xml_error(src: &str, pos: usize, what: &str) -> ToolError {
    invalid(format!("XML inválido na {}: {what}.", at(src, pos)))
}

/// Lê e valida: tags fechadas na ordem, atributos sem repetição, um elemento raiz e nenhum
/// texto fora dele.
fn parse_xml(src: &str) -> Result<XmlDoc, ToolError> {
    use quick_xml::errors::{Error, IllFormedError};
    use quick_xml::events::Event;

    let mut reader = quick_xml::Reader::from_str(src);
    // A ordem das tags é conferida aqui, para dizer onde a tag foi aberta.
    reader.config_mut().check_end_names = false;
    reader.config_mut().check_comments = true;

    // Pilha de elementos abertos: (início da abertura, fim da abertura, nome, filhos, preserve).
    type Open<'a> = (usize, usize, &'a [u8], Vec<XmlNode>, bool);
    let mut stack: Vec<Open<'_>> = Vec::new();
    let mut top: Vec<XmlNode> = Vec::new();
    let (mut elements, mut depth, mut roots) = (0usize, 0usize, 0usize);
    let pos = |p: u64| usize::try_from(p).unwrap_or(usize::MAX);

    loop {
        let start = pos(reader.buffer_position());
        let event = reader.read_event().map_err(|e| {
            let at_pos = pos(reader.error_position());
            let what = match &e {
                Error::IllFormed(IllFormedError::UnmatchedEndTag(_)) => {
                    "fechamento sem a tag de abertura"
                }
                Error::IllFormed(IllFormedError::DoubleHyphenInComment) => {
                    "comentário com `--` no meio"
                }
                Error::Syntax(_) => "sintaxe (tag, comentário ou CDATA sem fim)",
                _ => "estrutura",
            };
            xml_error(src, at_pos, what)
        })?;
        let end = pos(reader.buffer_position());
        let span = (start, end);
        let node = match event {
            Event::Eof => break,
            Event::Start(e) | Event::Empty(e) if stack.is_empty() && roots > 0 => {
                let _ = e;
                return Err(xml_error(src, start, "mais de um elemento raiz"));
            }
            Event::Start(e) => {
                let preserve = check_attrs(src, start, &e)?;
                let name_len = e.name().as_ref().len();
                let name = src
                    .as_bytes()
                    .get(start + 1..start + 1 + name_len)
                    .unwrap_or(&[]);
                if stack.len() >= MAX_MARKUP_DEPTH {
                    return Err(xml_error(
                        src,
                        start,
                        &format!("mais de {MAX_MARKUP_DEPTH} níveis de elementos"),
                    ));
                }
                stack.push((start, end, name, Vec::new(), preserve));
                depth = depth.max(stack.len());
                elements += 1;
                continue;
            }
            Event::Empty(e) => {
                check_attrs(src, start, &e)?;
                elements += 1;
                depth = depth.max(stack.len() + 1);
                if stack.is_empty() {
                    roots += 1;
                }
                XmlNode::Element {
                    span,
                    open: span,
                    close: None,
                    children: Vec::new(),
                    preserve: false,
                }
            }
            Event::End(e) => {
                let Some((open_start, open_end, name, children, preserve)) = stack.pop() else {
                    return Err(xml_error(src, start, "fechamento sem a tag de abertura"));
                };
                if e.name().as_ref() != name {
                    let (l, c) = transform::line_col(src, open_start);
                    return Err(xml_error(
                        src,
                        start,
                        &format!(
                            "o fechamento não corresponde à tag aberta na linha {l}, coluna {c}"
                        ),
                    ));
                }
                if stack.is_empty() {
                    roots += 1;
                }
                XmlNode::Element {
                    span: (open_start, end),
                    open: (open_start, open_end),
                    close: Some(span),
                    children,
                    preserve,
                }
            }
            Event::Text(_) | Event::GeneralRef(_) => {
                let blank = src[start..end].trim().is_empty();
                if stack.is_empty() && !blank {
                    return Err(xml_error(src, start, "texto fora do elemento raiz"));
                }
                XmlNode::Text(span)
            }
            Event::Comment(_) => XmlNode::Comment(span),
            Event::CData(_) if stack.is_empty() => {
                return Err(xml_error(src, start, "CDATA fora do elemento raiz"));
            }
            Event::CData(_) | Event::Decl(_) | Event::PI(_) | Event::DocType(_) => {
                XmlNode::Other(span)
            }
        };
        match stack.last_mut() {
            Some(open) => open.3.push(node),
            None => top.push(node),
        }
    }
    if let Some((open_start, ..)) = stack.last() {
        return Err(xml_error(src, *open_start, "tag aberta e nunca fechada"));
    }
    if roots == 0 {
        return Err(invalid("XML sem elemento raiz."));
    }
    Ok(XmlDoc {
        nodes: top,
        elements,
        depth,
    })
}

/// Confere os atributos (aspas, repetição) e diz se a tag tem `xml:space="preserve"`.
fn check_attrs(
    src: &str,
    tag_start: usize,
    e: &quick_xml::events::BytesStart<'_>,
) -> Result<bool, ToolError> {
    let mut preserve = false;
    for attr in e.attributes() {
        let attr = attr.map_err(|err| {
            // A posição do erro conta a partir do primeiro byte depois do `<`.
            let offset = match err {
                quick_xml::events::attributes::AttrError::Duplicated(p, _)
                | quick_xml::events::attributes::AttrError::ExpectedEq(p)
                | quick_xml::events::attributes::AttrError::ExpectedValue(p)
                | quick_xml::events::attributes::AttrError::UnquotedValue(p)
                | quick_xml::events::attributes::AttrError::ExpectedQuote(p, _) => p,
            };
            xml_error(
                src,
                tag_start + 1 + offset,
                "atributo repetido ou sem aspas",
            )
        })?;
        if attr.key.as_ref() == b"xml:space" && attr.value.as_ref() == b"preserve" {
            preserve = true;
        }
    }
    Ok(preserve)
}

fn is_blank_text(src: &str, node: &XmlNode) -> bool {
    matches!(node, XmlNode::Text((a, b)) if src[*a..*b].trim().is_empty())
}

fn run_xml(_: &ToolCtx<'_>, input: &str, values: &OptionValues) -> Result<ToolOutput, ToolError> {
    let doc = parse_xml(input)?;
    let mode = XML.text(values, "mode");
    if mode == "validate" {
        return Ok(ToolOutput::Info(vec![
            row("Resultado", "XML bem-formado"),
            row("Elementos", doc.elements.to_string()),
            row("Profundidade", doc.depth.to_string()),
            row("Bytes", input.len().to_string()),
        ]));
    }
    let minify = mode == "minify";
    let eol = eol_of(input);
    let unit = indent_unit(XML.text(values, "indent"));
    let mut out = String::with_capacity(input.len() + input.len() / 4);
    let mut first = true;
    for node in &doc.nodes {
        if is_blank_text(input, node) || (minify && matches!(node, XmlNode::Comment(_))) {
            continue;
        }
        if !first && !minify {
            out.push_str(eol);
        }
        first = false;
        write_xml(input, node, 0, unit, eol, minify, &mut out)?;
    }
    if input.ends_with('\n') {
        out.push_str(eol);
    }
    Ok(ToolOutput::Text(out))
}

fn write_xml(
    src: &str,
    node: &XmlNode,
    depth: usize,
    unit: &str,
    eol: &str,
    minify: bool,
    out: &mut String,
) -> Result<(), ToolError> {
    check_size(out)?;
    let slice = |(a, b): (usize, usize)| &src[a..b];
    match node {
        XmlNode::Text(s) | XmlNode::Comment(s) | XmlNode::Other(s) => out.push_str(slice(*s)),
        XmlNode::Element {
            span,
            open,
            close,
            children,
            preserve,
        } => {
            let mixed = children
                .iter()
                .any(|c| matches!(c, XmlNode::Text(_)) && !is_blank_text(src, c));
            let Some(close) = close else {
                out.push_str(slice(*open));
                return Ok(());
            };
            // Conteúdo misto e xml:space="preserve" saem exatamente como vieram.
            if *preserve || mixed {
                out.push_str(slice(*span));
                return Ok(());
            }
            out.push_str(slice(*open));
            let kids: Vec<&XmlNode> = children
                .iter()
                .filter(|c| !is_blank_text(src, c) && !(minify && matches!(c, XmlNode::Comment(_))))
                .collect();
            for kid in &kids {
                if !minify {
                    out.push_str(eol);
                    for _ in 0..=depth {
                        out.push_str(unit);
                    }
                }
                write_xml(src, kid, depth + 1, unit, eol, minify, out)?;
            }
            if !kids.is_empty() && !minify {
                out.push_str(eol);
                for _ in 0..depth {
                    out.push_str(unit);
                }
            }
            out.push_str(slice(*close));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// dev.sql
// ---------------------------------------------------------------------------------------------

static SQL: ToolSpec = ToolSpec {
    id: "dev.sql",
    category: Category::Dev,
    also_in: &[],
    name: "Formatar SQL",
    icon: "SQL",
    description: "Quebra as cláusulas e indenta, ou minifica sem tocar em strings e identificadores.",
    keywords: &[
        "sql",
        "query",
        "consulta",
        "formatar",
        "minificar",
        "select",
        "postgres",
    ],
    shape: ToolShape::Transform,
    options: &[
        choice(
            "mode",
            "Ação",
            &[("format", "Formatar"), ("minify", "Minificar")],
            "format",
        ),
        choice(
            "keywords",
            "Palavras-chave",
            &[
                ("upper", "MAIÚSCULAS"),
                ("lower", "minúsculas"),
                ("preserve", "Como estão"),
            ],
            "upper",
        ),
        OptionSpec {
            key: "indent",
            label: "Indentação (espaços)",
            group: None,
            kind: OptionKind::Number {
                min: 1,
                max: 8,
                default: 2,
            },
        },
        choice(
            "dialect",
            "Dialeto",
            &[
                ("generic", "SQL padrão"),
                ("postgresql", "PostgreSQL"),
                ("sqlserver", "SQL Server"),
            ],
            "generic",
        ),
    ],
    variants: &[
        variant("format", "Formatar SQL", "SQL", &[("mode", "format")]),
        variant("minify", "Minificar SQL", "SQ·", &[("mode", "minify")]),
    ],
    run: run_sql,
};

fn run_sql(_: &ToolCtx<'_>, input: &str, values: &OptionValues) -> Result<ToolOutput, ToolError> {
    if SQL.text(values, "mode") == "minify" {
        return Ok(ToolOutput::Text(sql_minify(input)));
    }
    let indent = u8::try_from(SQL.number(values, "indent").clamp(1, 8)).unwrap_or(2);
    let options = sqlformat::FormatOptions {
        indent: sqlformat::Indent::Spaces(indent),
        uppercase: match SQL.text(values, "keywords") {
            "lower" => Some(false),
            "preserve" => None,
            _ => Some(true),
        },
        dialect: match SQL.text(values, "dialect") {
            "postgresql" => sqlformat::Dialect::PostgreSql,
            "sqlserver" => sqlformat::Dialect::SQLServer,
            _ => sqlformat::Dialect::Generic,
        },
        ..sqlformat::FormatOptions::default()
    };
    let out = sqlformat::format(input, &sqlformat::QueryParams::None, &options);
    let eol = eol_of(input);
    Ok(ToolOutput::Text(if eol == "\n" {
        out
    } else {
        out.replace('\n', eol)
    }))
}

/// Junta o SQL numa linha: tira comentários (menos os `/*! … */` do MySQL), troca sequências
/// de espaço por um só e tira o espaço em volta de `, ( ) ; =`. Strings, identificadores entre
/// aspas ou crases e blocos `$tag$ … $tag$` saem intactos.
fn sql_minify(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut pending_space = false;
    let mut i = 0;
    // Junta sem espaço quando um dos lados é pontuação (nunca forma `--` nem `/*`).
    let tight = |c: u8| matches!(c, b',' | b'(' | b')' | b';' | b'=');
    let push = |out: &mut String, piece: &str, pending: &mut bool| {
        if *pending {
            let prev = out.as_bytes().last().copied();
            let next = piece.as_bytes().first().copied();
            if prev.is_some_and(|p| !tight(p)) && next.is_some_and(|n| !tight(n)) {
                out.push(' ');
            }
            *pending = false;
        }
        out.push_str(piece);
    };
    while i < b.len() {
        let c = b[i];
        let rest = &src[i..];
        if c.is_ascii_whitespace() {
            pending_space = true;
            i += 1;
        } else if rest.starts_with("--") {
            i += rest.find('\n').unwrap_or(rest.len());
            pending_space = true;
        } else if rest.starts_with("/*!") {
            let end = rest.find("*/").map_or(rest.len(), |e| e + 2);
            push(&mut out, &rest[..end], &mut pending_space);
            i += end;
        } else if rest.starts_with("/*") {
            i += rest.find("*/").map_or(rest.len(), |e| e + 2);
            pending_space = true;
        } else if matches!(c, b'\'' | b'"' | b'`') {
            // Aspas dobradas (`''`) continuam dentro da string.
            let mut j = i + 1;
            loop {
                match b.get(j) {
                    None => break,
                    Some(&q) if q == c && b.get(j + 1) == Some(&c) => j += 2,
                    Some(&q) if q == c => {
                        j += 1;
                        break;
                    }
                    Some(_) => j += 1,
                }
            }
            push(&mut out, &src[i..j], &mut pending_space);
            i = j;
        } else if let Some(tag) = dollar_tag(rest) {
            let end = rest[tag.len()..]
                .find(tag)
                .map_or(rest.len(), |e| tag.len() + e + tag.len());
            push(&mut out, &rest[..end], &mut pending_space);
            i += end;
        } else {
            let len = rest.chars().next().map_or(1, char::len_utf8);
            push(&mut out, &rest[..len], &mut pending_space);
            i += len;
        }
    }
    out
}

/// `$$` ou `$nome$` do PostgreSQL no começo de `s`.
fn dollar_tag(s: &str) -> Option<&str> {
    let rest = s.strip_prefix('$')?;
    let end = rest.find('$')?;
    let name = &rest[..end];
    let valid = name
        .chars()
        .enumerate()
        .all(|(k, c)| c == '_' || c.is_alphabetic() || (k > 0 && c.is_ascii_digit()));
    valid.then(|| &s[..end + 2])
}

// ---------------------------------------------------------------------------------------------
// dev.html_css
// ---------------------------------------------------------------------------------------------

static HTML_CSS: ToolSpec = ToolSpec {
    id: "dev.html_css",
    category: Category::Dev,
    also_in: &[],
    name: "Formatar HTML e CSS",
    icon: "<#>",
    description: "Indenta ou minifica HTML e CSS sem mexer em <pre>, <script>, <style> e strings.",
    keywords: &[
        "html",
        "css",
        "formatar",
        "minificar",
        "beautify",
        "indentar",
        "estilo",
        "página",
    ],
    shape: ToolShape::Transform,
    options: &[
        choice(
            "mode",
            "Ação",
            &[
                ("html_format", "Formatar HTML"),
                ("html_minify", "Minificar HTML"),
                ("css_format", "Formatar CSS"),
                ("css_minify", "Minificar CSS"),
            ],
            "html_format",
        ),
        choice("indent", "Indentação", INDENTS, "2"),
    ],
    variants: &[
        variant(
            "html_format",
            "Formatar HTML",
            "<>",
            &[("mode", "html_format")],
        ),
        variant(
            "html_minify",
            "Minificar HTML",
            "<·>",
            &[("mode", "html_minify")],
        ),
        variant(
            "css_format",
            "Formatar CSS",
            "{;}",
            &[("mode", "css_format")],
        ),
        variant(
            "css_minify",
            "Minificar CSS",
            "{·}",
            &[("mode", "css_minify")],
        ),
    ],
    run: run_html_css,
};

fn run_html_css(
    _: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    let unit = indent_unit(HTML_CSS.text(values, "indent"));
    let eol = eol_of(input);
    let out = match HTML_CSS.text(values, "mode") {
        "html_minify" => html_minify(input)?,
        "css_format" => css_format(input, unit, eol),
        "css_minify" => css_minify(input),
        _ => html_format(input, unit, eol)?,
    };
    check_size(&out)?;
    Ok(ToolOutput::Text(out))
}

/// Elementos que não têm conteúdo nem fechamento.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
/// Elementos que ficam na linha do texto.
const INLINE: &[&str] = &[
    "a", "abbr", "b", "bdi", "bdo", "br", "button", "cite", "code", "data", "dfn", "em", "i",
    "img", "input", "kbd", "label", "mark", "q", "s", "samp", "select", "small", "span", "strong",
    "sub", "sup", "textarea", "time", "u", "var", "wbr",
];
/// Elementos cujo conteúdo sai exatamente como veio.
const RAW: &[&str] = &["pre", "script", "style", "textarea"];

enum HtmlNode<'a> {
    Element {
        name: String,
        /// A tag de abertura como veio.
        open: &'a str,
        /// O elemento inteiro como veio (usado em `pre`, `script`, `style` e `textarea`).
        raw: &'a str,
        close: Option<&'a str>,
        children: Vec<HtmlNode<'a>>,
    },
    Text(&'a str),
    /// Comentário ou `<!DOCTYPE …>`.
    Markup(&'a str),
}

impl HtmlNode<'_> {
    fn is_inline(&self) -> bool {
        match self {
            HtmlNode::Element { name, .. } => INLINE.contains(&name.as_str()),
            HtmlNode::Text(_) => true,
            HtmlNode::Markup(_) => false,
        }
    }
}

/// Fim da tag que começa em `s` (depois do `>`), respeitando aspas nos atributos.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (i, &b) in s.as_bytes().iter().enumerate().skip(1) {
        match (quote, b) {
            (Some(q), b) if b == q => quote = None,
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'>') => return Some(i + 1),
            _ => {}
        }
    }
    None
}

fn tag_name(tag: &str) -> String {
    tag.trim_start_matches(['<', '/'])
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == ':')
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Posição de `</nome` em `s`, sem diferença de caixa no nome (sem copiar o texto).
fn find_close(s: &str, name: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(k) = s[from..].find("</") {
        let at = from + k;
        let candidate = s.as_bytes().get(at + 2..at + 2 + name.len());
        if candidate.is_some_and(|c| c.eq_ignore_ascii_case(name.as_bytes())) {
            return Some(at);
        }
        from = at + 2;
    }
    None
}

/// Leitura tolerante: fechamento sem abertura é ignorado; abertura sem fechamento fecha junto
/// com o pai.
fn parse_html(src: &str) -> Result<Vec<HtmlNode<'_>>, ToolError> {
    struct Open<'a> {
        name: String,
        open: &'a str,
        start: usize,
        children: Vec<HtmlNode<'a>>,
    }
    fn close_into<'a>(
        stack: &mut Vec<Open<'a>>,
        top: &mut Vec<HtmlNode<'a>>,
        src: &'a str,
        end: usize,
        close: Option<&'a str>,
    ) {
        if let Some(o) = stack.pop() {
            let node = HtmlNode::Element {
                name: o.name,
                open: o.open,
                raw: &src[o.start..end],
                close,
                children: o.children,
            };
            match stack.last_mut() {
                Some(parent) => parent.children.push(node),
                None => top.push(node),
            }
        }
    }
    fn push<'a>(stack: &mut [Open<'a>], top: &mut Vec<HtmlNode<'a>>, node: HtmlNode<'a>) {
        match stack.last_mut() {
            Some(parent) => parent.children.push(node),
            None => top.push(node),
        }
    }
    let mut stack: Vec<Open<'_>> = Vec::new();
    let mut top: Vec<HtmlNode<'_>> = Vec::new();
    let mut i = 0;
    while i < src.len() {
        let rest = &src[i..];
        let Some(lt) = rest.find('<') else {
            push(&mut stack, &mut top, HtmlNode::Text(rest));
            break;
        };
        if lt > 0 {
            push(&mut stack, &mut top, HtmlNode::Text(&rest[..lt]));
            i += lt;
            continue;
        }
        if rest.starts_with("<!--") {
            let end = rest.find("-->").map_or(rest.len(), |e| e + 3);
            push(&mut stack, &mut top, HtmlNode::Markup(&rest[..end]));
            i += end;
            continue;
        }
        let next = rest.as_bytes().get(1).copied().unwrap_or(b' ');
        let is_tag = next.is_ascii_alphabetic() || next == b'/' || next == b'!' || next == b'?';
        let Some(end) = tag_end(rest).filter(|_| is_tag) else {
            // `<` solto (ex.: `a < b`) é texto.
            push(&mut stack, &mut top, HtmlNode::Text(&rest[..1]));
            i += 1;
            continue;
        };
        let tag = &rest[..end];
        if next == b'!' || next == b'?' {
            push(&mut stack, &mut top, HtmlNode::Markup(tag));
            i += end;
            continue;
        }
        let name = tag_name(tag);
        if next == b'/' {
            if let Some(depth) = stack.iter().rposition(|o| o.name == name) {
                while stack.len() > depth + 1 {
                    close_into(&mut stack, &mut top, src, i, None);
                }
                close_into(&mut stack, &mut top, src, i + end, Some(tag));
            }
            i += end;
            continue;
        }
        let start = i;
        i += end;
        if VOID.contains(&name.as_str()) || tag.ends_with("/>") {
            push(
                &mut stack,
                &mut top,
                HtmlNode::Element {
                    name,
                    open: tag,
                    raw: tag,
                    close: None,
                    children: Vec::new(),
                },
            );
            continue;
        }
        if RAW.contains(&name.as_str()) {
            // O conteúdo vai até `</nome`, sem olhar tags dentro.
            let after = &src[i..];
            let close_at = find_close(after, &name);
            let (content_end, close) = match close_at {
                Some(c) => {
                    let close_len = tag_end(&after[c..]).unwrap_or(after.len() - c);
                    (i + c, Some(&after[c..c + close_len]))
                }
                None => (src.len(), None),
            };
            let end_all = content_end + close.map_or(0, str::len);
            push(
                &mut stack,
                &mut top,
                HtmlNode::Element {
                    name,
                    open: tag,
                    raw: &src[start..end_all],
                    close,
                    children: Vec::new(),
                },
            );
            i = end_all;
            continue;
        }
        if stack.len() >= MAX_MARKUP_DEPTH {
            return Err(invalid(format!(
                "HTML com mais de {MAX_MARKUP_DEPTH} níveis de elementos na {}.",
                at(src, start)
            )));
        }
        stack.push(Open {
            name,
            open: tag,
            start,
            children: Vec::new(),
        });
    }
    while !stack.is_empty() {
        close_into(&mut stack, &mut top, src, src.len(), None);
    }
    Ok(top)
}

/// Espaços em sequência viram um só.
fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            space = true;
        } else {
            if space {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    if space {
        out.push(' ');
    }
    out
}

/// Um trecho de conteúdo inline numa linha só.
fn html_inline(nodes: &[HtmlNode<'_>], out: &mut String) {
    for node in nodes {
        match node {
            HtmlNode::Text(t) => out.push_str(&collapse_ws(t)),
            HtmlNode::Markup(m) => out.push_str(m),
            HtmlNode::Element {
                name,
                open,
                raw,
                close,
                children,
            } => {
                if RAW.contains(&name.as_str()) {
                    out.push_str(raw);
                    continue;
                }
                out.push_str(open);
                html_inline(children, out);
                if let Some(c) = close {
                    out.push_str(c);
                }
            }
        }
    }
}

/// Junta os espaços repetidos que o inline deixa (`a  <b>`), tirando os das pontas.
fn tidy_line(s: &str) -> String {
    s.trim().to_owned()
}

fn html_format(src: &str, unit: &str, eol: &str) -> Result<String, ToolError> {
    let nodes = parse_html(src)?;
    let mut lines: Vec<(usize, String)> = Vec::new();
    format_block(&nodes, 0, &mut lines);
    let mut out = String::with_capacity(src.len() + src.len() / 4);
    for (i, (depth, text)) in lines.iter().enumerate() {
        if i > 0 {
            out.push_str(eol);
        }
        for _ in 0..*depth {
            out.push_str(unit);
        }
        out.push_str(text);
    }
    Ok(out)
}

fn all_inline(nodes: &[HtmlNode<'_>]) -> bool {
    nodes.iter().all(|n| match n {
        HtmlNode::Element { name, children, .. } => {
            INLINE.contains(&name.as_str()) && all_inline(children)
        }
        HtmlNode::Text(_) => true,
        HtmlNode::Markup(_) => false,
    })
}

/// Linhas `(profundidade, texto)` de uma lista de irmãos: os inline seguidos viram uma
/// linha; cada bloco, as suas.
fn format_block(nodes: &[HtmlNode<'_>], depth: usize, lines: &mut Vec<(usize, String)>) {
    let mut run: Vec<&HtmlNode<'_>> = Vec::new();
    let flush = |run: &mut Vec<&HtmlNode<'_>>, lines: &mut Vec<(usize, String)>| {
        let mut text = String::new();
        for n in run.drain(..) {
            html_inline(std::slice::from_ref(n), &mut text);
        }
        let text = tidy_line(&text);
        if !text.is_empty() {
            lines.push((depth, text));
        }
    };
    for node in nodes {
        if node.is_inline() {
            run.push(node);
            continue;
        }
        flush(&mut run, lines);
        match node {
            HtmlNode::Markup(m) => lines.push((depth, (*m).to_owned())),
            HtmlNode::Element {
                name,
                open,
                raw,
                close,
                children,
            } => {
                if RAW.contains(&name.as_str()) || (close.is_none() && children.is_empty()) {
                    lines.push((depth, (*raw).to_owned()));
                } else if all_inline(children) {
                    let mut text = (*open).to_owned();
                    let mut inner = String::new();
                    html_inline(children, &mut inner);
                    text.push_str(inner.trim());
                    text.push_str(close.unwrap_or(""));
                    lines.push((depth, text));
                } else {
                    lines.push((depth, (*open).to_owned()));
                    format_block(children, depth + 1, lines);
                    if let Some(c) = close {
                        lines.push((depth, (*c).to_owned()));
                    }
                }
            }
            HtmlNode::Text(_) => {}
        }
    }
    flush(&mut run, lines);
}

fn html_minify(src: &str) -> Result<String, ToolError> {
    let nodes = parse_html(src)?;
    let mut out = String::with_capacity(src.len());
    minify_nodes(&nodes, &mut out);
    Ok(out)
}

/// Sem comentários (menos os condicionais `<!--[if`), espaços colapsados e cortados nas
/// bordas dos blocos.
fn minify_nodes(nodes: &[HtmlNode<'_>], out: &mut String) {
    for (k, node) in nodes.iter().enumerate() {
        match node {
            HtmlNode::Markup(m) if m.starts_with("<!--") && !m.starts_with("<!--[if") => {}
            HtmlNode::Markup(m) => out.push_str(m),
            HtmlNode::Text(t) => {
                let mut text = collapse_ws(t);
                let block_before = k == 0 || !nodes[k - 1].is_inline();
                let block_after = nodes.get(k + 1).is_none_or(|n| !n.is_inline());
                if block_before {
                    text = text.trim_start().to_owned();
                }
                if block_after {
                    text = text.trim_end().to_owned();
                }
                out.push_str(&text);
            }
            HtmlNode::Element {
                name,
                open,
                raw,
                close,
                children,
            } => {
                if RAW.contains(&name.as_str()) {
                    out.push_str(raw);
                    continue;
                }
                out.push_str(open);
                minify_nodes(children, out);
                if let Some(c) = close {
                    out.push_str(c);
                }
            }
        }
    }
}

/// Pedaço do CSS: texto até `{`, `;` ou `}` (fora de strings, comentários e parênteses), ou
/// um comentário.
enum CssPiece<'a> {
    Open(String),
    Decl(String),
    Close,
    Comment(&'a str),
}

fn css_pieces(src: &str) -> Vec<CssPiece<'_>> {
    let b = src.as_bytes();
    let mut pieces = Vec::new();
    let mut buf = String::new();
    let mut parens = 0usize;
    let mut i = 0;
    let take = |buf: &mut String| {
        let t = css_collapse(buf).trim().to_owned();
        buf.clear();
        t
    };
    while i < b.len() {
        let rest = &src[i..];
        let c = b[i];
        if rest.starts_with("/*") {
            let end = rest.find("*/").map_or(rest.len(), |e| e + 2);
            pieces.push(CssPiece::Comment(&rest[..end]));
            i += end;
            continue;
        }
        if c == b'"' || c == b'\'' {
            let mut j = i + 1;
            while j < b.len() && b[j] != c {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            let j = (j + 1).min(b.len());
            // Strings não passam pelo colapso de espaços: marcadas com um caractere privado.
            buf.push('\u{E000}');
            buf.push_str(&src[i..j]);
            buf.push('\u{E001}');
            i = j;
            continue;
        }
        match c {
            b'(' => parens += 1,
            b')' => parens = parens.saturating_sub(1),
            b'{' if parens == 0 => {
                pieces.push(CssPiece::Open(take(&mut buf)));
                i += 1;
                continue;
            }
            b';' if parens == 0 => {
                let t = take(&mut buf);
                if !t.is_empty() {
                    pieces.push(CssPiece::Decl(t));
                }
                i += 1;
                continue;
            }
            b'}' if parens == 0 => {
                let t = take(&mut buf);
                if !t.is_empty() {
                    pieces.push(CssPiece::Decl(t));
                }
                pieces.push(CssPiece::Close);
                i += 1;
                continue;
            }
            _ => {}
        }
        let len = rest.chars().next().map_or(1, char::len_utf8);
        buf.push_str(&rest[..len]);
        i += len;
    }
    let t = take(&mut buf);
    if !t.is_empty() {
        pieces.push(CssPiece::Decl(t));
    }
    pieces
}

/// Como [`collapse_ws`], sem tocar no que está entre as marcas de string.
fn css_collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('\u{E000}') {
        out.push_str(&collapse_ws(&rest[..open]));
        let after = &rest[open..];
        let close = after
            .find('\u{E001}')
            .map_or(after.len(), |c| c + '\u{E001}'.len_utf8());
        out.push_str(&after[..close]);
        rest = &after[close..];
    }
    out.push_str(&collapse_ws(rest));
    out
}

/// Tira as marcas de string, devolvendo o texto original delas.
fn css_unmark(s: &str) -> String {
    s.replace(['\u{E000}', '\u{E001}'], "")
}

/// `prop:valor` → `prop: valor` (só a primeira `:` fora de string).
fn css_decl(s: &str, minify: bool) -> String {
    let sep = if minify { ":" } else { ": " };
    let first_string = s.find('\u{E000}').unwrap_or(s.len());
    match s[..first_string].find(':') {
        Some(k) if !s.starts_with('@') => {
            format!("{}{sep}{}", s[..k].trim(), css_unmark(s[k + 1..].trim()))
        }
        _ => css_unmark(s),
    }
}

/// Sem espaço em volta de `,` e `>` num seletor (fora de strings).
fn css_selector_min(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_string = false;
    let chars: Vec<char> = s.chars().collect();
    for (k, &c) in chars.iter().enumerate() {
        match c {
            '\u{E000}' => in_string = true,
            '\u{E001}' => in_string = false,
            ' ' if !in_string => {
                let prev = out.chars().last();
                let next = chars.get(k + 1).copied();
                if matches!(prev, Some(',' | '>')) || matches!(next, Some(',' | '>')) {
                    continue;
                }
            }
            _ => {}
        }
        out.push(c);
    }
    css_unmark(&out)
}

fn css_format(src: &str, unit: &str, eol: &str) -> String {
    let mut out = String::with_capacity(src.len() * 2);
    let mut depth = 0usize;
    let pad = |out: &mut String, d: usize| {
        for _ in 0..d {
            out.push_str(unit);
        }
    };
    for piece in css_pieces(src) {
        match piece {
            CssPiece::Comment(c) => {
                pad(&mut out, depth);
                out.push_str(c);
                out.push_str(eol);
            }
            CssPiece::Open(sel) => {
                pad(&mut out, depth);
                out.push_str(&css_unmark(&sel));
                out.push_str(" {");
                out.push_str(eol);
                depth += 1;
            }
            CssPiece::Decl(d) => {
                pad(&mut out, depth);
                out.push_str(&css_decl(&d, false));
                out.push(';');
                out.push_str(eol);
            }
            CssPiece::Close => {
                depth = depth.saturating_sub(1);
                pad(&mut out, depth);
                out.push('}');
                out.push_str(eol);
                if depth == 0 {
                    out.push_str(eol);
                }
            }
        }
    }
    // Uma quebra no fim, não duas.
    while out.ends_with(&format!("{eol}{eol}")) {
        out.truncate(out.len() - eol.len());
    }
    out
}

fn css_minify(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let pieces = css_pieces(src);
    for (k, piece) in pieces.iter().enumerate() {
        match piece {
            CssPiece::Comment(c) if c.starts_with("/*!") => out.push_str(c),
            CssPiece::Comment(_) => {}
            CssPiece::Open(sel) => {
                out.push_str(&css_selector_min(sel));
                out.push('{');
            }
            CssPiece::Decl(d) => {
                out.push_str(&css_decl(d, true));
                // O `;` antes do `}` não faz falta.
                if !matches!(pieces.get(k + 1), Some(CssPiece::Close) | None) {
                    out.push(';');
                }
            }
            CssPiece::Close => out.push('}'),
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// dev.regex
// ---------------------------------------------------------------------------------------------

static REGEX: ToolSpec = ToolSpec {
    id: "dev.regex",
    category: Category::Dev,
    also_in: &[],
    name: "Testador de regex",
    icon: ".*",
    description: "Lista as ocorrências com posição e grupos, ou substitui com $1 e ${nome}.",
    keywords: &[
        "regex",
        "regexp",
        "expressão regular",
        "testar",
        "grupos",
        "match",
        "substituir",
    ],
    shape: ToolShape::Transform,
    options: &[
        line("pattern", "Expressão", "ex.: (?<ano>\\d{4})-(\\d{2})"),
        in_group(
            toggle("case_insensitive", "Ignorar maiúsculas (i)", false),
            "Flags",
        ),
        in_group(toggle("multiline", "^ e $ por linha (m)", false), "Flags"),
        in_group(
            toggle("dot_all", ". pega quebra de linha (s)", false),
            "Flags",
        ),
        in_group(
            toggle("extended", "Ignorar espaços e # comentários (x)", false),
            "Flags",
        ),
        in_group(toggle("replace", "Substituir", false), "Substituir"),
        in_group(
            line("replacement", "Trocar por", "$1, ${nome}"),
            "Substituir",
        ),
    ],
    variants: &[],
    run: run_regex,
};

/// Quantas ocorrências o relatório lista (a contagem vai até o fim).
const REGEX_LIST_MAX: usize = 100;
/// Teto do autômato: a regex nunca trava (o motor é linear), mas não pode crescer sem fim.
const REGEX_SIZE_LIMIT: usize = 16 * 1024 * 1024;

fn regex_flags(values: &OptionValues) -> (bool, bool, bool, bool) {
    (
        ToolSpec::bool(values, "case_insensitive"),
        ToolSpec::bool(values, "multiline"),
        ToolSpec::bool(values, "dot_all"),
        ToolSpec::bool(values, "extended"),
    )
}

fn build_regex(pattern: &str, values: &OptionValues) -> Result<Regex, ToolError> {
    let (i, m, s, x) = regex_flags(values);
    RegexBuilder::new(pattern)
        .case_insensitive(i)
        .multi_line(m)
        .dot_matches_new_line(s)
        .ignore_whitespace(x)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|e| regex_error(pattern, values, &e))
}

/// O erro diz a coluna; lookaround e retrovisor ganham explicação, porque o motor (linear,
/// sem travar) não os tem.
fn regex_error(pattern: &str, values: &OptionValues, error: &regex::Error) -> ToolError {
    if let regex::Error::CompiledTooBig(_) = error {
        return invalid("Expressão regular grande demais.");
    }
    let lookaround = ["(?=", "(?!", "(?<=", "(?<!"]
        .iter()
        .any(|l| pattern.contains(l));
    if lookaround {
        return invalid(
            "Este motor não tem lookaround ((?=, (?!, (?<=, (?<!); use grupos e a substituição.",
        );
    }
    let backref = pattern
        .as_bytes()
        .windows(2)
        .any(|w| w[0] == b'\\' && (b'1'..=b'9').contains(&w[1]));
    if backref {
        return invalid("Este motor não tem retrovisor (\\1); repita o trecho ou use grupos.");
    }
    let (i, m, s, x) = regex_flags(values);
    let parsed = regex_syntax::ParserBuilder::new()
        .case_insensitive(i)
        .multi_line(m)
        .dot_matches_new_line(s)
        .ignore_whitespace(x)
        .build()
        .parse(pattern);
    let column = match &parsed {
        Err(regex_syntax::Error::Parse(e)) => Some(e.span().start.column),
        Err(regex_syntax::Error::Translate(e)) => Some(e.span().start.column),
        _ => None,
    };
    invalid(match column {
        Some(c) => format!("Expressão regular inválida na coluna {c}."),
        None => "Expressão regular inválida.".to_string(),
    })
}

fn run_regex(_: &ToolCtx<'_>, input: &str, values: &OptionValues) -> Result<ToolOutput, ToolError> {
    let pattern = REGEX.text(values, "pattern");
    if pattern.is_empty() {
        return Ok(ToolOutput::Info(vec![row(
            "Expressão",
            "Digite a expressão regular nas opções.",
        )]));
    }
    let re = build_regex(pattern, values)?;
    if ToolSpec::bool(values, "replace") {
        let with = REGEX.text(values, "replacement");
        return super::text::replace_capped(&re, input, with, true).map(ToolOutput::Text);
    }
    let names: Vec<Option<&str>> = re.capture_names().collect();
    let mut rows = Vec::new();
    let mut count = 0usize;
    // Posições em caracteres, contadas de uma ocorrência para a próxima (sem voltar ao início).
    let (mut byte_at, mut char_at) = (0usize, 0usize);
    let mut to_chars = |pos: usize| {
        if pos >= byte_at {
            char_at += input[byte_at..pos].chars().count();
        } else {
            char_at -= input[pos..byte_at].chars().count();
        }
        byte_at = pos;
        char_at
    };
    for caps in re.captures_iter(input) {
        count += 1;
        if count > REGEX_LIST_MAX {
            continue;
        }
        let Some(m) = caps.get(0) else { continue };
        let start = to_chars(m.start()) + 1;
        let end = to_chars(m.end());
        rows.push(row(
            format!("{count} · caracteres {start}–{end}"),
            m.as_str(),
        ));
        for (k, group) in caps.iter().enumerate().skip(1) {
            let label = match names.get(k).copied().flatten() {
                Some(name) => format!("{count} · <{name}>"),
                None => format!("{count} · ${k}"),
            };
            rows.push(row(label, group.map_or("(não participou)", |g| g.as_str())));
        }
    }
    let mut report = vec![row("Ocorrências", count.to_string())];
    if count > REGEX_LIST_MAX {
        report.push(row(
            "Lista",
            format!("as primeiras {REGEX_LIST_MAX} de {count}"),
        ));
    }
    report.extend(rows);
    Ok(ToolOutput::Info(report))
}

// ---------------------------------------------------------------------------------------------
// dev.jwt
// ---------------------------------------------------------------------------------------------

static JWT: ToolSpec = ToolSpec {
    id: "dev.jwt",
    category: Category::Dev,
    also_in: &[],
    name: "Decodificar JWT",
    icon: "JWT",
    description: "Mostra cabeçalho, conteúdo e datas do token em horário local; verifica HMAC se der o segredo.",
    keywords: &[
        "jwt",
        "token",
        "bearer",
        "jose",
        "claims",
        "decodificar",
        "oauth",
    ],
    shape: ToolShape::Transform,
    options: &[line(
        "secret",
        "Segredo HMAC (opcional)",
        "para verificar HS256, HS384 ou HS512",
    )],
    variants: &[],
    run: run_jwt,
};

/// Claims registradas do RFC 7519, com o nome em português.
const CLAIMS: &[(&str, &str)] = &[
    ("iss", "Emissor (iss)"),
    ("sub", "Assunto (sub)"),
    ("aud", "Público (aud)"),
    ("exp", "Expira em (exp)"),
    ("nbf", "Válido a partir de (nbf)"),
    ("iat", "Emitido em (iat)"),
    ("jti", "Id do token (jti)"),
];

/// Data longe demais para mostrar (fora dos anos 1 a 9999).
const JWT_TIME_MAX: i64 = 253_402_300_799;

fn jwt_part(part: &str, what: &str) -> Result<(String, Json), ToolError> {
    let bytes = transform::base64_decode_bytes(part)
        .map_err(|_| invalid(format!("O {what} do JWT não é Base64URL válido.")))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| invalid(format!("O {what} do JWT não é texto (UTF-8).")))?;
    let json = transform::json_parse(&text)
        .map_err(|_| invalid(format!("O {what} do JWT não é JSON válido.")))?;
    if !matches!(json, Json::Object(_)) {
        return Err(invalid(format!("O {what} do JWT não é um objeto JSON.")));
    }
    let pretty = transform::json_reformat_indent(&text, Some("  ")).map_err(from_transform)?;
    Ok((pretty, json))
}

fn field<'j>(json: &'j Json, key: &str) -> Option<&'j Json> {
    match json {
        Json::Object(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn json_plain(j: &Json) -> String {
    match j {
        Json::String(s) => s.clone(),
        Json::Number(n) => n.clone(),
        Json::Bool(b) => b.to_string(),
        Json::Null => "null".into(),
        Json::Array(items) => items.iter().map(json_plain).collect::<Vec<_>>().join(", "),
        Json::Object(_) => "{…}".into(),
    }
}

/// "há 3 anos", "daqui a 2 dias".
fn relative(delta: i64) -> String {
    let abs = delta.unsigned_abs();
    let (n, one, many) = match abs {
        0..60 => return "agora".into(),
        60..3_600 => (abs / 60, "minuto", "minutos"),
        3_600..86_400 => (abs / 3_600, "hora", "horas"),
        86_400..2_592_000 => (abs / 86_400, "dia", "dias"),
        2_592_000..31_536_000 => (abs / 2_592_000, "mês", "meses"),
        _ => (abs / 31_536_000, "ano", "anos"),
    };
    let unit = if n == 1 { one } else { many };
    if delta < 0 {
        format!("há {n} {unit}")
    } else {
        format!("daqui a {n} {unit}")
    }
}

fn run_jwt(ctx: &ToolCtx<'_>, input: &str, values: &OptionValues) -> Result<ToolOutput, ToolError> {
    let mut token = input.trim();
    // `get` em vez de fatiar: o byte 7 pode cair no meio de um caractere multibyte.
    if let Some(rest) = token
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("bearer "))
        .and_then(|_| token.get(7..))
    {
        token = rest.trim_start();
    }
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err(invalid(format!(
            "Um JWT tem 3 partes separadas por ponto; este tem {}.",
            parts.len()
        )));
    }
    let (header_text, header) = jwt_part(parts[0], "cabeçalho")?;
    let (payload_text, payload) = jwt_part(parts[1], "conteúdo")?;
    let alg = field(&header, "alg").map(json_plain).unwrap_or_default();

    let secret = JWT.text(values, "secret");
    let signature = if secret.is_empty() {
        "Decodificado sem verificar: assinatura não verificada.".to_string()
    } else {
        jwt_verify(&alg, parts, secret.as_bytes())
    };
    let mut rows = vec![row("Assinatura", signature)];
    if !alg.is_empty() {
        rows.push(row("Algoritmo", alg.clone()));
    }
    if let Some(typ) = field(&header, "typ") {
        rows.push(row("Tipo", json_plain(typ)));
    }

    let now = (ctx.now_unix)();
    let mut status: Option<&str> = None;
    for (key, label) in CLAIMS {
        let Some(value) = field(&payload, key) else {
            continue;
        };
        let shown = match (key, value) {
            (&("exp" | "nbf" | "iat"), Json::Number(n)) => {
                match n.parse::<i64>().ok().filter(|t| t.abs() <= JWT_TIME_MAX) {
                    Some(t) => {
                        if *key == "exp" && t <= now {
                            status = Some("Expirado");
                        } else if *key == "nbf" && t > now && status.is_none() {
                            status = Some("Ainda não válido");
                        }
                        match transform::format_long(t, (ctx.utc_offset)(t)) {
                            Ok(date) => format!("{date} · {}", relative(t - now)),
                            Err(_) => n.clone(),
                        }
                    }
                    None => n.clone(),
                }
            }
            _ => json_plain(value),
        };
        rows.push(row(*label, shown));
    }
    if field(&payload, "exp").is_some() || field(&payload, "nbf").is_some() {
        rows.push(row("Situação", status.unwrap_or("Dentro da validade")));
    }
    rows.push(row("Cabeçalho", header_text));
    rows.push(row("Conteúdo", payload_text));
    Ok(ToolOutput::Info(rows))
}

/// Confere a assinatura HMAC em tempo constante. Outros algoritmos (RS, ES) precisam de chave
/// pública e não são verificados.
fn jwt_verify(alg: &str, parts: Vec<&str>, secret: &[u8]) -> String {
    use hmac::{Mac as _, SimpleHmac};
    let signing = format!("{}.{}", parts[0], parts[1]);
    let Ok(sig) = transform::base64_decode_bytes(parts[2]) else {
        return "Não confere: a assinatura não é Base64URL válido.".into();
    };
    macro_rules! verify {
        ($d:ty) => {
            match SimpleHmac::<$d>::new_from_slice(secret) {
                Ok(mut mac) => {
                    mac.update(signing.as_bytes());
                    mac.verify_slice(&sig).is_ok()
                }
                Err(_) => false,
            }
        };
    }
    let ok = match alg {
        "HS256" => verify!(sha2::Sha256),
        "HS384" => verify!(sha2::Sha384),
        "HS512" => verify!(sha2::Sha512),
        _ => {
            return format!(
                "Não verificada: o algoritmo {} não é HMAC (HS256, HS384, HS512).",
                if alg.is_empty() { "(nenhum)" } else { alg }
            );
        }
    };
    if ok {
        format!("Válida ({alg}, com o segredo dado).")
    } else {
        "Não confere com o segredo dado.".into()
    }
}

// =============================================================================================
// Parte 2 (Task 7): UUID, timestamp, senha, base numérica, URL, cron, JSON → TypeScript e
// .gitignore.

const fn number(
    key: &'static str,
    label: &'static str,
    min: i64,
    max: i64,
    default: i64,
) -> OptionSpec {
    OptionSpec {
        key,
        label,
        group: None,
        kind: OptionKind::Number { min, max, default },
    }
}

/// `a`, `a e b`, `a, b e c`.
fn join_pt(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} e {last}", init.join(", ")),
    }
}

/// Aplica `f` a cada linha (numerada a partir de 1), mantendo a quebra de linha e a quebra
/// final da entrada. O erro de uma linha vira "Linha N: …".
fn map_lines(
    input: &str,
    mut f: impl FnMut(&str) -> Result<String, String>,
) -> Result<String, ToolError> {
    let (lines, eol, trailing) = transform::split_lines(input);
    let mut out = String::with_capacity(input.len());
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push_str(eol);
        }
        let mapped = f(line).map_err(|e| invalid(format!("Linha {}: {e}", i + 1)))?;
        out.push_str(&mapped);
        check_size(&out)?;
    }
    if trailing && !lines.is_empty() {
        out.push_str(eol);
    }
    Ok(out)
}

/// Bytes aleatórios do [`ToolCtx`] em blocos, sem viés de módulo.
struct Rng {
    fill: fn(&mut [u8]) -> Result<(), ToolError>,
    buf: [u8; 64],
    pos: usize,
}

impl Rng {
    fn new(ctx: &ToolCtx<'_>) -> Rng {
        Rng {
            fill: ctx.random,
            buf: [0; 64],
            pos: 64,
        }
    }

    fn byte(&mut self) -> Result<u8, ToolError> {
        if self.pos == self.buf.len() {
            (self.fill)(&mut self.buf)?;
            self.pos = 0;
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        Ok(b)
    }

    /// Índice uniforme em `0..n` (`1 <= n <= 256`), por rejeição.
    fn below(&mut self, n: usize) -> Result<usize, ToolError> {
        let limit = 256 - 256 % n.clamp(1, 256);
        loop {
            let b = usize::from(self.byte()?);
            if b < limit {
                return Ok(b % n.clamp(1, 256));
            }
        }
    }
}

// --- dev.uuid ---------------------------------------------------------------------------------

static UUID: ToolSpec = ToolSpec {
    id: "dev.uuid",
    category: Category::Dev,
    also_in: &[],
    name: "UUID e Nano ID",
    icon: "ID",
    description: "Gera UUID v4 (aleatório), v7 (ordenado pelo tempo) ou Nano ID.",
    keywords: &[
        "uuid",
        "guid",
        "nanoid",
        "nano id",
        "identificador",
        "id",
        "v4",
        "v7",
    ],
    shape: ToolShape::Generate,
    options: &[
        choice(
            "kind",
            "Tipo",
            &[
                ("v4", "UUID v4 (aleatório)"),
                ("v7", "UUID v7 (ordenado pelo tempo)"),
                ("nanoid", "Nano ID"),
            ],
            "v4",
        ),
        number("count", "Quantidade", 1, 1000, 1),
        in_group(toggle("upper", "Maiúsculas", false), "UUID"),
        in_group(toggle("hyphens", "Hifens", true), "UUID"),
        in_group(toggle("braces", "Entre chaves { }", false), "UUID"),
        in_group(number("length", "Tamanho", 4, 64, 21), "Nano ID"),
    ],
    variants: &[
        variant("v4", "UUID v4", "U4", &[("kind", "v4")]),
        variant("v7", "UUID v7", "U7", &[("kind", "v7")]),
        variant("nanoid", "Nano ID", "NI", &[("kind", "nanoid")]),
    ],
    run: run_uuid,
};

/// Alfabeto URL-safe do Nano ID: 64 símbolos, então `byte & 63` não tem viés.
const NANOID_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-";

fn format_uuid(bytes: &[u8; 16], values: &OptionValues) -> String {
    let hyphens = ToolSpec::bool(values, "hyphens");
    let mut out = String::with_capacity(38);
    if ToolSpec::bool(values, "braces") {
        out.push('{');
    }
    for (i, b) in bytes.iter().enumerate() {
        if hyphens && matches!(i, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        let _ = write!(out, "{b:02x}");
    }
    if ToolSpec::bool(values, "braces") {
        out.push('}');
    }
    if ToolSpec::bool(values, "upper") {
        out.make_ascii_uppercase();
    }
    out
}

fn run_uuid(ctx: &ToolCtx<'_>, _: &str, values: &OptionValues) -> Result<ToolOutput, ToolError> {
    let count = UUID.number(values, "count") as usize;
    let mut rng = Rng::new(ctx);
    let mut ids = Vec::with_capacity(count);
    match UUID.text(values, "kind") {
        "nanoid" => {
            let len = UUID.number(values, "length") as usize;
            for _ in 0..count {
                let mut id = String::with_capacity(len);
                for _ in 0..len {
                    id.push(char::from(NANOID_ALPHABET[usize::from(rng.byte()? & 63)]));
                }
                ids.push(id);
            }
        }
        "v7" => {
            // RFC 9562, método 1: os 12 bits de `rand_a` são um contador que começa num valor
            // aleatório com o bit alto zerado e sobe a cada id, então os ids do mesmo
            // milissegundo saem crescentes. Se o contador estourar, o milissegundo avança.
            // O relógio do contexto tem resolução de segundos.
            let mut ms = u64::try_from((ctx.now_unix)())
                .unwrap_or(0)
                .saturating_mul(1000);
            let fresh_counter = |rng: &mut Rng| -> Result<u16, ToolError> {
                Ok(u16::from_be_bytes([rng.byte()?, rng.byte()?]) & 0x07ff)
            };
            let mut counter = fresh_counter(&mut rng)?;
            for _ in 0..count {
                let mut b = [0u8; 16];
                b[..6].copy_from_slice(&ms.to_be_bytes()[2..]);
                b[6] = 0x70 | (counter >> 8) as u8;
                b[7] = (counter & 0xff) as u8;
                for byte in &mut b[8..] {
                    *byte = rng.byte()?;
                }
                b[8] = (b[8] & 0x3f) | 0x80;
                ids.push(format_uuid(&b, values));
                counter += 1;
                if counter > 0x0fff {
                    ms += 1;
                    counter = fresh_counter(&mut rng)?;
                }
            }
        }
        _ => {
            for _ in 0..count {
                let mut b = [0u8; 16];
                for byte in &mut b {
                    *byte = rng.byte()?;
                }
                b[6] = (b[6] & 0x0f) | 0x40;
                b[8] = (b[8] & 0x3f) | 0x80;
                ids.push(format_uuid(&b, values));
            }
        }
    }
    Ok(ToolOutput::Text(ids.join("\n")))
}

// --- dev.timestamp ----------------------------------------------------------------------------

static TIMESTAMP: ToolSpec = ToolSpec {
    id: "dev.timestamp",
    category: Category::Dev,
    also_in: &[],
    name: "Timestamp ⇄ data",
    icon: "TS",
    description: "Converte timestamp Unix em data e data em timestamp, linha a linha. Vazio: agora.",
    keywords: &[
        "timestamp",
        "unix",
        "epoch",
        "data",
        "hora",
        "iso 8601",
        "ms",
        "agora",
    ],
    shape: ToolShape::Transform,
    options: &[
        choice(
            "direction",
            "Converter",
            &[
                ("to_date", "Timestamp → data"),
                ("to_unix", "Data → timestamp"),
            ],
            "to_date",
        ),
        choice(
            "unit",
            "Unidade",
            &[
                ("auto", "Automática (pelo nº de dígitos)"),
                ("s", "Segundos"),
                ("ms", "Milissegundos"),
                ("us", "Microssegundos"),
                ("ns", "Nanossegundos"),
            ],
            "auto",
        ),
        choice(
            "format",
            "Formato da data",
            &[
                ("iso", "ISO 8601, fuso local"),
                ("utc", "ISO 8601, UTC"),
                ("long", "Por extenso"),
            ],
            "iso",
        ),
    ],
    variants: &[
        variant(
            "to_date",
            "Timestamp → data",
            "T→D",
            &[("direction", "to_date")],
        ),
        variant(
            "to_unix",
            "Data → timestamp",
            "D→T",
            &[("direction", "to_unix")],
        ),
    ],
    run: run_timestamp,
};

/// Casas decimais de cada unidade.
fn unit_digits(unit: &str) -> u32 {
    match unit {
        "ms" => 3,
        "us" => 6,
        "ns" => 9,
        _ => 0,
    }
}

fn timestamp_to_date(
    line: &str,
    unit: &str,
    format: &str,
    utc_offset: fn(i64) -> i32,
) -> Result<String, String> {
    let digits = line.strip_prefix('-').unwrap_or(line);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err("não é um timestamp Unix (use só dígitos).".into());
    }
    let out_of_range = || "timestamp fora da faixa (anos 1 a 9999).".to_string();
    let n: i128 = line.parse().map_err(|_| out_of_range())?;
    // Automática: até 11 dígitos são segundos; 13 (o comum em JavaScript) são milissegundos.
    let k = match unit {
        "auto" => match digits.len() {
            0..=11 => 0,
            12..=14 => 3,
            15..=17 => 6,
            _ => 9,
        },
        other => unit_digits(other),
    };
    let scale = 10i128.pow(k);
    let secs = i64::try_from(n.div_euclid(scale)).map_err(|_| out_of_range())?;
    if !(transform::MIN_UNIX..=transform::MAX_UNIX).contains(&secs) {
        return Err(out_of_range());
    }
    let frac = n.rem_euclid(scale);
    let offset = if format == "utc" { 0 } else { utc_offset(secs) };
    if format == "long" {
        return transform::format_long(secs, offset).map_err(|e| capitalize(&e.to_string()));
    }
    let mut iso =
        transform::format_iso(secs, None, offset).map_err(|e| capitalize(&e.to_string()))?;
    if k > 0 {
        // `aaaa-mm-ddThh:mm:ss` tem 19 bytes (o ano tem sempre 4 dígitos).
        iso.insert_str(19, &format!(".{frac:0width$}", width = k as usize));
    }
    Ok(iso)
}

fn run_timestamp(
    ctx: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    let direction = TIMESTAMP.text(values, "direction");
    let unit = TIMESTAMP.text(values, "unit");
    let format = TIMESTAMP.text(values, "format");
    let scale = 10i128.pow(unit_digits(unit));
    if input.trim().is_empty() {
        let now = (ctx.now_unix)();
        let out = if direction == "to_unix" {
            (i128::from(now) * scale).to_string()
        } else {
            timestamp_to_date(&now.to_string(), "s", format, ctx.utc_offset).map_err(invalid)?
        };
        return Ok(ToolOutput::Text(out));
    }
    let out = map_lines(input, |line| {
        let t = line.trim();
        if t.is_empty() {
            return Ok(String::new());
        }
        if direction != "to_unix" {
            return timestamp_to_date(t, unit, format, ctx.utc_offset);
        }
        let digits = t.strip_prefix('-').unwrap_or(t);
        if digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err("isso já é um timestamp; para ver a data, use “Timestamp → data”.".into());
        }
        let secs = transform::parse_date(t, ctx.utc_offset)
            .map_err(|e| format!("{}.", capitalize(&e.to_string())))?;
        Ok((i128::from(secs) * scale).to_string())
    })?;
    Ok(ToolOutput::Text(out))
}

// --- dev.password -----------------------------------------------------------------------------

static PASSWORD: ToolSpec = ToolSpec {
    id: "dev.password",
    category: Category::Dev,
    also_in: &[],
    name: "Senha e texto aleatório",
    icon: "***",
    description: "Gera senhas fortes ou texto aleatório com o gerador seguro do sistema.",
    keywords: &[
        "senha",
        "password",
        "aleatório",
        "random",
        "string",
        "token",
        "hex",
        "base58",
    ],
    shape: ToolShape::Generate,
    options: &[
        choice(
            "kind",
            "Gerar",
            &[("password", "Senha"), ("string", "Texto aleatório")],
            "password",
        ),
        number("length", "Tamanho", 4, 256, 20),
        number("count", "Quantidade", 1, 100, 1),
        in_group(toggle("lower", "Minúsculas a–z", true), "Senha"),
        in_group(toggle("upper", "Maiúsculas A–Z", true), "Senha"),
        in_group(toggle("digits", "Dígitos 0–9", true), "Senha"),
        in_group(toggle("symbols", "Símbolos !@#…", true), "Senha"),
        in_group(
            toggle("lookalikes", "Evitar parecidos (I l 1 O 0)", false),
            "Senha",
        ),
        in_group(
            choice(
                "charset",
                "Caracteres",
                &[
                    ("alnum", "Letras e dígitos"),
                    ("lower_alnum", "Minúsculas e dígitos"),
                    ("hex", "Hexadecimal"),
                    ("digits", "Só dígitos"),
                    ("base58", "Base58"),
                ],
                "alnum",
            ),
            "Texto aleatório",
        ),
    ],
    variants: &[
        variant("password", "Senha", "***", &[("kind", "password")]),
        variant(
            "string",
            "Texto aleatório",
            "Rnd",
            &[("kind", "string"), ("length", "32")],
        ),
    ],
    run: run_password,
};

const PW_LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
const PW_UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const PW_DIGITS: &str = "0123456789";
/// Símbolos que não quebram shell, URL, CSV nem aspas de config.
const PW_SYMBOLS: &str = "!@#%&*-_=+?.";
const LOOKALIKES: &str = "Il1O0";
const BASE58: &str = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

/// Tentativas de sortear uma senha com todas as classes; com 4 classes e 4 caracteres a
/// chance de falhar todas é desprezível (< 1e-19).
const PASSWORD_TRIES: usize = 256;

fn run_password(
    ctx: &ToolCtx<'_>,
    _: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    let length = PASSWORD.number(values, "length") as usize;
    let count = PASSWORD.number(values, "count") as usize;
    let mut rng = Rng::new(ctx);
    let mut out = Vec::with_capacity(count);
    if PASSWORD.text(values, "kind") == "string" {
        let charset: Vec<u8> = match PASSWORD.text(values, "charset") {
            "lower_alnum" => [PW_LOWER, PW_DIGITS].concat().into_bytes(),
            "hex" => b"0123456789abcdef".to_vec(),
            "digits" => PW_DIGITS.as_bytes().to_vec(),
            "base58" => BASE58.as_bytes().to_vec(),
            _ => [PW_UPPER, PW_LOWER, PW_DIGITS].concat().into_bytes(),
        };
        for _ in 0..count {
            let mut s = String::with_capacity(length);
            for _ in 0..length {
                s.push(char::from(charset[rng.below(charset.len())?]));
            }
            out.push(s);
        }
        return Ok(ToolOutput::Text(out.join("\n")));
    }

    let avoid = ToolSpec::bool(values, "lookalikes");
    let classes: Vec<Vec<u8>> = [
        ("lower", PW_LOWER),
        ("upper", PW_UPPER),
        ("digits", PW_DIGITS),
        ("symbols", PW_SYMBOLS),
    ]
    .into_iter()
    .filter(|(key, _)| ToolSpec::bool(values, key))
    .map(|(_, set)| {
        set.bytes()
            .filter(|b| !(avoid && LOOKALIKES.as_bytes().contains(b)))
            .collect()
    })
    .collect();
    if classes.is_empty() {
        return Err(invalid("Marque ao menos um tipo de caractere."));
    }
    let charset: Vec<u8> = classes.concat();
    for _ in 0..count {
        // Rejeição: uniforme entre as senhas que têm ao menos um caractere de cada classe.
        let mut found = None;
        for _ in 0..PASSWORD_TRIES {
            let mut pw = Vec::with_capacity(length);
            for _ in 0..length {
                pw.push(charset[rng.below(charset.len())?]);
            }
            if classes
                .iter()
                .all(|class| pw.iter().any(|c| class.contains(c)))
            {
                found = Some(pw);
                break;
            }
        }
        let pw = found.ok_or(ToolError::Random)?;
        out.push(String::from_utf8(pw).map_err(|_| ToolError::Random)?);
    }
    Ok(ToolOutput::Text(out.join("\n")))
}

// --- dev.base ---------------------------------------------------------------------------------

static BASE: ToolSpec = ToolSpec {
    id: "dev.base",
    category: Category::Dev,
    also_in: &[],
    name: "Base numérica",
    icon: "0x",
    description: "Converte números inteiros entre as bases 2 e 36, linha a linha e sem limite de tamanho.",
    keywords: &[
        "base",
        "binário",
        "octal",
        "decimal",
        "hexadecimal",
        "hex",
        "binary",
        "conversor",
    ],
    shape: ToolShape::Transform,
    options: &[
        number("from", "De (base)", 2, 36, 10),
        number("to", "Para (base)", 2, 36, 16),
        toggle("upper", "Letras maiúsculas", false),
        toggle("prefix", "Prefixo 0x, 0b, 0o na saída", false),
    ],
    variants: &[],
    run: run_base,
};

/// Dígitos de um número, para a conversão ser O(n²) num tempo razoável.
const BASE_MAX_DIGITS: usize = 4096;

fn prefix_base(prefix: &str) -> Option<u32> {
    match prefix {
        "0x" => Some(16),
        "0b" => Some(2),
        "0o" => Some(8),
        _ => None,
    }
}

fn convert_base(
    line: &str,
    from: u32,
    to: u32,
    upper: bool,
    prefix: bool,
) -> Result<String, String> {
    let (negative, body) = match line.as_bytes().first() {
        Some(b'-') => (true, &line[1..]),
        Some(b'+') => (false, &line[1..]),
        _ => (false, line),
    };
    // Prefixo 0x/0b/0o: vale na base decimal (a padrão) ou na própria base dele. Em base 16,
    // `0b1` é o número 0xB1.
    let lower = body.get(..2).map(str::to_ascii_lowercase);
    let (base, digits) = match lower.as_deref().and_then(prefix_base) {
        Some(b) if from == 10 || from == b => (b, &body[2..]),
        _ => (from, body),
    };
    let skipped = line.len() - digits.len();
    let mut values = Vec::with_capacity(digits.len());
    for (i, c) in digits.char_indices() {
        if c == '_' || c == ' ' {
            continue;
        }
        match c.to_digit(36).filter(|d| *d < base) {
            Some(d) => values.push(d),
            None => {
                return Err(format!(
                    "o caractere da posição {} não é dígito da base {base}.",
                    char_pos(line, skipped + i)
                ));
            }
        }
    }
    if values.is_empty() {
        return Err("falta o número.".into());
    }
    if values.len() > BASE_MAX_DIGITS {
        return Err(format!(
            "número longo demais (máximo {BASE_MAX_DIGITS} dígitos)."
        ));
    }
    // Divisões sucessivas pela base de destino; cada resto é um dígito, do menos significativo.
    let mut out_digits = Vec::new();
    let mut start = values.iter().position(|d| *d != 0).unwrap_or(values.len());
    while start < values.len() {
        let mut rem = 0u32;
        for d in &mut values[start..] {
            let cur = rem * base + *d;
            *d = cur / to;
            rem = cur % to;
        }
        out_digits.push(rem);
        while start < values.len() && values[start] == 0 {
            start += 1;
        }
    }
    let mut out = String::with_capacity(out_digits.len() + 3);
    if negative && !out_digits.is_empty() {
        out.push('-');
    }
    if prefix {
        out.push_str(match to {
            16 => "0x",
            2 => "0b",
            8 => "0o",
            _ => "",
        });
    }
    if out_digits.is_empty() {
        out.push('0');
    }
    for d in out_digits.iter().rev() {
        let c = char::from_digit(*d, to).unwrap_or('?');
        out.push(if upper { c.to_ascii_uppercase() } else { c });
    }
    Ok(out)
}

fn run_base(_: &ToolCtx<'_>, input: &str, values: &OptionValues) -> Result<ToolOutput, ToolError> {
    let from = BASE.number(values, "from") as u32;
    let to = BASE.number(values, "to") as u32;
    let upper = ToolSpec::bool(values, "upper");
    let prefix = ToolSpec::bool(values, "prefix");
    let out = map_lines(input, |line| {
        let t = line.trim();
        if t.is_empty() {
            Ok(String::new())
        } else {
            convert_base(t, from, to, upper, prefix)
        }
    })?;
    Ok(ToolOutput::Text(out))
}

// --- dev.url ----------------------------------------------------------------------------------

static URL: ToolSpec = ToolSpec {
    id: "dev.url",
    category: Category::Dev,
    also_in: &[],
    name: "Analisar e limpar URL",
    icon: "URL",
    description: "Mostra as partes de um link ou tira dele os parâmetros de rastreio (utm, fbclid…).",
    keywords: &[
        "url",
        "link",
        "limpar",
        "rastreio",
        "utm",
        "fbclid",
        "query",
        "parâmetros",
    ],
    shape: ToolShape::Transform,
    options: &[
        choice(
            "mode",
            "Modo",
            &[("parse", "Analisar"), ("clean", "Limpar")],
            "parse",
        ),
        toggle("credentials", "Tirar usuário e senha", true),
        toggle("all_params", "Tirar todos os parâmetros", false),
        toggle("fragment", "Tirar o #fragmento", false),
        toggle(
            "unwrap",
            "Desembrulhar redirecionadores (google.com/url…)",
            false,
        ),
        line(
            "extra",
            "Outros parâmetros para tirar",
            "separados por vírgula, ex.: ref, origem",
        ),
    ],
    variants: &[
        variant("parse", "Analisar URL", "URL", &[("mode", "parse")]),
        variant("clean", "Limpar URL", "-?", &[("mode", "clean")]),
    ],
    run: run_url,
};

/// Parâmetros de rastreio conhecidos (além de todo `utm_*`), em minúsculas.
const TRACKERS: &[&str] = &[
    "fbclid",
    "gclid",
    "dclid",
    "gbraid",
    "wbraid",
    "msclkid",
    "yclid",
    "twclid",
    "ttclid",
    "li_fat_id",
    "mc_eid",
    "mc_cid",
    "igshid",
    "igsh",
    "si",
    "ref_src",
    "ref_url",
    "_ga",
    "_gl",
    "_hsenc",
    "_hsmi",
    "mkt_tok",
    "vero_id",
    "oly_anon_id",
    "oly_enc_id",
    "s_cid",
];

struct UrlParts<'a> {
    scheme: Option<&'a str>,
    userinfo: Option<&'a str>,
    host: &'a str,
    port: Option<&'a str>,
    path: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
}

fn parse_url(s: &str) -> Result<UrlParts<'_>, String> {
    let not_url = || "não parece uma URL.".to_string();
    if s.is_empty() || s.contains(char::is_whitespace) {
        return Err(not_url());
    }
    let (scheme, rest) = match s.split_once("://") {
        Some((scheme, rest))
            if scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) =>
        {
            (Some(scheme), rest)
        }
        Some(_) => return Err(not_url()),
        None => (None, s),
    };
    let (rest, fragment) = match rest.split_once('#') {
        Some((r, f)) => (r, Some(f)),
        None => (rest, None),
    };
    let (rest, query) = match rest.split_once('?') {
        Some((r, q)) => (r, Some(q)),
        None => (rest, None),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => rest.split_at(i),
        None => (rest, ""),
    };
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };
    let (host, port) = if hostport.starts_with('[') {
        // IPv6: `[::1]:8080`.
        match hostport.find(']') {
            Some(end) => {
                let port = hostport[end + 1..].strip_prefix(':');
                (&hostport[..=end], port)
            }
            None => return Err(not_url()),
        }
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) if p.bytes().all(|b| b.is_ascii_digit()) => (h, Some(p)),
            Some(_) => return Err(not_url()),
            None => (hostport, None),
        }
    };
    let plausible =
        scheme.is_some() || host.contains('.') || host.eq_ignore_ascii_case("localhost");
    if host.is_empty() || !plausible {
        return Err(not_url());
    }
    Ok(UrlParts {
        scheme,
        userinfo,
        host,
        port,
        path,
        query,
        fragment,
    })
}

/// Componente de consulta decodificado (`+` = espaço); se não decodifica, o texto cru.
fn query_decode(s: &str) -> String {
    let spaced = s.replace('+', " ");
    transform::url_decode(&spaced).unwrap_or(spaced)
}

fn is_tracker(key: &str, extra: &[String]) -> bool {
    let key = query_decode(key).to_lowercase();
    key.starts_with("utm_") || TRACKERS.contains(&key.as_str()) || extra.contains(&key)
}

fn extra_trackers(values: &OptionValues) -> Vec<String> {
    URL.text(values, "extra")
        .split([',', ' ', ';'])
        .map(|k| k.trim().to_lowercase())
        .filter(|k| !k.is_empty())
        .collect()
}

/// Destino de um redirecionador conhecido (Google, Facebook), se for um link http(s).
fn redirect_target(parts: &UrlParts<'_>) -> Option<String> {
    let host = parts.host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let key = if host.starts_with("google.") && parts.path == "/url" {
        ["q", "url"].as_slice()
    } else if matches!(host, "l.facebook.com" | "lm.facebook.com") && parts.path == "/l.php" {
        ["u"].as_slice()
    } else {
        return None;
    };
    parts.query?.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        let v = query_decode(v);
        (key.contains(&k) && (v.starts_with("http://") || v.starts_with("https://"))).then_some(v)
    })
}

fn clean_url(
    s: &str,
    values: &OptionValues,
    extra: &[String],
    unwrap: bool,
) -> Result<String, String> {
    let parts = parse_url(s)?;
    if unwrap
        && ToolSpec::bool(values, "unwrap")
        && let Some(target) = redirect_target(&parts)
    {
        // Um nível só: um redirecionador dentro de outro fica como está.
        return clean_url(&target, values, extra, false);
    }
    let mut out = String::with_capacity(s.len());
    if let Some(scheme) = parts.scheme {
        out.push_str(&scheme.to_ascii_lowercase());
        out.push_str("://");
    }
    if let Some(user) = parts.userinfo
        && !ToolSpec::bool(values, "credentials")
    {
        out.push_str(user);
        out.push('@');
    }
    out.push_str(&parts.host.to_lowercase());
    if let Some(port) = parts.port {
        out.push(':');
        out.push_str(port);
    }
    out.push_str(parts.path);
    if let Some(query) = parts.query
        && !ToolSpec::bool(values, "all_params")
    {
        let kept: Vec<&str> = query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .filter(|pair| !is_tracker(pair.split('=').next().unwrap_or_default(), extra))
            .collect();
        if !kept.is_empty() {
            out.push('?');
            out.push_str(&kept.join("&"));
        }
    }
    if let Some(fragment) = parts.fragment
        && !ToolSpec::bool(values, "fragment")
    {
        out.push('#');
        out.push_str(fragment);
    }
    Ok(out)
}

fn url_report(s: &str, values: &OptionValues, extra: &[String]) -> Result<Vec<InfoRow>, String> {
    let parts = parse_url(s)?;
    let mut rows = vec![row("Link limpo", clean_url(s, values, extra, true)?)];
    let scheme = match parts.scheme {
        Some(scheme) => scheme.to_ascii_lowercase(),
        None => "https (presumido)".into(),
    };
    let host = parts.host.to_lowercase();
    let origin_scheme = parts.scheme.map_or("https".into(), str::to_ascii_lowercase);
    let port = parts.port.map(|p| format!(":{p}")).unwrap_or_default();
    rows.push(row("Origem", format!("{origin_scheme}://{host}{port}")));
    rows.push(row("Esquema", scheme));
    if let Some(user) = parts.userinfo {
        let shown = match user.split_once(':') {
            Some((name, _)) => format!("{} (com senha)", query_decode(name)),
            None => query_decode(user),
        };
        rows.push(row("Usuário", shown));
    }
    rows.push(row("Host", host));
    if let Some(port) = parts.port {
        rows.push(row("Porta", port));
    }
    let path = transform::url_decode(parts.path).unwrap_or_else(|_| parts.path.to_string());
    rows.push(row(
        "Caminho",
        if path.is_empty() { "/".into() } else { path },
    ));
    if let Some(query) = parts.query {
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let mut value = query_decode(value);
            if is_tracker(key, extra) {
                value.push_str(" (rastreio)");
            }
            rows.push(row(query_decode(key), value));
        }
    }
    if let Some(fragment) = parts.fragment {
        rows.push(row(
            "Fragmento",
            transform::url_decode(fragment).unwrap_or_else(|_| fragment.to_string()),
        ));
    }
    Ok(rows)
}

fn run_url(_: &ToolCtx<'_>, input: &str, values: &OptionValues) -> Result<ToolOutput, ToolError> {
    let extra = extra_trackers(values);
    if URL.text(values, "mode") == "clean" {
        let out = map_lines(input, |line| {
            let t = line.trim();
            if t.is_empty() {
                Ok(String::new())
            } else {
                clean_url(t, values, &extra, true)
            }
        })?;
        return Ok(ToolOutput::Text(out));
    }
    let urls: Vec<(usize, &str)> = input
        .lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.trim()))
        .filter(|(_, l)| !l.is_empty())
        .collect();
    if urls.is_empty() {
        return Err(invalid("Cole uma URL para analisar."));
    }
    let mut rows = Vec::new();
    for (n, (line_no, url)) in urls.iter().enumerate() {
        if urls.len() > 1 {
            rows.push(row("URL", (n + 1).to_string()));
        }
        let report = url_report(url, values, &extra)
            .map_err(|e| invalid(format!("Linha {line_no}: {e}")))?;
        rows.extend(report);
    }
    Ok(ToolOutput::Info(rows))
}

// --- dev.cron ---------------------------------------------------------------------------------

static CRON: ToolSpec = ToolSpec {
    id: "dev.cron",
    category: Category::Dev,
    also_in: &[],
    name: "Cron explicado",
    icon: "Crn",
    description: "Explica uma expressão cron em português e mostra as próximas execuções no horário local.",
    keywords: &[
        "cron",
        "crontab",
        "agendamento",
        "agenda",
        "schedule",
        "systemd",
        "horário",
    ],
    shape: ToolShape::Transform,
    options: &[number("count", "Próximas execuções", 1, 20, 5)],
    variants: &[],
    run: run_cron,
};

struct CronSpec {
    label: &'static str,
    min: u32,
    max: u32,
    names: &'static [&'static str],
}

const CRON_SECOND: CronSpec = CronSpec {
    label: "segundo",
    min: 0,
    max: 59,
    names: &[],
};
const CRON_MINUTE: CronSpec = CronSpec {
    label: "minuto",
    min: 0,
    max: 59,
    names: &[],
};
const CRON_HOUR: CronSpec = CronSpec {
    label: "hora",
    min: 0,
    max: 23,
    names: &[],
};
const CRON_DOM: CronSpec = CronSpec {
    label: "dia do mês",
    min: 1,
    max: 31,
    names: &[],
};
const CRON_MONTH: CronSpec = CronSpec {
    label: "mês",
    min: 1,
    max: 12,
    names: &[
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ],
};
/// 0 e 7 são domingo.
const CRON_DOW: CronSpec = CronSpec {
    label: "dia da semana",
    min: 0,
    max: 7,
    names: &["sun", "mon", "tue", "wed", "thu", "fri", "sat"],
};

#[derive(Debug, Clone, Copy, PartialEq)]
enum CronItem {
    Single(u32),
    Range(u32, u32),
    /// `início-fim/passo`; `star` quando veio de `*/passo`.
    Step {
        start: u32,
        end: u32,
        step: u32,
        star: bool,
    },
    Star,
}

struct CronField {
    items: Vec<CronItem>,
    /// Bit `v` ligado = o valor `v` combina (dia da semana 7 vira 0).
    bits: u64,
    star: bool,
}

impl CronField {
    fn has(&self, v: u32) -> bool {
        self.bits >> v & 1 == 1
    }

    /// Todos os valores, se o campo é só uma lista de números soltos.
    fn singles(&self) -> Option<Vec<u32>> {
        self.items
            .iter()
            .map(|i| match i {
                CronItem::Single(v) => Some(*v),
                _ => None,
            })
            .collect()
    }

    fn only(&self) -> Option<CronItem> {
        match self.items.as_slice() {
            [one] => Some(*one),
            _ => None,
        }
    }

    /// `*/n` com n > 1.
    fn star_step(&self) -> Option<u32> {
        match self.only() {
            Some(CronItem::Step {
                step, star: true, ..
            }) => Some(step),
            _ => None,
        }
    }
}

fn parse_cron_field(text: &str, spec: &CronSpec, position: usize) -> Result<CronField, ToolError> {
    let fail = |what: &str| invalid(format!("Campo {} ({position}º): {what}.", spec.label));
    let range_msg = format!("valor fora da faixa {}–{}", spec.min, spec.max);
    let atom = |a: &str| -> Result<u32, ToolError> {
        let lower = a.to_ascii_lowercase();
        if let Some(i) = spec.names.iter().position(|n| *n == lower) {
            // Meses começam em 1; dias da semana em 0.
            return Ok(spec.min + i as u32);
        }
        if a.is_empty() || a.len() > 2 || !a.bytes().all(|b| b.is_ascii_digit()) {
            return Err(fail("valor inválido"));
        }
        let v: u32 = a.parse().map_err(|_| fail("valor inválido"))?;
        if v < spec.min || v > spec.max {
            return Err(fail(&range_msg));
        }
        Ok(v)
    };
    let mut items = Vec::new();
    let mut bits = 0u64;
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => {
                let step: u32 = s
                    .parse()
                    .ok()
                    .filter(|n| *n > 0 && s.len() <= 2)
                    .ok_or_else(|| fail("passo inválido"))?;
                (r, Some(step))
            }
            None => (part, None),
        };
        let (start, end, star) = if range == "*" {
            (spec.min, spec.max, true)
        } else if let Some((a, b)) = range.split_once('-') {
            let (a, b) = (atom(a)?, atom(b)?);
            if a > b {
                return Err(fail("faixa invertida (o cron não dá a volta)"));
            }
            (a, b, false)
        } else {
            let a = atom(range)?;
            (a, if step.is_some() { spec.max } else { a }, false)
        };
        let item = match (step, star) {
            (None, true) | (Some(1), true) => CronItem::Star,
            (None, false) if start == end => CronItem::Single(start),
            (None, false) => CronItem::Range(start, end),
            (Some(step), _) => CronItem::Step {
                start,
                end,
                step,
                star,
            },
        };
        let step = step.unwrap_or(1);
        let mut v = start;
        while v <= end {
            bits |= 1 << v;
            v += step;
        }
        items.push(item);
    }
    // Dia da semana: 7 também é domingo.
    if spec.max == 7 && bits >> 7 & 1 == 1 {
        bits = (bits & !(1 << 7)) | 1;
        for item in &mut items {
            if *item == CronItem::Single(7) {
                *item = CronItem::Single(0);
            }
        }
    }
    let star = items.iter().all(|i| *i == CronItem::Star);
    Ok(CronField { items, bits, star })
}

const DOW_FULL: [&str; 7] = [
    "domingo",
    "segunda-feira",
    "terça-feira",
    "quarta-feira",
    "quinta-feira",
    "sexta-feira",
    "sábado",
];
const DOW_SHORT: [&str; 7] = [
    "domingo", "segunda", "terça", "quarta", "quinta", "sexta", "sábado",
];
const DOW_PLURAL: [&str; 7] = [
    "domingos", "segundas", "terças", "quartas", "quintas", "sextas", "sábados",
];

fn month_name(m: u32) -> String {
    transform::MONTHS
        .get(m.saturating_sub(1) as usize)
        .map_or_else(|| m.to_string(), |s| (*s).to_string())
}

/// Lista genérica dos itens de um campo: `5`, `10 a 20`, `de 10 a 50, a cada 5`.
fn cron_generic(field: &CronField, show: impl Fn(u32) -> String) -> String {
    let parts: Vec<String> = field
        .items
        .iter()
        .map(|item| match *item {
            CronItem::Single(v) => show(v),
            CronItem::Range(a, b) => format!("{} a {}", show(a), show(b)),
            CronItem::Step {
                step, star: true, ..
            } => format!("a cada {step}"),
            CronItem::Step {
                start, end, step, ..
            } => format!("de {} a {}, a cada {step}", show(start), show(end)),
            CronItem::Star => "todos".into(),
        })
        .collect();
    join_pt(&parts)
}

fn two(v: u32) -> String {
    format!("{v:02}")
}

fn cron_time(minute: &CronField, hour: &CronField) -> String {
    if let (Some(ms), Some(hs)) = (minute.singles(), hour.singles())
        && ms.len() * hs.len() <= 12
    {
        let mut times: Vec<(u32, u32)> = hs
            .iter()
            .flat_map(|h| ms.iter().map(move |m| (*h, *m)))
            .collect();
        times.sort_unstable();
        times.dedup();
        let shown: Vec<String> = times
            .iter()
            .map(|(h, m)| format!("{h:02}:{m:02}"))
            .collect();
        return format!("às {}", join_pt(&shown));
    }
    let minute_singles = minute.singles();
    let mut out = if minute.star {
        "a cada minuto".to_string()
    } else if let Some(n) = minute.star_step() {
        format!("a cada {n} minutos")
    } else if let Some(ms) = &minute_singles {
        match ms.as_slice() {
            [one] => format!("no minuto {}", two(*one)),
            _ => format!(
                "nos minutos {}",
                join_pt(&ms.iter().map(|m| two(*m)).collect::<Vec<_>>())
            ),
        }
    } else {
        format!("nos minutos {}", cron_generic(minute, two))
    };
    if hour.star {
        if minute_singles.is_some() {
            out.push_str(" de cada hora");
        }
    } else if let Some(n) = hour.star_step() {
        let _ = write!(out, ", a cada {n} horas");
    } else if let Some(CronItem::Single(h)) = hour.only() {
        let _ = write!(out, ", das {h:02}:00 às {h:02}:59");
    } else if let Some(CronItem::Range(a, b)) = hour.only() {
        let _ = write!(out, ", das {a:02}:00 às {b:02}:59");
    } else if let Some(hs) = hour.singles() {
        let shown: Vec<String> = hs.iter().map(|h| format!("{h:02}h")).collect();
        let _ = write!(out, ", nas horas {}", join_pt(&shown));
    } else {
        let _ = write!(out, ", nas horas {}", cron_generic(hour, two));
    }
    out
}

fn cron_dow(field: &CronField) -> String {
    if let Some(CronItem::Single(d)) = field.only() {
        let d = d as usize % 7;
        let article = if d == 0 || d == 6 { "todo" } else { "toda" };
        return format!("{article} {}", DOW_FULL[d]);
    }
    if let Some(CronItem::Range(a, b)) = field.only() {
        let (a, b) = (a as usize % 7, b as usize);
        return format!("de {} a {}", DOW_SHORT[a], DOW_FULL[b % 7]);
    }
    if let Some(mut ds) = field.singles() {
        // Segunda primeiro, domingo por último.
        ds.sort_by_key(|d| (d + 6) % 7);
        ds.dedup();
        let first = ds.first().copied().unwrap_or(1) as usize % 7;
        let article = if first == 0 || first == 6 {
            "aos"
        } else {
            "às"
        };
        let names: Vec<String> = ds
            .iter()
            .map(|d| DOW_PLURAL[*d as usize % 7].to_string())
            .collect();
        return format!("{article} {}", join_pt(&names));
    }
    format!(
        "nos dias da semana {}",
        cron_generic(field, |d| DOW_SHORT[d as usize % 7].to_string())
    )
}

fn cron_dom(field: &CronField) -> String {
    if let Some(ds) = field.singles() {
        let shown: Vec<String> = ds.iter().map(u32::to_string).collect();
        return match ds.as_slice() {
            [one] => format!("no dia {one} do mês"),
            _ => format!("nos dias {} do mês", join_pt(&shown)),
        };
    }
    if let Some(CronItem::Range(a, b)) = field.only() {
        return format!("do dia {a} ao {b} do mês");
    }
    if let Some(n) = field.star_step() {
        return format!("a cada {n} dias");
    }
    format!("nos dias {} do mês", cron_generic(field, |d| d.to_string()))
}

fn cron_month(field: &CronField) -> Option<String> {
    if field.star {
        return None;
    }
    Some(if let Some(ms) = field.singles() {
        let names: Vec<String> = ms.iter().map(|m| month_name(*m)).collect();
        format!("em {}", join_pt(&names))
    } else if let Some(CronItem::Range(a, b)) = field.only() {
        format!("de {} a {}", month_name(a), month_name(b))
    } else if let Some(n) = field.star_step() {
        format!("a cada {n} meses")
    } else {
        format!("nos meses {}", cron_generic(field, month_name))
    })
}

/// Anos que a busca das próximas execuções percorre: cobre o 29 de fevereiro mesmo quando
/// um ano bissexto é pulado (2100).
const CRON_SEARCH_DAYS: i64 = 366 * 9;

fn run_cron(
    ctx: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    let expr = input.trim();
    if expr.is_empty() {
        return Err(invalid("Cole uma expressão cron, ex.: 0 9 * * 1-5."));
    }
    let expanded = match expr.to_ascii_lowercase().as_str() {
        "@yearly" | "@annually" => "0 0 1 1 *",
        "@monthly" => "0 0 1 * *",
        "@weekly" => "0 0 * * 0",
        "@daily" | "@midnight" => "0 0 * * *",
        "@hourly" => "0 * * * *",
        "@reboot" => {
            return Ok(ToolOutput::Info(vec![row(
                "Descrição",
                "Uma vez, ao iniciar o sistema.",
            )]));
        }
        _ if expr.starts_with('@') => {
            return Err(invalid(
                "Atalho desconhecido: use @yearly, @monthly, @weekly, @daily, @hourly ou @reboot.",
            ));
        }
        _ => expr,
    };
    let fields: Vec<&str> = expanded.split_whitespace().collect();
    let (second_text, rest) = match fields.len() {
        5 => (None, &fields[..]),
        6 => (Some(fields[0]), &fields[1..]),
        n => {
            return Err(invalid(format!(
                "Uma expressão cron tem 5 campos (ou 6, com os segundos no início); esta tem {n}."
            )));
        }
    };
    let offset = usize::from(second_text.is_some());
    let second = second_text
        .map(|t| parse_cron_field(t, &CRON_SECOND, 1))
        .transpose()?;
    let minute = parse_cron_field(rest[0], &CRON_MINUTE, 1 + offset)?;
    let hour = parse_cron_field(rest[1], &CRON_HOUR, 2 + offset)?;
    let dom = parse_cron_field(rest[2], &CRON_DOM, 3 + offset)?;
    let month = parse_cron_field(rest[3], &CRON_MONTH, 4 + offset)?;
    let dow = parse_cron_field(rest[4], &CRON_DOW, 5 + offset)?;

    let mut parts = Vec::new();
    if let Some(sec) = &second
        && sec.singles().as_deref() != Some(&[0])
    {
        parts.push(if sec.star {
            "a cada segundo".to_string()
        } else if let Some(n) = sec.star_step() {
            format!("a cada {n} segundos")
        } else {
            format!("no segundo {}", cron_generic(sec, two))
        });
    }
    parts.push(cron_time(&minute, &hour));
    parts.push(match (dom.star, dow.star) {
        (true, true) => "todo dia".to_string(),
        (true, false) => cron_dow(&dow),
        (false, true) => cron_dom(&dom),
        (false, false) => format!("{} ou {}", cron_dom(&dom), cron_dow(&dow)),
    });
    parts.extend(cron_month(&month));
    let description = format!("{}.", capitalize(&parts.join(", ")));

    // Próximas execuções no horário local, a partir do minuto seguinte.
    let count = CRON.number(values, "count") as usize;
    let now = (ctx.now_unix)();
    let local = now + i64::from((ctx.utc_offset)(now));
    let start_minute = local.div_euclid(60) + 1;
    let first_second = second
        .as_ref()
        .and_then(|s| (0..60).find(|v| s.has(*v)))
        .unwrap_or(0);
    let mut next = Vec::with_capacity(count);
    let first_day = start_minute.div_euclid(1440);
    'days: for day in first_day..first_day + CRON_SEARCH_DAYS {
        let (y, mo, d) = transform::civil_from_days(day);
        if y > 9999 {
            break;
        }
        let weekday = (day + 4).rem_euclid(7) as u32;
        let day_ok = match (dom.star, dow.star) {
            (true, true) => true,
            (true, false) => dow.has(weekday),
            (false, true) => dom.has(d),
            (false, false) => dom.has(d) || dow.has(weekday),
        };
        if !month.has(mo) || !day_ok {
            continue;
        }
        for h in (0..24).filter(|h| hour.has(*h)) {
            for m in (0..60).filter(|m| minute.has(*m)) {
                if day * 1440 + i64::from(h * 60 + m) < start_minute {
                    continue;
                }
                let mut when = format!(
                    "{}, {d:02}/{mo:02}/{y:04} {h:02}:{m:02}",
                    DOW_FULL[weekday as usize]
                );
                if second.is_some() {
                    let _ = write!(when, ":{first_second:02}");
                }
                next.push(when);
                if next.len() == count {
                    break 'days;
                }
            }
        }
    }
    let next = if next.is_empty() {
        "Nunca: nenhuma data do calendário combina com a expressão.".to_string()
    } else {
        next.join("\n")
    };

    let mut rows = vec![
        row("Descrição", description),
        row("Próximas execuções", next),
    ];
    if !dom.star && !dow.star {
        rows.push(row(
            "Atenção",
            "Com dia do mês e dia da semana definidos, o cron roda quando qualquer um dos dois combina.",
        ));
    }
    if let Some(sec) = second_text {
        rows.push(row("Segundo", sec));
    }
    for (label, text) in [
        ("Minuto", rest[0]),
        ("Hora", rest[1]),
        ("Dia do mês", rest[2]),
        ("Mês", rest[3]),
        ("Dia da semana", rest[4]),
    ] {
        rows.push(row(label, text));
    }
    Ok(ToolOutput::Info(rows))
}

// --- dev.json_ts ------------------------------------------------------------------------------

static JSON_TS: ToolSpec = ToolSpec {
    id: "dev.json_ts",
    category: Category::Dev,
    also_in: &[],
    name: "JSON → TypeScript",
    icon: "TS{",
    description: "Gera interfaces TypeScript a partir de um JSON de exemplo; listas de objetos viram um tipo com campos opcionais.",
    keywords: &["typescript", "ts", "interface", "tipo", "json", "type"],
    shape: ToolShape::Transform,
    options: &[
        line("root", "Nome do tipo raiz", "Root"),
        choice(
            "style",
            "Declarar com",
            &[("interface", "interface"), ("type", "type")],
            "interface",
        ),
        toggle("export", "export", true),
    ],
    variants: &[],
    run: run_json_ts,
};

/// Um conjunto de tipos possíveis, na ordem em que apareceram.
#[derive(Default)]
struct TsType {
    order: Vec<TsKind>,
    /// Tipo dos itens, quando há lista.
    items: Option<Box<TsType>>,
    /// Campos, quando há objeto.
    shape: Option<TsShape>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TsKind {
    Null,
    Bool,
    Number,
    String,
    Array,
    Object,
}

#[derive(Default)]
struct TsShape {
    /// `(chave, tipo, em quantos objetos apareceu)`.
    fields: Vec<(String, TsType, usize)>,
    seen: usize,
}

impl TsType {
    fn add(&mut self, json: &Json) {
        let kind = match json {
            Json::Null => TsKind::Null,
            Json::Bool(_) => TsKind::Bool,
            Json::Number(_) => TsKind::Number,
            Json::String(_) => TsKind::String,
            Json::Array(_) => TsKind::Array,
            Json::Object(_) => TsKind::Object,
        };
        if !self.order.contains(&kind) {
            self.order.push(kind);
        }
        match json {
            Json::Array(list) => {
                let items = self.items.get_or_insert_with(Box::default);
                for item in list {
                    items.add(item);
                }
            }
            Json::Object(fields) => {
                let shape = self.shape.get_or_insert_with(TsShape::default);
                shape.seen += 1;
                for (key, value) in fields {
                    match shape.fields.iter_mut().find(|(k, _, _)| k == key) {
                        Some((_, ty, n)) => {
                            ty.add(value);
                            *n += 1;
                        }
                        None => {
                            let mut ty = TsType::default();
                            ty.add(value);
                            shape.fields.push((key.clone(), ty, 1));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// Nome de tipo em PascalCase: acentos tirados, separadores somem, começo com letra.
fn pascal(key: &str) -> String {
    let mut out = String::new();
    let mut upper_next = true;
    for c in key.chars() {
        let c = if c.is_ascii() {
            c
        } else {
            transform::fold_char(c)
        };
        if c.is_ascii_alphanumeric() {
            if upper_next {
                out.push(c.to_ascii_uppercase());
            } else {
                out.push(c);
            }
            upper_next = false;
        } else {
            upper_next = true;
        }
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

fn ts_key(key: &str) -> String {
    let ident = key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if ident {
        key.to_string()
    } else {
        transform::json_string(key)
    }
}

struct TsWriter<'t> {
    used: Vec<String>,
    /// Objetos que ainda vão virar declaração: `(nome, campos)`.
    pending: std::collections::VecDeque<(String, &'t TsShape)>,
}

impl<'t> TsWriter<'t> {
    fn name(&mut self, hint: &str) -> String {
        let base = match pascal(hint) {
            s if s.is_empty() => "Item".to_string(),
            s => s,
        };
        let mut name = base.clone();
        let mut n = 2;
        while self.used.contains(&name) {
            name = format!("{base}{n}");
            n += 1;
        }
        self.used.push(name.clone());
        name
    }

    /// O tipo em TypeScript; objetos ganham nome e entram na fila.
    fn render(&mut self, ty: &'t TsType, hint: &str) -> String {
        let mut parts = Vec::new();
        for kind in &ty.order {
            parts.push(match kind {
                TsKind::Null => "null".to_string(),
                TsKind::Bool => "boolean".into(),
                TsKind::Number => "number".into(),
                TsKind::String => "string".into(),
                TsKind::Object => match &ty.shape {
                    Some(shape) => {
                        let name = self.name(hint);
                        self.pending.push_back((name.clone(), shape));
                        name
                    }
                    None => "object".into(),
                },
                TsKind::Array => {
                    let inner = match ty.items.as_deref() {
                        Some(items) if !items.order.is_empty() => {
                            self.render(items, &format!("{hint} Item"))
                        }
                        _ => "unknown".into(),
                    };
                    if inner.contains(" | ") {
                        format!("({inner})[]")
                    } else {
                        format!("{inner}[]")
                    }
                }
            });
        }
        if parts.is_empty() {
            "unknown".into()
        } else {
            parts.join(" | ")
        }
    }
}

fn run_json_ts(
    _: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    let json = transform::json_parse(input.trim()).map_err(from_transform)?;
    let mut root = TsType::default();
    root.add(&json);
    let root_name = match pascal(JSON_TS.text(values, "root")) {
        s if s.is_empty() => "Root".to_string(),
        s => s,
    };
    let export = if ToolSpec::bool(values, "export") {
        "export "
    } else {
        ""
    };
    let as_type = JSON_TS.text(values, "style") == "type";
    let mut w = TsWriter {
        used: vec![root_name.clone()],
        pending: std::collections::VecDeque::new(),
    };
    let mut decls = Vec::new();
    match (&root.shape, root.order.as_slice()) {
        (Some(shape), [TsKind::Object]) => w.pending.push_back((root_name.clone(), shape)),
        _ => {
            // A raiz não é objeto: os itens de uma lista se chamam `<Raiz>Item`.
            let ty = w.render(&root, &root_name);
            decls.push(format!("{export}type {root_name} = {ty};\n"));
        }
    }
    while let Some((name, shape)) = w.pending.pop_front() {
        let mut body = String::new();
        for (key, ty, n) in &shape.fields {
            let optional = if *n < shape.seen { "?" } else { "" };
            let rendered = w.render(ty, key);
            let _ = writeln!(body, "  {}{optional}: {rendered};", ts_key(key));
        }
        decls.push(if as_type {
            format!("{export}type {name} = {{\n{body}}};\n")
        } else {
            format!("{export}interface {name} {{\n{body}}}\n")
        });
        check_size(&body)?;
    }
    Ok(ToolOutput::Text(decls.join("\n")))
}

// --- dev.gitignore ----------------------------------------------------------------------------

static GITIGNORE: ToolSpec = ToolSpec {
    id: "dev.gitignore",
    category: Category::Dev,
    also_in: &[],
    name: "Gerador de .gitignore",
    icon: "git",
    description: "Junta modelos de .gitignore (linguagens, editores e sistemas) sem repetir regras.",
    keywords: &[
        "gitignore",
        "git",
        "ignore",
        "ignorar",
        "modelo",
        "template",
    ],
    shape: ToolShape::Generate,
    options: &[
        in_group(toggle("rust", "Rust", false), "Linguagens"),
        in_group(toggle("node", "Node.js", false), "Linguagens"),
        in_group(toggle("python", "Python", false), "Linguagens"),
        in_group(toggle("go", "Go", false), "Linguagens"),
        in_group(toggle("java", "Java (Maven e Gradle)", false), "Linguagens"),
        in_group(toggle("jetbrains", "IDEs JetBrains", false), "Editores"),
        in_group(toggle("vscode", "VS Code", false), "Editores"),
        in_group(toggle("linux", "Linux", false), "Sistemas"),
        in_group(toggle("macos", "macOS", false), "Sistemas"),
        in_group(toggle("windows", "Windows", false), "Sistemas"),
        OptionSpec {
            key: "custom",
            label: "Regras próprias",
            group: None,
            kind: OptionKind::Text {
                default: "",
                placeholder: "uma regra por linha",
                multiline: true,
                max_chars: None,
            },
        },
    ],
    variants: &[],
    run: run_gitignore,
};

/// `(chave da opção, título da seção, modelo)`. Modelos próprios do ToolBox.
const GITIGNORE_TEMPLATES: &[(&str, &str, &str)] = &[
    ("rust", "Rust", include_str!("gitignore/rust.gitignore")),
    ("node", "Node.js", include_str!("gitignore/node.gitignore")),
    (
        "python",
        "Python",
        include_str!("gitignore/python.gitignore"),
    ),
    ("go", "Go", include_str!("gitignore/go.gitignore")),
    ("java", "Java", include_str!("gitignore/java.gitignore")),
    (
        "jetbrains",
        "JetBrains",
        include_str!("gitignore/jetbrains.gitignore"),
    ),
    (
        "vscode",
        "VS Code",
        include_str!("gitignore/vscode.gitignore"),
    ),
    ("linux", "Linux", include_str!("gitignore/linux.gitignore")),
    ("macos", "macOS", include_str!("gitignore/macos.gitignore")),
    (
        "windows",
        "Windows",
        include_str!("gitignore/windows.gitignore"),
    ),
];

fn run_gitignore(_: &ToolCtx<'_>, _: &str, values: &OptionValues) -> Result<ToolOutput, ToolError> {
    let mut seen = std::collections::HashSet::new();
    let mut sections = Vec::new();
    let custom = GITIGNORE.text(values, "custom");
    let chosen = GITIGNORE_TEMPLATES
        .iter()
        .filter(|(key, _, _)| ToolSpec::bool(values, key))
        .map(|(_, title, body)| (*title, *body))
        .chain((!custom.trim().is_empty()).then_some(("Regras próprias", custom)));
    for (title, body) in chosen {
        let rules: Vec<&str> = body
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter(|l| seen.insert(*l))
            .collect();
        if !rules.is_empty() {
            sections.push(format!("# {title}\n{}\n", rules.join("\n")));
        }
    }
    if sections.is_empty() {
        return Err(invalid(
            "Escolha ao menos um modelo ou escreva regras próprias.",
        ));
    }
    Ok(ToolOutput::Text(sections.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::{OptionValue, run_tool};

    fn ctx(original: &str) -> ToolCtx<'_> {
        ToolCtx::system(original)
    }

    fn with(spec: &ToolSpec, pairs: &[(&str, &str)]) -> OptionValues {
        let mut v = spec.default_values();
        for (k, val) in pairs {
            let value = match v.get(*k) {
                Some(OptionValue::Bool(_)) => OptionValue::Bool(*val == "true"),
                Some(OptionValue::Number(_)) => OptionValue::Number(val.parse().expect("número")),
                _ => OptionValue::Text((*val).into()),
            };
            v.insert((*k).into(), value);
        }
        v
    }

    fn variant(spec: &ToolSpec, id: &str) -> OptionValues {
        spec.values_for_variant(id).expect("variante existe")
    }

    fn run(spec: &ToolSpec, input: &str, values: &OptionValues) -> Result<ToolOutput, ToolError> {
        run_tool(spec, &ctx(input), input, values)
    }

    fn text(spec: &ToolSpec, input: &str, values: &OptionValues) -> String {
        match run(spec, input, values) {
            Ok(ToolOutput::Text(t)) => t,
            other => panic!("esperava texto, veio {other:?}"),
        }
    }

    fn info(spec: &ToolSpec, input: &str, values: &OptionValues) -> Vec<InfoRow> {
        match run(spec, input, values) {
            Ok(ToolOutput::Info(rows)) => rows,
            other => panic!("esperava info, veio {other:?}"),
        }
    }

    fn error(spec: &ToolSpec, input: &str, values: &OptionValues) -> String {
        match run(spec, input, values) {
            Err(e) => e.message(),
            other => panic!("esperava erro, veio {other:?}"),
        }
    }

    fn row<'r>(rows: &'r [InfoRow], label: &str) -> &'r str {
        rows.iter()
            .find(|r| r.label == label)
            .map(|r| r.value.as_str())
            .unwrap_or_else(|| panic!("sem linha {label}: {rows:?}"))
    }

    // --- registro ---------------------------------------------------------------------------

    #[test]
    fn registry_has_the_seventeen_tools_with_variants() {
        let ids: Vec<_> = TOOLS.iter().map(|t| t.id).collect();
        assert_eq!(
            ids,
            [
                "dev.codec",
                "dev.hash",
                "dev.json",
                "dev.yaml_json",
                "dev.xml",
                "dev.sql",
                "dev.html_css",
                "dev.regex",
                "dev.jwt",
                "dev.uuid",
                "dev.timestamp",
                "dev.password",
                "dev.base",
                "dev.url",
                "dev.cron",
                "dev.json_ts",
                "dev.gitignore"
            ]
        );
        // As sugestões de `detect` apontam para variantes que existem.
        for (sample, tool, variant) in [
            ("1700000000", "dev.timestamp", Some("to_date")),
            ("https://a.com/?utm_source=x", "dev.url", Some("clean")),
            ("0 9 * * 1", "dev.cron", None),
        ] {
            let s = crate::studio::suggest(sample).expect("sugestão");
            assert_eq!((s.tool, s.variant), (tool, variant));
            let spec = TOOLS.iter().find(|t| t.id == tool).expect("ferramenta");
            if let Some(v) = variant {
                assert!(spec.values_for_variant(v).is_some(), "{tool} {v}");
            }
        }
        for t in TOOLS {
            assert_eq!(t.category, Category::Dev);
            assert!(t.icon.chars().count() <= 3, "{}", t.id);
            for v in t.variants {
                assert!(t.values_for_variant(v.id).is_some());
            }
        }
        assert!(JSON.also_in.contains(&Category::Data));
        // A sugestão "Parece Base64 → Decodificar" abre a variante que decodifica.
        let s = crate::studio::suggest("SGVsbG8gZG8gRXN0w7pkaW8h").expect("base64");
        let values = CODEC
            .values_for_variant(s.variant.expect("variante"))
            .expect("variante do codec");
        assert_eq!(CODEC.text(&values, "direction"), "decode");
        assert_eq!(
            text(&CODEC, "SGVsbG8gZG8gRXN0w7pkaW8h", &values),
            "Hello do Estúdio!"
        );
    }

    // --- dev.codec --------------------------------------------------------------------------

    #[test]
    fn codec_roundtrip_all_formats() {
        let original = "Ação ✓ 123";
        for format in [
            "base64",
            "base64url",
            "base32",
            "url",
            "html",
            "hex",
            "binary",
            "unicode",
            "rot13",
        ] {
            let enc = with(&CODEC, &[("format", format), ("direction", "encode")]);
            let dec = with(&CODEC, &[("format", format), ("direction", "decode")]);
            let encoded = text(&CODEC, original, &enc);
            // HTML só troca `& < > " '`: este texto passa igual.
            if format != "html" {
                assert_ne!(encoded, original, "{format} não codificou");
            }
            assert_eq!(text(&CODEC, &encoded, &dec), original, "{format}");
        }
        for mode in ["component", "full", "form"] {
            let enc = with(&CODEC, &[("format", "url"), ("url_mode", mode)]);
            let dec = with(&CODEC, &[("format", "url"), ("direction", "decode")]);
            let encoded = text(&CODEC, "a b/c?d=é&e+f", &enc);
            assert_eq!(text(&CODEC, &encoded, &dec), "a b/c?d=é&e+f", "{mode}");
        }
        for sep in ["space", "none", "comma", "line"] {
            for format in ["hex", "binary"] {
                let enc = with(&CODEC, &[("format", format), ("separator", sep)]);
                let dec = with(&CODEC, &[("format", format), ("direction", "decode")]);
                let encoded = text(&CODEC, original, &enc);
                assert_eq!(text(&CODEC, &encoded, &dec), original, "{format} {sep}");
            }
        }
    }

    #[test]
    fn codec_known_outputs() {
        let enc = |format: &str| with(&CODEC, &[("format", format)]);
        assert_eq!(text(&CODEC, "foobar", &enc("base32")), "MZXW6YTBOI======");
        assert_eq!(
            text(&CODEC, "Aé 😀", &enc("hex")),
            "41 c3 a9 20 f0 9f 98 80"
        );
        assert_eq!(
            text(
                &CODEC,
                "A",
                &with(&CODEC, &[("format", "hex"), ("uppercase", "true")])
            ),
            "41"
        );
        assert_eq!(text(&CODEC, "A", &enc("binary")), "01000001");
        assert_eq!(
            text(&CODEC, "Aé 😀", &enc("unicode")),
            "A\\u00e9 \\ud83d\\ude00"
        );
        assert_eq!(
            text(
                &CODEC,
                "Aé 😀",
                &with(
                    &CODEC,
                    &[("format", "unicode"), ("unicode_style", "braces")]
                )
            ),
            "A\\u{e9} \\u{1f600}"
        );
        assert_eq!(
            text(&CODEC, "Olá & <ação> \"q\" 'x'", &enc("html")),
            "Olá &amp; &lt;ação&gt; &quot;q&quot; &#39;x&#39;"
        );
        assert_eq!(
            text(
                &CODEC,
                "á😀",
                &with(&CODEC, &[("format", "html"), ("html_ascii", "true")])
            ),
            "&#xE1;&#x1F600;"
        );
        assert_eq!(text(&CODEC, "a b+c", &enc("url")), "a%20b%2Bc");
        assert_eq!(
            text(
                &CODEC,
                "a b/c?",
                &with(&CODEC, &[("format", "url"), ("url_mode", "full")])
            ),
            "a%20b/c?"
        );
        assert_eq!(
            text(
                &CODEC,
                "a b+c",
                &with(&CODEC, &[("format", "url"), ("url_mode", "form")])
            ),
            "a+b%2Bc"
        );
        assert_eq!(text(&CODEC, "Olá", &enc("base64")), "T2zDoQ==");
        assert_eq!(text(&CODEC, "\u{fb}\u{ff}", &enc("base64url")), "w7vDvw==");
        assert_eq!(
            text(&CODEC, "\u{fb}\u{ff}", &variant(&CODEC, "base64url_encode")),
            "w7vDvw"
        );
        assert_eq!(text(&CODEC, "Uryyb", &enc("rot13")), "Hello");
        // Morse troca o acento pela letra base e marca o que não tem código.
        assert_eq!(
            text(&CODEC, "SOS ação 1?", &enc("morse")),
            "... --- ... / .- -.-. .- --- / .---- ..--.."
        );
        assert_eq!(text(&CODEC, "a✓b", &enc("morse")), ".- # -...");
        let dec_morse = with(&CODEC, &[("format", "morse"), ("direction", "decode")]);
        assert_eq!(
            text(&CODEC, "... --- ... / .- ......", &dec_morse),
            "SOS A#"
        );
        // Texto vazio vira vazio em qualquer formato.
        assert_eq!(text(&CODEC, "", &enc("base64")), "");
    }

    #[test]
    fn codec_decode_is_tolerant_and_reports_position() {
        let dec = |format: &str| with(&CODEC, &[("format", format), ("direction", "decode")]);
        // Base64 com quebras de linha e espaços.
        assert_eq!(text(&CODEC, "T2zD\n oQ==", &dec("base64")), "Olá");
        assert!(error(&CODEC, "não é base64!", &dec("base64")).contains("posição"));
        // Bytes que não são UTF-8: relatório com o hex, sem quebrar.
        let rows = info(&CODEC, "/w==", &dec("base64"));
        assert_eq!(row(&rows, "Hex"), "ff");
        assert!(error(&CODEC, "%ZZ", &dec("url")).contains("posição 1"));
        // `+` vira espaço só com a opção ligada (o padrão).
        assert_eq!(text(&CODEC, "a+b", &dec("url")), "a b");
        assert_eq!(
            text(
                &CODEC,
                "a+b",
                &with(
                    &CODEC,
                    &[
                        ("format", "url"),
                        ("direction", "decode"),
                        ("plus_space", "false")
                    ]
                )
            ),
            "a+b"
        );
        assert_eq!(
            text(
                &CODEC,
                "&eacute;&nbsp;&bogus;&#65;&#x1F600;&amp;",
                &dec("html")
            ),
            "é\u{a0}&bogus;A😀&"
        );
        let e = error(&CODEC, "41 zz", &dec("hex"));
        assert!(e.contains("posição 4"), "{e}");
        assert!(error(&CODEC, "abc", &dec("hex")).contains("ímpar"));
        assert!(error(&CODEC, "0101", &dec("binary")).contains("8"));
        assert_eq!(text(&CODEC, "0x41, 0x42", &dec("hex")), "AB");
        assert_eq!(text(&CODEC, "mzxw6ytboi", &dec("base32")), "foobar");
        assert!(error(&CODEC, "MZX1", &dec("base32")).contains("posição 4"));
        assert_eq!(text(&CODEC, "\\u{1F600} \\u00e9", &dec("unicode")), "😀 é");
        assert!(error(&CODEC, "\\ud83d sozinho", &dec("unicode")).contains("posição 1"));
        // Regressão: barra escapada não começa um escape.
        assert_eq!(text(&CODEC, "\\\\u0041", &dec("unicode")), "\\\\u0041");
        assert_eq!(text(&CODEC, "\\\\\\u0041", &dec("unicode")), "\\\\A");
    }

    // --- dev.hash ---------------------------------------------------------------------------

    #[test]
    fn hash_known_vectors() {
        assert_eq!(
            text(&HASH, "abc", &HASH.default_values()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            text(
                &HASH,
                "The quick brown fox jumps over the lazy dog",
                &with(&HASH, &[("hmac_key", "key")])
            ),
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
        assert_eq!(
            text(&HASH, "abc", &variant(&HASH, "md5")),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            text(&HASH, "abc", &variant(&HASH, "sha1")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert!(text(&HASH, "abc", &variant(&HASH, "sha384")).starts_with("cb00753f45a35e8b"));
        assert!(text(&HASH, "abc", &variant(&HASH, "sha512")).starts_with("ddaf35a193617aba"));
        assert_eq!(
            text(&HASH, "abc", &with(&HASH, &[("output", "base64")])),
            "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="
        );
        assert!(text(&HASH, "abc", &with(&HASH, &[("uppercase", "true")])).starts_with("BA7816BF"));
        // A quebra final pode ser ignorada (CRLF também).
        assert_eq!(
            text(
                &HASH,
                "abc\r\n",
                &with(&HASH, &[("ignore_final_newline", "true")])
            ),
            text(&HASH, "abc", &HASH.default_values())
        );
    }

    #[test]
    fn hash_report_compares_and_warns() {
        let rows = info(&HASH, "abc\n", &with(&HASH, &[("algorithm", "all")]));
        assert!(row(&rows, "MD5 (legado)").len() == 32);
        assert!(row(&rows, "SHA-512").len() == 128);
        assert!(row(&rows, "Aviso").contains("quebra de linha"));
        let rows = info(
            &HASH,
            "abc",
            &with(
                &HASH,
                &[(
                    "expected",
                    " BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD ",
                )],
            ),
        );
        assert!(row(&rows, "Comparação").starts_with("Confere"));
        let rows = info(&HASH, "abd", &with(&HASH, &[("expected", "ba7816bf")]));
        assert!(row(&rows, "Comparação").starts_with("Não confere"));
    }

    // --- dev.json ---------------------------------------------------------------------------

    #[test]
    fn json_invalid_reports_line_col() {
        let e = error(
            &JSON,
            "{\n  \"a\": 1,\n  \"b\": [1,\n}",
            &JSON.default_values(),
        );
        assert!(e.contains("linha 4, coluna 1"), "{e}");
        // Nada do conteúdo no erro.
        assert!(!e.contains("\"a\""));
    }

    #[test]
    fn json_format_minify_and_indent() {
        let src = "{\"b\":1,\"a\":[1,2,{\"ç\":\"\\u00e3\"}],\"n\":1.0e3}";
        assert_eq!(
            text(&JSON, src, &JSON.default_values()),
            "{\n  \"b\": 1,\n  \"a\": [\n    1,\n    2,\n    {\n      \"ç\": \"\\u00e3\"\n    }\n  ],\n  \"n\": 1.0e3\n}"
        );
        assert_eq!(
            text(&JSON, "{ \"a\" : [ 1 , 2 ] }", &variant(&JSON, "minify")),
            "{\"a\":[1,2]}"
        );
        assert_eq!(
            text(&JSON, "{\"a\":1}", &with(&JSON, &[("indent", "tab")])),
            "{\n\t\"a\": 1\n}"
        );
        assert_eq!(
            text(&JSON, "{\"a\":1}", &with(&JSON, &[("indent", "4")])),
            "{\n    \"a\": 1\n}"
        );
    }

    #[test]
    fn json_sort_keys_is_recursive_and_keeps_numbers() {
        let src = "{\"b\":1.0e2,\"a\":{\"z\":12345678901234567890,\"y\":[{\"d\":1,\"c\":2}]}}";
        let out = text(
            &JSON,
            src,
            &with(&JSON, &[("mode", "sort_keys"), ("indent", "none")]),
        );
        assert_eq!(
            out,
            "{\"a\":{\"y\":[{\"c\":2,\"d\":1}],\"z\":12345678901234567890},\"b\":1.0e2}"
        );
        let pretty = text(&JSON, src, &variant(&JSON, "sort_keys"));
        assert!(
            pretty.starts_with("{\n  \"a\": {\n    \"y\": ["),
            "{pretty}"
        );
        assert!(pretty.contains("1.0e2") && pretty.contains("12345678901234567890"));
    }

    #[test]
    fn json_validate_escape_unescape() {
        let rows = info(
            &JSON,
            "{\"a\":[1,{\"b\":null}],\"c\":true}",
            &variant(&JSON, "validate"),
        );
        assert_eq!(row(&rows, "Resultado"), "JSON válido");
        assert_eq!(row(&rows, "Chaves"), "3");
        assert_eq!(row(&rows, "Profundidade"), "3");
        let escaped = text(&JSON, "linha \"1\"\n\tção", &variant(&JSON, "escape"));
        assert_eq!(escaped, "\"linha \\\"1\\\"\\n\\tção\"");
        assert_eq!(
            text(
                &JSON,
                "ção",
                &with(&JSON, &[("mode", "escape"), ("escape_ascii", "true")])
            ),
            "\"\\u00e7\\u00e3o\""
        );
        assert_eq!(
            text(&JSON, &escaped, &variant(&JSON, "unescape")),
            "linha \"1\"\n\tção"
        );
        // Sem as aspas em volta também funciona.
        assert_eq!(text(&JSON, "a\\nb", &variant(&JSON, "unescape")), "a\nb");
        assert!(error(&JSON, "\"a\\q\"", &variant(&JSON, "unescape")).contains("coluna"));
    }

    // --- dev.yaml_json ----------------------------------------------------------------------

    #[test]
    fn yaml_json_both_ways() {
        let yaml = "a: &x 1\nb: *x\nno: no\ncod: '0123'\n";
        assert_eq!(
            text(&YAML_JSON, yaml, &YAML_JSON.default_values()),
            "{\n  \"a\": 1,\n  \"b\": 1,\n  \"no\": \"no\",\n  \"cod\": \"0123\"\n}"
        );
        assert_eq!(
            text(&YAML_JSON, "a: 1", &with(&YAML_JSON, &[("indent", "4")])),
            "{\n    \"a\": 1\n}"
        );
        assert_eq!(
            text(
                &YAML_JSON,
                "{\"a\":\"yes\",\"b\":[]}",
                &variant(&YAML_JSON, "to_yaml")
            ),
            "a: \"yes\"\nb: []\n"
        );
        assert!(error(&YAML_JSON, "a: [1,\nb: 2", &YAML_JSON.default_values()).contains("linha"));
    }

    // --- dev.xml ----------------------------------------------------------------------------

    #[test]
    fn xml_format_keeps_mixed_content_and_specials() {
        let src = "<?xml version=\"1.0\"?><r a=\"1\"><!-- c --><x>texto <b>misto</b></x><e/><![CDATA[<raw>]]><p xml:space=\"preserve\">  <q/>  </p></r>";
        assert_eq!(
            text(&XML, src, &XML.default_values()),
            "<?xml version=\"1.0\"?>\n<r a=\"1\">\n  <!-- c -->\n  <x>texto <b>misto</b></x>\n  <e/>\n  <![CDATA[<raw>]]>\n  <p xml:space=\"preserve\">  <q/>  </p>\n</r>"
        );
        assert_eq!(
            text(
                &XML,
                "<r>\n  <a>1</a>\n  <!-- c -->\n  <b/>\n</r>\n",
                &variant(&XML, "minify")
            ),
            "<r><a>1</a><b/></r>\n"
        );
        assert_eq!(
            text(
                &XML,
                "<r><a><b/></a></r>",
                &with(&XML, &[("indent", "tab")])
            ),
            "<r>\n\t<a>\n\t\t<b/>\n\t</a>\n</r>"
        );
        // CRLF da entrada vale para a saída.
        assert_eq!(
            text(&XML, "<r>\r\n<a/></r>\r\n", &XML.default_values()),
            "<r>\r\n  <a/>\r\n</r>\r\n"
        );
    }

    #[test]
    fn xml_validate_reports_position() {
        let rows = info(
            &XML,
            "<r><a x='1'/><b>t</b></r>",
            &variant(&XML, "validate"),
        );
        assert_eq!(row(&rows, "Resultado"), "XML bem-formado");
        assert_eq!(row(&rows, "Elementos"), "3");
        assert_eq!(row(&rows, "Profundidade"), "2");

        let e = error(&XML, "<r>\n  <x></r>", &variant(&XML, "validate"));
        assert!(e.contains("linha 2, coluna 6"), "{e}");
        assert!(e.contains("linha 2, coluna 3"), "{e}");
        let e = error(&XML, "<r>\n<a>", &XML.default_values());
        assert!(e.contains("linha 2, coluna 1"), "{e}");
        let e = error(&XML, "<r/><s/>", &XML.default_values());
        assert!(e.contains("raiz"), "{e}");
        let e = error(&XML, "<r a='1' a='2'/>", &XML.default_values());
        assert!(e.contains("linha 1"), "{e}");
        let e = error(&XML, "</r>", &XML.default_values());
        assert!(e.contains("linha 1, coluna 1"), "{e}");
        assert!(error(&XML, "", &XML.default_values()).contains("raiz"));
    }

    // --- dev.sql ----------------------------------------------------------------------------

    #[test]
    fn sql_format_and_minify() {
        let out = text(
            &SQL,
            "select a, count(*) as n from t where nome = 'São -- x' order by n desc",
            &SQL.default_values(),
        );
        assert!(out.contains("SELECT\n  a,"), "{out}");
        assert!(out.contains("'São -- x'"), "{out}");
        assert!(out.contains("\nFROM\n"), "{out}");
        let lower = text(
            &SQL,
            "SELECT a FROM t",
            &with(&SQL, &[("keywords", "lower")]),
        );
        assert!(lower.starts_with("select"), "{lower}");
        let wide = text(&SQL, "select a from t", &with(&SQL, &[("indent", "4")]));
        assert!(wide.contains("\n    a"), "{wide}");

        assert_eq!(
            text(
                &SQL,
                "SELECT a -- comentário\n, b /* bloco */\nFROM t\nWHERE x = 'a  b' AND y = \"c  d\"",
                &variant(&SQL, "minify")
            ),
            "SELECT a,b FROM t WHERE x='a  b' AND y=\"c  d\""
        );
        // Comentário de dica do MySQL fica; `- -1` não vira comentário.
        assert_eq!(
            text(
                &SQL,
                "SELECT /*! STRAIGHT_JOIN */ a - -1",
                &variant(&SQL, "minify")
            ),
            "SELECT /*! STRAIGHT_JOIN */ a - -1"
        );
        assert_eq!(
            text(&SQL, "SELECT $x$ a  -- b $x$", &variant(&SQL, "minify")),
            "SELECT $x$ a  -- b $x$"
        );
        // Entradas quebradas não derrubam o formatador.
        for bad in ["select 'abc", "((((", "select /* x", ")", "select ,,, from"] {
            let _ = run(&SQL, bad, &SQL.default_values());
            let _ = run(&SQL, bad, &variant(&SQL, "minify"));
        }
    }

    // --- dev.html_css -----------------------------------------------------------------------

    #[test]
    fn html_format_keeps_inline_and_raw_blocks() {
        let src = "<!DOCTYPE html><div><p>Oi   <b>você</b></p><pre>  manter\n  isso</pre><br><img src=a.png><ul><li>um</li><li>dois</li></ul><!-- nota --></div>";
        assert_eq!(
            text(&HTML_CSS, src, &HTML_CSS.default_values()),
            "<!DOCTYPE html>\n<div>\n  <p>Oi <b>você</b></p>\n  <pre>  manter\n  isso</pre>\n  <br><img src=a.png>\n  <ul>\n    <li>um</li>\n    <li>dois</li>\n  </ul>\n  <!-- nota -->\n</div>"
        );
        let script = "<script>if (a < b) {\n  x();\n}</script>";
        assert_eq!(text(&HTML_CSS, script, &HTML_CSS.default_values()), script);
    }

    #[test]
    fn html_minify_collapses_spaces_but_not_pre() {
        let src = "<div>\n  <!-- tira -->\n  <p>  Oi   <b>você</b> <i>e</i>  </p>\n  <pre>  a\n  b</pre>\n</div>\n";
        assert_eq!(
            text(&HTML_CSS, src, &variant(&HTML_CSS, "html_minify")),
            "<div><p>Oi <b>você</b> <i>e</i></p><pre>  a\n  b</pre></div>"
        );
    }

    #[test]
    fn css_format_and_minify() {
        let src = "a{color:red;background:url(\"a;b.png\")}@media (max-width:600px){a:hover,b>i{color:blue}}";
        assert_eq!(
            text(&HTML_CSS, src, &variant(&HTML_CSS, "css_format")),
            "a {\n  color: red;\n  background: url(\"a;b.png\");\n}\n\n@media (max-width:600px) {\n  a:hover,b>i {\n    color: blue;\n  }\n}\n"
        );
        assert_eq!(
            text(
                &HTML_CSS,
                "/* tira */\n/*! fica */\na , b > i {\n  content: \"  x  \";\n  margin: calc(1px + 2px);\n}\n",
                &variant(&HTML_CSS, "css_minify")
            ),
            "/*! fica */a,b>i{content:\"  x  \";margin:calc(1px + 2px)}"
        );
    }

    // --- dev.regex --------------------------------------------------------------------------

    #[test]
    fn regex_info_lists_groups() {
        let values = with(&REGEX, &[("pattern", r"(?<ano>\d{4})-(\d{2})")]);
        let rows = info(&REGEX, "venc 2025-03 e 2026-12; ç 2024-1", &values);
        assert_eq!(row(&rows, "Ocorrências"), "2");
        assert_eq!(row(&rows, "1 · caracteres 6–12"), "2025-03");
        assert_eq!(row(&rows, "1 · <ano>"), "2025");
        assert_eq!(row(&rows, "1 · $2"), "03");
        assert_eq!(row(&rows, "2 · caracteres 16–22"), "2026-12");
    }

    #[test]
    fn regex_flags_replace_and_errors() {
        let values = with(
            &REGEX,
            &[
                ("pattern", r"(\d{4})-(\d{2})"),
                ("replace", "true"),
                ("replacement", "$2/$1"),
            ],
        );
        assert_eq!(text(&REGEX, "em 2025-03 ok", &values), "em 03/2025 ok");
        let ci = with(
            &REGEX,
            &[
                ("pattern", "^abc$"),
                ("case_insensitive", "true"),
                ("multiline", "true"),
            ],
        );
        assert_eq!(row(&info(&REGEX, "x\nABC\ny", &ci), "Ocorrências"), "1");
        let e = error(&REGEX, "a", &with(&REGEX, &[("pattern", "(a")]));
        assert!(e.contains("coluna"), "{e}");
        let e = error(&REGEX, "a", &with(&REGEX, &[("pattern", "a(?=b)")]));
        assert!(e.contains("lookaround"), "{e}");
        let e = error(&REGEX, "aa", &with(&REGEX, &[("pattern", r"(a)\1")]));
        assert!(e.contains("retrovisor"), "{e}");
        // Sem padrão: relatório pedindo a expressão, sem erro.
        assert!(!info(&REGEX, "abc", &REGEX.default_values()).is_empty());
    }

    // --- dev.jwt ----------------------------------------------------------------------------

    fn b64url(s: &str) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s)
    }

    #[test]
    fn jwt_shows_exp_in_local_time_without_verifying() {
        let token = format!(
            "Bearer {}.{}.c2ln",
            b64url("{\"alg\":\"HS256\",\"typ\":\"JWT\"}"),
            b64url("{\"sub\":\"1\",\"name\":\"Ação\",\"exp\":1733356800}")
        );
        let ctx = ToolCtx {
            now_unix: || 1_764_892_800, // 2025-12-05
            utc_offset: |_| -3 * 3600,
            ..ToolCtx::system(&token)
        };
        let Ok(ToolOutput::Info(rows)) = run_tool(&JWT, &ctx, &token, &JWT.default_values()) else {
            panic!("esperava info");
        };
        assert!(row(&rows, "Assinatura").contains("assinatura não verificada"));
        assert_eq!(row(&rows, "Algoritmo"), "HS256");
        let exp = row(&rows, "Expira em (exp)");
        assert!(
            exp.contains("4 de dezembro de 2024, 21:00:00 (UTC-03:00)"),
            "{exp}"
        );
        assert!(exp.contains("há 1 ano"), "{exp}");
        assert_eq!(row(&rows, "Situação"), "Expirado");
        assert!(row(&rows, "Conteúdo").contains("\"name\": \"Ação\""));
        assert_eq!(row(&rows, "Assunto (sub)"), "1");
    }

    #[test]
    fn jwt_verifies_hmac_and_rejects_bad_shapes() {
        use hmac::Mac as _;
        let signing = format!(
            "{}.{}",
            b64url("{\"alg\":\"HS256\"}"),
            b64url("{\"sub\":\"x\"}")
        );
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(b"segredo").expect("chave");
        mac.update(signing.as_bytes());
        let sig = {
            use base64::Engine as _;
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
        };
        let token = format!("{signing}.{sig}");
        let ok = info(&JWT, &token, &with(&JWT, &[("secret", "segredo")]));
        assert!(row(&ok, "Assinatura").starts_with("Válida"), "{ok:?}");
        let bad = info(&JWT, &token, &with(&JWT, &[("secret", "outro")]));
        assert!(
            row(&bad, "Assinatura").starts_with("Não confere"),
            "{bad:?}"
        );

        let e = error(&JWT, "abc.def", &JWT.default_values());
        assert!(e.contains("3 partes") && e.contains("2"), "{e}");
        let e = error(&JWT, "@@.e30.x", &JWT.default_values());
        assert!(e.contains("cabeçalho"), "{e}");
        // Regressão: caractere multibyte cruzando o byte 7 não pode derrubar a janela.
        let e = error(&JWT, "abcdefé.x.y", &JWT.default_values());
        assert!(e.contains("cabeçalho"), "{e}");
        assert!(error(&JWT, "bearer abc.def", &JWT.default_values()).contains("3 partes"));
    }

    #[test]
    fn deep_markup_is_an_error_not_a_crash() {
        let html = "<div>".repeat(100_000);
        assert!(error(&HTML_CSS, &html, &HTML_CSS.default_values()).contains("256"));
        assert!(error(&HTML_CSS, &html, &variant(&HTML_CSS, "html_minify")).contains("256"));
        let xml = format!("{}{}", "<a>".repeat(100_000), "</a>".repeat(100_000));
        assert!(error(&XML, &xml, &XML.default_values()).contains("256"));
        // 200 níveis ainda formatam.
        let ok = format!("{}{}", "<a>".repeat(200), "</a>".repeat(200));
        assert!(run(&XML, &ok, &XML.default_values()).is_ok());
        let ok = format!("{}{}", "<div>".repeat(200), "</div>".repeat(200));
        assert!(run(&HTML_CSS, &ok, &HTML_CSS.default_values()).is_ok());
    }

    // --- Task 7 -----------------------------------------------------------------------------

    /// Relógio parado em 2023-11-14T22:13:20Z (terça-feira) e fuso UTC.
    fn fixed(original: &str) -> ToolCtx<'_> {
        ToolCtx {
            now_unix: || 1_700_000_000,
            utc_offset: |_| 0,
            ..ToolCtx::system(original)
        }
    }

    fn run_fixed(
        spec: &ToolSpec,
        input: &str,
        values: &OptionValues,
    ) -> Result<ToolOutput, ToolError> {
        run_tool(spec, &fixed(input), input, values)
    }

    fn text_fixed(spec: &ToolSpec, input: &str, values: &OptionValues) -> String {
        match run_fixed(spec, input, values) {
            Ok(ToolOutput::Text(t)) => t,
            other => panic!("esperava texto, veio {other:?}"),
        }
    }

    fn info_fixed(spec: &ToolSpec, input: &str, values: &OptionValues) -> Vec<InfoRow> {
        match run_fixed(spec, input, values) {
            Ok(ToolOutput::Info(rows)) => rows,
            other => panic!("esperava info, veio {other:?}"),
        }
    }

    fn error_fixed(spec: &ToolSpec, input: &str, values: &OptionValues) -> String {
        match run_fixed(spec, input, values) {
            Err(e) => e.message(),
            other => panic!("esperava erro, veio {other:?}"),
        }
    }

    #[test]
    fn uuid_v7_is_time_ordered_and_versioned() {
        let out = text_fixed(&UUID, "", &with(&UUID, &[("kind", "v7"), ("count", "300")]));
        let ids: Vec<&str> = out.lines().collect();
        assert_eq!(ids.len(), 300);
        for id in &ids {
            assert_eq!(id.len(), 36, "{id}");
            // 48 bits de milissegundos: 1_700_000_000_000 = 0x018bcfe56800.
            assert!(id.starts_with("018bcfe5-6800-7"), "{id}");
            assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"), "{id}");
        }
        // Crescentes dentro do mesmo milissegundo.
        assert!(ids.windows(2).all(|w| w[0] < w[1]));

        let v4 = text(&UUID, "", &variant(&UUID, "v4"));
        assert_eq!(v4.len(), 36);
        assert_eq!(&v4[14..15], "4");
        assert!(matches!(&v4[19..20], "8" | "9" | "a" | "b"), "{v4}");
        let styled = text(
            &UUID,
            "",
            &with(
                &UUID,
                &[("upper", "true"), ("hyphens", "false"), ("braces", "true")],
            ),
        );
        assert_eq!(styled.len(), 34, "{styled}");
        assert!(styled.starts_with('{') && styled.ends_with('}'));
        assert!(!styled.contains('-'));
        assert!(!styled.chars().any(|c| c.is_ascii_lowercase()));
        // Quantidade presa à faixa 1–1000.
        let many = text(&UUID, "", &with(&UUID, &[("count", "5000")]));
        assert_eq!(many.lines().count(), 1000);
    }

    #[test]
    fn nanoid_uses_url_alphabet_and_length() {
        let alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-";
        let default = text(&UUID, "", &variant(&UUID, "nanoid"));
        assert_eq!(default.chars().count(), 21);
        let out = text(
            &UUID,
            "",
            &with(
                &UUID,
                &[("kind", "nanoid"), ("length", "10"), ("count", "50")],
            ),
        );
        let ids: Vec<&str> = out.lines().collect();
        assert_eq!(ids.len(), 50);
        for id in &ids {
            assert_eq!(id.len(), 10);
            assert!(id.chars().all(|c| alphabet.contains(c)), "{id}");
        }
        // 50 ids de 60 bits: repetição seria um defeito do gerador.
        let unique: std::collections::BTreeSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), 50);
    }

    #[test]
    fn timestamp_ms_and_s_are_detected() {
        let to_date = variant(&TIMESTAMP, "to_date");
        assert_eq!(
            text_fixed(
                &TIMESTAMP,
                "1700000000\n1700000000123\n\n1700000000123456\n",
                &to_date
            ),
            "2023-11-14T22:13:20Z\n2023-11-14T22:13:20.123Z\n\n2023-11-14T22:13:20.123456Z\n"
        );
        // Vazio: agora.
        assert_eq!(text_fixed(&TIMESTAMP, "", &to_date), "2023-11-14T22:13:20Z");
        let long = with(&TIMESTAMP, &[("direction", "to_date"), ("format", "long")]);
        assert_eq!(
            text_fixed(&TIMESTAMP, "1700000000", &long),
            "terça-feira, 14 de novembro de 2023, 22:13:20 (UTC+00:00)"
        );
        // Unidade forçada: 13 dígitos lidos como segundos passam do ano 9999.
        let secs = with(&TIMESTAMP, &[("direction", "to_date"), ("unit", "s")]);
        assert!(error_fixed(&TIMESTAMP, "1700000000123", &secs).contains("Linha 1"));

        let to_unix = variant(&TIMESTAMP, "to_unix");
        assert_eq!(
            text_fixed(
                &TIMESTAMP,
                "2023-11-14T22:13:20Z\n14/11/2023 22:13",
                &to_unix
            ),
            "1700000000\n1699999980"
        );
        assert_eq!(text_fixed(&TIMESTAMP, "  ", &to_unix), "1700000000");
        let ms = with(&TIMESTAMP, &[("direction", "to_unix"), ("unit", "ms")]);
        assert_eq!(
            text_fixed(&TIMESTAMP, "2023-11-14T22:13:20Z", &ms),
            "1700000000000"
        );
        let e = error_fixed(&TIMESTAMP, "ok\nontem", &to_date);
        assert!(e.starts_with("Linha 1"), "{e}");
        let e = error_fixed(&TIMESTAMP, "2023-11-14\nontem", &to_unix);
        assert!(e.starts_with("Linha 2"), "{e}");
    }

    #[test]
    fn password_respects_classes_and_lookalikes() {
        let values = with(
            &PASSWORD,
            &[("length", "6"), ("count", "100"), ("lookalikes", "true")],
        );
        let out = text(&PASSWORD, "", &values);
        assert_eq!(out.lines().count(), 100);
        for p in out.lines() {
            assert_eq!(p.chars().count(), 6);
            assert!(p.chars().any(|c| c.is_ascii_lowercase()), "{p}");
            assert!(p.chars().any(|c| c.is_ascii_uppercase()), "{p}");
            assert!(p.chars().any(|c| c.is_ascii_digit()), "{p}");
            assert!(p.chars().any(|c| !c.is_ascii_alphanumeric()), "{p}");
            assert!(!p.contains(['I', 'l', '1', 'O', '0']), "{p}");
        }
        let digits = with(
            &PASSWORD,
            &[
                ("lower", "false"),
                ("upper", "false"),
                ("symbols", "false"),
                ("length", "12"),
            ],
        );
        let p = text(&PASSWORD, "", &digits);
        assert!(
            p.len() == 12 && p.bytes().all(|b| b.is_ascii_digit()),
            "{p}"
        );
        let none = with(
            &PASSWORD,
            &[
                ("lower", "false"),
                ("upper", "false"),
                ("digits", "false"),
                ("symbols", "false"),
            ],
        );
        assert!(error(&PASSWORD, "", &none).contains("ao menos"));

        let s = text(&PASSWORD, "", &variant(&PASSWORD, "string"));
        assert_eq!(s.len(), 32);
        assert!(s.bytes().all(|b| b.is_ascii_alphanumeric()), "{s}");
        let hex = with(&PASSWORD, &[("kind", "string"), ("charset", "hex")]);
        let h = text(&PASSWORD, "", &hex);
        assert!(
            h.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
    }

    #[test]
    fn base_handles_prefixes_and_big_numbers() {
        let dec = with(&BASE, &[("from", "10"), ("to", "10")]);
        assert_eq!(
            text(&BASE, "0xff\n0b1010\n0o17\n1_000\n\n-0x10", &dec),
            "255\n10\n15\n1000\n\n-16"
        );
        // Padrão: decimal → hexadecimal.
        assert_eq!(
            text(&BASE, "255\n-255\n0", &BASE.default_values()),
            "ff\n-ff\n0"
        );
        let upper = with(&BASE, &[("upper", "true"), ("prefix", "true")]);
        assert_eq!(text(&BASE, "255", &upper), "0xFF");
        // 2^132 tem 40 dígitos e passa de u128: a conversão é exata mesmo assim.
        let big = "5444517870735015415413993718908291383296";
        let hex = format!("1{}", "0".repeat(33));
        assert_eq!(text(&BASE, big, &BASE.default_values()), hex);
        let back = with(&BASE, &[("from", "16"), ("to", "10")]);
        assert_eq!(text(&BASE, &hex, &back), big);
        // Em base 16, `0b1` é o número 0xB1, não um prefixo binário.
        let hex_to_bin = with(&BASE, &[("from", "16"), ("to", "2")]);
        assert_eq!(text(&BASE, "0b1\n0xB1", &hex_to_bin), "10110001\n10110001");
        assert_eq!(
            text(&BASE, "z", &with(&BASE, &[("from", "36"), ("to", "10")])),
            "35"
        );
        let e = error(&BASE, "1\n102", &with(&BASE, &[("from", "2")]));
        assert!(e.contains("Linha 2") && e.contains("base 2"), "{e}");
        assert!(error(&BASE, "1.5", &dec).contains("Linha 1"));
    }

    #[test]
    fn url_clean_removes_tracking_only() {
        let clean = variant(&URL, "clean");
        assert_eq!(
            text(
                &URL,
                "https://example.com/busca?utm_source=x&q=rust&fbclid=1&gclid=2&UTM_Medium=y#topo\n\
                 https://example.com/a?utm_campaign=z\n\nhttps://example.com/sem",
                &clean
            ),
            "https://example.com/busca?q=rust#topo\nhttps://example.com/a\n\nhttps://example.com/sem"
        );
        // Credenciais saem por padrão; tirar tudo e o fragmento são opções.
        assert_eq!(
            text(&URL, "https://eu:pw@example.com:8080/a?id=7&si=x#s", &clean),
            "https://example.com:8080/a?id=7#s"
        );
        let all = with(
            &URL,
            &[
                ("mode", "clean"),
                ("all_params", "true"),
                ("fragment", "true"),
            ],
        );
        assert_eq!(
            text(&URL, "https://example.com/a?id=7#s", &all),
            "https://example.com/a"
        );
        let extra = with(&URL, &[("mode", "clean"), ("extra", "ref, sessao")]);
        assert_eq!(
            text(&URL, "https://example.com/?ref=a&sessao=b&id=1", &extra),
            "https://example.com/?id=1"
        );
        let unwrap = with(&URL, &[("mode", "clean"), ("unwrap", "true")]);
        assert_eq!(
            text(
                &URL,
                "https://www.google.com/url?q=https%3A%2F%2Fexample.com%2Fa%3Futm_source%3Dx%26id%3D1&sa=D",
                &unwrap
            ),
            "https://example.com/a?id=1"
        );
        assert!(error(&URL, "isto não é url", &clean).contains("Linha 1"));

        let rows = info(
            &URL,
            "https://eu:pw@Example.com:8080/a/b%20c?utm_source=x&q=a+b#sec",
            &variant(&URL, "parse"),
        );
        assert_eq!(row(&rows, "Esquema"), "https");
        assert_eq!(row(&rows, "Host"), "example.com");
        assert_eq!(row(&rows, "Porta"), "8080");
        assert_eq!(row(&rows, "Caminho"), "/a/b c");
        assert_eq!(row(&rows, "Usuário"), "eu (com senha)");
        assert_eq!(row(&rows, "q"), "a b");
        assert_eq!(row(&rows, "utm_source"), "x (rastreio)");
        assert_eq!(row(&rows, "Fragmento"), "sec");
        assert_eq!(
            row(&rows, "Link limpo"),
            "https://example.com:8080/a/b%20c?q=a+b#sec"
        );
        let rows = info(&URL, "example.com/a?x=1", &variant(&URL, "parse"));
        assert_eq!(row(&rows, "Esquema"), "https (presumido)");
    }

    #[test]
    fn cron_explains_in_portuguese() {
        let rows = info_fixed(&CRON, "0 9 * * 1", &CRON.default_values());
        assert_eq!(row(&rows, "Descrição"), "Às 09:00, toda segunda-feira.");
        // Agora é terça, 14/11/2023 22:13 (UTC): a próxima segunda é dia 20.
        let next = row(&rows, "Próximas execuções");
        assert!(
            next.starts_with("segunda-feira, 20/11/2023 09:00\nsegunda-feira, 27/11/2023 09:00"),
            "{next}"
        );
        assert_eq!(next.lines().count(), 5);

        let cases = [
            (
                "*/15 9-18 * * 1-5",
                "A cada 15 minutos, das 09:00 às 18:59, de segunda a sexta-feira.",
            ),
            ("@daily", "Às 00:00, todo dia."),
            ("30 2 * * sun", "Às 02:30, todo domingo."),
            ("0 0 1,15 * *", "Às 00:00, nos dias 1 e 15 do mês."),
            ("0 */6 * * *", "No minuto 00, a cada 6 horas, todo dia."),
            ("5 * * * *", "No minuto 05 de cada hora, todo dia."),
            ("* * * * *", "A cada minuto, todo dia."),
            (
                "0 12 * jan,jul *",
                "Às 12:00, todo dia, em janeiro e julho.",
            ),
            ("0 8,18 * * *", "Às 08:00 e 18:00, todo dia."),
        ];
        for (expr, expected) in cases {
            let rows = info_fixed(&CRON, expr, &CRON.default_values());
            assert_eq!(row(&rows, "Descrição"), expected, "{expr}");
        }
        let rows = info_fixed(&CRON, "0 0 31 2 *", &CRON.default_values());
        assert!(row(&rows, "Próximas execuções").starts_with("Nunca"));
        let rows = info_fixed(&CRON, "0 0 1 * 1", &CRON.default_values());
        assert!(row(&rows, "Atenção").contains("qualquer um"));

        let e = error_fixed(&CRON, "0 25 * * *", &CRON.default_values());
        assert!(e.contains("hora") && e.contains("0–23"), "{e}");
        let e = error_fixed(&CRON, "0 0 * * 8 x", &CRON.default_values());
        assert!(e.contains("dia da semana"), "{e}");
        let e = error_fixed(&CRON, "0 9 *", &CRON.default_values());
        assert!(e.contains("5 campos"), "{e}");
    }

    #[test]
    fn json_ts_nested_arrays_and_optional_null() {
        let input = r#"{"id":1,"nome-completo":"x","tags":["a"],"end":{"rua":"r","cep":null},
            "itens":[{"a":1},{"a":2,"b":"x"}],"m":[[1,2],[3]],"vazio":[],"mix":[1,"a",null]}"#;
        let out = text(&JSON_TS, input, &JSON_TS.default_values());
        assert_eq!(
            out,
            "export interface Root {\n  id: number;\n  \"nome-completo\": string;\n  \
             tags: string[];\n  end: End;\n  itens: ItensItem[];\n  m: number[][];\n  \
             vazio: unknown[];\n  mix: (number | string | null)[];\n}\n\n\
             export interface End {\n  rua: string;\n  cep: null;\n}\n\n\
             export interface ItensItem {\n  a: number;\n  b?: string;\n}\n"
        );
        let typed = with(
            &JSON_TS,
            &[("root", "Pedido"), ("style", "type"), ("export", "false")],
        );
        assert_eq!(
            text(&JSON_TS, r#"[{"x":true},null]"#, &typed),
            "type Pedido = (PedidoItem | null)[];\n\ntype PedidoItem = {\n  x: boolean;\n};\n"
        );
        assert_eq!(
            text(&JSON_TS, "\"oi\"", &JSON_TS.default_values()),
            "export type Root = string;\n"
        );
        assert!(error(&JSON_TS, "{\"a\":", &JSON_TS.default_values()).contains("linha"));
    }

    #[test]
    fn gitignore_joins_templates_without_repeating_rules() {
        let values = with(&GITIGNORE, &[("rust", "true"), ("linux", "true")]);
        let out = text(&GITIGNORE, "", &values);
        assert!(out.starts_with("# Rust\ntarget/\n"), "{out}");
        assert!(out.contains("\n\n# Linux\n*~\n"), "{out}");
        let both = with(
            &GITIGNORE,
            &[
                ("node", "true"),
                ("python", "true"),
                ("custom", "segredos/\n.env"),
            ],
        );
        let out = text(&GITIGNORE, "", &both);
        let rules: Vec<&str> = out
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        let unique: std::collections::BTreeSet<_> = rules.iter().collect();
        assert_eq!(unique.len(), rules.len(), "{out}");
        assert!(out.contains("# Regras próprias\nsegredos/"), "{out}");
        assert!(error(&GITIGNORE, "", &GITIGNORE.default_values()).contains("modelo"));
        // Todo modelo de fábrica rende ao menos uma regra.
        for (key, _, _) in GITIGNORE_TEMPLATES {
            let out = text(&GITIGNORE, "", &with(&GITIGNORE, &[(*key, "true")]));
            assert!(out.lines().count() >= 2, "{key}");
        }
    }
}
