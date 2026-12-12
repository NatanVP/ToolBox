//! Ferramentas de Texto do Estúdio.
//!
//! Parte 1 (Task 4): Limpar, Caixa, Ordenar, Localizar e substituir, Extrair, Contar,
//! Comparar, Remover acentos, Prefixo e sufixo, Juntar e quebrar e Numerar. A parte 2
//! (Task 5): Slug, Lorem ipsum, Ocultar dados, Invisíveis, Tags HTML, Markdown ⇄ HTML, Sumário,
//! Texto estilizado, Formatar Markdown e Repetidas, em seções depois das da parte 1.
//!
//! Comportamento a partir das notas de `docs/research/estudio/jellykit-leva1.md`; nenhum
//! código do site. Toda ferramenta de linhas preserva o terminador (CRLF ou LF) e a presença
//! ou ausência da quebra final, com `split_lines`/`join_lines` de [`crate::transform`].
//! Mensagens de erro dizem onde, nunca o conteúdo.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::{Regex, RegexBuilder};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

use crate::studio::{
    Category, DiffKind, DiffLine, InfoRow, OptionKind, OptionSpec, OptionValue, OptionValues,
    ToolCtx, ToolError, ToolOutput, ToolShape, ToolSpec, Variant,
};
use crate::transform::{self, Case, MAX_OUTPUT};

/// As ferramentas de Texto, na ordem de fábrica.
pub static TOOLS: &[&ToolSpec] = &[
    &CLEAN,
    &CASE,
    &SORT,
    &REPLACE,
    &EXTRACT,
    &STATS,
    &COMPARE,
    &UNACCENT,
    &AFFIX,
    &JOIN_SPLIT,
    &NUMBER_LINES,
    &SLUG,
    &LOREM,
    &REDACT,
    &INVISIBLE,
    &STRIP_HTML,
    &MARKDOWN_HTML,
    &MARKDOWN_TOC,
    &FANCY,
    &MARKDOWN_FORMAT,
    &REPEATED,
];

// ---------------------------------------------------------------------------------------------
// Ajudantes comuns

type Run = Result<ToolOutput, ToolError>;

fn done(text: String) -> Run {
    Ok(ToolOutput::Text(text))
}

/// Liga/desliga. Valor ausente vale o padrão do spec ([`ToolSpec::bool`] assume desligado,
/// e aqui há opções ligadas de fábrica).
fn flag(spec: &ToolSpec, values: &OptionValues, key: &str) -> bool {
    match values.get(key) {
        Some(OptionValue::Bool(b)) => *b,
        _ => spec
            .options
            .iter()
            .any(|o| o.key == key && matches!(o.kind, OptionKind::Toggle { default: true })),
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

const fn in_group(mut option: OptionSpec, group: &'static str) -> OptionSpec {
    option.group = Some(group);
    option
}

/// Junta linhas donas, com o terminador e a quebra final do original.
fn join_owned(lines: &[String], eol: &str, trailing: bool) -> String {
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    transform::join_lines(&refs, eol, trailing)
}

/// `\n`, `\t`, `\r` e `\\` digitados nos campos de texto.
fn unescape(s: &str) -> Cow<'_, str> {
    if !s.contains('\\') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    Cow::Owned(out)
}

/// Quantidade de grafemas (um emoji com tom de pele conta 1).
fn graphemes(s: &str) -> usize {
    s.graphemes(true).count()
}

/// Inteiro com separador de milhar pt-BR: 1.500.
fn fmt_int(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

/// Regex fixa do código: compilada uma vez; um teste garante que todas compilam.
type Fixed = LazyLock<Result<Regex, regex::Error>>;

fn fixed(re: &'static Fixed) -> Result<&'static Regex, ToolError> {
    re.as_ref().map_err(|_| ToolError::Invalid {
        message: "Erro interno numa expressão regular fixa.".into(),
    })
}

/// Regex digitada pela pessoa. O erro diz a coluna, sem repetir o padrão.
fn user_regex(pattern: &str, case_insensitive: bool) -> Result<Regex, ToolError> {
    RegexBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .build()
        .map_err(|e| regex_error(pattern, case_insensitive, &e))
}

fn regex_error(pattern: &str, case_insensitive: bool, error: &regex::Error) -> ToolError {
    let message = match error {
        regex::Error::CompiledTooBig(_) => "Expressão regular grande demais.".to_string(),
        _ => {
            let parsed = regex_syntax::ParserBuilder::new()
                .case_insensitive(case_insensitive)
                .build()
                .parse(pattern);
            let column = match &parsed {
                Err(regex_syntax::Error::Parse(e)) => Some(e.span().start.column),
                Err(regex_syntax::Error::Translate(e)) => Some(e.span().start.column),
                _ => None,
            };
            match column {
                Some(c) => format!("Expressão regular inválida na coluna {c}."),
                None => "Expressão regular inválida.".to_string(),
            }
        }
    };
    ToolError::Invalid { message }
}

/// Troca cada ocorrência, parando com [`ToolError::TooLarge`] assim que a saída passa do teto
/// (uma troca curta por uma longa, num texto de 1 MiB, chegaria a gigabytes).
pub(crate) fn replace_capped(
    re: &Regex,
    input: &str,
    with: &str,
    expand: bool,
) -> Result<String, ToolError> {
    let mut out = String::with_capacity(input.len());
    let mut last = 0;
    for caps in re.captures_iter(input) {
        let Some(m) = caps.get(0) else {
            continue;
        };
        out.push_str(&input[last..m.start()]);
        if expand {
            caps.expand(with, &mut out);
        } else {
            out.push_str(with);
        }
        last = m.end();
        if out.len() > MAX_OUTPUT {
            return Err(ToolError::TooLarge);
        }
    }
    out.push_str(&input[last..]);
    Ok(out)
}

/// Aplica `f` só às linhas com conteúdo, como `transform::sort_content`: as linhas em branco
/// das bordas ficam onde estavam e as do meio saem.
fn with_content<'a>(lines: &mut Vec<&'a str>, f: impl FnOnce(&mut Vec<&'a str>)) {
    let blank = |l: &&str| l.trim().is_empty();
    let (Some(first), Some(last)) = (
        lines.iter().position(|l| !blank(l)),
        lines.iter().rposition(|l| !blank(l)),
    ) else {
        return;
    };
    let mut body: Vec<&str> = lines[first..=last]
        .iter()
        .copied()
        .filter(|l| !blank(l))
        .collect();
    f(&mut body);
    lines.splice(first..=last, body);
}

// ---------------------------------------------------------------------------------------------
// Limpar texto

static CLEAN: ToolSpec = ToolSpec {
    id: "text.clean",
    category: Category::Text,
    also_in: &[],
    name: "Limpar texto",
    icon: "¶",
    description: "Apara as linhas, tira linhas vazias, repetidas, numeração, links e e-mails.",
    keywords: &[
        "limpar",
        "aparar",
        "trim",
        "espaços",
        "linhas vazias",
        "duplicadas",
        "repetidas",
        "aspas",
        "clean",
    ],
    shape: ToolShape::Transform,
    options: &[
        in_group(
            toggle("trim", "Aparar espaços de cada linha", true),
            "Espaços",
        ),
        in_group(
            toggle(
                "collapse",
                "Juntar espaços repetidos (tab e NBSP também)",
                false,
            ),
            "Espaços",
        ),
        in_group(
            toggle("remove_empty", "Remover linhas vazias", true),
            "Linhas",
        ),
        in_group(
            toggle("dedupe", "Remover linhas repetidas", false),
            "Linhas",
        ),
        in_group(
            toggle("dedupe_case", "Repetidas: ignorar maiúsculas", false),
            "Linhas",
        ),
        in_group(
            toggle("dedupe_accents", "Repetidas: ignorar acentos", false),
            "Linhas",
        ),
        in_group(
            toggle("strip_numbers", "Remover numeração no início", false),
            "Linhas",
        ),
        in_group(toggle("remove_urls", "Remover links", false), "Remover"),
        in_group(toggle("remove_emails", "Remover e-mails", false), "Remover"),
        in_group(
            toggle("straight_quotes", "Aspas tipográficas → retas", false),
            "Remover",
        ),
    ],
    variants: &[],
    run: clean,
};

fn clean(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let on = |key| flag(&CLEAN, v, key);
    let url = if on("remove_urls") {
        Some(fixed(&URL_RE)?)
    } else {
        None
    };
    let email = if on("remove_emails") {
        Some(fixed(&EMAIL_RE)?)
    } else {
        None
    };
    let numbers = if on("strip_numbers") {
        Some(fixed(&LINE_NUMBER_RE)?)
    } else {
        None
    };
    let (lines, eol, trailing) = transform::split_lines(input);
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    for line in lines {
        let mut line: Cow<'_, str> = Cow::Borrowed(line);
        if let Some(re) = email {
            line = Cow::Owned(re.replace_all(&line, "").into_owned());
        }
        if let Some(re) = url {
            line = Cow::Owned(re.replace_all(&line, "").into_owned());
        }
        if on("straight_quotes") {
            line = Cow::Owned(straight_quotes(&line));
        }
        if let Some(re) = numbers {
            line = Cow::Owned(re.replace(&line, "").into_owned());
        }
        if on("collapse") {
            line = Cow::Owned(collapse_spaces(&line));
        }
        if on("trim") {
            line = Cow::Owned(line.trim().to_string());
        }
        out.push(line.into_owned());
    }
    if on("remove_empty") {
        out.retain(|l| !l.trim().is_empty());
    }
    if on("dedupe") {
        let (case, accents) = (on("dedupe_case"), on("dedupe_accents"));
        let mut seen = HashSet::new();
        out.retain(|l| {
            // Linhas em branco ficam isentas (como em Ordenar): senão os parágrafos colam.
            if l.trim().is_empty() {
                return true;
            }
            let mut key = Cow::Borrowed(l.as_str());
            if accents {
                key = Cow::Owned(unaccent(&key, false, false));
            }
            if case {
                key = Cow::Owned(key.to_lowercase());
            }
            seen.insert(key.into_owned())
        });
    }
    done(join_owned(&out, eol, trailing))
}

/// Espaço "de largura": espaço, tab, NBSP e os espaços tipográficos.
fn is_blank(c: char) -> bool {
    c == ' '
        || c == '\t'
        || c == '\u{a0}'
        || c == '\u{202f}'
        || c == '\u{3000}'
        || ('\u{2000}'..='\u{200a}').contains(&c)
}

fn collapse_spaces(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_run = false;
    for c in line.chars() {
        if is_blank(c) {
            if !in_run {
                out.push(' ');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

fn straight_quotes(line: &str) -> String {
    line.chars()
        .map(|c| match c {
            '“' | '”' | '„' | '‟' | '«' | '»' | '″' => '"',
            '‘' | '’' | '‚' | '‛' | '‹' | '›' | '′' => '\'',
            other => other,
        })
        .collect()
}

/// Numeração no início da linha: `1. `, `2) `, `3: `, `10 - `, `4\t`. "10 itens" não é
/// numeração.
static LINE_NUMBER_RE: Fixed =
    LazyLock::new(|| Regex::new(r"^\s*[0-9]+(?:\s*[.):]\s*|\s*-\s+|\t\s*)"));

// ---------------------------------------------------------------------------------------------
// Caixa

const CASE_CHOICES: &[(&str, &str)] = &[
    ("upper", "MAIÚSCULAS"),
    ("lower", "minúsculas"),
    ("title", "Título"),
    ("sentence", "Frase"),
    ("camel", "camelCase"),
    ("pascal", "PascalCase"),
    ("snake", "snake_case"),
    ("kebab", "kebab-case"),
    ("constant", "CONSTANTE"),
    ("dot", "dot.case"),
    ("path", "path/case"),
];

static CASE: ToolSpec = ToolSpec {
    id: "text.case",
    category: Category::Text,
    also_in: &[Category::Dev],
    name: "Caixa",
    icon: "Aa",
    description: "Maiúsculas, minúsculas, título, frase e casos de código (camel, snake…).",
    keywords: &[
        "maiúsculas",
        "minúsculas",
        "caixa alta",
        "caixa baixa",
        "título",
        "camelcase",
        "snake_case",
        "kebab",
        "case",
        "upper",
        "lower",
    ],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "case",
            label: "Caixa",
            group: None,
            kind: OptionKind::Choice {
                choices: CASE_CHOICES,
                default: "upper",
            },
        },
        toggle(
            "strip_accents",
            "Sem acentos nos casos de código (camel, snake…)",
            true,
        ),
        toggle(
            "pt_title",
            "Título em pt-BR (de, da, e… ficam minúsculas)",
            true,
        ),
    ],
    variants: &[
        Variant {
            id: "upper",
            label: "MAIÚSCULAS",
            icon: "AB",
            preset: &[("case", "upper")],
        },
        Variant {
            id: "lower",
            label: "minúsculas",
            icon: "ab",
            preset: &[("case", "lower")],
        },
        Variant {
            id: "title",
            label: "Título",
            icon: "Ab",
            preset: &[("case", "title")],
        },
        Variant {
            id: "sentence",
            label: "Frase",
            icon: "Ab.",
            preset: &[("case", "sentence")],
        },
        Variant {
            id: "camel",
            label: "camelCase",
            icon: "aB",
            preset: &[("case", "camel")],
        },
        Variant {
            id: "pascal",
            label: "PascalCase",
            icon: "AbC",
            preset: &[("case", "pascal")],
        },
        Variant {
            id: "snake",
            label: "snake_case",
            icon: "a_b",
            preset: &[("case", "snake")],
        },
        Variant {
            id: "kebab",
            label: "kebab-case",
            icon: "a-b",
            preset: &[("case", "kebab")],
        },
        Variant {
            id: "constant",
            label: "CONSTANTE",
            icon: "A_B",
            preset: &[("case", "constant")],
        },
        Variant {
            id: "dot",
            label: "dot.case",
            icon: "a.b",
            preset: &[("case", "dot")],
        },
        Variant {
            id: "path",
            label: "path/case",
            icon: "a/b",
            preset: &[("case", "path")],
        },
    ],
    run: case,
};

fn case(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let which = CASE.text(v, "case");
    let code = |case: Option<Case>, sep: &str| {
        let src = if flag(&CASE, v, "strip_accents") {
            Cow::Owned(unaccent(input, false, true))
        } else {
            Cow::Borrowed(input)
        };
        transform::per_line(&src, |words| match case {
            Some(case) => transform::join_case(words, case),
            None => words
                .iter()
                .map(|w| w.to_lowercase())
                .collect::<Vec<_>>()
                .join(sep),
        })
    };
    let out = match which {
        "lower" => input.to_lowercase(),
        "title" if flag(&CASE, v, "pt_title") => transform::title_case(input),
        "title" => simple_title(input),
        "sentence" => sentence_case(input),
        "camel" => code(Some(Case::Camel), ""),
        "pascal" => code(Some(Case::Pascal), ""),
        "snake" => code(Some(Case::Snake), ""),
        "kebab" => code(Some(Case::Kebab), ""),
        "constant" => code(Some(Case::Constant), ""),
        "dot" => code(None, "."),
        "path" => code(None, "/"),
        _ => input.to_uppercase(),
    };
    done(out)
}

/// Maiúscula no começo de cada palavra; o resto minúsculo.
fn simple_title(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut at_start = true;
    for c in input.chars() {
        if c.is_whitespace() {
            at_start = true;
            out.push(c);
        } else if c.is_alphanumeric() {
            if at_start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            at_start = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// Tudo minúsculo, com maiúscula no começo do texto, de cada linha e depois de `.`, `!`, `?`
/// ou `…` seguidos de espaço.
fn sentence_case(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut capital = true;
    let mut after_end = false;
    for c in input.chars() {
        if c == '\n' {
            capital = true;
            after_end = false;
            out.push(c);
        } else if c.is_alphanumeric() {
            if capital {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            capital = false;
            after_end = false;
        } else {
            if matches!(c, '.' | '!' | '?' | '…') {
                after_end = true;
            } else if c.is_whitespace() && after_end {
                capital = true;
            }
            out.push(c);
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Ordenar linhas

static SORT: ToolSpec = ToolSpec {
    id: "text.sort",
    category: Category::Text,
    also_in: &[],
    name: "Ordenar linhas",
    icon: "A↓",
    description: "A→Z em pt-BR, Z→A, natural (2 antes de 10), por tamanho, inverter ou embaralhar.",
    keywords: &[
        "ordenar",
        "ordem",
        "alfabética",
        "sort",
        "inverter",
        "embaralhar",
        "aleatório",
        "natural",
    ],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "order",
            label: "Ordem",
            group: None,
            kind: OptionKind::Choice {
                choices: &[
                    ("az", "A → Z"),
                    ("za", "Z → A"),
                    ("natural", "Natural (2 antes de 10)"),
                    ("length", "Por tamanho"),
                    ("reverse", "Inverter"),
                    ("shuffle", "Embaralhar"),
                ],
                default: "az",
            },
        },
        toggle("dedupe", "Tirar linhas repetidas", false),
    ],
    variants: &[
        Variant {
            id: "az",
            label: "A → Z",
            icon: "A→Z",
            preset: &[("order", "az")],
        },
        Variant {
            id: "za",
            label: "Z → A",
            icon: "Z→A",
            preset: &[("order", "za")],
        },
        Variant {
            id: "natural",
            label: "Natural",
            icon: "1→9",
            preset: &[("order", "natural")],
        },
        Variant {
            id: "length",
            label: "Por tamanho",
            icon: "≤",
            preset: &[("order", "length")],
        },
        Variant {
            id: "reverse",
            label: "Inverter",
            icon: "⇅",
            preset: &[("order", "reverse")],
        },
        Variant {
            id: "shuffle",
            label: "Embaralhar",
            icon: "⤨",
            preset: &[("order", "shuffle")],
        },
    ],
    run: sort,
};

fn sort(ctx: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let (mut lines, eol, trailing) = transform::split_lines(input);
    if flag(&SORT, v, "dedupe") {
        let mut seen = HashSet::new();
        lines.retain(|l| l.trim().is_empty() || seen.insert(*l));
    }
    match SORT.text(v, "order") {
        "za" => transform::sort_content(&mut lines, |a, b| transform::collate(b, a)),
        "natural" => transform::sort_content(&mut lines, natural_cmp),
        "length" => transform::sort_content(&mut lines, |a, b| {
            graphemes(a)
                .cmp(&graphemes(b))
                .then_with(|| transform::collate(a, b))
        }),
        "reverse" => lines.reverse(),
        "shuffle" => {
            let mut result = Ok(());
            with_content(&mut lines, |body| result = shuffle(ctx, body));
            result?;
        }
        _ => transform::sort_content(&mut lines, transform::collate),
    }
    done(transform::join_lines(&lines, eol, trailing))
}

/// Fisher–Yates com os bytes do [`ToolCtx::random`].
fn shuffle(ctx: &ToolCtx<'_>, items: &mut [&str]) -> Result<(), ToolError> {
    if items.len() < 2 {
        return Ok(());
    }
    let mut bytes = vec![0u8; items.len() * 8];
    (ctx.random)(&mut bytes)?;
    for i in (1..items.len()).rev() {
        let mut word = [0u8; 8];
        word.copy_from_slice(&bytes[i * 8..i * 8 + 8]);
        // O módulo tem viés desprezível para listas de texto (bem menos que 2^64 linhas).
        let j = (u64::from_le_bytes(word) % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
    Ok(())
}

/// Ordem natural: trechos de dígitos comparados pelo valor, o resto pela colação pt-BR.
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (ta, tb) = (natural_chunks(a), natural_chunks(b));
    for (x, y) in ta.iter().zip(&tb) {
        let ord = match (x, y) {
            (Chunk::Num(x), Chunk::Num(y)) => {
                let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                x.len().cmp(&y.len()).then_with(|| x.cmp(y))
            }
            (Chunk::Num(_), Chunk::Text(_)) => Ordering::Less,
            (Chunk::Text(_), Chunk::Num(_)) => Ordering::Greater,
            (Chunk::Text(x), Chunk::Text(y)) => x
                .chars()
                .map(transform::fold_char)
                .cmp(y.chars().map(transform::fold_char)),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    ta.len()
        .cmp(&tb.len())
        .then_with(|| transform::collate(a, b))
}

enum Chunk<'a> {
    Num(&'a str),
    Text(&'a str),
}

fn natural_chunks(s: &str) -> Vec<Chunk<'_>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut digit: Option<bool> = None;
    for (i, c) in s.char_indices() {
        let is_digit = c.is_ascii_digit();
        if digit.is_some_and(|d| d != is_digit) {
            out.push(chunk(&s[start..i], !is_digit));
            start = i;
        }
        digit = Some(is_digit);
    }
    if let Some(d) = digit {
        out.push(chunk(&s[start..], d));
    }
    out
}

fn chunk(s: &str, digit: bool) -> Chunk<'_> {
    if digit { Chunk::Num(s) } else { Chunk::Text(s) }
}

// ---------------------------------------------------------------------------------------------
// Localizar e substituir

static REPLACE: ToolSpec = ToolSpec {
    id: "text.replace",
    category: Category::Text,
    also_in: &[],
    name: "Localizar e substituir",
    icon: "a→b",
    description: "Troca um trecho ou uma expressão regular, com grupos $1, $2.",
    keywords: &[
        "substituir",
        "trocar",
        "localizar",
        "buscar",
        "find",
        "replace",
        "regex",
        "expressão regular",
    ],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "find",
            label: "Localizar",
            group: None,
            kind: OptionKind::Text {
                default: "",
                placeholder: "texto ou regex",
                multiline: false,
                max_chars: None,
            },
        },
        OptionSpec {
            key: "replace",
            label: "Trocar por",
            group: None,
            kind: OptionKind::Text {
                default: "",
                placeholder: "vazio apaga; $1 usa o grupo 1 da regex",
                multiline: false,
                max_chars: None,
            },
        },
        toggle("regex", "Expressão regular", false),
        toggle("match_case", "Diferenciar maiúsculas", false),
        toggle("whole_word", "Palavra inteira", false),
        toggle("escapes", "Entender \\n e \\t", true),
    ],
    variants: &[],
    run: replace,
};

fn replace(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let raw_find = REPLACE.text(v, "find");
    if raw_find.is_empty() {
        return done(input.to_string());
    }
    let escapes = flag(&REPLACE, v, "escapes");
    let is_regex = flag(&REPLACE, v, "regex");
    let mut pattern = if is_regex {
        raw_find.to_string()
    } else if escapes {
        regex::escape(&unescape(raw_find))
    } else {
        regex::escape(raw_find)
    };
    if flag(&REPLACE, v, "whole_word") {
        // Fronteira Unicode: "ação" é uma palavra; funciona também com padrão sem letras.
        pattern = format!(r"\b{{start-half}}(?:{pattern})\b{{end-half}}");
    }
    let re = user_regex(&pattern, !flag(&REPLACE, v, "match_case"))?;
    let raw_with = REPLACE.text(v, "replace");
    let with = if escapes {
        unescape(raw_with)
    } else {
        Cow::Borrowed(raw_with)
    };
    done(replace_capped(&re, input, &with, is_regex)?)
}

// ---------------------------------------------------------------------------------------------
// Extrair

static EXTRACT: ToolSpec = ToolSpec {
    id: "text.extract",
    category: Category::Text,
    also_in: &[],
    name: "Extrair",
    icon: "@#",
    description: "Lista links, e-mails, números, telefones, hashtags ou menções, um por linha.",
    keywords: &[
        "extrair",
        "links",
        "urls",
        "e-mails",
        "emails",
        "números",
        "telefones",
        "hashtags",
        "menções",
        "extract",
    ],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "kind",
            label: "O quê",
            group: None,
            kind: OptionKind::Choice {
                choices: &[
                    ("urls", "Links"),
                    ("emails", "E-mails"),
                    ("numbers", "Números"),
                    ("phones", "Telefones"),
                    ("hashtags", "Hashtags"),
                    ("mentions", "Menções"),
                ],
                default: "urls",
            },
        },
        toggle("unique", "Sem repetidos", true),
        toggle("sort", "Ordenar", false),
        OptionSpec {
            key: "number_format",
            label: "Números",
            group: None,
            kind: OptionKind::Choice {
                choices: &[("pt", "1.000,50 (pt-BR)"), ("en", "1,000.50 (inglês)")],
                default: "pt",
            },
        },
    ],
    variants: &[
        Variant {
            id: "urls",
            label: "Links",
            icon: "://",
            preset: &[("kind", "urls")],
        },
        Variant {
            id: "emails",
            label: "E-mails",
            icon: "a@",
            preset: &[("kind", "emails")],
        },
        Variant {
            id: "numbers",
            label: "Números",
            icon: "123",
            preset: &[("kind", "numbers")],
        },
        Variant {
            id: "phones",
            label: "Telefones",
            icon: "tel",
            preset: &[("kind", "phones")],
        },
        Variant {
            id: "hashtags",
            label: "Hashtags",
            icon: "#",
            preset: &[("kind", "hashtags")],
        },
        Variant {
            id: "mentions",
            label: "Menções",
            icon: "@",
            preset: &[("kind", "mentions")],
        },
    ],
    run: extract,
};

static URL_RE: Fixed =
    LazyLock::new(|| Regex::new(r#"(?i)\b(?:https?://|ftp://|www\.)[^\s<>"'`]+"#));
static EMAIL_RE: Fixed = LazyLock::new(|| {
    Regex::new(r"[\p{L}\p{N}._%+-]+@[\p{L}\p{N}-]+(?:\.[\p{L}\p{N}-]+)*\.\p{L}{2,}")
});
static HASHTAG_RE: Fixed =
    LazyLock::new(|| Regex::new(r"(?:^|[^\p{L}\p{N}_&#/])(#[\p{L}\p{N}_]+)"));
static MENTION_RE: Fixed = LazyLock::new(|| {
    Regex::new(r"(?:^|[^\p{L}\p{N}_.@])(@[\p{L}\p{N}_](?:[\p{L}\p{N}_.]*[\p{L}\p{N}_])?)")
});
/// Telefone brasileiro: `+55` opcional, DDD com ou sem parênteses, 8 ou 9 dígitos.
static PHONE_RE: Fixed = LazyLock::new(|| {
    Regex::new(
        r"(?:^|[^\p{L}\p{N}_+])((?:\+[0-9]{1,3}[\s.-]?)?(?:\([0-9]{2}\)\s?|[0-9]{2}[\s.-])?9?[0-9]{4}[\s.-]?[0-9]{4})",
    )
});
static NUMBER_PT_RE: Fixed =
    LazyLock::new(|| Regex::new(r"[0-9]{1,3}(?:\.[0-9]{3})+(?:,[0-9]+)?|[0-9]+(?:,[0-9]+)?"));
static NUMBER_EN_RE: Fixed =
    LazyLock::new(|| Regex::new(r"[0-9]{1,3}(?:,[0-9]{3})+(?:\.[0-9]+)?|[0-9]+(?:\.[0-9]+)?"));

fn extract(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let kind = EXTRACT.text(v, "kind");
    let mut found: Vec<&str> = match kind {
        "emails" => fixed(&EMAIL_RE)?
            .find_iter(input)
            .map(|m| m.as_str())
            .collect(),
        "hashtags" => group1(fixed(&HASHTAG_RE)?, input),
        "mentions" => group1(fixed(&MENTION_RE)?, input),
        "phones" => fixed(&PHONE_RE)?
            .captures_iter(input)
            .filter_map(|c| c.get(1))
            // O telefone termina numa fronteira: o próximo caractere não é dígito.
            .filter(|m| !input[m.end()..].starts_with(|c: char| c.is_ascii_digit()))
            .map(|m| m.as_str())
            .collect(),
        "numbers" => {
            let re = if EXTRACT.text(v, "number_format") == "en" {
                fixed(&NUMBER_EN_RE)?
            } else {
                fixed(&NUMBER_PT_RE)?
            };
            re.find_iter(input).map(|m| with_sign(input, m)).collect()
        }
        _ => fixed(&URL_RE)?
            .find_iter(input)
            .map(|m| trim_url(m.as_str()))
            .filter(|u| !u.is_empty())
            .collect(),
    };
    if flag(&EXTRACT, v, "unique") {
        let mut seen = HashSet::new();
        found.retain(|x| seen.insert(*x));
    }
    if flag(&EXTRACT, v, "sort") {
        found.sort_by(|a, b| natural_cmp(a, b));
    }
    if found.is_empty() {
        let what = match kind {
            "emails" => "Nenhum e-mail encontrado.",
            "numbers" => "Nenhum número encontrado.",
            "phones" => "Nenhum telefone encontrado.",
            "hashtags" => "Nenhuma hashtag encontrada.",
            "mentions" => "Nenhuma menção encontrada.",
            _ => "Nenhum link encontrado.",
        };
        return Ok(ToolOutput::Info(vec![InfoRow {
            label: "Extrair".into(),
            value: what.into(),
        }]));
    }
    let (_, eol, _) = transform::split_lines(input);
    done(found.join(eol))
}

fn group1<'a>(re: &Regex, input: &'a str) -> Vec<&'a str> {
    re.captures_iter(input)
        .filter_map(|c| c.get(1))
        .map(|m| m.as_str())
        .collect()
}

/// O número com o sinal de menos, quando o `-` vem logo antes e não é hífen de palavra
/// (`99999-0000` não tem negativo).
fn with_sign<'a>(input: &'a str, m: regex::Match<'a>) -> &'a str {
    let before = &input[..m.start()];
    if let Some(rest) = before.strip_suffix('-') {
        let glued = rest.chars().next_back().is_some_and(char::is_alphanumeric);
        if !glued {
            return &input[m.start() - 1..m.end()];
        }
    }
    m.as_str()
}

/// Tira a pontuação final que é da frase, não do link, e o `)` sem par.
fn trim_url(url: &str) -> &str {
    let mut url = url;
    loop {
        let trimmed = url.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '"']);
        let unbalanced = |open: char, close: char| {
            trimmed.ends_with(close)
                && trimmed.matches(open).count() < trimmed.matches(close).count()
        };
        let next = if unbalanced('(', ')') || unbalanced('[', ']') {
            &trimmed[..trimmed.len() - 1]
        } else {
            trimmed
        };
        if next.len() == url.len() {
            return next;
        }
        url = next;
    }
}

// ---------------------------------------------------------------------------------------------
// Contar e analisar

static STATS: ToolSpec = ToolSpec {
    id: "text.stats",
    category: Category::Text,
    also_in: &[],
    name: "Contar e analisar",
    icon: "Σ",
    description: "Palavras, caracteres, frases, linhas, tempo de leitura e palavras mais frequentes.",
    keywords: &[
        "contar",
        "contador",
        "palavras",
        "caracteres",
        "linhas",
        "frases",
        "tempo de leitura",
        "estatística",
        "count",
    ],
    shape: ToolShape::Transform,
    options: &[OptionSpec {
        key: "wpm",
        label: "Velocidade de leitura (palavras/min)",
        group: None,
        kind: OptionKind::Number {
            min: 50,
            max: 1000,
            default: 238,
        },
    }],
    variants: &[],
    run: stats,
};

/// Palavras de fala por minuto, para o tempo de fala.
const SPEECH_WPM: usize = 150;

/// Abreviações que terminam em ponto sem terminar a frase.
const ABBREVIATIONS: &[&str] = &[
    "sr", "sra", "srta", "srs", "dr", "dra", "drs", "prof", "profa", "eng", "av", "pág", "pag",
    "p.ex", "ex", "etc", "obs", "nº", "n.º", "vs", "cia", "ltda", "jr", "dep", "gov", "cap", "tel",
    "fl", "fls", "vol", "ed", "aprox",
];

/// Palavras vazias, fora da lista de mais frequentes.
const STOPWORDS: &[&str] = &[
    "a", "à", "às", "ao", "aos", "as", "o", "os", "e", "é", "de", "da", "das", "do", "dos", "em",
    "na", "nas", "no", "nos", "num", "numa", "um", "uma", "uns", "umas", "que", "se", "por",
    "para", "pra", "com", "sem", "ou", "mas", "mais", "como", "não", "sim", "eu", "ele", "ela",
    "eles", "elas", "nós", "você", "vocês", "isso", "isto", "esse", "essa", "este", "esta", "seu",
    "sua", "seus", "suas", "meu", "minha", "lhe", "me", "te", "já", "também", "só", "foi", "ser",
    "há", "the", "and", "of", "to", "in", "is", "it",
];

fn stats(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let words = words_of(input);
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let chars = graphemes(input);
    let no_space = input
        .graphemes(true)
        .filter(|g| !g.chars().all(char::is_whitespace))
        .count();
    let lines = if input.is_empty() {
        0
    } else {
        transform::split_lines(input).0.len()
    };
    let paragraphs = paragraphs(input);
    let sentences = sentences(input);
    let unique: HashSet<&str> = lower.iter().map(String::as_str).collect();
    let wpm = usize::try_from(STATS.number(v, "wpm"))
        .unwrap_or(238)
        .max(1);
    let longest = lower
        .iter()
        .fold(None::<&String>, |best, w| match best {
            Some(b) if graphemes(b) >= graphemes(w) => Some(b),
            _ => Some(w),
        })
        .map_or(String::from("—"), Clone::clone);
    let per_sentence = if sentences == 0 {
        "—".to_string()
    } else {
        format!("{:.1}", words.len() as f64 / sentences as f64).replace('.', ",")
    };
    let rows = [
        ("Palavras", fmt_int(words.len())),
        ("Caracteres", fmt_int(chars)),
        ("Sem espaços", fmt_int(no_space)),
        ("Linhas", fmt_int(lines)),
        ("Frases", fmt_int(sentences)),
        ("Parágrafos", fmt_int(paragraphs)),
        ("Palavras únicas", fmt_int(unique.len())),
        ("Bytes (UTF-8)", fmt_int(input.len())),
        ("Tempo de leitura", duration(words.len(), wpm)),
        ("Tempo de fala", duration(words.len(), SPEECH_WPM)),
        ("Palavras por frase", per_sentence),
        ("Palavra mais longa", longest),
        ("Mais frequentes", frequent(&lower)),
    ];
    Ok(ToolOutput::Info(
        rows.into_iter()
            .map(|(label, value)| InfoRow {
                label: label.into(),
                value,
            })
            .collect(),
    ))
}

/// Palavras: letras e dígitos, com hífen e apóstrofo no meio ("bem-vindo", "d'água").
fn words_of(s: &str) -> Vec<&str> {
    s.split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '\'' | '’')))
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .collect()
}

fn paragraphs(s: &str) -> usize {
    let (lines, _, _) = transform::split_lines(s);
    let mut count = 0;
    let mut inside = false;
    for line in lines {
        let blank = line.trim().is_empty();
        if !blank && !inside {
            count += 1;
        }
        inside = !blank;
    }
    count
}

/// Frases: termina em `.`, `!`, `?` ou `…`; abreviação pt-BR (`Dr.`, `etc.`) ou inicial
/// (`J.`) não termina. Texto final sem pontuação conta como frase.
fn sentences(s: &str) -> usize {
    let mut count = 0;
    let mut pending = false;
    for token in s.split_whitespace() {
        if token.chars().any(char::is_alphanumeric) {
            pending = true;
        }
        let core = token.trim_end_matches(['"', '\'', '”', '’', ')', ']', '»']);
        let Some(last) = core.chars().next_back() else {
            continue;
        };
        if !matches!(last, '.' | '!' | '?' | '…') || !pending {
            continue;
        }
        if last == '.' && !core.ends_with("..") {
            let word = core
                .trim_end_matches('.')
                .trim_start_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            let initial = word.chars().count() == 1 && word.chars().all(char::is_alphabetic);
            if initial || ABBREVIATIONS.contains(&word.as_str()) {
                continue;
            }
        }
        count += 1;
        pending = false;
    }
    count + usize::from(pending)
}

fn duration(words: usize, per_minute: usize) -> String {
    let secs = (words * 60).div_ceil(per_minute.max(1));
    match (secs / 60, secs % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

/// As 5 palavras mais frequentes (sem as vazias), com a contagem; empate pela primeira
/// aparição.
fn frequent(lower: &[String]) -> String {
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for (i, w) in lower.iter().enumerate() {
        if STOPWORDS.contains(&w.as_str()) || w.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        counts.entry(w).or_insert((0, i)).0 += 1;
    }
    let mut top: Vec<(&str, (usize, usize))> = counts.into_iter().collect();
    top.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.1.1.cmp(&b.1.1)));
    if top.is_empty() {
        return "—".into();
    }
    top.iter()
        .take(5)
        .map(|(w, (n, _))| format!("{w} ({n})"))
        .collect::<Vec<_>>()
        .join(", ")
}

// ---------------------------------------------------------------------------------------------
// Comparar textos

static COMPARE: ToolSpec = ToolSpec {
    id: "text.compare",
    category: Category::Text,
    also_in: &[],
    name: "Comparar textos",
    icon: "±",
    description: "Linhas iguais, removidas e acrescentadas: a Entrada contra o Resultado, ou contra outro texto colado.",
    keywords: &[
        "comparar",
        "diferença",
        "diff",
        "diferenças",
        "compare",
        "versões",
    ],
    shape: ToolShape::Compare,
    options: &[
        toggle("ignore_whitespace", "Ignorar espaços", false),
        toggle("ignore_case", "Ignorar maiúsculas", false),
        toggle("ignore_eol", "Ignorar CRLF × LF e a quebra final", true),
    ],
    variants: &[],
    run: compare,
};

/// Teto de tempo do diff: dois textos enormes e muito diferentes não travam a janela; passado
/// o prazo, o resultado continua correto, só menos enxuto.
const DIFF_DEADLINE: Duration = Duration::from_secs(2);

fn compare(ctx: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let (old, new) = match ctx.second {
        Some(second) => (input, second),
        None if input == ctx.original => return Err(ToolError::MissingSecond),
        None => (ctx.original, input),
    };
    let ignore_eol = flag(&COMPARE, v, "ignore_eol");
    let split = |s: &'_ str| -> Vec<String> {
        if ignore_eol {
            transform::split_lines(s)
                .0
                .into_iter()
                .map(str::to_string)
                .collect()
        } else {
            s.split_inclusive('\n').map(str::to_string).collect()
        }
    };
    let (a, b) = (split(old), split(new));
    let (ws, case) = (
        flag(&COMPARE, v, "ignore_whitespace"),
        flag(&COMPARE, v, "ignore_case"),
    );
    let key = |line: &String| {
        let mut k = Cow::Borrowed(line.as_str());
        if ws {
            k = Cow::Owned(k.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        if case {
            k = Cow::Owned(k.to_lowercase());
        }
        k.into_owned()
    };
    let (ka, kb): (Vec<String>, Vec<String>) =
        (a.iter().map(key).collect(), b.iter().map(key).collect());
    let ops = similar::capture_diff_slices_deadline(
        similar::Algorithm::Myers,
        &ka,
        &kb,
        Some(Instant::now() + DIFF_DEADLINE),
    );
    let show = |line: &String| {
        line.trim_end_matches('\n')
            .trim_end_matches('\r')
            .to_string()
    };
    let mut out = Vec::new();
    let mut push = |kind, lines: &[String]| {
        out.extend(lines.iter().map(|l| DiffLine {
            kind,
            text: show(l),
        }));
    };
    for op in ops {
        match op {
            similar::DiffOp::Equal { new_index, len, .. } => {
                push(DiffKind::Same, &b[new_index..new_index + len])
            }
            similar::DiffOp::Delete {
                old_index, old_len, ..
            } => push(DiffKind::Removed, &a[old_index..old_index + old_len]),
            similar::DiffOp::Insert {
                new_index, new_len, ..
            } => push(DiffKind::Added, &b[new_index..new_index + new_len]),
            similar::DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                push(DiffKind::Removed, &a[old_index..old_index + old_len]);
                push(DiffKind::Added, &b[new_index..new_index + new_len]);
            }
        }
    }
    Ok(ToolOutput::Diff(out))
}

// ---------------------------------------------------------------------------------------------
// Remover acentos

static UNACCENT: ToolSpec = ToolSpec {
    id: "text.unaccent",
    category: Category::Text,
    also_in: &[],
    name: "Remover acentos",
    icon: "á→a",
    description: "Tira acentos e cedilha; ligaduras e aspas tipográficas viram ASCII.",
    keywords: &[
        "acentos",
        "acento",
        "sem acento",
        "cedilha",
        "ascii",
        "diacríticos",
        "normalizar",
    ],
    shape: ToolShape::Transform,
    options: &[
        toggle("keep_cedilla", "Manter ç", false),
        toggle(
            "ligatures",
            "Também ligaduras e símbolos (ß → ss, æ → ae, “” → \"\")",
            true,
        ),
        toggle("lowercase", "Tudo minúsculo", false),
    ],
    variants: &[],
    run: unaccent_tool,
};

fn unaccent_tool(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let out = unaccent(
        input,
        flag(&UNACCENT, v, "keep_cedilla"),
        flag(&UNACCENT, v, "ligatures"),
    );
    if flag(&UNACCENT, v, "lowercase") {
        done(out.to_lowercase())
    } else {
        done(out)
    }
}

/// Marca combinante dos blocos de diacríticos latinos. As marcas de outras escritas
/// (devanágari, árabe, o `゙` japonês, o keycap de emoji) ficam.
fn is_latin_mark(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}')
}

fn ligature(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' => "ss",
        'ẞ' => "SS",
        'æ' => "ae",
        'Æ' => "AE",
        'œ' => "oe",
        'Œ' => "OE",
        'ø' => "o",
        'Ø' => "O",
        'đ' | 'ð' => "d",
        'Đ' | 'Ð' => "D",
        'ł' => "l",
        'Ł' => "L",
        'þ' => "th",
        'Þ' => "TH",
        'ı' => "i",
        'ﬁ' => "fi",
        'ﬂ' => "fl",
        '“' | '”' | '„' | '«' | '»' => "\"",
        '‘' | '’' | '‚' | '‹' | '›' => "'",
        '–' | '—' => "-",
        '…' => "...",
        _ => return None,
    })
}

/// Tira os acentos (NFD sem as marcas latinas) e recompõe o resto (NFC).
fn unaccent(s: &str, keep_cedilla: bool, ligatures: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.nfc() {
        if c.is_ascii() || (keep_cedilla && matches!(c, 'ç' | 'Ç')) {
            out.push(c);
            continue;
        }
        if ligatures && let Some(rep) = ligature(c) {
            out.push_str(rep);
            continue;
        }
        out.extend(std::iter::once(c).nfd().filter(|d| !is_latin_mark(*d)));
    }
    out.nfc().collect()
}

// ---------------------------------------------------------------------------------------------
// Prefixo e sufixo

static AFFIX: ToolSpec = ToolSpec {
    id: "text.affix",
    category: Category::Text,
    also_in: &[],
    name: "Prefixo e sufixo",
    icon: "[ ]",
    description: "Põe ou tira um texto no começo e no fim de cada linha; {n} é o número da linha.",
    keywords: &[
        "prefixo", "sufixo", "início", "fim", "linha", "aspas", "lista", "affix",
    ],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "prefix",
            label: "Prefixo",
            group: None,
            kind: OptionKind::Text {
                default: "",
                placeholder: "ex.: - [ ]   ({n} = número, \\t = tab)",
                multiline: false,
                max_chars: None,
            },
        },
        OptionSpec {
            key: "suffix",
            label: "Sufixo",
            group: None,
            kind: OptionKind::Text {
                default: "",
                placeholder: "ex.: ,",
                multiline: false,
                max_chars: None,
            },
        },
        toggle("skip_empty", "Pular linhas vazias", true),
        toggle("remove", "Remover em vez de pôr", false),
    ],
    variants: &[],
    run: affix,
};

fn affix(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let prefix = unescape(AFFIX.text(v, "prefix"));
    let suffix = unescape(AFFIX.text(v, "suffix"));
    let skip_empty = flag(&AFFIX, v, "skip_empty");
    let remove = flag(&AFFIX, v, "remove");
    let (lines, eol, trailing) = transform::split_lines(input);
    if (prefix.is_empty() && suffix.is_empty()) || input.is_empty() {
        return done(input.to_string());
    }
    let mut number = 0usize;
    let out: Vec<String> = lines
        .iter()
        .map(|line| {
            if remove {
                let line = strip_start(line, &prefix).unwrap_or(line);
                return strip_end(line, &suffix).unwrap_or(line).to_string();
            }
            if skip_empty && line.trim().is_empty() {
                return (*line).to_string();
            }
            number += 1;
            let n = number.to_string();
            format!(
                "{}{line}{}",
                prefix.replace("{n}", &n),
                suffix.replace("{n}", &n)
            )
        })
        .collect();
    done(join_owned(&out, eol, trailing))
}

/// Tira `pat` do começo; `{n}` em `pat` casa com um ou mais dígitos.
fn strip_start<'a>(line: &'a str, pat: &str) -> Option<&'a str> {
    if pat.is_empty() {
        return None;
    }
    match pat.split_once("{n}") {
        None => line.strip_prefix(pat),
        Some((before, after)) => {
            let rest = line.strip_prefix(before)?;
            let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            if digits == 0 {
                return None;
            }
            rest[digits..].strip_prefix(after)
        }
    }
}

/// Tira `pat` do fim; `{n}` em `pat` casa com um ou mais dígitos.
fn strip_end<'a>(line: &'a str, pat: &str) -> Option<&'a str> {
    if pat.is_empty() {
        return None;
    }
    match pat.split_once("{n}") {
        None => line.strip_suffix(pat),
        Some((before, after)) => {
            let rest = line.strip_suffix(after)?;
            let digits = rest.len() - rest.trim_end_matches(|c: char| c.is_ascii_digit()).len();
            if digits == 0 {
                return None;
            }
            rest[..rest.len() - digits].strip_suffix(before)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Juntar e quebrar linhas

static JOIN_SPLIT: ToolSpec = ToolSpec {
    id: "text.join_split",
    category: Category::Text,
    also_in: &[],
    name: "Juntar e quebrar linhas",
    icon: "↵",
    description: "Junta as linhas com um separador, quebra num separador ou ajusta à largura.",
    keywords: &[
        "juntar", "unir", "quebrar", "separar", "dividir", "largura", "join", "split", "wrap",
        "vírgula",
    ],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "mode",
            label: "Modo",
            group: None,
            kind: OptionKind::Choice {
                choices: &[
                    ("join", "Juntar"),
                    ("split", "Quebrar"),
                    ("wrap", "Largura"),
                ],
                default: "join",
            },
        },
        in_group(
            OptionSpec {
                key: "separator",
                label: "Separador",
                group: None,
                kind: OptionKind::Text {
                    default: ", ",
                    placeholder: "\\n = quebra, \\t = tab",
                    multiline: false,
                    max_chars: None,
                },
            },
            "Juntar",
        ),
        in_group(
            OptionSpec {
                key: "split_on",
                label: "Quebrar em",
                group: None,
                kind: OptionKind::Text {
                    default: ",",
                    placeholder: "texto ou regex",
                    multiline: false,
                    max_chars: None,
                },
            },
            "Quebrar",
        ),
        in_group(toggle("split_regex", "Expressão regular", false), "Quebrar"),
        toggle("trim", "Aparar cada item", true),
        toggle("skip_empty", "Pular itens vazios", true),
        in_group(
            OptionSpec {
                key: "width",
                label: "Largura",
                group: None,
                kind: OptionKind::Number {
                    min: 10,
                    max: 500,
                    default: 80,
                },
            },
            "Largura",
        ),
        in_group(
            toggle(
                "break_long",
                "Quebrar palavras maiores que a largura",
                false,
            ),
            "Largura",
        ),
    ],
    variants: &[
        Variant {
            id: "join",
            label: "Juntar",
            icon: "a,b",
            preset: &[("mode", "join")],
        },
        Variant {
            id: "split",
            label: "Quebrar",
            icon: "a|b",
            preset: &[("mode", "split")],
        },
        Variant {
            id: "wrap",
            label: "Largura",
            icon: "↩",
            preset: &[("mode", "wrap")],
        },
    ],
    run: join_split,
};

fn join_split(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let (lines, eol, trailing) = transform::split_lines(input);
    let trim = flag(&JOIN_SPLIT, v, "trim");
    let skip_empty = flag(&JOIN_SPLIT, v, "skip_empty");
    let item = |s: &str| -> Option<String> {
        let s = if trim { s.trim() } else { s };
        (!(skip_empty && s.trim().is_empty())).then(|| s.to_string())
    };
    match JOIN_SPLIT.text(v, "mode") {
        "split" => {
            let on = JOIN_SPLIT.text(v, "split_on");
            if on.is_empty() {
                return done(input.to_string());
            }
            let re = if flag(&JOIN_SPLIT, v, "split_regex") {
                user_regex(on, false)?
            } else {
                user_regex(&regex::escape(&unescape(on)), false)?
            };
            let mut out = Vec::new();
            for line in &lines {
                if line.is_empty() && !skip_empty {
                    out.push(String::new());
                    continue;
                }
                out.extend(re.split(line).filter_map(item));
            }
            done(join_owned(&out, eol, trailing))
        }
        "wrap" => {
            let width = usize::try_from(JOIN_SPLIT.number(v, "width")).unwrap_or(80);
            let break_long = flag(&JOIN_SPLIT, v, "break_long");
            let out: Vec<String> = lines
                .iter()
                .flat_map(|l| wrap_line(l, width, break_long))
                .collect();
            done(join_owned(&out, eol, trailing))
        }
        _ => {
            let sep = unescape(JOIN_SPLIT.text(v, "separator"));
            let items: Vec<String> = lines.iter().filter_map(|l| item(l)).collect();
            let mut out = items.join(&sep);
            if trailing && !out.is_empty() {
                out.push_str(eol);
            }
            done(out)
        }
    }
}

/// Quebra uma linha na largura, em grafemas, sem cortar palavras (a não ser com
/// `break_long`). A indentação se repete nas continuações.
fn wrap_line(line: &str, width: usize, break_long: bool) -> Vec<String> {
    if graphemes(line) <= width || line.trim().is_empty() {
        return vec![line.to_string()];
    }
    let body = line.trim_start();
    let indent = &line[..line.len() - body.len()];
    let indent_w = graphemes(indent).min(width.saturating_sub(1));
    let room = width - indent_w;
    let mut out = Vec::new();
    let mut cur = indent.to_string();
    let mut cur_w = indent_w;
    let mut has_word = false;
    for word in body.split_whitespace() {
        let w = graphemes(word);
        if has_word && cur_w + 1 + w > width {
            out.push(std::mem::replace(&mut cur, indent.to_string()));
            cur_w = indent_w;
            has_word = false;
        }
        if !has_word && break_long && w > room {
            let pieces: Vec<&str> = word.graphemes(true).collect();
            let mut chunks = pieces.chunks(room.max(1)).peekable();
            while let Some(chunk) = chunks.next() {
                let text: String = chunk.concat();
                if chunks.peek().is_some() {
                    out.push(format!("{indent}{text}"));
                } else {
                    cur.push_str(&text);
                    cur_w = indent_w + chunk.len();
                }
            }
        } else {
            if has_word {
                cur.push(' ');
                cur_w += 1;
            }
            cur.push_str(word);
            cur_w += w;
        }
        has_word = true;
    }
    if has_word {
        out.push(cur);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Numerar linhas

static NUMBER_LINES: ToolSpec = ToolSpec {
    id: "text.number_lines",
    category: Category::Text,
    also_in: &[],
    name: "Numerar linhas",
    icon: "1.",
    description: "Põe ou tira números no começo das linhas, com início, separador e alinhamento.",
    keywords: &[
        "numerar",
        "números",
        "numeração",
        "linhas",
        "lista numerada",
        "enumerar",
    ],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "mode",
            label: "Modo",
            group: None,
            kind: OptionKind::Choice {
                choices: &[("add", "Pôr números"), ("remove", "Tirar números")],
                default: "add",
            },
        },
        OptionSpec {
            key: "start",
            label: "Começar em",
            group: None,
            kind: OptionKind::Number {
                min: 0,
                max: 1_000_000_000,
                default: 1,
            },
        },
        OptionSpec {
            key: "separator",
            label: "Separador",
            group: None,
            kind: OptionKind::Text {
                default: ". ",
                placeholder: "ex.: \". \", \") \", \"\\t\"",
                multiline: false,
                max_chars: None,
            },
        },
        OptionSpec {
            key: "align",
            label: "Alinhar",
            group: None,
            kind: OptionKind::Choice {
                choices: &[
                    ("spaces", "Com espaços"),
                    ("zeros", "Com zeros"),
                    ("none", "Não alinhar"),
                ],
                default: "spaces",
            },
        },
        toggle("skip_empty", "Pular linhas vazias", false),
    ],
    variants: &[],
    run: number_lines,
};

fn number_lines(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    if input.is_empty() {
        return done(String::new());
    }
    let sep = unescape(NUMBER_LINES.text(v, "separator"));
    let skip_empty = flag(&NUMBER_LINES, v, "skip_empty");
    let (lines, eol, trailing) = transform::split_lines(input);
    if NUMBER_LINES.text(v, "mode") == "remove" {
        let generic = fixed(&LINE_NUMBER_RE)?;
        let out: Vec<String> = lines
            .iter()
            .map(|line| match strip_number(line, &sep) {
                Some(rest) => rest.to_string(),
                None => generic.replace(line, "").into_owned(),
            })
            .collect();
        return done(join_owned(&out, eol, trailing));
    }
    let numbered = |l: &str| !(skip_empty && l.trim().is_empty());
    let count = lines.iter().filter(|l| numbered(l)).count();
    let start = usize::try_from(NUMBER_LINES.number(v, "start")).unwrap_or(1);
    let digits = (start + count.saturating_sub(1)).to_string().len();
    let align = NUMBER_LINES.text(v, "align");
    let mut n = start;
    let out: Vec<String> = lines
        .iter()
        .map(|line| {
            if !numbered(line) {
                return (*line).to_string();
            }
            let label = match align {
                "zeros" => format!("{n:0digits$}"),
                "none" => n.to_string(),
                _ => format!("{n:>digits$}"),
            };
            n += 1;
            format!("{label}{sep}{line}")
        })
        .collect();
    done(join_owned(&out, eol, trailing))
}

/// Tira "espaços + dígitos + separador escolhido" do começo da linha.
fn strip_number<'a>(line: &'a str, sep: &str) -> Option<&'a str> {
    if sep.is_empty() {
        return None;
    }
    let rest = line.trim_start();
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 {
        return None;
    }
    rest[digits..].strip_prefix(sep)
}

// =============================================================================================
// Parte 2 (Task 5): Slug, Lorem ipsum, Ocultar dados, Invisíveis, Tags HTML, Markdown ⇄ HTML,
// Sumário, Texto estilizado, Formatar Markdown e Repetidas.

// ---------------------------------------------------------------------------------------------
// Slug de URL

static SLUG: ToolSpec = ToolSpec {
    id: "text.slug",
    category: Category::Text,
    also_in: &[Category::Dev],
    name: "Slug de URL",
    icon: "a-b",
    description: "Transforma cada linha num endereço limpo: sem acentos, sem símbolos, com hífens.",
    keywords: &[
        "slug",
        "url",
        "permalink",
        "endereço",
        "link amigável",
        "seo",
    ],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "separator",
            label: "Separador",
            group: None,
            kind: OptionKind::Choice {
                choices: &[("-", "Hífen -"), ("_", "Sublinhado _"), (".", "Ponto .")],
                default: "-",
            },
        },
        OptionSpec {
            key: "max_length",
            label: "Tamanho máximo (0 = sem limite)",
            group: None,
            kind: OptionKind::Number {
                min: 0,
                max: 200,
                default: 0,
            },
        },
        toggle("lowercase", "Minúsculas", true),
        toggle(
            "stopwords",
            "Tirar palavras vazias (o, de, da, the, of…)",
            false,
        ),
        OptionSpec {
            key: "ampersand",
            label: "O &",
            group: None,
            kind: OptionKind::Choice {
                choices: &[("e", "& → e"), ("and", "& → and"), ("none", "Tirar o &")],
                default: "e",
            },
        },
    ],
    variants: &[],
    run: slug,
};

/// Palavras vazias do slug, em pt-BR e inglês.
const SLUG_STOPWORDS: &[&str] = &[
    "a", "o", "as", "os", "um", "uma", "uns", "umas", "de", "da", "do", "das", "dos", "e", "em",
    "na", "no", "nas", "nos", "para", "pra", "por", "com", "ao", "aos", "the", "an", "of", "and",
    "or", "to", "in", "on", "at", "for", "with", "by",
];

fn slug(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let sep = SLUG.text(v, "separator");
    let max = usize::try_from(SLUG.number(v, "max_length")).unwrap_or(0);
    let lower = flag(&SLUG, v, "lowercase");
    let stop = flag(&SLUG, v, "stopwords");
    let amp = match SLUG.text(v, "ampersand") {
        "and" => " and ",
        "none" => " ",
        _ => " e ",
    };
    let (lines, eol, trailing) = transform::split_lines(input);
    let out: Vec<String> = lines
        .iter()
        .map(|line| slug_line(line, sep, max, lower, stop, amp))
        .collect();
    done(join_owned(&out, eol, trailing))
}

fn slug_line(line: &str, sep: &str, max: usize, lower: bool, stop: bool, amp: &str) -> String {
    let line = line.replace('&', amp).replace('ª', "a").replace('º', "o");
    let mut plain = unaccent(&line, false, true);
    if lower {
        plain = plain.to_lowercase();
    }
    let words: Vec<&str> = plain
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let kept: Vec<&str> = if stop {
        let filtered: Vec<&str> = words
            .iter()
            .copied()
            .filter(|w| !SLUG_STOPWORDS.contains(&w.to_lowercase().as_str()))
            .collect();
        // Só palavras vazias: melhor o slug com elas que nenhum.
        if filtered.is_empty() { words } else { filtered }
    } else {
        words
    };
    if max == 0 {
        return kept.join(sep);
    }
    let mut out = String::new();
    for word in kept {
        let extra = if out.is_empty() { 0 } else { sep.len() };
        if out.len() + extra + word.len() > max {
            if out.is_empty() {
                // Uma palavra só, maior que o limite: corta na fronteira de caractere.
                out = word.chars().take(max).collect();
            }
            break;
        }
        if !out.is_empty() {
            out.push_str(sep);
        }
        out.push_str(word);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Lorem ipsum

static LOREM: ToolSpec = ToolSpec {
    id: "text.lorem",
    category: Category::Text,
    also_in: &[],
    name: "Lorem ipsum",
    icon: "Lo",
    description: "Gera texto de preenchimento em parágrafos, frases ou palavras.",
    keywords: &[
        "lorem",
        "ipsum",
        "texto falso",
        "preenchimento",
        "placeholder",
        "dummy",
    ],
    shape: ToolShape::Generate,
    options: &[
        OptionSpec {
            key: "unit",
            label: "Gerar",
            group: None,
            kind: OptionKind::Choice {
                choices: &[
                    ("paragraphs", "Parágrafos"),
                    ("sentences", "Frases"),
                    ("words", "Palavras"),
                ],
                default: "paragraphs",
            },
        },
        OptionSpec {
            key: "count",
            label: "Quantidade",
            group: None,
            kind: OptionKind::Number {
                min: 1,
                max: 100,
                default: 3,
            },
        },
        toggle("start_lorem", "Começar com “Lorem ipsum…”", true),
        toggle("html", "Parágrafos em <p>", false),
    ],
    variants: &[
        Variant {
            id: "paragraphs",
            label: "Parágrafos",
            icon: "¶¶",
            preset: &[("unit", "paragraphs")],
        },
        Variant {
            id: "sentences",
            label: "Frases",
            icon: "Ab.",
            preset: &[("unit", "sentences")],
        },
        Variant {
            id: "words",
            label: "Palavras",
            icon: "abc",
            preset: &[("unit", "words")],
        },
    ],
    run: lorem,
};

const LOREM_OPENING: &str = "Lorem ipsum dolor sit amet, consectetur adipiscing elit.";

/// Vocabulário latino de domínio público.
const LOREM_WORDS: &[&str] = &[
    "a",
    "ac",
    "accumsan",
    "aliquam",
    "aliquet",
    "amet",
    "ante",
    "arcu",
    "at",
    "auctor",
    "augue",
    "bibendum",
    "blandit",
    "commodo",
    "condimentum",
    "congue",
    "consequat",
    "convallis",
    "cras",
    "cursus",
    "dapibus",
    "diam",
    "dictum",
    "dignissim",
    "dolor",
    "donec",
    "dui",
    "duis",
    "egestas",
    "eget",
    "eleifend",
    "elementum",
    "elit",
    "enim",
    "erat",
    "eros",
    "est",
    "et",
    "etiam",
    "eu",
    "euismod",
    "facilisis",
    "fames",
    "faucibus",
    "felis",
    "fermentum",
    "feugiat",
    "fringilla",
    "fusce",
    "gravida",
    "hendrerit",
    "iaculis",
    "id",
    "imperdiet",
    "in",
    "integer",
    "interdum",
    "ipsum",
    "justo",
    "lacinia",
    "lacus",
    "laoreet",
    "lectus",
    "leo",
    "libero",
    "ligula",
    "lobortis",
    "lorem",
    "luctus",
    "maecenas",
    "magna",
    "massa",
    "mattis",
    "mauris",
    "metus",
    "mi",
    "molestie",
    "mollis",
    "morbi",
    "nam",
    "nec",
    "neque",
    "nibh",
    "nisi",
    "nisl",
    "non",
    "nulla",
    "nunc",
    "odio",
    "orci",
    "ornare",
    "pellentesque",
    "pharetra",
    "placerat",
    "porta",
    "porttitor",
    "posuere",
    "praesent",
    "pretium",
    "proin",
    "pulvinar",
    "purus",
    "quam",
    "quis",
    "quisque",
    "rhoncus",
    "risus",
    "rutrum",
    "sagittis",
    "sapien",
    "scelerisque",
    "sed",
    "sem",
    "semper",
    "sit",
    "sodales",
    "sollicitudin",
    "suscipit",
    "suspendisse",
    "tellus",
    "tempor",
    "tempus",
    "tincidunt",
    "tortor",
    "tristique",
    "turpis",
    "ullamcorper",
    "ultrices",
    "ultricies",
    "urna",
    "ut",
    "varius",
    "vehicula",
    "vel",
    "velit",
    "venenatis",
    "vestibulum",
    "vitae",
    "vivamus",
    "viverra",
    "volutpat",
    "vulputate",
];

/// Gerador SplitMix64: semente do [`ToolCtx::random`]; reprodutível nos testes.
struct Mix(u64);

impl Mix {
    fn new(ctx: &ToolCtx<'_>) -> Result<Self, ToolError> {
        let mut seed = [0u8; 8];
        (ctx.random)(&mut seed)?;
        Ok(Mix(u64::from_le_bytes(seed)))
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Inteiro em `lo..=hi`.
    fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + (self.next() % (hi - lo + 1) as u64) as usize
    }

    fn word(&mut self) -> &'static str {
        LOREM_WORDS[self.range(0, LOREM_WORDS.len() - 1)]
    }

    fn sentence(&mut self) -> String {
        let len = self.range(6, 14);
        let mut out = String::new();
        for i in 0..len {
            let word = self.word();
            if i == 0 {
                out.push_str(&capitalize_first(word));
            } else {
                out.push(' ');
                out.push_str(word);
            }
            if i > 1 && i + 2 < len && self.range(0, 7) == 0 {
                out.push(',');
            }
        }
        out.push('.');
        out
    }
}

fn capitalize_first(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn lorem(ctx: &ToolCtx<'_>, _input: &str, v: &OptionValues) -> Run {
    let count = usize::try_from(LOREM.number(v, "count")).unwrap_or(3);
    let opening = flag(&LOREM, v, "start_lorem");
    let mut rng = Mix::new(ctx)?;
    let sentences = |rng: &mut Mix, n: usize, first: bool| -> Vec<String> {
        (0..n)
            .map(|i| {
                if first && i == 0 {
                    LOREM_OPENING.to_string()
                } else {
                    rng.sentence()
                }
            })
            .collect()
    };
    let out = match LOREM.text(v, "unit") {
        "words" => {
            let mut words: Vec<&str> = Vec::with_capacity(count);
            if opening {
                words.extend(
                    ["lorem", "ipsum", "dolor", "sit", "amet"]
                        .iter()
                        .take(count),
                );
            }
            while words.len() < count {
                words.push(rng.word());
            }
            words.join(" ")
        }
        "sentences" => sentences(&mut rng, count, opening).join(" "),
        _ => {
            let paragraphs: Vec<String> = (0..count)
                .map(|i| {
                    let n = rng.range(4, 7);
                    sentences(&mut rng, n, opening && i == 0).join(" ")
                })
                .collect();
            if flag(&LOREM, v, "html") {
                paragraphs
                    .iter()
                    .map(|p| format!("<p>{p}</p>"))
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                paragraphs.join("\n\n")
            }
        }
    };
    done(out)
}

// ---------------------------------------------------------------------------------------------
// Ocultar dados sensíveis

static REDACT: ToolSpec = ToolSpec {
    id: "text.redact",
    category: Category::Text,
    also_in: &[],
    name: "Ocultar dados sensíveis",
    icon: "███",
    description: "Cobre e-mails, telefones, cartões, CPF, CNPJ, IPs e palavras que você escolher.",
    keywords: &[
        "ocultar",
        "esconder",
        "censurar",
        "anonimizar",
        "redact",
        "cpf",
        "cnpj",
        "cartão",
        "lgpd",
        "privacidade",
    ],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "style",
            label: "Como cobrir",
            group: None,
            kind: OptionKind::Choice {
                choices: &[
                    ("block", "█████"),
                    ("label", "[E-MAIL]"),
                    ("partial", "•••• 1111"),
                ],
                default: "block",
            },
        },
        in_group(toggle("emails", "E-mails", true), "O que cobrir"),
        in_group(
            toggle("phones", "Telefones (com DDD)", true),
            "O que cobrir",
        ),
        in_group(toggle("cards", "Cartões (com Luhn)", true), "O que cobrir"),
        in_group(
            toggle("cpf", "CPF (com dígito verificador)", true),
            "O que cobrir",
        ),
        in_group(
            toggle("cnpj", "CNPJ (com dígito verificador)", true),
            "O que cobrir",
        ),
        in_group(toggle("ips", "Endereços IP", true), "O que cobrir"),
        in_group(toggle("pix", "Chave Pix aleatória", true), "O que cobrir"),
        in_group(toggle("cep", "CEP", false), "O que cobrir"),
        in_group(toggle("urls", "Links", false), "O que cobrir"),
        OptionSpec {
            key: "words",
            label: "Também estas palavras ou nomes (uma por linha)",
            group: None,
            kind: OptionKind::Text {
                default: "",
                placeholder: "Maria\nProjeto X",
                multiline: true,
                max_chars: None,
            },
        },
    ],
    variants: &[],
    run: redact,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sensitive {
    Email,
    Phone,
    Card,
    Cpf,
    Cnpj,
    Ip,
    Pix,
    Cep,
    Url,
    Word,
}

impl Sensitive {
    fn label(self) -> &'static str {
        match self {
            Sensitive::Email => "[E-MAIL]",
            Sensitive::Phone => "[TELEFONE]",
            Sensitive::Card => "[CARTÃO]",
            Sensitive::Cpf => "[CPF]",
            Sensitive::Cnpj => "[CNPJ]",
            Sensitive::Ip => "[IP]",
            Sensitive::Pix => "[PIX]",
            Sensitive::Cep => "[CEP]",
            Sensitive::Url => "[LINK]",
            Sensitive::Word => "[OCULTO]",
        }
    }
}

/// Telefone com DDD obrigatório (sem ele, qualquer par de 4 dígitos seria telefone).
static PHONE_DDD_RE: Fixed = LazyLock::new(|| {
    Regex::new(
        r"(?:^|[^\p{L}\p{N}_+])((?:\+[0-9]{1,3}[\s.-]?)?(?:\([0-9]{2}\)\s?|[0-9]{2}[\s.-])9?[0-9]{4}[\s.-]?[0-9]{4})",
    )
});
static CARD_RE: Fixed = LazyLock::new(|| {
    Regex::new(
        r"\b(?:[0-9]{4}[ -][0-9]{4}[ -][0-9]{4}[ -][0-9]{1,7}|[0-9]{4}[ -][0-9]{6}[ -][0-9]{5}|[0-9]{13,19})\b",
    )
});
static CPF_RE: Fixed =
    LazyLock::new(|| Regex::new(r"\b[0-9]{3}\.?[0-9]{3}\.?[0-9]{3}-?[0-9]{2}\b"));
static CNPJ_RE: Fixed =
    LazyLock::new(|| Regex::new(r"\b[0-9]{2}\.?[0-9]{3}\.?[0-9]{3}/?[0-9]{4}-?[0-9]{2}\b"));
static IPV4_RE: Fixed = LazyLock::new(|| {
    Regex::new(
        r"\b(?:(?:25[0-5]|2[0-4][0-9]|1?[0-9]?[0-9])\.){3}(?:25[0-5]|2[0-4][0-9]|1?[0-9]?[0-9])\b",
    )
});
static PIX_RE: Fixed = LazyLock::new(|| {
    Regex::new(r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b")
});
static CEP_RE: Fixed = LazyLock::new(|| Regex::new(r"\b[0-9]{5}-[0-9]{3}\b"));

fn digits(s: &str) -> Vec<u32> {
    s.chars().filter_map(|c| c.to_digit(10)).collect()
}

fn luhn(s: &str) -> bool {
    let d = digits(s);
    let sum: u32 = d
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &x)| {
            if i % 2 == 1 {
                let y = x * 2;
                if y > 9 { y - 9 } else { y }
            } else {
                x
            }
        })
        .sum();
    (13..=19).contains(&d.len()) && sum.is_multiple_of(10)
}

/// Dígito verificador do CPF e do CNPJ (módulo 11).
fn mod11(d: &[u32], weights: &[u32]) -> u32 {
    let sum: u32 = d.iter().zip(weights).map(|(a, b)| a * b).sum();
    match sum % 11 {
        0 | 1 => 0,
        r => 11 - r,
    }
}

fn valid_cpf(s: &str) -> bool {
    let d = digits(s);
    if d.len() != 11 || d.iter().all(|&x| x == d[0]) {
        return false;
    }
    let w1: Vec<u32> = (2..=10).rev().collect();
    let w2: Vec<u32> = (2..=11).rev().collect();
    mod11(&d[..9], &w1) == d[9] && mod11(&d[..10], &w2) == d[10]
}

fn valid_cnpj(s: &str) -> bool {
    let d = digits(s);
    if d.len() != 14 || d.iter().all(|&x| x == d[0]) {
        return false;
    }
    const W1: [u32; 12] = [5, 4, 3, 2, 9, 8, 7, 6, 5, 4, 3, 2];
    const W2: [u32; 13] = [6, 5, 4, 3, 2, 9, 8, 7, 6, 5, 4, 3, 2];
    mod11(&d[..12], &W1) == d[12] && mod11(&d[..13], &W2) == d[13]
}

fn redact(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let on = |key| flag(&REDACT, v, key);
    let mut found: Vec<(usize, usize, Sensitive)> = Vec::new();
    // Quando a validação recusa um trecho, a busca recomeça no caractere seguinte: o regex
    // pode ter engolido o fim de outro número (`5678 4111 1111 1111`) e escondido o cartão.
    let mut add = |re: &Regex, kind: Sensitive, ok: &dyn Fn(&str) -> bool| {
        let mut pos = 0;
        while let Some(m) = re.find_at(input, pos) {
            if ok(m.as_str()) {
                found.push((m.start(), m.end(), kind));
                pos = m.end();
            } else {
                pos = m.start() + input[m.start()..].chars().next().map_or(1, char::len_utf8);
            }
            if pos >= input.len() {
                break;
            }
        }
    };
    let any = |_: &str| true;
    if on("emails") {
        add(fixed(&EMAIL_RE)?, Sensitive::Email, &any);
    }
    if on("cards") {
        add(fixed(&CARD_RE)?, Sensitive::Card, &luhn);
    }
    if on("cpf") {
        add(fixed(&CPF_RE)?, Sensitive::Cpf, &valid_cpf);
    }
    if on("cnpj") {
        add(fixed(&CNPJ_RE)?, Sensitive::Cnpj, &valid_cnpj);
    }
    if on("ips") {
        add(fixed(&IPV4_RE)?, Sensitive::Ip, &any);
    }
    if on("pix") {
        add(fixed(&PIX_RE)?, Sensitive::Pix, &any);
    }
    if on("cep") {
        add(fixed(&CEP_RE)?, Sensitive::Cep, &any);
    }
    if on("phones") {
        for c in fixed(&PHONE_DDD_RE)?.captures_iter(input) {
            if let Some(m) = c.get(1)
                && !input[m.end()..].starts_with(|c: char| c.is_ascii_digit())
            {
                found.push((m.start(), m.end(), Sensitive::Phone));
            }
        }
    }
    if on("urls") {
        for m in fixed(&URL_RE)?.find_iter(input) {
            let url = trim_url(m.as_str());
            if !url.is_empty() {
                found.push((m.start(), m.start() + url.len(), Sensitive::Url));
            }
        }
    }
    for word in REDACT.text(v, "words").lines().map(str::trim) {
        if word.is_empty() {
            continue;
        }
        let pattern = format!(r"\b{{start-half}}{}\b{{end-half}}", regex::escape(word));
        for m in user_regex(&pattern, true)?.find_iter(input) {
            found.push((m.start(), m.end(), Sensitive::Word));
        }
    }
    // O mais cedo ganha; no empate, o mais longo (o cartão inteiro, não o "telefone" dentro).
    found.sort_by(|a, b| a.0.cmp(&b.0).then((b.1 - b.0).cmp(&(a.1 - a.0))));
    let style = REDACT.text(v, "style");
    let mut out = String::with_capacity(input.len());
    let mut last = 0;
    for (start, end, kind) in found {
        if start < last {
            continue;
        }
        out.push_str(&input[last..start]);
        let hit = &input[start..end];
        match style {
            "label" => out.push_str(kind.label()),
            "partial" => out.push_str(&mask_partial(hit, kind)),
            _ => out.extend(hit.chars().map(|c| if c.is_whitespace() { c } else { '█' })),
        }
        last = end;
    }
    out.push_str(&input[last..]);
    done(out)
}

/// Cobre com `•` mantendo os separadores e o pedaço que ajuda a reconhecer o dado.
fn mask_partial(hit: &str, kind: Sensitive) -> String {
    let mask_digits_but_last = |keep: usize| {
        let total = hit.chars().filter(char::is_ascii_digit).count();
        let mut seen = 0;
        hit.chars()
            .map(|c| {
                if c.is_ascii_digit() {
                    seen += 1;
                    if seen > total.saturating_sub(keep) {
                        c
                    } else {
                        '•'
                    }
                } else {
                    c
                }
            })
            .collect::<String>()
    };
    match kind {
        Sensitive::Email => match hit.split_once('@') {
            Some((local, domain)) => {
                let n = local.chars().count();
                let masked: String = if n <= 1 {
                    "•".repeat(n)
                } else {
                    local
                        .chars()
                        .take(1)
                        .chain(std::iter::repeat_n('•', n - 1))
                        .collect()
                };
                format!("{masked}@{domain}")
            }
            None => "•".repeat(hit.chars().count()),
        },
        Sensitive::Card | Sensitive::Phone => mask_digits_but_last(4),
        Sensitive::Cpf | Sensitive::Cnpj => mask_digits_but_last(2),
        Sensitive::Ip => match hit.split_once('.') {
            Some((first, rest)) => format!(
                "{first}.{}",
                rest.chars()
                    .map(|c| if c == '.' { c } else { '•' })
                    .collect::<String>()
            ),
            None => "•".repeat(hit.chars().count()),
        },
        _ => hit
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if i == 0 || !c.is_alphanumeric() {
                    c
                } else {
                    '•'
                }
            })
            .collect(),
    }
}

// ---------------------------------------------------------------------------------------------
// Caracteres invisíveis

static INVISIBLE: ToolSpec = ToolSpec {
    id: "text.invisible",
    category: Category::Text,
    also_in: &[Category::Dev],
    name: "Caracteres invisíveis",
    icon: "⍽",
    description: "Mostra onde há NBSP, largura zero, marcas de direção e espaço no fim; ou tira tudo.",
    keywords: &[
        "invisíveis",
        "nbsp",
        "zero width",
        "largura zero",
        "espaço",
        "bom",
        "bidi",
        "caracteres ocultos",
    ],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "mode",
            label: "Modo",
            group: None,
            kind: OptionKind::Choice {
                choices: &[("show", "Mostrar"), ("remove", "Tirar")],
                default: "show",
            },
        },
        in_group(
            toggle("nbsp", "NBSP e outros espaços → espaço", true),
            "Tirar",
        ),
        in_group(toggle("zero_width", "Largura zero e BOM", true), "Tirar"),
        in_group(toggle("bidi", "Marcas de direção (bidi)", true), "Tirar"),
        in_group(
            toggle("soft_hyphen", "Hífen invisível (SHY)", true),
            "Tirar",
        ),
        in_group(toggle("control", "Caracteres de controle", true), "Tirar"),
        in_group(toggle("trailing", "Espaço no fim da linha", false), "Tirar"),
    ],
    variants: &[
        Variant {
            id: "show",
            label: "Mostrar",
            icon: "·→",
            preset: &[("mode", "show")],
        },
        Variant {
            id: "remove",
            label: "Tirar",
            icon: "⌫",
            preset: &[("mode", "remove")],
        },
    ],
    run: invisible,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Invisible {
    Tab,
    Nbsp,
    OtherSpace,
    ZeroWidth,
    Bom,
    Joiner,
    Bidi,
    SoftHyphen,
    Control,
}

impl Invisible {
    const ALL: [Invisible; 9] = [
        Invisible::Nbsp,
        Invisible::OtherSpace,
        Invisible::ZeroWidth,
        Invisible::Bom,
        Invisible::Bidi,
        Invisible::SoftHyphen,
        Invisible::Control,
        Invisible::Joiner,
        Invisible::Tab,
    ];

    fn of(c: char) -> Option<Invisible> {
        Some(match c {
            '\t' => Invisible::Tab,
            '\u{a0}' | '\u{202f}' => Invisible::Nbsp,
            '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{205f}' | '\u{3000}' => Invisible::OtherSpace,
            '\u{200b}' | '\u{2060}' | '\u{180e}' => Invisible::ZeroWidth,
            '\u{feff}' => Invisible::Bom,
            '\u{200c}' | '\u{200d}' => Invisible::Joiner,
            '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{061c}' => Invisible::Bidi,
            '\u{ad}' => Invisible::SoftHyphen,
            c if c.is_control() && c != '\n' && c != '\r' => Invisible::Control,
            _ => return None,
        })
    }

    fn label(self) -> &'static str {
        match self {
            Invisible::Tab => "Tab",
            Invisible::Nbsp => "Espaço sem quebra (NBSP)",
            Invisible::OtherSpace => "Outros espaços",
            Invisible::ZeroWidth => "Largura zero",
            Invisible::Bom => "BOM",
            Invisible::Joiner => "União de largura zero (normal em emoji)",
            Invisible::Bidi => "Marca de direção (bidi)",
            Invisible::SoftHyphen => "Hífen invisível (SHY)",
            Invisible::Control => "Controle",
        }
    }

    fn mark(self) -> &'static str {
        match self {
            Invisible::Tab => "→",
            Invisible::Nbsp | Invisible::OtherSpace => "⍽",
            Invisible::ZeroWidth => "⟦ZW⟧",
            Invisible::Bom => "⟦BOM⟧",
            Invisible::Joiner => "⟦ZWJ⟧",
            Invisible::Bidi => "⟦BIDI⟧",
            Invisible::SoftHyphen => "⟦SHY⟧",
            Invisible::Control => "⟦CTRL⟧",
        }
    }

    /// Tab e ZWJ (emoji compostos) são normais; o resto costuma ser lixo de cópia.
    fn suspicious(self) -> bool {
        !matches!(self, Invisible::Tab | Invisible::Joiner)
    }
}

/// Teto do "Texto marcado" no relatório.
const MARKED_MAX: usize = 64 * 1024;
/// Quantas posições listar por tipo.
const POSITIONS_MAX: usize = 5;

fn invisible(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let (lines, eol, trailing) = transform::split_lines(input);
    if INVISIBLE.text(v, "mode") == "remove" {
        let on = |key| flag(&INVISIBLE, v, key);
        let out: Vec<String> = lines
            .iter()
            .map(|line| {
                let mut s = String::with_capacity(line.len());
                for c in line.chars() {
                    match Invisible::of(c) {
                        Some(Invisible::Nbsp | Invisible::OtherSpace) if on("nbsp") => s.push(' '),
                        Some(Invisible::ZeroWidth | Invisible::Bom) if on("zero_width") => {}
                        Some(Invisible::Bidi) if on("bidi") => {}
                        Some(Invisible::SoftHyphen) if on("soft_hyphen") => {}
                        Some(Invisible::Control) if on("control") => {}
                        _ => s.push(c),
                    }
                }
                if on("trailing") {
                    let end = s.trim_end_matches(|c: char| is_blank(c)).len();
                    s.truncate(end);
                }
                s
            })
            .collect();
        return done(join_owned(&out, eol, trailing));
    }

    let mut counts: HashMap<Invisible, (usize, Vec<String>)> = HashMap::new();
    let mut trailing_lines: Vec<usize> = Vec::new();
    let mut marked = String::new();
    for (i, line) in lines.iter().enumerate() {
        let content = line.trim_end_matches(' ');
        if content.len() < line.len() || content.ends_with(|c: char| is_blank(c)) {
            trailing_lines.push(i + 1);
        }
        for (col, c) in line.chars().enumerate() {
            let kind = Invisible::of(c);
            if let Some(kind) = kind {
                let entry = counts.entry(kind).or_default();
                entry.0 += 1;
                if entry.1.len() < POSITIONS_MAX {
                    entry.1.push(format!("linha {}, coluna {}", i + 1, col + 1));
                }
            }
            if marked.len() < MARKED_MAX {
                match kind {
                    Some(kind) => marked.push_str(kind.mark()),
                    None => marked.push(c),
                }
            }
        }
        if marked.len() < MARKED_MAX {
            let trail = line.len() - content.len();
            if trail > 0 && marked.ends_with(&" ".repeat(trail)) {
                // Troca os espaços finais (já copiados) por `·`.
                marked.truncate(marked.len() - trail);
                marked.push_str(&"·".repeat(trail));
            }
            if i + 1 < lines.len() {
                marked.push('\n');
            }
        } else if !marked.ends_with('…') {
            marked.push('…');
        }
    }
    let suspicious: usize = counts
        .iter()
        .filter(|(k, _)| k.suspicious())
        .map(|(_, (n, _))| n)
        .sum();
    let summary = match suspicious {
        0 => "Nenhum caractere invisível suspeito.".to_string(),
        1 => "1 caractere invisível suspeito.".to_string(),
        n => format!("{} caracteres invisíveis suspeitos.", fmt_int(n)),
    };
    let mut rows = vec![InfoRow {
        label: "Resumo".into(),
        value: summary,
    }];
    for kind in Invisible::ALL {
        if let Some((n, positions)) = counts.get(&kind) {
            let more = if *n > positions.len() { "; …" } else { "" };
            rows.push(InfoRow {
                label: kind.label().into(),
                value: format!("{} · {}{more}", fmt_int(*n), positions.join("; ")),
            });
        }
    }
    if !trailing_lines.is_empty() {
        let shown: Vec<String> = trailing_lines
            .iter()
            .take(POSITIONS_MAX)
            .map(usize::to_string)
            .collect();
        let more = if trailing_lines.len() > POSITIONS_MAX {
            ", …"
        } else {
            ""
        };
        rows.push(InfoRow {
            label: "Espaço no fim da linha".into(),
            value: format!(
                "{} · linha {}{more}",
                if trailing_lines.len() == 1 {
                    "1 linha".to_string()
                } else {
                    format!("{} linhas", fmt_int(trailing_lines.len()))
                },
                shown.join(", ")
            ),
        });
    }
    rows.push(InfoRow {
        label: "Texto marcado".into(),
        value: marked,
    });
    Ok(ToolOutput::Info(rows))
}

// ---------------------------------------------------------------------------------------------
// HTML: leitor tolerante, usado por Remover tags e por HTML → Markdown

#[derive(Debug, PartialEq)]
enum HtmlToken<'a> {
    Text(&'a str),
    Open {
        name: String,
        attrs: Vec<(String, String)>,
        self_closing: bool,
    },
    Close(String),
}

/// Elementos cujo conteúdo é descartado (código, estilo e afins).
const HTML_SKIP: &[&str] = &["script", "style", "noscript", "template", "head", "title"];

fn html_tokens(html: &str) -> Vec<HtmlToken<'_>> {
    let mut out = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0;
    let mut text_start = 0;
    let lower = html.to_ascii_lowercase();
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &html[i..];
        let next = rest.as_bytes().get(1).copied();
        let end_of = |from: usize, pat: &str| lower[from..].find(pat).map(|p| from + p + pat.len());
        let skip_to = if rest.starts_with("<!--") {
            Some(end_of(i + 4, "-->").unwrap_or(bytes.len()))
        } else if matches!(next, Some(b'!' | b'?')) {
            Some(end_of(i, ">").unwrap_or(bytes.len()))
        } else {
            None
        };
        if let Some(to) = skip_to {
            if text_start < i {
                out.push(HtmlToken::Text(&html[text_start..i]));
            }
            i = to;
            text_start = i;
            continue;
        }
        let closing = next == Some(b'/');
        let name_from = i + 1 + usize::from(closing);
        let name_len = html[name_from..]
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b':')
            .count();
        let starts_with_letter = html[name_from..]
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic());
        if name_len == 0 || !starts_with_letter {
            i += 1; // `<` solto: é texto.
            continue;
        }
        let Some((tag_end, attrs, self_closing)) = parse_attrs(html, name_from + name_len) else {
            i += 1;
            continue;
        };
        if text_start < i {
            out.push(HtmlToken::Text(&html[text_start..i]));
        }
        let name = html[name_from..name_from + name_len].to_ascii_lowercase();
        i = tag_end;
        text_start = i;
        if closing {
            out.push(HtmlToken::Close(name));
            continue;
        }
        if HTML_SKIP.contains(&name.as_str()) && !self_closing {
            let close = format!("</{name}");
            let to = lower[i..].find(&close).map_or(bytes.len(), |p| i + p);
            let after = lower[to..].find('>').map_or(bytes.len(), |p| to + p + 1);
            i = after;
            text_start = i;
            continue;
        }
        out.push(HtmlToken::Open {
            name,
            attrs,
            self_closing,
        });
    }
    if text_start < bytes.len() {
        out.push(HtmlToken::Text(&html[text_start..]));
    }
    out
}

type Attrs = Vec<(String, String)>;

/// Lê os atributos a partir de `from` até o `>`; devolve o fim da tag.
fn parse_attrs(html: &str, from: usize) -> Option<(usize, Attrs, bool)> {
    let bytes = html.as_bytes();
    let mut i = from;
    let mut attrs = Vec::new();
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        match bytes.get(i)? {
            b'>' => return Some((i + 1, attrs, false)),
            b'/' if bytes.get(i + 1) == Some(&b'>') => return Some((i + 2, attrs, true)),
            b'/' => {
                i += 1;
                continue;
            }
            b'<' => return None,
            _ => {}
        }
        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && !b"=>/".contains(&bytes[i]) {
            i += 1;
        }
        let name = html[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if bytes.get(i) == Some(&b'=') {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            match bytes.get(i) {
                Some(&q @ (b'"' | b'\'')) => {
                    let end = html[i + 1..].find(q as char).map(|p| i + 1 + p)?;
                    value = decode_entities(&html[i + 1..end]).into_owned();
                    i = end + 1;
                }
                _ => {
                    let start = i;
                    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                        i += 1;
                    }
                    value = decode_entities(&html[start..i]).into_owned();
                }
            }
        }
        if !name.is_empty() {
            attrs.push((name, value));
        }
    }
}

fn attr<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn named_entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{a0}",
        "shy" => "\u{ad}",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "hellip" => "…",
        "mdash" => "—",
        "ndash" => "–",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        "laquo" => "«",
        "raquo" => "»",
        "euro" => "€",
        "cent" => "¢",
        "pound" => "£",
        "yen" => "¥",
        "deg" => "°",
        "middot" => "·",
        "bull" => "•",
        "times" => "×",
        "divide" => "÷",
        "sect" => "§",
        "para" => "¶",
        "plusmn" => "±",
        "frac12" => "½",
        "frac14" => "¼",
        "frac34" => "¾",
        "ordf" => "ª",
        "ordm" => "º",
        "iexcl" => "¡",
        "iquest" => "¿",
        "aacute" => "á",
        "Aacute" => "Á",
        "agrave" => "à",
        "Agrave" => "À",
        "acirc" => "â",
        "Acirc" => "Â",
        "atilde" => "ã",
        "Atilde" => "Ã",
        "auml" => "ä",
        "Auml" => "Ä",
        "ccedil" => "ç",
        "Ccedil" => "Ç",
        "eacute" => "é",
        "Eacute" => "É",
        "egrave" => "è",
        "Egrave" => "È",
        "ecirc" => "ê",
        "Ecirc" => "Ê",
        "euml" => "ë",
        "iacute" => "í",
        "Iacute" => "Í",
        "icirc" => "î",
        "iuml" => "ï",
        "ntilde" => "ñ",
        "Ntilde" => "Ñ",
        "oacute" => "ó",
        "Oacute" => "Ó",
        "ograve" => "ò",
        "ocirc" => "ô",
        "Ocirc" => "Ô",
        "otilde" => "õ",
        "Otilde" => "Õ",
        "ouml" => "ö",
        "uacute" => "ú",
        "Uacute" => "Ú",
        "ugrave" => "ù",
        "ucirc" => "û",
        "uuml" => "ü",
        "Uuml" => "Ü",
        "szlig" => "ß",
        _ => return None,
    })
}

/// `&amp;`, `&#233;` e `&#xE9;`; entidade desconhecida fica como está.
fn decode_entities(s: &str) -> Cow<'_, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let decoded = rest[1..].find(';').filter(|&p| p <= 32).and_then(|p| {
            let name = &rest[1..1 + p];
            let text = if let Some(num) = name.strip_prefix('#') {
                let code = match num.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => num.parse::<u32>().ok(),
                }?;
                char::from_u32(code).filter(|c| *c != '\0')?.to_string()
            } else {
                named_entity(name)?.to_string()
            };
            Some((text, p + 2))
        });
        match decoded {
            Some((text, len)) => {
                out.push_str(&text);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// Blocos que viram parágrafo (linha em branco antes e depois).
const HTML_BLOCKS: &[&str] = &[
    "p",
    "div",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "nav",
    "aside",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "dl",
    "table",
    "blockquote",
    "pre",
    "figure",
    "form",
    "hr",
    "address",
    "details",
    "summary",
    "fieldset",
];

/// Espaços em sequência viram um (NBSP também), como o navegador mostra.
fn collapse_html_space(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() || is_blank(c) {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
    out
}

/// Arruma as quebras: espaço no fim das linhas sai, um espaço solto no começo também, e no
/// máximo uma linha em branco seguida; linhas em branco das pontas saem.
fn tidy_blocks(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in s.split('\n') {
        let mut line = line.trim_end().to_string();
        if line.starts_with(' ') && !line.starts_with("  ") {
            line.remove(0);
        }
        if line.is_empty() && out.last().is_none_or(String::is_empty) {
            continue;
        }
        out.push(line);
    }
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    out
}

/// Termina a saída numa quebra (sem acumular).
fn ensure_newline(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

/// Termina a saída numa linha em branco (sem acumular).
fn ensure_blank(out: &mut String) {
    if out.is_empty() {
        return;
    }
    ensure_newline(out);
    if !out.ends_with("\n\n") {
        out.push('\n');
    }
}

// ---------------------------------------------------------------------------------------------
// Remover tags HTML

static STRIP_HTML: ToolSpec = ToolSpec {
    id: "text.strip_html",
    category: Category::Text,
    also_in: &[Category::Dev],
    name: "Remover tags HTML",
    icon: "</>",
    description: "Deixa só o texto: blocos viram quebras, entidades viram caracteres, script some.",
    keywords: &[
        "html",
        "tags",
        "remover tags",
        "texto puro",
        "strip",
        "limpar html",
    ],
    shape: ToolShape::Transform,
    options: &[
        toggle("list_dashes", "Itens de lista com “- ”", true),
        toggle("links", "Links como “texto (endereço)”", false),
        toggle("collapse", "Juntar espaços como o navegador", true),
    ],
    variants: &[],
    run: strip_html,
};

fn strip_html(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let dashes = flag(&STRIP_HTML, v, "list_dashes");
    let links = flag(&STRIP_HTML, v, "links");
    let collapse = flag(&STRIP_HTML, v, "collapse");
    let mut out = String::with_capacity(input.len());
    let mut pre = 0usize;
    let mut hrefs: Vec<Option<String>> = Vec::new();
    for token in html_tokens(input) {
        match token {
            HtmlToken::Text(t) => {
                let t = decode_entities(t);
                if pre > 0 || !collapse {
                    out.push_str(&t);
                } else {
                    out.push_str(&collapse_html_space(&t));
                }
            }
            HtmlToken::Open { name, attrs, .. } => match name.as_str() {
                "br" => out.push('\n'),
                "li" => {
                    ensure_newline(&mut out);
                    if dashes {
                        out.push_str("- ");
                    }
                }
                "tr" | "dt" | "dd" => ensure_newline(&mut out),
                "td" | "th" => {
                    if !out.ends_with('\n') && !out.is_empty() {
                        out.push('\t');
                    }
                }
                "a" => hrefs.push(attr(&attrs, "href").map(str::to_string)),
                "pre" => {
                    ensure_blank(&mut out);
                    pre += 1;
                }
                n if HTML_BLOCKS.contains(&n) => ensure_blank(&mut out),
                _ => {}
            },
            HtmlToken::Close(name) => match name.as_str() {
                "a" => {
                    if let Some(Some(href)) = hrefs.pop()
                        && links
                        && !href.is_empty()
                    {
                        out.push_str(&format!(" ({href})"));
                    }
                }
                "pre" => {
                    pre = pre.saturating_sub(1);
                    ensure_blank(&mut out);
                }
                "li" | "tr" | "dt" | "dd" => ensure_newline(&mut out),
                n if HTML_BLOCKS.contains(&n) => ensure_blank(&mut out),
                _ => {}
            },
        }
        if out.len() > MAX_OUTPUT {
            return Err(ToolError::TooLarge);
        }
    }
    let lines = tidy_blocks(&out);
    let (_, eol, trailing) = transform::split_lines(input);
    done(join_owned(&lines, eol, trailing))
}

// ---------------------------------------------------------------------------------------------
// Markdown ⇄ HTML

static MARKDOWN_HTML: ToolSpec = ToolSpec {
    id: "text.markdown_html",
    category: Category::Text,
    also_in: &[Category::Dev],
    name: "Markdown ⇄ HTML",
    icon: "M↔<",
    description: "Markdown (com tabelas e tarefas) para HTML seguro, ou HTML de volta para Markdown.",
    keywords: &["markdown", "html", "md", "converter", "gfm", "commonmark"],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "mode",
            label: "Sentido",
            group: None,
            kind: OptionKind::Choice {
                choices: &[
                    ("to_html", "Markdown → HTML"),
                    ("to_markdown", "HTML → Markdown"),
                ],
                default: "to_html",
            },
        },
        in_group(
            toggle(
                "sanitize",
                "HTML seguro (sem HTML cru nem javascript:)",
                true,
            ),
            "Markdown → HTML",
        ),
        in_group(
            toggle("full_document", "Documento completo (<html>…)", false),
            "Markdown → HTML",
        ),
        in_group(
            OptionSpec {
                key: "emphasis",
                label: "Itálico com",
                group: None,
                kind: OptionKind::Choice {
                    choices: &[("_", "_itálico_"), ("*", "*itálico*")],
                    default: "_",
                },
            },
            "HTML → Markdown",
        ),
    ],
    variants: &[
        Variant {
            id: "to_html",
            label: "Markdown → HTML",
            icon: "M→<",
            preset: &[("mode", "to_html")],
        },
        Variant {
            id: "to_markdown",
            label: "HTML → Markdown",
            icon: "<→M",
            preset: &[("mode", "to_markdown")],
        },
    ],
    run: markdown_html,
};

fn markdown_options() -> pulldown_cmark::Options {
    use pulldown_cmark::Options;
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
}

/// Endereço que executa código ao ser clicado.
fn dangerous_url(url: &str) -> bool {
    let u: String = url
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect::<String>()
        .to_ascii_lowercase();
    u.starts_with("javascript:")
        || u.starts_with("vbscript:")
        || (u.starts_with("data:") && !u.starts_with("data:image/"))
}

fn markdown_html(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    if MARKDOWN_HTML.text(v, "mode") == "to_markdown" {
        return done(html_to_markdown(input, MARKDOWN_HTML.text(v, "emphasis"))?);
    }
    use pulldown_cmark::{CowStr, Event, Parser, Tag};
    let sanitize = flag(&MARKDOWN_HTML, v, "sanitize");
    let safe = |url: CowStr<'static>| -> CowStr<'static> {
        if sanitize && dangerous_url(&url) {
            CowStr::Borrowed("#")
        } else {
            url
        }
    };
    let events = Parser::new_ext(input, markdown_options()).map(|event| match event {
        Event::Html(h) | Event::InlineHtml(h) if sanitize => Event::Text(h),
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Link {
            link_type,
            dest_url: safe(dest_url.into_static()),
            title,
            id,
        }),
        Event::Start(Tag::Image {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Image {
            link_type,
            dest_url: safe(dest_url.into_static()),
            title,
            id,
        }),
        other => other,
    });
    let mut body = String::with_capacity(input.len() * 3 / 2);
    pulldown_cmark::html::push_html(&mut body, events);
    if flag(&MARKDOWN_HTML, v, "full_document") {
        body = format!(
            "<!DOCTYPE html>\n<html lang=\"pt-BR\">\n<head>\n<meta charset=\"utf-8\">\n<title>Documento</title>\n</head>\n<body>\n{body}</body>\n</html>\n"
        );
    }
    done(body)
}

/// Escapa o que o Markdown leria como marcação no meio do texto.
fn md_escape(s: &str) -> Cow<'_, str> {
    if !s.contains(['*', '_', '`', '\\']) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        if matches!(c, '*' | '_' | '`' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    Cow::Owned(out)
}

/// Lista aberta no HTML → Markdown: numerada (com o próximo número) ou não.
struct MdList {
    ordered: bool,
    next: usize,
}

/// Uma tabela em construção.
#[derive(Default)]
struct MdTable {
    rows: Vec<(Vec<String>, bool)>,
}

fn html_to_markdown(input: &str, emphasis: &str) -> Result<String, ToolError> {
    let em = if emphasis == "*" { "*" } else { "_" };
    // Pilha de saídas: link, célula, citação e `pre` escrevem num buffer próprio.
    let mut stack: Vec<String> = vec![String::new()];
    let mut hrefs: Vec<String> = Vec::new();
    let mut lists: Vec<MdList> = Vec::new();
    let mut tables: Vec<MdTable> = Vec::new();
    let mut pre_lang: Vec<String> = Vec::new();
    let mut quotes = 0usize;
    let mut in_code = false;
    for token in html_tokens(input) {
        let pre = !pre_lang.is_empty();
        match token {
            HtmlToken::Text(t) => {
                let t = decode_entities(t);
                let Some(out) = stack.last_mut() else {
                    continue;
                };
                if pre {
                    out.push_str(&t);
                } else if in_code {
                    out.push_str(&collapse_html_space(&t));
                } else {
                    let text = collapse_html_space(&t);
                    // Espaço solto no começo de uma linha não conta.
                    let text = if out.is_empty() || out.ends_with('\n') {
                        text.trim_start().to_string()
                    } else {
                        text
                    };
                    out.push_str(&md_escape(&text));
                }
            }
            HtmlToken::Open { name, attrs, .. } => {
                let Some(out) = stack.last_mut() else {
                    continue;
                };
                if pre {
                    if name == "code"
                        && let Some(lang) = attr(&attrs, "class").and_then(|c| {
                            c.split_whitespace()
                                .find_map(|x| x.strip_prefix("language-"))
                        })
                        && let Some(slot) = pre_lang.last_mut()
                    {
                        *slot = lang.to_string();
                    }
                    continue;
                }
                match name.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        ensure_blank(out);
                        let level = usize::from(name.as_bytes()[1] - b'0');
                        out.push_str(&"#".repeat(level));
                        out.push(' ');
                    }
                    "p" | "div" | "section" | "article" | "header" | "footer" | "main" => {
                        if lists.is_empty() {
                            ensure_blank(out);
                        }
                    }
                    "br" => out.push_str("\\\n"),
                    "hr" => {
                        ensure_blank(out);
                        out.push_str("---\n\n");
                    }
                    "strong" | "b" => out.push_str("**"),
                    "em" | "i" => out.push_str(em),
                    "del" | "s" | "strike" => out.push_str("~~"),
                    "code" => {
                        out.push('`');
                        in_code = true;
                    }
                    "a" => {
                        hrefs.push(attr(&attrs, "href").unwrap_or("").to_string());
                        stack.push(String::new());
                    }
                    "img" => {
                        let alt = attr(&attrs, "alt").unwrap_or("");
                        let src = attr(&attrs, "src").unwrap_or("");
                        out.push_str(&format!("![{alt}]({src})"));
                    }
                    "ul" | "ol" => {
                        if lists.is_empty() {
                            ensure_blank(out);
                        } else {
                            ensure_newline(out);
                        }
                        let start = attr(&attrs, "start")
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(1);
                        lists.push(MdList {
                            ordered: name == "ol",
                            next: start,
                        });
                    }
                    "li" => {
                        ensure_newline(out);
                        let depth = lists.len().saturating_sub(1);
                        out.push_str(&"  ".repeat(depth));
                        match lists.last_mut() {
                            Some(list) if list.ordered => {
                                out.push_str(&format!("{}. ", list.next));
                                list.next += 1;
                            }
                            _ => out.push_str("- "),
                        }
                    }
                    "blockquote" => {
                        ensure_blank(out);
                        quotes += 1;
                        stack.push(String::new());
                    }
                    "pre" => {
                        ensure_blank(out);
                        pre_lang.push(String::new());
                        stack.push(String::new());
                    }
                    "table" => {
                        ensure_blank(out);
                        tables.push(MdTable::default());
                    }
                    "tr" => {
                        if let Some(t) = tables.last_mut() {
                            t.rows.push((Vec::new(), false));
                        }
                    }
                    "td" | "th" => {
                        if let Some(t) = tables.last_mut() {
                            if t.rows.is_empty() {
                                t.rows.push((Vec::new(), false));
                            }
                            if name == "th"
                                && let Some(row) = t.rows.last_mut()
                            {
                                row.1 = true;
                            }
                        }
                        stack.push(String::new());
                    }
                    _ => {}
                }
            }
            HtmlToken::Close(name) => {
                if pre && name != "pre" {
                    continue;
                }
                match name.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        if let Some(out) = stack.last_mut() {
                            ensure_blank(out);
                        }
                    }
                    "p" | "div" | "section" | "article" | "header" | "footer" | "main" => {
                        if let Some(out) = stack.last_mut()
                            && lists.is_empty()
                        {
                            ensure_blank(out);
                        }
                    }
                    "strong" | "b" => push_top(&mut stack, "**"),
                    "em" | "i" => push_top(&mut stack, em),
                    "del" | "s" | "strike" => push_top(&mut stack, "~~"),
                    "code" => {
                        push_top(&mut stack, "`");
                        in_code = false;
                    }
                    "a" => {
                        if stack.len() > 1
                            && let Some(text) = stack.pop()
                        {
                            let href = hrefs.pop().unwrap_or_default();
                            let link = if href.is_empty() {
                                text
                            } else {
                                format!("[{}]({href})", text.trim())
                            };
                            push_top(&mut stack, &link);
                        }
                    }
                    "ul" | "ol" => {
                        lists.pop();
                        if let Some(out) = stack.last_mut()
                            && lists.is_empty()
                        {
                            ensure_blank(out);
                        }
                    }
                    "blockquote" => {
                        if quotes > 0 && stack.len() > 1 {
                            quotes -= 1;
                            if let Some(inner) = stack.pop() {
                                let quoted: Vec<String> = tidy_blocks(&inner)
                                    .iter()
                                    .map(|l| {
                                        if l.is_empty() {
                                            ">".into()
                                        } else {
                                            format!("> {l}")
                                        }
                                    })
                                    .collect();
                                if let Some(out) = stack.last_mut() {
                                    out.push_str(&quoted.join("\n"));
                                    ensure_blank(out);
                                }
                            }
                        }
                    }
                    "pre" => {
                        if let (Some(lang), true) = (pre_lang.pop(), stack.len() > 1)
                            && let Some(code) = stack.pop()
                        {
                            let code = code.strip_suffix('\n').unwrap_or(&code);
                            let fence = if code.contains("```") { "~~~" } else { "```" };
                            if let Some(out) = stack.last_mut() {
                                out.push_str(&format!("{fence}{lang}\n{code}\n{fence}"));
                                ensure_blank(out);
                            }
                        }
                    }
                    "td" | "th" => {
                        if stack.len() > 1
                            && let Some(cell) = stack.pop()
                            && let Some(row) = tables.last_mut().and_then(|t| t.rows.last_mut())
                        {
                            row.0
                                .push(cell.trim().replace('|', "\\|").replace('\n', " "));
                        }
                    }
                    "table" => {
                        if let Some(table) = tables.pop()
                            && let Some(out) = stack.last_mut()
                        {
                            out.push_str(&render_md_table(table));
                            ensure_blank(out);
                        }
                    }
                    _ => {}
                }
            }
        }
        if stack.iter().map(String::len).sum::<usize>() > MAX_OUTPUT {
            return Err(ToolError::TooLarge);
        }
    }
    // Buffers que ficaram abertos (HTML sem fechar) entram no fim, na ordem.
    let all = stack.concat();
    Ok(tidy_blocks(&all).join("\n"))
}

fn push_top(stack: &mut [String], s: &str) {
    if let Some(out) = stack.last_mut() {
        out.push_str(s);
    }
}

/// Tabela GFM. Sem `<th>` na primeira linha, o cabeçalho fica vazio (não promove dados).
fn render_md_table(table: MdTable) -> String {
    let rows: Vec<(Vec<String>, bool)> = table
        .rows
        .into_iter()
        .filter(|(cells, _)| !cells.is_empty())
        .collect();
    let cols = rows.iter().map(|(c, _)| c.len()).max().unwrap_or(0);
    if cols == 0 {
        return String::new();
    }
    let line = |cells: &[String]| {
        let mut padded: Vec<String> = cells.to_vec();
        padded.resize(cols, String::new());
        format!("| {} |", padded.join(" | "))
    };
    let mut out = Vec::new();
    let mut body = rows.as_slice();
    match rows.first() {
        Some((cells, true)) => {
            out.push(line(cells));
            body = &rows[1..];
        }
        _ => out.push(line(&vec![String::new(); cols])),
    }
    out.push(format!("| {} |", vec!["---"; cols].join(" | ")));
    out.extend(body.iter().map(|(cells, _)| line(cells)));
    out.join("\n")
}

// ---------------------------------------------------------------------------------------------
// Sumário de Markdown

static MARKDOWN_TOC: ToolSpec = ToolSpec {
    id: "text.markdown_toc",
    category: Category::Text,
    also_in: &[Category::Dev],
    name: "Sumário de Markdown",
    icon: "≡#",
    description: "Lista os títulos com links no padrão do GitHub, sem contar blocos de código.",
    keywords: &["sumário", "índice", "toc", "markdown", "títulos", "readme"],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "max_level",
            label: "Até",
            group: None,
            kind: OptionKind::Choice {
                choices: &[("2", "H1–H2"), ("3", "H1–H3"), ("6", "Todos")],
                default: "3",
            },
        },
        OptionSpec {
            key: "min_level",
            label: "A partir do nível",
            group: None,
            kind: OptionKind::Number {
                min: 1,
                max: 6,
                default: 1,
            },
        },
        toggle("numbered", "Numerado", false),
        OptionSpec {
            key: "indent",
            label: "Recuo",
            group: None,
            kind: OptionKind::Choice {
                choices: &[("2", "2 espaços"), ("4", "4 espaços")],
                default: "2",
            },
        },
        toggle("ascii_anchors", "Âncoras sem acentos", false),
    ],
    variants: &[],
    run: markdown_toc,
};

/// Âncora no estilo do GitHub: minúsculas, sem pontuação (menos `-` e `_`), espaço → `-`.
fn github_anchor(text: &str, ascii: bool) -> String {
    let base = if ascii {
        unaccent(text, false, true)
    } else {
        text.to_string()
    };
    base.to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c if c.is_alphanumeric() => Some(c),
            _ => None,
        })
        .collect()
}

fn markdown_toc(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let max: usize = MARKDOWN_TOC.text(v, "max_level").parse().unwrap_or(3);
    let min = usize::try_from(MARKDOWN_TOC.number(v, "min_level")).unwrap_or(1);
    let ascii = flag(&MARKDOWN_TOC, v, "ascii_anchors");
    let numbered = flag(&MARKDOWN_TOC, v, "numbered");
    let indent: usize = MARKDOWN_TOC.text(v, "indent").parse().unwrap_or(2);
    let mut headings: Vec<(usize, String)> = Vec::new();
    let mut current: Option<(usize, String)> = None;
    for event in Parser::new_ext(input, markdown_options()) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                current = Some((level as usize, String::new()));
            }
            Event::Text(t) | Event::Code(t) => {
                if let Some((_, text)) = current.as_mut() {
                    text.push_str(&t);
                }
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(h) = current.take() {
                    headings.push(h);
                }
            }
            _ => {}
        }
    }
    // Âncoras repetidas ganham -1, -2… contando todos os títulos, como no GitHub.
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut items: Vec<(usize, String, String)> = Vec::new();
    for (level, text) in headings {
        let base = github_anchor(&text, ascii);
        let n = seen.entry(base.clone()).or_insert(0);
        let anchor = if *n == 0 {
            base.clone()
        } else {
            format!("{base}-{n}")
        };
        *n += 1;
        if (min..=max).contains(&level) {
            items.push((level, text, anchor));
        }
    }
    let Some(top) = items.iter().map(|(l, _, _)| *l).min() else {
        return Ok(ToolOutput::Info(vec![InfoRow {
            label: "Sumário".into(),
            value: "Nenhum título encontrado nesses níveis.".into(),
        }]));
    };
    let (_, eol, _) = transform::split_lines(input);
    let mut out = String::new();
    for (level, text, anchor) in items {
        let label = text.replace('[', "\\[").replace(']', "\\]");
        let marker = if numbered { "1." } else { "-" };
        out.push_str(&" ".repeat((level - top) * indent));
        out.push_str(&format!("{marker} [{label}](#{anchor}){eol}"));
    }
    done(out)
}

// ---------------------------------------------------------------------------------------------
// Texto estilizado

static FANCY: ToolSpec = ToolSpec {
    id: "text.fancy",
    category: Category::Text,
    also_in: &[],
    name: "Texto estilizado",
    icon: "𝐀a",
    description: "Negrito, itálico, manuscrito e outros estilos Unicode para redes sociais; e de volta ao normal. Leitores de tela soletram esses caracteres.",
    keywords: &[
        "fancy",
        "negrito",
        "itálico",
        "estilizado",
        "unicode",
        "instagram",
        "fonte",
        "ponta-cabeça",
        "tachado",
    ],
    shape: ToolShape::Transform,
    options: &[OptionSpec {
        key: "style",
        label: "Estilo",
        group: None,
        kind: OptionKind::Choice {
            choices: &[
                ("bold", "𝐍𝐞𝐠𝐫𝐢𝐭𝐨"),
                ("italic", "𝐼𝑡𝑎́𝑙𝑖𝑐𝑜"),
                ("script", "𝓜𝓪𝓷𝓾𝓼𝓬𝓻𝓲𝓽𝓸"),
                ("strike", "T̶a̶c̶h̶a̶d̶o̶"),
                ("upside", "ɐɔǝqɐɔ-ɐʇuod"),
                ("smallcaps", "Vᴇʀꜱᴀʟᴇᴛᴇ"),
                ("bubble", "Ⓑⓞⓛⓗⓐ"),
                ("plain", "Normal (desfaz)"),
            ],
            default: "bold",
        },
    }],
    variants: &[
        Variant {
            id: "bold",
            label: "Negrito",
            icon: "𝐁",
            preset: &[("style", "bold")],
        },
        Variant {
            id: "italic",
            label: "Itálico",
            icon: "𝐼",
            preset: &[("style", "italic")],
        },
        Variant {
            id: "script",
            label: "Manuscrito",
            icon: "𝓢",
            preset: &[("style", "script")],
        },
        Variant {
            id: "strike",
            label: "Tachado",
            icon: "S̶",
            preset: &[("style", "strike")],
        },
        Variant {
            id: "upside",
            label: "De ponta-cabeça",
            icon: "ɐ",
            preset: &[("style", "upside")],
        },
        Variant {
            id: "smallcaps",
            label: "Versalete",
            icon: "ꜱᴄ",
            preset: &[("style", "smallcaps")],
        },
        Variant {
            id: "bubble",
            label: "Bolhas",
            icon: "Ⓑ",
            preset: &[("style", "bubble")],
        },
        Variant {
            id: "plain",
            label: "Normal",
            icon: "Aa",
            preset: &[("style", "plain")],
        },
    ],
    run: fancy,
};

/// Pares (normal, de ponta-cabeça). Sem repetição do lado direito: dá para desvirar.
const UPSIDE: &[(char, char)] = &[
    ('a', 'ɐ'),
    ('b', 'q'),
    ('c', 'ɔ'),
    ('d', 'p'),
    ('e', 'ǝ'),
    ('f', 'ɟ'),
    ('g', 'ƃ'),
    ('h', 'ɥ'),
    ('i', 'ᴉ'),
    ('j', 'ɾ'),
    ('k', 'ʞ'),
    ('m', 'ɯ'),
    ('n', 'u'),
    ('p', 'd'),
    ('q', 'b'),
    ('r', 'ɹ'),
    ('t', 'ʇ'),
    ('u', 'n'),
    ('v', 'ʌ'),
    ('w', 'ʍ'),
    ('y', 'ʎ'),
    ('A', '∀'),
    ('B', 'ꓭ'),
    ('C', 'Ɔ'),
    ('D', 'ᗡ'),
    ('E', 'Ǝ'),
    ('F', 'Ⅎ'),
    ('G', '⅁'),
    ('J', 'ſ'),
    ('K', 'ꓘ'),
    ('L', '˥'),
    ('M', 'W'),
    ('P', 'Ԁ'),
    ('Q', 'Ό'),
    ('R', 'ᴚ'),
    ('T', '⊥'),
    ('U', '∩'),
    ('V', 'Λ'),
    ('W', 'M'),
    ('Y', '⅄'),
    ('1', 'Ɩ'),
    ('2', 'ᄅ'),
    ('3', 'Ɛ'),
    ('4', 'ㄣ'),
    ('5', 'ϛ'),
    ('6', '9'),
    ('7', 'ㄥ'),
    ('9', '6'),
    ('.', '˙'),
    (',', '\''),
    ('\'', ','),
    ('?', '¿'),
    ('!', '¡'),
    ('(', ')'),
    (')', '('),
    ('[', ']'),
    (']', '['),
    ('{', '}'),
    ('}', '{'),
    ('<', '>'),
    ('>', '<'),
    ('_', '‾'),
    ('&', '⅋'),
];

/// Letras que só aparecem em texto de ponta-cabeça: revelam a linha a desvirar. Ficam de
/// fora as que existem em texto comum (`¿`, `¡`, `Λ` grego, `ſ`…).
fn is_upside_marker(c: char) -> bool {
    matches!(
        c,
        'ɐ' | 'ɔ'
            | 'ǝ'
            | 'ɟ'
            | 'ƃ'
            | 'ɥ'
            | 'ᴉ'
            | 'ɾ'
            | 'ʞ'
            | 'ɯ'
            | 'ɹ'
            | 'ʇ'
            | 'ʌ'
            | 'ʍ'
            | 'ʎ'
            | '∀'
            | 'ꓭ'
            | 'Ɔ'
            | 'ᗡ'
            | 'Ǝ'
            | 'Ⅎ'
            | '⅁'
            | 'ꓘ'
            | '˥'
            | 'Ԁ'
            | 'ᴚ'
            | '⊥'
            | '⅄'
            | 'Ɩ'
            | 'ᄅ'
            | 'ㄣ'
            | 'ϛ'
            | 'ㄥ'
            | '⅋'
    )
}

const SMALLCAPS: &[(char, char)] = &[
    ('a', 'ᴀ'),
    ('b', 'ʙ'),
    ('c', 'ᴄ'),
    ('d', 'ᴅ'),
    ('e', 'ᴇ'),
    ('f', 'ꜰ'),
    ('g', 'ɢ'),
    ('h', 'ʜ'),
    ('i', 'ɪ'),
    ('j', 'ᴊ'),
    ('k', 'ᴋ'),
    ('l', 'ʟ'),
    ('m', 'ᴍ'),
    ('n', 'ɴ'),
    ('o', 'ᴏ'),
    ('p', 'ᴘ'),
    ('q', 'ǫ'),
    ('r', 'ʀ'),
    ('s', 'ꜱ'),
    ('t', 'ᴛ'),
    ('u', 'ᴜ'),
    ('v', 'ᴠ'),
    ('w', 'ᴡ'),
    ('y', 'ʏ'),
    ('z', 'ᴢ'),
];

/// Letras matemáticas com "buraco" no bloco (já existiam no bloco de letras semelhantes).
fn math_hole(style: &str, c: char) -> Option<char> {
    Some(match (style, c) {
        ("italic", 'h') => 'ℎ',
        ("script", 'B') => 'ℬ',
        ("script", 'E') => 'ℰ',
        ("script", 'F') => 'ℱ',
        ("script", 'H') => 'ℋ',
        ("script", 'I') => 'ℐ',
        ("script", 'L') => 'ℒ',
        ("script", 'M') => 'ℳ',
        ("script", 'R') => 'ℛ',
        ("script", 'e') => 'ℯ',
        ("script", 'g') => 'ℊ',
        ("script", 'o') => 'ℴ',
        _ => return None,
    })
}

fn offset(c: char, from: char, to: u32) -> Option<char> {
    char::from_u32(to + (c as u32 - from as u32))
}

fn style_char(style: &str, c: char) -> Option<char> {
    if let Some(hole) = math_hole(style, c) {
        return Some(hole);
    }
    let (upper, lower, digit) = match style {
        "bold" => (0x1D400, 0x1D41A, Some(0x1D7CE)),
        "italic" => (0x1D434, 0x1D44E, None),
        "script" => (0x1D49C, 0x1D4B6, None),
        _ => return None,
    };
    match c {
        'A'..='Z' => offset(c, 'A', upper),
        'a'..='z' => offset(c, 'a', lower),
        '0'..='9' => digit.and_then(|d| offset(c, '0', d)),
        _ => None,
    }
}

fn fancy(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let style = FANCY.text(v, "style");
    // Decompõe antes: a letra-base ganha o estilo e o acento vem como marca combinante.
    let nfd: String = input.nfd().collect();
    let out = match style {
        "plain" => return done(fancy_plain(input)),
        "strike" => {
            let mut s = String::with_capacity(nfd.len() * 3);
            for c in nfd.chars() {
                s.push(c);
                if !c.is_whitespace() && !is_latin_mark(c) {
                    s.push('\u{336}');
                }
            }
            s
        }
        "upside" => {
            let (lines, eol, trailing) = transform::split_lines(&nfd);
            let flipped: Vec<String> = lines
                .iter()
                .map(|line| {
                    line.graphemes(true)
                        .rev()
                        .map(|g| g.chars().map(flip_char).collect::<String>())
                        .collect()
                })
                .collect();
            join_owned(&flipped, eol, trailing)
        }
        "smallcaps" => nfd
            .chars()
            .map(|c| {
                SMALLCAPS
                    .iter()
                    .find(|(p, _)| *p == c)
                    .map_or(c, |(_, s)| *s)
            })
            .collect(),
        "bubble" => nfd
            .chars()
            .map(|c| match c {
                'A'..='Z' => offset(c, 'A', 0x24B6).unwrap_or(c),
                'a'..='z' => offset(c, 'a', 0x24D0).unwrap_or(c),
                '1'..='9' => offset(c, '1', 0x2460).unwrap_or(c),
                '0' => '⓪',
                _ => c,
            })
            .collect(),
        _ => nfd
            .chars()
            .map(|c| style_char(style, c).unwrap_or(c))
            .collect(),
    };
    done(out)
}

fn flip_char(c: char) -> char {
    UPSIDE.iter().find(|(p, _)| *p == c).map_or(c, |(_, f)| *f)
}

fn unflip_char(c: char) -> char {
    UPSIDE.iter().find(|(_, f)| *f == c).map_or(c, |(p, _)| *p)
}

/// Caractere estilizado que a compatibilidade Unicode (NFKC) devolve à letra comum.
fn is_styled_compat(c: char) -> bool {
    matches!(c,
        '\u{1D400}'..='\u{1D7FF}'
        | '\u{24B6}'..='\u{24EA}'
        | '\u{2460}'..='\u{2468}'
        | '\u{FF10}'..='\u{FF19}'
        | '\u{FF21}'..='\u{FF3A}'
        | '\u{FF41}'..='\u{FF5A}'
        | 'ℎ' | 'ℬ' | 'ℰ' | 'ℱ' | 'ℋ' | 'ℐ' | 'ℒ' | 'ℳ' | 'ℛ' | 'ℯ' | 'ℊ' | 'ℴ'
        | 'ℂ' | 'ℍ' | 'ℕ' | 'ℙ' | 'ℚ' | 'ℝ' | 'ℤ' | 'ℭ' | 'ℌ' | 'ℑ' | 'ℜ' | 'ℨ')
}

/// Desfaz todos os estilos. Só toca nos caracteres estilizados: `½`, `º` e `ﬁ` do texto
/// comum ficam como estão. Uma linha com letras de ponta-cabeça é desvirada inteira.
fn fancy_plain(input: &str) -> String {
    let (lines, eol, trailing) = transform::split_lines(input);
    let out: Vec<String> = lines
        .iter()
        .map(|line| {
            let line: String = if line.chars().any(is_upside_marker) {
                line.nfd()
                    .collect::<String>()
                    .graphemes(true)
                    .rev()
                    .map(|g| g.chars().map(unflip_char).collect::<String>())
                    .collect()
            } else {
                (*line).to_string()
            };
            let mut plain = String::with_capacity(line.len());
            for c in line.chars() {
                if matches!(c, '\u{335}' | '\u{336}' | '\u{338}') {
                    continue;
                }
                if is_styled_compat(c) {
                    plain.extend(std::iter::once(c).nfkc());
                } else if let Some((p, _)) = SMALLCAPS.iter().find(|(_, s)| *s == c) {
                    plain.push(*p);
                } else {
                    plain.push(c);
                }
            }
            plain.nfc().collect()
        })
        .collect();
    join_owned(&out, eol, trailing)
}

// ---------------------------------------------------------------------------------------------
// Formatar Markdown

static MARKDOWN_FORMAT: ToolSpec = ToolSpec {
    id: "text.markdown_format",
    category: Category::Text,
    also_in: &[Category::Dev],
    name: "Formatar Markdown",
    icon: "M✓",
    description: "Títulos com #, um só marcador de lista, linhas em branco certas e tabelas alinhadas; código intacto.",
    keywords: &[
        "markdown", "formatar", "md", "prettier", "arrumar", "lint", "tabela",
    ],
    shape: ToolShape::Transform,
    options: &[
        OptionSpec {
            key: "bullet",
            label: "Marcador",
            group: None,
            kind: OptionKind::Choice {
                choices: &[("-", "- item"), ("*", "* item")],
                default: "-",
            },
        },
        OptionSpec {
            key: "ordered",
            label: "Listas numeradas",
            group: None,
            kind: OptionKind::Choice {
                choices: &[("sequential", "1. 2. 3."), ("ones", "1. 1. 1.")],
                default: "sequential",
            },
        },
        toggle(
            "blank_around",
            "Linha em branco ao redor de títulos, listas, tabelas e código",
            true,
        ),
        toggle("fix_headings", "Consertar #Título sem espaço", true),
        toggle("align_tables", "Alinhar tabelas", true),
    ],
    variants: &[],
    run: markdown_format,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum MdKind {
    Para,
    Heading,
    List,
    Table,
    Fence,
    Quote,
    Rule,
    Other,
}

static MD_FENCE_RE: Fixed = LazyLock::new(|| Regex::new(r"^ {0,3}(`{3,}|~{3,})"));
static MD_ATX_RE: Fixed =
    LazyLock::new(|| Regex::new(r"^ {0,3}(#{1,6})(?:([ \t]+)(.*?))?(?:[ \t]+#+)?[ \t]*$"));
static MD_ATX_TIGHT_RE: Fixed = LazyLock::new(|| Regex::new(r"^ {0,3}(#{1,6})([^#\s].*?)\s*$"));
static MD_RULE_RE: Fixed =
    LazyLock::new(|| Regex::new(r"^ {0,3}(?:(?:-[ \t]*){3,}|(?:\*[ \t]*){3,}|(?:_[ \t]*){3,})$"));
static MD_LIST_RE: Fixed = LazyLock::new(|| Regex::new(r"^( *)([-*+]|[0-9]{1,9}[.)])([ \t]+.*|)$"));
static MD_SETEXT_RE: Fixed = LazyLock::new(|| Regex::new(r"^ {0,3}(=+|-+)[ \t]*$"));
static MD_TABLE_SEP_RE: Fixed =
    LazyLock::new(|| Regex::new(r"^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$"));

fn markdown_format(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let fence_re = fixed(&MD_FENCE_RE)?;
    let atx_re = fixed(&MD_ATX_RE)?;
    let tight_re = fixed(&MD_ATX_TIGHT_RE)?;
    let rule_re = fixed(&MD_RULE_RE)?;
    let list_re = fixed(&MD_LIST_RE)?;
    let setext_re = fixed(&MD_SETEXT_RE)?;
    let sep_re = fixed(&MD_TABLE_SEP_RE)?;
    let bullet = MARKDOWN_FORMAT.text(v, "bullet");
    let ones = MARKDOWN_FORMAT.text(v, "ordered") == "ones";
    let blank_around = flag(&MARKDOWN_FORMAT, v, "blank_around");
    let fix = flag(&MARKDOWN_FORMAT, v, "fix_headings");
    let align = flag(&MARKDOWN_FORMAT, v, "align_tables");

    let (lines, eol, trailing) = transform::split_lines(input);
    let mut out: Vec<String> = Vec::new();
    let mut kinds: Vec<MdKind> = Vec::new();
    // Contadores das listas numeradas abertas: (recuo, próximo número).
    let mut counters: Vec<(usize, u64)> = Vec::new();
    let emit = |out: &mut Vec<String>, kinds: &mut Vec<MdKind>, kind: MdKind, line: String| {
        let prev = kinds.last().copied();
        let prev_blank = out.last().is_none_or(String::is_empty);
        let boundary = |k: MdKind| {
            matches!(
                k,
                MdKind::Heading | MdKind::List | MdKind::Table | MdKind::Fence | MdKind::Rule
            )
        };
        if blank_around
            && !prev_blank
            && let Some(p) = prev
            && ((p != kind && (boundary(p) || boundary(kind)))
                || (p == kind && kind == MdKind::Heading))
        {
            out.push(String::new());
            kinds.push(MdKind::Other);
        }
        out.push(line);
        kinds.push(kind);
    };
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let next_blank = lines.get(i + 1).is_none_or(|l| l.trim().is_empty());
        // Bloco de código cercado: copiado como está até fechar.
        if let Some(m) = fence_re.captures(line).and_then(|c| c.get(1)) {
            let marker = m.as_str();
            emit(&mut out, &mut kinds, MdKind::Fence, line.to_string());
            i += 1;
            while i < lines.len() {
                let l = lines[i];
                out.push(l.to_string());
                kinds.push(MdKind::Fence);
                i += 1;
                let closes = l.trim_start().starts_with(marker)
                    && l.trim()
                        .chars()
                        .all(|c| c == marker.chars().next().unwrap_or('`'));
                if closes {
                    break;
                }
            }
            continue;
        }
        if line.trim().is_empty() {
            if !out.last().is_none_or(String::is_empty) {
                out.push(String::new());
                kinds.push(MdKind::Other);
            }
            i += 1;
            continue;
        }
        let prev = kinds.last().copied();
        let prev_blank = out.last().is_none_or(String::is_empty);
        // Título setext (linha seguida de === ou ---) vira ATX.
        if (prev_blank || prev == Some(MdKind::Heading))
            && let Some(next) = lines.get(i + 1)
            && let Some(u) = setext_re.captures(next).and_then(|c| c.get(1))
            && !list_re.is_match(line)
            && !line.trim_start().starts_with(['>', '|', '#'])
        {
            let level = if u.as_str().starts_with('=') {
                "#"
            } else {
                "##"
            };
            emit(
                &mut out,
                &mut kinds,
                MdKind::Heading,
                format!("{level} {}", line.trim()),
            );
            counters.clear();
            i += 2;
            continue;
        }
        if let Some(c) = atx_re.captures(line) {
            let hashes = c.get(1).map_or("#", |m| m.as_str());
            let text = c.get(3).map_or("", |m| m.as_str().trim());
            let heading = if text.is_empty() {
                hashes.to_string()
            } else {
                format!("{hashes} {text}")
            };
            emit(&mut out, &mut kinds, MdKind::Heading, heading);
            counters.clear();
            i += 1;
            continue;
        }
        if fix && let Some(c) = tight_re.captures(line) {
            let hashes = c.get(1).map_or("#", |m| m.as_str());
            let text = c.get(2).map_or("", |m| m.as_str());
            emit(
                &mut out,
                &mut kinds,
                MdKind::Heading,
                format!("{hashes} {text}"),
            );
            counters.clear();
            i += 1;
            continue;
        }
        if rule_re.is_match(line) {
            emit(&mut out, &mut kinds, MdKind::Rule, "---".into());
            counters.clear();
            i += 1;
            continue;
        }
        // Tabela: linha com `|` seguida da linha de alinhamento.
        if line.trim_start().starts_with('|')
            && lines.get(i + 1).is_some_and(|n| sep_re.is_match(n))
        {
            let mut rows: Vec<&str> = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('|') {
                rows.push(lines[i]);
                i += 1;
            }
            let table = if align {
                align_md_table(&rows)
            } else {
                rows.iter().map(|r| r.trim_end().to_string()).collect()
            };
            for (n, row) in table.into_iter().enumerate() {
                if n == 0 {
                    emit(&mut out, &mut kinds, MdKind::Table, row);
                } else {
                    out.push(row);
                    kinds.push(MdKind::Table);
                }
            }
            counters.clear();
            continue;
        }
        if let Some(c) = list_re.captures(line) {
            let indent = c.get(1).map_or(0, |m| m.as_str().len());
            let marker = c.get(2).map_or("-", |m| m.as_str());
            let rest = c.get(3).map_or("", |m| m.as_str().trim());
            counters.retain(|(ind, _)| *ind <= indent);
            let new_marker = if marker.ends_with(['.', ')']) {
                let delim = &marker[marker.len() - 1..];
                let number: u64 = marker[..marker.len() - 1].parse().unwrap_or(1);
                let n = match counters.last_mut() {
                    Some((ind, next)) if *ind == indent => {
                        let n = *next;
                        *next += 1;
                        n
                    }
                    _ => {
                        counters.push((indent, number + 1));
                        number
                    }
                };
                format!("{}{delim}", if ones { 1 } else { n })
            } else {
                counters.retain(|(ind, _)| *ind < indent);
                bullet.to_string()
            };
            let body = if rest.is_empty() {
                new_marker
            } else {
                format!("{new_marker} {rest}")
            };
            let text = keep_hard_break(&format!("{}{body}", " ".repeat(indent)), line, next_blank);
            emit(&mut out, &mut kinds, MdKind::List, text);
            i += 1;
            continue;
        }
        // Continuação colada a um item de lista pertence ao item.
        let kind = if prev == Some(MdKind::List) && !prev_blank {
            MdKind::List
        } else if line.trim_start().starts_with('>') {
            MdKind::Quote
        } else {
            counters.clear();
            MdKind::Para
        };
        let text = keep_hard_break(line.trim_end(), line, next_blank);
        emit(&mut out, &mut kinds, kind, text);
        i += 1;
    }
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    done(join_owned(&out, eol, trailing))
}

/// Quebra forçada (dois espaços ou mais no fim, com texto na linha seguinte) vira exatamente
/// dois espaços; o resto do espaço no fim sai.
fn keep_hard_break(text: &str, original: &str, next_blank: bool) -> String {
    let text = text.trim_end();
    let spaces = original.len() - original.trim_end_matches(' ').len();
    if spaces >= 2 && !next_blank && !text.is_empty() {
        format!("{text}  ")
    } else {
        text.to_string()
    }
}

/// Divide uma linha de tabela nas células, respeitando `\|` e código entre crases.
fn md_cells(row: &str) -> Vec<String> {
    let row = row.trim();
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = if row.ends_with('|') && !row.ends_with("\\|") {
        &row[..row.len() - 1]
    } else {
        row
    };
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut code = false;
    let mut escaped = false;
    for c in row.chars() {
        match c {
            '|' if !code && !escaped => cells.push(std::mem::take(&mut cur).trim().to_string()),
            _ => {
                if c == '`' && !escaped {
                    code = !code;
                }
                cur.push(c);
            }
        }
        escaped = c == '\\' && !escaped;
    }
    cells.push(cur.trim().to_string());
    cells
}

fn align_md_table(rows: &[&str]) -> Vec<String> {
    let cells: Vec<Vec<String>> = rows.iter().map(|r| md_cells(r)).collect();
    let cols = cells.iter().map(Vec::len).max().unwrap_or(0);
    // Alinhamento pela linha de separação (a segunda).
    let aligns: Vec<(bool, bool)> = (0..cols)
        .map(|c| {
            let sep = cells
                .get(1)
                .and_then(|r| r.get(c))
                .map_or("", String::as_str);
            (sep.starts_with(':'), sep.ends_with(':'))
        })
        .collect();
    let widths: Vec<usize> = (0..cols)
        .map(|c| {
            cells
                .iter()
                .enumerate()
                .filter(|(n, _)| *n != 1)
                .filter_map(|(_, r)| r.get(c))
                .map(|s| graphemes(s))
                .max()
                .unwrap_or(0)
                .max(3)
        })
        .collect();
    cells
        .iter()
        .enumerate()
        .map(|(n, row)| {
            let parts: Vec<String> = (0..cols)
                .map(|c| {
                    let w = widths[c];
                    let (left, right) = aligns[c];
                    if n == 1 {
                        let inner = w.saturating_sub(usize::from(left) + usize::from(right));
                        return format!(
                            "{}{}{}",
                            if left { ":" } else { "" },
                            "-".repeat(inner),
                            if right { ":" } else { "" }
                        );
                    }
                    let cell = row.get(c).map_or("", String::as_str);
                    let pad = w.saturating_sub(graphemes(cell));
                    if right && !left {
                        format!("{}{cell}", " ".repeat(pad))
                    } else if right && left {
                        let l = pad / 2;
                        format!("{}{cell}{}", " ".repeat(l), " ".repeat(pad - l))
                    } else {
                        format!("{cell}{}", " ".repeat(pad))
                    }
                })
                .collect();
            format!("| {} |", parts.join(" | "))
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Palavras e frases repetidas

static REPEATED: ToolSpec = ToolSpec {
    id: "text.repeated",
    category: Category::Text,
    also_in: &[],
    name: "Palavras e frases repetidas",
    icon: "×2",
    description: "Acha palavras usadas demais, palavras dobradas (“no no”) e frases que se repetem.",
    keywords: &[
        "repetidas",
        "repetição",
        "duplicadas",
        "dobradas",
        "frases",
        "revisão",
        "estilo",
    ],
    shape: ToolShape::Transform,
    options: &[
        toggle(
            "ignore_common",
            "Ignorar palavras comuns (o, de, que…)",
            true,
        ),
        OptionSpec {
            key: "min_length",
            label: "Tamanho mínimo da palavra",
            group: None,
            kind: OptionKind::Number {
                min: 1,
                max: 20,
                default: 3,
            },
        },
        OptionSpec {
            key: "min_words",
            label: "Palavras por frase (mínimo)",
            group: None,
            kind: OptionKind::Number {
                min: 2,
                max: 8,
                default: 2,
            },
        },
        toggle("across_comma", "Dobradas também com vírgula no meio", false),
    ],
    variants: &[],
    run: repeated,
};

static WORD_RE: Fixed = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]+(?:['’-][\p{L}\p{N}]+)*"));

/// Quantos itens cada lista mostra.
const REPEATED_MAX: usize = 20;
/// Frase mais longa procurada.
const PHRASE_MAX: usize = 8;

fn repeated(_: &ToolCtx<'_>, input: &str, v: &OptionValues) -> Run {
    let ignore = flag(&REPEATED, v, "ignore_common");
    let min_len = usize::try_from(REPEATED.number(v, "min_length")).unwrap_or(3);
    let min_words = usize::try_from(REPEATED.number(v, "min_words")).unwrap_or(2);
    let across_comma = flag(&REPEATED, v, "across_comma");
    let spans: Vec<(usize, usize)> = fixed(&WORD_RE)?
        .find_iter(input)
        .map(|m| (m.start(), m.end()))
        .collect();
    let words: Vec<String> = spans
        .iter()
        .map(|&(s, e)| input[s..e].to_lowercase())
        .collect();
    let common = |w: &str| STOPWORDS.contains(&w);

    // Palavras mais usadas.
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for (i, w) in words.iter().enumerate() {
        if graphemes(w) < min_len || (ignore && common(w)) {
            continue;
        }
        counts.entry(w).or_insert((0, i)).0 += 1;
    }
    let mut top: Vec<(&str, usize, usize)> = counts
        .into_iter()
        .filter(|(_, (n, _))| *n >= 2)
        .map(|(w, (n, first))| (w, n, first))
        .collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)));
    let top_words = list_or_dash(
        top.iter()
            .take(REPEATED_MAX)
            .map(|(w, n, _)| format!("{w} ({n})")),
    );

    // Dobradas: a mesma palavra duas vezes seguidas (só espaço entre elas).
    // HashSet e parada em REPEATED_MAX: com `Vec::contains` era O(n²) num texto grande.
    let mut doubled: Vec<String> = Vec::new();
    let mut doubled_seen: HashSet<&str> = HashSet::new();
    for i in 1..words.len() {
        if doubled.len() >= REPEATED_MAX {
            break;
        }
        let gap = &input[spans[i - 1].1..spans[i].0];
        let glued = gap.trim().is_empty() || (across_comma && gap.trim() == ",");
        if glued && words[i] == words[i - 1] && doubled_seen.insert(words[i].as_str()) {
            doubled.push(format!("{0} {0}", words[i]));
        }
    }
    let doubled = list_or_dash(doubled.into_iter());

    // Frases: sequências de palavras dentro da mesma frase.
    let mut ids: HashMap<&str, u32> = HashMap::new();
    let mut vocab: Vec<&str> = Vec::new();
    let mut tokens: Vec<u32> = Vec::with_capacity(words.len());
    let mut sentence: Vec<usize> = Vec::with_capacity(words.len());
    let mut current = 0usize;
    for (i, w) in words.iter().enumerate() {
        if i > 0 {
            let gap = &input[spans[i - 1].1..spans[i].0];
            if gap.contains(['.', '!', '?', '…', ';', '\n']) {
                current += 1;
            }
        }
        let next = ids.len() as u32;
        let id = *ids.entry(w.as_str()).or_insert_with(|| {
            vocab.push(w.as_str());
            next
        });
        tokens.push(id);
        sentence.push(current);
    }
    let mut by_len: Vec<HashMap<&[u32], (usize, usize)>> = Vec::new();
    for n in min_words..=PHRASE_MAX {
        let mut grams: HashMap<&[u32], (usize, usize)> = HashMap::new();
        for start in 0..tokens.len().saturating_sub(n - 1) {
            if sentence[start] != sentence[start + n - 1] {
                continue;
            }
            grams
                .entry(&tokens[start..start + n])
                .or_insert((0, start))
                .0 += 1;
        }
        grams.retain(|_, (count, _)| *count >= 2);
        if grams.is_empty() {
            break;
        }
        by_len.push(grams);
    }
    // Uma frase contida numa maior com a mesma contagem some (fica só a maior). Para cada
    // tamanho, um conjunto com (prefixo, contagem) e (sufixo, contagem) das frases um termo
    // maiores responde em O(1); comparar com todas as maiores era quadrático.
    let covers: Vec<HashSet<(&[u32], usize)>> = by_len
        .iter()
        .map(|grams| {
            grams
                .iter()
                .flat_map(|(&l, &(c, _))| [(&l[..l.len() - 1], c), (&l[1..], c)])
                .collect()
        })
        .collect();
    let mut phrases: Vec<(&[u32], usize, usize)> = Vec::new();
    for (k, grams) in by_len.iter().enumerate() {
        for (&gram, &(count, first)) in grams {
            let dominated = covers
                .get(k + 1)
                .is_some_and(|longer| longer.contains(&(gram, count)));
            let all_common = gram
                .iter()
                .all(|&id| vocab.get(id as usize).is_some_and(|w| common(w)));
            if !dominated && !(ignore && all_common) {
                phrases.push((gram, count, first));
            }
        }
    }
    phrases.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then(b.0.len().cmp(&a.0.len()))
            .then(a.2.cmp(&b.2))
    });
    let phrases = list_or_dash(
        phrases
            .iter()
            .take(REPEATED_MAX)
            .map(|(gram, count, first)| {
                let text = words[*first..*first + gram.len()].join(" ");
                format!("{text} ({count})")
            }),
    );
    Ok(ToolOutput::Info(vec![
        InfoRow {
            label: "Palavras repetidas".into(),
            value: top_words,
        },
        InfoRow {
            label: "Palavras dobradas".into(),
            value: doubled,
        },
        InfoRow {
            label: "Frases repetidas".into(),
            value: phrases,
        },
    ]))
}

fn list_or_dash(items: impl Iterator<Item = String>) -> String {
    let list: Vec<String> = items.collect();
    if list.is_empty() {
        "—".into()
    } else {
        list.join(", ")
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::studio::{Chain, DiffKind, OptionValue, ToolCtx, ToolError, ToolOutput, run_tool};

    /// Bytes "aleatórios" fixos, para o Embaralhar ser reprodutível.
    fn fake_random(buf: &mut [u8]) -> Result<(), ToolError> {
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(37).wrapping_add(11);
        }
        Ok(())
    }

    fn ctx<'a>(original: &'a str, second: Option<&'a str>) -> ToolCtx<'a> {
        ToolCtx {
            original,
            second,
            now_unix: || 0,
            utc_offset: |_| 0,
            random: fake_random,
        }
    }

    fn spec(id: &str) -> &'static ToolSpec {
        TOOLS
            .iter()
            .copied()
            .find(|t| t.id == id)
            .unwrap_or_else(|| panic!("ferramenta {id} não registrada"))
    }

    fn values(id: &str, variant: Option<&str>, set: &[(&str, OptionValue)]) -> OptionValues {
        let spec = spec(id);
        let mut v = match variant {
            Some(var) => spec.values_for_variant(var).expect("variante existe"),
            None => spec.default_values(),
        };
        for (k, value) in set {
            assert!(
                spec.options.iter().any(|o| o.key == *k),
                "{id} não tem a opção {k}"
            );
            v.insert((*k).into(), value.clone());
        }
        v
    }

    fn run(
        id: &str,
        variant: Option<&str>,
        input: &str,
        set: &[(&str, OptionValue)],
    ) -> Result<ToolOutput, ToolError> {
        run_tool(
            spec(id),
            &ctx(input, None),
            input,
            &values(id, variant, set),
        )
    }

    fn text(id: &str, variant: Option<&str>, input: &str, set: &[(&str, OptionValue)]) -> String {
        match run(id, variant, input, set) {
            Ok(ToolOutput::Text(t)) => t,
            other => panic!("{id}: esperava texto, veio {other:?}"),
        }
    }

    fn on(b: bool) -> OptionValue {
        OptionValue::Bool(b)
    }

    fn s(t: &str) -> OptionValue {
        OptionValue::Text(t.into())
    }

    fn n(x: i64) -> OptionValue {
        OptionValue::Number(x)
    }

    fn info(id: &str, input: &str, set: &[(&str, OptionValue)]) -> Vec<(String, String)> {
        match run(id, None, input, set) {
            Ok(ToolOutput::Info(rows)) => rows.into_iter().map(|r| (r.label, r.value)).collect(),
            other => panic!("{id}: esperava relatório, veio {other:?}"),
        }
    }

    fn row(rows: &[(String, String)], label: &str) -> String {
        rows.iter()
            .find(|(l, _)| l == label)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| panic!("sem a linha {label}"))
    }

    fn diff(
        input: &str,
        original: &str,
        second: Option<&str>,
        set: &[(&str, OptionValue)],
    ) -> Vec<(DiffKind, String)> {
        let out = run_tool(
            spec("text.compare"),
            &ctx(original, second),
            input,
            &values("text.compare", None, set),
        );
        match out {
            Ok(ToolOutput::Diff(lines)) => lines.into_iter().map(|l| (l.kind, l.text)).collect(),
            other => panic!("esperava diff, veio {other:?}"),
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Registro

    #[test]
    fn registers_the_text_tools_with_the_plan_variants() {
        let expected: &[(&str, &[&str])] = &[
            ("text.clean", &[]),
            (
                "text.case",
                &[
                    "upper", "lower", "title", "sentence", "camel", "pascal", "snake", "kebab",
                    "constant", "dot", "path",
                ],
            ),
            (
                "text.sort",
                &["az", "za", "natural", "length", "reverse", "shuffle"],
            ),
            ("text.replace", &[]),
            (
                "text.extract",
                &[
                    "urls", "emails", "numbers", "phones", "hashtags", "mentions",
                ],
            ),
            ("text.stats", &[]),
            ("text.compare", &[]),
            ("text.unaccent", &[]),
            ("text.affix", &[]),
            ("text.join_split", &["join", "split", "wrap"]),
            ("text.number_lines", &[]),
            ("text.slug", &[]),
            ("text.lorem", &["paragraphs", "sentences", "words"]),
            ("text.redact", &[]),
            ("text.invisible", &["show", "remove"]),
            ("text.strip_html", &[]),
            ("text.markdown_html", &["to_html", "to_markdown"]),
            ("text.markdown_toc", &[]),
            (
                "text.fancy",
                &[
                    "bold",
                    "italic",
                    "script",
                    "strike",
                    "upside",
                    "smallcaps",
                    "bubble",
                    "plain",
                ],
            ),
            ("text.markdown_format", &[]),
            ("text.repeated", &[]),
        ];
        let ids: Vec<&str> = TOOLS.iter().map(|t| t.id).collect();
        let want: Vec<&str> = expected.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, want);
        for (id, variants) in expected {
            let t = spec(id);
            let got: Vec<&str> = t.variants.iter().map(|v| v.id).collect();
            assert_eq!(&got, variants, "variantes de {id}");
            assert_eq!(t.category, Category::Text);
            assert!(t.icon.chars().count() <= 3 && !t.icon.is_empty(), "{id}");
            assert!(t.variants.iter().all(|v| v.icon.chars().count() <= 3));
            // Toda variante aplica e muda alguma opção que existe.
            for v in t.variants {
                assert!(
                    v.preset
                        .iter()
                        .all(|(k, _)| t.options.iter().any(|o| o.key == *k)),
                    "{id}/{}",
                    v.id
                );
            }
            // E aparece no registro geral.
            assert!(crate::studio::tool(id).is_some(), "{id} fora do GROUPS");
        }
        assert!(spec("text.case").also_in.contains(&Category::Dev));
        assert_eq!(spec("text.compare").shape, ToolShape::Compare);
    }

    #[test]
    fn fixed_regexes_compile() {
        for re in [
            &URL_RE,
            &EMAIL_RE,
            &HASHTAG_RE,
            &MENTION_RE,
            &PHONE_RE,
            &NUMBER_PT_RE,
            &NUMBER_EN_RE,
            &LINE_NUMBER_RE,
        ] {
            assert!(fixed(re).is_ok());
        }
    }

    #[test]
    fn whitespace_only_input_is_not_an_error() {
        for input in ["   \n\t \n", "", "  ", "\r\n\r\n"] {
            for t in TOOLS {
                let mut runs: Vec<OptionValues> = vec![t.default_values()];
                runs.extend(t.variants.iter().filter_map(|v| t.values_for_variant(v.id)));
                for v in runs {
                    let out = run_tool(t, &ctx(input, Some("x")), input, &v);
                    assert!(out.is_ok(), "{} em {input:?}: {out:?}", t.id);
                }
            }
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Review Focus 1: CRLF passando por Limpar → Ordenar → Caixa

    #[test]
    fn clean_sort_case_keeps_crlf() {
        let input = "  b\r\na\r\n\r\nb\r\n";
        let cleaned = text("text.clean", None, input, &[("dedupe", on(true))]);
        assert_eq!(cleaned, "b\r\na\r\n");
        let sorted = text("text.sort", Some("az"), &cleaned, &[]);
        assert_eq!(sorted, "a\r\nb\r\n");
        assert_eq!(text("text.case", Some("upper"), &sorted, &[]), "A\r\nB\r\n");

        // A mesma cadeia pelo motor.
        let mut chain = Chain::new(input.into());
        chain.push_tool(
            "text.clean",
            values("text.clean", None, &[("dedupe", on(true))]),
        );
        chain.push_tool("text.sort", values("text.sort", Some("az"), &[]));
        chain.push_tool("text.case", values("text.case", Some("upper"), &[]));
        assert_eq!(chain.result(), "A\r\nB\r\n");
        assert_eq!(chain.original(), input);
    }

    // ---------------------------------------------------------------------------------------------
    // Limpar

    #[test]
    fn clean_defaults_trim_and_drop_empty_lines_only() {
        let input = "  banana  \nAção\n\nbola\nbanana\n10 itens";
        assert_eq!(
            text("text.clean", None, input, &[]),
            "banana\nAção\nbola\nbanana\n10 itens"
        );
        assert_eq!(
            text("text.clean", None, input, &[("dedupe", on(true))]),
            "banana\nAção\nbola\n10 itens"
        );
        // Só espaços: nada sobra, sem erro.
        assert_eq!(text("text.clean", None, "   \n\t\n", &[]), "");
        // Regressão: sem "remover vazias", as linhas em branco não são deduplicadas.
        assert_eq!(
            text(
                "text.clean",
                None,
                "a\n\nb\n\nc\na",
                &[("dedupe", on(true)), ("remove_empty", on(false))]
            ),
            "a\n\nb\n\nc"
        );
    }

    #[test]
    fn clean_options() {
        assert_eq!(
            text(
                "text.clean",
                None,
                "a \u{a0}\t b  c",
                &[("collapse", on(true))]
            ),
            "a b c"
        );
        assert_eq!(
            text(
                "text.clean",
                None,
                "1. alfa\n2) beta\n10 itens",
                &[("strip_numbers", on(true))]
            ),
            "alfa\nbeta\n10 itens"
        );
        assert_eq!(
            text(
                "text.clean",
                None,
                "“oi” ‘a’ «b»",
                &[("straight_quotes", on(true))]
            ),
            "\"oi\" 'a' \"b\""
        );
        assert_eq!(
            text(
                "text.clean",
                None,
                "veja https://ex.com/a e mande para ana@example.com hoje",
                &[
                    ("remove_urls", on(true)),
                    ("remove_emails", on(true)),
                    ("collapse", on(true))
                ]
            ),
            "veja e mande para hoje"
        );
        let dup = "Ação\nação\nACAO\nbola";
        assert_eq!(
            text(
                "text.clean",
                None,
                dup,
                &[("dedupe", on(true)), ("dedupe_case", on(true))]
            ),
            "Ação\nACAO\nbola"
        );
        assert_eq!(
            text(
                "text.clean",
                None,
                dup,
                &[
                    ("dedupe", on(true)),
                    ("dedupe_case", on(true)),
                    ("dedupe_accents", on(true))
                ]
            ),
            "Ação\nbola"
        );
        // Linhas vazias mantidas quando a opção está desligada; a quebra final continua.
        assert_eq!(
            text(
                "text.clean",
                None,
                " a \n\n b \n",
                &[("remove_empty", on(false))]
            ),
            "a\n\nb\n"
        );
    }

    // ---------------------------------------------------------------------------------------------
    // Caixa

    #[test]
    fn case_variants() {
        let input = "olá mundo-cruel_XMLHttpRequest v2";
        let case = |variant: &str| text("text.case", Some(variant), input, &[]);
        assert_eq!(case("camel"), "olaMundoCruelXmlHttpRequestV2");
        assert_eq!(case("pascal"), "OlaMundoCruelXmlHttpRequestV2");
        assert_eq!(case("snake"), "ola_mundo_cruel_xml_http_request_v2");
        assert_eq!(case("kebab"), "ola-mundo-cruel-xml-http-request-v2");
        assert_eq!(case("constant"), "OLA_MUNDO_CRUEL_XML_HTTP_REQUEST_V2");
        assert_eq!(case("dot"), "ola.mundo.cruel.xml.http.request.v2");
        assert_eq!(case("path"), "ola/mundo/cruel/xml/http/request/v2");
        assert_eq!(case("upper"), "OLÁ MUNDO-CRUEL_XMLHTTPREQUEST V2");
        assert_eq!(case("lower"), "olá mundo-cruel_xmlhttprequest v2");
        // Acentos mantidos quando a pessoa desliga a opção.
        assert_eq!(
            text(
                "text.case",
                Some("snake"),
                input,
                &[("strip_accents", on(false))]
            ),
            "olá_mundo_cruel_xml_http_request_v2"
        );
        // Por linha.
        assert_eq!(
            text(
                "text.case",
                Some("camel"),
                "primeira linha\r\nsegunda Linha\r\n",
                &[]
            ),
            "primeiraLinha\r\nsegundaLinha\r\n"
        );
    }

    #[test]
    fn case_title_and_sentence() {
        assert_eq!(
            text("text.case", Some("title"), "a casa de papel e o mar", &[]),
            "A Casa de Papel e o Mar"
        );
        assert_eq!(
            text(
                "text.case",
                Some("title"),
                "a casa de papel",
                &[("pt_title", on(false))]
            ),
            "A Casa De Papel"
        );
        assert_eq!(
            text(
                "text.case",
                Some("sentence"),
                "OLÁ MUNDO. TUDO BEM? (SIM)\nsegunda linha!",
                &[]
            ),
            "Olá mundo. Tudo bem? (Sim)\nSegunda linha!"
        );
    }

    // ---------------------------------------------------------------------------------------------
    // Ordenar

    #[test]
    fn sort_is_pt_br() {
        assert_eq!(
            text("text.sort", Some("az"), "bola\nAção\nabacate", &[]),
            "abacate\nAção\nbola"
        );
    }

    #[test]
    fn sort_variants() {
        let input = "item 10\nÁgua\nbola\nação\nItem 2\nzebra\n";
        let sort = |variant: &str| text("text.sort", Some(variant), input, &[]);
        assert_eq!(sort("az"), "ação\nÁgua\nbola\nitem 10\nItem 2\nzebra\n");
        assert_eq!(sort("za"), "zebra\nItem 2\nitem 10\nbola\nÁgua\nação\n");
        assert_eq!(
            sort("natural"),
            "ação\nÁgua\nbola\nItem 2\nitem 10\nzebra\n"
        );
        assert_eq!(
            sort("reverse"),
            "zebra\nItem 2\nação\nbola\nÁgua\nitem 10\n"
        );
        assert_eq!(
            text("text.sort", Some("length"), "ccc\nb\naa\na\n", &[]),
            "a\nb\naa\nccc\n"
        );
        // Embaralhar: mesma multiconjunto de linhas, ordem decidida pelo acaso injetado.
        let shuffled = sort("shuffle");
        let mut a: Vec<&str> = shuffled.lines().collect();
        let mut b: Vec<&str> = input.lines().collect();
        assert_ne!(a, b);
        a.sort_unstable();
        b.sort_unstable();
        assert_eq!(a, b);
        assert!(shuffled.ends_with('\n'));
        // Tirar repetidas ao ordenar.
        assert_eq!(
            text("text.sort", Some("az"), "b\na\nb", &[("dedupe", on(true))]),
            "a\nb"
        );
    }

    #[test]
    fn shuffle_reports_missing_randomness() {
        fn no_random(_: &mut [u8]) -> Result<(), ToolError> {
            Err(ToolError::Random)
        }
        let mut c = ctx("a\nb", None);
        c.random = no_random;
        let out = run_tool(
            spec("text.sort"),
            &c,
            "a\nb",
            &values("text.sort", Some("shuffle"), &[]),
        );
        assert_eq!(out, Err(ToolError::Random));
    }

    // ---------------------------------------------------------------------------------------------
    // Localizar e substituir

    #[test]
    fn replace_literal_whole_word_and_case() {
        let input = "banana Ana A casa";
        let base = [("find", s("a")), ("replace", s("X"))];
        assert_eq!(
            text("text.replace", None, input, &base),
            "bXnXnX XnX X cXsX"
        );
        let mut whole = base.to_vec();
        whole.push(("whole_word", on(true)));
        assert_eq!(
            text("text.replace", None, input, &whole),
            "banana Ana X casa"
        );
        let mut cased = base.to_vec();
        cased.push(("match_case", on(true)));
        assert_eq!(
            text("text.replace", None, input, &cased),
            "bXnXnX AnX A cXsX"
        );
        // Palavra inteira ciente de Unicode.
        assert_eq!(
            text(
                "text.replace",
                None,
                "ação acao ações",
                &[
                    ("find", s("ação")),
                    ("replace", s("feito")),
                    ("whole_word", on(true))
                ]
            ),
            "feito acao ações"
        );
        // Caracteres especiais no modo literal não viram regex; `\n` vira quebra.
        assert_eq!(
            text(
                "text.replace",
                None,
                "a.b.c",
                &[("find", s(".")), ("replace", s("\\n"))]
            ),
            "a\nb\nc"
        );
        // Campo vazio: nada muda.
        assert_eq!(text("text.replace", None, input, &[]), input);
    }

    #[test]
    fn replace_regex_groups() {
        assert_eq!(
            text(
                "text.replace",
                None,
                "ana@ex e bob@corp",
                &[
                    ("find", s(r"(\w+)@(\w+)")),
                    ("replace", s("$2 at $1")),
                    ("regex", on(true))
                ]
            ),
            "ex at ana e corp at bob"
        );
    }

    #[test]
    fn replace_regex_reports_bad_pattern() {
        let out = run(
            "text.replace",
            None,
            "segredo do texto",
            &[
                ("find", s("segredo(")),
                ("replace", s("x")),
                ("regex", on(true)),
            ],
        );
        let Err(ToolError::Invalid { message }) = out else {
            panic!("esperava erro, veio {out:?}");
        };
        assert!(message.contains("coluna 8"), "{message}");
        assert!(!message.contains("segredo"), "{message}");
    }

    #[test]
    fn replace_caps_runaway_output() {
        let input = "a".repeat(1024);
        let big = "b".repeat(20 * 1024);
        let out = run(
            "text.replace",
            None,
            &input,
            &[("find", s("a")), ("replace", s(&big))],
        );
        assert_eq!(out, Err(ToolError::TooLarge));
    }

    // ---------------------------------------------------------------------------------------------
    // Extrair

    const SAMPLE: &str = "Veja https://ex.com/a?b=1, www.site.com.br e (http://x.y/z). Mail: \
                          ana.b@example.com; tel (11) 99999-0000 e +55 11 4000-0000. #rust #ação \
                          @ana #rust";

    #[test]
    fn extract_variants() {
        let ex = |variant: &str| text("text.extract", Some(variant), SAMPLE, &[]);
        assert_eq!(
            ex("urls"),
            "https://ex.com/a?b=1\nwww.site.com.br\nhttp://x.y/z"
        );
        assert_eq!(ex("emails"), "ana.b@example.com");
        assert_eq!(ex("hashtags"), "#rust\n#ação");
        assert_eq!(ex("mentions"), "@ana");
        assert_eq!(ex("phones"), "(11) 99999-0000\n+55 11 4000-0000");
        // Repetidas ficam quando a pessoa desliga "sem repetidas".
        assert_eq!(
            text(
                "text.extract",
                Some("hashtags"),
                SAMPLE,
                &[("unique", on(false))]
            ),
            "#rust\n#ação\n#rust"
        );
    }

    #[test]
    fn extract_numbers_pt_and_en() {
        let input = "3,5 -2 1.000,50 42 99999-0000 v2";
        assert_eq!(
            text("text.extract", Some("numbers"), input, &[]),
            "3,5\n-2\n1.000,50\n42\n99999\n0000\n2"
        );
        assert_eq!(
            text(
                "text.extract",
                Some("numbers"),
                input,
                &[("number_format", s("en"))]
            ),
            "3\n5\n-2\n1.000\n50\n42\n99999\n0000\n2"
        );
        assert_eq!(
            text(
                "text.extract",
                Some("numbers"),
                "10\n2\n10\n1",
                &[("sort", on(true))]
            ),
            "1\n2\n10"
        );
    }

    #[test]
    fn extract_nothing_found_is_a_report() {
        let rows = match run("text.extract", Some("emails"), "nada aqui", &[]) {
            Ok(ToolOutput::Info(rows)) => rows,
            other => panic!("esperava relatório, veio {other:?}"),
        };
        assert!(rows[0].value.contains("Nenhum e-mail"));
    }

    // ---------------------------------------------------------------------------------------------
    // Contar e analisar

    #[test]
    fn stats_counts_pt_br() {
        let input =
            "Olá, mundo! Isto é um teste. Dr. Silva chegou às 9h.\n\nSegundo parágrafo aqui...\n";
        let rows = info("text.stats", input, &[]);
        assert_eq!(row(&rows, "Palavras"), "14");
        assert_eq!(row(&rows, "Frases"), "4");
        assert_eq!(row(&rows, "Parágrafos"), "2");
        assert_eq!(row(&rows, "Linhas"), "3");
        assert_eq!(row(&rows, "Caracteres"), "80");
        assert_eq!(row(&rows, "Bytes (UTF-8)"), "84");
        assert_eq!(row(&rows, "Palavra mais longa"), "parágrafo");
        // "é", "um" e "às" são palavras vazias.
        assert!(!row(&rows, "Mais frequentes").contains("um ("));
        assert_eq!(row(&rows, "Tempo de leitura"), "4 s");
        // Velocidade editável.
        let slow = info("text.stats", input, &[("wpm", n(50))]);
        assert_eq!(row(&slow, "Tempo de leitura"), "17 s");
    }

    #[test]
    fn stats_counts_graphemes_and_big_numbers() {
        let rows = info("text.stats", "👍🏽 a", &[]);
        assert_eq!(row(&rows, "Caracteres"), "3");
        assert_eq!(row(&rows, "Sem espaços"), "2");
        let many = "palavra ".repeat(1500);
        let rows = info("text.stats", &many, &[]);
        assert_eq!(row(&rows, "Palavras"), "1.500");
        assert_eq!(row(&rows, "Tempo de leitura"), "6 min 19 s");
        let empty = info("text.stats", "", &[]);
        assert_eq!(row(&empty, "Linhas"), "0");
        assert_eq!(row(&empty, "Frases"), "0");
    }

    // ---------------------------------------------------------------------------------------------
    // Comparar

    #[test]
    fn compare_defaults_to_input_against_result() {
        use DiffKind::*;
        let d = diff("a\nB\nc\nd", "a\nb\nc", None, &[]);
        assert_eq!(
            d,
            vec![
                (Same, "a".into()),
                (Removed, "b".into()),
                (Added, "B".into()),
                (Same, "c".into()),
                (Added, "d".into()),
            ]
        );
        let d = diff("a\nB\nc\nd", "a\nb\nc", None, &[("ignore_case", on(true))]);
        assert_eq!(
            d.iter().filter(|(k, _)| *k != Same).count(),
            1,
            "só o d é novo: {d:?}"
        );
        // CRLF × LF e a quebra final não contam por padrão.
        let d = diff("a\nb", "a\r\nb\r\n", None, &[]);
        assert!(d.iter().all(|(k, _)| *k == Same), "{d:?}");
        let d = diff("a\nb", "a\r\nb\r\n", None, &[("ignore_eol", on(false))]);
        assert!(d.iter().any(|(k, _)| *k != Same), "{d:?}");
        // Espaços ignorados.
        let d = diff("a  b\n", "a b", None, &[("ignore_whitespace", on(true))]);
        assert!(d.iter().all(|(k, _)| *k == Same), "{d:?}");
    }

    #[test]
    fn compare_uses_second_when_given() {
        use DiffKind::*;
        let d = diff("um\ndois", "outro original", Some("um\n2"), &[]);
        assert_eq!(
            d,
            vec![
                (Same, "um".into()),
                (Removed, "dois".into()),
                (Added, "2".into()),
            ]
        );
    }

    #[test]
    fn compare_without_anything_to_compare_asks_for_second() {
        let out = run_tool(
            spec("text.compare"),
            &ctx("igual", None),
            "igual",
            &values("text.compare", None, &[]),
        );
        assert_eq!(out, Err(ToolError::MissingSecond));
    }

    // ---------------------------------------------------------------------------------------------
    // Remover acentos

    #[test]
    fn unaccent_variants() {
        assert_eq!(
            text("text.unaccent", None, "Ação, pão e café à noite", &[]),
            "Acao, pao e cafe a noite"
        );
        assert_eq!(
            text(
                "text.unaccent",
                None,
                "Straße, Ærø, naïve, 😀, 中文, が, 1️⃣",
                &[]
            ),
            "Strasse, AEro, naive, 😀, 中文, が, 1️⃣"
        );
        assert_eq!(
            text("text.unaccent", None, "Ação", &[("keep_cedilla", on(true))]),
            "Açao"
        );
        assert_eq!(
            text(
                "text.unaccent",
                None,
                "Straße “x”",
                &[("ligatures", on(false))]
            ),
            "Straße “x”"
        );
        assert_eq!(
            text(
                "text.unaccent",
                None,
                "ÁGUA\r\n",
                &[("lowercase", on(true))]
            ),
            "agua\r\n"
        );
        // Texto já decomposto (NFD) também perde as marcas.
        assert_eq!(text("text.unaccent", None, "a\u{301}gua", &[]), "agua");
    }

    // ---------------------------------------------------------------------------------------------
    // Prefixo e sufixo

    #[test]
    fn affix_adds_and_removes() {
        assert_eq!(
            text(
                "text.affix",
                None,
                "comprar pão\n\nligar",
                &[("prefix", s("- [ ] "))]
            ),
            "- [ ] comprar pão\n\n- [ ] ligar"
        );
        assert_eq!(
            text(
                "text.affix",
                None,
                "a\r\nb\r\n",
                &[("prefix", s("'")), ("suffix", s("',"))]
            ),
            "'a',\r\n'b',\r\n"
        );
        assert_eq!(
            text(
                "text.affix",
                None,
                "a\n\nb",
                &[("prefix", s("{n}.\\t")), ("skip_empty", on(false))]
            ),
            "1.\ta\n2.\t\n3.\tb"
        );
        assert_eq!(
            text(
                "text.affix",
                None,
                "- [ ] a\nb\n- [ ] c",
                &[("prefix", s("- [ ] ")), ("remove", on(true))]
            ),
            "a\nb\nc"
        );
        assert_eq!(
            text(
                "text.affix",
                None,
                "1. a\n22. b;\nc",
                &[
                    ("prefix", s("{n}. ")),
                    ("suffix", s(";")),
                    ("remove", on(true))
                ]
            ),
            "a\nb\nc"
        );
    }

    // ---------------------------------------------------------------------------------------------
    // Juntar e quebrar

    #[test]
    fn join_split_variants() {
        assert_eq!(
            text("text.join_split", Some("join"), "a\n b \n\nc", &[]),
            "a, b, c"
        );
        assert_eq!(
            text(
                "text.join_split",
                Some("join"),
                "a\r\nb\r\n",
                &[("separator", s(";"))]
            ),
            "a;b\r\n"
        );
        assert_eq!(
            text("text.join_split", Some("split"), "a, b,,c", &[]),
            "a\nb\nc"
        );
        assert_eq!(
            text(
                "text.join_split",
                Some("split"),
                "a, b,,c",
                &[("skip_empty", on(false))]
            ),
            "a\nb\n\nc"
        );
        assert_eq!(
            text(
                "text.join_split",
                Some("split"),
                "a1b22c",
                &[("split_on", s(r"\d+")), ("split_regex", on(true))]
            ),
            "a\nb\nc"
        );
    }

    #[test]
    fn wrap_by_graphemes() {
        let wrap = |input: &str, set: &[(&str, OptionValue)]| {
            text("text.join_split", Some("wrap"), input, set)
        };
        assert_eq!(
            wrap("um dois três quatro cinco", &[("width", n(10))]),
            "um dois\ntrês\nquatro\ncinco"
        );
        assert_eq!(
            wrap("ação ação ação", &[("width", n(10))]),
            "ação ação\nação"
        );
        assert_eq!(
            wrap("abcdefghijklmnop", &[("width", n(10))]),
            "abcdefghijklmnop"
        );
        assert_eq!(
            wrap(
                "abcdefghijklmnop",
                &[("width", n(10)), ("break_long", on(true))]
            ),
            "abcdefghij\nklmnop"
        );
        // Indentação repetida nas continuações; CRLF e linha curta preservados.
        assert_eq!(
            wrap("  um dois três\r\ncurta\r\n", &[("width", n(10))]),
            "  um dois\r\n  três\r\ncurta\r\n"
        );
    }

    // ---------------------------------------------------------------------------------------------
    // Numerar

    #[test]
    fn number_lines_add() {
        assert_eq!(
            text("text.number_lines", None, "alfa\n\nbeta\n", &[]),
            "1. alfa\n2. \n3. beta\n"
        );
        assert_eq!(
            text(
                "text.number_lines",
                None,
                "alfa\n\nbeta\n",
                &[("skip_empty", on(true))]
            ),
            "1. alfa\n\n2. beta\n"
        );
        let ten = "x\n".repeat(10);
        let spaced = text("text.number_lines", None, &ten, &[]);
        assert!(spaced.starts_with(" 1. x\n"));
        assert!(spaced.ends_with("10. x\n"));
        let zeros = text("text.number_lines", None, &ten, &[("align", s("zeros"))]);
        assert!(zeros.starts_with("01. x\n"));
        let plain = text(
            "text.number_lines",
            None,
            &ten,
            &[
                ("align", s("none")),
                ("start", n(0)),
                ("separator", s(") ")),
            ],
        );
        assert!(plain.starts_with("0) x\n"));
        assert!(plain.ends_with("\n9) x\n"));
        assert_eq!(
            text("text.number_lines", None, "a\r\nb", &[]),
            "1. a\r\n2. b"
        );
    }

    #[test]
    fn number_lines_remove() {
        assert_eq!(
            text(
                "text.number_lines",
                None,
                "1. alfa\n 2) beta\n10 - gama\nsem número\n",
                &[("mode", s("remove"))]
            ),
            "alfa\nbeta\ngama\nsem número\n"
        );
        assert_eq!(
            text(
                "text.number_lines",
                None,
                "1 | a\n2 | b",
                &[("mode", s("remove")), ("separator", s(" | "))]
            ),
            "a\nb"
        );
    }

    // =============================================================================================
    // Parte 2 (Task 5)

    // ---------------------------------------------------------------------------------------------
    // Slug de URL

    #[test]
    fn slug_pt_br() {
        assert_eq!(
            text("text.slug", None, "Ação & Reação: o Guia — 2ª edição!", &[]),
            "acao-e-reacao-o-guia-2a-edicao"
        );
        assert_eq!(
            text(
                "text.slug",
                None,
                "  The end of the world  \r\nO Guia da Casa\r\n",
                &[("stopwords", on(true))]
            ),
            "end-world\r\nguia-casa\r\n"
        );
        assert_eq!(
            text(
                "text.slug",
                None,
                "Ação & Reação",
                &[("separator", s("_")), ("ampersand", s("and"))]
            ),
            "acao_and_reacao"
        );
        assert_eq!(
            text(
                "text.slug",
                None,
                "um título bem comprido aqui",
                &[("max_length", n(14))]
            ),
            "um-titulo-bem"
        );
        assert_eq!(
            text("text.slug", None, "Olá Mundo", &[("lowercase", on(false))]),
            "Ola-Mundo"
        );
        // Nunca separador duplicado ou nas pontas.
        assert_eq!(text("text.slug", None, "--a -- b--", &[]), "a-b");
    }

    // ---------------------------------------------------------------------------------------------
    // Lorem ipsum

    fn other_random(buf: &mut [u8]) -> Result<(), ToolError> {
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(91).wrapping_add(200);
        }
        Ok(())
    }

    #[test]
    fn lorem_is_deterministic_with_seeded_random() {
        let lorem = |variant: &str, set: &[(&str, OptionValue)], random| {
            let mut c = ctx("", None);
            c.random = random;
            match run_tool(
                spec("text.lorem"),
                &c,
                "",
                &values("text.lorem", Some(variant), set),
            ) {
                Ok(ToolOutput::Text(t)) => t,
                other => panic!("esperava texto, veio {other:?}"),
            }
        };
        assert_eq!(spec("text.lorem").shape, ToolShape::Generate);
        let a = lorem("paragraphs", &[], fake_random);
        assert_eq!(a, lorem("paragraphs", &[], fake_random));
        assert_ne!(a, lorem("paragraphs", &[], other_random));
        assert!(a.starts_with("Lorem ipsum dolor sit amet, consectetur adipiscing elit."));
        assert_eq!(a.split("\n\n").count(), 3);
        assert!(a.split("\n\n").all(|p| p.ends_with('.')));

        let words = lorem("words", &[("count", n(3))], fake_random);
        assert_eq!(words, "lorem ipsum dolor");
        let words = lorem(
            "words",
            &[("count", n(5)), ("start_lorem", on(false))],
            fake_random,
        );
        assert_eq!(words.split(' ').count(), 5);
        assert!(!words.starts_with("lorem ipsum"));

        let sentences = lorem("sentences", &[("count", n(4))], fake_random);
        assert_eq!(sentences.matches(". ").count() + 1, 4);

        let html = lorem(
            "paragraphs",
            &[("count", n(2)), ("html", on(true))],
            fake_random,
        );
        assert!(html.starts_with("<p>Lorem ipsum"));
        assert_eq!(html.matches("</p>").count(), 2);
    }

    // ---------------------------------------------------------------------------------------------
    // Ocultar dados sensíveis

    #[test]
    fn redact_masks_email_phone_card_cpf() {
        let input = "a@b.example 11 99999-0000 4111 1111 1111 1111 123.456.789-09";
        let out = text("text.redact", None, input, &[]);
        assert_eq!(out.chars().count(), input.chars().count(), "{out}");
        assert!(!out.chars().any(|c| c.is_ascii_digit()), "{out}");
        assert!(!out.contains("a@b"), "{out}");

        let labels = text("text.redact", None, input, &[("style", s("label"))]);
        assert_eq!(labels, "[E-MAIL] [TELEFONE] [CARTÃO] [CPF]");

        let partial = text("text.redact", None, input, &[("style", s("partial"))]);
        assert!(partial.contains("•••• •••• •••• 1111"), "{partial}");
        assert!(partial.contains("•••.•••.•••-09"), "{partial}");
        assert!(partial.starts_with("•@b.example "), "{partial}");
    }

    #[test]
    fn redact_validates_and_extra_words() {
        // CPF com dígito errado e cartão que falha no Luhn ficam.
        let input = "CPF 123.456.789-00, cartão 4111 1111 1111 1112";
        assert_eq!(
            text("text.redact", None, input, &[("style", s("label"))]),
            input
        );
        assert_eq!(
            text(
                "text.redact",
                None,
                "CNPJ 11.222.333/0001-81, IP 192.0.2.1, CEP 12345-678, https://x.com",
                &[("style", s("label")), ("cep", on(true)), ("urls", on(true))]
            ),
            "CNPJ [CNPJ], IP [IP], CEP [CEP], [LINK]"
        );
        assert_eq!(
            text(
                "text.redact",
                None,
                "Falei com Maria e maria.",
                &[("style", s("label")), ("words", s("maria\n\n"))]
            ),
            "Falei com [OCULTO] e [OCULTO]."
        );
    }

    // ---------------------------------------------------------------------------------------------
    // Caracteres invisíveis

    #[test]
    fn invisible_show_marks_nbsp_and_zero_width() {
        let input = "a\tb\u{a0}c\u{200b}d e  \nfim";
        let rows = info("text.invisible", input, &[]);
        assert_eq!(
            row(&rows, "Espaço sem quebra (NBSP)"),
            "1 · linha 1, coluna 4"
        );
        assert_eq!(row(&rows, "Largura zero"), "1 · linha 1, coluna 6");
        assert_eq!(row(&rows, "Espaço no fim da linha"), "1 linha · linha 1");
        let marked = row(&rows, "Texto marcado");
        assert!(marked.contains("b⍽c⟦ZW⟧d"), "{marked}");
        assert!(marked.contains("a→b"), "{marked}");
        // Sem nada suspeito, diz isso.
        let clean = info("text.invisible", "tudo certo", &[]);
        assert_eq!(
            row(&clean, "Resumo"),
            "Nenhum caractere invisível suspeito."
        );
    }

    #[test]
    fn invisible_remove() {
        let input = "a\tb\u{a0}c\u{200b}d\u{ad}e\u{202e}f\u{feff} \r\n👩\u{200d}💻  \r\n";
        assert_eq!(
            text("text.invisible", Some("remove"), input, &[]),
            "a\tb cdef \r\n👩\u{200d}💻  \r\n"
        );
        assert_eq!(
            text(
                "text.invisible",
                Some("remove"),
                input,
                &[("trailing", on(true)), ("nbsp", on(false))]
            ),
            "a\tb\u{a0}cdef\r\n👩\u{200d}💻\r\n"
        );
    }

    // ---------------------------------------------------------------------------------------------
    // Remover tags HTML

    #[test]
    fn strip_html_blocks_and_entities() {
        assert_eq!(
            text(
                "text.strip_html",
                None,
                "<p>Olá &amp; <b>mundo</b></p><script>alert(1)</script><br>linha 2 &lt;tag&gt;",
                &[]
            ),
            "Olá & mundo\n\nlinha 2 <tag>"
        );
        assert_eq!(
            text(
                "text.strip_html",
                None,
                "<ul><li>um</li><li>dois</li></ul>a<br/>b &nbsp;c <!-- x --><style>p{}</style>",
                &[]
            ),
            "- um\n- dois\n\na\nb c"
        );
        assert_eq!(
            text(
                "text.strip_html",
                None,
                "<p>Veja <a href=\"https://a.b\">o site</a> &#233; &#x41;</p>",
                &[("links", on(true))]
            ),
            "Veja o site (https://a.b) é A"
        );
        // `<pre>` mantém os espaços.
        assert_eq!(
            text("text.strip_html", None, "<pre>  a  b\n    c</pre>", &[]),
            "  a  b\n    c"
        );
        // Texto sem HTML e um `<` solto passam.
        assert_eq!(
            text("text.strip_html", None, "2 < 3 e 5 > 4", &[]),
            "2 < 3 e 5 > 4"
        );
    }

    // ---------------------------------------------------------------------------------------------
    // Markdown ⇄ HTML

    #[test]
    fn markdown_html_is_sanitized() {
        let md = "# Título\n\n**negrito** [link](https://a.b) [mau](javascript:alert(1))\n\n<script>alert(1)</script>\n\n- um\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```rs\nfn main() {}\n```\n";
        let html = text("text.markdown_html", Some("to_html"), md, &[]);
        assert!(!html.contains("<script"), "{html}");
        assert!(html.contains("&lt;script&gt;"), "{html}");
        assert!(!html.contains("javascript:"), "{html}");
        assert!(html.contains("<h1>Título</h1>"), "{html}");
        assert!(html.contains("<strong>negrito</strong>"), "{html}");
        assert!(html.contains("<thead>"), "{html}");
        assert!(html.contains("<code class=\"language-rs\">"), "{html}");
        let full = text(
            "text.markdown_html",
            Some("to_html"),
            "oi",
            &[("full_document", on(true))],
        );
        assert!(full.starts_with("<!DOCTYPE html>"), "{full}");
        assert!(full.contains("<p>oi</p>"), "{full}");
        // Sem sanitizar, o HTML cru passa (escolha da pessoa).
        let raw = text(
            "text.markdown_html",
            Some("to_html"),
            "<b>x</b>",
            &[("sanitize", on(false))],
        );
        assert!(raw.contains("<b>x</b>"), "{raw}");
    }

    #[test]
    fn html_to_markdown() {
        let html = "<h2>Sub</h2><p>Olá <em>você</em> e <strong>todos</strong>, veja <a href=\"https://a.b\">link</a>.</p><ul><li>a</li><li>b<ul><li>c</li></ul></li></ul><ol><li>x</li><li>y</li></ol><pre><code class=\"language-rs\">fn main() {}\n</code></pre><table><tr><td>1</td><td>2</td></tr></table>";
        let md = text("text.markdown_html", Some("to_markdown"), html, &[]);
        assert!(md.contains("## Sub"), "{md}");
        assert!(
            md.contains("Olá _você_ e **todos**, veja [link](https://a.b)."),
            "{md}"
        );
        assert!(md.contains("- a\n- b\n  - c"), "{md}");
        assert!(md.contains("1. x\n2. y"), "{md}");
        assert!(md.contains("```rs\nfn main() {}\n```"), "{md}");
        // Tabela sem cabeçalho ganha cabeçalho vazio, em vez de promover a primeira linha.
        assert!(md.contains("|  |  |\n| --- | --- |\n| 1 | 2 |"), "{md}");
        let star = text(
            "text.markdown_html",
            Some("to_markdown"),
            "<i>x</i>",
            &[("emphasis", s("*"))],
        );
        assert_eq!(star, "*x*");
    }

    // ---------------------------------------------------------------------------------------------
    // Sumário de Markdown

    #[test]
    fn toc_matches_github_anchors() {
        let md = "# Guia\n\n## Ação rápida\n\n### Passo 1: baixar\n\n```\n# não é título\n```\n\n## Ação rápida\n\n#### Fundo\n";
        assert_eq!(
            text("text.markdown_toc", None, md, &[]),
            "- [Guia](#guia)\n  - [Ação rápida](#ação-rápida)\n    - [Passo 1: baixar](#passo-1-baixar)\n  - [Ação rápida](#ação-rápida-1)\n"
        );
        assert_eq!(
            text(
                "text.markdown_toc",
                None,
                md,
                &[
                    ("min_level", n(2)),
                    ("max_level", s("2")),
                    ("numbered", on(true)),
                    ("ascii_anchors", on(true))
                ]
            ),
            "1. [Ação rápida](#acao-rapida)\n1. [Ação rápida](#acao-rapida-1)\n"
        );
        let rows = info("text.markdown_toc", "sem títulos", &[]);
        assert!(rows[0].1.contains("Nenhum título"));
    }

    // ---------------------------------------------------------------------------------------------
    // Texto estilizado

    #[test]
    fn fancy_roundtrip_plain() {
        for style in [
            "bold",
            "italic",
            "script",
            "strike",
            "upside",
            "smallcaps",
            "bubble",
        ] {
            let styled = text("text.fancy", Some(style), "Olá Ação 1\nhoje", &[]);
            assert_ne!(styled, "Olá Ação 1\nhoje", "{style}");
            assert_eq!(
                text("text.fancy", Some("plain"), &styled, &[]),
                "Olá Ação 1\nhoje",
                "{style}: {styled}"
            );
        }
        let bold = text("text.fancy", Some("bold"), "Olá 1", &[]);
        assert!(bold.starts_with('𝐎'), "{bold}");
        assert_eq!(text("text.fancy", Some("plain"), &bold, &[]), "Olá 1");
        assert_eq!(text("text.fancy", Some("upside"), "texto", &[]), "oʇxǝʇ");
        assert_eq!(text("text.fancy", Some("bubble"), "ab 12", &[]), "ⓐⓑ ①②");
        // Texto comum com caracteres de compatibilidade não é estragado pelo `plain`.
        assert_eq!(text("text.fancy", Some("plain"), "1º ½ ﬁm", &[]), "1º ½ ﬁm");
    }

    // ---------------------------------------------------------------------------------------------
    // Formatar Markdown

    #[test]
    fn markdown_format_basics() {
        let input =
            "Titulo\n===\n* um\n+ dois\n\n\n\n#Sem espaço\n1) a\n1) b\ntexto   com espaços   \n";
        assert_eq!(
            text("text.markdown_format", None, input, &[]),
            "# Titulo\n\n- um\n- dois\n\n# Sem espaço\n\n1) a\n2) b\ntexto   com espaços\n"
        );
        // Código e tarefas intactos; tabela alinhada.
        let input =
            "```\n*  nao mexer\n#x\n```\n- [ ] tarefa\n\n| a | bb |\n|:-|-:|\n| ccc | d |\n";
        assert_eq!(
            text("text.markdown_format", None, input, &[]),
            "```\n*  nao mexer\n#x\n```\n\n- [ ] tarefa\n\n| a   |  bb |\n| :-- | --: |\n| ccc |   d |\n"
        );
        // Opções: marcador e numeração.
        assert_eq!(
            text(
                "text.markdown_format",
                None,
                "- a\n- b\n\n3. x\n7. y\n",
                &[("bullet", s("*")), ("ordered", s("ones"))]
            ),
            "* a\n* b\n\n1. x\n1. y\n"
        );
        // Quebra forçada com dois espaços fica.
        assert_eq!(
            text("text.markdown_format", None, "linha  \nseguinte", &[]),
            "linha  \nseguinte"
        );
    }

    // ---------------------------------------------------------------------------------------------
    // Palavras e frases repetidas

    #[test]
    fn repeated_words_doubled_and_phrases() {
        let rows = info(
            "text.repeated",
            "O gato gato subiu. O gato e o cachorro e o gato dormiram, dormiram muito no no sofá.",
            &[],
        );
        assert_eq!(row(&rows, "Palavras repetidas"), "gato (4), dormiram (2)");
        assert_eq!(row(&rows, "Palavras dobradas"), "gato gato, no no");
        let rows = info(
            "text.repeated",
            "O gato gato subiu, dormiram, dormiram.",
            &[("across_comma", on(true))],
        );
        assert_eq!(
            row(&rows, "Palavras dobradas"),
            "gato gato, dormiram dormiram"
        );

        let rows = info(
            "text.repeated",
            "em outras palavras, o projeto atrasou. Em outras palavras, o projeto acabou. o projeto ficou caro.",
            &[],
        );
        assert_eq!(
            row(&rows, "Frases repetidas"),
            "o projeto (3), em outras palavras o projeto (2)"
        );
        let none = info("text.repeated", "nada se repete aqui", &[]);
        assert_eq!(row(&none, "Palavras repetidas"), "—");
    }

    /// Regressão: um texto de ~300 KB colado duas vezes não pode congelar a janela.
    #[test]
    fn repeated_large_text_is_fast() {
        let mut once = String::new();
        let mut i = 0u32;
        while once.len() < 300_000 {
            once.push_str(&format!("palavra{i} termo{} dobro dobro. ", i % 97));
            i += 1;
        }
        let input = format!("{once}{once}");
        let start = std::time::Instant::now();
        let rows = info("text.repeated", &input, &[]);
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(2), "{took:?}");
        assert_eq!(row(&rows, "Palavras dobradas"), "dobro dobro");
        assert_ne!(row(&rows, "Frases repetidas"), "—");
    }
}
