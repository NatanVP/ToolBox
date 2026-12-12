# Estúdio — Leva 1 (Texto, Dev e Dados) — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Uma janela própria (`toolbox-studio`) que recebe o texto selecionado pelo menu radial e oferece 47 ferramentas de Texto, Dev e Dados em cadeia: original fixo à esquerda, resultado acumulando à direita, opções e coluna de quadradinhos; tudo configurável numa página nova do toolbox-settings e em pílulas de categoria, conjunto ou receita.

**Architecture:** As ferramentas são funções puras em `toolbox_core::studio`, cada uma num `ToolSpec` estático. Uma `Chain` guarda o original e os passos. O daemon ganha `Action::Studio`: lê a seleção e inicia `toolbox-studio`, mandando o texto pelo stdin. A janela é um segundo binário do pacote `toolbox-settings`, que vira lib mais dois bins e reaproveita `widgets.rs` e `window_style.rs`. A cópia passa pela IPC, para continuar valendo depois que a janela fecha.

**Tech Stack:** Rust 2024, egui/eframe 0.38, toml/toml_edit, serde_json, crates novas justificadas (regex, csv, pulldown-cmark, quick-xml, sqlformat, similar, hmac).

**Spec:** `docs/superpowers/specs/2026-12-04-estudio-leva1-design.md`. O grill com as respostas: (protótipo interno). Protótipo clicável da janela no topo de `docs/research/estudio-grill/index.html`.

## Global Constraints

- O texto (entrada, resultado, passos) nunca vai para log, arquivo, argv ou nome de thread. Logs só com id da ferramenta, bytes e ms.
- Do daemon para a janela, o texto vai só pelo stdin. Da janela para o clipboard, vai pela IPC (`studio-copy`, até `clipboard::MAX_TEXT_BYTES` = 2 MiB). Sem daemon, a janela copia sozinha e avisa.
- Entrada vinda do menu: até `transform::MAX_INPUT` (1 MiB). Saída de qualquer ferramenta: até `transform::MAX_OUTPUT` (16 MiB); se passar, vira erro `ToolError::TooLarge`.
- Nada roda com a janela fechada: o daemon não guarda estado do Estúdio além do config.
- Nenhum código, texto ou ícone copiado do jellykit; só o comportamento anotado na Task 1.
- Nenhum widget cru do egui à vista: usar `widgets.rs` (segmented, switch, card_button, primary/secondary/danger, search_field, section, number_field, slider_with_chip).
- Gates do AGENTS.md 3× com pipefail: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Cada dependência nova: uma linha de motivo no Cargo.toml, licença MIT/Apache/BSD/Unlicense/Zlib, `default-features = false` quando der.
- Comentários em português com acentos; identificadores em inglês; sem `unwrap`/`expect` fora de teste.

## Review Focus

1. **Texto com CRLF, sem quebra final ou só com espaços** passando por Limpar → Ordenar → Caixa: a quebra de linha original é preservada e nada vira string vazia por engano. Teste em Task 4.
2. **Ferramenta que falha no meio da cadeia** (JSON inválido depois de duas ferramentas boas): o Resultado mantém o texto do passo anterior, o erro aparece com linha e coluna, e os passos seguintes continuam editáveis. Teste em Task 2.
3. **Edição manual seguida de mexer nas opções de um passo anterior**: a Edição manual continua valendo e só o passo editado é refeito. Teste em Task 2.
4. **Config do Estúdio com ferramenta que não existe mais** (id renomeado, receita apontando para ela): carrega o resto, ignora o item e avisa, sem derrubar a janela nem o daemon. Teste em Task 3.
5. **Seleção vazia, binária ou de 1 MiB + 1 byte vinda do menu**: a janela abre vazia ou com aviso, e o daemon não trava nem loga o conteúdo. Teste em Task 11.

---

### Task 1 [ANÁLISE]: Levantamento das 47 ferramentas no jellykit

Abre cada ferramenta num navegador com JavaScript e anota modos, opções, padrões e casos de borda, sem copiar código.

**Files:**
- Create: `docs/research/estudio/jellykit-leva1.md`

**Interfaces:**
- Produces: para cada uma das 47 ferramentas, a seção `## <id> — <nome>` com a URL, os modos e opções (rótulo, tipo, padrão), o comportamento observado com 2 entradas de teste e o que fazer igual ou melhor. Os ids são os da tabela da Task 2. As Tasks 4 a 8 implementam a partir daqui.

- [x] **Step 1: Mapear as URLs**

Na home e nas páginas `/text/`, `/developer/` e `/data/`, achar a página de cada ferramenta da tabela da Task 2. Quando não houver uma equivalente (Remover acentos, Prefixo e sufixo, Juntar e quebrar linhas), escrever "sem equivalente — proposta própria" com opções sugeridas.

- [x] **Step 2: Abrir cada página com `agent-browser` e anotar o painel**

Run: `agent-browser open <url>`, depois o snapshot e a leitura do painel de opções. Não salvar HTML nem JS do site no repositório; só as anotações em português.

- [x] **Step 3: Testar duas entradas por ferramenta**

Uma entrada comum e uma de borda (vazia, CRLF, acentos, JSON inválido). Anotar o resultado.

- [x] **Step 4: Escrever as recomendações**

Por ferramenta: o que manter, o que cortar e o que fazer melhor (ex.: ordenação em pt-BR, `Ação` antes de `Bola`).

- [x] **Step 5: Commit**

```bash
git add docs/research/estudio/jellykit-leva1.md
git commit -m "docs(estudio): levantamento das 47 ferramentas da Leva 1 no jellykit"
```

### Task 2: Motor do Estúdio no núcleo

Tipos, registro, cadeia de passos, busca e sugestões; nenhuma ferramenta real ainda.

**Files:**
- Create: `crates/toolbox-core/src/studio/mod.rs`
- Create: `crates/toolbox-core/src/studio/tool.rs`
- Create: `crates/toolbox-core/src/studio/chain.rs`
- Create: `crates/toolbox-core/src/studio/search.rs`
- Create: `crates/toolbox-core/src/studio/detect.rs`
- Create: `crates/toolbox-core/src/studio/tools/mod.rs`
- Modify: `crates/toolbox-core/src/lib.rs`
- Test: módulos `tests` dos arquivos acima

**Interfaces:**
- Produces (em `toolbox_core::studio`):

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category { Text, Dev, Data, Images, Pdf, Design, Files }
impl Category { pub const LEVA1: [Category; 3]; pub fn label(self) -> &'static str /* "Texto", "Dev", "Dados", "Imagens", "PDF", "Design", "Arquivos" */; }

pub enum OptionKind {
    Toggle { default: bool },
    Choice { choices: &'static [(&'static str, &'static str)], default: &'static str }, // (id, rótulo)
    Text { default: &'static str, placeholder: &'static str, multiline: bool },
    Number { min: i64, max: i64, default: i64 },
}
pub struct OptionSpec { pub key: &'static str, pub label: &'static str, pub group: Option<&'static str>, pub kind: OptionKind }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OptionValue { Bool(bool), Number(i64), Text(String) } // Choice guarda o id em Text
pub type OptionValues = std::collections::BTreeMap<String, OptionValue>;

pub struct Variant { pub id: &'static str, pub label: &'static str, pub icon: &'static str, pub preset: &'static [(&'static str, &'static str)] } // (chave, valor em texto)

pub enum ToolShape { Transform, Generate, Compare }

pub struct ToolCtx<'a> {
    pub original: &'a str,          // Entrada
    pub second: Option<&'a str>,    // "colar outro texto" das ferramentas Compare
    pub now_unix: fn() -> i64,
    pub utc_offset: fn(i64) -> i32,
    pub random: fn(&mut [u8]) -> Result<(), ToolError>,
}
impl ToolCtx<'_> { pub fn system(original: &str) -> ToolCtx<'_>; }

pub enum ToolOutput {
    Text(String),
    Info(Vec<InfoRow>),             // relatório; o Resultado não muda
    Diff(Vec<DiffLine>),            // mostrado no lugar do Resultado; o Resultado não muda
    Table(Table),                   // Tabela CSV
    Tree(TreeNode),                 // JSON em árvore
}
pub struct InfoRow { pub label: String, pub value: String }
pub enum DiffKind { Same, Added, Removed }
pub struct DiffLine { pub kind: DiffKind, pub text: String }
pub struct Table { pub headers: Vec<String>, pub rows: Vec<Vec<String>> }
pub struct TreeNode { pub key: String, pub kind: &'static str /* "objeto", "lista", "texto", "número", "booleano", "nulo" */, pub preview: String, pub children: Vec<TreeNode> }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolError { Invalid { message: String }, TooLarge, MissingSecond, Random }
impl ToolError { pub fn message(&self) -> String; } // português, diz onde (linha/coluna), nunca o conteúdo

pub struct ToolSpec {
    pub id: &'static str,                // "text.clean"
    pub category: Category,
    pub also_in: &'static [Category],
    pub name: &'static str,
    pub icon: &'static str,              // glifo curto (≤ 3 caracteres), sem emoji
    pub description: &'static str,
    pub keywords: &'static [&'static str],
    pub shape: ToolShape,
    pub options: &'static [OptionSpec],
    pub variants: &'static [Variant],
    pub run: fn(&ToolCtx<'_>, &str, &OptionValues) -> Result<ToolOutput, ToolError>,
}
impl ToolSpec {
    pub fn default_values(&self) -> OptionValues;
    pub fn values_for_variant(&self, variant: &str) -> Option<OptionValues>;
    pub fn bool(values: &OptionValues, key: &str) -> bool;  // ajudantes de leitura com padrão do spec
    pub fn text<'v>(&self, values: &'v OptionValues, key: &str) -> &'v str;
    pub fn number(&self, values: &OptionValues, key: &str) -> i64;
}
pub fn tools() -> &'static [&'static ToolSpec];             // tools/mod.rs junta texto, dev e dados
pub fn tool(id: &str) -> Option<&'static ToolSpec>;
pub fn tools_in(category: Category) -> Vec<&'static ToolSpec>; // inclui also_in
/// Roda a ferramenta já com o teto de saída aplicado (MAX_OUTPUT → TooLarge).
pub fn run_tool(spec: &ToolSpec, ctx: &ToolCtx<'_>, input: &str, values: &OptionValues) -> Result<ToolOutput, ToolError>;

// chain.rs
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Step { Tool { id: String, values: OptionValues }, Manual { text: String } }
pub struct StepState { pub output: Option<ToolOutput>, pub error: Option<ToolError> }
pub struct Chain { /* original, steps, estados por passo */ }
impl Chain {
    pub fn new(original: String) -> Self;
    pub fn original(&self) -> &str;
    pub fn set_original(&mut self, text: String);              // refaz tudo
    pub fn steps(&self) -> &[Step];
    pub fn state(&self, index: usize) -> Option<&StepState>;
    pub fn push_tool(&mut self, id: &str, values: OptionValues); // se o último passo é a mesma ferramenta, só seleciona
    pub fn set_values(&mut self, index: usize, values: OptionValues); // refaz a partir de index
    pub fn edit_result(&mut self, text: String);               // cria ou atualiza o Manual do fim
    pub fn remove(&mut self, index: usize);
    pub fn truncate_after(&mut self, index: usize);            // etiqueta clicada
    pub fn undo(&mut self) -> bool;
    pub fn reset(&mut self);
    pub fn result(&self) -> &str;                              // texto do último passo que deu Text, ou o original
    pub fn text_before(&self, index: usize) -> &str;           // entrada do passo index
    pub fn last_view(&self) -> Option<&ToolOutput>;            // Info/Diff/Table/Tree do último passo
    pub fn recipe(&self) -> Vec<Step>;                          // passos sem Manual
}
pub fn run_ctx_fns() -> (fn() -> i64, fn(i64) -> i32);          // relógio e fuso do sistema, injetáveis

// search.rs
pub fn fold(s: &str) -> String;                                 // sem acento, minúsculo
pub fn search(query: &str) -> Vec<&'static ToolSpec>;           // nome, palavras-chave, variantes; ordem: prefixo do nome, depois contém

// detect.rs
pub struct Suggestion { pub tool: &'static str, pub variant: Option<&'static str>, pub label: &'static str } // "Parece JSON → Formatar"
pub fn suggest(text: &str) -> Option<Suggestion>; // JSON, CSV (≥ 2 linhas, delimitador consistente), JWT, Base64 (≥ 16 chars, só alfabeto), timestamp Unix (10 ou 13 dígitos), URL com utm_/fbclid/gclid, expressão cron de 5 campos
```

- [x] **Step 1: Escrever os testes que falham**

Com 3 ferramentas de teste registradas só em `#[cfg(test)]` (`test.upper` Transform, `test.fail` que falha com "linha 2, coluna 5", `test.info` que devolve Info):
- `chain_accumulates_on_result`: `push_tool("test.upper")` em "ab" → `result() == "AB"`; Entrada continua "ab".
- `failing_step_keeps_previous_text`: upper → fail → `result() == "AB"`, `state(1).error` com "linha 2, coluna 5".
- `manual_edit_survives_earlier_option_change`: upper → `edit_result("XY")` → `set_values(0, …)` → `result() == "XY"`.
- `push_same_tool_twice_selects`: dois `push_tool` iguais seguidos → `steps().len() == 1`.
- `truncate_after_and_undo`: 3 passos, `truncate_after(0)` → 1 passo; `undo()` → 0 e `result() == original`.
- `info_does_not_change_result`: upper → info → `result() == "AB"` e `last_view()` é `Info`.
- `run_tool_caps_output`: ferramenta de teste que devolve `MAX_OUTPUT + 1` bytes → `ToolError::TooLarge`.
- `search_ignores_accents`: `fold("Ação") == "acao"`; busca "acao" acha uma ferramenta de teste com palavra-chave "ação".
- `suggest_detects`: `{"a":1}` → JSON; `eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOjF9.sig` → JWT; `1733356800` → timestamp; `https://x.com/?utm_source=a` → URL; `*/5 * * * *` → cron; `a;b\n1;2\n3;4` → CSV; "olá mundo" → `None`.

- [x] **Step 2: Rodar e ver falhar**

Run: `cargo test -p toolbox-core studio`
Expected: falha de compilação (módulo não existe).

- [x] **Step 3: Implementar os tipos, o registro e a `Chain`**

A `Chain` guarda um `StepState` por passo e recalcula do índice alterado até o fim; `text_before(i)` é o texto do último passo `< i` que deu `Text` ou `Manual` (ou o original). `tools()` em `tools/mod.rs` começa vazio (as Tasks 4 a 8 acrescentam `text::TOOLS`, `dev::TOOLS` e `data::TOOLS`).

- [x] **Step 4: Implementar `search` e `detect`**

- [x] **Step 5: Rodar os gates 3×**

Run: `bash gates3.sh` (fmt, clippy -D warnings, test --workspace, com pipefail e checagem de FAILED)
Expected: `rodada 1 ok`, `rodada 2 ok`, `rodada 3 ok`.

- [x] **Step 6: Commit**

```bash
git add crates/toolbox-core/src/studio crates/toolbox-core/src/lib.rs
git commit -m "feat(estudio): motor com ferramentas, cadeia de passos, busca e sugestões"
```

### Task 3: Configuração do Estúdio e ação do menu

`studio.toml`, estado da janela e `Action::Studio`, validados e tolerantes a ids que sumiram.

**Files:**
- Create: `crates/toolbox-core/src/studio/config.rs`
- Modify: `crates/toolbox-core/src/studio/mod.rs`
- Modify: `crates/toolbox-core/src/action.rs`
- Modify: `crates/toolbox-core/src/menu.rs` (descrição padrão da ação)
- Modify: `crates/toolbox-core/src/config.rs` (validação do item do menu)
- Test: módulos `tests` dos arquivos acima

**Interfaces:**
- Consumes: `Category`, `tool()`, `ToolSpec::values_for_variant`, `Step` (Task 2).
- Produces:

```rust
// studio/config.rs
pub const STUDIO_FILE: &str = "studio.toml";                 // em ~/.config/toolbox/
pub const STATE_FILE: &str = "studio.toml";                  // em ~/.local/state/toolbox/
pub const LIVE_LIMIT_DEFAULT: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StudioConfig {
    pub favorites: Vec<ToolRef>,                              // ordem = ordem no topo
    pub disabled: Vec<String>,                                // ids desligados
    pub order: BTreeMap<Category, Vec<String>>,               // ordem própria por categoria
    pub defaults: BTreeMap<String, OptionValues>,             // opções de fábrica por ferramenta
    pub recipes: Vec<Recipe>,
    pub sets: Vec<ToolSet>,
    pub behavior: Behavior,
}
/// "dev.codec" ou "text.case#camel" (variante).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolRef(pub String);
impl ToolRef { pub fn tool_id(&self) -> &str; pub fn variant(&self) -> Option<&str>; }
pub struct Recipe { pub name: String, pub steps: Vec<Step> }   // só Step::Tool
pub struct ToolSet { pub name: String, pub tools: Vec<ToolRef> }
#[serde(default)]
pub struct Behavior { pub suggestions: bool /* true */, pub live_limit: usize /* LIVE_LIMIT_DEFAULT */, pub copy_and_close: bool /* true */, pub theme: Option<String> /* None = segue o toolbox-settings */ }

pub struct StudioState { pub width: f32, pub height: f32, pub last_tool: Option<String> } // nunca texto

impl StudioConfig {
    /// Lê o TOML; ids, variantes e receitas que não existem são retirados e viram avisos.
    pub fn parse(src: &str) -> Result<(StudioConfig, Vec<String>), String>;
    pub fn to_toml(&self) -> String;
    pub fn ordered(&self, category: Category) -> Vec<ToolRef>; // favoritas daquela categoria primeiro, depois a ordem própria, depois a de fábrica; sem as desligadas
    pub fn values_for(&self, tool: &ToolSpec) -> OptionValues;  // defaults do usuário sobre os de fábrica
    pub fn toggle_favorite(&mut self, r: ToolRef);
    pub fn recipe(&self, name: &str) -> Option<&Recipe>;
    pub fn set(&self, name: &str) -> Option<&ToolSet>;
}
pub fn load(dir: &Path) -> (StudioConfig, Vec<String>);         // arquivo ausente = padrão, sem aviso
pub fn save(dir: &Path, cfg: &StudioConfig) -> io::Result<()>;   // escrita atômica (tmp + rename), 0600
pub fn load_state(dir: &Path) -> StudioState;
pub fn save_state(dir: &Path, st: &StudioState) -> io::Result<()>;

// action.rs
Action::Studio {
    #[serde(default)] open: StudioOpen,
    #[serde(default, skip_serializing_if = "Option::is_none")] tool: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StudioOpen { #[default] Last, Category { category: Category }, Set { name: String }, Recipe { name: String } }
impl StudioOpen { pub fn to_arg(&self) -> String; pub fn from_arg(s: &str) -> Option<Self>; } // "last" | "category:text" | "set:<nome>" | "recipe:<nome>"
```

TOML da pílula: `action = { type = "studio", open = { kind = "category", category = "text" }, tool = "text.clean" }`.

- [x] **Step 1: Escrever os testes que falham**
- `studio_config_roundtrip`: config com favorita de variante, conjunto, receita e behavior → `to_toml` → `parse` igual.
- `unknown_tool_is_dropped_with_warning`: `favorites = ["text.nao_existe", "text.case#camel"]` → sobra só a variante, e 1 aviso que cita o id.
- `ordered_puts_favorites_first_and_hides_disabled`.
- `values_for_overrides_factory_defaults`.
- `studio_action_parses_all_open_kinds`: os 4 `kind` em TOML; `to_arg`/`from_arg` ida e volta, com nome de conjunto que tem espaço e acento.
- `studio_action_validates_tool_id`: `tool = "x.y"` inexistente → erro de validação do config com o caminho do item.
- `state_never_has_text`: `StudioState` serializado só tem `width`, `height` e `last_tool`.

- [x] **Step 2: Rodar e ver falhar**

Run: `cargo test -p toolbox-core studio::config`
Expected: falha de compilação.

- [x] **Step 3: Implementar `config.rs`, `StudioOpen` e a validação**

Descrição padrão da ação no menu: "Abre o Estúdio com o texto selecionado".

- [x] **Step 4: Gates 3×**

Run: `bash gates3.sh`
Expected: 3 rodadas ok.

- [x] **Step 5: Commit**

```bash
git add crates/toolbox-core/src
git commit -m "feat(estudio): studio.toml, estado da janela e ação studio no menu"
```

### Task 4: Ferramentas de Texto, parte 1 (11)

Limpar, Caixa, Ordenar, Localizar e substituir, Extrair, Contar, Comparar, Acentos, Prefixo e sufixo, Juntar e quebrar, Numerar.

**Files:**
- Create: `crates/toolbox-core/src/studio/tools/text.rs`
- Modify: `crates/toolbox-core/src/studio/tools/mod.rs`
- Modify: `crates/toolbox-core/Cargo.toml` (`regex`, `similar`)
- Test: `tests` de `text.rs`

**Interfaces:**
- Consumes: Task 2 (`ToolSpec`, `ToolOutput`, `run_tool`) e Task 1 (opções por ferramenta).
- Produces: `pub static TOOLS: &[&ToolSpec]` em `text.rs` com estes ids e variantes:

| id | nome | formato | variantes |
|---|---|---|---|
| `text.clean` | Limpar texto | Transform | — |
| `text.case` | Caixa (também em Dev) | Transform | upper, lower, title, sentence, camel, pascal, snake, kebab, constant, dot, path |
| `text.sort` | Ordenar linhas | Transform | az, za, natural, length, reverse, shuffle |
| `text.replace` | Localizar e substituir | Transform | — |
| `text.extract` | Extrair | Transform | urls, emails, numbers, phones, hashtags, mentions |
| `text.stats` | Contar e analisar | Transform → Info | — |
| `text.compare` | Comparar textos | Compare → Diff | — |
| `text.unaccent` | Remover acentos | Transform | — |
| `text.affix` | Prefixo e sufixo | Transform | — |
| `text.join_split` | Juntar e quebrar linhas | Transform | join, split, wrap |
| `text.number_lines` | Numerar linhas | Transform | — |

Reaproveitar as funções que já existem em `transform.rs` (caixa, ordenação `collate` pt-BR, linhas com `split_lines`/`join_lines` preservando EOL e quebra final), tornando-as `pub(crate)` em vez de duplicar.

- [x] **Step 1: Escrever os testes que falham**

Um teste por ferramenta com os valores da Task 1, mais:
- `clean_sort_case_keeps_crlf`: `"  b\r\na\r\n\r\nb\r\n"` com Limpar (aparar, vazias, duplicadas) → Ordenar az → Caixa upper = `"A\r\nB\r\n"`.
- `sort_is_pt_br`: `["bola", "Ação", "abacate"]` → `["abacate", "Ação", "bola"]`.
- `replace_regex_reports_bad_pattern`: padrão `(` → `ToolError::Invalid` sem ecoar o texto.
- `compare_uses_second_when_given`.
- `whitespace_only_input_is_not_an_error`.

- [x] **Step 2: Rodar e ver falhar**

Run: `cargo test -p toolbox-core studio::tools::text`
Expected: falha.

- [x] **Step 3: Implementar as 11 ferramentas**

- [x] **Step 4: Gates 3×**

Run: `bash gates3.sh`
Expected: 3 rodadas ok.

- [x] **Step 5: Commit**

```bash
git add crates/toolbox-core
git commit -m "feat(estudio): ferramentas de texto, parte 1"
```

### Task 5: Ferramentas de Texto, parte 2 (10)

Slug, Lorem ipsum, Ocultar dados, Invisíveis, Tags HTML, Markdown ⇄ HTML, Sumário, Texto estilizado, Formatar Markdown, Repetidas.

**Files:**
- Modify: `crates/toolbox-core/src/studio/tools/text.rs`
- Modify: `crates/toolbox-core/Cargo.toml` (`pulldown-cmark`, `pulldown-cmark-to-cmark`)
- Test: `tests` de `text.rs`

**Interfaces:**
- Consumes: Task 4 (`text.rs`, `TOOLS`).
- Produces: em `text::TOOLS`:

| id | nome | formato | variantes |
|---|---|---|---|
| `text.slug` | Slug de URL | Transform | — |
| `text.lorem` | Lorem ipsum | Generate | paragraphs, sentences, words |
| `text.redact` | Ocultar dados sensíveis | Transform | — |
| `text.invisible` | Caracteres invisíveis | Transform | show, remove |
| `text.strip_html` | Remover tags HTML | Transform | — |
| `text.markdown_html` | Markdown ⇄ HTML | Transform | to_html, to_markdown |
| `text.markdown_toc` | Sumário de Markdown | Transform | — |
| `text.fancy` | Texto estilizado | Transform | bold, italic, script, strike, upside, smallcaps, bubble, plain |
| `text.markdown_format` | Formatar Markdown | Transform | — |
| `text.repeated` | Palavras e frases repetidas | Transform → Info | — |

- [x] **Step 1: Escrever os testes que falham**
- `redact_masks_email_phone_card_cpf`: `"a@b.example 11 99999-0000 4111 1111 1111 1111 123.456.789-09"` → nenhum dígito do cartão ou CPF sobra, e a máscara mantém o tamanho.
- `fancy_roundtrip_plain`: `bold` de "Olá 1" → `plain` = "Olá 1".
- `markdown_html_is_sanitized`: `<script>` no Markdown não sai como tag executável.
- `toc_matches_github_anchors`: `## Ação rápida` → `[Ação rápida](#ação-rápida)`.
- `lorem_is_deterministic_with_seeded_random`.
- `invisible_show_marks_nbsp_and_zero_width`.

- [x] **Step 2: Rodar e ver falhar**

Run: `cargo test -p toolbox-core studio::tools::text`
Expected: falha.

- [x] **Step 3: Implementar as 10 ferramentas**

- [x] **Step 4: Gates 3×**

Run: `bash gates3.sh`
Expected: 3 rodadas ok.

- [x] **Step 5: Commit**

```bash
git add crates/toolbox-core
git commit -m "feat(estudio): ferramentas de texto, parte 2"
```

### Task 6: Ferramentas de Dev, parte 1 (9)

Codificar, Hash, JSON, YAML ⇄ JSON, XML, SQL, HTML e CSS, Regex, JWT.

**Files:**
- Create: `crates/toolbox-core/src/studio/tools/dev.rs`
- Modify: `crates/toolbox-core/src/studio/tools/mod.rs`
- Modify: `crates/toolbox-core/Cargo.toml` (`quick-xml`, `sqlformat`, `hmac`; `sha2` já cobre 384/512)
- Test: `tests` de `dev.rs`

**Interfaces:**
- Consumes: Task 2; funções de JSON, YAML, Base64, URL e hash de `transform.rs` (tornar `pub(crate)`).
- Produces: `pub static TOOLS: &[&ToolSpec]` em `dev.rs`:

| id | nome | formato | variantes |
|---|---|---|---|
| `dev.codec` | Codificar e decodificar | Transform | base64, base64url, base32, url, html, hex, binary, unicode, rot13, morse (cada uma com direção) |
| `dev.hash` | Hash | Transform | md5, sha1, sha256, sha384, sha512 (HMAC com a opção chave) |
| `dev.json` | JSON (também em Dados) | Transform | format, minify, validate, sort_keys, escape, unescape |
| `dev.yaml_json` | YAML ⇄ JSON | Transform | to_json, to_yaml |
| `dev.xml` | Formatar XML | Transform | format, minify, validate |
| `dev.sql` | Formatar SQL | Transform | format, minify |
| `dev.html_css` | Formatar HTML e CSS | Transform | html_format, html_minify, css_format, css_minify |
| `dev.regex` | Testador de regex | Transform → Info, ou Text no modo substituir | — |
| `dev.jwt` | Decodificar JWT | Transform → Info | — |

- [x] **Step 1: Escrever os testes que falham**
- `codec_roundtrip_all_formats`: para cada formato, decodificar(codificar("Ação ✓ 123")) == original.
- `hash_known_vectors`: sha256("abc") e HMAC-SHA256 com chave "key" de "The quick brown fox jumps over the lazy dog" (vetor do RFC/Wikipedia).
- `json_invalid_reports_line_col`.
- `json_sort_keys_is_recursive_and_keeps_numbers`: `1.0e2` e `12345678901234567890` saem iguais.
- `xml_validate_reports_position`.
- `regex_info_lists_groups`.
- `jwt_shows_exp_in_local_time_without_verifying`: o Info diz "assinatura não verificada".

- [x] **Step 2: Rodar e ver falhar**

Run: `cargo test -p toolbox-core studio::tools::dev`
Expected: falha.

- [x] **Step 3: Implementar as 9 ferramentas**

- [x] **Step 4: Gates 3×**

Run: `bash gates3.sh`
Expected: 3 rodadas ok.

- [x] **Step 5: Commit**

```bash
git add crates/toolbox-core
git commit -m "feat(estudio): ferramentas de dev, parte 1"
```

### Task 7: Ferramentas de Dev, parte 2 (8)

UUID e Nano ID, Timestamp, Senha, Base numérica, URL, Cron, JSON → TypeScript, .gitignore.

**Files:**
- Modify: `crates/toolbox-core/src/studio/tools/dev.rs`
- Create: `crates/toolbox-core/src/studio/tools/gitignore/` (modelos `.gitignore` próprios ou do github/gitignore, CC0-1.0, com atribuição no topo de cada arquivo)
- Test: `tests` de `dev.rs`

**Interfaces:**
- Consumes: Task 6 (`dev.rs`).
- Produces: em `dev::TOOLS`:

| id | nome | formato | variantes |
|---|---|---|---|
| `dev.uuid` | UUID e Nano ID | Generate | v4, v7, nanoid (opção quantidade 1–1000) |
| `dev.timestamp` | Timestamp ⇄ data | Transform (vazio: agora) | to_date, to_unix |
| `dev.password` | Senha e texto aleatório | Generate | password, string |
| `dev.base` | Base numérica | Transform | — (de/para 2–36, por linha) |
| `dev.url` | Analisar e limpar URL | Transform | parse (Info), clean (Text) |
| `dev.cron` | Cron explicado | Transform → Info | — |
| `dev.json_ts` | JSON → TypeScript | Transform | — |
| `dev.gitignore` | Gerador de .gitignore | Generate | — (múltipla escolha: Rust, Node, Python, Go, Java, JetBrains, VS Code, Linux, macOS, Windows) |

- [x] **Step 1: Escrever os testes que falham**
- `uuid_v7_is_time_ordered_and_versioned`.
- `nanoid_uses_url_alphabet_and_length`.
- `timestamp_ms_and_s_are_detected`: 13 dígitos são ms.
- `base_handles_prefixes_and_big_numbers`: `0xff` → 255; número de 40 dígitos sem perder precisão (u128).
- `url_clean_removes_tracking_only`: tira `utm_*`, `fbclid`, `gclid` e mantém `q`.
- `cron_explains_in_portuguese`: `0 9 * * 1` → "às 09:00, toda segunda-feira".
- `json_ts_nested_arrays_and_optional_null`.

- [x] **Step 2: Rodar e ver falhar**

Run: `cargo test -p toolbox-core studio::tools::dev`
Expected: falha.

- [x] **Step 3: Implementar as 8 ferramentas**

- [x] **Step 4: Gates 3×**

Run: `bash gates3.sh`
Expected: 3 rodadas ok.

- [x] **Step 5: Commit**

```bash
git add crates/toolbox-core
git commit -m "feat(estudio): ferramentas de dev, parte 2"
```

### Task 8: Ferramentas de Dados (9)

Tabela CSV, Limpar CSV, CSV ⇄ JSON, Delimitador, Validar CSV, Estatística, JSON em árvore, Comparar JSON, Lista → IN.

**Files:**
- Create: `crates/toolbox-core/src/studio/tools/data.rs`
- Modify: `crates/toolbox-core/src/studio/tools/mod.rs`
- Modify: `crates/toolbox-core/Cargo.toml` (`csv`)
- Test: `tests` de `data.rs`

**Interfaces:**
- Consumes: Task 2 e as funções de JSON de `transform.rs`.
- Produces: `pub static TOOLS: &[&ToolSpec]` em `data.rs`:

| id | nome | formato | variantes |
|---|---|---|---|
| `data.csv_table` | Tabela CSV | Transform → Table | — (delimitador auto) |
| `data.csv_clean` | Limpar CSV | Transform | — |
| `data.csv_json` | CSV ⇄ JSON | Transform | to_json, to_csv |
| `data.delimiter` | Trocar delimitador | Transform | — (de: auto/vírgula/ponto e vírgula/tab/pipe; para: idem) |
| `data.csv_validate` | Validar CSV | Transform → Info | — |
| `data.stats` | Estatística | Transform → Info | — (números por linha ou coluna escolhida do CSV; vírgula decimal pt-BR aceita) |
| `data.json_tree` | JSON em árvore | Transform → Tree | — |
| `data.json_compare` | Comparar JSON (também em Dev) | Compare → Diff | — (estrutural, ordem das chaves ignorada) |
| `data.sql_in` | Lista → IN do SQL | Transform | — (aspas simples/duplas/nenhuma, deduplicar, números sem aspas) |

- [x] **Step 1: Escrever os testes que falham**
- `csv_auto_delimiter_semicolon_ptbr`: `"nome;valor\nA;1,5\n"` → delimitador `;`, e a Estatística lê 1,5.
- `csv_quotes_and_newlines_in_cells`.
- `csv_json_roundtrip`.
- `validate_reports_ragged_rows_with_line_numbers`.
- `stats_percentiles_known_values`: 1..=100 → mediana 50,5, p90 90,1 (método linear).
- `json_compare_ignores_key_order`.
- `sql_in_escapes_quotes`: `O'Brien` → `'O''Brien'`.

- [x] **Step 2: Rodar e ver falhar**

Run: `cargo test -p toolbox-core studio::tools::data`
Expected: falha.

- [x] **Step 3: Implementar as 9 ferramentas**

- [x] **Step 4: Gates 3×**

Run: `bash gates3.sh`
Expected: 3 rodadas ok.

- [x] **Step 5: Commit**

```bash
git add crates/toolbox-core
git commit -m "feat(estudio): ferramentas de dados"
```

### Task 9: Janela do Estúdio — base

O pacote `toolbox-settings` vira lib mais dois bins. A janela ganha Entrada | Resultado | opções | coluna, os passos, a cópia e a abertura pelo stdin.

**Files:**
- Create: `apps/toolbox-settings/src/lib.rs`
- Create: `apps/toolbox-settings/src/bin/toolbox-studio.rs`
- Create: `apps/toolbox-settings/src/studio/mod.rs` (app e layout)
- Create: `apps/toolbox-settings/src/studio/panes.rs` (Entrada, Resultado, etiquetas dos passos, barra de baixo, vistas Info/Diff/Table/Tree)
- Create: `apps/toolbox-settings/src/studio/options_panel.rs`
- Create: `apps/toolbox-settings/src/studio/launch.rs` (argumentos, stdin, estado da janela)
- Create: `apps/toolbox-settings/src/studio/copy.rs` (IPC `studio-copy` com fallback)
- Modify: `apps/toolbox-settings/src/main.rs` (passa a usar a lib)
- Modify: `apps/toolbox-settings/Cargo.toml` (`[[bin]]` toolbox-studio)
- Test: `tests` dos módulos novos

**Interfaces:**
- Consumes: Tasks 2 e 3 (`Chain`, `ToolSpec`, `StudioConfig`, `StudioState`, `StudioOpen::from_arg`).
- Produces:
  - CLI `toolbox-studio [--stdin] [--open <arg>] [--tool <id>]`. O `--stdin` lê até `MAX_INPUT` bytes; se passar ou não for UTF-8, abre vazio com aviso.
  - `pub struct StudioApp` (eframe::App), `pub fn run(args: LaunchArgs) -> eframe::Result<()>`.
  - `pub trait Copier { fn copy(&self, text: &str) -> Result<(), CopyError>; }`, com `DaemonCopier` (IPC) e `LocalCopier` (egui). O comando IPC `studio-copy` é implementado na Task 11; até lá, `DaemonCopier` devolve erro e cai no local.
  - Janela: centralizada, com o tamanho de `StudioState`, salvo ao fechar. Esc fecha. "Copiar" e "Copiar e fechar" (este, se `behavior.copy_and_close`). Desfazer (Ctrl+Z fora das caixas), Recomeçar e Ver diferenças (usa `similar` em palavras).
  - "Gerar" e "Gerar de novo" para `Generate`. "Colar outro texto" para `Compare`. Botão Aplicar quando a entrada passa de `behavior.live_limit`.
  - Coluna provisória: só a categoria atual, com todos os quadradinhos (a Task 10 completa).

- [x] **Step 1: Escrever os testes que falham**
- `launch_args_parse`: `--stdin --open category:text --tool text.clean`; argumento desconhecido → erro com o uso.
- `stdin_too_large_opens_empty_with_notice`.
- `copy_falls_back_to_local_when_daemon_missing`: `DaemonCopier` com socket ausente → usa `LocalCopier` e marca o aviso "Copiar e fechar perderia o texto".
- `window_state_saved_without_text`.
- `studio_window_snapshot`: renderiza o `StudioApp` num `egui::Context` de teste (sem janela), com "Maçã\nbanana" e Limpar aplicado; confere que o Resultado e as etiquetas aparecem (`ctx` e `Ui` de teste, como nos testes de `preview.rs`).

- [x] **Step 2: Rodar e ver falhar**

Run: `cargo test -p toolbox-settings studio`
Expected: falha.

- [x] **Step 3: Separar lib e bins sem mudar o comportamento do toolbox-settings**

Run: `cargo test -p toolbox-settings`
Expected: os testes que já existiam continuam passando.

- [x] **Step 4: Implementar a janela**

- [x] **Step 5: Gates 3×**

Run: `bash gates3.sh`
Expected: 3 rodadas ok.

- [x] **Step 6: Commit**

```bash
git add apps/toolbox-settings
git commit -m "feat(estudio): janela com entrada, resultado, passos e cópia"
```

### Task 10: Coluna, busca, favoritas, receitas e sugestões

Completa a janela: categorias, Favoritas, aba do conjunto, arrastar, Ctrl+K, variantes, salvar receita e sugestão pelo conteúdo.

**Files:**
- Create: `apps/toolbox-settings/src/studio/rail.rs`
- Create: `apps/toolbox-settings/src/studio/search.rs`
- Modify: `apps/toolbox-settings/src/studio/mod.rs`
- Modify: `apps/toolbox-settings/src/studio/panes.rs` (sugestão acima do Resultado)
- Test: `tests` dos módulos

**Interfaces:**
- Consumes: Tasks 2, 3 e 9 (`StudioConfig::ordered`, `toggle_favorite`, `search::search`, `detect::suggest`, `Chain::recipe`).
- Produces:
  - Coluna com botões Fav, Texto, Dev e Dados (e o nome do conjunto quando aberto por um), e os quadradinhos em `StudioConfig::ordered`. Arrastar reordena e grava em `order`.
  - Estrela no painel de opções, na ferramenta ou na variante atual.
  - Ctrl+K abre a busca sobre a coluna; Enter aplica o primeiro resultado.
  - "Salvar como receita", com o nome digitado num campo próprio, grava em `recipes`.
  - Sugestão: se `behavior.suggestions`, mostra `Suggestion.label` acima do Resultado; clicar aplica a ferramenta e a variante.
  - Abertura por `--open set:<nome>` mostra a aba do conjunto já selecionada; por `--open recipe:<nome>` aplica os passos da receita ao abrir; `--tool` seleciona a ferramenta inicial; sem nada, abre na `last_tool`.

- [x] **Step 1: Escrever os testes que falham**
- `rail_orders_favorites_then_custom_order`.
- `drag_reorder_persists_order`.
- `ctrl_k_finds_by_keyword_without_accent`.
- `recipe_open_applies_steps`.
- `set_open_selects_set_tab`.
- `suggestion_click_applies_tool`.
- `missing_set_falls_back_to_last_with_notice`.

- [x] **Step 2: Rodar e ver falhar**

Run: `cargo test -p toolbox-settings studio`
Expected: falha.

- [x] **Step 3: Implementar**

- [x] **Step 4: Gates 3×**

Run: `bash gates3.sh`
Expected: 3 rodadas ok.

- [x] **Step 5: Commit**

```bash
git add apps/toolbox-settings
git commit -m "feat(estudio): coluna, busca, favoritas, receitas e sugestões"
```

### Task 11: Daemon — abrir o Estúdio e copiar pela IPC

A ação `studio` lê a seleção e inicia a janela com o texto no stdin. A IPC ganha `studio-copy`. Instalação e diagnóstico passam a conhecer o binário novo.

**Files:**
- Modify: `apps/toolboxd/src/text_tools.rs` (ler a seleção sem colar)
- Modify: `apps/toolboxd/src/worker.rs` ou `logic.rs` (despachar `Action::Studio`)
- Modify: `apps/toolboxd/src/ipc.rs` (`studio-copy` com corpo de tamanho declarado)
- Modify: `apps/toolboxd/src/doctor.rs` (checa se `toolbox-studio` está instalado)
- Modify: `apps/toolboxd/src/default_config.toml` (pílula "Estúdio" de exemplo comentada)
- Modify: `scripts/install-user.sh`, `scripts/uninstall-user.sh`
- Modify: `apps/toolbox-settings/src/studio/copy.rs` (cliente real do `studio-copy`)
- Test: `tests` de `ipc.rs`, `text_tools.rs` e `doctor.rs`

**Interfaces:**
- Consumes: Task 3 (`Action::Studio`, `StudioOpen::to_arg`) e Task 9 (CLI do `toolbox-studio`).
- Produces:
  - A thread `toolbox-text-ai` lê a seleção com `read_selection` (sem colar nem restaurar além do que ela já faz) e inicia `Command::new("toolbox-studio").args(["--stdin", "--open", arg, "--tool", id])`, com stdin em pipe. Escreve o texto numa thread curta com prazo de 2 s e fecha o pipe. Seleção vazia ou não textual: abre sem `--stdin`.
  - IPC: a linha `studio-copy <n>\n` seguida de `n` bytes (n ≤ `clipboard::MAX_TEXT_BYTES`), resposta `ok` ou `erro: …`. O daemon oferece o texto com `ClipboardMonitor::set_selection`. O log só traz `bytes`.
  - Doctor: "Estúdio instalado" OK, ou AVISO com o comando de instalação.

- [x] **Step 1: Escrever os testes que falham**
- `studio_action_spawns_with_stdin_and_args` (com lançador injetado, sem processo real).
- `empty_selection_spawns_without_stdin`.
- `oversized_selection_spawns_without_text_and_notices` (1 MiB + 1).
- `ipc_studio_copy_accepts_declared_length`; `ipc_studio_copy_rejects_over_limit_without_reading_body`.
- `studio_copy_never_logs_content` (captura do `tracing` sem o texto).
- `doctor_reports_studio_binary`.

- [x] **Step 2: Rodar e ver falhar**

Run: `cargo test -p toolboxd studio`
Expected: falha.

- [x] **Step 3: Implementar**

- [x] **Step 4: Gates 3×**

Run: `bash gates3.sh`
Expected: 3 rodadas ok.

- [x] **Step 5: Commit**

```bash
git add apps scripts
git commit -m "feat(estudio): daemon abre o Estúdio com a seleção e copia pela IPC"
```

### Task 12: toolbox-settings — página Estúdio e pílula no inspetor do Menu

Página nova com Ferramentas, Opções de fábrica, Receitas e conjuntos e Comportamento. O inspetor do Menu passa a montar pílulas do Estúdio.

**Files:**
- Create: `apps/toolbox-settings/src/studio_page.rs`
- Modify: `apps/toolbox-settings/src/main.rs` (quarta página na navegação)
- Modify: `apps/toolbox-settings/src/menu_page.rs` e `menu_model.rs` (tipo de ação "Estúdio": categoria/conjunto/receita e ferramenta inicial)
- Modify: `apps/toolbox-settings/src/storage.rs` (ler e gravar `studio.toml` com `toml_edit`, preservando comentários)
- Test: `tests` dos módulos

**Interfaces:**
- Consumes: Task 3 (`StudioConfig`, `load`/`save`, `StudioOpen`) e Task 2 (`tools()`, `tools_in`, `ToolSpec::options`).
- Produces:
  - Página "Estúdio" com 4 seções:
    - **Ferramentas:** lista por categoria com switch ligado/desligado, estrela, arrastar e variantes favoritáveis;
    - **Opções de fábrica:** escolhe a ferramenta e edita as opções com os mesmos controles do painel da janela;
    - **Receitas e conjuntos:** criar, renomear, editar (lista de passos e ferramentas) e apagar, com confirmação;
    - **Comportamento:** sugestões, limite do Aplicar (number_field em KiB), "Copiar e fechar" e tema da janela (os 11 visuais e "Seguir toolbox-settings").
  - Inspetor do Menu: ao escolher a ação "Estúdio", aparecem as opções Abrir (Última / Categoria / Conjunto / Receita), com a lista correspondente, e Ferramenta inicial (busca, opcional).
  - Salvar grava o `studio.toml` e o `config.toml` e pede o reload pela injeção que já existe.

- [x] **Step 1: Escrever os testes que falham**
- `studio_page_saves_favorites_and_order`.
- `factory_option_edit_writes_defaults_only_when_changed`.
- `deleting_set_used_by_pill_warns_and_keeps_pill_valid` (a pílula passa a abrir "Última").
- `menu_inspector_builds_studio_action_toml`: categoria Texto + ferramenta `text.clean` → `{ type = "studio", open = { kind = "category", category = "text" }, tool = "text.clean" }`.
- `studio_toml_preserves_comments`.

- [x] **Step 2: Rodar e ver falhar**

Run: `cargo test -p toolbox-settings studio_page menu_inspector`
Expected: falha.

- [x] **Step 3: Implementar**

- [x] **Step 4: Gates 3×**

Run: `bash gates3.sh`
Expected: 3 rodadas ok.

- [x] **Step 5: Commit**

```bash
git add apps/toolbox-settings
git commit -m "feat(estudio): página Estúdio nas configurações e pílula no inspetor do Menu"
```

### Task 13: Fechamento da Leva 1

Integra tudo, mede, instala e documenta o que o usuário precisa conferir na tela.

**Files:**
- Modify: `docs/research/00-decisoes.md` (decisão do Estúdio: programa próprio, stdin, cópia pela IPC)
- Create: `docs/research/estudio/medicoes.md`
- Modify: `docs/superpowers/plans/2026-12-04-estudio-leva1.md` (marcar `[x]`)

**Interfaces:**
- Consumes: Tasks 1 a 12.
- Produces: main com os gates 3× ok, binários instalados, doctor sem FALHA e as medições.

- [x] **Step 1: Medir**

Tamanho dos binários antes e depois (`toolboxd`, `toolbox-settings`, `toolbox-studio`). Tempo do soltar do botão até a janela pintada (log com ms, sem texto). Memória do `toolbox-studio` com 1 MiB de entrada e 5 passos.

- [x] **Step 2: Gates 3× no main integrado**

Run: `bash gates3.sh`
Expected: 3 rodadas ok.

- [x] **Step 3: Instalar e diagnosticar**

Run: `scripts/install-user.sh && stat -c '%y %n' ~/.local/bin/toolbox-* && toolboxd doctor`
Expected: binários com a data de agora e "0 FALHA".

- [x] **Step 4: Commit**

```bash
git add docs
git commit -m "docs(estudio): Leva 1 fechada, medições e decisão registrada"
```
