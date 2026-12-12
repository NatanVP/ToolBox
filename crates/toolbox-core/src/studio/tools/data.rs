//! Ferramentas de Dados do Estúdio (Leva 1): CSV, estatística e JSON.
//!
//! Comportamento anotado em `docs/research/estudio/jellykit-leva1.md`; o código é próprio.
//! O CSV é lido por um leitor RFC 4180 daqui mesmo (aspas, aspas dobradas, quebras dentro de
//! célula), porque a validação precisa da linha e da coluna de cada problema e da tolerância
//! a linhas tortas, que os leitores prontos escondem. Nenhuma mensagem de erro traz conteúdo.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use crate::studio::{
    Category, DiffKind, DiffLine, InfoRow, OptionKind, OptionSpec, OptionValues, Table, ToolCtx,
    ToolError, ToolOutput, ToolShape, ToolSpec, TreeNode, Variant,
};
use crate::transform::{Json, MAX_OUTPUT, TransformError, json_parse};

pub static TOOLS: &[&ToolSpec] = &[
    &CSV_TABLE,
    &CSV_CLEAN,
    &CSV_JSON,
    &DELIMITER,
    &CSV_VALIDATE,
    &STATS,
    &JSON_TREE,
    &JSON_COMPARE,
    &SQL_IN,
];

fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::Invalid {
        message: message.into(),
    }
}

fn from_transform(e: TransformError) -> ToolError {
    match e {
        TransformError::OutputTooLarge => ToolError::TooLarge,
        other => invalid(other.to_string()),
    }
}

/// Recusa, antes de alocar, uma grade de `rows × cols` células maior que o teto da saída:
/// cada célula custa ao menos um byte no resultado (o delimitador ou o separador da tabela),
/// então uma grade assim nunca caberia. Sem isso, completar linhas curtas de um CSV torto
/// (uma linha larguíssima e muitas linhas vazias) esgotaria a memória antes do teto valer.
fn check_grid(rows: usize, cols: usize) -> Result<(), ToolError> {
    if rows.saturating_mul(cols) > MAX_OUTPUT {
        Err(ToolError::TooLarge)
    } else {
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// CSV: leitura, escrita e delimitador
// ---------------------------------------------------------------------------------------------

const DELIMS: &[(&str, &str)] = &[
    ("auto", "Automático"),
    ("comma", "Vírgula"),
    ("semicolon", "Ponto e vírgula"),
    ("tab", "Tab"),
    ("pipe", "Barra vertical"),
];
const DELIMS_OUT: &[(&str, &str)] = &[
    ("comma", "Vírgula"),
    ("semicolon", "Ponto e vírgula"),
    ("tab", "Tab"),
    ("pipe", "Barra vertical"),
];

fn delim_byte(id: &str) -> Option<u8> {
    match id {
        "comma" => Some(b','),
        "semicolon" => Some(b';'),
        "tab" => Some(b'\t'),
        "pipe" => Some(b'|'),
        _ => None,
    }
}

fn delim_name(d: u8) -> &'static str {
    match d {
        b';' => "ponto e vírgula",
        b'\t' => "tab",
        b'|' => "barra vertical",
        _ => "vírgula",
    }
}

/// Quantas vezes cada candidato aparece fora de aspas em cada uma das primeiras linhas.
fn counts_per_line(s: &str, limit: usize) -> Vec<[usize; 4]> {
    let mut lines = Vec::new();
    let mut cur = [0usize; 4];
    let mut quoted = false;
    let mut any = false;
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            '\n' if !quoted => {
                if any {
                    lines.push(cur);
                    if lines.len() >= limit {
                        return lines;
                    }
                }
                cur = [0; 4];
                any = false;
            }
            '\r' => {}
            c if !quoted => {
                any = true;
                match c {
                    ',' => cur[0] += 1,
                    ';' => cur[1] += 1,
                    '\t' => cur[2] += 1,
                    '|' => cur[3] += 1,
                    _ => {}
                }
            }
            _ => any = true,
        }
    }
    if any {
        lines.push(cur);
    }
    lines
}

/// Delimitador provável: o candidato que aparece em todas as linhas com a mesma contagem;
/// no empate, o mais frequente; sem nada, a vírgula.
pub(crate) fn detect_delimiter(s: &str) -> u8 {
    const CANDS: [u8; 4] = *b",;\t|";
    let lines = counts_per_line(s, 50);
    let mut best: Option<(bool, usize, u8)> = None;
    for (k, &d) in CANDS.iter().enumerate() {
        let first = lines.first().map_or(0, |l| l[k]);
        if first == 0 {
            continue;
        }
        let consistent = lines.iter().all(|l| l[k] == first);
        let total: usize = lines.iter().map(|l| l[k]).sum();
        let key = (consistent, total, d);
        if best.is_none_or(|b| (key.0, key.1) > (b.0, b.1)) {
            best = Some(key);
        }
    }
    best.map_or(b',', |b| b.2)
}

fn pick_delimiter(id: &str, s: &str) -> u8 {
    delim_byte(id).unwrap_or_else(|| detect_delimiter(s))
}

/// Uma linha lida do CSV, com a linha do arquivo em que começa (1 em diante).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CsvRow {
    pub line: usize,
    pub cells: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Csv {
    pub rows: Vec<CsvRow>,
    /// Quebra de linha predominante da entrada.
    pub eol: &'static str,
    /// A entrada terminava com quebra de linha.
    pub trailing: bool,
    pub had_bom: bool,
    pub mixed_eol: bool,
    /// Aspas abertas sem fechar: linha e coluna onde abriram.
    pub unterminated: Option<(usize, usize)>,
    /// Texto depois de uma aspa de fechamento (`"a"b`): linha e coluna.
    pub stray_quote: Vec<(usize, usize)>,
}

/// Lê o CSV inteiro. Nunca falha: problemas viram campos em [`Csv`], para a validação
/// apontar todos de uma vez; as outras ferramentas recusam o que for grave.
pub(crate) fn parse_csv(src: &str, delim: u8) -> Csv {
    let had_bom = src.starts_with('\u{feff}');
    let s = src.strip_prefix('\u{feff}').unwrap_or(src);
    let crlf = s.matches("\r\n").count();
    let lf = s.matches('\n').count();
    let delim = char::from(delim);
    let mut rows = Vec::new();
    let mut cells: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut after_quote = false;
    let mut line = 1usize;
    let mut col = 0usize;
    let mut row_line = 1usize;
    let mut quote_open = (0, 0);
    let mut stray = Vec::new();
    let mut chars = s.chars().peekable();
    let mut row_has_content = false;
    while let Some(c) = chars.next() {
        col += 1;
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    col += 1;
                    cell.push('"');
                }
                '"' => {
                    quoted = false;
                    after_quote = true;
                }
                '\n' => {
                    cell.push('\n');
                    line += 1;
                    col = 0;
                }
                '\r' if chars.peek() == Some(&'\n') => {}
                c => cell.push(c),
            }
            continue;
        }
        match c {
            '"' if cell.trim().is_empty() && !after_quote => {
                cell.clear();
                quoted = true;
                row_has_content = true;
                quote_open = (line, col);
            }
            c if c == delim => {
                cells.push(std::mem::take(&mut cell));
                after_quote = false;
                row_has_content = true;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                cells.push(std::mem::take(&mut cell));
                if row_has_content || cells.len() > 1 || !cells[0].is_empty() {
                    rows.push(CsvRow {
                        line: row_line,
                        cells: std::mem::take(&mut cells),
                    });
                } else {
                    // Linha totalmente vazia (sem nem delimitador): guardada como uma célula
                    // vazia, para que "tirar linhas vazias" e a tabela decidam o que fazer.
                    rows.push(CsvRow {
                        line: row_line,
                        cells: vec![String::new()],
                    });
                    cells.clear();
                }
                after_quote = false;
                row_has_content = false;
                line += 1;
                col = 0;
                row_line = line;
            }
            c => {
                if after_quote && !c.is_whitespace() {
                    stray.push((line, col));
                }
                cell.push(c);
                row_has_content = true;
            }
        }
    }
    let trailing = s.ends_with('\n') || s.ends_with('\r');
    if !trailing && (row_has_content || !cell.is_empty() || !cells.is_empty() || quoted) {
        cells.push(cell);
        rows.push(CsvRow {
            line: row_line,
            cells,
        });
    }
    Csv {
        rows,
        eol: if crlf * 2 > lf { "\r\n" } else { "\n" },
        trailing,
        had_bom,
        mixed_eol: crlf > 0 && crlf < lf,
        unterminated: quoted.then_some(quote_open),
        stray_quote: stray,
    }
}

/// Lê e recusa o que impede de transformar com segurança (aspas sem fechar).
fn parse_strict(src: &str, delim: u8) -> Result<Csv, ToolError> {
    let csv = parse_csv(src, delim);
    if let Some((line, col)) = csv.unterminated {
        return Err(invalid(format!(
            "CSV com aspas abertas na linha {line}, coluna {col}, sem fechar"
        )));
    }
    Ok(csv)
}

fn is_blank_row(r: &CsvRow) -> bool {
    r.cells.iter().all(|c| c.trim().is_empty())
}

fn quote_cell(cell: &str, delim: u8, always: bool) -> String {
    let needs = always
        || cell.contains(char::from(delim))
        || cell.contains('"')
        || cell.contains('\n')
        || cell.contains('\r')
        || cell.starts_with(' ')
        || cell.ends_with(' ');
    if needs {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell.to_owned()
    }
}

fn write_csv<'a>(
    rows: impl IntoIterator<Item = &'a [String]>,
    delim: u8,
    always: bool,
    eol: &str,
    trailing: bool,
) -> String {
    let sep = char::from(delim).to_string();
    let mut out = String::new();
    let mut first = true;
    for row in rows {
        if !first {
            out.push_str(eol);
        }
        first = false;
        let cells: Vec<String> = row.iter().map(|c| quote_cell(c, delim, always)).collect();
        out.push_str(&cells.join(&sep));
    }
    if trailing && !out.is_empty() {
        out.push_str(eol);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// data.csv_table
// ---------------------------------------------------------------------------------------------

const OPT_DELIM: OptionSpec = OptionSpec {
    key: "delimiter",
    label: "Delimitador",
    group: None,
    kind: OptionKind::Choice {
        choices: DELIMS,
        default: "auto",
    },
};
const OPT_HEADER: OptionSpec = OptionSpec {
    key: "header",
    label: "Primeira linha é o cabeçalho",
    group: None,
    kind: OptionKind::Toggle { default: true },
};

static CSV_TABLE: ToolSpec = ToolSpec {
    id: "data.csv_table",
    category: Category::Data,
    also_in: &[],
    name: "Tabela CSV",
    icon: "▦",
    description: "Mostra o CSV como planilha, com o delimitador descoberto sozinho.",
    keywords: &["csv", "planilha", "tabela", "excel", "colunas"],
    shape: ToolShape::Transform,
    options: &[OPT_DELIM, OPT_HEADER],
    variants: &[],
    run: run_csv_table,
};

fn run_csv_table(
    _ctx: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    let delim = pick_delimiter(CSV_TABLE.text(values, "delimiter"), input);
    let csv = parse_strict(input, delim)?;
    let mut rows: Vec<Vec<String>> = csv.rows.into_iter().map(|r| r.cells).collect();
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    check_grid(rows.len(), width)?;
    for row in &mut rows {
        row.resize(width, String::new());
    }
    let headers = if ToolSpec::bool(values, "header") && !rows.is_empty() {
        rows.remove(0)
    } else {
        (1..=width).map(|i| format!("Coluna {i}")).collect()
    };
    Ok(ToolOutput::Table(Table { headers, rows }))
}

// ---------------------------------------------------------------------------------------------
// data.csv_clean
// ---------------------------------------------------------------------------------------------

static CSV_CLEAN: ToolSpec = ToolSpec {
    id: "data.csv_clean",
    category: Category::Data,
    also_in: &[],
    name: "Limpar CSV",
    icon: "✂,",
    description: "Apara células, tira linhas e colunas vazias e duplicadas, mantendo o delimitador.",
    keywords: &["csv", "limpar", "duplicadas", "vazias", "aparar", "trim"],
    shape: ToolShape::Transform,
    options: &[
        OPT_DELIM,
        OptionSpec {
            key: "trim",
            label: "Aparar espaços das células",
            group: Some("Células"),
            kind: OptionKind::Toggle { default: true },
        },
        OptionSpec {
            key: "empty_rows",
            label: "Tirar linhas vazias",
            group: Some("Linhas e colunas"),
            kind: OptionKind::Toggle { default: true },
        },
        OptionSpec {
            key: "empty_cols",
            label: "Tirar colunas vazias",
            group: Some("Linhas e colunas"),
            kind: OptionKind::Toggle { default: false },
        },
        OptionSpec {
            key: "dedupe",
            label: "Tirar linhas duplicadas",
            group: Some("Linhas e colunas"),
            kind: OptionKind::Toggle { default: false },
        },
        OptionSpec {
            key: "pad",
            label: "Completar linhas curtas com células vazias",
            group: Some("Linhas e colunas"),
            kind: OptionKind::Toggle { default: false },
        },
    ],
    variants: &[],
    run: run_csv_clean,
};

fn run_csv_clean(
    _ctx: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    let delim = pick_delimiter(CSV_CLEAN.text(values, "delimiter"), input);
    let csv = parse_strict(input, delim)?;
    let mut rows: Vec<Vec<String>> = csv.rows.into_iter().map(|r| r.cells).collect();
    if ToolSpec::bool(values, "trim") {
        for cell in rows.iter_mut().flatten() {
            let t = cell.trim();
            if t.len() != cell.len() {
                *cell = t.to_owned();
            }
        }
    }
    if ToolSpec::bool(values, "empty_rows") {
        rows.retain(|r| r.iter().any(|c| !c.trim().is_empty()));
    }
    if ToolSpec::bool(values, "dedupe") {
        let mut seen = std::collections::HashSet::new();
        rows.retain(|r| seen.insert(r.clone()));
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if ToolSpec::bool(values, "pad") {
        check_grid(rows.len(), width)?;
        for row in &mut rows {
            row.resize(width, String::new());
        }
    }
    if ToolSpec::bool(values, "empty_cols") && !rows.is_empty() {
        // A coluna conta como vazia quando nenhuma linha de dados (depois do cabeçalho) tem valor.
        let keep: Vec<bool> = (0..width)
            .map(|c| {
                rows.iter()
                    .skip(1)
                    .any(|r| r.get(c).is_some_and(|v| !v.trim().is_empty()))
                    || rows.len() == 1
            })
            .collect();
        for row in &mut rows {
            let mut k = 0;
            row.retain(|_| {
                let keep_it = keep.get(k).copied().unwrap_or(true);
                k += 1;
                keep_it
            });
        }
    }
    Ok(ToolOutput::Text(write_csv(
        rows.iter().map(Vec::as_slice),
        delim,
        false,
        csv.eol,
        csv.trailing,
    )))
}

// ---------------------------------------------------------------------------------------------
// data.csv_json
// ---------------------------------------------------------------------------------------------

static CSV_JSON: ToolSpec = ToolSpec {
    id: "data.csv_json",
    category: Category::Data,
    also_in: &[],
    name: "CSV ⇄ JSON",
    icon: "{,}",
    description: "Converte CSV em lista de objetos JSON e de volta, achatando objetos aninhados.",
    keywords: &["csv", "json", "converter", "planilha"],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "direction",
            label: "Direção",
            group: None,
            kind: OptionKind::Choice {
                choices: &[("to_json", "CSV → JSON"), ("to_csv", "JSON → CSV")],
                default: "to_json",
            },
        },
        OptionSpec {
            key: "delimiter",
            label: "Delimitador do CSV",
            group: None,
            kind: OptionKind::Choice {
                choices: DELIMS,
                default: "auto",
            },
        },
        OPT_HEADER,
        OptionSpec {
            key: "infer",
            label: "Números, verdadeiro/falso e vazio como tipos do JSON",
            group: Some("CSV → JSON"),
            kind: OptionKind::Toggle { default: true },
        },
        OptionSpec {
            key: "decimal_comma",
            label: "Vírgula decimal (3,5 vira número)",
            group: Some("CSV → JSON"),
            kind: OptionKind::Toggle { default: false },
        },
    ],
    variants: &[
        Variant {
            id: "to_json",
            label: "CSV → JSON",
            icon: "→{}",
            preset: &[("direction", "to_json")],
        },
        Variant {
            id: "to_csv",
            label: "JSON → CSV",
            icon: "{}→",
            preset: &[("direction", "to_csv")],
        },
    ],
    run: run_csv_json,
};

/// Número JSON válido a partir de uma célula, ou `None`. Zeros à esquerda (CEP, `007`)
/// continuam texto.
fn cell_number(cell: &str, decimal_comma: bool) -> Option<String> {
    let t = cell.trim();
    let candidate = if decimal_comma && t.contains(',') && !t.contains('.') {
        t.replacen(',', ".", 1)
    } else {
        t.to_owned()
    };
    let digits = candidate.strip_prefix('-').unwrap_or(&candidate);
    if digits.is_empty()
        || (digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0."))
    {
        return None;
    }
    let (int, frac) = match digits.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (digits, None),
    };
    let ok = !int.is_empty()
        && int.bytes().all(|b| b.is_ascii_digit())
        && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()));
    ok.then_some(candidate)
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn run_csv_json(
    _ctx: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    let header = ToolSpec::bool(values, "header");
    if CSV_JSON.text(values, "direction") == "to_csv" {
        let delim = delim_byte(CSV_JSON.text(values, "delimiter")).unwrap_or(b',');
        return json_to_csv(input, delim, header).map(ToolOutput::Text);
    }
    let delim = pick_delimiter(CSV_JSON.text(values, "delimiter"), input);
    let csv = parse_strict(input, delim)?;
    let infer = ToolSpec::bool(values, "infer");
    let decimal_comma = ToolSpec::bool(values, "decimal_comma");
    let mut rows: Vec<Vec<String>> = csv
        .rows
        .into_iter()
        .filter(|r| !is_blank_row(r))
        .map(|r| r.cells)
        .collect();
    let value = |cell: &str| -> String {
        if !infer {
            return json_escape(cell);
        }
        let t = cell.trim();
        match t {
            "" => "null".into(),
            "true" | "false" => t.into(),
            _ => cell_number(t, decimal_comma).unwrap_or_else(|| json_escape(cell)),
        }
    };
    let mut out = String::from("[");
    if header && !rows.is_empty() {
        let keys = rows.remove(0);
        for (i, row) in rows.iter().enumerate() {
            out.push_str(if i == 0 { "\n  {" } else { ",\n  {" });
            for (k, key) in keys.iter().enumerate() {
                if k > 0 {
                    out.push_str(", ");
                }
                let cell = row.get(k).map_or("", String::as_str);
                let _ = write!(out, "{}: {}", json_escape(key.trim()), value(cell));
            }
            out.push('}');
        }
    } else {
        for (i, row) in rows.iter().enumerate() {
            out.push_str(if i == 0 { "\n  [" } else { ",\n  [" });
            let cells: Vec<String> = row.iter().map(|c| value(c)).collect();
            out.push_str(&cells.join(", "));
            out.push(']');
        }
    }
    out.push_str(if rows.is_empty() { "]" } else { "\n]" });
    Ok(ToolOutput::Text(out))
}

/// Valor de uma folha como célula de CSV.
fn json_cell(j: &Json) -> String {
    match j {
        Json::Null => String::new(),
        Json::Bool(b) => b.to_string(),
        Json::Number(n) => n.clone(),
        Json::String(s) => s.clone(),
        Json::Array(items) => items.iter().map(json_cell).collect::<Vec<_>>().join("; "),
        Json::Object(_) => String::new(),
    }
}

/// Achata um objeto em pares `caminho.com.pontos → célula`.
fn flatten(prefix: &str, j: &Json, out: &mut Vec<(String, String)>) {
    match j {
        Json::Object(fields) => {
            for (k, v) in fields {
                let key = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten(&key, v, out);
            }
        }
        other => out.push((prefix.to_owned(), json_cell(other))),
    }
}

fn json_to_csv(input: &str, delim: u8, header: bool) -> Result<String, ToolError> {
    let json = json_parse(input).map_err(from_transform)?;
    let items = match json {
        Json::Array(items) => items,
        obj @ Json::Object(_) => vec![obj],
        _ => {
            return Err(invalid(
                "Para virar CSV, o JSON precisa ser uma lista de objetos ou de listas",
            ));
        }
    };
    let mut rows: Vec<Vec<String>> = Vec::new();
    if items.iter().all(|i| matches!(i, Json::Array(_))) {
        for item in &items {
            if let Json::Array(cells) = item {
                rows.push(cells.iter().map(json_cell).collect());
            }
        }
        return Ok(write_csv(
            rows.iter().map(Vec::as_slice),
            delim,
            false,
            "\n",
            true,
        ));
    }
    // Colunas na ordem de primeira aparição, com índice por nome (sem busca linear).
    let mut columns: Vec<String> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut flat_rows: Vec<Vec<(usize, String)>> = Vec::with_capacity(items.len());
    for item in &items {
        let mut pairs = Vec::new();
        match item {
            Json::Object(_) => flatten("", item, &mut pairs),
            other => pairs.push(("valor".to_owned(), json_cell(other))),
        }
        let row = pairs
            .into_iter()
            .map(|(k, v)| {
                let next = columns.len();
                let col = *index.entry(k).or_insert_with_key(|k| {
                    columns.push(k.clone());
                    next
                });
                (col, v)
            })
            .collect();
        flat_rows.push(row);
    }
    check_grid(flat_rows.len() + usize::from(header), columns.len())?;
    if header {
        rows.push(columns);
    }
    let width = index.len();
    for pairs in flat_rows {
        let mut row = vec![String::new(); width];
        let mut filled = vec![false; width];
        // Chave repetida no mesmo objeto: vale a primeira, como antes.
        for (col, v) in pairs {
            if let (Some(cell), Some(done)) = (row.get_mut(col), filled.get_mut(col))
                && !*done
            {
                *cell = v;
                *done = true;
            }
        }
        rows.push(row);
    }
    Ok(write_csv(
        rows.iter().map(Vec::as_slice),
        delim,
        false,
        "\n",
        true,
    ))
}

// ---------------------------------------------------------------------------------------------
// data.delimiter
// ---------------------------------------------------------------------------------------------

static DELIMITER: ToolSpec = ToolSpec {
    id: "data.delimiter",
    category: Category::Data,
    also_in: &[],
    name: "Trocar delimitador",
    icon: ";→,",
    description: "Troca vírgula, ponto e vírgula, tab ou barra vertical, respeitando as aspas.",
    keywords: &[
        "csv",
        "tsv",
        "delimitador",
        "separador",
        "ponto e vírgula",
        "tab",
    ],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "from",
            label: "De",
            group: None,
            kind: OptionKind::Choice {
                choices: DELIMS,
                default: "auto",
            },
        },
        OptionSpec {
            key: "to",
            label: "Para",
            group: None,
            kind: OptionKind::Choice {
                choices: DELIMS_OUT,
                default: "comma",
            },
        },
        OptionSpec {
            key: "quotes",
            label: "Aspas",
            group: None,
            kind: OptionKind::Choice {
                choices: &[("needed", "Só quando precisa"), ("always", "Sempre")],
                default: "needed",
            },
        },
        OptionSpec {
            key: "trim",
            label: "Aparar espaços das células",
            group: None,
            kind: OptionKind::Toggle { default: false },
        },
        OptionSpec {
            key: "eol",
            label: "Quebra de linha",
            group: None,
            kind: OptionKind::Choice {
                choices: &[
                    ("keep", "Como veio"),
                    ("lf", "LF"),
                    ("crlf", "CRLF (Windows)"),
                ],
                default: "keep",
            },
        },
    ],
    variants: &[],
    run: run_delimiter,
};

fn run_delimiter(
    _ctx: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    let from = pick_delimiter(DELIMITER.text(values, "from"), input);
    let to = delim_byte(DELIMITER.text(values, "to")).unwrap_or(b',');
    let csv = parse_strict(input, from)?;
    let trim = ToolSpec::bool(values, "trim");
    let rows: Vec<Vec<String>> = csv
        .rows
        .into_iter()
        .map(|r| {
            if trim {
                r.cells.iter().map(|c| c.trim().to_owned()).collect()
            } else {
                r.cells
            }
        })
        .collect();
    let eol = match DELIMITER.text(values, "eol") {
        "lf" => "\n",
        "crlf" => "\r\n",
        _ => csv.eol,
    };
    let always = DELIMITER.text(values, "quotes") == "always";
    Ok(ToolOutput::Text(write_csv(
        rows.iter().map(Vec::as_slice),
        to,
        always,
        eol,
        csv.trailing,
    )))
}

// ---------------------------------------------------------------------------------------------
// data.csv_validate
// ---------------------------------------------------------------------------------------------

static CSV_VALIDATE: ToolSpec = ToolSpec {
    id: "data.csv_validate",
    category: Category::Data,
    also_in: &[],
    name: "Validar CSV",
    icon: "✓▦",
    description: "Aponta linhas tortas, aspas abertas e cabeçalhos repetidos, com linha e coluna.",
    keywords: &["csv", "validar", "erro", "conferir", "colunas"],
    shape: ToolShape::Transform,
    options: &[OPT_DELIM],
    variants: &[],
    run: run_csv_validate,
};

fn run_csv_validate(
    _ctx: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    let delim = pick_delimiter(CSV_VALIDATE.text(values, "delimiter"), input);
    let csv = parse_csv(input, delim);
    let mut problems: Vec<InfoRow> = Vec::new();
    let mut push = |label: String, value: String| problems.push(InfoRow { label, value });
    if let Some((line, col)) = csv.unterminated {
        push(
            format!("Linha {line}, coluna {col}"),
            "aspas abertas que não fecham até o fim do texto".into(),
        );
    }
    for &(line, col) in csv.stray_quote.iter().take(50) {
        push(
            format!("Linha {line}, coluna {col}"),
            "texto depois de fechar as aspas".into(),
        );
    }
    let rows: Vec<&CsvRow> = csv.rows.iter().filter(|r| !is_blank_row(r)).collect();
    let width = rows.first().map_or(0, |r| r.cells.len());
    if let Some(head) = rows.first() {
        for (k, name) in head.cells.iter().enumerate() {
            if name.trim().is_empty() {
                push(
                    format!("Linha {}, coluna {}", head.line, k + 1),
                    "cabeçalho vazio".into(),
                );
            }
            let repeats = head
                .cells
                .iter()
                .filter(|n| n.trim() == name.trim())
                .count();
            let first = head.cells.iter().position(|n| n.trim() == name.trim());
            if repeats > 1 && first == Some(k) && !name.trim().is_empty() {
                push(
                    format!("Linha {}, coluna {}", head.line, k + 1),
                    format!("cabeçalho repetido {repeats} vezes"),
                );
            }
        }
    }
    let mut ragged = 0;
    for row in rows.iter().skip(1) {
        if row.cells.len() != width {
            ragged += 1;
            if ragged <= 100 {
                push(
                    format!("Linha {}", row.line),
                    format!("tem {} campos; o cabeçalho tem {width}", row.cells.len()),
                );
            }
        }
    }
    if ragged > 100 {
        push("…".into(), format!("mais {} linhas tortas", ragged - 100));
    }
    if csv.mixed_eol {
        push("Quebras de linha".into(), "mistura LF e CRLF".into());
    }
    if csv.had_bom {
        push(
            "Início".into(),
            "começa com BOM (marca invisível do Excel)".into(),
        );
    }
    let data_rows = rows.len().saturating_sub(1);
    let summary = format!(
        "{data_rows} {} × {width} {}, separado por {}",
        if data_rows == 1 { "linha" } else { "linhas" },
        if width == 1 { "coluna" } else { "colunas" },
        delim_name(delim)
    );
    let mut out = vec![InfoRow {
        label: if problems.is_empty() {
            "✓ Válido".into()
        } else {
            format!(
                "{} {}",
                problems.len(),
                if problems.len() == 1 {
                    "problema"
                } else {
                    "problemas"
                }
            )
        },
        value: summary,
    }];
    out.extend(problems);
    Ok(ToolOutput::Info(out))
}

// ---------------------------------------------------------------------------------------------
// data.stats
// ---------------------------------------------------------------------------------------------

static STATS: ToolSpec = ToolSpec {
    id: "data.stats",
    category: Category::Data,
    also_in: &[],
    name: "Estatística",
    icon: "Σ",
    description: "Média, mediana, moda, desvio e percentis de uma lista de números ou de uma coluna do CSV.",
    keywords: &[
        "média",
        "mediana",
        "moda",
        "desvio",
        "percentil",
        "soma",
        "números",
    ],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "column",
            label: "Coluna do CSV (nome ou número; vazio = um número por linha)",
            group: None,
            kind: OptionKind::Text {
                default: "",
                placeholder: "ex.: valor ou 2",
                multiline: false,
                max_chars: None,
            },
        },
        OptionSpec {
            key: "decimal",
            label: "Separador decimal",
            group: None,
            kind: OptionKind::Choice {
                choices: &[
                    ("auto", "Automático"),
                    ("comma", "Vírgula (1.000,50)"),
                    ("dot", "Ponto (1,000.50)"),
                ],
                default: "auto",
            },
        },
    ],
    variants: &[],
    run: run_stats,
};

/// Lê um número escrito em pt-BR ou em inglês. `auto`: com `.` e `,`, o último é o decimal;
/// só com `,`, é decimal (pt-BR); só com `.`, mais de um `.` são milhares.
pub(crate) fn parse_number(raw: &str, decimal: &str) -> Option<f64> {
    let t = clean_number(raw);
    if t.is_empty() {
        return None;
    }
    let normalized = match decimal {
        "comma" => t.replace('.', "").replacen(',', ".", 1),
        "dot" => t.replace(',', ""),
        _ => {
            let last_dot = t.rfind('.');
            let last_comma = t.rfind(',');
            match (last_dot, last_comma) {
                (Some(d), Some(c)) if c > d => t.replace('.', "").replacen(',', ".", 1),
                (Some(_), Some(_)) => t.replace(',', ""),
                (None, Some(_)) if t.matches(',').count() == 1 => t.replacen(',', ".", 1),
                (None, Some(_)) => t.replace(',', ""),
                (Some(_), None) if t.matches('.').count() > 1 => t.replace('.', ""),
                _ => t,
            }
        }
    };
    let n: f64 = normalized.parse().ok()?;
    n.is_finite().then_some(n)
}

/// O número sem espaços, `R$` e `%`.
fn clean_number(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '\u{a0}' | 'R' | '$' | '%'))
        .collect()
}

/// No modo automático, um ponto único é ambíguo ("1.500" é mil e quinhentos em pt-BR e um e
/// meio em inglês). Decide pela coluna inteira: se nenhum valor tem vírgula e todo valor com
/// ponto termina em exatamente 3 dígitos depois do último ponto (com 1 a 3 dígitos antes do
/// primeiro, sem ser "0.ddd"), o ponto é separador de milhar.
fn dot_is_thousands(raws: &[&str]) -> bool {
    let mut any_dot = false;
    for raw in raws {
        let t = clean_number(raw);
        if t.contains(',') {
            return false;
        }
        let Some((head, frac)) = t.rsplit_once('.') else {
            continue;
        };
        any_dot = true;
        let first = head.split('.').next().unwrap_or_default();
        let int = first.strip_prefix(['-', '+']).unwrap_or(first);
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if frac.len() != 3
            || !digits(frac)
            || !digits(int)
            || int.len() > 3
            || int.trim_start_matches('0').is_empty()
        {
            return false;
        }
    }
    any_dot
}

/// Formata em pt-BR: vírgula decimal, até 6 casas, sem zeros à direita.
pub(crate) fn fmt_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return format!("{n:.0}");
    }
    let s = format!("{n:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.replacen('.', ",", 1)
}

/// Percentil pelo método linear (R-7, o do Excel `PERCENTIL.INC`). `sorted` não vazio.
fn percentile(sorted: &[f64], p: f64) -> f64 {
    let h = (sorted.len() - 1) as f64 * p;
    let lo = h.floor() as usize;
    let hi = h.ceil() as usize;
    sorted[lo] + (h - lo as f64) * (sorted[hi] - sorted[lo])
}

fn run_stats(
    _ctx: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    let decimal = STATS.text(values, "decimal");
    let column = STATS.text(values, "column").trim();
    // Primeiro os textos crus da coluna (ou das linhas), para decidir o separador pela
    // coluna inteira; depois a leitura.
    let mut skipped = 0usize;
    let csv;
    let mut raws: Vec<&str> = Vec::new();
    if column.is_empty() {
        raws.extend(input.lines().filter(|l| !l.trim().is_empty()));
    } else {
        let delim = detect_delimiter(input);
        csv = parse_strict(input, delim)?;
        let mut rows = csv.rows.iter().filter(|r| !is_blank_row(r));
        let head = rows.next().map(|r| r.cells.as_slice()).unwrap_or_default();
        let index = head
            .iter()
            .position(|h| h.trim().eq_ignore_ascii_case(column))
            .or_else(|| column.parse::<usize>().ok().and_then(|n| n.checked_sub(1)))
            .ok_or_else(|| invalid("Essa coluna não existe no cabeçalho do CSV"))?;
        for row in rows {
            match row.cells.get(index) {
                Some(cell) => raws.push(cell),
                None => skipped += 1,
            }
        }
    }
    let decimal = if decimal == "auto" && dot_is_thousands(&raws) {
        "comma"
    } else {
        decimal
    };
    let mut nums: Vec<f64> = Vec::with_capacity(raws.len());
    for raw in &raws {
        match parse_number(raw, decimal) {
            Some(n) => nums.push(n),
            None => skipped += 1,
        }
    }
    if nums.is_empty() {
        return Err(invalid("Nenhum número encontrado (um número por linha)"));
    }
    let n = nums.len() as f64;
    let sum: f64 = nums.iter().sum();
    let mean = sum / n;
    let mut sorted = nums.clone();
    sorted.sort_by(f64::total_cmp);
    let var_pop = nums.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n;
    let var_sample = (nums.len() > 1).then(|| var_pop * n / (n - 1.0));
    // Moda: os valores mais repetidos (se nenhum repete, não há moda).
    let mut runs: Vec<(f64, usize)> = Vec::new();
    for &x in &sorted {
        match runs.last_mut() {
            Some((v, c)) if *v == x => *c += 1,
            _ => runs.push((x, 1)),
        }
    }
    let top = runs.iter().map(|r| r.1).max().unwrap_or(1);
    let mode = if top > 1 {
        runs.iter()
            .filter(|r| r.1 == top)
            .take(5)
            .map(|r| fmt_number(r.0))
            .collect::<Vec<_>>()
            .join("; ")
    } else {
        "nenhum valor se repete".into()
    };
    let q1 = percentile(&sorted, 0.25);
    let q3 = percentile(&sorted, 0.75);
    let iqr = q3 - q1;
    let outliers: Vec<String> = sorted
        .iter()
        .filter(|&&x| x < q1 - 1.5 * iqr || x > q3 + 1.5 * iqr)
        .take(20)
        .map(|&x| fmt_number(x))
        .collect();
    let min = sorted[0];
    let max = sorted[sorted.len() - 1];
    let row = |label: &str, value: String| InfoRow {
        label: label.into(),
        value,
    };
    let undefined = || "indefinido (só 1 valor)".to_string();
    let mut out = vec![
        row("Contagem", nums.len().to_string()),
        row("Soma", fmt_number(sum)),
        row("Média", fmt_number(mean)),
        row("Mediana", fmt_number(percentile(&sorted, 0.5))),
        row("Moda", mode),
        row("Mínimo", fmt_number(min)),
        row("Máximo", fmt_number(max)),
        row("Amplitude", fmt_number(max - min)),
        row(
            "Desvio padrão (amostra)",
            var_sample.map_or_else(undefined, |v| fmt_number(v.sqrt())),
        ),
        row("Desvio padrão (população)", fmt_number(var_pop.sqrt())),
        row(
            "Variância (amostra)",
            var_sample.map_or_else(undefined, fmt_number),
        ),
        row("1º quartil", fmt_number(q1)),
        row("3º quartil", fmt_number(q3)),
        row("Intervalo interquartil", fmt_number(iqr)),
        row("P10", fmt_number(percentile(&sorted, 0.10))),
        row("P90", fmt_number(percentile(&sorted, 0.90))),
        row("P95", fmt_number(percentile(&sorted, 0.95))),
        row("P99", fmt_number(percentile(&sorted, 0.99))),
        row(
            "Fora da curva (1,5 × IQR)",
            if outliers.is_empty() {
                "nenhum".into()
            } else {
                outliers.join("; ")
            },
        ),
    ];
    if skipped > 0 {
        out.push(row(
            "Linhas ignoradas (não são número)",
            skipped.to_string(),
        ));
    }
    Ok(ToolOutput::Info(out))
}

// ---------------------------------------------------------------------------------------------
// data.json_tree
// ---------------------------------------------------------------------------------------------

static JSON_TREE: ToolSpec = ToolSpec {
    id: "data.json_tree",
    category: Category::Data,
    also_in: &[Category::Dev],
    name: "JSON em árvore",
    icon: "{⊢",
    description: "Explora o JSON abrindo e fechando objetos e listas.",
    keywords: &["json", "árvore", "explorar", "visualizar", "viewer"],
    shape: ToolShape::Transform,
    options: &[],
    variants: &[],
    run: run_json_tree,
};

fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut t: String = s.chars().take(max).collect();
        t.push('…');
        t
    }
}

fn to_tree(key: String, j: &Json) -> TreeNode {
    match j {
        Json::Null => TreeNode {
            key,
            kind: "nulo",
            preview: "null".into(),
            children: Vec::new(),
        },
        Json::Bool(b) => TreeNode {
            key,
            kind: "booleano",
            preview: b.to_string(),
            children: Vec::new(),
        },
        Json::Number(n) => TreeNode {
            key,
            kind: "número",
            preview: n.clone(),
            children: Vec::new(),
        },
        Json::String(s) => TreeNode {
            key,
            kind: "texto",
            preview: format!("\"{}\"", short(s, 80)),
            children: Vec::new(),
        },
        Json::Array(items) => TreeNode {
            key,
            kind: "lista",
            preview: format!(
                "[{} {}]",
                items.len(),
                if items.len() == 1 { "item" } else { "itens" }
            ),
            children: items
                .iter()
                .enumerate()
                .map(|(i, v)| to_tree(format!("[{i}]"), v))
                .collect(),
        },
        Json::Object(fields) => TreeNode {
            key,
            kind: "objeto",
            preview: format!(
                "{{{} {}}}",
                fields.len(),
                if fields.len() == 1 { "chave" } else { "chaves" }
            ),
            children: fields.iter().map(|(k, v)| to_tree(k.clone(), v)).collect(),
        },
    }
}

fn run_json_tree(
    _ctx: &ToolCtx<'_>,
    input: &str,
    _values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    let json = json_parse(input).map_err(from_transform)?;
    Ok(ToolOutput::Tree(to_tree("$".into(), &json)))
}

// ---------------------------------------------------------------------------------------------
// data.json_compare
// ---------------------------------------------------------------------------------------------

static JSON_COMPARE: ToolSpec = ToolSpec {
    id: "data.json_compare",
    category: Category::Data,
    also_in: &[Category::Dev],
    name: "Comparar JSON",
    icon: "{≠}",
    description: "Diferenças de verdade entre dois JSON, caminho por caminho, ignorando a ordem das chaves.",
    keywords: &["json", "comparar", "diff", "diferença"],
    shape: ToolShape::Compare,
    options: &[OptionSpec {
        key: "arrays_as_set",
        label: "Listas sem ordem (comparar como conjunto)",
        group: None,
        kind: OptionKind::Toggle { default: false },
    }],
    variants: &[],
    run: run_json_compare,
};

/// Texto canônico de um valor, para comparar e mostrar.
fn canonical(j: &Json) -> String {
    match j {
        Json::Null => "null".into(),
        Json::Bool(b) => b.to_string(),
        Json::Number(n) => canonical_number(n),
        Json::String(s) => json_escape(s),
        Json::Array(items) => format!(
            "[{}]",
            items.iter().map(canonical).collect::<Vec<_>>().join(", ")
        ),
        Json::Object(fields) => {
            let mut sorted: Vec<&(String, Json)> = fields.iter().collect();
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            format!(
                "{{{}}}",
                sorted
                    .iter()
                    .map(|(k, v)| format!("{}: {}", json_escape(k), canonical(v)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    }
}

/// `1.0`, `1` e `1e0` comparam iguais; inteiros enormes continuam exatos (texto).
fn canonical_number(n: &str) -> String {
    let plain = !n.contains(['e', 'E']);
    if plain {
        let neg = n.starts_with('-');
        let body = n.trim_start_matches('-');
        let (int, frac) = body.split_once('.').unwrap_or((body, ""));
        let int = int.trim_start_matches('0');
        let frac = frac.trim_end_matches('0');
        let int = if int.is_empty() { "0" } else { int };
        let sign = if neg && (int != "0" || !frac.is_empty()) {
            "-"
        } else {
            ""
        };
        return if frac.is_empty() {
            format!("{sign}{int}")
        } else {
            format!("{sign}{int}.{frac}")
        };
    }
    // Com expoente: a forma decimal mais curta que volta ao mesmo f64, sem arredondar
    // (`1e-7` é `0.0000001`, diferente de `0`).
    match n.parse::<f64>() {
        // `-0.0` também cai aqui: padrão de float compara por valor.
        Ok(0.0) => "0".into(),
        Ok(f) if f.is_finite() => format!("{f}"),
        _ => n.to_owned(),
    }
}

/// Quantas vezes cada texto canônico aparece.
fn multiset(items: &[String]) -> HashMap<&str, usize> {
    let mut counts = HashMap::with_capacity(items.len());
    for c in items {
        *counts.entry(c.as_str()).or_insert(0) += 1;
    }
    counts
}

/// Tira uma ocorrência de `c`; `false` se não sobrou nenhuma.
fn take_one(counts: &mut HashMap<&str, usize>, c: &str) -> bool {
    match counts.get_mut(c) {
        Some(n) if *n > 0 => {
            *n -= 1;
            true
        }
        _ => false,
    }
}

fn diff_json(path: &str, a: &Json, b: &Json, as_set: bool, out: &mut Vec<DiffLine>) {
    if out.len() > 5000 {
        return;
    }
    match (a, b) {
        (Json::Object(fa), Json::Object(fb)) => {
            // Índices por chave: objetos com dezenas de milhares de chaves não viram O(k²).
            // Chave repetida no mesmo objeto: vale a primeira.
            let mut by_key: HashMap<&str, &Json> = HashMap::with_capacity(fb.len());
            for (k, v) in fb {
                by_key.entry(k.as_str()).or_insert(v);
            }
            let in_a: HashSet<&str> = fa.iter().map(|(k, _)| k.as_str()).collect();
            for (k, va) in fa {
                let p = format!("{path}.{k}");
                match by_key.get(k.as_str()) {
                    Some(vb) => diff_json(&p, va, vb, as_set, out),
                    None => out.push(DiffLine {
                        kind: DiffKind::Removed,
                        text: format!("{p}: {}", short(&canonical(va), 200)),
                    }),
                }
            }
            for (k, vb) in fb {
                if !in_a.contains(k.as_str()) {
                    out.push(DiffLine {
                        kind: DiffKind::Added,
                        text: format!("{path}.{k}: {}", short(&canonical(vb), 200)),
                    });
                }
            }
        }
        (Json::Array(ia), Json::Array(ib)) if as_set => {
            // Conjunto com multiplicidade: cada item de um lado consome um igual do outro,
            // então [1,1,2] e [1,2,2] diferem.
            let ca: Vec<String> = ia.iter().map(canonical).collect();
            let cb: Vec<String> = ib.iter().map(canonical).collect();
            let mut left_b = multiset(&cb);
            for (i, c) in ca.iter().enumerate() {
                if !take_one(&mut left_b, c) {
                    out.push(DiffLine {
                        kind: DiffKind::Removed,
                        text: format!("{path}[{i}]: {}", short(c, 200)),
                    });
                }
            }
            let mut left_a = multiset(&ca);
            for (i, c) in cb.iter().enumerate() {
                if !take_one(&mut left_a, c) {
                    out.push(DiffLine {
                        kind: DiffKind::Added,
                        text: format!("{path}[{i}]: {}", short(c, 200)),
                    });
                }
            }
        }
        (Json::Array(ia), Json::Array(ib)) => {
            for i in 0..ia.len().max(ib.len()) {
                let p = format!("{path}[{i}]");
                match (ia.get(i), ib.get(i)) {
                    (Some(x), Some(y)) => diff_json(&p, x, y, as_set, out),
                    (Some(x), None) => out.push(DiffLine {
                        kind: DiffKind::Removed,
                        text: format!("{p}: {}", short(&canonical(x), 200)),
                    }),
                    (None, Some(y)) => out.push(DiffLine {
                        kind: DiffKind::Added,
                        text: format!("{p}: {}", short(&canonical(y), 200)),
                    }),
                    (None, None) => {}
                }
            }
        }
        _ => {
            let (ca, cb) = (canonical(a), canonical(b));
            if ca != cb {
                out.push(DiffLine {
                    kind: DiffKind::Removed,
                    text: format!("{path}: {}", short(&ca, 200)),
                });
                out.push(DiffLine {
                    kind: DiffKind::Added,
                    text: format!("{path}: {}", short(&cb, 200)),
                });
            }
        }
    }
}

fn parse_side(s: &str, which: &str) -> Result<Json, ToolError> {
    json_parse(s).map_err(|e| invalid(format!("{which}: {}", from_transform(e).message())))
}

fn run_json_compare(
    ctx: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    // Padrão: Entrada × Resultado. Com "colar outro texto": Resultado × o texto colado.
    let (left, right, names) = match ctx.second {
        Some(second) => (input, second, ("Resultado", "Texto colado")),
        None => (ctx.original, input, ("Entrada", "Resultado")),
    };
    let a = parse_side(left, names.0)?;
    let b = parse_side(right, names.1)?;
    let mut out = Vec::new();
    diff_json(
        "$",
        &a,
        &b,
        ToolSpec::bool(values, "arrays_as_set"),
        &mut out,
    );
    if out.is_empty() {
        out.push(DiffLine {
            kind: DiffKind::Same,
            text: "Os dois JSON são iguais (ignorando a ordem das chaves).".into(),
        });
    }
    Ok(ToolOutput::Diff(out))
}

// ---------------------------------------------------------------------------------------------
// data.sql_in
// ---------------------------------------------------------------------------------------------

static SQL_IN: ToolSpec = ToolSpec {
    id: "data.sql_in",
    category: Category::Data,
    also_in: &[Category::Dev],
    name: "Lista → IN do SQL",
    icon: "IN",
    description: "Transforma uma lista, um item por linha, na cláusula IN do SQL, com aspas escapadas.",
    keywords: &["sql", "in", "lista", "where", "query", "consulta"],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "column",
            label: "Coluna (vazio = só a lista)",
            group: None,
            kind: OptionKind::Text {
                default: "id",
                placeholder: "id",
                multiline: false,
                max_chars: None,
            },
        },
        OptionSpec {
            key: "dialect",
            label: "Banco",
            group: None,
            kind: OptionKind::Choice {
                choices: &[
                    ("postgres", "PostgreSQL"),
                    ("mysql", "MySQL/MariaDB"),
                    ("sqlite", "SQLite"),
                    ("sqlserver", "SQL Server"),
                ],
                default: "postgres",
            },
        },
        OptionSpec {
            key: "quotes",
            label: "Aspas nos valores",
            group: None,
            kind: OptionKind::Choice {
                choices: &[
                    ("auto", "Automático"),
                    ("always", "Sempre"),
                    ("never", "Nunca"),
                ],
                default: "auto",
            },
        },
        OptionSpec {
            key: "split_commas",
            label: "Vírgula e ponto e vírgula também separam itens",
            group: None,
            kind: OptionKind::Toggle { default: false },
        },
        OptionSpec {
            key: "dedupe",
            label: "Tirar repetidos",
            group: None,
            kind: OptionKind::Toggle { default: true },
        },
        OptionSpec {
            key: "chunk",
            label: "Itens por bloco (0 = um bloco só; Oracle aceita até 1000)",
            group: None,
            kind: OptionKind::Number {
                min: 0,
                max: 100_000,
                default: 0,
            },
        },
    ],
    variants: &[],
    run: run_sql_in,
};

/// Número que pode ir sem aspas: sem zero à esquerda (que se perderia).
fn sql_numeric(v: &str) -> bool {
    let d = v.strip_prefix('-').unwrap_or(v);
    let (int, frac) = d.split_once('.').unwrap_or((d, ""));
    !int.is_empty()
        && int.bytes().all(|b| b.is_ascii_digit())
        && !(int.len() > 1 && int.starts_with('0'))
        && frac.bytes().all(|b| b.is_ascii_digit())
        && !(d.contains('.') && frac.is_empty())
}

fn run_sql_in(
    _ctx: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    let split_commas = ToolSpec::bool(values, "split_commas");
    let mut items: Vec<String> = Vec::new();
    for line in input.lines() {
        let parts: Vec<&str> = if split_commas {
            line.split([',', ';']).collect()
        } else {
            vec![line]
        };
        for p in parts {
            let t = p.trim();
            if !t.is_empty() {
                items.push(t.to_owned());
            }
        }
    }
    if ToolSpec::bool(values, "dedupe") {
        let mut seen = std::collections::HashSet::new();
        items.retain(|i| seen.insert(i.clone()));
    }
    if items.is_empty() {
        return Err(invalid("Nenhum item: escreva um valor por linha"));
    }
    let quote = match SQL_IN.text(values, "quotes") {
        "always" => true,
        "never" => false,
        _ => !items.iter().all(|i| sql_numeric(i)),
    };
    let dialect = SQL_IN.text(values, "dialect");
    let rendered: Vec<String> = items
        .iter()
        .map(|i| {
            if quote && dialect == "mysql" {
                // No MySQL padrão (sem NO_BACKSLASH_ESCAPES) a barra invertida escapa: `\'`
                // fecharia a aspa errada e `\t` viraria tab. Dobra a barra antes das aspas.
                format!("'{}'", i.replace('\\', "\\\\").replace('\'', "''"))
            } else if quote {
                format!("'{}'", i.replace('\'', "''"))
            } else {
                i.clone()
            }
        })
        .collect();
    let column = SQL_IN.text(values, "column").trim();
    let ident = if column.is_empty() {
        String::new()
    } else {
        match dialect {
            "mysql" => format!("`{}` ", column.replace('`', "``")),
            "sqlserver" => format!("[{}] ", column.replace(']', "]]")),
            _ => format!("\"{}\" ", column.replace('"', "\"\"")),
        }
    };
    let chunk = usize::try_from(SQL_IN.number(values, "chunk")).unwrap_or(0);
    let size = if chunk == 0 { rendered.len() } else { chunk };
    let blocks: Vec<String> = rendered
        .chunks(size.max(1))
        .map(|c| format!("{ident}IN (\n  {}\n)", c.join(", ")))
        .collect();
    let out = if blocks.len() == 1 {
        blocks.into_iter().next().unwrap_or_default()
    } else {
        format!("({})", blocks.join("\nOR "))
    };
    Ok(ToolOutput::Text(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::{OptionValue, run_tool};

    fn ctx(original: &str) -> ToolCtx<'_> {
        ToolCtx::system(original)
    }

    fn with(spec: &ToolSpec, pairs: &[(&str, OptionValue)]) -> OptionValues {
        let mut v = spec.default_values();
        for (k, val) in pairs {
            v.insert((*k).into(), val.clone());
        }
        v
    }

    fn text(spec: &ToolSpec, input: &str, values: &OptionValues) -> String {
        match run_tool(spec, &ctx(input), input, values) {
            Ok(ToolOutput::Text(t)) => t,
            other => panic!("esperava texto, veio {other:?}"),
        }
    }

    fn info(spec: &ToolSpec, input: &str, values: &OptionValues) -> Vec<InfoRow> {
        match run_tool(spec, &ctx(input), input, values) {
            Ok(ToolOutput::Info(rows)) => rows,
            other => panic!("esperava info, veio {other:?}"),
        }
    }

    fn get<'a>(rows: &'a [InfoRow], label: &str) -> &'a str {
        rows.iter()
            .find(|r| r.label == label)
            .map(|r| r.value.as_str())
            .unwrap_or_else(|| panic!("sem {label}: {rows:?}"))
    }

    #[test]
    fn csv_auto_delimiter_semicolon_ptbr() {
        let input = "nome;valor\nA;1,5\n";
        assert_eq!(detect_delimiter(input), b';');
        let v = with(&STATS, &[("column", OptionValue::Text("valor".into()))]);
        let rows = info(&STATS, input, &v);
        assert_eq!(get(&rows, "Média"), "1,5");
    }

    #[test]
    fn csv_quotes_and_newlines_in_cells() {
        let input = "a,b\n\"linha 1\nlinha 2\",\"diz \"\"oi\"\"\"\r\n";
        let csv = parse_csv(input, b',');
        assert_eq!(csv.rows.len(), 2);
        assert_eq!(csv.rows[1].cells, vec!["linha 1\nlinha 2", "diz \"oi\""]);
        let back = text(
            &DELIMITER,
            input,
            &with(&DELIMITER, &[("to", OptionValue::Text("semicolon".into()))]),
        );
        assert_eq!(back, "a;b\n\"linha 1\nlinha 2\";\"diz \"\"oi\"\"\"\n");
    }

    #[test]
    fn csv_json_roundtrip() {
        let csv = "nome,idade,cep\nAna,30,01001000\nBia,,02002000\n";
        let json = text(&CSV_JSON, csv, &CSV_JSON.default_values());
        assert!(json.contains("\"idade\": 30"), "{json}");
        assert!(json.contains("\"idade\": null"), "{json}");
        assert!(json.contains("\"cep\": \"01001000\""), "{json}");
        let back = text(
            &CSV_JSON,
            &json,
            &with(
                &CSV_JSON,
                &[("direction", OptionValue::Text("to_csv".into()))],
            ),
        );
        assert_eq!(back, csv);
    }

    #[test]
    fn json_to_csv_flattens_and_unions_columns() {
        let json = r#"[{"a":1,"b":{"c":"x,y"}},{"a":2,"d":[1,2]}]"#;
        let out = text(
            &CSV_JSON,
            json,
            &with(
                &CSV_JSON,
                &[("direction", OptionValue::Text("to_csv".into()))],
            ),
        );
        assert_eq!(out, "a,b.c,d\n1,\"x,y\",\n2,,1; 2\n");
    }

    #[test]
    fn validate_reports_ragged_rows_with_line_numbers() {
        let rows = info(
            &CSV_VALIDATE,
            "a,b,a\n1,2,3\n4,5\n6,\"7,8\n9,10,11,12",
            &CSV_VALIDATE.default_values(),
        );
        let all: Vec<String> = rows
            .iter()
            .map(|r| format!("{} | {}", r.label, r.value))
            .collect();
        let joined = all.join("\n");
        assert!(
            joined.contains("Linha 3 | tem 2 campos; o cabeçalho tem 3"),
            "{joined}"
        );
        assert!(joined.contains("cabeçalho repetido 2 vezes"), "{joined}");
        assert!(
            joined.contains("Linha 4, coluna 3 | aspas abertas"),
            "{joined}"
        );
        let ok = info(
            &CSV_VALIDATE,
            "a,b\n1,2\n3,4",
            &CSV_VALIDATE.default_values(),
        );
        assert_eq!(ok[0].label, "✓ Válido");
        assert_eq!(ok[0].value, "2 linhas × 2 colunas, separado por vírgula");
    }

    #[test]
    fn stats_percentiles_known_values() {
        let input: String = (1..=100).map(|n| format!("{n}\n")).collect();
        let rows = info(&STATS, &input, &STATS.default_values());
        assert_eq!(get(&rows, "Mediana"), "50,5");
        assert_eq!(get(&rows, "P90"), "90,1");
        assert_eq!(get(&rows, "Soma"), "5050");
        assert_eq!(get(&rows, "Moda"), "nenhum valor se repete");
    }

    #[test]
    fn stats_reads_ptbr_and_counts_skipped() {
        let rows = info(
            &STATS,
            "1,5\n2.5\n1.000,50\nabc\n -4 \n",
            &STATS.default_values(),
        );
        assert_eq!(get(&rows, "Contagem"), "4");
        assert_eq!(get(&rows, "Máximo"), "1000,5");
        assert_eq!(get(&rows, "Linhas ignoradas (não são número)"), "1");
        let one = info(&STATS, "7", &STATS.default_values());
        assert_eq!(
            get(&one, "Desvio padrão (amostra)"),
            "indefinido (só 1 valor)"
        );
    }

    #[test]
    fn json_compare_ignores_key_order() {
        let a = r#"{"a":1,"b":[1,2],"c":{"d":"x"}}"#;
        let b = r#"{"c":{"d":"y"},"b":[1,2,3],"a":1.0}"#;
        let c = ToolCtx {
            second: None,
            ..ctx(a)
        };
        let Ok(ToolOutput::Diff(lines)) =
            run_tool(&JSON_COMPARE, &c, b, &JSON_COMPARE.default_values())
        else {
            panic!("esperava diff");
        };
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, vec!["$.b[2]: 3", "$.c.d: \"x\"", "$.c.d: \"y\""]);
        let same = r#"{"b":[1,2],"c":{"d":"x"},"a":1}"#;
        let Ok(ToolOutput::Diff(eq)) =
            run_tool(&JSON_COMPARE, &ctx(a), same, &JSON_COMPARE.default_values())
        else {
            panic!("esperava diff");
        };
        assert_eq!(eq[0].kind, DiffKind::Same);
    }

    #[test]
    fn json_compare_uses_second_and_reports_side() {
        let c = ToolCtx {
            second: Some("{\"a\":1,}"),
            ..ctx("{}")
        };
        let err = run_tool(
            &JSON_COMPARE,
            &c,
            "{\"a\":1}",
            &JSON_COMPARE.default_values(),
        )
        .unwrap_err();
        let msg = err.message();
        assert!(
            msg.starts_with("Texto colado: JSON inválido na linha 1"),
            "{msg}"
        );
    }

    #[test]
    fn sql_in_escapes_quotes() {
        let out = text(
            &SQL_IN,
            "10\n20\n10\nO'Brien\n abc \n\n007",
            &SQL_IN.default_values(),
        );
        assert_eq!(
            out,
            "\"id\" IN (\n  '10', '20', 'O''Brien', 'abc', '007'\n)"
        );
        let nums = text(&SQL_IN, "1\n2\n-4\n3.5", &SQL_IN.default_values());
        assert_eq!(nums, "\"id\" IN (\n  1, 2, -4, 3.5\n)");
        let zero = text(&SQL_IN, "1\n007", &SQL_IN.default_values());
        assert!(zero.contains("'007'"), "{zero}");
    }

    #[test]
    fn sql_in_chunks_and_dialects() {
        let v = with(
            &SQL_IN,
            &[
                ("chunk", OptionValue::Number(2)),
                ("dialect", OptionValue::Text("mysql".into())),
            ],
        );
        let out = text(&SQL_IN, "1\n2\n3", &v);
        assert_eq!(out, "(`id` IN (\n  1, 2\n)\nOR `id` IN (\n  3\n))");
    }

    #[test]
    fn csv_table_pads_and_keeps_blank_rows() {
        let Ok(ToolOutput::Table(t)) = run_tool(
            &CSV_TABLE,
            &ctx(""),
            "a,b,c\n1,2\n,,\n3,4,5\n",
            &CSV_TABLE.default_values(),
        ) else {
            panic!("esperava tabela");
        };
        assert_eq!(t.headers, vec!["a", "b", "c"]);
        assert_eq!(t.rows.len(), 3);
        assert_eq!(t.rows[0], vec!["1", "2", ""]);
    }

    #[test]
    fn csv_clean_trims_dedupes_and_keeps_crlf() {
        let v = with(&CSV_CLEAN, &[("dedupe", OptionValue::Bool(true))]);
        let out = text(&CSV_CLEAN, "nome;idade\r\n  Ana ;30\r\nAna;30\r\n;\r\n", &v);
        assert_eq!(out, "nome;idade\r\nAna;30\r\n");
    }

    #[test]
    fn unterminated_quote_is_an_error_with_position() {
        let err = run_tool(
            &CSV_JSON,
            &ctx(""),
            "a,b\n1,\"2\n",
            &CSV_JSON.default_values(),
        )
        .unwrap_err();
        assert_eq!(
            err.message(),
            "CSV com aspas abertas na linha 2, coluna 3, sem fechar"
        );
    }

    #[test]
    fn json_tree_kinds_and_previews() {
        let Ok(ToolOutput::Tree(root)) = run_tool(
            &JSON_TREE,
            &ctx(""),
            r#"{"a":[1,{"b":null}],"c":"x"}"#,
            &OptionValues::new(),
        ) else {
            panic!("esperava árvore");
        };
        assert_eq!(root.preview, "{2 chaves}");
        assert_eq!(root.children[0].preview, "[2 itens]");
        assert_eq!(root.children[0].children[1].children[0].kind, "nulo");
        assert_eq!(root.children[1].preview, "\"x\"");
    }

    #[test]
    fn big_numbers_stay_exact() {
        let json = text(
            &CSV_JSON,
            "n\n12345678901234567890\n",
            &CSV_JSON.default_values(),
        );
        assert!(json.contains("12345678901234567890"), "{json}");
        assert_eq!(canonical_number("1.0"), "1");
        assert_eq!(canonical_number("-0.0"), "0");
        assert_eq!(
            canonical_number("12345678901234567890"),
            "12345678901234567890"
        );
    }

    // --- Regressões da revisão A ---------------------------------------------------------

    #[test]
    fn csv_table_refuses_huge_grid_before_allocating() {
        // Uma linha com 400 mil vírgulas e 300 mil linhas vazias: completar a grade criaria
        // ~1e11 células. Tem de recusar antes de alocar, não morrer por falta de memória.
        let input = format!("{}\n{}", ",".repeat(400_000), "\n".repeat(300_000));
        let v = with(
            &CSV_TABLE,
            &[("delimiter", OptionValue::Text("comma".into()))],
        );
        let out = run_csv_table(&ctx(&input), &input, &v);
        assert_eq!(out, Err(ToolError::TooLarge));
        // Uma grade comum continua passando.
        let ok = run_csv_table(&ctx("a,b\n1\n"), "a,b\n1\n", &v);
        let Ok(ToolOutput::Table(t)) = ok else {
            panic!("esperava tabela: {ok:?}");
        };
        assert_eq!(t.rows, vec![vec!["1".to_owned(), String::new()]]);
    }

    #[test]
    fn csv_clean_pad_refuses_huge_grid_before_allocating() {
        let input = format!("a{}\n{}", ",".repeat(400_000), "x\n".repeat(300_000));
        let v = with(
            &CSV_CLEAN,
            &[
                ("delimiter", OptionValue::Text("comma".into())),
                ("pad", OptionValue::Bool(true)),
            ],
        );
        assert_eq!(
            run_csv_clean(&ctx(&input), &input, &v),
            Err(ToolError::TooLarge)
        );
        let small = text(&CSV_CLEAN, "a,b\n1\n", &v);
        assert_eq!(small, "a,b\n1,\n");
    }

    #[test]
    fn json_to_csv_refuses_huge_grid_before_allocating() {
        // 80 mil objetos, cada um com uma chave diferente: uma matriz 80k × 80k.
        let mut input = String::from("[");
        for i in 0..80_000 {
            if i > 0 {
                input.push(',');
            }
            let _ = write!(input, "{{\"k{i}\":1}}");
        }
        input.push(']');
        let started = std::time::Instant::now();
        assert_eq!(json_to_csv(&input, b',', true), Err(ToolError::TooLarge));
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
        // Chaves que se repetem em ordem diferente seguem a ordem de primeira aparição.
        let ok = json_to_csv(r#"[{"a":1,"b":2},{"b":3,"c":4}]"#, b',', true).unwrap();
        assert_eq!(ok, "a,b,c\n1,2,\n,3,4\n");
    }

    fn compare(a: &str, b: &str, as_set: bool) -> Vec<(DiffKind, String)> {
        let v = with(
            &JSON_COMPARE,
            &[("arrays_as_set", OptionValue::Bool(as_set))],
        );
        let Ok(ToolOutput::Diff(lines)) = run_tool(&JSON_COMPARE, &ctx(a), b, &v) else {
            panic!("esperava diff");
        };
        lines.into_iter().map(|l| (l.kind, l.text)).collect()
    }

    fn same(a: &str, b: &str) -> bool {
        compare(a, b, false)
            .first()
            .is_some_and(|l| l.0 == DiffKind::Same)
    }

    #[test]
    fn json_compare_exponent_numbers_are_not_rounded() {
        assert!(!same(r#"{"x":1e-7}"#, r#"{"x":0}"#));
        assert!(!same(r#"{"x":1.0000001e0}"#, r#"{"x":1}"#));
        assert!(same(r#"{"x":1e0}"#, r#"{"x":1}"#));
        assert!(same(r#"{"x":1E2}"#, r#"{"x":100.0}"#));
        assert!(same(r#"{"x":1e-7}"#, r#"{"x":0.0000001}"#));
        assert!(same(r#"{"x":-0e0}"#, r#"{"x":0}"#));
        assert!(same(r#"{"x":2.5e1}"#, r#"{"x":25}"#));
    }

    #[test]
    fn json_compare_set_mode_counts_multiplicity() {
        let lines = compare("[1,1,2]", "[1,2,2]", true);
        assert_eq!(
            lines,
            vec![
                (DiffKind::Removed, "$[1]: 1".to_owned()),
                (DiffKind::Added, "$[2]: 2".to_owned()),
            ]
        );
        assert_eq!(compare("[2,1,1]", "[1,2,1]", true)[0].0, DiffKind::Same);
    }

    #[test]
    fn json_compare_big_sets_and_objects_are_fast() {
        let ids: Vec<String> = (0..100_000).map(|i| i.to_string()).collect();
        let a = format!("[{}]", ids.join(","));
        let rev: Vec<&str> = ids.iter().rev().map(String::as_str).collect();
        let b = format!("[{}]", rev.join(","));
        let started = std::time::Instant::now();
        assert_eq!(compare(&a, &b, true)[0].0, DiffKind::Same);
        let keys: Vec<String> = (0..50_000).map(|i| format!("\"k{i}\":{i}")).collect();
        let oa = format!("{{{}}}", keys.join(","));
        let rk: Vec<&str> = keys.iter().rev().map(String::as_str).collect();
        let ob = format!("{{{}}}", rk.join(","));
        assert!(same(&oa, &ob));
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
        // Chave que falta e chave nova continuam aparecendo.
        let lines = compare(r#"{"a":1,"b":2}"#, r#"{"b":2,"c":3}"#, false);
        assert_eq!(
            lines,
            vec![
                (DiffKind::Removed, "$.a: 1".to_owned()),
                (DiffKind::Added, "$.c: 3".to_owned()),
            ]
        );
    }

    #[test]
    fn sql_in_mysql_escapes_backslash() {
        let input = "C:\\temp\\\nO'Brien\n";
        let mysql = text(
            &SQL_IN,
            input,
            &with(&SQL_IN, &[("dialect", OptionValue::Text("mysql".into()))]),
        );
        assert_eq!(mysql, "`id` IN (\n  'C:\\\\temp\\\\', 'O''Brien'\n)");
        // Nos outros bancos a barra invertida é literal e fica como está.
        let pg = text(&SQL_IN, input, &SQL_IN.default_values());
        assert_eq!(pg, "\"id\" IN (\n  'C:\\temp\\', 'O''Brien'\n)");
    }

    #[test]
    fn stats_auto_reads_single_dot_thousands_by_column() {
        let lines = info(&STATS, "R$ 1.500\n2.300\n", &STATS.default_values());
        assert_eq!(get(&lines, "Soma"), "3800");
        // Com um valor que não tem 3 dígitos depois do ponto, o ponto é decimal.
        let mixed = info(&STATS, "1.500\n2.3\n", &STATS.default_values());
        assert_eq!(get(&mixed, "Soma"), "3,8");
        // Com vírgula em algum valor, a coluna não é de milhar com ponto.
        let comma = info(&STATS, "1.500\n2,5\n", &STATS.default_values());
        assert_eq!(get(&comma, "Soma"), "4");
        // "0.125" não é milhar.
        let zero = info(&STATS, "0.125\n0.250\n", &STATS.default_values());
        assert_eq!(get(&zero, "Soma"), "0,375");
        // A mesma regra vale para uma coluna do CSV.
        let csv = info(
            &STATS,
            "nome,valor\nA,1.500\nB,2.300\nC,\n",
            &with(&STATS, &[("column", OptionValue::Text("valor".into()))]),
        );
        assert_eq!(get(&csv, "Soma"), "3800");
        // Escolhido "Ponto", vale o ponto decimal.
        let dot = info(
            &STATS,
            "1.500\n2.300\n",
            &with(&STATS, &[("decimal", OptionValue::Text("dot".into()))]),
        );
        assert_eq!(get(&dot, "Soma"), "3,8");
    }

    #[test]
    fn registered_and_ids_match_plan() {
        let ids: Vec<&str> = TOOLS.iter().map(|t| t.id).collect();
        assert_eq!(
            ids,
            vec![
                "data.csv_table",
                "data.csv_clean",
                "data.csv_json",
                "data.delimiter",
                "data.csv_validate",
                "data.stats",
                "data.json_tree",
                "data.json_compare",
                "data.sql_in"
            ]
        );
        for t in TOOLS {
            assert!(
                crate::studio::tool(t.id).is_some(),
                "{} fora do registro",
                t.id
            );
            assert!(t.icon.chars().count() <= 3, "{}", t.id);
        }
    }
}
