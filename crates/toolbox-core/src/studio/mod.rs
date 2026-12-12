//! Motor do Estúdio: ferramentas puras de Texto, Dev e Dados, a cadeia de passos, a busca e
//! as sugestões pelo conteúdo. A janela (`toolbox-studio`) desenha, copia e inicia passos externos sob comando.

pub mod chain;
pub mod config;
pub mod detect;
pub mod search;
pub mod tool;
pub mod tools;

pub use crate::action::StudioOpen;
pub use chain::{Chain, NowFn, Step, StepState, UtcOffsetFn, run_ctx_fns};
pub use config::{Behavior, Recipe, StudioConfig, StudioState, ToolRef, ToolSet};
pub use detect::{Suggestion, suggest};
pub use search::{fold, search};
pub use tool::{
    Category, DiffKind, DiffLine, InfoRow, OptionKind, OptionSpec, OptionValue, OptionValues,
    Table, ToolCtx, ToolError, ToolOutput, ToolShape, ToolSpec, TreeNode, Variant, run_tool,
    system_random,
};
pub use tools::{tool, tools, tools_in};

/// Chave da opção de texto livre de Pedir à IA.
pub const AI_INSTRUCTION_KEY: &str = "instrucao";

/// Limite da instrução livre em caracteres Unicode.
pub const AI_INSTRUCTION_MAX: usize = 500;
