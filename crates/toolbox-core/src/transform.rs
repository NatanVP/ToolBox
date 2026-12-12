//! Ferramentas de texto e desenvolvimento sem IA (Fase 3, Task 2).
//!
//! Funções **puras**: recebem o texto selecionado e devolvem o resultado, sem tocar em clipboard,
//! teclado ou arquivos. Quem lê a seleção e cola o resultado é a plataforma
//! (`toolbox_linux::selection`), numa thread de trabalho. Os únicos acessos ao sistema são o
//! relógio ([`Options::system`]) e o CSPRNG do sistema operacional (senha e UUID, por
//! `getrandom`); ambos portáveis.
//!
//! As mensagens de erro dizem **onde** está o problema (linha, coluna, posição), nunca o conteúdo:
//! elas podem ir para a bandeja e para o log.

use std::fmt::{self, Write as _};

use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// Maior entrada aceita, em bytes. Seleções maiores são quase sempre engano, e o YAML e o QR
/// ficariam lentos. Com 1 MiB, o pico das operações de linha e de árvore (Vec por linha,
/// árvore Json + Yaml) fica perto de 60 MB; com 4 MiB passava de 200 MB. É o mesmo limite
/// da seleção (Task 1).
pub const MAX_INPUT: usize = 1024 * 1024;
/// Maior resultado de texto, em bytes. Indentação (JSON/YAML formatados com aninhamento fundo)
/// e aliases de YAML multiplicam a entrada: sem teto, 4 MiB viram centenas de MiB no daemon.
pub const MAX_OUTPUT: usize = 16 * 1024 * 1024;

/// Profundidade máxima de aninhamento aceita nas operações de JSON. O `serde_json` com
/// `IgnoredAny` não limita a profundidade, e a indentação de `JsonFormat` cresce com o
/// quadrado dela: `[` × 1 000 000 viraria terabytes de saída.
pub(crate) const MAX_JSON_DEPTH: usize = 128;
/// Comprimento padrão da senha gerada.
pub const PASSWORD_DEFAULT: u32 = 20;
/// Faixa aceita para o comprimento da senha.
pub const PASSWORD_RANGE: std::ops::RangeInclusive<u32> = 8..=128;
/// Nós que um YAML pode ter depois de expandir âncoras e aliases (contra "billion laughs").
const YAML_MAX_NODES: u64 = 1_000_000;
/// Pixels por módulo do QR code.
const QR_SCALE: usize = 8;
/// Margem obrigatória do QR, em módulos.
const QR_QUIET: usize = 4;

/// Transformação disponível. Em TOML: `op = "snake_case"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransformOp {
    /// MAIÚSCULAS.
    Upper,
    /// minúsculas.
    Lower,
    /// Título em pt-BR: artigos, preposições e conjunções curtas ficam minúsculos.
    Title,
    CamelCase,
    PascalCase,
    SnakeCase,
    KebabCase,
    ConstantCase,
    /// Ordena linhas (A→Z) com ordem pt-BR simples: acentos e caixa só desempatam.
    SortLines,
    /// Ordena linhas de Z→A.
    SortLinesDesc,
    /// Remove linhas repetidas, mantendo a primeira ocorrência.
    DedupeLines,
    ReverseLines,
    /// Remove linhas vazias ou só com espaços.
    RemoveEmptyLines,
    /// Conta palavras, caracteres e linhas: vira um aviso, não substitui a seleção.
    Count,
    JsonFormat,
    JsonMinify,
    YamlToJson,
    JsonToYaml,
    Base64Encode,
    Base64Decode,
    UrlEncode,
    UrlDecode,
    Sha256,
    Sha1,
    Md5,
    /// UUID v4 (gerado, sem entrada).
    Uuid,
    /// Senha aleatória (gerada, sem entrada); comprimento em `length`.
    Password,
    /// Unix (segundos ou milissegundos) → ISO 8601 no fuso local.
    UnixToDate,
    /// Unix → data por extenso em pt-BR.
    UnixToText,
    /// ISO 8601 ou `dd/mm/aaaa hh:mm[:ss]` → Unix em segundos.
    DateToUnix,
    /// Hora atual em Unix (gerada, sem entrada).
    NowUnix,
    /// Hora atual em ISO 8601 (gerada, sem entrada).
    NowIso,
    /// QR code do texto ou URL, como imagem PNG.
    QrCode,
}

impl TransformOp {
    /// Todas as operações, na ordem de declaração.
    pub const ALL: [TransformOp; 33] = [
        TransformOp::Upper,
        TransformOp::Lower,
        TransformOp::Title,
        TransformOp::CamelCase,
        TransformOp::PascalCase,
        TransformOp::SnakeCase,
        TransformOp::KebabCase,
        TransformOp::ConstantCase,
        TransformOp::SortLines,
        TransformOp::SortLinesDesc,
        TransformOp::DedupeLines,
        TransformOp::ReverseLines,
        TransformOp::RemoveEmptyLines,
        TransformOp::Count,
        TransformOp::JsonFormat,
        TransformOp::JsonMinify,
        TransformOp::YamlToJson,
        TransformOp::JsonToYaml,
        TransformOp::Base64Encode,
        TransformOp::Base64Decode,
        TransformOp::UrlEncode,
        TransformOp::UrlDecode,
        TransformOp::Sha256,
        TransformOp::Sha1,
        TransformOp::Md5,
        TransformOp::Uuid,
        TransformOp::Password,
        TransformOp::UnixToDate,
        TransformOp::UnixToText,
        TransformOp::DateToUnix,
        TransformOp::NowUnix,
        TransformOp::NowIso,
        TransformOp::QrCode,
    ];

    /// Id usado no TOML e nos logs (nunca o conteúdo).
    pub fn as_str(self) -> &'static str {
        match self {
            TransformOp::Upper => "upper",
            TransformOp::Lower => "lower",
            TransformOp::Title => "title",
            TransformOp::CamelCase => "camel_case",
            TransformOp::PascalCase => "pascal_case",
            TransformOp::SnakeCase => "snake_case",
            TransformOp::KebabCase => "kebab_case",
            TransformOp::ConstantCase => "constant_case",
            TransformOp::SortLines => "sort_lines",
            TransformOp::SortLinesDesc => "sort_lines_desc",
            TransformOp::DedupeLines => "dedupe_lines",
            TransformOp::ReverseLines => "reverse_lines",
            TransformOp::RemoveEmptyLines => "remove_empty_lines",
            TransformOp::Count => "count",
            TransformOp::JsonFormat => "json_format",
            TransformOp::JsonMinify => "json_minify",
            TransformOp::YamlToJson => "yaml_to_json",
            TransformOp::JsonToYaml => "json_to_yaml",
            TransformOp::Base64Encode => "base64_encode",
            TransformOp::Base64Decode => "base64_decode",
            TransformOp::UrlEncode => "url_encode",
            TransformOp::UrlDecode => "url_decode",
            TransformOp::Sha256 => "sha256",
            TransformOp::Sha1 => "sha1",
            TransformOp::Md5 => "md5",
            TransformOp::Uuid => "uuid",
            TransformOp::Password => "password",
            TransformOp::UnixToDate => "unix_to_date",
            TransformOp::UnixToText => "unix_to_text",
            TransformOp::DateToUnix => "date_to_unix",
            TransformOp::NowUnix => "now_unix",
            TransformOp::NowIso => "now_iso",
            TransformOp::QrCode => "qr_code",
        }
    }

    /// Nome curto em pt-BR, para avisos e rótulos de menu.
    pub fn label(self) -> &'static str {
        match self {
            TransformOp::Upper => "MAIÚSCULAS",
            TransformOp::Lower => "minúsculas",
            TransformOp::Title => "Título",
            TransformOp::CamelCase => "camelCase",
            TransformOp::PascalCase => "PascalCase",
            TransformOp::SnakeCase => "snake_case",
            TransformOp::KebabCase => "kebab-case",
            TransformOp::ConstantCase => "CONSTANT_CASE",
            TransformOp::SortLines => "Ordenar linhas",
            TransformOp::SortLinesDesc => "Ordenar linhas (Z→A)",
            TransformOp::DedupeLines => "Remover linhas repetidas",
            TransformOp::ReverseLines => "Inverter linhas",
            TransformOp::RemoveEmptyLines => "Remover linhas vazias",
            TransformOp::Count => "Contar",
            TransformOp::JsonFormat => "Formatar JSON",
            TransformOp::JsonMinify => "Minificar JSON",
            TransformOp::YamlToJson => "YAML → JSON",
            TransformOp::JsonToYaml => "JSON → YAML",
            TransformOp::Base64Encode => "Codificar Base64",
            TransformOp::Base64Decode => "Decodificar Base64",
            TransformOp::UrlEncode => "Codificar URL",
            TransformOp::UrlDecode => "Decodificar URL",
            TransformOp::Sha256 => "SHA-256",
            TransformOp::Sha1 => "SHA-1",
            TransformOp::Md5 => "MD5",
            TransformOp::Uuid => "UUID",
            TransformOp::Password => "Senha",
            TransformOp::UnixToDate => "Unix → data ISO",
            TransformOp::UnixToText => "Unix → data por extenso",
            TransformOp::DateToUnix => "Data → Unix",
            TransformOp::NowUnix => "Agora (Unix)",
            TransformOp::NowIso => "Agora (ISO)",
            TransformOp::QrCode => "QR code",
        }
    }

    /// `false` para as operações que geram o resultado sem entrada (colam no cursor).
    pub fn needs_input(self) -> bool {
        !matches!(
            self,
            TransformOp::Uuid | TransformOp::Password | TransformOp::NowUnix | TransformOp::NowIso
        )
    }

    /// `true` se a operação aceita o parâmetro `length`.
    pub fn takes_length(self) -> bool {
        self == TransformOp::Password
    }
}

impl fmt::Display for TransformOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Resultado de uma transformação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransformOutput {
    /// Substitui a seleção (ou é colado no cursor, nas operações sem entrada).
    Text(String),
    /// Só informa (ex.: contagem): a seleção fica como está.
    Notice(String),
    /// Imagem PNG para o clipboard (`image/png`).
    Image(Vec<u8>),
}

/// Falha de uma transformação. As mensagens nunca trazem o texto do usuário.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransformError {
    /// A operação precisa de texto selecionado.
    Empty,
    /// Entrada maior que [`MAX_INPUT`].
    TooLarge,
    /// Resultado maior que [`MAX_OUTPUT`] (indentação fundo demais ou aliases de YAML).
    OutputTooLarge,
    /// Entrada inválida para a operação; a mensagem diz onde.
    Invalid(String),
    /// Parâmetro inválido (ex.: comprimento de senha fora da faixa).
    Param(String),
    /// O CSPRNG do sistema falhou.
    Random,
    /// Falha ao montar a imagem.
    Image,
}

impl fmt::Display for TransformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransformError::Empty => f.write_str("nada selecionado"),
            TransformError::TooLarge => write!(
                f,
                "seleção grande demais (máximo de {} MiB)",
                MAX_INPUT / (1024 * 1024)
            ),
            TransformError::OutputTooLarge => write!(
                f,
                "resultado grande demais (máximo de {} MiB)",
                MAX_OUTPUT / (1024 * 1024)
            ),
            TransformError::Invalid(m) | TransformError::Param(m) => f.write_str(m),
            TransformError::Random => f.write_str("gerador aleatório do sistema indisponível"),
            TransformError::Image => f.write_str("falha ao gerar a imagem"),
        }
    }
}

impl std::error::Error for TransformError {}

fn invalid(msg: impl Into<String>) -> TransformError {
    TransformError::Invalid(msg.into())
}

/// Parâmetros e ambiente de uma transformação.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Comprimento da senha; `None` = [`PASSWORD_DEFAULT`].
    pub length: Option<u32>,
    /// Agora, em segundos Unix (para `now_*`).
    pub now: i64,
    /// Deslocamento do fuso local em segundos para um instante Unix (ex.: -10800 em Brasília).
    /// O núcleo não conhece o fuso: a plataforma passa a função (no Linux, `localtime_r`).
    pub utc_offset: fn(i64) -> i32,
}

impl Options {
    /// Relógio do sistema, fuso UTC e senha no comprimento padrão.
    pub fn system() -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        Options {
            length: None,
            now,
            utc_offset: utc,
        }
    }
}

/// Fuso UTC.
pub fn utc(_unix: i64) -> i32 {
    0
}

/// Aplica `op` a `input` com [`Options::system`] (UTC).
pub fn apply(op: TransformOp, input: &str) -> Result<TransformOutput, TransformError> {
    apply_with(op, input, &Options::system())
}

/// Aplica `op` a `input`. As operações sem entrada ([`TransformOp::needs_input`]) ignoram `input`.
pub fn apply_with(
    op: TransformOp,
    input: &str,
    opts: &Options,
) -> Result<TransformOutput, TransformError> {
    if op.needs_input() {
        if input.is_empty() {
            return Err(TransformError::Empty);
        }
        if input.len() > MAX_INPUT {
            return Err(TransformError::TooLarge);
        }
    }
    let text = |s: String| Ok(TransformOutput::Text(s));
    match op {
        TransformOp::Upper => text(input.to_uppercase()),
        TransformOp::Lower => text(input.to_lowercase()),
        TransformOp::Title => text(title_case(input)),
        TransformOp::CamelCase => text(per_line(input, |w| join_case(w, Case::Camel))),
        TransformOp::PascalCase => text(per_line(input, |w| join_case(w, Case::Pascal))),
        TransformOp::SnakeCase => text(per_line(input, |w| join_case(w, Case::Snake))),
        TransformOp::KebabCase => text(per_line(input, |w| join_case(w, Case::Kebab))),
        TransformOp::ConstantCase => text(per_line(input, |w| join_case(w, Case::Constant))),
        TransformOp::SortLines => text(map_lines(input, |l| sort_content(l, collate))),
        TransformOp::SortLinesDesc => {
            text(map_lines(input, |l| sort_content(l, |a, b| collate(b, a))))
        }
        TransformOp::DedupeLines => text(map_lines(input, |l| {
            let mut seen = std::collections::HashSet::new();
            l.retain(|x| seen.insert(*x));
        })),
        TransformOp::ReverseLines => text(map_lines(input, |l| l.reverse())),
        TransformOp::RemoveEmptyLines => {
            text(map_lines(input, |l| l.retain(|x| !x.trim().is_empty())))
        }
        TransformOp::Count => Ok(TransformOutput::Notice(count(input))),
        TransformOp::JsonFormat => json_reformat(input, true).and_then(text),
        TransformOp::JsonMinify => json_reformat(input, false).and_then(text),
        TransformOp::YamlToJson => yaml_to_json(input).and_then(text),
        TransformOp::JsonToYaml => json_to_yaml(input).and_then(text),
        TransformOp::Base64Encode => {
            text(base64::engine::general_purpose::STANDARD.encode(input.as_bytes()))
        }
        TransformOp::Base64Decode => base64_decode(input).and_then(text),
        TransformOp::UrlEncode => text(url_encode(input)),
        TransformOp::UrlDecode => url_decode(input).and_then(text),
        TransformOp::Sha256 => text(hex_digest::<sha2::Sha256>(input)),
        TransformOp::Sha1 => text(hex_digest::<sha1::Sha1>(input)),
        TransformOp::Md5 => text(hex_digest::<md5::Md5>(input)),
        TransformOp::Uuid => uuid_v4().and_then(text),
        TransformOp::Password => password(opts.length.unwrap_or(PASSWORD_DEFAULT)).and_then(text),
        TransformOp::UnixToDate => {
            let (secs, millis) = parse_unix(input)?;
            text(format_iso(secs, millis, (opts.utc_offset)(secs))?)
        }
        TransformOp::UnixToText => {
            let (secs, _) = parse_unix(input)?;
            text(format_long(secs, (opts.utc_offset)(secs))?)
        }
        TransformOp::DateToUnix => parse_date(input, opts.utc_offset)
            .map(|s| s.to_string())
            .and_then(text),
        TransformOp::NowUnix => text(opts.now.to_string()),
        TransformOp::NowIso => text(format_iso(opts.now, None, (opts.utc_offset)(opts.now))?),
        TransformOp::QrCode => qr_png(input).map(TransformOutput::Image),
    }
}

// ---------------------------------------------------------------------------------------------
// Linhas

/// Linhas sem o terminador, o terminador usado (`\r\n` se aparecer, senão `\n`) e se o texto
/// terminava com quebra de linha.
pub(crate) fn split_lines(s: &str) -> (Vec<&str>, &'static str, bool) {
    let eol = if s.contains("\r\n") { "\r\n" } else { "\n" };
    let trailing = s.ends_with('\n');
    let body = s.strip_suffix('\n').unwrap_or(s);
    let lines = body
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    (lines, eol, trailing)
}

pub(crate) fn join_lines(lines: &[&str], eol: &str, trailing: bool) -> String {
    let mut out = lines.join(eol);
    if trailing && !lines.is_empty() {
        out.push_str(eol);
    }
    out
}

/// Ordena só as linhas com conteúdo. As linhas em branco do meio somem (ordenadas, iriam
/// todas para o topo); as das bordas da seleção (antes da primeira e depois da última linha
/// com conteúdo) ficam onde estavam. Só linhas em branco: nada muda.
pub(crate) fn sort_content(lines: &mut Vec<&str>, cmp: impl Fn(&str, &str) -> std::cmp::Ordering) {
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
    body.sort_by(|a, b| cmp(a, b));
    lines.splice(first..=last, body);
}

/// Reorganiza as linhas, preservando o terminador e a quebra final.
fn map_lines(s: &str, f: impl FnOnce(&mut Vec<&str>)) -> String {
    let (mut lines, eol, trailing) = split_lines(s);
    f(&mut lines);
    join_lines(&lines, eol, trailing)
}

/// Aplica `f` às palavras de cada linha, mantendo a indentação e as linhas vazias.
pub(crate) fn per_line(s: &str, f: impl Fn(&[String]) -> String) -> String {
    let (lines, eol, trailing) = split_lines(s);
    let out: Vec<String> = lines
        .iter()
        .map(|line| {
            let body = line.trim_start();
            let indent = &line[..line.len() - body.len()];
            let words = split_words(body);
            if words.is_empty() {
                (*line).to_owned()
            } else {
                format!("{indent}{}", f(&words))
            }
        })
        .collect();
    let refs: Vec<&str> = out.iter().map(String::as_str).collect();
    join_lines(&refs, eol, trailing)
}

/// Chave primária da ordenação pt-BR: minúsculas sem acento.
pub(crate) fn fold_char(c: char) -> char {
    let base = match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'a',
        'ç' | 'Ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => 'i',
        'ñ' | 'Ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => 'u',
        'ý' | 'ÿ' | 'Ý' => 'y',
        _ => c,
    };
    // Só minúscula de um caractere (o resto é raro em pt-BR e não muda a ordem relativa).
    let mut lower = base.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => base,
    }
}

/// Ordem pt-BR simples: letras sem acento e sem caixa primeiro; acentos e caixa só desempatam.
pub(crate) fn collate(a: &str, b: &str) -> std::cmp::Ordering {
    a.chars()
        .map(fold_char)
        .cmp(b.chars().map(fold_char))
        .then_with(|| {
            a.chars()
                .flat_map(char::to_lowercase)
                .cmp(b.chars().flat_map(char::to_lowercase))
        })
        .then_with(|| a.cmp(b))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// "15 linhas · 23 palavras · 240 caracteres": só números (vai para a pílula e a bandeja).
fn count(s: &str) -> String {
    let words = s.split_whitespace().count();
    let chars = s.chars().count();
    let lines = split_lines(s).0.len();
    format!(
        "{} · {} · {}",
        plural(lines, "linha", "linhas"),
        plural(words, "palavra", "palavras"),
        plural(chars, "caractere", "caracteres"),
    )
}

// ---------------------------------------------------------------------------------------------
// Caixa

/// Palavras que ficam minúsculas no meio de um título em pt-BR.
const TITLE_SMALL: &[&str] = &[
    "a", "à", "às", "ao", "aos", "as", "o", "os", "e", "ou", "nem", "mas", "de", "da", "das", "do",
    "dos", "em", "na", "nas", "no", "nos", "num", "numa", "por", "pela", "pelas", "pelo", "pelos",
    "para", "pra", "com", "sem", "sob", "um", "uma", "uns", "umas", "que", "se",
];

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first
            .to_uppercase()
            .chain(chars.flat_map(char::to_lowercase))
            .collect(),
        None => String::new(),
    }
}

/// Título pt-BR por linha. Siglas (palavras todas maiúsculas numa linha que também tem
/// minúsculas) são mantidas; uma linha inteira em maiúsculas é normalizada.
pub(crate) fn title_case(s: &str) -> String {
    let (lines, eol, trailing) = split_lines(s);
    let out: Vec<String> = lines.iter().map(|l| title_line(l)).collect();
    let refs: Vec<&str> = out.iter().map(String::as_str).collect();
    join_lines(&refs, eol, trailing)
}

fn title_line(line: &str) -> String {
    let keep_acronyms = line.chars().any(char::is_lowercase);
    let mut out = String::with_capacity(line.len());
    let mut first = true;
    // Separa preservando os espaços originais.
    let mut rest = line;
    while !rest.is_empty() {
        let ws = rest.len() - rest.trim_start().len();
        out.push_str(&rest[..ws]);
        rest = &rest[ws..];
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let word = &rest[..end];
        rest = &rest[end..];
        if word.is_empty() {
            continue;
        }
        let is_acronym = keep_acronyms
            && word.chars().filter(|c| c.is_alphabetic()).count() >= 2
            && !word.chars().any(char::is_lowercase);
        let titled = if is_acronym {
            word.to_owned()
        } else {
            // Partes com hífen: "bem-vindo" → "Bem-Vindo", "pé-de-moleque" → "Pé-de-Moleque".
            word.split('-')
                .enumerate()
                .map(|(i, part)| {
                    let lower = part.to_lowercase();
                    let small =
                        TITLE_SMALL.contains(&lower.trim_matches(|c: char| !c.is_alphanumeric()));
                    if small && !(first && i == 0) {
                        lower
                    } else {
                        capitalize_word(part)
                    }
                })
                .collect::<Vec<_>>()
                .join("-")
        };
        out.push_str(&titled);
        first = false;
    }
    out
}

/// Maiúscula na primeira letra (pulando pontuação inicial, como aspas e parênteses).
fn capitalize_word(word: &str) -> String {
    match word.find(char::is_alphanumeric) {
        Some(i) => format!("{}{}", &word[..i], capitalize(&word[i..])),
        None => word.to_owned(),
    }
}

/// Palavras de um identificador ou frase: separa em não-alfanuméricos, em `aB`, `1B` e no fim de
/// uma sigla (`HTTPServer` → `HTTP`, `Server`).
fn split_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if let Some(prev) = cur.chars().last() {
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            let boundary = c.is_uppercase()
                && (prev.is_lowercase()
                    || prev.is_numeric()
                    || (prev.is_uppercase() && next_lower));
            if boundary {
                words.push(std::mem::take(&mut cur));
            }
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

#[derive(Clone, Copy)]
pub(crate) enum Case {
    Camel,
    Pascal,
    Snake,
    Kebab,
    Constant,
}

pub(crate) fn join_case(words: &[String], case: Case) -> String {
    match case {
        Case::Camel => words
            .iter()
            .enumerate()
            .map(|(i, w)| {
                if i == 0 {
                    w.to_lowercase()
                } else {
                    capitalize(w)
                }
            })
            .collect(),
        Case::Pascal => words.iter().map(|w| capitalize(w)).collect(),
        Case::Snake => words
            .iter()
            .map(|w| w.to_lowercase())
            .collect::<Vec<_>>()
            .join("_"),
        Case::Kebab => words
            .iter()
            .map(|w| w.to_lowercase())
            .collect::<Vec<_>>()
            .join("-"),
        Case::Constant => words
            .iter()
            .map(|w| w.to_uppercase())
            .collect::<Vec<_>>()
            .join("_"),
    }
}

// ---------------------------------------------------------------------------------------------
// JSON e YAML

/// Linha e coluna (1-based, em caracteres) do byte `pos`.
pub(crate) fn line_col(s: &str, pos: usize) -> (usize, usize) {
    let before = s.get(..pos).unwrap_or(s);
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

/// Valida com o `serde_json`, que dá a linha e a coluna do erro.
pub(crate) fn json_validate(s: &str) -> Result<(), TransformError> {
    serde_json::from_str::<serde::de::IgnoredAny>(s)
        .map(|_| ())
        .map_err(|e| {
            let what = match e.classify() {
                serde_json::error::Category::Eof => "o texto acaba antes do fim do JSON",
                _ => "sintaxe",
            };
            invalid(format!(
                "JSON inválido na linha {}, coluna {} ({what})",
                e.line(),
                e.column()
            ))
        })
}

/// Reformata JSON já validado sem passar por um mapa: a ordem das chaves, os números e os
/// escapes das strings ficam exatamente como estavam.
fn json_reformat(s: &str, pretty: bool) -> Result<String, TransformError> {
    json_reformat_indent(s, pretty.then_some("  "))
}

/// Como [`json_reformat`], com a indentação dada (`None` = minificado).
pub(crate) fn json_reformat_indent(
    s: &str,
    indent: Option<&str>,
) -> Result<String, TransformError> {
    json_validate(s)?;
    let pretty = indent.is_some();
    let unit = indent.unwrap_or("");
    let mut out = String::with_capacity(s.len() + s.len() / 4);
    let mut depth = 0usize;
    let bytes = s.as_bytes();
    let mut i = 0;
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        for _ in 0..depth {
            out.push_str(unit);
        }
    };
    while i < bytes.len() {
        if out.len() > MAX_OUTPUT {
            return Err(TransformError::OutputTooLarge);
        }
        let c = bytes[i];
        match c {
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                out.push_str(&s[start..i.min(s.len())]);
                continue;
            }
            b'{' | b'[' => {
                // Vazio fica `{}`/`[]`.
                let close = if c == b'{' { b'}' } else { b']' };
                let mut j = i + 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if bytes.get(j) == Some(&close) {
                    out.push(c as char);
                    out.push(close as char);
                    i = j + 1;
                    continue;
                }
                out.push(c as char);
                depth += 1;
                if depth > MAX_JSON_DEPTH {
                    return Err(invalid("JSON aninhado demais"));
                }
                if pretty {
                    newline(&mut out, depth);
                }
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if pretty {
                    newline(&mut out, depth);
                }
                out.push(c as char);
            }
            b',' => {
                out.push(',');
                if pretty {
                    newline(&mut out, depth);
                }
            }
            b':' => out.push_str(if pretty { ": " } else { ":" }),
            c if c.is_ascii_whitespace() => {}
            _ => {
                let start = i;
                while i < bytes.len() && !b",:]}\" \t\r\n".contains(&bytes[i]) {
                    i += 1;
                }
                out.push_str(&s[start..i]);
                continue;
            }
        }
        i += 1;
    }
    Ok(out)
}

/// Árvore JSON com a ordem das chaves e o texto dos números preservados.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

/// Leitor recursivo de JSON **já validado** pelo `serde_json`.
struct JsonReader<'a> {
    s: &'a str,
    i: usize,
}

impl JsonReader<'_> {
    fn ws(&mut self) {
        while self
            .s
            .as_bytes()
            .get(self.i)
            .is_some_and(u8::is_ascii_whitespace)
        {
            self.i += 1;
        }
    }

    fn string(&mut self) -> Result<String, TransformError> {
        let b = self.s.as_bytes();
        let start = self.i;
        self.i += 1;
        while self.i < b.len() && b[self.i] != b'"' {
            self.i += if b[self.i] == b'\\' { 2 } else { 1 };
        }
        self.i += 1;
        let raw = self
            .s
            .get(start..self.i)
            .ok_or_else(|| invalid("JSON inválido"))?;
        serde_json::from_str::<String>(raw).map_err(|_| invalid("JSON inválido"))
    }

    fn value(&mut self, depth: usize) -> Result<Json, TransformError> {
        if depth > MAX_JSON_DEPTH {
            return Err(invalid("JSON aninhado demais"));
        }
        self.ws();
        let b = self.s.as_bytes();
        match b.get(self.i) {
            Some(b'"') => self.string().map(Json::String),
            Some(b'{') => {
                self.i += 1;
                let mut entries: Vec<(String, Json)> = Vec::new();
                // Chaves já vistas: a checagem de chave repetida não pode ser linear por
                // chave, senão um objeto de 50 mil chaves vira bilhões de comparações.
                let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
                loop {
                    self.ws();
                    match b.get(self.i) {
                        Some(b'}') => {
                            self.i += 1;
                            break;
                        }
                        Some(b',') => self.i += 1,
                        _ => {
                            let key_pos = self.i;
                            let key = self.string()?;
                            self.ws();
                            self.i += 1; // ':'
                            let v = self.value(depth + 1)?;
                            if !seen.insert(key.clone()) {
                                let (l, c) = line_col(self.s, key_pos);
                                return Err(invalid(format!(
                                    "JSON com chave repetida na linha {l}, coluna {c}"
                                )));
                            }
                            entries.push((key, v));
                        }
                    }
                }
                Ok(Json::Object(entries))
            }
            Some(b'[') => {
                self.i += 1;
                let mut items = Vec::new();
                loop {
                    self.ws();
                    match b.get(self.i) {
                        Some(b']') => {
                            self.i += 1;
                            break;
                        }
                        Some(b',') => self.i += 1,
                        Some(_) => items.push(self.value(depth + 1)?),
                        None => return Err(invalid("JSON inválido")),
                    }
                }
                Ok(Json::Array(items))
            }
            Some(_) => {
                let start = self.i;
                while self.i < b.len() && !b",]} \t\r\n".contains(&b[self.i]) {
                    self.i += 1;
                }
                match &self.s[start..self.i] {
                    "null" => Ok(Json::Null),
                    "true" => Ok(Json::Bool(true)),
                    "false" => Ok(Json::Bool(false)),
                    n => Ok(Json::Number(n.to_owned())),
                }
            }
            None => Err(invalid("JSON inválido")),
        }
    }
}

pub(crate) fn json_parse(s: &str) -> Result<Json, TransformError> {
    json_validate(s)?;
    JsonReader { s, i: 0 }.value(0)
}

pub(crate) fn json_to_yaml(s: &str) -> Result<String, TransformError> {
    use yaml_rust2::Yaml;
    fn to_yaml(j: Json) -> Yaml {
        match j {
            Json::Null => Yaml::Null,
            Json::Bool(b) => Yaml::Boolean(b),
            Json::Number(n) => n.parse::<i64>().map_or(Yaml::Real(n), Yaml::Integer),
            Json::String(s) => Yaml::String(s),
            Json::Array(a) => Yaml::Array(a.into_iter().map(to_yaml).collect()),
            Json::Object(o) => Yaml::Hash(
                o.into_iter()
                    .map(|(k, v)| (Yaml::String(k), to_yaml(v)))
                    .collect(),
            ),
        }
    }
    /// Limite superior do YAML emitido: indentação (2 por nível) e texto de cada nó.
    fn yaml_size(j: &Json, depth: usize) -> usize {
        let line = 2 * depth + 4;
        match j {
            Json::Null | Json::Bool(_) => line + 5,
            Json::Number(n) => line + n.len(),
            // Escapes (`\u0001`) podem sextuplicar um caractere de controle.
            Json::String(s) => line + 6 * s.len(),
            Json::Array(a) => a.iter().fold(line, |acc, v| {
                acc.saturating_add(line + yaml_size(v, depth + 1))
            }),
            Json::Object(o) => o.iter().fold(line, |acc, (k, v)| {
                acc.saturating_add(line + 6 * k.len() + yaml_size(v, depth + 1))
            }),
        }
    }
    let json = json_parse(s)?;
    if yaml_size(&json, 0) > MAX_OUTPUT {
        return Err(TransformError::OutputTooLarge);
    }
    let doc = to_yaml(json);
    let mut out = String::new();
    yaml_rust2::YamlEmitter::new(&mut out)
        .dump(&doc)
        .map_err(|_| invalid("não foi possível escrever o YAML"))?;
    let body = out
        .strip_prefix("---\n")
        .or_else(|| out.strip_prefix("---"))
        .unwrap_or(&out);
    let mut body = body.trim_start_matches(' ').to_owned();
    body.push('\n');
    Ok(body)
}

/// Conta os nós do YAML com aliases expandidos, sem expandi-los.
#[derive(Default)]
struct YamlBudget {
    /// Tamanho já conhecido de cada âncora.
    anchors: std::collections::HashMap<usize, Size>,
    /// Coleções abertas: (âncora, tamanho até aqui).
    stack: Vec<(usize, Size)>,
    total: Size,
    documents: usize,
}

/// Nós e bytes de texto de um trecho de YAML com os aliases expandidos. Os bytes contam porque
/// um alias de um escalar grande (`&x <2 MiB>` e `*x` × 100 000) copia o texto a cada uso.
#[derive(Default, Clone, Copy)]
struct Size {
    nodes: u64,
    bytes: u64,
}

impl Size {
    fn plus(self, o: Size) -> Size {
        Size {
            nodes: self.nodes.saturating_add(o.nodes),
            bytes: self.bytes.saturating_add(o.bytes),
        }
    }
}

impl YamlBudget {
    fn add(&mut self, n: Size) {
        match self.stack.last_mut() {
            Some((_, size)) => *size = size.plus(n),
            None => self.total = self.total.plus(n),
        }
    }
}

impl yaml_rust2::parser::EventReceiver for YamlBudget {
    fn on_event(&mut self, ev: yaml_rust2::parser::Event) {
        use yaml_rust2::parser::Event;
        match ev {
            Event::DocumentStart => self.documents += 1,
            Event::Scalar(value, _, anchor, _) => {
                let size = Size {
                    nodes: 1,
                    bytes: u64::try_from(value.len()).unwrap_or(u64::MAX),
                };
                if anchor > 0 {
                    self.anchors.insert(anchor, size);
                }
                self.add(size);
            }
            Event::Alias(id) => {
                let size = self
                    .anchors
                    .get(&id)
                    .copied()
                    .unwrap_or(Size { nodes: 1, bytes: 0 });
                self.add(size);
            }
            Event::SequenceStart(anchor, _) | Event::MappingStart(anchor, _) => {
                self.stack.push((anchor, Size { nodes: 1, bytes: 0 }));
            }
            Event::SequenceEnd | Event::MappingEnd => {
                if let Some((anchor, n)) = self.stack.pop() {
                    if anchor > 0 {
                        self.anchors.insert(anchor, n);
                    }
                    self.add(n);
                }
            }
            _ => {}
        }
    }
}

fn yaml_error(e: &yaml_rust2::ScanError) -> TransformError {
    invalid(format!(
        "YAML inválido na linha {}, coluna {}",
        e.marker().line(),
        e.marker().col() + 1
    ))
}

pub(crate) fn yaml_to_json(s: &str) -> Result<String, TransformError> {
    use yaml_rust2::Yaml;
    let mut budget = YamlBudget::default();
    yaml_rust2::parser::Parser::new_from_str(s)
        .load(&mut budget, true)
        .map_err(|e| yaml_error(&e))?;
    if budget.total.nodes > YAML_MAX_NODES
        || budget.total.bytes > u64::try_from(MAX_OUTPUT).unwrap_or(u64::MAX)
    {
        return Err(invalid(
            "YAML grande demais depois de expandir as âncoras (&) e aliases (*)",
        ));
    }
    if budget.documents > 1 {
        return Err(invalid(format!(
            "YAML com {} documentos (---): converta um de cada vez",
            budget.documents
        )));
    }
    let docs = yaml_rust2::YamlLoader::load_from_str(s).map_err(|e| yaml_error(&e))?;
    let doc = docs.into_iter().next().unwrap_or(Yaml::Null);

    fn number(n: &str) -> Result<String, TransformError> {
        if json_validate(n).is_ok() {
            return Ok(n.to_owned());
        }
        // `+1`, `.5`, `1.`: ainda são números finitos, só fora da grafia JSON.
        match n.parse::<f64>() {
            Ok(f) if f.is_finite() => Ok(format!("{f:?}")),
            _ => Err(invalid(
                "YAML com número sem equivalente em JSON (.inf ou .nan)",
            )),
        }
    }
    fn key(k: &Yaml) -> Result<String, TransformError> {
        match k {
            Yaml::String(s) => Ok(s.clone()),
            Yaml::Integer(i) => Ok(i.to_string()),
            Yaml::Real(r) => Ok(r.clone()),
            Yaml::Boolean(b) => Ok(b.to_string()),
            Yaml::Null => Ok("null".into()),
            _ => Err(invalid(
                "YAML com chave composta (lista ou mapa), sem equivalente em JSON",
            )),
        }
    }
    fn write(out: &mut String, y: &Yaml, depth: usize) -> Result<(), TransformError> {
        // Indentação: 1 000 000 de nós a 256 níveis passaria de 500 MiB.
        if out.len() > MAX_OUTPUT {
            return Err(TransformError::OutputTooLarge);
        }
        let pad = |out: &mut String, d: usize| {
            out.push('\n');
            for _ in 0..d {
                out.push_str("  ");
            }
        };
        match y {
            Yaml::Null => out.push_str("null"),
            Yaml::Boolean(b) => out.push_str(if *b { "true" } else { "false" }),
            Yaml::Integer(i) => out.push_str(&i.to_string()),
            Yaml::Real(r) => out.push_str(&number(r)?),
            Yaml::String(s) => out.push_str(&json_string(s)),
            Yaml::Array(a) if a.is_empty() => out.push_str("[]"),
            Yaml::Array(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    pad(out, depth + 1);
                    write(out, v, depth + 1)?;
                }
                pad(out, depth);
                out.push(']');
            }
            Yaml::Hash(h) if h.is_empty() => out.push_str("{}"),
            Yaml::Hash(h) => {
                out.push('{');
                for (i, (k, v)) in h.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    pad(out, depth + 1);
                    out.push_str(&json_string(&key(k)?));
                    out.push_str(": ");
                    write(out, v, depth + 1)?;
                }
                pad(out, depth);
                out.push('}');
            }
            Yaml::Alias(_) | Yaml::BadValue => {
                return Err(invalid("YAML com alias (*) para uma âncora inexistente"));
            }
        }
        Ok(())
    }
    let mut out = String::new();
    write(&mut out, &doc, 0)?;
    Ok(out)
}

/// String JSON com aspas e escapes.
pub(crate) fn json_string(s: &str) -> String {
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

// ---------------------------------------------------------------------------------------------
// Codificações e hashes

fn base64_decode(s: &str) -> Result<String, TransformError> {
    String::from_utf8(base64_decode_bytes(s)?)
        .map_err(|_| invalid("o Base64 decodificado não é texto (UTF-8): pode ser um arquivo"))
}

/// Base64 padrão ou URL-safe (descoberto pelo alfabeto), com ou sem `=`, ignorando espaços e
/// quebras de linha.
pub(crate) fn base64_decode_bytes(s: &str) -> Result<Vec<u8>, TransformError> {
    use base64::alphabet;
    use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty() {
        return Err(TransformError::Empty);
    }
    let url_safe = compact.contains(['-', '_']);
    let alphabet = if url_safe {
        &alphabet::URL_SAFE
    } else {
        &alphabet::STANDARD
    };
    let engine = GeneralPurpose::new(
        alphabet,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    let bytes = engine.decode(compact.as_bytes()).map_err(|e| match e {
        base64::DecodeError::InvalidByte(pos, _) => invalid(format!(
            "Base64 inválido: caractere inesperado na posição {}",
            pos + 1
        )),
        base64::DecodeError::InvalidLength(_) => invalid("Base64 inválido: comprimento incompleto"),
        base64::DecodeError::InvalidLastSymbol(pos, _) => invalid(format!(
            "Base64 inválido: último símbolo errado na posição {}",
            pos + 1
        )),
        base64::DecodeError::InvalidPadding => invalid("Base64 inválido: preenchimento (=) errado"),
    })?;
    Ok(bytes)
}

/// Codifica tudo fora dos caracteres não reservados do RFC 3986 (`A–Z a–z 0–9 - . _ ~`).
pub(crate) fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Decodificação estrita: `%` precisa de dois dígitos hex. `+` fica `+` (é espaço só em
/// formulário, e trocar aqui corromperia URLs com `+` literal).
pub(crate) fn url_decode(s: &str) -> Result<String, TransformError> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            // Só dígitos hex: `from_str_radix` aceitaria `%+1` (sinal) como 0x01.
            let hex = b.get(i + 1..i + 3).and_then(|h| {
                if !h.iter().all(u8::is_ascii_hexdigit) {
                    return None;
                }
                let h = std::str::from_utf8(h).ok()?;
                u8::from_str_radix(h, 16).ok()
            });
            match hex {
                Some(v) => {
                    out.push(v);
                    i += 3;
                    continue;
                }
                None => {
                    let pos = s[..i].chars().count() + 1;
                    return Err(invalid(format!(
                        "URL inválida: `%` sem dois dígitos hexadecimais na posição {pos}"
                    )));
                }
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).map_err(|_| invalid("URL decodificada não é texto (UTF-8)"))
}

fn hex_digest<D: sha2::Digest>(s: &str) -> String {
    let digest = D::digest(s.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Geradores

fn random_bytes(buf: &mut [u8]) -> Result<(), TransformError> {
    getrandom::fill(buf).map_err(|_| TransformError::Random)
}

fn uuid_v4() -> Result<String, TransformError> {
    let mut b = [0u8; 16];
    random_bytes(&mut b)?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let mut out = String::with_capacity(36);
    for (i, byte) in b.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}

const LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
const UPPER: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &[u8] = b"0123456789";
/// Símbolos que não quebram shell, URL, CSV nem aspas de config.
const SYMBOLS: &[u8] = b"!@#%&*-_=+?.";

/// Valida o comprimento da senha.
pub fn check_password_length(length: u32) -> Result<(), String> {
    if PASSWORD_RANGE.contains(&length) {
        Ok(())
    } else {
        Err(format!(
            "senha: `length` precisa estar entre {} e {}, recebido {length}",
            PASSWORD_RANGE.start(),
            PASSWORD_RANGE.end()
        ))
    }
}

/// Senha uniforme sobre as senhas que têm minúscula, maiúscula, dígito e símbolo.
fn password(length: u32) -> Result<String, TransformError> {
    check_password_length(length).map_err(TransformError::Param)?;
    let charset: Vec<u8> = [LOWER, UPPER, DIGITS, SYMBOLS].concat();
    let n = charset.len();
    // Rejeição: só bytes abaixo do maior múltiplo de `n` (sem viés de módulo).
    let limit = 256 - 256 % n;
    let len = length as usize;
    for _ in 0..64 {
        let mut out = Vec::with_capacity(len);
        let mut buf = [0u8; 64];
        while out.len() < len {
            random_bytes(&mut buf)?;
            for &b in &buf {
                if usize::from(b) < limit && out.len() < len {
                    out.push(charset[usize::from(b) % n]);
                }
            }
        }
        let has = |set: &[u8]| out.iter().any(|c| set.contains(c));
        if has(LOWER) && has(UPPER) && has(DIGITS) && has(SYMBOLS) {
            return String::from_utf8(out).map_err(|_| TransformError::Random);
        }
    }
    Err(TransformError::Random)
}

// ---------------------------------------------------------------------------------------------
// Datas (calendário gregoriano proléptico, algoritmo "days from civil" de Howard Hinnant,
// domínio público: https://howardhinnant.github.io/date_algorithms.html)

pub(crate) const MIN_UNIX: i64 = -62_135_596_800; // 0001-01-01T00:00:00Z
pub(crate) const MAX_UNIX: i64 = 253_402_300_799; // 9999-12-31T23:59:59Z

pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

pub(crate) fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Data e hora locais de um instante.
struct Civil {
    y: i64,
    mo: u32,
    d: u32,
    h: u32,
    mi: u32,
    s: u32,
    weekday: usize,
}

fn civil(unix: i64, offset: i32) -> Result<Civil, TransformError> {
    let local = unix + i64::from(offset);
    if !(MIN_UNIX..=MAX_UNIX).contains(&local) {
        return Err(invalid("data fora da faixa (anos 1 a 9999)"));
    }
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400) as u32;
    let (y, mo, d) = civil_from_days(days);
    Ok(Civil {
        y,
        mo,
        d,
        h: secs / 3600,
        mi: secs / 60 % 60,
        s: secs % 60,
        // 1970-01-01 foi quinta-feira; 0 = domingo.
        weekday: (days + 4).rem_euclid(7) as usize,
    })
}

fn format_offset(offset: i32, iso: bool) -> String {
    if offset == 0 && iso {
        return "Z".into();
    }
    let sign = if offset < 0 { '-' } else { '+' };
    let abs = offset.unsigned_abs();
    format!("{sign}{:02}:{:02}", abs / 3600, abs / 60 % 60)
}

pub(crate) fn format_iso(
    unix: i64,
    millis: Option<u32>,
    offset: i32,
) -> Result<String, TransformError> {
    let c = civil(unix, offset)?;
    let frac = millis.map(|m| format!(".{m:03}")).unwrap_or_default();
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{frac}{}",
        c.y,
        c.mo,
        c.d,
        c.h,
        c.mi,
        c.s,
        format_offset(offset, true)
    ))
}

pub(crate) const WEEKDAYS: [&str; 7] = [
    "domingo",
    "segunda-feira",
    "terça-feira",
    "quarta-feira",
    "quinta-feira",
    "sexta-feira",
    "sábado",
];
pub(crate) const MONTHS: [&str; 12] = [
    "janeiro",
    "fevereiro",
    "março",
    "abril",
    "maio",
    "junho",
    "julho",
    "agosto",
    "setembro",
    "outubro",
    "novembro",
    "dezembro",
];

/// `quinta-feira, 3 de dezembro de 2026, 11:05:09 (UTC-03:00)`.
pub(crate) fn format_long(unix: i64, offset: i32) -> Result<String, TransformError> {
    let c = civil(unix, offset)?;
    Ok(format!(
        "{}, {} de {} de {}, {:02}:{:02}:{:02} (UTC{})",
        WEEKDAYS[c.weekday],
        c.d,
        MONTHS[(c.mo - 1) as usize],
        c.y,
        c.h,
        c.mi,
        c.s,
        format_offset(offset, false)
    ))
}

/// Segundos Unix (e milissegundos, se a entrada tinha 13 dígitos ou mais).
fn parse_unix(s: &str) -> Result<(i64, Option<u32>), TransformError> {
    let t = s.trim();
    let digits = t.strip_prefix('-').unwrap_or(t);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid(
            "timestamp Unix inválido: use só dígitos (segundos ou milissegundos)",
        ));
    }
    let n: i64 = t
        .parse()
        .map_err(|_| invalid("timestamp Unix fora da faixa"))?;
    // 13+ dígitos: milissegundos (segundos com 13 dígitos passariam do ano 5000).
    let (secs, millis) = if digits.len() >= 13 {
        (n.div_euclid(1000), Some(n.rem_euclid(1000) as u32))
    } else {
        (n, None)
    };
    if !(MIN_UNIX..=MAX_UNIX).contains(&secs) {
        return Err(invalid("timestamp Unix fora da faixa (anos 1 a 9999)"));
    }
    Ok((secs, millis))
}

/// Número de `n` dígitos exatos.
fn fixed(s: &str, n: usize) -> Option<u32> {
    (s.len() == n && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

/// Mensagem para uma data que nenhum formato aceita.
const DATE_FORMATS: &str = "data não reconhecida: use 2026-12-03T14:05:09-03:00, 03/12/2026 14:05 \
                            ou 3 de dezembro de 2026, 14:05";

/// Aceita `aaaa-mm-dd[Thh:mm[:ss[.fff]]][Z|±hh:mm]` (também com espaço no lugar do `T`),
/// `dd/mm/aaaa[ hh:mm[:ss]]` e a data por extenso ([`parse_long_date`], o formato que
/// "Unix → texto" gera). Sem fuso explícito, a data é local. Um número Unix (só dígitos) já é
/// o resultado: aviso próprio, em vez de "data não reconhecida".
pub(crate) fn parse_date(s: &str, utc_offset: fn(i64) -> i32) -> Result<i64, TransformError> {
    let bad = || invalid(DATE_FORMATS);
    let t = s.trim();
    let digits = t.strip_prefix('-').unwrap_or(t);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid(
            "isso já é um número Unix; para ver a data, use \"Unix → data ISO\"",
        ));
    }
    if let Some(r) = parse_long_date(t, utc_offset) {
        return r;
    }
    let (date, rest) = match t.find(['T', 't', ' ']) {
        Some(i) => (&t[..i], t[i + 1..].trim()),
        None => (t, ""),
    };
    let (y, mo, d) = if date.contains('/') {
        let p: Vec<&str> = date.split('/').collect();
        match p.as_slice() {
            [d, m, y] => (
                fixed(y, 4).ok_or_else(bad)?,
                fixed(m, 2).or_else(|| fixed(m, 1)).ok_or_else(bad)?,
                fixed(d, 2).or_else(|| fixed(d, 1)).ok_or_else(bad)?,
            ),
            _ => return Err(bad()),
        }
    } else {
        let p: Vec<&str> = date.split('-').collect();
        match p.as_slice() {
            [y, m, d] => (
                fixed(y, 4).ok_or_else(bad)?,
                fixed(m, 2).ok_or_else(bad)?,
                fixed(d, 2).ok_or_else(bad)?,
            ),
            _ => return Err(bad()),
        }
    };
    // Fuso: `Z` ou `±hh:mm`/`±hhmm` no fim da parte da hora.
    let (time, offset) = if let Some(t) = rest.strip_suffix(['Z', 'z']) {
        (t, Some(0))
    } else if let Some(i) = rest.rfind(['+', '-']) {
        let (time, off) = rest.split_at(i);
        (time, Some(parse_offset(off).ok_or_else(bad)?))
    } else {
        (rest, None)
    };
    let hms = parse_time(time.trim())?;
    to_unix(i64::from(y), mo, d, hms, offset, utc_offset)
}

/// `±hh:mm`, `±hhmm` ou `±hh` em segundos.
fn parse_offset(off: &str) -> Option<i32> {
    let sign = match off.chars().next()? {
        '-' => -1,
        '+' => 1,
        _ => return None,
    };
    let body = &off[1..];
    if !matches!(body.len(), 2 | 4 | 5)
        || (body.len() == 5 && body.as_bytes()[2] != b':')
        || (body.len() != 5 && body.contains(':'))
    {
        return None;
    }
    let hm = body.replace(':', "");
    let h = fixed(hm.get(..2)?, 2)?;
    let m = match hm.get(2..)? {
        "" => 0,
        rest => fixed(rest, 2)?,
    };
    (h <= 23 && m <= 59).then(|| sign * (h as i32 * 3600 + m as i32 * 60))
}

/// `hh:mm[:ss[.fff]]` (vazio = meia-noite). A fração é ignorada.
fn parse_time(time: &str) -> Result<(u32, u32, u32), TransformError> {
    let bad = || invalid(DATE_FORMATS);
    if time.is_empty() {
        return Ok((0, 0, 0));
    }
    let main = if let Some((main, fraction)) = time.split_once('.') {
        if main.matches(':').count() != 2
            || fraction.is_empty()
            || !fraction.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(bad());
        }
        main
    } else {
        time
    };
    let p: Vec<&str> = main.split(':').collect();
    let (h, mi, sec) = match p.as_slice() {
        [h, m] => (*h, *m, "00"),
        [h, m, s] => (*h, *m, *s),
        _ => return Err(bad()),
    };
    let (h, mi, sec) = (
        fixed(h, 2).or_else(|| fixed(h, 1)).ok_or_else(bad)?,
        fixed(mi, 2).ok_or_else(bad)?,
        fixed(sec, 2).ok_or_else(bad)?,
    );
    if h > 23 || mi > 59 || sec > 59 {
        return Err(invalid("hora inexistente"));
    }
    Ok((h, mi, sec))
}

/// Data civil, hora e fuso (`None` = local) em segundos Unix, conferindo o calendário.
fn to_unix(
    y: i64,
    mo: u32,
    d: u32,
    (h, mi, sec): (u32, u32, u32),
    offset: Option<i32>,
    utc_offset: fn(i64) -> i32,
) -> Result<i64, TransformError> {
    if !(1..=12).contains(&mo) || d == 0 || d > days_in_month(y, mo) || y == 0 {
        return Err(invalid("data inexistente (dia ou mês fora do calendário)"));
    }
    let naive = days_from_civil(y, mo, d) * 86_400
        + i64::from(h) * 3600
        + i64::from(mi) * 60
        + i64::from(sec);
    Ok(match offset {
        Some(o) => naive - i64::from(o),
        None => {
            // Hora local: acerta o fuso no instante resultante (horário de verão).
            let guess = naive - i64::from(utc_offset(naive));
            naive - i64::from(utc_offset(guess))
        }
    })
}

/// Data por extenso, como "Unix → texto" a escreve:
/// `[quinta-feira, ]3 de dezembro de 2026[, 14:05[:09]][ (UTC±hh:mm)]`. Também aceita "às"
/// antes da hora, `1º`, maiúsculas e "marco" sem acento. `None`: não parece data por extenso
/// (os outros formatos são tentados); `Some(Err)`: parece, mas está errada.
fn parse_long_date(t: &str, utc_offset: fn(i64) -> i32) -> Option<Result<i64, TransformError>> {
    let lower = t.to_lowercase();
    if !lower.contains(" de ") {
        return None;
    }
    let bad = || invalid(DATE_FORMATS);
    let mut s = lower.as_str();
    // Fuso entre parênteses no fim: `(UTC-03:00)`, `(UTC)`, `(GMT+1)`.
    let mut offset = None;
    if let Some(i) = s.rfind('(') {
        let Some(inner) = s[i + 1..].trim_end().strip_suffix(')') else {
            return Some(Err(bad()));
        };
        let inner = inner.trim();
        let Some(off) = inner
            .strip_prefix("utc")
            .or_else(|| inner.strip_prefix("gmt"))
        else {
            return Some(Err(bad()));
        };
        offset = match off.trim() {
            "" => Some(0),
            off => match parse_offset(off) {
                Some(o) => Some(o),
                None => return Some(Err(bad())),
            },
        };
        s = s[..i].trim_end();
    }
    // Dia da semana no começo (ignorado): `quinta-feira, ` ou `quinta, `.
    if let Some((first, rest)) = s.split_once(',') {
        let first = first.trim();
        if WEEKDAYS
            .iter()
            .any(|w| *w == first || w.split('-').next() == Some(first))
        {
            s = rest.trim_start();
        }
    }
    let mut parts = s.splitn(3, " de ");
    let (Some(day), Some(month), Some(rest)) = (parts.next(), parts.next(), parts.next()) else {
        return Some(Err(bad()));
    };
    let day = day.trim().trim_end_matches(['º', '°']);
    let Some(d) = fixed(day, 2).or_else(|| fixed(day, 1)) else {
        return Some(Err(bad()));
    };
    let month = month.trim();
    let month = if month == "marco" { "março" } else { month };
    let Some(mo) = MONTHS.iter().position(|m| *m == month) else {
        return Some(Err(bad()));
    };
    let rest = rest.trim();
    let year_len = rest.bytes().take_while(u8::is_ascii_digit).count();
    let Some(y) = fixed(&rest[..year_len], 4) else {
        return Some(Err(bad()));
    };
    let time = rest[year_len..].trim_start_matches([',', ' ']);
    let time = time
        .strip_prefix("às")
        .or_else(|| time.strip_prefix("as "))
        .unwrap_or(time)
        .trim();
    Some(
        parse_time(time)
            .and_then(|hms| to_unix(i64::from(y), mo as u32 + 1, d, hms, offset, utc_offset)),
    )
}

// ---------------------------------------------------------------------------------------------
// QR code

/// PNG em tons de cinza (8 bits), 8 px por módulo, com a margem de 4 módulos.
fn qr_png(s: &str) -> Result<Vec<u8>, TransformError> {
    let data = s.trim();
    if data.is_empty() {
        return Err(TransformError::Empty);
    }
    let code = qrcode::QrCode::with_error_correction_level(data.as_bytes(), qrcode::EcLevel::M)
        .map_err(|_| invalid("texto longo demais para um QR code (máximo de ~2300 bytes)"))?;
    let modules = code.width();
    let colors = code.to_colors();
    let side = (modules + 2 * QR_QUIET) * QR_SCALE;
    let mut pixels = vec![255u8; side * side];
    for (i, color) in colors.iter().enumerate() {
        if *color == qrcode::Color::Dark {
            let (mx, my) = (i % modules + QR_QUIET, i / modules + QR_QUIET);
            for y in my * QR_SCALE..(my + 1) * QR_SCALE {
                pixels[y * side + mx * QR_SCALE..y * side + (mx + 1) * QR_SCALE].fill(0);
            }
        }
    }
    let side32 = u32::try_from(side).map_err(|_| TransformError::Image)?;
    let mut png = Vec::new();
    let mut enc = png::Encoder::new(&mut png, side32, side32);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(|_| TransformError::Image)?;
    w.write_image_data(&pixels)
        .map_err(|_| TransformError::Image)?;
    w.finish().map_err(|_| TransformError::Image)?;
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(op: TransformOp, input: &str) -> Result<String, TransformError> {
        match apply(op, input)? {
            TransformOutput::Text(t) => Ok(t),
            other => panic!("esperava texto, veio {other:?}"),
        }
    }

    fn ok(op: TransformOp, input: &str) -> String {
        run(op, input).unwrap_or_else(|e| panic!("{op}: {e}"))
    }

    fn err(op: TransformOp, input: &str) -> String {
        match apply(op, input) {
            Err(e) => e.to_string(),
            Ok(o) => panic!("{op}: esperava erro, veio {o:?}"),
        }
    }

    fn brasilia(_: i64) -> i32 {
        -3 * 3600
    }

    fn opts() -> Options {
        Options {
            length: None,
            // 2026-12-03T14:05:09Z
            now: 1_796_306_709,
            utc_offset: brasilia,
        }
    }

    #[test]
    fn every_op_with_input_refuses_empty_and_huge_input() {
        let huge = "a".repeat(MAX_INPUT + 1);
        for op in TransformOp::ALL.into_iter().filter(|o| o.needs_input()) {
            assert_eq!(apply(op, ""), Err(TransformError::Empty), "{op}");
            assert_eq!(apply(op, &huge), Err(TransformError::TooLarge), "{op}");
        }
        // Os geradores ignoram a entrada.
        for op in TransformOp::ALL.into_iter().filter(|o| !o.needs_input()) {
            assert!(apply(op, "").is_ok(), "{op}");
        }
    }

    #[test]
    fn ids_and_labels_are_unique() {
        let ids: std::collections::HashSet<_> =
            TransformOp::ALL.iter().map(|o| o.as_str()).collect();
        let labels: std::collections::HashSet<_> =
            TransformOp::ALL.iter().map(|o| o.label()).collect();
        assert_eq!(ids.len(), TransformOp::ALL.len());
        assert_eq!(labels.len(), TransformOp::ALL.len());
    }

    #[test]
    fn upper_and_lower_handle_accents() {
        assert_eq!(ok(TransformOp::Upper, "ação é já\nção"), "AÇÃO É JÁ\nÇÃO");
        assert_eq!(ok(TransformOp::Lower, "AÇÃO É JÁ"), "ação é já");
        assert_eq!(ok(TransformOp::Upper, "straße"), "STRASSE");
    }

    #[test]
    fn title_keeps_pt_br_small_words_lowercase() {
        assert_eq!(
            ok(
                TransformOp::Title,
                "o senhor dos anéis e a sociedade do anel"
            ),
            "O Senhor dos Anéis e a Sociedade do Anel"
        );
        assert_eq!(
            ok(TransformOp::Title, "DE VOLTA PARA O FUTURO"),
            "De Volta para o Futuro"
        );
        // Siglas no meio de texto normal ficam; hífen capitaliza as partes.
        assert_eq!(
            ok(TransformOp::Title, "relatório da ONU sobre pé-de-moleque"),
            "Relatório da ONU Sobre Pé-de-Moleque"
        );
        // Espaços e linhas preservados; cada linha começa maiúscula.
        assert_eq!(
            ok(TransformOp::Title, "  de manhã\nà tarde\n"),
            "  De Manhã\nÀ Tarde\n"
        );
        assert_eq!(ok(TransformOp::Title, "\"olá\" mundo"), "\"Olá\" Mundo");
    }

    #[test]
    fn identifier_cases() {
        let cases = [
            (TransformOp::CamelCase, "userName"),
            (TransformOp::PascalCase, "UserName"),
            (TransformOp::SnakeCase, "user_name"),
            (TransformOp::KebabCase, "user-name"),
            (TransformOp::ConstantCase, "USER_NAME"),
        ];
        for input in [
            "user name",
            "userName",
            "UserName",
            "user_name",
            "user-name",
            "USER_NAME",
            "  user   name ",
        ] {
            for (op, expected) in cases {
                let got = ok(op, input);
                assert_eq!(got.trim_start(), expected, "{op} de {input:?}");
            }
        }
        assert_eq!(
            ok(TransformOp::SnakeCase, "HTTPServerError"),
            "http_server_error"
        );
        assert_eq!(
            ok(TransformOp::CamelCase, "parse JSON v2 file"),
            "parseJsonV2File"
        );
        assert_eq!(ok(TransformOp::SnakeCase, "versão2Final"), "versão2_final");
        // Acentos ficam (não há transliteração).
        assert_eq!(ok(TransformOp::CamelCase, "olá mundo"), "oláMundo");
        assert_eq!(ok(TransformOp::KebabCase, "Ação Rápida"), "ação-rápida");
        // Por linha, com indentação e linhas vazias preservadas.
        assert_eq!(
            ok(TransformOp::SnakeCase, "  firstName\n\n  lastName\r\n"),
            "  first_name\r\n\r\n  last_name\r\n"
        );
        // Linha só de pontuação fica igual.
        assert_eq!(ok(TransformOp::SnakeCase, "---"), "---");
    }

    #[test]
    fn camel_snake_round_trip() {
        // Ida e volta vale para palavras de 2+ letras com dígitos colados à anterior: `x_y_z`
        // vira `xYZ`, lido de volta como sigla (`x_yz`), e `a_2` vira `a2`.
        for snake in [
            "a",
            "user_id",
            "http_server_error",
            "ação_rápida2",
            "id_do_usuário",
        ] {
            let camel = ok(TransformOp::CamelCase, snake);
            assert_eq!(ok(TransformOp::SnakeCase, &camel), snake, "via {camel}");
            let kebab = ok(TransformOp::KebabCase, snake);
            assert_eq!(ok(TransformOp::SnakeCase, &kebab), snake);
            let constant = ok(TransformOp::ConstantCase, snake);
            assert_eq!(ok(TransformOp::SnakeCase, &constant), snake);
        }
        for camel in ["userId", "parseJson", "a", "ação"] {
            let snake = ok(TransformOp::SnakeCase, camel);
            assert_eq!(ok(TransformOp::CamelCase, &snake), camel);
        }
    }

    #[test]
    fn sort_lines_pt_br() {
        assert_eq!(
            ok(
                TransformOp::SortLines,
                "Zebra\nárvore\nabacate\nÉgua\nescola\nÁrvore\n"
            ),
            "abacate\nÁrvore\nárvore\nÉgua\nescola\nZebra\n"
        );
        assert_eq!(
            ok(TransformOp::SortLines, "comida\ncasa\nção"),
            // "cao" < "casa" < "comida": o cedilha e o til não pesam.
            "ção\ncasa\ncomida"
        );
        assert_eq!(ok(TransformOp::SortLinesDesc, "b\na\nc"), "c\nb\na");
        // CRLF preservado.
        assert_eq!(ok(TransformOp::SortLines, "b\r\na\r\n"), "a\r\nb\r\n");
        assert_eq!(ok(TransformOp::SortLines, "única"), "única");
    }

    #[test]
    fn sorting_drops_blank_lines_in_the_middle_and_keeps_the_edges() {
        // O relato: numa lista com linhas vazias, as vazias iam todas para o topo.
        assert_eq!(
            ok(
                TransformOp::SortLines,
                "pera\n\nbanana\n  \nmaçã\n\nabacaxi\n"
            ),
            "abacaxi\nbanana\nmaçã\npera\n"
        );
        assert_eq!(
            ok(TransformOp::SortLinesDesc, "pera\n\nbanana\n\t\nmaçã"),
            "pera\nmaçã\nbanana"
        );
        // As bordas da seleção (linhas em branco antes e depois, com o recuo delas) ficam.
        assert_eq!(
            ok(TransformOp::SortLines, "\n  \nc\n\na\nb\n\n\n"),
            "\n  \na\nb\nc\n\n\n"
        );
        assert_eq!(
            ok(TransformOp::SortLinesDesc, "\r\nb\r\n\r\na\r\n\r\n"),
            "\r\nb\r\na\r\n\r\n"
        );
        // Só linhas em branco (a seleção em branco nem chega aqui): nada muda.
        let mut blank = vec!["", "  ", ""];
        sort_content(&mut blank, collate);
        assert_eq!(blank, ["", "  ", ""]);
        // O recuo das linhas com conteúdo continua o delas.
        assert_eq!(ok(TransformOp::SortLines, "  b\n\n  a"), "  a\n  b");
    }

    #[test]
    fn line_tools() {
        assert_eq!(ok(TransformOp::DedupeLines, "a\nb\na\nc\nb\n"), "a\nb\nc\n");
        assert_eq!(ok(TransformOp::DedupeLines, "ã\na\nã"), "ã\na");
        assert_eq!(ok(TransformOp::ReverseLines, "1\n2\n3\n"), "3\n2\n1\n");
        assert_eq!(ok(TransformOp::ReverseLines, "1\r\n2"), "2\r\n1");
        assert_eq!(
            ok(TransformOp::RemoveEmptyLines, "a\n\n  \nb\n\t\nc\n"),
            "a\nb\nc\n"
        );
        assert_eq!(ok(TransformOp::RemoveEmptyLines, "\n\n"), "");
    }

    #[test]
    fn count_is_a_notice() {
        assert_eq!(
            apply(TransformOp::Count, "Olá, mundo!\nAção rápida"),
            Ok(TransformOutput::Notice(
                "2 linhas · 4 palavras · 23 caracteres".into()
            ))
        );
        assert_eq!(
            apply(TransformOp::Count, "é"),
            Ok(TransformOutput::Notice(
                "1 linha · 1 palavra · 1 caractere".into()
            ))
        );
        assert_eq!(
            apply(TransformOp::Count, "  "),
            Ok(TransformOutput::Notice(
                "1 linha · 0 palavras · 2 caracteres".into()
            ))
        );
    }

    #[test]
    fn json_nesting_is_capped_before_output_grows() {
        // Regressão: `[` × N sem limite derrubou o ambiente de desenvolvimento por falta de memória.
        let deep = |n: usize| "[".repeat(n) + "1" + &"]".repeat(n);
        for op in [
            TransformOp::JsonFormat,
            TransformOp::JsonMinify,
            TransformOp::JsonToYaml,
        ] {
            assert!(apply(op, &deep(MAX_JSON_DEPTH)).is_ok(), "{op}");
            assert!(apply(op, &deep(MAX_JSON_DEPTH + 1)).is_err(), "{op}");
            assert!(apply(op, &deep(1_000_000)).is_err(), "{op}");
        }
    }

    #[test]
    fn json_format_and_minify_keep_order_numbers_and_escapes() {
        let src = r#"{"z":1,"a":[1,2,{}],"n":1.10e2,"big":123456789012345678901234567890,"s":"á\u00e9\"\\ ,:{}[]","e":[]}"#;
        let pretty = ok(TransformOp::JsonFormat, src);
        assert_eq!(
            pretty,
            "{\n  \"z\": 1,\n  \"a\": [\n    1,\n    2,\n    {}\n  ],\n  \"n\": 1.10e2,\n  \"big\": 123456789012345678901234567890,\n  \"s\": \"á\\u00e9\\\"\\\\ ,:{}[]\",\n  \"e\": []\n}"
        );
        assert_eq!(ok(TransformOp::JsonMinify, &pretty), src);
        assert_eq!(
            ok(TransformOp::JsonMinify, " [ 1 , true , null ] "),
            "[1,true,null]"
        );
        assert_eq!(ok(TransformOp::JsonFormat, "\"só texto\""), "\"só texto\"");
        assert_eq!(ok(TransformOp::JsonFormat, "{ }"), "{}");
    }

    #[test]
    fn invalid_json_says_where() {
        assert_eq!(
            err(TransformOp::JsonFormat, "{\n  \"a\": 1,\n  \"b\" 2\n}"),
            "JSON inválido na linha 3, coluna 7 (sintaxe)"
        );
        assert!(err(TransformOp::JsonMinify, "{\"a\": [1, 2").contains("acaba antes do fim"));
        assert!(err(TransformOp::JsonFormat, "{'a': 1}").starts_with("JSON inválido na linha 1"));
        // A mensagem nunca traz o conteúdo.
        assert!(!err(TransformOp::JsonFormat, "{\"segredo\" 1}").contains("segredo"));
    }

    #[test]
    fn json_to_yaml_and_back() {
        let json = r#"{"nome":"José","idade":30,"ativo":true,"nada":null,"tags":["a","b: c","123","true",""],"aninhado":{"x":1.5,"vazio":{},"lista":[]},"multi":"linha1\nlinha2"}"#;
        let yaml = ok(TransformOp::JsonToYaml, json);
        assert!(yaml.starts_with("nome: José\n"), "{yaml}");
        assert!(!yaml.starts_with("---"));
        let back = ok(TransformOp::YamlToJson, &yaml);
        assert_eq!(ok(TransformOp::JsonMinify, &back), json);
        // Ordem das chaves preservada.
        assert_eq!(
            ok(TransformOp::JsonToYaml, r#"{"b":1,"a":2}"#),
            "b: 1\na: 2\n"
        );
        // Números enormes não viram float.
        let big = r#"{"n":123456789012345678901234567890}"#;
        let y = ok(TransformOp::JsonToYaml, big);
        assert_eq!(
            ok(TransformOp::JsonMinify, &ok(TransformOp::YamlToJson, &y)),
            big
        );
        // Chave repetida é erro com posição.
        assert_eq!(
            err(TransformOp::JsonToYaml, "{\"a\":1,\n\"a\":2}"),
            "JSON com chave repetida na linha 2, coluna 1"
        );
    }

    #[test]
    fn yaml_to_json_cases() {
        let yaml = "# config\nservidor:\n  porta: 8080\n  host: \"localhost\"\nusuários:\n  - nome: Ana\n    admin: yes\n  - nome: João\nversão: 1.0\nlimite: +.5\nchave numérica:\n  1: um\n";
        let json = ok(TransformOp::YamlToJson, yaml);
        assert_eq!(
            ok(TransformOp::JsonMinify, &json),
            r#"{"servidor":{"porta":8080,"host":"localhost"},"usuários":[{"nome":"Ana","admin":"yes"},{"nome":"João"}],"versão":1.0,"limite":0.5,"chave numérica":{"1":"um"}}"#
        );
        // Âncora e alias pequenos funcionam.
        assert_eq!(
            ok(
                TransformOp::JsonMinify,
                &ok(TransformOp::YamlToJson, "a: &x [1, 2]\nb: *x\n")
            ),
            r#"{"a":[1,2],"b":[1,2]}"#
        );
        assert_eq!(
            ok(TransformOp::YamlToJson, "texto solto"),
            "\"texto solto\""
        );
        assert_eq!(ok(TransformOp::YamlToJson, "# só comentário"), "null");
    }

    #[test]
    fn invalid_yaml_says_where_and_bombs_are_refused() {
        let e = err(TransformOp::YamlToJson, "a: 1\nb: [1, 2\nc: 3\n");
        assert!(e.starts_with("YAML inválido na linha"), "{e}");
        assert!(err(TransformOp::YamlToJson, "a: .inf").contains(".inf"));
        assert!(err(TransformOp::YamlToJson, "a: 1\n---\nb: 2\n").contains("2 documentos"));
        assert!(err(TransformOp::YamlToJson, "? [1, 2]\n: x\n").contains("chave composta"));
        // "Billion laughs": 9 níveis de 10 aliases = 10^9 nós, recusado sem expandir.
        let mut bomb = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
        for i in 1..10 {
            let p = i - 1;
            bomb.push_str(&format!(
                "a{i}: &a{i} [*a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}]\n"
            ));
        }
        let t = std::time::Instant::now();
        assert!(err(TransformOp::YamlToJson, &bomb).contains("âncoras"));
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn base64_round_trip_and_errors() {
        for s in [
            "a",
            "ab",
            "abc",
            "Olá, ação! 🎉",
            "linha1\nlinha2",
            "~~~???>>>",
        ] {
            let enc = ok(TransformOp::Base64Encode, s);
            assert_eq!(ok(TransformOp::Base64Decode, &enc), s);
        }
        assert_eq!(ok(TransformOp::Base64Encode, "ação"), "YcOnw6Nv");
        // Sem padding, com quebras de linha e URL-safe.
        assert_eq!(ok(TransformOp::Base64Decode, "YWI"), "ab");
        assert_eq!(ok(TransformOp::Base64Decode, "YW\nJj\n"), "abc");
        assert_eq!(ok(TransformOp::Base64Decode, "fn5-Pz8_"), "~~~???");
        assert_eq!(
            err(TransformOp::Base64Decode, "YW*j"),
            "Base64 inválido: caractere inesperado na posição 3"
        );
        assert!(err(TransformOp::Base64Decode, "/w==").contains("não é texto"));
        assert_eq!(
            apply(TransformOp::Base64Decode, " \n "),
            Err(TransformError::Empty)
        );
    }

    #[test]
    fn url_round_trip_and_errors() {
        assert_eq!(
            ok(TransformOp::UrlEncode, "olá mundo & a=b/c?d+e~"),
            "ol%C3%A1%20mundo%20%26%20a%3Db%2Fc%3Fd%2Be~"
        );
        for s in ["olá mundo", "a+b=c&d", "100%", "🎉/ç?#", "-._~"] {
            assert_eq!(
                ok(TransformOp::UrlDecode, &ok(TransformOp::UrlEncode, s)),
                s
            );
        }
        assert_eq!(ok(TransformOp::UrlDecode, "a+b%20c%c3%a7"), "a+b cç");
        assert_eq!(
            err(TransformOp::UrlDecode, "ção%2"),
            "URL inválida: `%` sem dois dígitos hexadecimais na posição 4"
        );
        assert!(err(TransformOp::UrlDecode, "%zz").contains("posição 1"));
        assert!(err(TransformOp::UrlDecode, "%ff").contains("UTF-8"));
        // Sinal não é dígito hex: `%+1` não pode virar o byte 0x01.
        assert!(err(TransformOp::UrlDecode, "a%+1b").contains("posição 2"));
    }

    #[test]
    fn amplifying_inputs_hit_the_output_cap() {
        // 128 níveis e 100 000 itens: ~200 KB de entrada, ~26 MB indentados.
        let wide =
            "[".repeat(MAX_JSON_DEPTH) + &"1,".repeat(100_000) + "1" + &"]".repeat(MAX_JSON_DEPTH);
        assert!(apply(TransformOp::JsonMinify, &wide).is_ok());
        for op in [TransformOp::JsonFormat, TransformOp::JsonToYaml] {
            assert_eq!(
                apply(op, &wide),
                Err(TransformError::OutputTooLarge),
                "{op}"
            );
        }
        // Alias de um escalar de 512 KiB usado 40 vezes: 20 MiB copiados pelo carregador.
        let mut yaml = format!("a: &x {}\nb:\n", "y".repeat(512 * 1024));
        yaml.push_str(&"  - *x\n".repeat(40));
        assert!(err(TransformOp::YamlToJson, &yaml).contains("âncoras"));
        // O mesmo com poucos usos passa.
        let mut small = format!("a: &x {}\nb:\n", "y".repeat(1024));
        small.push_str(&"  - *x\n".repeat(20));
        assert!(apply(TransformOp::YamlToJson, &small).is_ok());
    }

    #[test]
    fn hashes_match_known_vectors() {
        assert_eq!(
            ok(TransformOp::Sha256, "abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            ok(TransformOp::Sha1, "abc"),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            ok(TransformOp::Md5, "abc"),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        // UTF-8 dos acentos.
        assert_eq!(ok(TransformOp::Md5, "ç"), hex_digest::<md5::Md5>("\u{e7}"));
        assert_ne!(ok(TransformOp::Sha256, "a"), ok(TransformOp::Sha256, "á"));
    }

    #[test]
    fn uuid_v4_format() {
        let a = ok(TransformOp::Uuid, "");
        let b = ok(TransformOp::Uuid, "ignorado");
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        let parts: Vec<&str> = a.split('-').collect();
        assert_eq!(
            parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12]
        );
        assert!(parts[2].starts_with('4'));
        assert!(matches!(parts[3].as_bytes()[0], b'8' | b'9' | b'a' | b'b'));
        assert!(
            a.bytes()
                .all(|c| c == b'-' || c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }

    #[test]
    fn password_length_and_classes() {
        let gen_pw = |length| apply_with(TransformOp::Password, "", &Options { length, ..opts() });
        let Ok(TransformOutput::Text(p)) = gen_pw(None) else {
            panic!("senha");
        };
        assert_eq!(p.len(), PASSWORD_DEFAULT as usize);
        for len in [8, 9, 64, 128] {
            for _ in 0..20 {
                let Ok(TransformOutput::Text(p)) = gen_pw(Some(len)) else {
                    panic!("senha");
                };
                assert_eq!(p.len(), len as usize);
                for set in [LOWER, UPPER, DIGITS, SYMBOLS] {
                    assert!(p.bytes().any(|c| set.contains(&c)), "{len}");
                }
                assert!(
                    p.bytes()
                        .all(|c| [LOWER, UPPER, DIGITS, SYMBOLS].concat().contains(&c))
                );
            }
        }
        assert!(matches!(gen_pw(Some(7)), Err(TransformError::Param(_))));
        assert!(matches!(gen_pw(Some(129)), Err(TransformError::Param(_))));
        assert_ne!(gen_pw(None), gen_pw(None));
    }

    #[test]
    fn unix_to_date_and_back() {
        let o = opts();
        let run_o = |op, s: &str| match apply_with(op, s, &o) {
            Ok(TransformOutput::Text(t)) => t,
            other => panic!("{op}: {other:?}"),
        };
        assert_eq!(
            run_o(TransformOp::UnixToDate, "1796306709"),
            "2026-12-03T11:05:09-03:00"
        );
        assert_eq!(
            run_o(TransformOp::UnixToDate, " 1796306709123\n"),
            "2026-12-03T11:05:09.123-03:00"
        );
        assert_eq!(
            run_o(TransformOp::UnixToText, "1796306709"),
            "quinta-feira, 3 de dezembro de 2026, 11:05:09 (UTC-03:00)"
        );
        assert_eq!(ok(TransformOp::UnixToDate, "0"), "1970-01-01T00:00:00Z");
        assert_eq!(ok(TransformOp::UnixToDate, "-1"), "1969-12-31T23:59:59Z");
        assert_eq!(
            ok(TransformOp::UnixToDate, "951782400"),
            "2000-02-29T00:00:00Z"
        );
        assert_eq!(
            ok(TransformOp::UnixToText, "0"),
            "quinta-feira, 1 de janeiro de 1970, 00:00:00 (UTC+00:00)"
        );
        // Ida e volta.
        for t in [
            0i64,
            -1,
            951_782_400,
            1_796_306_709,
            MIN_UNIX + 86_400,
            MAX_UNIX - 86_400,
        ] {
            let iso = run_o(TransformOp::UnixToDate, &t.to_string());
            assert_eq!(run_o(TransformOp::DateToUnix, &iso), t.to_string(), "{iso}");
        }
        // Formatos aceitos.
        for s in [
            "2026-12-03T14:05:09Z",
            "2026-12-03 14:05:09+00:00",
            "2026-12-03T11:05:09-03:00",
            "2026-12-03T11:05:09.999-0300",
            "03/12/2026 11:05:09",
            "3/12/2026 11:05:09",
        ] {
            assert_eq!(run_o(TransformOp::DateToUnix, s), "1796306709", "{s}");
        }
        assert_eq!(run_o(TransformOp::DateToUnix, "2026-12-03"), "1796266800");
        // O formato por extenso que "Unix → texto" gera volta ao mesmo número.
        for t in [0i64, -1, 951_782_400, 1_796_306_709] {
            let long = run_o(TransformOp::UnixToText, &t.to_string());
            assert_eq!(
                run_o(TransformOp::DateToUnix, &long),
                t.to_string(),
                "{long}"
            );
        }
        for s in [
            "quinta-feira, 3 de dezembro de 2026, 14:05:09 (UTC+00:00)",
            "Quinta-Feira, 3 de Dezembro de 2026, 14:05:09 (UTC)",
            "3 de dezembro de 2026, 11:05:09 (UTC-03:00)",
            "3 de dezembro de 2026, 11:05:09",
            "3 de dezembro de 2026 às 11:05:09",
            "quinta, 03 de dezembro de 2026 11:05:09",
        ] {
            assert_eq!(run_o(TransformOp::DateToUnix, s), "1796306709", "{s}");
        }
        // Sem hora: meia-noite local.
        assert_eq!(
            run_o(TransformOp::DateToUnix, "3 de dezembro de 2026"),
            "1796266800"
        );
        assert_eq!(
            run_o(TransformOp::DateToUnix, "1º de março de 2026"),
            run_o(TransformOp::DateToUnix, "2026-03-01")
        );
        assert_eq!(
            run_o(TransformOp::DateToUnix, "1 de marco de 2026"),
            run_o(TransformOp::DateToUnix, "2026-03-01")
        );
        assert_eq!(
            run_o(TransformOp::DateToUnix, "03/12/2026 11:05"),
            "1796306700"
        );
    }

    #[test]
    fn invalid_dates_and_timestamps() {
        for s in ["abc", "12.5", "1e9", "--1", "99999999999999999999"] {
            assert!(apply(TransformOp::UnixToDate, s).is_err(), "{s}");
        }
        assert!(err(TransformOp::UnixToDate, "999999999999").contains("faixa"));
        for s in [
            "2026-02-30",
            "2025-02-29",
            "2026-13-01",
            "31/04/2026",
            "2026-12-03T24:00",
            "2026-12-03T12:60",
            "ontem",
            "2026/12/03",
            "2026-12-03T10:00+25:00",
        ] {
            assert!(apply(TransformOp::DateToUnix, s).is_err(), "{s}");
        }
        assert!(apply(TransformOp::DateToUnix, "2024-02-29").is_ok());
        for s in [
            "2026-12-03T14:05:09.lixo",
            "2026-12-03T14:05:09.",
            "2026-12-03T14:05.9",
            "2026-12-03T14:05:09+0:300",
            "2026-12-03T14:05:09+03:",
            "2026-12-03T14:05:09+03::00",
            "3 de dezembro de 2026 (UTC+💥)",
            "31 de abril de 2026",
            "3 de dezembru de 2026",
            "3 de dezembro de 26",
            "3 de dezembro de 2026, 25:00",
            "3 de dezembro de 2026 (UTC+99:00)",
            "3 de dezembro de 2026 (BRT)",
            "dia 3 de dezembro",
        ] {
            assert!(apply(TransformOp::DateToUnix, s).is_err(), "{s}");
        }
        // Um número Unix selecionado: aviso claro, não "data não reconhecida".
        for s in ["1796306709", " 1796306709123\n", "-1"] {
            let e = err(TransformOp::DateToUnix, s);
            assert!(e.contains("já é um número Unix"), "{s}: {e}");
        }
        assert!(err(TransformOp::DateToUnix, "ontem").contains("3 de dezembro de 2026"));
    }

    #[test]
    fn now_generators_use_options() {
        let o = opts();
        assert_eq!(
            apply_with(TransformOp::NowUnix, "", &o),
            Ok(TransformOutput::Text("1796306709".into()))
        );
        assert_eq!(
            apply_with(TransformOp::NowIso, "", &o),
            Ok(TransformOutput::Text("2026-12-03T11:05:09-03:00".into()))
        );
        // Relógio do sistema: depois de 2026-01-01.
        let Ok(TransformOutput::Text(now)) = apply(TransformOp::NowUnix, "") else {
            panic!("agora");
        };
        assert!(now.parse::<i64>().is_ok_and(|n| n > 1_767_225_600));
    }

    #[test]
    fn qr_code_is_a_png() {
        let Ok(TransformOutput::Image(png)) =
            apply(TransformOp::QrCode, "https://exemplo.com.br/ação\n")
        else {
            panic!("imagem");
        };
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let decoder = png::Decoder::new(std::io::Cursor::new(&png));
        let reader = decoder.read_info().expect("png válido");
        let info = reader.info();
        assert_eq!(info.width, info.height);
        // Versão ≥ 1 (21 módulos) + margem, em múltiplos da escala.
        assert!(info.width as usize >= (21 + 2 * QR_QUIET) * QR_SCALE);
        assert_eq!(info.width as usize % QR_SCALE, 0);
        assert_eq!(
            apply(TransformOp::QrCode, " \n"),
            Err(TransformError::Empty)
        );
        assert!(err(TransformOp::QrCode, &"x".repeat(5000)).contains("longo demais"));
    }
}
