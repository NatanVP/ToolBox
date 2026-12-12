//! Frases prontas (`[[snippets]]`): o modelo e a expansão dos campos, sem E/S.
//!
//! Campos: `{data}`, `{data:FORMATO}` (`dd`, `mm`, `aaaa`, `HH`, `MM`), `{hora}`,
//! `{clipboard}`, `{seleção}`/`{selecao}` e `{perguntar:rótulo}`. `{{` e `}}` são chaves
//! literais; o que não é campo fica como está. A expansão é de uma passada: chaves que vêm do
//! clipboard, da seleção ou de uma resposta nunca viram campo.

use serde::{Deserialize, Serialize};

use crate::transform::civil_from_days;

/// Maior nome de frase, em bytes.
pub const NAME_MAX: usize = 128;
/// Maior texto salvo de uma frase.
pub const TEXT_MAX_BYTES: usize = 64 * 1024;
pub const MAX_SNIPPETS: usize = 200;
/// Corte de `{clipboard}`, `{seleção}` e de cada resposta.
pub const FIELD_MAX_BYTES: usize = 1024 * 1024;
/// Corte do resultado inteiro (um campo repetido muitas vezes não estoura a memória).
pub const OUTPUT_MAX_BYTES: usize = 2 * FIELD_MAX_BYTES;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snippet {
    pub name: String,
    pub text: String,
}

/// Valores dos campos. `Debug` só com tamanhos: nada do usuário vai para o log.
#[derive(Clone, Default)]
pub struct SnippetCtx {
    /// Agora, em segundos Unix.
    pub unix: i64,
    /// Deslocamento local em segundos.
    pub utc_offset: i32,
    pub clipboard: Option<String>,
    pub selection: Option<String>,
    /// Uma resposta por rótulo de [`ask_labels`], na mesma ordem.
    pub answers: Vec<String>,
}

impl std::fmt::Debug for SnippetCtx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnippetCtx")
            .field("answers", &self.answers.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expansion {
    Ready(String),
    /// Faltam respostas: os rótulos dos `{perguntar:…}`, sem repetição e em ordem.
    NeedsInput(Vec<String>),
}

/// O que a frase pede de fora, para só ler o clipboard e a seleção quando usados.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Needs {
    pub clipboard: bool,
    pub selection: bool,
}

enum Part<'a> {
    Literal(&'a str),
    /// O miolo de `{…}`.
    Field(&'a str),
}

fn parts(text: &str) -> Vec<Part<'_>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        out.push(Part::Literal(&rest[..at]));
        let tail = &rest[at..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push(Part::Literal(&tail[..1]));
            rest = &tail[2..];
            continue;
        }
        let end = tail
            .starts_with('{')
            .then(|| tail[1..].find(['{', '}']))
            .flatten()
            .filter(|&end| tail[1 + end..].starts_with('}'));
        match end {
            Some(end) => {
                out.push(Part::Field(&tail[1..1 + end]));
                rest = &tail[end + 2..];
            }
            // Chave solta: texto comum.
            None => {
                out.push(Part::Literal(&tail[..1]));
                rest = &tail[1..];
            }
        }
    }
    out.push(Part::Literal(rest));
    out
}

fn ask_label(field: &str) -> Option<&str> {
    let label = field.strip_prefix("perguntar:")?.trim();
    (!label.is_empty()).then_some(label)
}

pub fn ask_labels(text: &str) -> Vec<String> {
    let mut labels: Vec<String> = Vec::new();
    for part in parts(text) {
        if let Part::Field(field) = part
            && let Some(label) = ask_label(field)
            && !labels.iter().any(|l| l == label)
        {
            labels.push(label.to_owned());
        }
    }
    labels
}

pub fn needs(text: &str) -> Needs {
    let mut needs = Needs::default();
    for part in parts(text) {
        match part {
            Part::Field("clipboard") => needs.clipboard = true,
            Part::Field("seleção" | "selecao") => needs.selection = true,
            _ => {}
        }
    }
    needs
}

fn format_date(format: &str, unix: i64, offset: i32) -> String {
    let local = unix.saturating_add(i64::from(offset));
    let (year, month, day) = civil_from_days(local.div_euclid(86_400));
    let seconds = local.rem_euclid(86_400);
    let tokens = [
        ("aaaa", format!("{year:04}")),
        ("dd", format!("{day:02}")),
        ("mm", format!("{month:02}")),
        ("HH", format!("{:02}", seconds / 3600)),
        ("MM", format!("{:02}", seconds % 3600 / 60)),
    ];
    let mut out = String::new();
    let mut rest = format;
    while let Some(c) = rest.chars().next() {
        match tokens.iter().find(|(token, _)| rest.starts_with(token)) {
            Some((token, value)) => {
                out.push_str(value);
                rest = &rest[token.len()..];
            }
            None => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

/// Os primeiros `max` bytes, cortados numa fronteira de caractere.
fn truncate(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub fn expand(text: &str, ctx: &SnippetCtx) -> Expansion {
    let labels = ask_labels(text);
    if ctx.answers.len() < labels.len() {
        return Expansion::NeedsInput(labels);
    }
    let field_value = |value: &Option<String>| {
        truncate(value.as_deref().unwrap_or_default(), FIELD_MAX_BYTES).to_owned()
    };
    let mut out = String::new();
    for part in parts(text) {
        let piece = match part {
            Part::Literal(s) => s.to_owned(),
            Part::Field("data") => format_date("dd/mm/aaaa", ctx.unix, ctx.utc_offset),
            Part::Field("hora") => format_date("HH:MM", ctx.unix, ctx.utc_offset),
            Part::Field("clipboard") => field_value(&ctx.clipboard),
            Part::Field("seleção" | "selecao") => field_value(&ctx.selection),
            Part::Field(field) => {
                let answer = ask_label(field)
                    .and_then(|label| labels.iter().position(|l| l == label))
                    .and_then(|i| ctx.answers.get(i));
                if let Some(format) = field.strip_prefix("data:") {
                    format_date(format, ctx.unix, ctx.utc_offset)
                } else if let Some(answer) = answer {
                    truncate(answer, FIELD_MAX_BYTES).to_owned()
                } else {
                    format!("{{{field}}}")
                }
            }
        };
        out.push_str(truncate(&piece, OUTPUT_MAX_BYTES - out.len()));
    }
    Expansion::Ready(out)
}

/// Erros de configuração das frases; citam só o nome, nunca o texto.
pub fn validate(snippets: &[Snippet]) -> Vec<String> {
    let mut errors = Vec::new();
    if snippets.len() > MAX_SNIPPETS {
        errors.push(format!("snippets: no máximo {MAX_SNIPPETS} frases"));
    }
    let mut names = std::collections::BTreeSet::new();
    for (i, snippet) in snippets.iter().enumerate() {
        let n = i + 1;
        let name = &snippet.name;
        if name.trim().is_empty() || name.len() > NAME_MAX || name.chars().any(char::is_control) {
            errors.push(format!(
                "snippets: a frase {n} precisa de um nome de até {NAME_MAX} bytes, sem controles"
            ));
        } else if !names.insert(name.as_str()) {
            errors.push(format!("snippets: nome repetido na frase {n}"));
        }
        if snippet.text.len() > TEXT_MAX_BYTES {
            errors.push(format!(
                "snippets: o texto da frase {n} passa de {TEXT_MAX_BYTES} bytes"
            ));
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 07/12/2026 14:05:09 UTC.
    const NOW: i64 = 1_796_652_309;

    fn ctx() -> SnippetCtx {
        SnippetCtx {
            unix: NOW,
            utc_offset: 0,
            ..SnippetCtx::default()
        }
    }

    fn ready(text: &str, ctx: &SnippetCtx) -> String {
        match expand(text, ctx) {
            Expansion::Ready(out) => out,
            other => panic!("esperava Ready: {other:?}"),
        }
    }

    #[test]
    fn expand_date_time_formats() {
        assert_eq!(ready("{data} {hora}", &ctx()), "07/12/2026 14:05");
        assert_eq!(ready("{data:aaaa-mm-dd HH.MM}", &ctx()), "2026-12-07 14.05");
        let br = SnippetCtx {
            utc_offset: -3 * 3600,
            ..ctx()
        };
        assert_eq!(ready("{hora}", &br), "11:05");
    }

    #[test]
    fn expand_clipboard_and_selection() {
        let c = SnippetCtx {
            clipboard: Some("{data}".into()),
            selection: Some("sel".into()),
            ..ctx()
        };
        // O conteúdo copiado nunca é expandido de novo.
        assert_eq!(
            ready("{clipboard}|{seleção}|{selecao}", &c),
            "{data}|sel|sel"
        );
        let needs = needs("a {clipboard} {selecao}");
        assert!(needs.clipboard && needs.selection);
        let none = super::needs("{{clipboard}} {data}");
        assert!(!none.clipboard && !none.selection);
    }

    #[test]
    fn ask_fields_collected_in_order() {
        let text = "{perguntar:Nome} {perguntar:Cidade} {perguntar:Nome}";
        let labels = vec!["Nome".to_owned(), "Cidade".to_owned()];
        assert_eq!(ask_labels(text), labels);
        assert_eq!(expand(text, &ctx()), Expansion::NeedsInput(labels.clone()));
        let c = SnippetCtx {
            answers: vec!["Ana".into(), "Recife".into()],
            ..ctx()
        };
        assert_eq!(ready(text, &c), "Ana Recife Ana");
    }

    #[test]
    fn literal_braces() {
        assert_eq!(ready("{{data}} }} {{", &ctx()), "{data} } {");
    }

    #[test]
    fn unknown_field_left_as_is() {
        for text in ["{nada}", "{perguntar:}", "{data", "fim }", "{ {data:x} }"] {
            let out = ready(text, &ctx());
            if text == "{ {data:x} }" {
                assert_eq!(out, "{ x }");
            } else {
                assert_eq!(out, text);
            }
        }
    }

    #[test]
    fn big_clipboard_field_truncated_at_1mb() {
        let c = SnippetCtx {
            clipboard: Some("é".repeat(FIELD_MAX_BYTES)),
            ..ctx()
        };
        let out = ready("{clipboard}", &c);
        assert!(out.len() <= FIELD_MAX_BYTES && out.len() > FIELD_MAX_BYTES - 4);
        // Repetir o campo não multiplica a memória sem limite.
        assert!(ready(&"{clipboard}".repeat(50), &c).len() <= OUTPUT_MAX_BYTES);
    }

    #[test]
    fn invalid_snippets_are_reported_without_their_text() {
        let s = |name: &str, text: &str| Snippet {
            name: name.into(),
            text: text.into(),
        };
        assert!(validate(&[s("A", "x"), s("B", "y")]).is_empty());
        assert_eq!(validate(&[s("", "x")]).len(), 1);
        assert_eq!(validate(&[s("A", "x"), s("A", "y")]).len(), 1);
        let errors = validate(&[s("A", &"segredo".repeat(20_000))]);
        assert_eq!(errors.len(), 1);
        assert!(!errors[0].contains("segredo"));
    }
}
