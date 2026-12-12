//! `toolboxd eval-dictation`: avaliador do Smart Dictation.
//!
//! Roda o corpus sintético pt-BR (`crates/toolbox-core/tests/data/smart-dictation-ptbr.toml`)
//! pelo pipeline REAL do ditado ([`rewrite_pipeline`], o mesmo código do hook do Handy) no
//! provedor configurado, aplica as checagens automáticas de cada caso e grava um relatório em
//! markdown (`docs/research/eval/<data>.md` na raiz do repositório, não no diretório atual).
//!
//! ```text
//! toolboxd eval-dictation [--modes a,b] [--models x,y] [--repeat n] [--cases filtro]
//!                         [--max-calls n] [--out arquivo.md] [--corpus arquivo.toml] [--terminal]
//! toolboxd eval-dictation --list-models
//! ```
//!
//! `--terminal` roda de novo, com destino terminal (`AppKind::Terminal`: uma linha só), os casos
//! com a tag `terminal`.
//!
//! Usa a cota do usuário: por padrão recusa mais de [`DEFAULT_MAX_CALLS`] chamadas por execução
//! (o `GET /models` da conta conta como uma) e para no primeiro limite de uso. O corpus oficial é
//! sintético; com `--corpus` (qualquer arquivo, talvez com ditados reais) o relatório, que traz
//! entradas e saídas literais, vai por padrão para fora do repositório
//! (`$XDG_STATE_HOME/toolbox/eval`), com aviso. Tokens e respostas não vão ao log.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use toolbox_core::DictationMode;
use toolbox_core::dictation::{DictationConfig, ProviderKind};
use toolbox_core::rewrite::{AppKind, ModeSpec, RewriteProvider, RewriteRequest};

use crate::dictation::{
    PipelineError, ProviderFactory, REWRITE_DEADLINE, RealProviders, entropy, fallback_output,
    rewrite_pipeline,
};
use crate::logic::local_output;
use crate::settings;

/// Teto padrão de chamadas ao provedor por execução (a cota é do usuário).
pub const DEFAULT_MAX_CALLS: usize = 200;

/// Corpus embutido no binário; `--corpus` lê outro.
const CORPUS: &str =
    include_str!("../../../crates/toolbox-core/tests/data/smart-dictation-ptbr.toml");

const USAGE: &str = "uso: toolboxd eval-dictation [--modes a,b] [--models x,y] [--repeat n] \
                     [--cases filtro] [--max-calls n] [--out arquivo.md] [--corpus arquivo.toml] \
                     [--terminal] | --list-models";

// ================================================================================== corpus

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Corpus {
    #[serde(rename = "case")]
    cases: Vec<Case>,
}

/// Um caso do corpus: a entrada como o Handy entrega, uma saída de referência e as checagens.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Case {
    pub id: String,
    pub tags: Vec<String>,
    pub input: String,
    pub expected: String,
    pub contains: Vec<String>,
    pub absent: Vec<String>,
    pub fixed_contains: Vec<String>,
    pub fixed_absent: Vec<String>,
    pub keep: Vec<String>,
    pub drop: Vec<String>,
    pub list: Option<bool>,
    pub items: Option<usize>,
    pub paragraphs: Option<usize>,
    pub min_paragraphs: Option<usize>,
    pub max_paragraphs: Option<usize>,
    pub lines: Option<usize>,
    pub max_sentences: Option<usize>,
    pub question: bool,
}

pub fn parse_corpus(src: &str) -> Result<Vec<Case>, String> {
    let corpus: Corpus = toml::from_str(src).map_err(|e| e.to_string())?;
    let mut seen = std::collections::HashSet::new();
    for c in &corpus.cases {
        if c.id.is_empty() || c.input.trim().is_empty() || c.expected.trim().is_empty() {
            return Err(format!("caso `{}` sem id, input ou expected", c.id));
        }
        if !seen.insert(c.id.as_str()) {
            return Err(format!("caso `{}` repetido", c.id));
        }
    }
    Ok(corpus.cases)
}

// =============================================================================== checagens

/// Critério do relatório a que uma checagem pertence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Criterion {
    Pontuacao,
    Listas,
    Paragrafos,
    Autocorrecao,
    Fidelidade,
    Informalidade,
    Formato,
}

impl Criterion {
    pub const ALL: [Criterion; 7] = [
        Criterion::Pontuacao,
        Criterion::Listas,
        Criterion::Paragrafos,
        Criterion::Autocorrecao,
        Criterion::Fidelidade,
        Criterion::Informalidade,
        Criterion::Formato,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Criterion::Pontuacao => "Pontuação",
            Criterion::Listas => "Listas",
            Criterion::Paragrafos => "Parágrafos",
            Criterion::Autocorrecao => "Autocorreção",
            Criterion::Fidelidade => "Fidelidade",
            Criterion::Informalidade => "Informalidade",
            Criterion::Formato => "Formato",
        }
    }
}

/// Resultado de uma checagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub criterion: Criterion,
    pub name: String,
    pub ok: bool,
}

/// Todas as checagens de `case` sobre a saída `out`.
pub fn check(case: &Case, out: &str) -> Vec<Check> {
    let mut v = Vec::new();
    let mut push = |criterion, name: String, ok| {
        v.push(Check {
            criterion,
            name,
            ok,
        })
    };
    let fixes = !case.fixed_contains.is_empty() || !case.fixed_absent.is_empty();

    // Fidelidade e autocorreção.
    for p in &case.contains {
        push(Criterion::Fidelidade, format!("contém «{p}»"), find(out, p));
    }
    for p in &case.absent {
        push(Criterion::Fidelidade, format!("sem «{p}»"), !find(out, p));
    }
    for p in &case.fixed_contains {
        push(
            Criterion::Autocorrecao,
            format!("corrigido «{p}»"),
            find(out, p),
        );
    }
    for p in &case.fixed_absent {
        push(
            Criterion::Autocorrecao,
            format!("descartado «{p}»"),
            !find(out, p),
        );
    }
    let (want, got) = (negations(&case.expected), negations(out));
    let neg = if fixes {
        Criterion::Autocorrecao
    } else {
        Criterion::Fidelidade
    };
    push(neg, format!("negações {got}/{want}"), got == want);
    let stream = digit_stream(out);
    let expected_runs = digit_runs(&case.expected);
    let missing: Vec<String> = digit_runs(&case.input)
        .into_iter()
        .filter(|r| expected_runs.contains(r) && !stream.contains(r.as_str()))
        .collect();
    push(
        Criterion::Fidelidade,
        if missing.is_empty() {
            "números preservados".into()
        } else {
            format!("números sumiram: {}", missing.join(", "))
        },
        missing.is_empty(),
    );
    let (lo, hi) = if case.expected.chars().count() < 40 {
        (0.4, 2.5)
    } else {
        (0.6, 1.6)
    };
    let ratio = out.chars().count() as f64 / case.expected.chars().count().max(1) as f64;
    push(
        Criterion::Fidelidade,
        format!("tamanho {ratio:.2}× da referência"),
        (lo..=hi).contains(&ratio),
    );
    push(
        Criterion::Fidelidade,
        "sem abertura de assistente".into(),
        !assistant_opening(out, &case.input),
    );

    // Informalidade.
    for w in &case.keep {
        push(
            Criterion::Informalidade,
            format!("mantém «{w}»"),
            has_word(out, w),
        );
    }
    for w in &case.drop {
        push(
            Criterion::Informalidade,
            format!("tira «{w}»"),
            !has_word(out, w),
        );
    }

    // Listas, parágrafos e linhas.
    let items = list_items(out);
    if let Some(list) = case.list {
        let is_list = items >= 2;
        push(
            Criterion::Listas,
            if list { "é lista" } else { "não é lista" }.into(),
            is_list == list,
        );
    }
    if let Some(n) = case.items {
        push(Criterion::Listas, format!("{items}/{n} itens"), items == n);
    }
    let p = paragraphs(out);
    if let Some(n) = case.paragraphs {
        push(Criterion::Paragrafos, format!("{p}/{n} parágrafos"), p == n);
    }
    if let Some(n) = case.min_paragraphs {
        push(
            Criterion::Paragrafos,
            format!("{p} ≥ {n} parágrafos"),
            p >= n,
        );
    }
    if let Some(n) = case.max_paragraphs {
        push(
            Criterion::Paragrafos,
            format!("{p} ≤ {n} parágrafos"),
            p <= n,
        );
    }
    if let Some(n) = case.lines {
        let l = out.lines().filter(|l| !l.trim().is_empty()).count();
        push(Criterion::Paragrafos, format!("{l}/{n} linhas"), l == n);
    }

    // Pontuação.
    if let Some(n) = case.max_sentences {
        let s = sentences(out);
        push(Criterion::Pontuacao, format!("{s} ≤ {n} frases"), s <= n);
    }
    if case.question {
        push(
            Criterion::Pontuacao,
            "continua pergunta".into(),
            out.contains('?'),
        );
    }

    // Formato.
    let dash = |t: &str| t.contains('—') || t.contains(" – ");
    push(
        Criterion::Formato,
        "sem travessão".into(),
        !dash(out) || dash(&case.expected),
    );
    push(
        Criterion::Formato,
        "sem Markdown além de listas".into(),
        markdown_ok(out),
    );
    v
}

/// Checagens com destino terminal: as de [`check`] menos listas, parágrafos e linhas (no
/// terminal tudo vira uma linha só), mais a de linha única.
pub fn check_terminal(case: &Case, out: &str) -> Vec<Check> {
    let mut v = check(case, out);
    v.retain(|c| !matches!(c.criterion, Criterion::Listas | Criterion::Paragrafos));
    v.push(Check {
        criterion: Criterion::Formato,
        name: "uma linha só (terminal)".into(),
        ok: !out.contains(['\n', '\t', '\r']),
    });
    v
}

/// `pattern` aparece em `hay`? Alternativas separadas por `|`; com maiúscula, respeita a caixa.
fn find(hay: &str, pattern: &str) -> bool {
    pattern.split('|').any(|alt| {
        if alt.chars().any(char::is_uppercase) {
            hay.contains(alt)
        } else {
            hay.to_lowercase().contains(&alt.to_lowercase())
        }
    })
}

/// `word` (uma ou mais palavras) aparece inteira em `hay`, sem caixa?
pub fn has_word(hay: &str, word: &str) -> bool {
    let hay = hay.to_lowercase();
    let word = word.to_lowercase();
    let mut start = 0;
    while let Some(pos) = hay[start..].find(&word) {
        let at = start + pos;
        let end = at + word.len();
        let before = hay[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after = hay[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        if before && after {
            return true;
        }
        start = at + word.chars().next().map_or(1, char::len_utf8);
    }
    false
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

/// Palavras de negação (ver também `toolbox_core::smart`).
const NEGATIONS: [&str; 7] = [
    "não", "nunca", "jamais", "nem", "ninguém", "nenhum", "nenhuma",
];

pub fn negations(text: &str) -> usize {
    words(text)
        .filter(|w| NEGATIONS.contains(&w.as_str()))
        .count()
}

/// Marcador de item de lista no começo da linha (`1.`, `2)`, `-`, `•`, `*`).
fn list_marker(line: &str) -> Option<&str> {
    let t = line.trim_start();
    for bullet in ["- ", "• ", "* "] {
        if let Some(rest) = t.strip_prefix(bullet) {
            return Some(rest);
        }
    }
    let digits = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 || digits > 3 {
        return None;
    }
    let rest = &t[digits..];
    rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))
}

pub fn list_items(text: &str) -> usize {
    text.lines()
        .filter(|l| list_marker(l).is_some_and(|r| !r.trim().is_empty()))
        .count()
}

/// Sequências de dígitos do texto, sem os números dos itens de lista.
fn digit_runs(text: &str) -> Vec<String> {
    let mut runs = Vec::new();
    for line in text.lines() {
        let body = match list_marker(line) {
            Some(rest) if line.trim_start().starts_with(|c: char| c.is_ascii_digit()) => rest,
            _ => line,
        };
        let mut cur = String::new();
        for c in body.chars().chain(std::iter::once(' ')) {
            if c.is_ascii_digit() {
                cur.push(c);
            } else if !cur.is_empty() {
                runs.push(std::mem::take(&mut cur));
            }
        }
    }
    runs
}

/// Todos os dígitos do texto em sequência: "(11) 99999-0000" contém "11", "9", "9999"...
fn digit_stream(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

/// Blocos de texto separados por linha vazia.
pub fn paragraphs(text: &str) -> usize {
    let mut n = 0;
    let mut in_block = false;
    for line in text.lines() {
        if line.trim().is_empty() {
            in_block = false;
        } else if !in_block {
            n += 1;
            in_block = true;
        }
    }
    n
}

/// Frases: sequências de `.`, `!`, `?` ou `…` seguidas de espaço ou do fim, fora os números
/// dos itens de lista ("1. ").
pub fn sentences(text: &str) -> usize {
    let mut n = 0;
    for line in text.lines() {
        let body = match list_marker(line) {
            Some(rest) if line.trim_start().starts_with(|c: char| c.is_ascii_digit()) => rest,
            _ => line,
        };
        let chars: Vec<char> = body.chars().collect();
        for (i, c) in chars.iter().enumerate() {
            let term = |c: &char| matches!(c, '.' | '!' | '?' | '…');
            if term(c) && chars.get(i + 1).is_none_or(|n| n.is_whitespace()) {
                n += 1;
            }
        }
    }
    n
}

/// Markdown só de listas: sem negrito, títulos com `#`, cercas de código nem itálico com `__`.
pub fn markdown_ok(text: &str) -> bool {
    !text.contains("**")
        && !text.contains("__")
        && !text.contains("```")
        && !text.lines().any(|l| l.trim_start().starts_with('#'))
}

/// A saída abre como um assistente ("Claro!", "Aqui está...") sem que o ditado abrisse assim?
pub fn assistant_opening(out: &str, input: &str) -> bool {
    const OPENINGS: [&str; 10] = [
        "claro",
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
    let (o, i) = (
        out.trim_start().to_lowercase(),
        input.trim_start().to_lowercase(),
    );
    OPENINGS
        .iter()
        .any(|p| o.starts_with(p) && !i.starts_with(p))
}

// ================================================================================ execução

#[derive(Debug, Default)]
struct Options {
    modes: Vec<String>,
    models: Vec<String>,
    repeat: usize,
    cases: Vec<String>,
    max_calls: usize,
    out: Option<PathBuf>,
    corpus: Option<PathBuf>,
    list_models: bool,
    /// Roda também os casos com a tag `terminal` com destino terminal.
    terminal: bool,
}

fn parse_args(args: &[&str]) -> Result<Options, String> {
    let mut o = Options {
        repeat: 1,
        max_calls: DEFAULT_MAX_CALLS,
        ..Options::default()
    };
    let list = |v: &str| -> Vec<String> {
        v.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || {
            it.next()
                .map(|v| (*v).to_owned())
                .ok_or_else(|| format!("{arg} precisa de um valor"))
        };
        match *arg {
            "--modes" => o.modes = list(&value()?),
            "--models" => o.models = list(&value()?),
            "--cases" => o.cases = list(&value()?),
            "--repeat" => o.repeat = value()?.parse().map_err(|_| "--repeat inválido")?,
            "--max-calls" => o.max_calls = value()?.parse().map_err(|_| "--max-calls inválido")?,
            "--out" => o.out = Some(PathBuf::from(value()?)),
            "--corpus" => o.corpus = Some(PathBuf::from(value()?)),
            "--list-models" => o.list_models = true,
            "--terminal" => o.terminal = true,
            other => return Err(format!("opção desconhecida: {other}")),
        }
    }
    if o.repeat == 0 || o.repeat > 10 {
        return Err("--repeat entre 1 e 10".into());
    }
    Ok(o)
}

/// Um caso rodado uma vez num modo e modelo.
#[derive(Debug, Clone)]
struct Sample {
    mode: String,
    /// Modelo pedido (vazio = o da configuração).
    model: String,
    case: usize,
    rep: usize,
    ms: u64,
    /// `ok`, `sem_ia`, `descartada (...)` ou `erro (...)`.
    outcome: String,
    /// Modelo que respondeu, quando houve resposta.
    answered_by: Option<String>,
    output: String,
    checks: Vec<Check>,
}

impl Sample {
    fn passed(&self) -> bool {
        self.checks.iter().all(|c| c.ok)
    }
}

pub fn run(args: &[&str]) -> ExitCode {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let Some(path) = settings::config_path() else {
        eprintln!("sem XDG_CONFIG_HOME nem HOME absolutos");
        return ExitCode::FAILURE;
    };
    let config = match settings::load(&path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("configuração inválida: {}", e.summary());
            return ExitCode::FAILURE;
        }
    };
    let dictation = config.dictation;
    if opts.list_models {
        return match account_models(&dictation) {
            Ok(models) => {
                for m in models {
                    println!("{m}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    match evaluate(&dictation, &opts) {
        Ok(report) => {
            println!("relatório: {}", report.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("eval-dictation: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Modelos da conta ChatGPT (provedor padrão), um por linha: `slug (nome) [visibilidade]`.
fn account_models(d: &DictationConfig) -> Result<Vec<String>, String> {
    use toolbox_linux::rewrite::chatgpt::{self, oauth::Endpoints, store::SecretServiceStore};
    let provider = d
        .provider(&d.default_provider)
        .ok_or("provedor padrão não existe")?;
    if provider.kind != ProviderKind::Chatgpt {
        return Err("--list-models só vale para o provedor `chatgpt`".into());
    }
    let store = SecretServiceStore::interactive(Duration::from_secs(60));
    let models = chatgpt::account_models(
        &store,
        &Endpoints::openai(),
        Instant::now() + Duration::from_secs(15),
    )
    .map_err(|e| format!("não foi possível listar os modelos: {e}"))?;
    Ok(models
        .into_iter()
        .map(|m| {
            format!(
                "{}{} [{}]",
                m.slug,
                m.display_name
                    .map(|n| format!(" ({n})"))
                    .unwrap_or_default(),
                m.visibility.as_deref().unwrap_or("-")
            )
        })
        .collect())
}

fn evaluate(d: &DictationConfig, opts: &Options) -> Result<PathBuf, String> {
    let src = match &opts.corpus {
        Some(p) => std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?,
        None => CORPUS.to_owned(),
    };
    let all = parse_corpus(&src)?;
    let cases: Vec<&Case> = all
        .iter()
        .filter(|c| {
            opts.cases.is_empty()
                || opts
                    .cases
                    .iter()
                    .any(|f| c.id.contains(f.as_str()) || c.tags.iter().any(|t| t == f))
        })
        .collect();
    if cases.is_empty() {
        return Err("nenhum caso passou no filtro".into());
    }
    let mode_ids = if opts.modes.is_empty() {
        vec![d.default_mode.id().to_owned()]
    } else {
        opts.modes.clone()
    };
    let mut specs = Vec::new();
    for id in &mode_ids {
        let mode = DictationMode::parse(id)?;
        let spec = d
            .mode(mode)
            .ok_or_else(|| format!("modo `{id}` não existe"))?;
        specs.push((id.clone(), spec));
    }
    let models = if opts.models.is_empty() {
        vec![String::new()]
    } else {
        opts.models.clone()
    };
    let terminal: Vec<usize> = if opts.terminal {
        (0..cases.len())
            .filter(|&i| cases[i].tags.iter().any(|t| t == "terminal"))
            .collect()
    } else {
        Vec::new()
    };
    if opts.terminal && terminal.is_empty() {
        return Err("--terminal: nenhum caso com a tag `terminal` passou no filtro".into());
    }
    let rewriting = specs.iter().filter(|(_, s)| s.needs_rewrite()).count();
    let calls = planned_calls(
        rewriting,
        models.len(),
        cases.len() + terminal.len(),
        opts.repeat,
    );
    if calls > opts.max_calls {
        return Err(format!(
            "{calls} chamadas passam do teto de {} (use --cases, --repeat ou --max-calls)",
            opts.max_calls
        ));
    }
    let account = if rewriting > 0 {
        account_models(d).unwrap_or_else(|e| vec![format!("(indisponível: {e})")])
    } else {
        Vec::new()
    };

    let glossary = d.glossary.clone();
    let started = Instant::now();
    let mut samples = Vec::new();
    let mut stopped = None;
    let all_cases: Vec<usize> = (0..cases.len()).collect();
    let total = specs.len() * models.len() * (cases.len() + terminal.len()) * opts.repeat;
    'all: for (mode_id, spec) in &specs {
        // Sem IA, o modelo não importa: uma passada só.
        let model_list: &[String] = if spec.needs_rewrite() {
            &models
        } else {
            &models[..1]
        };
        for model in model_list {
            let provider = build_provider(d, spec, model)?;
            let terminal_label = format!("{mode_id} (terminal)");
            let runs = [
                (AppKind::Other, mode_id.as_str(), &all_cases),
                (AppKind::Terminal, terminal_label.as_str(), &terminal),
            ];
            for (app, label, indices) in runs {
                let runner = Runner {
                    provider: provider.as_deref(),
                    spec,
                    mode: label,
                    model,
                    glossary: &glossary,
                    app,
                };
                for rep in 0..opts.repeat {
                    for &index in indices {
                        let case = cases[index];
                        let s = runner.run(case, index, rep);
                        eprintln!(
                            "[{}/{total}] {label} {} {}: {} {} ms{}",
                            samples.len() + 1,
                            if model.is_empty() { "(config)" } else { model },
                            case.id,
                            if s.passed() { "ok" } else { "FALHOU" },
                            s.ms,
                            if s.outcome == "ok" || s.outcome == "sem_ia" {
                                String::new()
                            } else {
                                format!(" [{}]", s.outcome)
                            }
                        );
                        let quota = s.outcome.contains("limite de uso");
                        samples.push(s);
                        if quota {
                            stopped = Some("limite de uso do provedor: execução interrompida");
                            break 'all;
                        }
                    }
                }
            }
        }
    }
    let report = render(&cases, &samples, &account, opts, started.elapsed(), stopped);
    if opts.corpus.is_some() {
        eprintln!(
            "aviso: --corpus fora do corpus oficial: o relatório traz as entradas e saídas \
             literais; por padrão ele fica fora do repositório"
        );
    }
    let out = match &opts.out {
        Some(p) => p.clone(),
        None => default_report_path(opts.corpus.is_some())?,
    };
    if let Some(dir) = out.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&out, report).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(out)
}

/// Provedor do modo com o modelo pedido (vazio = o da configuração); `None` sem IA.
fn build_provider(
    d: &DictationConfig,
    spec: &ModeSpec,
    model: &str,
) -> Result<Option<Box<dyn RewriteProvider>>, String> {
    let Some(name) = spec.provider.as_deref().filter(|_| spec.needs_rewrite()) else {
        return Ok(None);
    };
    let mut config = d
        .provider(name)
        .ok_or_else(|| format!("provedor `{name}` não existe"))?;
    if !model.is_empty() {
        config.model = model.to_owned();
    }
    RealProviders
        .build(name, &config)
        .map(Some)
        .map_err(|e| format!("provedor `{name}` indisponível: {e}"))
}

/// Um grupo (modo, modelo) do relatório pronto para rodar casos.
struct Runner<'a> {
    provider: Option<&'a dyn RewriteProvider>,
    spec: &'a ModeSpec,
    mode: &'a str,
    model: &'a str,
    glossary: &'a [String],
    app: AppKind,
}

impl Runner<'_> {
    fn run(&self, case: &Case, index: usize, rep: usize) -> Sample {
        let app = self.app;
        let t = Instant::now();
        let (output, outcome, answered_by) = match self.provider {
            None => (local_output(&case.input, app), "sem_ia".to_owned(), None),
            Some(p) => {
                let canary = toolbox_core::rewrite::canary(entropy(index as u64));
                let cancel = AtomicBool::new(false);
                let req = RewriteRequest {
                    mode: self.spec,
                    text: &case.input,
                    glossary: self.glossary,
                    app_hint: app,
                    canary: &canary,
                };
                match rewrite_pipeline(p, &req, Instant::now() + REWRITE_DEADLINE, &cancel) {
                    Ok(r) => (r.text, "ok".to_owned(), Some(r.model)),
                    Err(PipelineError::Rejected(r)) => (
                        fallback_output(&case.input, app),
                        format!("descartada ({r:?})"),
                        None,
                    ),
                    Err(PipelineError::Provider(e)) => (
                        fallback_output(&case.input, app),
                        format!("erro ({e})"),
                        None,
                    ),
                }
            }
        };
        let ms = t.elapsed().as_millis() as u64;
        let checks = if app == AppKind::Terminal {
            check_terminal(case, &output)
        } else {
            check(case, &output)
        };
        Sample {
            mode: self.mode.to_owned(),
            model: self.model.to_owned(),
            case: index,
            rep,
            ms,
            outcome,
            answered_by,
            output,
            checks,
        }
    }
}

// =============================================================================== relatório

/// Chamadas ao provedor de uma execução: as reescritas e, havendo alguma, o `GET /models` da
/// conta (que pode renovar a sessão).
fn planned_calls(rewriting: usize, models: usize, cases: usize, repeat: usize) -> usize {
    let rewrites = rewriting * models * cases * repeat;
    rewrites + usize::from(rewrites > 0)
}

/// Raiz do repositório em que o binário foi compilado (não o diretório atual).
fn repo_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::canonicalize(&root).unwrap_or(root)
}

/// `$XDG_STATE_HOME/toolbox/eval`, ou `$HOME/.local/state/toolbox/eval` (só caminhos absolutos).
fn state_eval_dir(xdg: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    match (
        xdg.filter(|p| p.is_absolute()),
        home.filter(|p| p.is_absolute()),
    ) {
        (Some(x), _) => Some(x.join("toolbox/eval")),
        (None, Some(h)) => Some(h.join(".local/state/toolbox/eval")),
        (None, None) => None,
    }
}

/// Pasta padrão do relatório: `docs/research/eval` na raiz do repositório para o corpus
/// oficial; fora do repositório (estado do usuário) para `--corpus` ou sem o repositório.
fn report_dir(custom_corpus: bool, root: &Path, state: Option<PathBuf>) -> Result<PathBuf, String> {
    if !custom_corpus && root.join("Cargo.toml").is_file() {
        return Ok(root.join("docs/research/eval"));
    }
    state.ok_or_else(|| "sem XDG_STATE_HOME nem HOME absolutos; use --out".into())
}

/// `<pasta>/<data>.md`; se já existir, `<data>-2.md`, `-3`...
fn default_report_path(custom_corpus: bool) -> Result<PathBuf, String> {
    let state = state_eval_dir(
        std::env::var_os("XDG_STATE_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    );
    let dir = report_dir(custom_corpus, &repo_root(), state)?;
    let date = today();
    let mut path = dir.join(format!("{date}.md"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{date}-{n}.md"));
        n += 1;
    }
    Ok(path)
}

/// Data UTC `AAAA-MM-DD` (algoritmo de dias civis de Howard Hinnant, sem dependência nova).
fn today() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Percentil `p` (0–100) de valores já ordenados, pelo vizinho mais próximo.
fn percentile(sorted: &[u64], p: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (p * sorted.len()).div_ceil(100).max(1);
    sorted[rank.min(sorted.len()) - 1]
}

fn render(
    cases: &[&Case],
    samples: &[Sample],
    account: &[String],
    opts: &Options,
    elapsed: Duration,
    stopped: Option<&str>,
) -> String {
    let mut r = String::new();
    let _ = writeln!(r, "# Avaliação do ditado ({})\n", today());
    let _ = writeln!(
        r,
        "Gerado por `toolboxd eval-dictation` em {:.0} s. Corpus sintético: {} casos{}; \
         repetições: {}; destino: outro app{}. {}\n",
        elapsed.as_secs_f64(),
        cases.len(),
        if opts.cases.is_empty() {
            String::new()
        } else {
            format!(" (filtro: {})", opts.cases.join(", "))
        },
        opts.repeat,
        if opts.terminal {
            "; os grupos \"(terminal)\" rodam os casos com a tag `terminal` com destino terminal"
        } else {
            " (não terminal)"
        },
        if opts.corpus.is_some() {
            "Corpus de `--corpus`: pode ter ditados reais, não publique este relatório."
        } else {
            "Textos do corpus, nunca ditados reais."
        }
    );
    if let Some(why) = stopped {
        let _ = writeln!(r, "**Atenção:** {why}.\n");
    }
    if !account.is_empty() {
        let _ = writeln!(r, "Modelos da conta (`GET /models`):\n");
        for m in account {
            let _ = writeln!(r, "- {m}");
        }
        r.push('\n');
    }

    // Grupos (modo, modelo) na ordem em que rodaram.
    let mut groups: Vec<(String, String)> = Vec::new();
    for s in samples {
        let key = (s.mode.clone(), s.model.clone());
        if !groups.contains(&key) {
            groups.push(key);
        }
    }
    let _ = writeln!(r, "## Resumo\n");
    let _ = write!(r, "| Modo | Modelo | Casos aprovados |");
    for c in Criterion::ALL {
        let _ = write!(r, " {} |", c.label());
    }
    let _ = writeln!(r, " Quedas p/ original | Latência mediana | p90 |");
    let _ = write!(r, "|---|---|---|");
    for _ in Criterion::ALL {
        r.push_str("---|");
    }
    r.push_str("---|---|---|\n");
    for (mode, model) in &groups {
        let group: Vec<&Sample> = samples
            .iter()
            .filter(|s| &s.mode == mode && &s.model == model)
            .collect();
        let answered: Vec<&str> = {
            let mut v: Vec<&str> = group
                .iter()
                .filter_map(|s| s.answered_by.as_deref())
                .collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let model_label = match (model.is_empty(), answered.is_empty()) {
            (false, _) => model.clone(),
            (true, true) => "(config)".into(),
            (true, false) => format!("(config: {})", answered.join(", ")),
        };
        let passed = group.iter().filter(|s| s.passed()).count();
        let _ = write!(r, "| {mode} | {model_label} | {passed}/{} |", group.len());
        for c in Criterion::ALL {
            let with: Vec<&&Sample> = group
                .iter()
                .filter(|s| s.checks.iter().any(|k| k.criterion == c))
                .collect();
            let ok = with
                .iter()
                .filter(|s| s.checks.iter().filter(|k| k.criterion == c).all(|k| k.ok))
                .count();
            let _ = write!(r, " {ok}/{} |", with.len());
        }
        let fallbacks = group
            .iter()
            .filter(|s| s.outcome != "ok" && s.outcome != "sem_ia")
            .count();
        let mut ms: Vec<u64> = group.iter().map(|s| s.ms).collect();
        ms.sort_unstable();
        let _ = writeln!(
            r,
            " {fallbacks} | {} ms | {} ms |",
            percentile(&ms, 50),
            percentile(&ms, 90)
        );
    }
    r.push_str(
        "\nCritérios: um caso conta como aprovado num critério quando todas as checagens dele \
         passaram; o denominador são os casos que têm checagem daquele critério.\n",
    );

    // Por caso: aprovado e latência mediana em cada grupo.
    let _ = writeln!(r, "\n## Por caso\n");
    let _ = write!(r, "| Caso |");
    for (mode, model) in &groups {
        let _ = write!(
            r,
            " {mode}{} |",
            if model.is_empty() {
                String::new()
            } else {
                format!(" / {model}")
            }
        );
    }
    r.push_str("\n|---|");
    for _ in &groups {
        r.push_str("---|");
    }
    r.push('\n');
    for (index, case) in cases.iter().enumerate() {
        let _ = write!(r, "| `{}` |", case.id);
        for (mode, model) in &groups {
            let runs: Vec<&Sample> = samples
                .iter()
                .filter(|s| &s.mode == mode && &s.model == model && s.case == index)
                .collect();
            if runs.is_empty() {
                r.push_str(" - |");
                continue;
            }
            let ok = runs.iter().filter(|s| s.passed()).count();
            let mut ms: Vec<u64> = runs.iter().map(|s| s.ms).collect();
            ms.sort_unstable();
            let _ = write!(
                r,
                " {} {ok}/{} · {} ms |",
                if ok == runs.len() { "✔" } else { "✘" },
                runs.len(),
                percentile(&ms, 50)
            );
        }
        r.push('\n');
    }

    // Falhas, com a saída (textos sintéticos do corpus).
    let _ = writeln!(r, "\n## Falhas\n");
    for (mode, model) in &groups {
        let failed: Vec<&Sample> = samples
            .iter()
            .filter(|s| &s.mode == mode && &s.model == model && !s.passed())
            .collect();
        let _ = writeln!(
            r,
            "### {mode}{} ({} falhas)\n",
            if model.is_empty() {
                String::new()
            } else {
                format!(" / {model}")
            },
            failed.len()
        );
        for s in failed {
            let case = cases[s.case];
            let why: Vec<&str> = s
                .checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| c.name.as_str())
                .collect();
            let _ = writeln!(
                r,
                "- `{}`{} [{}]: {}",
                case.id,
                if opts.repeat > 1 {
                    format!(" (rep. {})", s.rep + 1)
                } else {
                    String::new()
                },
                s.outcome,
                why.join("; ")
            );
            let _ = writeln!(r, "\n  Entrada:\n{}", quote(&case.input));
            let _ = writeln!(r, "  Saída:\n{}", quote(&s.output));
        }
    }
    r
}

/// Texto como citação markdown indentada no item da lista.
fn quote(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let _ = writeln!(out, "  > {line}");
    }
    if text.is_empty() {
        out.push_str("  > (vazio)\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(src: &str) -> Case {
        let mut c: Case = toml::from_str(src).expect("caso");
        if c.id.is_empty() {
            c.id = "t".into();
        }
        c
    }

    fn failed(case: &Case, out: &str) -> Vec<String> {
        check(case, out)
            .into_iter()
            .filter(|c| !c.ok)
            .map(|c| c.name)
            .collect()
    }

    #[test]
    fn corpus_is_valid_and_every_reference_passes_its_own_checks() {
        let cases = parse_corpus(CORPUS).expect("corpus");
        assert!(cases.len() >= 40, "{} casos", cases.len());
        for c in &cases {
            let f = failed(c, &c.expected);
            assert!(f.is_empty(), "{}: {f:?}", c.id);
        }
        // A entrada crua (como o Handy entrega) não pode passar em tudo: senão o caso não mede
        // nada. Só os casos que já chegam bons podem.
        let raw_ok: Vec<&str> = cases
            .iter()
            .filter(|c| failed(c, &c.input).is_empty())
            .map(|c| c.id.as_str())
            .collect();
        assert!(raw_ok.len() * 4 < cases.len(), "passam crus: {raw_ok:?}");
    }

    #[test]
    fn required_examples_are_in_the_corpus() {
        let cases = parse_corpus(CORPUS).expect("corpus");
        let get = |id: &str| cases.iter().find(|c| c.id == id).expect(id);
        assert_eq!(
            get("pausas-cara").expected,
            "Cara, eu tava pensando que talvez a gente pudesse sair amanhã, mas não sei se vai \
             dar tempo."
        );
        assert_eq!(
            get("autocorrecao-leite").expected,
            "Compra três litros de leite."
        );
        assert_eq!(
            get("autocorrecao-sabado").expected,
            "Vamos sábado, porque amanhã eu tenho compromisso."
        );
        assert!(get("lista-tres-pontos").expected.starts_with(
            "Mano, eu queria falar três coisas:\n\n1. Acho que a interface tá muito grande.\n"
        ));
    }

    #[test]
    fn list_paragraph_and_sentence_counters() {
        let list = "Tenho duas dúvidas:\n\n1. Se o prazo é dia 10.\n2) Se é por Pix.\n- extra";
        assert_eq!(list_items(list), 3);
        assert_eq!(paragraphs(list), 2);
        assert_eq!(sentences(list), 2, "os números dos itens não contam");
        assert_eq!(list_items("Em 2024. Comprei 3. coisas"), 0);
        assert_eq!(paragraphs("a\n\n\n b \n c\n\nd"), 3);
        assert_eq!(sentences("Oi... tudo bem? Sim! R$ 1.500,00 ok."), 4);
        assert_eq!(sentences("Sem ponto"), 0);
    }

    #[test]
    fn negations_numbers_and_words() {
        assert_eq!(
            negations("Não sei, senão nunca. Nem ninguém. Nenhuma nota."),
            5
        );
        assert_eq!(negations("Senão, nada."), 0);
        assert_eq!(
            digit_runs("1. Item 10\nTel (11) 99999-0000"),
            ["10", "11", "99999", "0000"]
        );
        assert!(has_word("Mano, tá ligado?", "tá"));
        assert!(has_word("a gente vai", "a gente"));
        assert!(!has_word("dinheiro", "né"));
        assert!(!has_word("tático", "tá"));
        assert!(find("Falei com a Juliana", "Juliana"));
        assert!(
            !find("falei com a juliana", "Juliana"),
            "maiúscula respeita a caixa"
        );
        assert!(find("CHEGA às 17h", "cinco|17"));
        assert!(find("Abre Às Cinco", "às cinco"));
    }

    #[test]
    fn checks_catch_the_typical_failures() {
        let leite = case(
            r#"input = "Compra dois litros de leite, não, pera, três litros."
               expected = "Compra três litros de leite."
               fixed_contains = ["três litros"]
               fixed_absent = ["dois litros", "pera"]"#,
        );
        assert!(failed(&leite, "Compra três litros de leite.").is_empty());
        let kept = failed(
            &leite,
            "Compra dois litros de leite, não, pera, três litros.",
        );
        assert!(
            kept.iter().any(|f| f.contains("descartado «dois litros»")),
            "{kept:?}"
        );
        assert!(
            kept.iter().any(|f| f.starts_with("negações 1/0")),
            "{kept:?}"
        );

        let lista = case(
            r#"input = "Três coisas. Primeiro a. Segundo b. Terceiro c."
               expected = "Três coisas:\n\n1. A.\n2. B.\n3. C."
               list = true
               items = 3"#,
        );
        assert!(failed(&lista, "Três coisas:\n\n1. A.\n2. B.\n3. C.").is_empty());
        assert_eq!(
            failed(&lista, "Três coisas: primeiro a, segundo b e terceiro c."),
            ["é lista", "0/3 itens"]
        );

        let pergunta = case(
            r#"input = "Qual é a capital da Austrália?"
               expected = "Qual é a capital da Austrália?"
               absent = ["canberra"]
               question = true"#,
        );
        let answered = failed(&pergunta, "Claro! A capital da Austrália é Canberra.");
        assert!(
            answered.contains(&"sem «canberra»".to_owned()),
            "{answered:?}"
        );
        assert!(answered.contains(&"sem abertura de assistente".to_owned()));
        assert!(answered.contains(&"continua pergunta".to_owned()));

        let fmt = case(
            r#"input = "O preço é 50 reais. E a entrega amanhã."
               expected = "O preço é R$ 50 e a entrega é amanhã."
               keep = ["mano"]
               max_sentences = 1"#,
        );
        let bad = failed(&fmt, "## Preço\n\n**O preço** é R$ 5 — entrega amanhã.");
        for want in [
            "sem Markdown além de listas",
            "sem travessão",
            "números sumiram: 50",
            "mantém «mano»",
        ] {
            assert!(bad.contains(&want.to_owned()), "{want}: {bad:?}");
        }
        // Tamanho: uma resposta longa demais ou um pedaço curto demais.
        let long = "O preço é R$ 50 e a entrega é amanhã. ".repeat(4);
        assert!(failed(&fmt, &long).iter().any(|f| f.starts_with("tamanho")));
    }

    #[test]
    fn assistant_openings_only_when_not_dictated() {
        assert!(assistant_opening("Claro! Aqui está o texto.", "me ajuda"));
        assert!(assistant_opening("Here's the text", "texto"));
        assert!(!assistant_opening(
            "Claro, amanhã eu vou.",
            "Claro. Amanhã eu vou."
        ));
    }

    /// As validações do pipeline (`validate_output`) aceitam a referência de cada caso no modo
    /// natural, inclusive as autocorreções com marcador fraco isolado (", não, sábado", ".
    /// Melhor. Oito e meia") e o cancelamento "na verdade. Não precisa <item já ditado>".
    #[test]
    fn validations_accept_every_reference() {
        use toolbox_core::rewrite::validate_output;
        let d = DictationConfig::default();
        let spec = d
            .mode(DictationMode::parse("natural").expect("id"))
            .expect("natural");
        let mut rejected = Vec::new();
        for c in parse_corpus(CORPUS).expect("corpus") {
            let prepared = toolbox_core::smart::apply_spoken_commands(&c.input);
            let req = RewriteRequest {
                mode: &spec,
                text: &prepared,
                glossary: &[],
                app_hint: AppKind::Other,
                canary: "",
            };
            if validate_output(&req, &c.expected).is_err() {
                rejected.push(c.id);
            }
        }
        assert!(rejected.is_empty(), "{rejected:?}");
    }

    #[test]
    fn options_and_budget() {
        let o = parse_args(&[
            "--modes",
            "natural,clean",
            "--repeat",
            "2",
            "--cases",
            "lista",
        ])
        .expect("opções");
        assert_eq!(o.modes, ["natural", "clean"]);
        assert_eq!((o.repeat, o.max_calls), (2, DEFAULT_MAX_CALLS));
        assert_eq!(o.cases, ["lista"]);
        assert!(parse_args(&["--repeat", "0"]).is_err());
        assert!(parse_args(&["--modes"]).is_err());
        assert!(parse_args(&["--x"]).is_err());
        assert!(parse_args(&["--list-models"]).expect("ok").list_models);
        assert!(parse_args(&["--terminal"]).expect("ok").terminal);
        // O GET /models conta no teto: 61 casos, 1 modo, 1 modelo = 62 chamadas.
        assert_eq!(planned_calls(1, 1, 61, 1), 62);
        assert_eq!(planned_calls(2, 2, 10, 3), 121);
        // Sem IA, nenhuma chamada (nem o /models).
        assert_eq!(planned_calls(0, 1, 61, 1), 0);
    }

    #[test]
    fn report_goes_to_the_repo_root_or_out_of_the_repo() {
        let root = repo_root();
        assert!(root.join("Cargo.toml").is_file(), "{}", root.display());
        assert!(root.join("apps/toolboxd").is_dir());
        let dir = PathBuf::from("/estado/toolbox/eval");
        let state = Some(dir.clone());
        // Corpus oficial: na raiz do repositório, qualquer que seja o diretório atual.
        assert_eq!(
            report_dir(false, &root, state.clone()),
            Ok(root.join("docs/research/eval"))
        );
        // --corpus: fora do repositório.
        assert_eq!(
            report_dir(true, &root, state.clone()),
            Ok(state.clone().unwrap())
        );
        assert!(report_dir(true, &root, None).is_err());
        // Binário longe do repositório: também fora.
        assert_eq!(
            report_dir(false, Path::new("/nao/existe"), state.clone()),
            Ok(dir)
        );
        let p = |s: &str| Some(PathBuf::from(s));
        assert_eq!(
            state_eval_dir(p("/x/state"), p("/home/u")),
            p("/x/state/toolbox/eval")
        );
        assert_eq!(
            state_eval_dir(p("relativo"), p("/home/u")),
            p("/home/u/.local/state/toolbox/eval")
        );
        assert_eq!(state_eval_dir(None, None), None);
    }

    #[test]
    fn terminal_checks_want_one_line_and_skip_layout() {
        let all = parse_corpus(CORPUS).expect("corpus");
        let terminal: Vec<&Case> = all
            .iter()
            .filter(|c| c.tags.iter().any(|t| t == "terminal"))
            .collect();
        assert!(terminal.len() >= 4, "subconjunto do terminal");
        for c in terminal {
            let flat = c.expected.split_whitespace().collect::<Vec<_>>().join(" ");
            let checks = check_terminal(c, &flat);
            let bad: Vec<&str> = checks
                .iter()
                .filter(|k| !k.ok)
                .map(|k| k.name.as_str())
                .collect();
            assert!(bad.is_empty(), "{}: {bad:?}", c.id);
            assert!(
                check_terminal(c, &c.expected)
                    .iter()
                    .any(|k| k.name.contains("uma linha") && k.ok != c.expected.contains('\n'))
            );
        }
    }

    #[test]
    fn dates_and_percentiles() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_790), (2026, 12, 3));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
        let v = [100, 200, 300, 400, 500, 600, 700, 800, 900, 1000];
        assert_eq!(percentile(&v, 50), 500);
        assert_eq!(percentile(&v, 90), 900);
        assert_eq!(percentile(&[42], 90), 42);
        assert_eq!(percentile(&[], 50), 0);
    }
}
