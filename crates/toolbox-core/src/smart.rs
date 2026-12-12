//! Smart Dictation: a camada determinística antes e depois da IA
//! (`docs/superpowers/plans/2026-12-03-smart-dictation.md`).
//!
//! **Antes** da IA só entra o que é seguro em pt-BR: os comandos falados explícitos "nova linha"
//! e "novo parágrafo" viram quebras reais ([`apply_spoken_commands`]). A IA as recebe como
//! estrutura ditada e, se ela falhar, o original colado já sai com elas. Um ditado que só tinha
//! comandos ([`spoken_breaks`]) nem vai à IA. Pontuação, listas e parágrafos NÃO são
//! reconstruídos aqui: por regra fixa, "primeiro", "não" ou "melhor" dão falso positivo demais
//! em pt-BR; isso é trabalho da IA, que recebe o aviso de que os pontos e maiúsculas do
//! reconhecimento marcam pausas.
//!
//! **Depois** da IA ([`tidy`] e [`check_fidelity`]): recusa a resposta de assistente (e a
//! recusa do modelo), tira o negrito e os títulos Markdown, troca o travessão acrescentado por
//! vírgula, normaliza as listas e confere a fidelidade (negações, números, URLs, e-mails e nomes
//! do original). Uma recusa faz o chamador colar o original.

use std::collections::HashMap;

use crate::rewrite::{Rejected, Style};

/// Comandos falados e a quebra que cada um vira.
const COMMANDS: [(&str, &str); 3] = [
    ("nova linha", "\n"),
    ("novo parágrafo", "\n\n"),
    ("novo paragrafo", "\n\n"),
];

/// Pontuação que o reconhecimento põe nas pausas ao redor de um comando falado.
fn is_pause_mark(c: char) -> bool {
    matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '…')
}

/// Troca "nova linha" e "novo parágrafo" ditados como comando por `\n` e `\n\n`.
///
/// Só vale como comando o pedaço inteiro entre pausas: no começo do texto ou depois de
/// pontuação (ou de uma quebra), e seguido de pontuação, de quebra ou do fim. "uma nova linha de
/// produtos" não é comando. Heurística conservadora contra citação e nome: depois de ":" ("O
/// produto se chama: Nova Linha.") ou terminado em "?" ("Ele perguntou: nova linha?") o pedaço
/// fica como texto. A pontuação do próprio comando sai; vírgula ou ponto e vírgula soltos antes
/// da quebra também; a letra seguinte vira maiúscula.
pub fn apply_spoken_commands(text: &str) -> String {
    spoken_commands_raw(text)
        .trim_start_matches('\n')
        .trim_end()
        .to_owned()
}

/// As quebras pedidas quando o ditado era **só** comando falado ("Nova linha."): `\n` ou
/// `\n\n`. `None` se sobra texto (ou se não havia comando). Esse ditado não vai à IA.
pub fn spoken_breaks(text: &str) -> Option<String> {
    let raw = spoken_commands_raw(text);
    (raw.trim().is_empty() && raw.contains('\n'))
        .then(|| raw.chars().filter(|c| *c == '\n').collect())
}

/// [`apply_spoken_commands`] sem aparar as pontas.
fn spoken_commands_raw(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut capitalize = false;
    while i < chars.len() {
        if let Some((len, brk)) = command_at(&chars, i) {
            while out.ends_with([' ', '\t']) {
                out.pop();
            }
            while out.ends_with([',', ';']) {
                out.pop();
            }
            let have = out.len() - out.trim_end_matches('\n').len();
            for _ in have..brk.len() {
                out.push('\n');
            }
            i += len;
            // A pontuação e os espaços depois do comando.
            while i < chars.len() && (is_pause_mark(chars[i]) || chars[i] == ' ') {
                i += 1;
            }
            capitalize = true;
            continue;
        }
        let c = chars[i];
        if capitalize && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            capitalize = false;
        } else {
            if !c.is_whitespace() {
                capitalize = false;
            }
            out.push(c);
        }
        i += 1;
    }
    out
}

/// Comando falado começando em `i`: (caracteres, quebra).
fn command_at(chars: &[char], i: usize) -> Option<(usize, &'static str)> {
    // Antes: começo, ou pontuação/quebra (com espaços no meio). Depois de ":" é citação ou nome.
    if i > 0 && !chars[i - 1].is_whitespace() {
        return None;
    }
    let before = chars[..i].iter().rev().find(|c| **c != ' ' && **c != '\t');
    if before.is_some_and(|c| (!is_pause_mark(*c) && *c != '\n') || *c == ':') {
        return None;
    }
    for (cmd, brk) in COMMANDS {
        let n = cmd.chars().count();
        if i + n > chars.len() {
            continue;
        }
        let same = chars[i..i + n]
            .iter()
            .zip(cmd.chars())
            .all(|(a, b)| a.to_lowercase().eq(b.to_lowercase()));
        if !same {
            continue;
        }
        // Depois: fim, quebra ou pontuação (menos "?": "nova linha?" é pergunta, não comando).
        match chars.get(i + n) {
            None => return Some((n, brk)),
            Some('?') => return None,
            Some(c) if is_pause_mark(*c) || *c == '\n' => return Some((n, brk)),
            _ => {}
        }
    }
    None
}

// ================================================================================ depois

/// Aberturas de assistente: o modelo respondeu ou comentou em vez de devolver o texto.
const ASSISTANT_OPENINGS: [&str; 12] = [
    "claro!",
    "claro,",
    "claro.",
    "aqui está",
    "aqui vai",
    "segue o texto",
    "texto revisado",
    "texto corrigido",
    "certo!",
    "sure",
    "here is",
    "here's",
];

/// Aberturas típicas de recusa do modelo. Recusadas em **todos** os modos (programação e modos
/// do usuário inclusos), salvo quando o próprio ditado contém a expressão.
const REFUSAL_OPENINGS: [&str; 16] = [
    "desculpe",
    "desculpa, mas",
    "sinto muito",
    "lamento",
    "não posso",
    "não consigo ajudar",
    "não consigo fazer",
    "não há texto",
    "não há nada",
    "não recebi",
    "nenhum texto",
    "como modelo de linguagem",
    "como uma ia",
    "i'm sorry",
    "i can't",
    "i cannot",
];

/// Rótulos que o modelo às vezes repete dos exemplos do prompt.
const ECHO_LABELS: [&str; 2] = ["saída:", "texto:"];

/// Ajustes de formato da resposta do modelo. `Err` = descartar e colar o original.
pub fn tidy(output: &str, input: &str, style: Style) -> Result<String, Rejected> {
    let lower_in = input.trim_start().to_lowercase();
    let mut text = output.trim().to_owned();
    // Marcas dos exemplos do prompt repetidas em volta da resposta.
    if let Some(inner) = text
        .strip_prefix("<texto>")
        .map(|t| t.trim_end().strip_suffix("</texto>").unwrap_or(t))
    {
        text = inner.trim().to_owned();
    }
    for label in ECHO_LABELS {
        let lower = text.to_lowercase();
        if lower.starts_with(label) && !lower_in.starts_with(label) {
            text = text[label.len()..].trim_start().to_owned();
        }
    }
    let lower_out = text.to_lowercase();
    if ASSISTANT_OPENINGS.iter().any(|p| {
        lower_out.starts_with(p) && !lower_in.starts_with(p.trim_end_matches(['!', ',', '.', ':']))
    }) {
        return Err(Rejected::Assistant);
    }
    if REFUSAL_OPENINGS
        .iter()
        .any(|p| lower_out.starts_with(p) && !lower_in.contains(p))
    {
        return Err(Rejected::Assistant);
    }
    if matches!(style, Style::Programacao | Style::Custom) {
        return Ok(text);
    }
    // Pergunta ditada que perdeu a interrogação: o modelo respondeu em vez de transcrever. O
    // modo prompt reescreve a pergunta como pedido, então fica de fora.
    if style != Style::Prompt && is_question(input) && !text.contains('?') {
        return Err(Rejected::Assistant);
    }
    let text = strip_markdown(&text);
    let text = if input.contains(['—', '–']) {
        text
    } else {
        replace_dashes(&text)
    };
    Ok(normalize_lists(&text))
}

/// Começos de pergunta, para ditado sem "?" ("qual é a capital da austrália").
const QUESTION_STARTS: [&str; 16] = [
    "qual",
    "quais",
    "quem",
    "quando",
    "onde",
    "como",
    "quanto",
    "quanta",
    "quantos",
    "quantas",
    "cadê",
    "por que",
    "porque",
    "o que",
    "será que",
    "você sabe",
];

/// O ditado é pergunta? Tem "?", ou começa como pergunta e não termina com outra pontuação.
fn is_question(input: &str) -> bool {
    let t = input.trim();
    if t.contains('?') {
        return true;
    }
    if t.ends_with(['.', '!', '…', ':', ';', ',']) {
        return false;
    }
    let words = lower_words(t);
    QUESTION_STARTS.iter().any(|q| {
        let q: Vec<&str> = q.split(' ').collect();
        words.len() >= q.len() && words.iter().zip(&q).all(|(w, q)| w == q)
    })
}

/// Tira negrito (`**palavras**`, `__duas palavras__`) e marcas de título (`#`): o destino pode
/// ser WhatsApp, Discord, e-mail ou um documento, onde elas aparecem cruas. Listas ficam, e o
/// que está em crase ou em bloco de código fica intacto.
fn strip_markdown(text: &str) -> String {
    let mut fence = false;
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("```") {
                fence = !fence;
                return line.to_owned();
            }
            if fence {
                return line.to_owned();
            }
            let t = line.trim_start();
            let hashes = t.len() - t.trim_start_matches('#').len();
            let line = if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
                t[hashes..].trim_start()
            } else {
                line
            };
            strip_bold(line)
        })
        .collect();
    lines.join("\n")
}

/// Tira os pares de negrito em volta de palavras numa linha. O par precisa abrir no começo de
/// uma palavra e fechar no fim de outra; `__` só sai se envolve mais de uma palavra. Fica:
/// `__init__`, `**kwargs`, `2**10` e tudo entre crases.
fn strip_bold(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut remove = vec![false; chars.len()];
    let wordish = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '*');
    for marker in ['*', '_'] {
        let mut open: Option<usize> = None;
        let mut code = false;
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '`' {
                code = !code;
                open = None;
                i += 1;
                continue;
            }
            let pair = !code
                && c == marker
                && chars.get(i + 1) == Some(&marker)
                && chars.get(i + 2) != Some(&marker)
                && (i == 0 || chars[i - 1] != marker);
            if !pair {
                i += 1;
                continue;
            }
            let prev = i.checked_sub(1).map(|k| chars[k]);
            let next = chars.get(i + 2).copied();
            let can_open = !wordish(prev) && next.is_some_and(|c| !c.is_whitespace());
            let can_close = prev.is_some_and(|c| !c.is_whitespace()) && !wordish(next);
            match open {
                Some(o) if can_close => {
                    let inner = &chars[o + 2..i];
                    if marker == '*' || inner.iter().any(|c| c.is_whitespace()) {
                        for k in [o, o + 1, i, i + 1] {
                            remove[k] = true;
                        }
                    }
                    open = None;
                }
                _ if can_open => open = Some(i),
                _ => {}
            }
            i += 2;
        }
    }
    chars
        .iter()
        .zip(remove)
        .filter(|(_, r)| !r)
        .map(|(c, _)| *c)
        .collect()
}

/// Travessão acrescentado pelo modelo vira vírgula (ou marcador `- ` no começo da linha). Entre
/// números ("das 10–12h") é intervalo e fica.
fn replace_dashes(text: &str) -> String {
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            let chars: Vec<char> = line.chars().collect();
            let first = chars.iter().position(|c| !c.is_whitespace());
            let mut l = String::with_capacity(line.len());
            let mut skip_space = false;
            for (i, &c) in chars.iter().enumerate() {
                if skip_space && c == ' ' {
                    continue;
                }
                skip_space = false;
                if c != '—' && c != '–' {
                    l.push(c);
                    continue;
                }
                if Some(i) == first {
                    l.push_str("- ");
                    skip_space = true;
                    continue;
                }
                let prev = chars[..i].iter().rev().find(|c| !c.is_whitespace());
                let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
                if prev.is_some_and(char::is_ascii_digit) && next.is_some_and(char::is_ascii_digit)
                {
                    l.push(c);
                    continue;
                }
                while l.ends_with(' ') {
                    l.pop();
                }
                l.push_str(", ");
                skip_space = true;
            }
            while l.contains(",,") || l.contains(", ,") {
                l = l.replace(",,", ",").replace(", ,", ",");
            }
            for p in ['.', '!', '?', ':'] {
                l = l.replace(&format!(", {p}"), &p.to_string());
                l = l.replace(&format!(",{p}"), &p.to_string());
            }
            if l.ends_with(", ") {
                l.truncate(l.len() - 2);
            }
            l
        })
        .collect();
    lines.join("\n")
}

/// Item de lista: `Some((numerado, resto))`.
fn list_item(line: &str) -> Option<(bool, &str)> {
    let t = line.trim_start();
    for bullet in ["- ", "• ", "* "] {
        if let Some(rest) = t.strip_prefix(bullet) {
            return Some((false, rest.trim()));
        }
    }
    let digits = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 || digits > 3 {
        return None;
    }
    let rest = &t[digits..];
    rest.strip_prefix(". ")
        .or_else(|| rest.strip_prefix(") "))
        .map(|r| (true, r.trim()))
}

/// Recuo da linha (TAB conta como 4 espaços).
fn indent(line: &str) -> usize {
    line.chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

/// Item de lista no primeiro nível (recuo de até 1 espaço).
fn top_item(line: &str) -> Option<(bool, &str)> {
    if indent(line) >= 2 {
        None
    } else {
        list_item(line)
    }
}

/// Item de lista aninhado (recuo de 2 ou mais).
fn nested_item(line: &str) -> bool {
    indent(line) >= 2 && list_item(line).is_some()
}

/// Uma linha de uma lista: item do primeiro nível (renumerado) ou subitem (fica como veio).
enum Entry<'a> {
    Top(&'a str),
    Nested(&'a str),
}

/// Listas no formato de quem digita: numeração 1. 2. 3. contínua em cada lista, marcadores
/// `- `, um item por linha, linha em branco antes e depois da lista e no máximo uma linha em
/// branco seguida. Subitens recuados ficam como vieram (recuo e numeração), dentro da lista.
/// Linhas soltas com "1." (só uma) não viram lista.
pub fn normalize_lists(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Some((numbered, _)) = top_item(lines[i]) else {
            out.push(lines[i].to_owned());
            i += 1;
            continue;
        };
        // Junta a lista: itens do mesmo tipo e subitens, com linhas em branco no meio.
        let mut entries = Vec::new();
        let mut tops = 0;
        let mut j = i;
        while j < lines.len() {
            match top_item(lines[j]) {
                Some((n, rest)) if n == numbered => {
                    entries.push(Entry::Top(rest));
                    tops += 1;
                    j += 1;
                }
                None if nested_item(lines[j]) => {
                    entries.push(Entry::Nested(lines[j]));
                    j += 1;
                }
                None if lines[j].trim().is_empty() => {
                    let next = lines[j..].iter().position(|l| !l.trim().is_empty());
                    let continues = next.is_some_and(|k| {
                        let l = lines[j + k];
                        nested_item(l) || top_item(l).is_some_and(|(n, _)| n == numbered)
                    });
                    match next {
                        Some(k) if continues => j += k,
                        _ => break,
                    }
                }
                _ => break,
            }
        }
        if tops < 2 {
            out.push(lines[i].to_owned());
            i += 1;
            continue;
        }
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        let mut k = 0;
        for entry in entries {
            out.push(match entry {
                Entry::Top(item) => {
                    k += 1;
                    if numbered {
                        format!("{k}. {item}")
                    } else {
                        format!("- {item}")
                    }
                }
                Entry::Nested(line) => line.to_owned(),
            });
        }
        if lines.get(j).is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        i = j;
    }
    // No máximo uma linha em branco seguida, nenhuma nas pontas.
    let mut text = String::new();
    let mut blank = false;
    for line in out {
        if line.trim().is_empty() {
            blank = !text.is_empty();
            continue;
        }
        if blank {
            text.push_str("\n\n");
        } else if !text.is_empty() {
            text.push('\n');
        }
        blank = false;
        text.push_str(&line);
    }
    text
}

// ============================================================================ fidelidade
//
// Regras (achados da revisão de 2026-12-03):
//
// - **Negações** nunca são perdoadas por autocorreção. Contam todas, menos o "não" que é parte
//   de um marcador forte ("não, pera", "não, isso não"). Natural e limpo: mesmo número e, para
//   pegar inversão com a mesma contagem, a mesma palavra logo depois de cada negação (prefixo
//   de 3 letras; pausa conta como "|"). Profissional, conciso, tópicos e prompt podem
//   reformular e acrescentar ("não há problema"), mas não perder. Programação e modos do
//   usuário não conferem negação: "se não for nulo" vira `x != null` e uma tradução muda a
//   forma.
// - **Números** são comparados como multiconjunto de tokens (original x saída): sumiu um, ou
//   apareceu um que o original não justifica ("20h30" inventado), é recusa. Tolerâncias:
//   número por extenso <-> dígito ("dois" = 2, "mil e duzentos" = 1200, "nove oito sete" =
//   987), "um/uma" como artigo (justifica um 1, mas pode sumir), "meia/meio" (30 ou 5), meses
//   (março = 3), ordinais (primeiro = 1), "meio-dia" (12), hora da tarde/noite (duas da tarde =
//   14), separador de milhar ("1.200"), centavos zerados (",00"), reagrupamento de dígitos
//   (telefone "11 99999 1234" = "11999991234") e marcadores de lista no começo da linha, que não
//   precisam de justificativa e justificam o total ditado ("três coisas" -> "1. 2. 3.").
// - **Autocorreção falada**, por alvo e categoria: um número (ou nome) do trecho logo antes do
//   marcador pode sumir se o trecho logo depois traz um número (ou nome) que o substitui.
//   - Marcador **forte**: "não, pera", "quer dizer", "na verdade", "corrigindo", "esquece essa
//     parte", "não isso"/"não, isso não". A folga cobre o trecho até o fim de frase anterior,
//     um item por item do trecho seguinte.
//   - Marcador **fraco**: "não" ou "melhor" ISOLADO entre pausas (o pedaço entre pontuações é
//     só essa palavra: ", não, sábado", "oito. Melhor. Nove"), com um pedaço antes (que não
//     termina em "?") e um substituto depois. O "não" isolado pode sumir da saída e a folga é
//     de UM item: o último da categoria no pedaço logo antes. "Espera", "digo", "isso não" e
//     "melhor"/"não" no meio de uma frase ("é melhor não mandar") não são marcadores.
// - **Negação grudada** ("não funciona", "não vou", "não manda") nunca é liberada por marcador,
//   com duas exceções explícitas: (a) "esquece essa parte" e "não, pera" descartam o trecho
//   antes deles, negações inclusive; (b) cancelamento: logo depois de um marcador, "não
//   [precisa] <trecho>", em que <trecho> (2+ palavras) foi ditado antes e sumiu da saída ("...
//   Diminuir a barra lateral. ... Na verdade. Não precisa diminuir a barra lateral."): a negação
//   foi aplicada tirando o item. A saída nunca ganha negação nova (natural e limpo).

/// Palavras de negação.
const NEGATIONS: [&str; 7] = [
    "não", "nunca", "jamais", "nem", "ninguém", "nenhum", "nenhuma",
];

/// Marcadores fortes de autocorreção falada (palavras em sequência, sem nada entre elas além de
/// pontuação). O mais longo primeiro.
const STRONG_MARKS: [&[&str]; 7] = [
    &["não", "isso", "não"],
    &["esquece", "essa", "parte"],
    &["não", "pera"],
    &["não", "isso"],
    &["quer", "dizer"],
    &["na", "verdade"],
    &["corrigindo"],
];

/// Fim de trecho para a folga de autocorreção.
fn is_clause_end(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | ';' | '\n' | '…')
}

fn lower_words(text: &str) -> Vec<String> {
    words(text).into_iter().map(|w| w.lower).collect()
}

/// Palavra do texto: posição em bytes e minúsculas.
#[derive(Debug, Clone)]
struct Word {
    start: usize,
    end: usize,
    lower: String,
}

fn words(text: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        if c.is_alphanumeric() {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            out.push(Word {
                start: s,
                end: i,
                lower: text[s..i].to_lowercase(),
            });
        }
    }
    out
}

/// Entre duas palavras só há espaço (nenhuma pontuação de pausa)?
fn joined(text: &str, a: &Word, b: &Word) -> bool {
    text[a.end..b.start].chars().all(char::is_whitespace)
}

/// Marcador forte de autocorreção, com o trecho antes (o descartado) e o depois (a versão
/// final), em bytes do texto.
#[derive(Debug)]
struct Mark {
    span: (usize, usize),
    before: (usize, usize),
    after: (usize, usize),
    kind: MarkKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MarkKind {
    /// "quer dizer", "na verdade", "corrigindo", "não isso".
    Strong,
    /// "esquece essa parte", "não, pera": descarta o trecho antes, negações inclusive.
    Discard,
    /// "não" ou "melhor" isolado entre pausas: troca um item só.
    Weak,
}

fn strong_marks(text: &str, ws: &[Word]) -> Vec<Mark> {
    let mut spans = Vec::new();
    let mut i = 0;
    while i < ws.len() {
        let found = STRONG_MARKS.iter().find(|m| {
            i + m.len() <= ws.len()
                && ws[i..i + m.len()]
                    .iter()
                    .zip(m.iter())
                    .all(|(w, m)| w.lower == *m)
        });
        match found {
            Some(m) => {
                let discard = matches!(m, ["esquece", ..] | ["não", "pera"]);
                spans.push((ws[i].start, ws[i + m.len() - 1].end, discard));
                i += m.len();
            }
            None => i += 1,
        }
    }
    let mut marks = Vec::new();
    for (k, &(start, end, discard)) in spans.iter().enumerate() {
        let floor = if k == 0 { 0 } else { spans[k - 1].1 };
        let ceil = spans.get(k + 1).map_or(text.len(), |s| s.0);
        // Antes: volta sobre a pontuação e os espaços até o fim de trecho anterior.
        let b_end = text[floor..start]
            .trim_end_matches(|c: char| c.is_whitespace() || is_pause_mark(c))
            .len()
            + floor;
        let b_start = text[floor..b_end]
            .rfind(is_clause_end)
            .map_or(floor, |p| floor + p + 1);
        // Depois: pula a pontuação do marcador e vai até o próximo fim de trecho.
        let a_start = end
            + (text[end..ceil].len()
                - text[end..ceil]
                    .trim_start_matches(|c: char| c.is_whitespace() || is_pause_mark(c))
                    .len());
        let a_end = text[a_start..ceil]
            .find(is_clause_end)
            .map_or(ceil, |p| a_start + p);
        marks.push(Mark {
            span: (start, end),
            before: (b_start, b_end),
            after: (a_start, a_end),
            kind: if discard {
                MarkKind::Discard
            } else {
                MarkKind::Strong
            },
        });
    }
    marks
}

/// Pedaços do texto entre pausas (pontuação ou quebra de linha), sem os espaços das pontas, em
/// bytes. Só pedaços com alguma letra ou dígito.
fn chunks(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    let bounds = text
        .char_indices()
        .filter(|(_, c)| is_pause_mark(*c) || *c == '\n')
        .map(|(i, c)| (i, i + c.len_utf8()))
        .chain(std::iter::once((text.len(), text.len())));
    for (end, next) in bounds {
        let piece = &text[start..end];
        let lead = piece.len() - piece.trim_start().len();
        let s = start + lead;
        let e = start + piece.trim_end().len();
        if text[s..e].chars().any(char::is_alphanumeric) {
            out.push((s, e));
        }
        start = next;
    }
    out
}

/// Marcadores fracos: "não" ou "melhor" sozinho num pedaço entre pausas, com um pedaço antes
/// (sem "?" entre eles: não é resposta a uma pergunta) e um substituto depois. Fora dos
/// marcadores fortes.
fn weak_marks(text: &str, strong: &[Mark]) -> Vec<Mark> {
    let cs = chunks(text);
    let mut marks = Vec::new();
    for k in 1..cs.len().saturating_sub(1) {
        let (start, end) = cs[k];
        let ws = lower_words(&text[start..end]);
        if !matches!(ws.as_slice(), [w] if w == "não" || w == "melhor") {
            continue;
        }
        if strong.iter().any(|m| start < m.span.1 && m.span.0 < end) {
            continue;
        }
        let (before, after) = (cs[k - 1], cs[k + 1]);
        if text[before.1..start].contains('?') {
            continue;
        }
        marks.push(Mark {
            span: (start, end),
            before,
            after,
            kind: MarkKind::Weak,
        });
    }
    marks
}

/// Todos os marcadores de autocorreção, fortes e fracos, em ordem.
fn all_marks(text: &str) -> Vec<Mark> {
    let mut marks = strong_marks(text, &words(text));
    let weak = weak_marks(text, &marks);
    marks.extend(weak);
    marks.sort_by_key(|m| m.span.0);
    marks
}

fn inside(pos: usize, range: (usize, usize)) -> bool {
    pos >= range.0 && pos < range.1
}

/// Negações do texto que não são parte de um marcador de autocorreção (forte ou fraco), cada
/// uma com a posição e a chave da palavra seguinte (prefixo de 3 letras; "|" se vem pausa ou o
/// fim).
fn semantic_negations(text: &str, marks: &[Mark]) -> Vec<(usize, String)> {
    let ws = words(text);
    let mut out = Vec::new();
    for (k, w) in ws.iter().enumerate() {
        if !NEGATIONS.contains(&w.lower.as_str()) || marks.iter().any(|m| inside(w.start, m.span)) {
            continue;
        }
        let key = match ws.get(k + 1) {
            Some(next) if joined(text, w, next) => next.lower.chars().take(3).collect(),
            _ => "|".to_owned(),
        };
        out.push((w.start, key));
    }
    out
}

/// `needle` aparece em `hay` como sequência contígua de palavras?
fn has_words(hay: &[String], needle: &[String]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// Negações do original que podem sumir da saída (as exceções da regra da negação grudada):
/// as do trecho descartado por "esquece essa parte"/"não, pera" e o cancelamento "não
/// [precisa] <trecho já ditado>" logo depois de um marcador, quando o <trecho> sumiu da saída.
fn droppable_negations(
    input: &str,
    output: &str,
    marks: &[Mark],
    negs: &[(usize, String)],
) -> Vec<String> {
    let out_words = lower_words(output);
    let mut drop = Vec::new();
    for (pos, key) in negs {
        let discarded = marks
            .iter()
            .any(|m| m.kind == MarkKind::Discard && inside(*pos, m.before));
        let cancel = marks.iter().any(|m| {
            if m.after.0 != *pos {
                return false;
            }
            let after = lower_words(&input[m.after.0..m.after.1]);
            let earlier = lower_words(&input[..m.span.0]);
            (1..=2).any(|skip| {
                after.len() >= skip + 2
                    && has_words(&earlier, &after[skip..])
                    && !has_words(&out_words, &after[skip..])
            })
        });
        if discarded || cancel {
            drop.push(key.clone());
        }
    }
    drop
}

/// A saída conserva as negações do original? Natural e limpo: as mesmas chaves (menos as que
/// podem sumir) e nenhuma nova; os outros modos podem acrescentar, mas não perder.
fn negations_kept(input: &str, output: &str, style: Style) -> bool {
    let in_marks = all_marks(input);
    let neg_in = semantic_negations(input, &in_marks);
    let neg_out = semantic_negations(output, &all_marks(output));
    let drop = droppable_negations(input, output, &in_marks, &neg_in);
    if !matches!(style, Style::Natural | Style::Clean) {
        return neg_out.len() + drop.len() >= neg_in.len();
    }
    let count = |keys: &mut dyn Iterator<Item = &String>| {
        let mut m: HashMap<String, usize> = HashMap::new();
        for k in keys {
            *m.entry(k.clone()).or_default() += 1;
        }
        m
    };
    let cin = count(&mut neg_in.iter().map(|(_, k)| k));
    let cout = count(&mut neg_out.iter().map(|(_, k)| k));
    let cdrop = count(&mut drop.iter());
    cout.iter().all(|(k, n)| cin.get(k).is_some_and(|i| n <= i))
        && cin.iter().all(|(k, i)| {
            let o = cout.get(k).copied().unwrap_or(0);
            i - o.min(*i) <= cdrop.get(k).copied().unwrap_or(0)
        })
}

/// Quantas palavras de negação o texto tem (sem descontar autocorreções).
pub fn negations(text: &str) -> usize {
    lower_words(text)
        .iter()
        .filter(|w| NEGATIONS.contains(&w.as_str()))
        .count()
}

// -------------------------------------------------------------------------------- números

/// Um número do texto: posição, valor canônico (dígitos sem zeros à esquerda) e se é
/// obrigatório (`false`: só justifica um número da saída, pode sumir).
#[derive(Debug, Clone)]
struct Num {
    pos: usize,
    value: String,
    required: bool,
}

fn number_word(w: &str) -> Option<u64> {
    Some(match w {
        "zero" => 0,
        "um" | "uma" => 1,
        "dois" | "duas" => 2,
        "três" | "tres" => 3,
        "quatro" => 4,
        "cinco" => 5,
        "seis" => 6,
        "sete" => 7,
        "oito" => 8,
        "nove" => 9,
        "dez" => 10,
        "onze" => 11,
        "doze" => 12,
        "treze" => 13,
        "catorze" | "quatorze" => 14,
        "quinze" => 15,
        "dezesseis" => 16,
        "dezessete" => 17,
        "dezoito" => 18,
        "dezenove" => 19,
        "vinte" => 20,
        "trinta" => 30,
        "quarenta" => 40,
        "cinquenta" => 50,
        "sessenta" => 60,
        "setenta" => 70,
        "oitenta" => 80,
        "noventa" => 90,
        "cem" | "cento" => 100,
        "duzentos" | "duzentas" => 200,
        "trezentos" | "trezentas" => 300,
        "quatrocentos" | "quatrocentas" => 400,
        "quinhentos" | "quinhentas" => 500,
        "seiscentos" | "seiscentas" => 600,
        "setecentos" | "setecentas" => 700,
        "oitocentos" | "oitocentas" => 800,
        "novecentos" | "novecentas" => 900,
        "mil" => 1000,
        _ => return None,
    })
}

/// Palavras que só justificam números da saída: meses, ordinais, "meia/meio".
fn optional_values(w: &str) -> &'static [u64] {
    match w {
        "janeiro" | "primeiro" | "primeira" => &[1],
        "fevereiro" | "segundo" | "segunda" => &[2],
        "março" | "terceiro" | "terceira" => &[3],
        "abril" | "quarto" | "quarta" => &[4],
        "maio" | "quinto" | "quinta" => &[5],
        "junho" | "sexto" | "sexta" => &[6],
        "julho" | "sétimo" | "sétima" => &[7],
        "agosto" | "oitavo" | "oitava" => &[8],
        "setembro" | "nono" | "nona" => &[9],
        "outubro" | "décimo" | "décima" => &[10],
        "novembro" => &[11],
        "dezembro" => &[12],
        "meia" | "meio" => &[30, 5],
        _ => &[],
    }
}

fn canonical(digits: &str) -> String {
    let t = digits.trim_start_matches('0');
    if t.is_empty() { "0" } else { t }.to_owned()
}

/// Números do texto: sequências de dígitos e números por extenso.
fn numbers(text: &str) -> Vec<Num> {
    let mut out = Vec::new();
    // Dígitos. "1.200" é um número só; ",00" de centavos não conta.
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        let mut value = String::new();
        loop {
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                value.push(bytes[i] as char);
                i += 1;
            }
            let group = i + 1 < bytes.len()
                && matches!(bytes[i], b'.' | b',')
                && bytes[i + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count()
                    == 3;
            if !group {
                break;
            }
            i += 1;
        }
        let line_start = text[..start].rfind('\n').map_or(0, |p| p + 1);
        let list_marker = text[line_start..start].trim().is_empty()
            && (text[i..].starts_with(". ") || text[i..].starts_with(") "));
        let cents = start > 0
            && matches!(bytes[start - 1], b',' | b'.')
            && value.bytes().all(|b| b == b'0');
        if !cents {
            // O "3." de item de lista só justifica: "três coisas" -> lista de 3 itens.
            out.push(Num {
                pos: start,
                value: canonical(&value),
                required: !list_marker,
            });
        }
    }
    // Por extenso.
    let ws = words(text);
    let mut k = 0;
    while k < ws.len() {
        let w = &ws[k];
        if w.lower == "meio"
            && ws
                .get(k + 1)
                .is_some_and(|n| n.lower == "dia" && joined_or_hyphen(text, w, n))
        {
            out.push(Num {
                pos: w.start,
                value: "12".into(),
                required: false,
            });
            k += 2;
            continue;
        }
        // "por cento" não é o número 100.
        let percent = w.lower == "cento" && k > 0 && ws[k - 1].lower == "por";
        if percent || number_word(&w.lower).is_none() {
            for v in optional_values(&w.lower) {
                out.push(Num {
                    pos: w.start,
                    value: v.to_string(),
                    required: false,
                });
            }
            k += 1;
            continue;
        }
        // Grupo: palavras de número seguidas, ligadas por espaço ou por "e".
        let mut group = vec![k];
        let mut j = k + 1;
        while j < ws.len() && joined(text, &ws[j - 1], &ws[j]) {
            let number = number_word(&ws[j].lower).is_some();
            let and = ws[j].lower == "e"
                && ws
                    .get(j + 1)
                    .is_some_and(|n| number_word(&n.lower).is_some() && joined(text, &ws[j], n));
            if !(number || and) {
                break;
            }
            group.push(j);
            j += 1;
        }
        let vals: Vec<u64> = group
            .iter()
            .filter_map(|&g| number_word(&ws[g].lower))
            .collect();
        let has_e = group.iter().any(|&g| ws[g].lower == "e");
        let value = if vals.len() >= 2 && !has_e && vals.iter().all(|v| *v <= 9) {
            // Dígito a dígito ("nove oito sete"): telefone, código.
            vals.iter().map(u64::to_string).collect()
        } else {
            let (mut total, mut cur) = (0u64, 0u64);
            for v in vals.iter().copied() {
                if v == 1000 {
                    total += cur.max(1) * 1000;
                    cur = 0;
                } else {
                    cur += v;
                }
            }
            (total + cur).to_string()
        };
        let article = group.len() == 1 && matches!(w.lower.as_str(), "um" | "uma");
        out.push(Num {
            pos: w.start,
            value,
            required: !article,
        });
        k = j;
    }
    out
}

fn joined_or_hyphen(text: &str, a: &Word, b: &Word) -> bool {
    text[a.end..b.start]
        .chars()
        .all(|c| c.is_whitespace() || c == '-')
}

/// Hora da tarde ou da noite no texto: "duas" pode virar 14.
fn afternoon(text: &str) -> bool {
    lower_words(text)
        .iter()
        .any(|w| matches!(w.as_str(), "tarde" | "noite"))
}

/// Valores que `n` pode ter na saída (o próprio e, de tarde/noite, mais 12).
fn shifted(value: &str, pm: bool) -> Vec<String> {
    let mut v = vec![value.to_owned()];
    if pm
        && let Ok(n) = value.parse::<u64>()
        && (1..=11).contains(&n)
    {
        v.push((n + 12).to_string());
    }
    v
}

/// Números do original que sumiram da saída (posição e valor) e quantos números da saída o
/// original não justifica.
pub(crate) fn number_diff(input: &str, output: &str) -> (Vec<(usize, String)>, usize) {
    let (ins, outs) = (numbers(input), numbers(output));
    let pm = afternoon(input);
    // Reagrupamento de dígitos: a mesma sequência, partida de outro jeito.
    let cat = |ns: &[Num]| -> String {
        ns.iter()
            .filter(|n| n.required)
            .map(|n| n.value.as_str())
            .collect()
    };
    if cat(&ins) == cat(&outs) && outs.iter().filter(|n| n.required).count() > 0 {
        return (Vec::new(), 0);
    }
    let mut pool: HashMap<String, usize> = HashMap::new();
    for n in &outs {
        *pool.entry(n.value.clone()).or_default() += 1;
    }
    let mut missing = Vec::new();
    // Do fim para o começo: numa autocorreção com o mesmo valor ("oito. Melhor. Oito e meia"),
    // o que sobra sem par é o de antes do marcador, o descartado.
    for n in ins.iter().rev().filter(|n| n.required) {
        match shifted(&n.value, pm)
            .into_iter()
            .find(|v| pool.get(v).is_some_and(|c| *c > 0))
        {
            Some(v) => *pool.entry(v).or_default() -= 1,
            None => missing.push((n.pos, n.value.clone())),
        }
    }
    missing.reverse();
    let mut justify: HashMap<String, usize> = HashMap::new();
    for n in &ins {
        for v in shifted(&n.value, pm) {
            *justify.entry(v).or_default() += 1;
        }
    }
    let mut extra = 0;
    for n in outs.iter().filter(|n| n.required) {
        match justify.get_mut(&n.value) {
            Some(c) if *c > 0 => *c -= 1,
            _ => extra += 1,
        }
    }
    (missing, extra)
}

// --------------------------------------------------------------------------------- termos

/// Termos que precisam sobreviver literalmente, com a posição: URLs, e-mails, siglas e nomes
/// no meio da frase.
pub(crate) fn literal_terms(input: &str) -> Vec<(usize, String)> {
    let mut terms = Vec::new();
    let mut prev: Option<&str> = None;
    for raw in input.split_whitespace() {
        // `raw` é fatia de `input`: a diferença de endereços é a posição em bytes.
        let pos = raw.as_ptr() as usize - input.as_ptr() as usize;
        let token = raw.trim_matches(|c: char| !c.is_alphanumeric() && c != '@' && c != '/');
        let after_pause = prev.is_none_or(|p| p.ends_with(['.', '!', '?', '…', ':', '\n']));
        prev = Some(raw);
        if token.chars().count() < 2 {
            continue;
        }
        let lower = token.to_lowercase();
        if token.contains('@') || lower.contains("://") || lower.starts_with("www.") {
            terms.push((pos, token.to_owned()));
            continue;
        }
        let word = token.trim_matches(|c: char| !c.is_alphanumeric());
        let upper = word.chars().filter(|c| c.is_uppercase()).count();
        let first_upper = word.chars().next().is_some_and(char::is_uppercase);
        let has_digit_and_letter =
            word.chars().any(|c| c.is_ascii_digit()) && word.chars().any(char::is_alphabetic);
        let acronym =
            upper >= 2 || (upper == 1 && !first_upper) || (upper > 0 && has_digit_and_letter);
        let proper = first_upper && !after_pause;
        if acronym || proper {
            terms.push((pos, word.to_owned()));
        }
    }
    terms
}

/// `term` aparece em `text` como palavra inteira, sem caixa?
pub(crate) fn has_term(text: &str, term: &str) -> bool {
    let hay = text.to_lowercase();
    let term = term.to_lowercase();
    let mut start = 0;
    while let Some(pos) = hay[start..].find(&term) {
        let at = start + pos;
        let end = at + term.len();
        let ok_before = hay[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let ok_after = hay[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        if ok_before && ok_after {
            return true;
        }
        start = at + term.chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Perdoa, um por um, os itens que sumiram e estavam no trecho logo antes de um marcador cujo
/// trecho logo depois traz itens da mesma categoria (`items`: posições dos itens da categoria
/// no original). Marcador fraco: no máximo um, e só o último item do pedaço antes dele. `true`
/// se sobrou algum item sem perdão.
fn unexcused(lost: &[usize], marks: &[Mark], items: &[usize]) -> bool {
    let mut left: Vec<usize> = marks
        .iter()
        .map(|m| {
            let n = items.iter().filter(|p| inside(**p, m.after)).count();
            if m.kind == MarkKind::Weak {
                n.min(1)
            } else {
                n
            }
        })
        .collect();
    let last_before = |m: &Mark| items.iter().copied().filter(|p| inside(*p, m.before)).max();
    lost.iter().any(|pos| {
        match marks.iter().enumerate().find(|(k, m)| {
            left[*k] > 0
                && inside(*pos, m.before)
                && (m.kind != MarkKind::Weak || last_before(m) == Some(*pos))
        }) {
            Some((k, _)) => {
                left[k] -= 1;
                false
            }
            None => true,
        }
    })
}

/// A saída preserva o que a transcrição disse? Veja as regras no começo desta seção.
/// `Err(Unfaithful)` = colar o original.
pub fn check_fidelity(input: &str, output: &str, style: Style) -> Result<(), Rejected> {
    match fidelity_failure(input, output, style) {
        Some(_) => Err(Rejected::Unfaithful),
        None => Ok(()),
    }
}

/// Como [`check_fidelity`], mas diz qual checagem recusou (nome fixo para o log, nunca
/// conteúdo): `negacao`, `numero_novo`, `numero_perdido` ou `nome_ou_termo_perdido`.
pub fn fidelity_failure(input: &str, output: &str, style: Style) -> Option<&'static str> {
    // Negações.
    if !matches!(style, Style::Custom | Style::Programacao) && !negations_kept(input, output, style)
    {
        return Some("negacao");
    }
    let marks = all_marks(input);
    // Números.
    let (lost, extra) = number_diff(input, output);
    if extra > 0 {
        return Some("numero_novo");
    }
    let in_nums: Vec<usize> = numbers(input).iter().map(|n| n.pos).collect();
    let lost: Vec<usize> = lost.into_iter().map(|(pos, _)| pos).collect();
    if unexcused(&lost, &marks, &in_nums) {
        return Some("numero_perdido");
    }
    // URLs, e-mails, siglas e nomes.
    if style != Style::Custom {
        let terms = literal_terms(input);
        let lost: Vec<usize> = terms
            .iter()
            .filter(|(_, t)| !has_term(output, t))
            .map(|(pos, _)| *pos)
            .collect();
        let items: Vec<usize> = terms.iter().map(|(p, _)| *p).collect();
        if unexcused(&lost, &marks, &items) {
            return Some("nome_ou_termo_perdido");
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_commands_become_breaks_only_when_isolated() {
        assert_eq!(
            apply_spoken_commands("Lista de compras. Nova linha. Pão. Nova linha. Leite."),
            "Lista de compras.\nPão.\nLeite."
        );
        assert_eq!(
            apply_spoken_commands("Bom dia a todos. Novo parágrafo. Hoje a pauta é curta."),
            "Bom dia a todos.\n\nHoje a pauta é curta."
        );
        // Vírgula solta antes da quebra sai; a letra seguinte vira maiúscula.
        assert_eq!(
            apply_spoken_commands("compra pão, nova linha, leite"),
            "compra pão\nLeite"
        );
        // Sem pausa ao redor não é comando.
        for text in [
            "A empresa lançou uma nova linha de produtos. Pra cozinha.",
            "Nova linha de ônibus começa amanhã.",
            "a gente abriu uma nova linha",
            "Escreve novo parágrafo ali",
        ] {
            assert_eq!(apply_spoken_commands(text), text);
        }
        // Nas pontas e repetido: sem quebra sobrando, nunca mais que a pedida.
        assert_eq!(apply_spoken_commands("Nova linha. Oi."), "Oi.");
        assert_eq!(apply_spoken_commands("Oi. Novo paragrafo."), "Oi.");
        assert_eq!(
            apply_spoken_commands("A. Nova linha. Novo parágrafo. B."),
            "A.\n\nB."
        );
        assert_eq!(apply_spoken_commands("NOVA LINHA! x"), "X");
    }

    #[test]
    fn tidy_refuses_assistant_answers_and_strips_markdown() {
        let t = |out: &str| tidy(out, "qual é a capital da austrália", Style::Natural);
        assert_eq!(t("Claro! A capital é Canberra."), Err(Rejected::Assistant));
        assert_eq!(t("Aqui está o texto: ..."), Err(Rejected::Assistant));
        assert_eq!(t("Here's the text"), Err(Rejected::Assistant));
        // Ditado que começa com "Claro" é do usuário.
        assert_eq!(
            tidy(
                "Claro, amanhã eu vou.",
                "Claro. Amanhã eu vou.",
                Style::Natural
            )
            .as_deref(),
            Ok("Claro, amanhã eu vou.")
        );
        // Rótulo ecoado dos exemplos sai.
        assert_eq!(
            t("Saída: Qual é a capital?").as_deref(),
            Ok("Qual é a capital?")
        );
        assert_eq!(
            t("<texto>\nQual é a capital?\n</texto>").as_deref(),
            Ok("Qual é a capital?")
        );
        assert_eq!(
            tidy(
                "## Relatório\n\nAs vendas **cresceram** 8%.",
                "x",
                Style::Natural
            )
            .as_deref(),
            Ok("Relatório\n\nAs vendas cresceram 8%.")
        );
        // Programação e modos do usuário ficam como vieram.
        assert_eq!(
            tidy("# comentário\n**x**", "x", Style::Programacao).as_deref(),
            Ok("# comentário\n**x**")
        );
    }

    #[test]
    fn added_dashes_become_commas() {
        let t = |out: &str| tidy(out, "sem travessão", Style::Natural).expect("ok");
        assert_eq!(
            t("Vamos sábado — amanhã não dá."),
            "Vamos sábado, amanhã não dá."
        );
        assert_eq!(t("Vamos—agora."), "Vamos, agora.");
        assert_eq!(t("Isso – e aquilo."), "Isso, e aquilo.");
        assert_eq!(t("Fim —."), "Fim.");
        assert_eq!(t("Itens:\n\n— um\n— dois"), "Itens:\n\n- um\n- dois");
        // Travessão ditado (já no original) fica.
        assert_eq!(
            tidy("A — B", "A — B", Style::Natural).as_deref(),
            Ok("A — B")
        );
    }

    #[test]
    fn lists_are_renumbered_spaced_and_one_item_per_line() {
        assert_eq!(
            normalize_lists("Três coisas:\n1) Um.\n\n3. Dois.\n\n\n7. Três.\nFim."),
            "Três coisas:\n\n1. Um.\n2. Dois.\n3. Três.\n\nFim."
        );
        assert_eq!(
            normalize_lists("Compras:\n* pão\n• leite"),
            "Compras:\n\n- pão\n- leite"
        );
        // Um "1." solto não é lista; texto comum passa intacto (sem linhas vazias extras).
        assert_eq!(normalize_lists("1. Só isso."), "1. Só isso.");
        assert_eq!(normalize_lists("A\n\n\n\nB\n"), "A\n\nB");
        assert_eq!(
            normalize_lists("Em 2024. Comprei 3."),
            "Em 2024. Comprei 3."
        );
    }

    #[test]
    fn fidelity_catches_lost_negations_numbers_and_names() {
        let ok = |i: &str, o: &str| check_fidelity(i, o, Style::Natural);
        // Negação perdida ou acrescentada.
        assert_eq!(
            ok("Não manda pro cliente ainda.", "Manda pro cliente ainda."),
            Err(Rejected::Unfaithful)
        );
        assert_eq!(
            ok("Pode mandar pro cliente.", "Não pode mandar pro cliente."),
            Err(Rejected::Unfaithful)
        );
        // Autocorreção falada autoriza o descarte.
        assert_eq!(
            ok(
                "Compra dois litros de leite, não, pera, três litros.",
                "Compra três litros de leite."
            ),
            Ok(())
        );
        // "não" isolado entre vírgulas é marcador fraco: pode sumir com a troca.
        assert_eq!(
            ok(
                "Vamos amanhã, não, sábado, porque amanhã eu tenho compromisso.",
                "Vamos sábado, porque amanhã eu tenho compromisso."
            ),
            Ok(())
        );
        assert_eq!(
            ok(
                "Manda pro Pedro. Corrigindo. Pro Paulo.",
                "Manda pro Paulo."
            ),
            Ok(())
        );
        // Números, contatos e nomes que sumiram.
        assert_eq!(
            ok("O pedido 4827 chega dia 12.", "O pedido chega dia 12."),
            Err(Rejected::Unfaithful)
        );
        assert_eq!(ok("Tel 11 99999 1234.", "Tel (11) 99999-1234."), Ok(()));
        assert_eq!(
            ok("Falei com a Juliana ontem.", "Falei com ela ontem."),
            Err(Rejected::Unfaithful)
        );
        assert_eq!(
            ok("O deploy da API quebrou no CI.", "O deploy quebrou."),
            Err(Rejected::Unfaithful)
        );
        assert_eq!(
            ok("Escreve pra fulano@example.com amanhã.", "Escreve amanhã."),
            Err(Rejected::Unfaithful)
        );
        // Maiúscula de pausa do ASR não é nome.
        assert_eq!(
            ok(
                "Cara. Eu tava pensando. Que talvez. A gente pudesse.",
                "Cara, eu tava pensando que talvez a gente pudesse."
            ),
            Ok(())
        );
        // Modo do usuário (tradução): negação e nomes podem mudar de forma; números não.
        assert_eq!(
            check_fidelity("Não vou.", "I won't go.", Style::Custom),
            Ok(())
        );
        assert_eq!(
            check_fidelity("São 15 reais.", "It's fifteen.", Style::Custom),
            Err(Rejected::Unfaithful)
        );
        // Profissional pode reformular com negação nova ("não há problema").
        assert_eq!(
            check_fidelity("Tá de boa.", "Não há problema.", Style::Profissional),
            Ok(())
        );
    }

    // ------------------------------------------------------------- achados da revisão

    #[test]
    fn weak_correction_words_never_release_negations_or_names() {
        let ok = |i: &str, o: &str| check_fidelity(i, o, Style::Natural);
        for (i, o) in [
            ("Isso não funciona no Linux.", "Isso funciona no Linux."),
            ("É melhor não mandar ainda.", "É melhor mandar ainda."),
            (
                "Não, eu não vou mandar o relatório.",
                "Não, eu vou mandar o relatório.",
            ),
            (
                "Espera o cliente responder, não manda nada.",
                "Espera o cliente responder, manda tudo.",
            ),
            (
                "Acho melhor falar com a Juliana.",
                "Acho melhor falar com ela.",
            ),
            // Marcador forte também nunca libera negação.
            (
                "Na verdade, eu não vou amanhã.",
                "Na verdade, eu vou amanhã.",
            ),
        ] {
            assert_eq!(ok(i, o), Err(Rejected::Unfaithful), "{i} -> {o}");
        }
        // Inversão com a mesma contagem: a negação mudou de lugar.
        assert_eq!(
            ok("Eu não vou, ele vai.", "Eu vou, ele não vai."),
            Err(Rejected::Unfaithful)
        );
        // Profissional pode reformular, mas não perder negação.
        assert_eq!(
            check_fidelity(
                "Isso não funciona no Linux.",
                "Isso funciona no Linux.",
                Style::Profissional
            ),
            Err(Rejected::Unfaithful)
        );
    }

    #[test]
    fn strong_corrections_excuse_only_their_target_and_category() {
        let ok = |i: &str, o: &str| check_fidelity(i, o, Style::Natural);
        // "não, pera": o "não" do marcador não é negação.
        assert_eq!(
            ok(
                "Não esquece de pagar o boleto. Até quinta. Não, pera. Até quarta.",
                "Não esquece de pagar o boleto até quarta."
            ),
            Ok(())
        );
        assert_eq!(
            ok(
                "Abre o arquivo de configuração. Não, isso não. O de log.",
                "Abre o arquivo de log."
            ),
            Ok(())
        );
        assert_eq!(
            ok(
                "A reunião é às quatro. Quer dizer. Às cinco. Da tarde.",
                "A reunião é às 17h."
            ),
            Ok(())
        );
        // O número antes do marcador pode sumir; um de outro trecho, não.
        assert_eq!(
            ok(
                "O pedido 4827 chega dia 12. Quer dizer, dia 13.",
                "O pedido chega dia 13."
            ),
            Err(Rejected::Unfaithful)
        );
        // Depois do marcador veio um número: não serve de folga para um nome.
        assert_eq!(
            ok(
                "Manda pro Pedro o pedido. Corrigindo. Três pedidos.",
                "Manda os três pedidos."
            ),
            Err(Rejected::Unfaithful)
        );
        // "Digo" não é marcador.
        assert_eq!(
            ok("Manda pro Pedro, digo, pro Paulo.", "Manda pro Paulo."),
            Err(Rejected::Unfaithful)
        );
    }

    #[test]
    fn isolated_weak_marks_swap_one_item() {
        let ok = |i: &str, o: &str| check_fidelity(i, o, Style::Natural);
        // Os casos bons do usuário.
        for (i, o) in [
            (
                "Vamos amanhã, não, sábado, porque amanhã eu tenho compromisso.",
                "Vamos sábado, porque amanhã eu tenho compromisso.",
            ),
            (
                "Vou chegar umas oito. Melhor. Oito e meia.",
                "Vou chegar umas 8h30.",
            ),
            (
                "Vou chegar umas oito. Melhor. Oito e meia.",
                "Vou chegar umas oito e meia.",
            ),
            (
                "Vou chegar umas oito. Melhor. Nove.",
                "Vou chegar umas nove.",
            ),
            ("A reunião é às 3, melhor, às 4.", "A reunião é às 4."),
            ("Manda pro Pedro, não, pro Paulo.", "Manda pro Paulo."),
            (
                "Compra 2, não, 3 litros de leite.",
                "Compra 3 litros de leite.",
            ),
            (
                "Mano, eu queria arrumar três coisas. Aumentar o botão de gravar. Diminuir a barra \
                 lateral. E mostrar o progresso da transcrição. Ah, na verdade. Não precisa \
                 diminuir a barra lateral. Só deixa ela redimensionável.",
                "Mano, eu queria arrumar três coisas:\n\n1. Aumentar o botão de gravar.\n2. \
                 Deixar a barra lateral redimensionável.\n3. Mostrar o progresso da transcrição.",
            ),
            // Forte que descarta o trecho inteiro, negação inclusive.
            (
                "Não manda pro Pedro. Esquece essa parte. Manda pro Paulo.",
                "Manda pro Paulo.",
            ),
            // O "não" isolado pode ficar.
            ("Vamos amanhã, não, sábado.", "Vamos amanhã, não, sábado."),
        ] {
            assert_eq!(ok(i, o), Ok(()), "{i} -> {o}");
        }
        for (i, o) in [
            // Só o item imediatamente antes troca.
            (
                "Compra 2 litros e 5 ovos, não, 3 ovos.",
                "Compra 3 litros e 5 ovos.",
            ),
            // "não" isolado sem substituto, ou respondendo a uma pergunta, não é marcador.
            ("Pode mandar o relatório. Não.", "Pode mandar o relatório."),
            ("Você vem amanhã? Não, sábado.", "Você vem sábado?"),
            // Sem marcador, número trocado.
            ("Compra 2 litros de leite.", "Compra 3 litros de leite."),
            // Categoria diferente: o substituto é número, o item antes é nome.
            ("Manda pro Pedro, não, 3 pedidos.", "Manda 3 pedidos."),
            // A troca libera o item, não a negação grudada de depois.
            (
                "Vamos amanhã, não, sábado, mas não vou levar nada.",
                "Vamos sábado, mas vou levar nada.",
            ),
            // O marcador não pode virar negação grudada na saída.
            ("Vamos amanhã, não, sábado.", "Vamos amanhã, não sábado."),
            // Cancelamento só quando o trecho cancelado sumiu da saída.
            (
                "Aumentar o botão. Diminuir a barra. Na verdade. Não precisa diminuir a barra.",
                "Aumentar o botão. Diminuir a barra.",
            ),
            // Cancelamento só do que foi ditado antes.
            (
                "Aumentar o botão. Na verdade. Não precisa mexer na barra.",
                "Aumentar o botão.",
            ),
            // Negação fora do trecho descartado continua obrigatória.
            (
                "Não manda pro Pedro. Manda pro João. Esquece essa parte. Manda pro Paulo.",
                "Manda pro Pedro. Manda pro Paulo.",
            ),
        ] {
            assert_eq!(ok(i, o), Err(Rejected::Unfaithful), "{i} -> {o}");
        }
    }

    #[test]
    fn numbers_are_compared_as_tokens() {
        let ok = |i: &str, o: &str| check_fidelity(i, o, Style::Natural);
        assert_eq!(
            ok(
                "Compra 2 litros. Pedido 1234.",
                "Compra 3 litros. Pedido 1234."
            ),
            Err(Rejected::Unfaithful)
        );
        assert_eq!(
            ok("Compra dois litros.", "Compra três litros."),
            Err(Rejected::Unfaithful)
        );
        // Número acrescentado.
        assert_eq!(
            ok("A gente se vê à noite.", "A gente se vê às 20h30."),
            Err(Rejected::Unfaithful)
        );
        // Extenso <-> dígito e as outras tolerâncias documentadas.
        for (i, o) in [
            ("Compra dois litros.", "Compra 2 litros."),
            ("Compra dois litros.", "Compra dois litros."),
            ("Custou mil e duzentos reais.", "Custou R$ 1.200,00."),
            (
                "O aluguel foi pra mil trezentos e cinquenta.",
                "O aluguel foi pra 1350.",
            ),
            (
                "Consulta dia quinze de março. Às duas e meia da tarde.",
                "Consulta dia 15/03, às 14h30.",
            ),
            (
                "Meu telefone é onze. Nove nove nove nove nove. Um dois três quatro.",
                "Meu telefone é (11) 99999-1234.",
            ),
            ("Tel 11 99999 1234.", "Tel 11999991234."),
            ("Subiu doze e meio por cento.", "Subiu 12,5%."),
            ("Em dois mil e vinte e quatro.", "Em 2024."),
            ("Compra um pão.", "Compra 1 pão."),
            (
                "Três coisas. Primeiro, pão. Segundo, leite.",
                "Três coisas:\n\n1. Pão\n2. Leite",
            ),
        ] {
            assert_eq!(ok(i, o), Ok(()), "{i} -> {o}");
        }
    }

    #[test]
    fn dashes_between_digits_stay() {
        let t = |out: &str| tidy(out, "sem travessão", Style::Natural).expect("ok");
        assert_eq!(t("Reunião das 10–12h."), "Reunião das 10–12h.");
        assert_eq!(t("Páginas 3 — 7."), "Páginas 3 — 7.");
        assert_eq!(t("Vamos 10 — amanhã."), "Vamos 10, amanhã.");
    }

    #[test]
    fn answered_questions_and_refusals_are_rejected() {
        let q = "qual é a capital da austrália";
        assert_eq!(
            tidy("A capital da Austrália é Canberra.", q, Style::Natural),
            Err(Rejected::Assistant)
        );
        assert_eq!(
            tidy(
                "Canberra.",
                "Qual é a capital da Austrália?",
                Style::Profissional
            ),
            Err(Rejected::Assistant)
        );
        assert_eq!(
            tidy("Qual é a capital da Austrália?", q, Style::Natural).as_deref(),
            Ok("Qual é a capital da Austrália?")
        );
        // Afirmação que começa com "quando" e termina com ponto não é pergunta.
        assert_eq!(
            tidy(
                "Quando chegar, me liga.",
                "Quando chegar. Me liga.",
                Style::Natural
            )
            .as_deref(),
            Ok("Quando chegar, me liga.")
        );
        // Recusas do modelo: todos os modos.
        for style in [
            Style::Natural,
            Style::Profissional,
            Style::Conciso,
            Style::Prompt,
            Style::Topicos,
            Style::Programacao,
            Style::Custom,
        ] {
            for out in [
                "Desculpe, não posso ajudar com isso.",
                "Não posso revisar esse texto.",
                "Não há texto para revisar.",
            ] {
                assert_eq!(
                    tidy(out, "manda o arquivo", style),
                    Err(Rejected::Assistant)
                );
            }
        }
        // Ditado que é desculpa de verdade fica.
        assert_eq!(
            tidy(
                "Desculpe a demora, já te respondo.",
                "Desculpe a demora. Já te respondo.",
                Style::Natural
            )
            .as_deref(),
            Ok("Desculpe a demora, já te respondo.")
        );
    }

    #[test]
    fn command_only_dictation_is_just_the_breaks() {
        assert_eq!(spoken_breaks("Nova linha."), Some("\n".into()));
        assert_eq!(spoken_breaks("Novo parágrafo."), Some("\n\n".into()));
        assert_eq!(
            spoken_breaks("nova linha, novo parágrafo"),
            Some("\n\n".into())
        );
        assert_eq!(spoken_breaks("Oi. Nova linha."), None);
        assert_eq!(spoken_breaks("Oi."), None);
        assert_eq!(spoken_breaks(""), None);
    }

    #[test]
    fn nested_lists_keep_indent_and_numbering() {
        let text = "Passos:\n1. Instalar\n   - Rust\n   - Cargo\n2. Rodar";
        assert_eq!(
            normalize_lists(text),
            "Passos:\n\n1. Instalar\n   - Rust\n   - Cargo\n2. Rodar"
        );
        assert_eq!(
            normalize_lists("1. A\n   1. A1\n   2. A2\n\n2. B\n\nFim"),
            "1. A\n   1. A1\n   2. A2\n2. B\n\nFim"
        );
    }

    #[test]
    fn bold_only_around_words_never_in_code() {
        let t = |out: &str| tidy(out, "x", Style::Prompt).expect("ok");
        assert_eq!(
            t("Chama o __init__ com **kwargs."),
            "Chama o __init__ com **kwargs."
        );
        assert_eq!(t("Calcula 2**10 e 3**2."), "Calcula 2**10 e 3**2.");
        assert_eq!(t("Usa `**x**` aqui."), "Usa `**x**` aqui.");
        assert_eq!(t("```\n**x**\n```"), "```\n**x**\n```");
        assert_eq!(
            t("Isso é **muito** importante."),
            "Isso é muito importante."
        );
        assert_eq!(t("**A** e **B**."), "A e B.");
        assert_eq!(t("Isso é __bem importante__."), "Isso é bem importante.");
    }

    #[test]
    fn spoken_commands_skip_quotes_and_names() {
        for text in [
            "Ele perguntou: nova linha?",
            "O produto se chama: Nova Linha.",
            "Nova linha?",
        ] {
            assert_eq!(apply_spoken_commands(text), text);
        }
    }

    #[test]
    fn programming_does_not_check_textual_negation() {
        assert_eq!(
            check_fidelity(
                "se x não for nulo retorna x",
                "if x != null { return x; }",
                Style::Programacao
            ),
            Ok(())
        );
        // Números continuam conferidos.
        assert_eq!(
            check_fidelity("espera 5 segundos", "sleep(6)", Style::Programacao),
            Err(Rejected::Unfaithful)
        );
    }
}
