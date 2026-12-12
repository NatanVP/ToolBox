//! Conversões puras da ação "Colar como…" ([`crate::action::Action::PasteAs`]).
//!
//! Nenhuma dependência de sistema operacional ou rede. Os erros descrevem o motivo em
//! português sem nunca incluir o conteúdo do clipboard do usuário.

use crate::action::PasteFormat;

/// Por que o texto do clipboard não pôde ser convertido no formato pedido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteAsError {
    /// Texto vazio ou só espaços em branco.
    Empty,
    /// `CleanUrl` recebeu um texto que não é um endereço `http://` ou `https://`.
    NotUrl,
    /// `MarkdownTable` não encontrou colunas consistentes separadas por tab, `;` ou `,`.
    NotTable,
}

impl PasteAsError {
    /// Aviso curto para a pílula e a bandeja (nunca leva o conteúdo do usuário).
    pub fn user_message(self) -> &'static str {
        match self {
            PasteAsError::Empty => "Área de transferência vazia ou sem texto",
            PasteAsError::NotUrl => "A área de transferência não tem um link válido",
            PasteAsError::NotTable => "Não deu para montar tabela: colunas inconsistentes",
        }
    }

    /// Campo `resultado` do log estruturado.
    pub fn log_value(self) -> &'static str {
        match self {
            PasteAsError::Empty => "vazio",
            PasteAsError::NotUrl => "nao_e_url",
            PasteAsError::NotTable => "nao_e_tabela",
        }
    }
}

impl std::fmt::Display for PasteAsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.user_message())
    }
}

impl std::error::Error for PasteAsError {}

/// Converte `input` para o formato `format`.
pub fn convert(format: PasteFormat, input: &str) -> Result<String, PasteAsError> {
    if input.trim().is_empty() {
        return Err(PasteAsError::Empty);
    }
    match format {
        PasteFormat::PlainText => Ok(normalize_newlines(input)),
        PasteFormat::OneLine => Ok(input.split_whitespace().collect::<Vec<_>>().join(" ")),
        PasteFormat::CleanUrl => clean_url(input),
        PasteFormat::Quote => Ok(quote(input)),
        PasteFormat::MarkdownTable => markdown_table(input),
    }
}

fn normalize_newlines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

fn quote(input: &str) -> String {
    let normalized = normalize_newlines(input);
    normalized
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn clean_url(input: &str) -> Result<String, PasteAsError> {
    let trimmed = input.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"));
    let Some(after_scheme) = rest else {
        return Err(PasteAsError::NotUrl);
    };
    if after_scheme.is_empty()
        || after_scheme.starts_with('/')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(PasteAsError::NotUrl);
    }
    let (before_hash, hash) = match trimmed.split_once('#') {
        Some((before, fragment)) => (before, Some(fragment)),
        None => (trimmed, None),
    };
    let (base, query) = match before_hash.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (before_hash, None),
    };
    let mut out = String::from(base);
    if let Some(query) = query {
        let kept: Vec<&str> = query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .filter(|pair| {
                let key = pair.split_once('=').map_or(*pair, |(k, _)| k);
                !is_tracker_param(key)
            })
            .collect();
        if !kept.is_empty() {
            out.push('?');
            out.push_str(&kept.join("&"));
        }
    }
    if let Some(fragment) = hash {
        out.push('#');
        out.push_str(fragment);
    }
    Ok(out)
}

fn is_tracker_param(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.starts_with("utm_")
        || lower.starts_with("mc_")
        || matches!(lower.as_str(), "fbclid" | "gclid" | "ref")
}

fn markdown_table(input: &str) -> Result<String, PasteAsError> {
    let normalized = normalize_newlines(input);
    let mut lines: Vec<&str> = normalized.lines().collect();
    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.len() < 2 || lines.iter().any(|l| l.trim().is_empty()) {
        return Err(PasteAsError::NotTable);
    }
    let rows = ['\t', ';', ',']
        .into_iter()
        .find_map(|sep| parse_table(&lines, sep))
        .ok_or(PasteAsError::NotTable)?;
    let cols = rows[0].len();
    let mut out = Vec::with_capacity(rows.len() + 1);
    out.push(format_md_row(&rows[0]));
    out.push(format!(
        "| {} |",
        std::iter::repeat_n("---", cols)
            .collect::<Vec<_>>()
            .join(" | ")
    ));
    for row in &rows[1..] {
        out.push(format_md_row(row));
    }
    Ok(out.join("\n"))
}

fn parse_table(lines: &[&str], sep: char) -> Option<Vec<Vec<String>>> {
    let mut rows = Vec::with_capacity(lines.len());
    let mut expected_cols = None;
    for &line in lines {
        let cells = if sep == '\t' {
            line.split('\t').map(str::to_owned).collect()
        } else {
            parse_delimited_line(line, sep)?
        };
        let count = cells.len();
        if count < 2 {
            return None;
        }
        match expected_cols {
            None => expected_cols = Some(count),
            Some(prev) if prev != count => return None,
            Some(_) => {}
        }
        rows.push(cells);
    }
    Some(rows)
}

/// Faz o parse de uma linha CSV/SSV simples respeitando campos entre aspas (`""` = `"`).
fn parse_delimited_line(line: &str, sep: char) -> Option<Vec<String>> {
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    let mut at_field_start = true;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == sep {
            cells.push(std::mem::take(&mut cur));
            at_field_start = true;
        } else if c == '"' && at_field_start && cur.trim().is_empty() {
            cur.clear();
            in_quotes = true;
            at_field_start = false;
        } else {
            cur.push(c);
            if !c.is_whitespace() {
                at_field_start = false;
            }
        }
    }
    if in_quotes {
        return None;
    }
    cells.push(cur);
    Some(cells)
}

fn format_md_row(cells: &[String]) -> String {
    let escaped: Vec<String> = cells
        .iter()
        .map(|cell| cell.trim().replace('|', "\\|"))
        .collect();
    format!("| {} |", escaped.join(" | "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_as_plain_one_line_quote() {
        // PlainText preserva quebras de linha (normalizando CRLF) e recusa entrada vazia.
        assert_eq!(
            convert(PasteFormat::PlainText, "Linha 1\r\nLinha 2"),
            Ok("Linha 1\nLinha 2".into())
        );
        assert_eq!(
            convert(PasteFormat::PlainText, "   \n\t "),
            Err(PasteAsError::Empty)
        );

        // OneLine junta linhas e colapsa espaços/tabs repetidos.
        assert_eq!(
            convert(PasteFormat::OneLine, "  Olá,\n\n  mundo\t  cruel! \r\n "),
            Ok("Olá, mundo cruel!".into())
        );
        assert_eq!(
            convert(PasteFormat::OneLine, "\n\t "),
            Err(PasteAsError::Empty)
        );

        // Quote coloca "> " no início de cada linha.
        assert_eq!(
            convert(PasteFormat::Quote, "Primeira linha\nSegunda linha\n"),
            Ok("> Primeira linha\n> Segunda linha".into())
        );
        assert_eq!(
            convert(PasteFormat::Quote, "A\r\n\r\nB"),
            Ok("> A\n> \n> B".into())
        );
        assert_eq!(convert(PasteFormat::Quote, "  "), Err(PasteAsError::Empty));
    }

    #[test]
    fn clean_url_removes_trackers_keeps_rest() {
        // Remove utm_*, fbclid, gclid, mc_* e ref (sem diferenciar maiúsculas), mantém o resto e o fragmento.
        let dirty = "  https://exemplo.com/artigo?id=42&utm_source=newsletter&UTM_MEDIUM=email&fbclid=IwAR123&lang=pt&gclid=abc&mc_cid=99&mc_eid=88&ref=home&page=2#secao  ";
        assert_eq!(
            convert(PasteFormat::CleanUrl, dirty),
            Ok("https://exemplo.com/artigo?id=42&lang=pt&page=2#secao".into())
        );

        // Quando só há trackers, remove o `?` também e preserva o fragmento.
        let only_trackers = "https://exemplo.com/p?utm_campaign=x&fbclid=1&ref=nav#topo";
        assert_eq!(
            convert(PasteFormat::CleanUrl, only_trackers),
            Ok("https://exemplo.com/p#topo".into())
        );

        // URL sem query volta igual (aparada).
        assert_eq!(
            convert(PasteFormat::CleanUrl, "http://exemplo.com/ok"),
            Ok("http://exemplo.com/ok".into())
        );

        // Não confunde parâmetro que apenas começa com "ref" (ex.: `reference=1`).
        assert_eq!(
            convert(
                PasteFormat::CleanUrl,
                "https://exemplo.com/?reference=1&ref=share&utm_id=7"
            ),
            Ok("https://exemplo.com/?reference=1".into())
        );

        // Texto que não é URL http(s) é recusado.
        assert_eq!(
            convert(PasteFormat::CleanUrl, "isto não é um link"),
            Err(PasteAsError::NotUrl)
        );
        assert_eq!(
            convert(PasteFormat::CleanUrl, "   "),
            Err(PasteAsError::Empty)
        );
    }

    #[test]
    fn markdown_table_from_tsv_and_refuses_ragged() {
        // TSV (tabulação de planilhas).
        let tsv = "Nome\tNota\tStatus\nAna\t9.5\tAprovada\nBruno\t8.0\tAprovado\n";
        assert_eq!(
            convert(PasteFormat::MarkdownTable, tsv),
            Ok(
                "| Nome | Nota | Status |\n| --- | --- | --- |\n| Ana | 9.5 | Aprovada |\n| Bruno | 8.0 | Aprovado |"
                    .into()
            )
        );

        // CSV separado por ponto e vírgula e por vírgula (com aspas e escape de `|`).
        let semi = "Produto;Preço\nCafé;12,50\nChá | Verde;8,00";
        assert_eq!(
            convert(PasteFormat::MarkdownTable, semi),
            Ok(
                "| Produto | Preço |\n| --- | --- |\n| Café | 12,50 |\n| Chá \\| Verde | 8,00 |"
                    .into()
            )
        );
        let csv = "Cidade,Estado\n\"São Paulo, SP\",SP\nCuritiba,PR";
        assert_eq!(
            convert(PasteFormat::MarkdownTable, csv),
            Ok(
                "| Cidade | Estado |\n| --- | --- |\n| São Paulo, SP | SP |\n| Curitiba | PR |"
                    .into()
            )
        );

        // Linhas irregulares (ragged) são recusadas.
        let ragged_tsv = "A\tB\tC\n1\t2\n3\t4\t5";
        assert_eq!(
            convert(PasteFormat::MarkdownTable, ragged_tsv),
            Err(PasteAsError::NotTable)
        );
        let ragged_csv = "a,b,c\n1,2";
        assert_eq!(
            convert(PasteFormat::MarkdownTable, ragged_csv),
            Err(PasteAsError::NotTable)
        );

        // Uma linha só ou texto sem colunas consistentes também são recusados.
        assert_eq!(
            convert(PasteFormat::MarkdownTable, "a\tb\tc"),
            Err(PasteAsError::NotTable)
        );
        assert_eq!(
            convert(PasteFormat::MarkdownTable, "um texto comum\nsem colunas"),
            Err(PasteAsError::NotTable)
        );
        assert_eq!(
            convert(PasteFormat::MarkdownTable, "  \n "),
            Err(PasteAsError::Empty)
        );
    }
}
