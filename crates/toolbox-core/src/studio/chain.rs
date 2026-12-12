//! Cadeia de passos do Estúdio: o original fixo e os passos que acumulam no Resultado.
//!
//! Cada passo guarda um [`StepState`]. Mudar um passo refaz dele até o fim; os anteriores
//! ficam como estão. Uma "Edição manual" é um passo com o texto digitado, que não depende
//! do que vem antes.

use serde::{Deserialize, Serialize};

use super::{OptionValues, ToolCtx, ToolError, ToolOutput, run_tool, system_random, tool};

/// Um passo da cadeia.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Step {
    Tool {
        id: String,
        values: OptionValues,
    },
    /// O que a pessoa digitou no Resultado.
    Manual {
        text: String,
    },
}

/// O que o passo produziu. Passo manual: os dois `None`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StepState {
    pub output: Option<ToolOutput>,
    pub error: Option<ToolError>,
    /// O próprio passo espera uma execução manual, ou depende de um passo anterior que espera.
    pub waiting: bool,
    manual_run: Option<u64>,
}

/// O original e os passos, com o estado de cada um.
#[derive(Clone)]
pub struct Chain {
    original: String,
    second: Option<String>,
    steps: Vec<Step>,
    /// Um por passo calculado; `recompute` o deixa do tamanho de `steps`.
    states: Vec<StepState>,
    now_unix: NowFn,
    utc_offset: UtcOffsetFn,
}

/// Só tamanhos e contagens: o texto da pessoa nunca aparece num `{:?}` de log.
impl std::fmt::Debug for Chain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chain")
            .field("original_bytes", &self.original.len())
            .field("steps", &self.steps.len())
            .finish_non_exhaustive()
    }
}

/// Relógio: agora, em segundos Unix.
pub type NowFn = fn() -> i64;
/// Fuso: deslocamento local, em segundos, para um instante Unix.
pub type UtcOffsetFn = fn(i64) -> i32;

/// Relógio do sistema e fuso UTC. O núcleo não conhece o fuso local: a plataforma troca as
/// funções com [`Chain::set_clock`] (no Linux, `localtime_r`).
pub fn run_ctx_fns() -> (NowFn, UtcOffsetFn) {
    (system_now, crate::transform::utc)
}

fn system_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

impl Chain {
    pub fn new(original: String) -> Self {
        let (now_unix, utc_offset) = run_ctx_fns();
        Chain {
            original,
            second: None,
            steps: Vec::new(),
            states: Vec::new(),
            now_unix,
            utc_offset,
        }
    }

    /// Troca o relógio e o fuso das ferramentas e refaz tudo.
    pub fn set_clock(&mut self, now_unix: NowFn, utc_offset: UtcOffsetFn) {
        self.now_unix = now_unix;
        self.utc_offset = utc_offset;
        self.recompute(0);
    }

    /// A Entrada.
    pub fn original(&self) -> &str {
        &self.original
    }

    /// Troca a Entrada e refaz tudo.
    pub fn set_original(&mut self, text: String) {
        self.original = text;
        self.recompute(0);
    }

    /// O "colar outro texto" das ferramentas `Compare`.
    pub fn second(&self) -> Option<&str> {
        self.second.as_deref()
    }

    /// Troca o outro texto e refaz tudo.
    pub fn set_second(&mut self, text: Option<String>) {
        self.second = text;
        self.recompute(0);
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub fn state(&self, index: usize) -> Option<&StepState> {
        self.states.get(index)
    }

    /// Acrescenta a ferramenta no fim. Se o último passo já é ela, só a seleciona: os
    /// valores dela ficam como estão.
    pub fn push_tool(&mut self, id: &str, values: OptionValues) {
        if matches!(self.steps.last(), Some(Step::Tool { id: last, .. }) if last == id) {
            return;
        }
        self.append_tool(id, values);
    }

    /// Acrescenta um passo explícito, inclusive quando a ferramenta repete a anterior.
    pub fn append_tool(&mut self, id: &str, values: OptionValues) {
        self.steps.push(Step::Tool {
            id: id.into(),
            values,
        });
        self.recompute(self.steps.len() - 1);
    }

    /// Primeiro passo que aguarda uma ação da pessoa.
    pub fn first_waiting(&self) -> Option<usize> {
        self.states.iter().position(|state| state.waiting)
    }

    /// Um passo manual pode rodar quando nenhum dos anteriores está esperando.
    pub fn manual_ready(&self, index: usize) -> bool {
        matches!(self.steps.get(index), Some(Step::Tool { id, .. })
            if tool(id).is_some_and(|spec| spec.is_manual()))
            && self.first_waiting().is_none_or(|waiting| index <= waiting)
    }

    /// Começa uma execução manual e invalida o resultado antigo e os passos dependentes.
    pub fn begin_manual(&mut self, index: usize, run: u64) -> bool {
        if !self.manual_ready(index) {
            return false;
        }
        self.recompute(index);
        self.states[index].manual_run = Some(run);
        true
    }

    /// Confere se a execução ainda corresponde ao passo e às entradas atuais.
    pub fn manual_running(&self, index: usize, run: u64) -> bool {
        self.state(index)
            .is_some_and(|state| state.manual_run == Some(run))
    }

    /// Conclui a execução; em caso de erro, mantém o passo e os seguintes em espera.
    pub fn finish_manual(&mut self, index: usize, run: u64, result: Result<String, ToolError>) {
        if !self.manual_running(index, run) {
            return;
        }
        let result = result.and_then(|text| {
            if text.len() <= crate::transform::MAX_OUTPUT {
                Ok(text)
            } else {
                Err(ToolError::TooLarge)
            }
        });
        self.states[index] = match result {
            Ok(text) => StepState {
                output: Some(ToolOutput::Text(text)),
                ..StepState::default()
            },
            Err(error) => StepState {
                error: Some(error),
                waiting: true,
                ..StepState::default()
            },
        };
        self.recompute(index + 1);
    }

    /// Descarta uma execução ainda ativa, deixando o passo disponível para rodar de novo.
    pub fn cancel_manual(&mut self, index: usize, run: u64) {
        if self.manual_running(index, run) {
            self.states[index].manual_run = None;
        }
    }

    /// Troca as opções do passo `index` (se for ferramenta) e refaz dele até o fim.
    pub fn set_values(&mut self, index: usize, values: OptionValues) {
        if let Some(Step::Tool { values: old, .. }) = self.steps.get_mut(index) {
            *old = values;
            self.recompute(index);
        }
    }

    /// O que a pessoa digitou no Resultado: atualiza a Edição manual do fim ou cria uma.
    pub fn edit_result(&mut self, text: String) {
        match self.steps.last_mut() {
            Some(Step::Manual { text: old }) => *old = text,
            _ => self.steps.push(Step::Manual { text }),
        }
        self.recompute(self.steps.len() - 1);
    }

    /// Tira o passo `index` e refaz o que vinha depois.
    pub fn remove(&mut self, index: usize) {
        if index < self.steps.len() {
            self.steps.remove(index);
            self.recompute(index);
        }
    }

    /// Volta ao passo `index` (etiqueta clicada): os seguintes somem.
    pub fn truncate_after(&mut self, index: usize) {
        if index < self.steps.len() {
            self.steps.truncate(index + 1);
            self.states.truncate(index + 1);
        }
    }

    /// Desfaz o último passo. `false` se não havia passo.
    pub fn undo(&mut self) -> bool {
        self.states.truncate(self.steps.len().saturating_sub(1));
        self.steps.pop().is_some()
    }

    /// Recomeça: sem passos, o Resultado volta a ser a Entrada.
    pub fn reset(&mut self) {
        self.steps.clear();
        self.states.clear();
    }

    /// O texto do último passo que deu texto, ou a Entrada.
    pub fn result(&self) -> &str {
        self.text_before(self.steps.len())
    }

    /// A entrada do passo `index`: o texto do último passo anterior que deu texto (ou a
    /// Edição manual), ou a Entrada.
    pub fn text_before(&self, index: usize) -> &str {
        let end = index.min(self.steps.len());
        for i in (0..end).rev() {
            if self.states.get(i).is_some_and(|state| state.waiting) {
                continue;
            }
            match &self.steps[i] {
                Step::Manual { text } => return text,
                Step::Tool { .. } => {
                    if let Some(ToolOutput::Text(text)) =
                        self.states.get(i).and_then(|s| s.output.as_ref())
                    {
                        return text;
                    }
                }
            }
        }
        &self.original
    }

    /// O relatório, a diferença, a tabela ou a árvore do último passo, se ele deu um.
    pub fn last_view(&self) -> Option<&ToolOutput> {
        self.states
            .last()?
            .output
            .as_ref()
            .filter(|o| !matches!(o, ToolOutput::Text(_)))
    }

    /// Os passos sem as Edições manuais, para salvar como receita.
    pub fn recipe(&self) -> Vec<Step> {
        self.steps
            .iter()
            .filter(|s| matches!(s, Step::Tool { .. }))
            .cloned()
            .collect()
    }

    /// Refaz os estados de `from` até o fim.
    fn recompute(&mut self, from: usize) {
        self.states.truncate(from);
        let mut waiting = self.states.last().is_some_and(|state| state.waiting);
        for i in self.states.len()..self.steps.len() {
            let state = if waiting {
                StepState {
                    waiting: true,
                    ..StepState::default()
                }
            } else {
                let input = self.text_before(i);
                let ctx = ToolCtx {
                    original: &self.original,
                    second: self.second.as_deref(),
                    now_unix: self.now_unix,
                    utc_offset: self.utc_offset,
                    random: system_random,
                };
                run_step(&self.steps[i], &ctx, input)
            };
            waiting = state.waiting;
            self.states.push(state);
        }
    }
}

fn run_step(step: &Step, ctx: &ToolCtx<'_>, input: &str) -> StepState {
    let Step::Tool { id, values } = step else {
        return StepState::default();
    };
    let Some(spec) = tool(id) else {
        return StepState {
            error: Some(ToolError::Invalid {
                message: "Esta ferramenta não existe mais.".into(),
            }),
            ..StepState::default()
        };
    };
    if spec.is_manual() {
        return StepState {
            waiting: true,
            ..StepState::default()
        };
    }
    match run_tool(spec, ctx, input, values) {
        Ok(output) => StepState {
            output: Some(output),
            ..StepState::default()
        },
        Err(error) => StepState {
            error: Some(error),
            ..StepState::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::{OptionValue, OptionValues, ToolError, ToolOutput};

    fn upper_values(suffix: &str) -> OptionValues {
        let mut v = OptionValues::new();
        v.insert("suffix".into(), OptionValue::Text(suffix.into()));
        v
    }

    #[test]
    fn manual_steps_require_separate_runs_and_drop_stale_results() {
        let mut chain = Chain::new("Original".into());
        chain.append_tool("ai.ask", OptionValues::new());
        chain.append_tool("ai.ask", OptionValues::new());
        chain.append_tool("test.upper", OptionValues::new());
        assert!(chain.begin_manual(0, 1));
        assert!(!chain.begin_manual(1, 2));
        chain.set_original("Editado".into());
        chain.finish_manual(0, 1, Ok("Resposta antiga".into()));
        assert_eq!(chain.result(), "Editado");
        assert_eq!(chain.first_waiting(), Some(0));

        assert!(chain.begin_manual(0, 3));
        chain.finish_manual(0, 3, Ok("Primeiro".into()));
        assert_eq!(chain.result(), "Primeiro");
        assert_eq!(chain.first_waiting(), Some(1));
        assert!(chain.begin_manual(1, 4));
        chain.finish_manual(1, 4, Ok("Segundo".into()));
        assert_eq!(chain.result(), "SEGUNDO");
        assert_eq!(chain.first_waiting(), None);
    }

    #[test]
    fn chain_accumulates_on_result() {
        let mut c = Chain::new("ab".into());
        c.push_tool("test.upper", OptionValues::new());
        assert_eq!(c.result(), "AB");
        assert_eq!(c.original(), "ab");
        assert_eq!(c.text_before(0), "ab");
    }

    #[test]
    fn failing_step_keeps_previous_text() {
        let mut c = Chain::new("ab".into());
        c.push_tool("test.upper", OptionValues::new());
        c.push_tool("test.fail", OptionValues::new());
        assert_eq!(c.result(), "AB");
        let state = c.state(1).expect("passo 1");
        let error = state.error.as_ref().expect("erro");
        assert!(
            error.message().contains("linha 2, coluna 5"),
            "{}",
            error.message()
        );
        assert!(state.output.is_none());
        // Os passos seguintes continuam editáveis: outro passo depois do que falhou trabalha
        // sobre o último texto bom.
        c.push_tool("test.upper", upper_values("!"));
        assert_eq!(c.result(), "AB!");
    }

    #[test]
    fn manual_edit_survives_earlier_option_change() {
        let mut c = Chain::new("ab".into());
        c.push_tool("test.upper", OptionValues::new());
        c.edit_result("XY".into());
        assert_eq!(c.steps().len(), 2);
        c.set_values(0, upper_values("?"));
        assert_eq!(c.result(), "XY");
        // Só o passo editado foi refeito.
        assert_eq!(c.text_before(1), "AB?");
        // Editar de novo atualiza o mesmo passo manual.
        c.edit_result("XYZ".into());
        assert_eq!(c.steps().len(), 2);
        assert_eq!(c.result(), "XYZ");
    }

    #[test]
    fn push_same_tool_twice_selects() {
        let mut c = Chain::new("ab".into());
        c.push_tool("test.upper", OptionValues::new());
        c.push_tool("test.upper", OptionValues::new());
        assert_eq!(c.steps().len(), 1);
        assert_eq!(c.result(), "AB");
    }

    #[test]
    fn truncate_after_and_undo() {
        let mut c = Chain::new("ab".into());
        c.push_tool("test.upper", OptionValues::new());
        c.push_tool("test.info", OptionValues::new());
        c.push_tool("test.upper", upper_values("!"));
        assert_eq!(c.steps().len(), 3);
        c.truncate_after(0);
        assert_eq!(c.steps().len(), 1);
        assert_eq!(c.result(), "AB");
        assert!(c.undo());
        assert!(c.steps().is_empty());
        assert_eq!(c.result(), "ab");
        assert!(!c.undo());
    }

    #[test]
    fn info_does_not_change_result() {
        let mut c = Chain::new("ab".into());
        c.push_tool("test.upper", OptionValues::new());
        c.push_tool("test.info", OptionValues::new());
        assert_eq!(c.result(), "AB");
        assert!(matches!(c.last_view(), Some(ToolOutput::Info(_))));
        // Um passo de texto depois do relatório: a vista volta a ser o Resultado.
        c.push_tool("test.upper", upper_values("!"));
        assert!(c.last_view().is_none());
    }

    #[test]
    fn remove_reset_recipe_and_original() {
        let mut c = Chain::new("ab".into());
        c.push_tool("test.upper", OptionValues::new());
        c.edit_result("xy".into());
        c.push_tool("test.upper", upper_values("!"));
        assert_eq!(c.result(), "XY!");
        // A receita leva só as ferramentas.
        let recipe = c.recipe();
        assert_eq!(recipe.len(), 2);
        assert!(recipe.iter().all(|s| matches!(s, Step::Tool { .. })));
        // Tirar a edição manual refaz o que vem depois sobre o passo anterior.
        c.remove(1);
        assert_eq!(c.result(), "AB!");
        // Mudar a Entrada refaz tudo.
        c.set_original("cd".into());
        assert_eq!(c.result(), "CD!");
        c.reset();
        assert!(c.steps().is_empty());
        assert_eq!(c.result(), "cd");
        // Índices fora da cadeia não derrubam nada.
        c.remove(5);
        c.truncate_after(5);
        c.set_values(5, OptionValues::new());
        assert!(c.state(0).is_none());
    }

    #[test]
    fn unknown_tool_is_an_error_step() {
        let mut c = Chain::new("ab".into());
        c.push_tool("nao.existe", OptionValues::new());
        assert_eq!(c.result(), "ab");
        assert!(matches!(
            c.state(0).and_then(|s| s.error.as_ref()),
            Some(ToolError::Invalid { .. })
        ));
    }
}
