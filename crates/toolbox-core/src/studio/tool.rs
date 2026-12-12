//! Tipos das ferramentas do Estúdio: categorias, opções, variantes, saídas e erros.
//!
//! Cada ferramenta é um [`ToolSpec`] estático com uma função pura. Clipboard, janela e
//! processos ficam fora daqui; o relógio, o fuso e o acaso chegam pelo [`ToolCtx`].

use serde::{Deserialize, Serialize};

use crate::transform::MAX_OUTPUT;

/// Categoria de ferramenta. Só as de [`Category::LEVA1`] têm ferramentas por enquanto.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Text,
    Dev,
    Data,
    Images,
    Pdf,
    Design,
    Files,
}

impl Category {
    /// As categorias da Leva 1, na ordem da coluna.
    pub const LEVA1: [Category; 3] = [Category::Text, Category::Dev, Category::Data];

    /// Todas as categorias, na ordem da coluna.
    pub const ALL: [Category; 7] = [
        Category::Text,
        Category::Dev,
        Category::Data,
        Category::Images,
        Category::Pdf,
        Category::Design,
        Category::Files,
    ];

    /// Id estável, o mesmo do TOML (`text`, `dev`…).
    pub fn id(self) -> &'static str {
        match self {
            Category::Text => "text",
            Category::Dev => "dev",
            Category::Data => "data",
            Category::Images => "images",
            Category::Pdf => "pdf",
            Category::Design => "design",
            Category::Files => "files",
        }
    }

    /// A categoria com esse id.
    pub fn from_id(id: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.id() == id)
    }

    /// Nome mostrado na janela.
    pub fn label(self) -> &'static str {
        match self {
            Category::Text => "Texto",
            Category::Dev => "Dev",
            Category::Data => "Dados",
            Category::Images => "Imagens",
            Category::Pdf => "PDF",
            Category::Design => "Design",
            Category::Files => "Arquivos",
        }
    }
}

/// Forma de uma opção de ferramenta, com o padrão de fábrica.
#[derive(Debug, Clone, Copy)]
pub enum OptionKind {
    Toggle {
        default: bool,
    },
    /// Escolha entre `(id, rótulo)`; o valor guardado é o id.
    Choice {
        choices: &'static [(&'static str, &'static str)],
        default: &'static str,
    },
    Text {
        default: &'static str,
        placeholder: &'static str,
        multiline: bool,
        /// Limite em caracteres na interface, quando a ferramenta o exigir.
        max_chars: Option<usize>,
    },
    Number {
        min: i64,
        max: i64,
        default: i64,
    },
}

/// Uma opção do painel da ferramenta.
#[derive(Debug, Clone, Copy)]
pub struct OptionSpec {
    pub key: &'static str,
    pub label: &'static str,
    /// Grupo visual no painel; `None` = sem título.
    pub group: Option<&'static str>,
    pub kind: OptionKind,
}

/// Valor de uma opção. `Choice` guarda o id em `Text`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OptionValue {
    Bool(bool),
    Number(i64),
    Text(String),
}

/// Valores das opções de um passo, por chave.
pub type OptionValues = std::collections::BTreeMap<String, OptionValue>;

/// Variante favoritável de uma ferramenta (ex.: "Caixa → camelCase").
#[derive(Debug, Clone, Copy)]
pub struct Variant {
    pub id: &'static str,
    pub label: &'static str,
    pub icon: &'static str,
    /// `(chave, valor em texto)` aplicados por cima do padrão.
    pub preset: &'static [(&'static str, &'static str)],
}

/// Formato da ferramenta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolShape {
    /// Texto vira texto.
    Transform,
    /// Sem entrada ("Gerar" e "Gerar de novo").
    Generate,
    /// Dois textos: por padrão Entrada × Resultado.
    Compare,
    /// Texto vira texto por uma execução externa iniciada pela pessoa.
    Manual,
}

/// O que uma ferramenta recebe além do texto de entrada.
#[derive(Clone, Copy)]
pub struct ToolCtx<'a> {
    /// A Entrada (o original).
    pub original: &'a str,
    /// O "colar outro texto" das ferramentas `Compare`.
    pub second: Option<&'a str>,
    pub now_unix: fn() -> i64,
    /// Deslocamento do fuso local, em segundos, para um instante Unix.
    pub utc_offset: fn(i64) -> i32,
    pub random: fn(&mut [u8]) -> Result<(), ToolError>,
}

/// Só os tamanhos: o texto da pessoa nunca aparece num `{:?}` de log.
impl std::fmt::Debug for ToolCtx<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolCtx")
            .field("original_bytes", &self.original.len())
            .field("second_bytes", &self.second.map(str::len))
            .finish_non_exhaustive()
    }
}

impl ToolCtx<'_> {
    /// Relógio e acaso do sistema, fuso UTC (o núcleo não conhece o fuso; ver
    /// [`crate::studio::chain::run_ctx_fns`]).
    pub fn system(original: &str) -> ToolCtx<'_> {
        let (now_unix, utc_offset) = crate::studio::chain::run_ctx_fns();
        ToolCtx {
            original,
            second: None,
            now_unix,
            utc_offset,
            random: system_random,
        }
    }
}

/// Bytes aleatórios do CSPRNG do sistema.
pub fn system_random(buf: &mut [u8]) -> Result<(), ToolError> {
    getrandom::fill(buf).map_err(|_| ToolError::Random)
}

/// Saída de uma ferramenta.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolOutput {
    /// Muda o Resultado.
    Text(String),
    /// Relatório no painel; o Resultado não muda.
    Info(Vec<InfoRow>),
    /// Mostrada no lugar do Resultado; o Resultado não muda.
    Diff(Vec<DiffLine>),
    /// Tabela CSV.
    Table(Table),
    /// JSON em árvore.
    Tree(TreeNode),
}

impl ToolOutput {
    /// Tamanho aproximado em bytes, para o teto de [`MAX_OUTPUT`].
    fn byte_len(&self) -> usize {
        match self {
            ToolOutput::Text(t) => t.len(),
            ToolOutput::Info(rows) => rows.iter().map(|r| r.label.len() + r.value.len()).sum(),
            ToolOutput::Diff(lines) => lines.iter().map(|l| l.text.len() + 1).sum(),
            ToolOutput::Table(t) => {
                let cells = |row: &Vec<String>| row.iter().map(|c| c.len() + 1).sum::<usize>();
                cells(&t.headers) + t.rows.iter().map(cells).sum::<usize>()
            }
            ToolOutput::Tree(node) => node.byte_len(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoRow {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Same,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    pub key: String,
    /// "objeto", "lista", "texto", "número", "booleano" ou "nulo".
    pub kind: &'static str,
    pub preview: String,
    pub children: Vec<TreeNode>,
}

impl TreeNode {
    fn byte_len(&self) -> usize {
        // Iterativo: uma árvore funda não estoura a pilha.
        let mut total = 0;
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            total += node.key.len() + node.preview.len() + 2;
            stack.extend(node.children.iter());
        }
        total
    }
}

/// Erro de ferramenta. A mensagem diz onde (linha e coluna), nunca o conteúdo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolError {
    /// Entrada que a ferramenta não aceita; `message` já vem em português.
    Invalid { message: String },
    /// Saída maior que [`MAX_OUTPUT`].
    TooLarge,
    /// Ferramenta `Compare` sem o outro texto.
    MissingSecond,
    /// O sistema não forneceu bytes aleatórios.
    Random,
    /// A ferramenta só pode ser executada mediante ação explícita na interface.
    ManualOnly,
}

impl ToolError {
    /// Mensagem em português para a janela.
    pub fn message(&self) -> String {
        match self {
            ToolError::Invalid { message } => message.clone(),
            ToolError::TooLarge => format!(
                "O resultado passou de {} MiB e não foi mostrado.",
                MAX_OUTPUT / (1024 * 1024)
            ),
            ToolError::MissingSecond => "Cole o outro texto para comparar.".into(),
            ToolError::Random => "O sistema não forneceu números aleatórios.".into(),
            ToolError::ManualOnly => "Este passo não roda sozinho.".into(),
        }
    }
}

/// Uma ferramenta do Estúdio.
#[derive(Debug)]
pub struct ToolSpec {
    /// Id estável, ex.: "text.clean". Vai para o config; nunca o renomeie sem migração.
    pub id: &'static str,
    pub category: Category,
    /// Outras categorias onde a ferramenta também aparece.
    pub also_in: &'static [Category],
    pub name: &'static str,
    /// Glifo curto (até 3 caracteres), sem emoji.
    pub icon: &'static str,
    pub description: &'static str,
    /// Apelidos para a busca.
    pub keywords: &'static [&'static str],
    pub shape: ToolShape,
    pub options: &'static [OptionSpec],
    pub variants: &'static [Variant],
    pub run: fn(&ToolCtx<'_>, &str, &OptionValues) -> Result<ToolOutput, ToolError>,
}

impl ToolSpec {
    /// Identifica ferramentas que exigem um comando explícito, inclusive para filtrar lançadores.
    pub fn is_manual(&self) -> bool {
        self.shape == ToolShape::Manual
    }

    fn option(&self, key: &str) -> Option<&'static OptionSpec> {
        self.options.iter().find(|o| o.key == key)
    }

    /// Os valores de fábrica de todas as opções.
    pub fn default_values(&self) -> OptionValues {
        self.options
            .iter()
            .map(|o| {
                let value = match o.kind {
                    OptionKind::Toggle { default } => OptionValue::Bool(default),
                    OptionKind::Choice { default, .. } => OptionValue::Text(default.into()),
                    OptionKind::Text { default, .. } => OptionValue::Text(default.into()),
                    OptionKind::Number { default, .. } => OptionValue::Number(default),
                };
                (o.key.to_string(), value)
            })
            .collect()
    }

    /// O padrão com o preset da variante por cima; `None` se a variante não existe.
    /// Chave do preset que não é opção da ferramenta é ignorada.
    pub fn values_for_variant(&self, variant: &str) -> Option<OptionValues> {
        let variant = self.variants.iter().find(|v| v.id == variant)?;
        let mut values = self.default_values();
        for (key, raw) in variant.preset {
            let Some(option) = self.option(key) else {
                continue;
            };
            let value = match option.kind {
                OptionKind::Toggle { default } => {
                    OptionValue::Bool(raw.parse::<bool>().unwrap_or(default))
                }
                OptionKind::Number { default, .. } => {
                    OptionValue::Number(raw.parse::<i64>().unwrap_or(default))
                }
                OptionKind::Choice { .. } | OptionKind::Text { .. } => {
                    OptionValue::Text((*raw).into())
                }
            };
            values.insert((*key).into(), value);
        }
        Some(values)
    }

    /// Opção liga/desliga; ausente ou de outro tipo = desligada.
    pub fn bool(values: &OptionValues, key: &str) -> bool {
        matches!(values.get(key), Some(OptionValue::Bool(true)))
    }

    /// Opção de texto ou de escolha. Ausente, de outro tipo ou com id de escolha que não
    /// existe, vale o padrão do spec.
    pub fn text<'v>(&self, values: &'v OptionValues, key: &str) -> &'v str {
        let option = self.option(key);
        let fallback: &'static str = match option.map(|o| o.kind) {
            Some(OptionKind::Text { default, .. } | OptionKind::Choice { default, .. }) => default,
            _ => "",
        };
        match values.get(key) {
            Some(OptionValue::Text(value)) => match option.map(|o| o.kind) {
                Some(OptionKind::Choice { choices, .. })
                    if !choices.iter().any(|(id, _)| id == value) =>
                {
                    fallback
                }
                _ => value,
            },
            _ => fallback,
        }
    }

    /// Opção numérica, presa à faixa do spec; ausente ou de outro tipo, o padrão.
    pub fn number(&self, values: &OptionValues, key: &str) -> i64 {
        let Some(OptionKind::Number { min, max, default }) = self.option(key).map(|o| o.kind)
        else {
            return match values.get(key) {
                Some(OptionValue::Number(n)) => *n,
                _ => 0,
            };
        };
        match values.get(key) {
            Some(OptionValue::Number(n)) => (*n).clamp(min, max.max(min)),
            _ => default,
        }
    }
}

/// Roda a ferramenta já com o teto de saída aplicado ([`MAX_OUTPUT`] → [`ToolError::TooLarge`]).
pub fn run_tool(
    spec: &ToolSpec,
    ctx: &ToolCtx<'_>,
    input: &str,
    values: &OptionValues,
) -> Result<ToolOutput, ToolError> {
    if spec.is_manual() {
        return Err(ToolError::ManualOnly);
    }
    let output = (spec.run)(ctx, input, values)?;
    if output.byte_len() > MAX_OUTPUT {
        return Err(ToolError::TooLarge);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::tool as find;

    #[test]
    fn run_tool_caps_output() {
        let spec = find("test.huge").expect("ferramenta de teste");
        let ctx = ToolCtx::system("");
        let out = run_tool(spec, &ctx, "", &spec.default_values());
        assert_eq!(out, Err(ToolError::TooLarge));
        assert!(ToolError::TooLarge.message().contains("16 MiB"));
    }

    #[test]
    fn values_follow_the_spec() {
        let spec = find("test.upper").expect("ferramenta de teste");
        let defaults = spec.default_values();
        assert_eq!(spec.text(&defaults, "suffix"), "");
        assert_eq!(spec.text(&defaults, "mode"), "upper");
        assert!(!ToolSpec::bool(&defaults, "trim"));
        assert_eq!(spec.number(&defaults, "repeat"), 1);
        // A variante aplica o preset por cima do padrão.
        let loud = spec.values_for_variant("loud").expect("variante");
        assert_eq!(spec.text(&loud, "suffix"), "!");
        assert!(ToolSpec::bool(&loud, "trim"));
        assert_eq!(spec.number(&loud, "repeat"), 2);
        assert!(spec.values_for_variant("nenhuma").is_none());
        // Número fora da faixa fica dentro dela; chave que falta usa o padrão do spec.
        let mut v = OptionValues::new();
        v.insert("repeat".into(), OptionValue::Number(99));
        assert_eq!(spec.number(&v, "repeat"), 3);
        assert_eq!(spec.text(&v, "mode"), "upper");
    }

    #[test]
    fn categories_and_registry() {
        assert_eq!(
            Category::LEVA1,
            [Category::Text, Category::Dev, Category::Data]
        );
        assert_eq!(Category::Data.label(), "Dados");
        assert_eq!(Category::Files.label(), "Arquivos");
        // `also_in` põe a ferramenta numa segunda categoria.
        assert!(
            crate::studio::tools_in(Category::Dev)
                .iter()
                .any(|t| t.id == "test.upper")
        );
        assert!(
            crate::studio::tools_in(Category::Text)
                .iter()
                .any(|t| t.id == "test.upper")
        );
        assert!(
            crate::studio::tools()
                .iter()
                .all(|t| t.icon.chars().count() <= 3)
        );
    }

    #[test]
    fn errors_speak_portuguese_without_content() {
        assert!(!ToolError::MissingSecond.message().is_empty());
        assert!(!ToolError::Random.message().is_empty());
        let e = ToolError::Invalid {
            message: "JSON inválido na linha 2, coluna 5.".into(),
        };
        assert_eq!(e.message(), "JSON inválido na linha 2, coluna 5.");
    }
}
