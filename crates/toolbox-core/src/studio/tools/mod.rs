//! Registro das ferramentas. As Tasks das ferramentas acrescentam `text::TOOLS`,
//! `dev::TOOLS` e `data::TOOLS` a [`GROUPS`]; `text::TOOLS` já está registrado.

use std::sync::OnceLock;

use super::{
    AI_INSTRUCTION_KEY, AI_INSTRUCTION_MAX, Category, OptionKind, OptionSpec, ToolError, ToolShape,
    ToolSpec,
};

pub mod data;
pub mod dev;
pub mod text;

/// Os grupos de ferramentas, na ordem de fábrica.
const GROUPS: &[&[&ToolSpec]] = &[
    text::TOOLS,
    &[&ASK_AI],
    dev::TOOLS,
    data::TOOLS,
    #[cfg(test)]
    testing::TOOLS,
];

static ASK_AI: ToolSpec = ToolSpec {
    id: "ai.ask",
    category: Category::Text,
    also_in: &[],
    name: "Pedir à IA",
    icon: "IA",
    description: "Transforma o texto com ChatGPT seguindo a sua instrução.",
    keywords: &["chatgpt", "inteligência artificial", "instrução", "prompt"],
    shape: ToolShape::Manual,
    options: &[OptionSpec {
        key: AI_INSTRUCTION_KEY,
        label: "Instrução",
        group: None,
        kind: OptionKind::Text {
            default: "",
            placeholder: "Ex.: resuma em três linhas",
            multiline: true,
            max_chars: Some(AI_INSTRUCTION_MAX),
        },
    }],
    variants: &[],
    run: |_, _, _| Err(ToolError::ManualOnly),
};

/// Todas as ferramentas, na ordem de fábrica.
pub fn tools() -> &'static [&'static ToolSpec] {
    static ALL: OnceLock<Vec<&'static ToolSpec>> = OnceLock::new();
    ALL.get_or_init(|| GROUPS.iter().flat_map(|g| g.iter().copied()).collect())
}

/// A ferramenta com esse id.
pub fn tool(id: &str) -> Option<&'static ToolSpec> {
    tools().iter().copied().find(|t| t.id == id)
}

/// As ferramentas da categoria, incluindo as que estão nela por `also_in`.
pub fn tools_in(category: Category) -> Vec<&'static ToolSpec> {
    tools()
        .iter()
        .copied()
        .filter(|t| t.category == category || t.also_in.contains(&category))
        .collect()
}

/// Ferramentas que só existem nos testes do motor.
#[cfg(test)]
pub(crate) mod testing {
    use crate::studio::{
        Category, InfoRow, OptionKind, OptionSpec, OptionValues, ToolCtx, ToolError, ToolOutput,
        ToolShape, ToolSpec, Variant,
    };
    use crate::transform::MAX_OUTPUT;

    pub static TOOLS: &[&ToolSpec] = &[&UPPER, &FAIL, &INFO, &HUGE];

    static UPPER: ToolSpec = ToolSpec {
        id: "test.upper",
        category: Category::Text,
        also_in: &[Category::Dev],
        name: "Maiúsculas",
        icon: "AB",
        description: "Põe em maiúsculas e acrescenta o sufixo.",
        keywords: &["caixa alta"],
        shape: ToolShape::Transform,
        options: &[
            OptionSpec {
                key: "suffix",
                label: "Sufixo",
                group: None,
                kind: OptionKind::Text {
                    default: "",
                    placeholder: "",
                    multiline: false,
                    max_chars: None,
                },
            },
            OptionSpec {
                key: "mode",
                label: "Modo",
                group: None,
                kind: OptionKind::Choice {
                    choices: &[("upper", "Maiúsculas"), ("lower", "Minúsculas")],
                    default: "upper",
                },
            },
            OptionSpec {
                key: "trim",
                label: "Aparar",
                group: Some("Limpeza"),
                kind: OptionKind::Toggle { default: false },
            },
            OptionSpec {
                key: "repeat",
                label: "Repetir",
                group: None,
                kind: OptionKind::Number {
                    min: 1,
                    max: 3,
                    default: 1,
                },
            },
        ],
        variants: &[Variant {
            id: "loud",
            label: "Gritando",
            icon: "A!",
            preset: &[
                ("suffix", "!"),
                ("trim", "true"),
                ("repeat", "2"),
                ("x", "y"),
            ],
        }],
        run: upper,
    };

    fn upper(_: &ToolCtx<'_>, input: &str, values: &OptionValues) -> Result<ToolOutput, ToolError> {
        let suffix = UPPER.text(values, "suffix");
        Ok(ToolOutput::Text(format!(
            "{}{suffix}",
            input.to_uppercase()
        )))
    }

    static FAIL: ToolSpec = ToolSpec {
        id: "test.fail",
        category: Category::Dev,
        also_in: &[],
        name: "Falhar de propósito",
        icon: "!",
        description: "Sempre falha.",
        keywords: &[],
        shape: ToolShape::Transform,
        options: &[],
        variants: &[],
        run: |_, _, _| {
            Err(ToolError::Invalid {
                message: "Erro na linha 2, coluna 5.".into(),
            })
        },
    };

    static INFO: ToolSpec = ToolSpec {
        id: "test.info",
        category: Category::Data,
        also_in: &[],
        name: "Relatório falso",
        icon: "i",
        description: "Conta os bytes.",
        keywords: &["ação"],
        shape: ToolShape::Transform,
        options: &[],
        variants: &[],
        run: |_, input, _| {
            Ok(ToolOutput::Info(vec![InfoRow {
                label: "Bytes".into(),
                value: input.len().to_string(),
            }]))
        },
    };

    static HUGE: ToolSpec = ToolSpec {
        id: "test.huge",
        category: Category::Text,
        also_in: &[],
        name: "Enorme",
        icon: "∞",
        description: "Passa do teto de saída.",
        keywords: &[],
        shape: ToolShape::Generate,
        options: &[],
        variants: &[],
        run: |_, _, _| Ok(ToolOutput::Text("x".repeat(MAX_OUTPUT + 1))),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_lookup_works() {
        let mut ids: Vec<_> = tools().iter().map(|t| t.id).collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n, "ids repetidos");
        assert_eq!(tool("test.fail").map(|t| t.id), Some("test.fail"));
        assert!(tool("nao.existe").is_none());
        // Toda variante aplica: o preset só usa chaves que a ferramenta tem ou ignora o resto.
        for t in tools() {
            for v in t.variants {
                assert!(t.values_for_variant(v.id).is_some());
            }
        }
    }
}
