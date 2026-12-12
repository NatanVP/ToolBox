//! Sugestões discretas pelo conteúdo ("Parece JSON → Formatar"). Nunca se aplicam sozinhas.
//!
//! Tudo aqui é barato: roda a cada mudança do Resultado, inclusive com 1 MiB.

use base64::Engine as _;

/// Uma sugestão de ferramenta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Suggestion {
    pub tool: &'static str,
    pub variant: Option<&'static str>,
    /// Texto mostrado acima do Resultado.
    pub label: &'static str,
}

fn hint(
    tool: &'static str,
    variant: Option<&'static str>,
    label: &'static str,
) -> Option<Suggestion> {
    Some(Suggestion {
        tool,
        variant,
        label,
    })
}

/// Linhas lidas para decidir se é CSV.
const CSV_LINES: usize = 200;

/// A sugestão para o texto, se ele parecer JSON, JWT, timestamp Unix, URL com rastreio,
/// expressão cron, CSV ou Base64 (nessa ordem).
pub fn suggest(text: &str) -> Option<Suggestion> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if is_json(t) {
        return hint("dev.json", Some("format"), "Parece JSON → Formatar");
    }
    if is_jwt(t) {
        return hint("dev.jwt", None, "Parece um JWT → Decodificar");
    }
    if (t.len() == 10 || t.len() == 13) && t.bytes().all(|b| b.is_ascii_digit()) {
        return hint(
            "dev.timestamp",
            Some("to_date"),
            "Parece timestamp Unix → Converter em data",
        );
    }
    if is_tracked_url(t) {
        return hint("dev.url", Some("clean"), "URL com rastreio → Limpar");
    }
    if is_cron(t) {
        return hint("dev.cron", None, "Parece cron → Explicar");
    }
    if is_csv(t) {
        return hint("data.csv_table", None, "Parece CSV → Ver tabela");
    }
    if is_base64(t) {
        return hint(
            "dev.codec",
            Some("base64_decode"),
            "Parece Base64 → Decodificar",
        );
    }
    None
}

fn is_json(t: &str) -> bool {
    (t.starts_with('{') || t.starts_with('['))
        && serde_json::from_str::<serde::de::IgnoredAny>(t).is_ok()
}

fn is_b64url(part: &str) -> bool {
    part.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_jwt(t: &str) -> bool {
    let parts: Vec<&str> = t.split('.').collect();
    // O cabeçalho é um objeto JSON: em Base64 começa com `eyJ` (`{"`). A assinatura pode
    // faltar (alg none).
    parts.len() == 3
        && parts[0].starts_with("eyJ")
        && !parts[1].is_empty()
        && parts.iter().all(|p| is_b64url(p))
}

fn is_tracked_url(t: &str) -> bool {
    if !(t.starts_with("http://") || t.starts_with("https://")) || t.contains(char::is_whitespace) {
        return false;
    }
    let Some((_, query)) = t.split_once('?') else {
        return false;
    };
    let query = query.split('#').next().unwrap_or_default();
    query.split('&').any(|pair| {
        let key = pair.split('=').next().unwrap_or_default();
        key.starts_with("utm_") || key == "fbclid" || key == "gclid"
    })
}

/// Meses e dias da semana que o cron aceita por nome.
const CRON_NAMES: [&str; 19] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec", "sun",
    "mon", "tue", "wed", "thu", "fri", "sat",
];

fn cron_atom(a: &str) -> bool {
    a == "*"
        || (!a.is_empty() && a.len() <= 2 && a.bytes().all(|b| b.is_ascii_digit()))
        || CRON_NAMES.contains(&a.to_ascii_lowercase().as_str())
}

fn is_cron(t: &str) -> bool {
    let fields: Vec<&str> = t.split_whitespace().collect();
    if fields.len() != 5 || t.contains('\n') {
        return false;
    }
    fields.iter().all(|field| {
        field.split(',').all(|item| {
            let (range, step) = item.split_once('/').unwrap_or((item, "1"));
            !step.is_empty()
                && step.bytes().all(|b| b.is_ascii_digit())
                && range.split('-').count() <= 2
                && range.split('-').all(cron_atom)
        })
    })
}

/// Quantas vezes `delim` aparece fora de aspas na linha.
fn count_outside_quotes(line: &str, delim: char) -> usize {
    let mut quoted = false;
    let mut n = 0;
    for c in line.chars() {
        if c == '"' {
            quoted = !quoted;
        } else if c == delim && !quoted {
            n += 1;
        }
    }
    n
}

fn is_csv(t: &str) -> bool {
    let lines: Vec<&str> = t
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(CSV_LINES)
        .collect();
    if lines.len() < 2 {
        return false;
    }
    [',', ';', '\t', '|'].into_iter().any(|delim| {
        let first = count_outside_quotes(lines[0], delim);
        first > 0
            && lines
                .iter()
                .all(|l| count_outside_quotes(l, delim) == first)
    })
}

fn is_base64(t: &str) -> bool {
    let compact: String = t.chars().filter(|c| *c != '\n' && *c != '\r').collect();
    let body = compact.trim_end_matches('=');
    let alphabet = body
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'-' | b'_'));
    // Hex puro (hash) também é do alfabeto, mas não é Base64.
    let hex = body.bytes().all(|b| b.is_ascii_hexdigit());
    if compact.len() < 16 || compact.len() - body.len() > 2 || !alphabet || hex {
        return false;
    }
    let standard = base64::engine::general_purpose::STANDARD_NO_PAD;
    let url = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let Ok(bytes) = standard.decode(body).or_else(|_| url.decode(body)) else {
        return false;
    };
    // Uma palavra comprida também decodifica, mas vira lixo: só sugere se der texto legível.
    std::str::from_utf8(&bytes).is_ok_and(|s| {
        s.chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool_of(text: &str) -> Option<&'static str> {
        suggest(text).map(|s| s.tool)
    }

    #[test]
    fn suggest_detects() {
        assert_eq!(tool_of("{\"a\":1}"), Some("dev.json"));
        assert_eq!(
            tool_of("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOjF9.sig"),
            Some("dev.jwt")
        );
        assert_eq!(tool_of("1733356800"), Some("dev.timestamp"));
        assert_eq!(tool_of("1733356800123"), Some("dev.timestamp"));
        assert_eq!(tool_of("https://x.com/?utm_source=a"), Some("dev.url"));
        assert_eq!(tool_of("*/5 * * * *"), Some("dev.cron"));
        assert_eq!(tool_of("a;b\n1;2\n3;4"), Some("data.csv_table"));
        assert_eq!(
            tool_of("SGVsbG8sIG11bmRvIGRvIEVzdMO6ZGlv"),
            Some("dev.codec")
        );
        assert_eq!(tool_of("olá mundo"), None);
    }

    #[test]
    fn suggest_stays_quiet_on_lookalikes() {
        assert_eq!(tool_of(""), None);
        assert_eq!(tool_of("   \n "), None);
        // Números que não têm 10 nem 13 dígitos, URL sem rastreio, frase com vírgulas.
        assert_eq!(tool_of("12345"), None);
        assert_eq!(tool_of("https://x.com/?q=a"), None);
        assert_eq!(tool_of("oi, tudo bem"), None);
        // Linhas com número diferente de delimitadores não são CSV.
        assert_eq!(tool_of("a,b\n1,2,3"), None);
        // JSON quebrado não sugere JSON; cinco palavras não são cron.
        assert_eq!(tool_of("{\"a\":"), None);
        assert_eq!(tool_of("um dois tres quatro cinco"), None);
        // Palavra curta do alfabeto Base64 não é Base64.
        assert_eq!(tool_of("Palavra"), None);
    }

    #[test]
    fn suggested_variants_exist_in_registered_tools() {
        for text in [
            "{\"a\":1}",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOjF9.sig",
            "1733356800",
            "https://x.com/?utm_source=a",
            "*/5 * * * *",
            "a;b\n1;2\n3;4",
            "SGVsbG8gZG8gRXN0w7pkaW8h",
        ] {
            let s = suggest(text).expect("sugestão");
            // Ferramenta de uma Task ainda não integrada fica de fora; a que existe precisa ter
            // a variante sugerida.
            if let (Some(tool), Some(variant)) = (crate::studio::tool(s.tool), s.variant) {
                assert!(
                    tool.values_for_variant(variant).is_some(),
                    "{}#{variant} não existe",
                    s.tool
                );
            }
        }
    }

    #[test]
    fn suggestion_labels_say_what_and_where() {
        let s = suggest("{\"a\":1}").expect("json");
        assert_eq!(s.variant, Some("format"));
        assert!(s.label.contains("JSON"), "{}", s.label);
    }
}
