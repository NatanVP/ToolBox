//! Busca de ferramentas (Ctrl+K): por nome, apelido e variante, sem diferenciar acento nem
//! maiúscula.

use super::{ToolSpec, tools};

/// Minúsculo e sem acento ("Ação" → "acao").
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(unaccent)
        .collect()
}

fn unaccent(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        'ý' | 'ÿ' => 'y',
        other => other,
    }
}

/// As ferramentas que casam com `query`: primeiro as cujo nome começa com ela, depois as
/// cujo nome a contém, depois as que a têm num apelido ou numa variante. Dentro de cada
/// grupo, a ordem de fábrica. Busca vazia devolve todas.
pub fn search(query: &str) -> Vec<&'static ToolSpec> {
    let query = fold(query.trim());
    if query.is_empty() {
        return tools().to_vec();
    }
    let mut ranked: Vec<(u8, &'static ToolSpec)> = tools()
        .iter()
        .filter_map(|t| rank(t, &query).map(|r| (r, *t)))
        .collect();
    // Ordenação estável: no empate fica a ordem de fábrica.
    ranked.sort_by_key(|(r, _)| *r);
    ranked.into_iter().map(|(_, t)| t).collect()
}

fn rank(tool: &ToolSpec, query: &str) -> Option<u8> {
    let name = fold(tool.name);
    if name.starts_with(query) {
        return Some(0);
    }
    if name.contains(query) {
        return Some(1);
    }
    let in_keywords = tool.keywords.iter().any(|k| fold(k).contains(query));
    let in_variants = tool
        .variants
        .iter()
        .any(|v| fold(v.label).contains(query) || v.id.contains(query));
    (in_keywords || in_variants).then_some(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_ignores_accents() {
        assert_eq!(fold("Ação"), "acao");
        assert_eq!(fold("ÇÉÜ õ"), "ceu o");
        let found = search("acao");
        assert!(
            found.iter().any(|t| t.id == "test.info"),
            "palavra-chave com acento"
        );
        let found = search("MAIÚSC");
        assert_eq!(found.first().map(|t| t.id), Some("test.upper"));
    }

    #[test]
    fn search_orders_name_prefix_first() {
        // "Falhar de propósito" começa com "fa"; "Relatório falso" só contém.
        let ids: Vec<_> = search("fa").iter().map(|t| t.id).collect();
        let fail = ids.iter().position(|i| *i == "test.fail");
        let info = ids.iter().position(|i| *i == "test.info");
        assert!(fail.is_some() && info.is_some(), "{ids:?}");
        assert!(fail < info, "{ids:?}");
        // Variantes também contam.
        assert!(search("gritando").iter().any(|t| t.id == "test.upper"));
        assert!(search("zzz").is_empty());
    }
}
