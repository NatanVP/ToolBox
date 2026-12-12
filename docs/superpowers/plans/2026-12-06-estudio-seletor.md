# Estúdio: seletor de duas rodas com prévia no lugar do anel — plano de implementação

> **Para agentes:** siga as tarefas na ordem. Cada tarefa é um commit, e só o orquestrador commita. Os passos usam `- [ ]`.

**Objetivo:** na Órbita, trocar o anel de ferramentas por um seletor ao lado dos cartões, com duas colunas (categoria | ferramenta) e a ferramenta em foco aberta num cartão com prévia.

**Arquitetura:**
- Lógica pura em `apps/toolbox-settings/src/studio/picker.rs`, que reaproveita `ring::Spin`, `ring::ease_out` e `ring::Layout`.
- Desenho em `mod.rs` e `overlay.rs`, no lugar do anel.
- O modo Simples não muda.
- Reordenar ferramentas sai da sobreposição e fica só na página Estúdio das configurações, que já faz isso.

**Tech Stack:** Rust, egui/eframe 0.38.

**Spec:** `docs/superpowers/specs/2026-12-05-estudio-sobreposicao-design.md`, mais a escolha do usuário de 2026-12-06: a prancha **"Seletor 2+3 · Duas rodas com prévia"** (`Sel23`) do canvas (protótipo interno). Os valores dela estão copiados abaixo.

## Global Constraints

- Regras do `AGENTS.md`:
  - sem polling e sem repintura ociosa;
  - sem `unwrap()`/`expect()` fora de testes;
  - nenhuma dependência nova;
  - logs sem texto do usuário.
- Gates, rodados com `set -o pipefail` e conferindo que não há `FAILED`, sob `systemd-run --user --scope -p MemoryMax=3G` e com `CARGO_BUILD_JOBS=2`:
  - `cargo fmt --all --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace`
- Atalhos de uma tecla e as setas valem só sem campo de texto focado e com a busca fechada. Essa já é a regra do acabamento.
- Acabamento "Linha fina + teclado" (plano `2026-12-05-estudio-acabamento.md`):

  | Elemento | Valor |
  |---|---|
  | Linhas finas | `rgba(255,255,255,0.08–0.10)` |
  | Texto apagado | `#8A919D` |
  | Teclas | `overlay::keycap` |
  | Cor de destaque | a do tema |

- Cores das categorias: Favoritas `#FCD34D`, Texto `#93C5FD`, Dev `#C4B5FD`, Dados `#5EEAD4`. O conjunto aberto usa a cor de destaque.
- Animação: 280 ms com `ring::ease_out`. Movimento reduzido do tema faz a troca instantânea.
- Nunca imprima arquivos de configuração ou credencial inteiros (`*.json` de `~/.config` e `~/.local/state`, `.env`, `auth*`, `*credentials*`). Use `jq 'paths'`, `stat` ou `grep -c`. Se um segredo aparecer, pare e avise.

## Review Focus

- Texto acima de `live_limit`: a prévia não roda a ferramenta e mostra só a descrição, com "Texto grande: a prévia aparece ao encaixar". Teste na Task 1.
- Ferramenta que falha no texto (JSON inválido): a prévia mostra a mensagem de erro curta, sem pânico e sem bloquear a escolha. Teste na Task 1.
- Categoria vazia (todas as ferramentas desligadas, ou sem favoritas): a coluna mostra "Nada aqui" e Enter não faz nada. Teste na Task 1.
- Roda girada muito rápido: o foco acompanha sem enfileirar animação, e a prévia só é calculada para a ferramenta onde a roda parou. Teste na Task 2.
- Conjunto aberto pela pílula: vira a primeira categoria e já começa selecionado. Teste na Task 1.

---

### Task 1: Lógica do seletor e da prévia

Funções puras que dizem que categorias e ferramentas o seletor mostra, como a roda e as setas andam, e o que a prévia exibe.

**Files:**
- Create: `apps/toolbox-settings/src/studio/picker.rs`
- Modify: `apps/toolbox-settings/src/studio/mod.rs` (`mod picker;`)
- Test: `apps/toolbox-settings/src/studio/picker.rs`

**Interfaces:**
- Consumes:
  - `rail::Tab`, `rail::refs`;
  - `StudioConfig::ordered`;
  - `ToolSpec.run`, `ToolSpec.description`;
  - `ring::Spin`.
- Produces:
  - `pub struct Picker { pub cats: Vec<rail::Tab>, pub cat: usize, pub tool: Vec<usize> }`.
    - `tool[i]` é a ferramenta em foco da categoria `i`, lembrada ao trocar de categoria.
  - `pub fn new(cfg: &StudioConfig, opened_set: Option<&str>) -> Picker`.
    - A ordem das categorias é: o conjunto aberto (se houver), Favoritas, depois `Category::LEVA1`.
    - Começa no conjunto, se houver. Senão, em Favoritas quando elas não estão vazias. Senão, em Texto.
  - `pub fn tools(cfg: &StudioConfig, tab: &rail::Tab) -> Vec<ToolRef>`.
    - Favoritas: as favoritas habilitadas.
    - Categoria: `cfg.ordered(c)`, sem as favoritas na frente.
    - Conjunto: `rail::refs`.
  - `impl Picker`:
    - `pub fn step_tool(&mut self, len: usize, steps: i32)`: limita ao intervalo, sem dar a volta.
    - `pub fn step_cat(&mut self, steps: i32)`: limita ao intervalo.
    - `pub fn focused(&self, cfg: &StudioConfig) -> Option<ToolRef>`.
  - `pub enum Preview { Text { before: String, after: String }, Big, Error(String), Empty }`.
  - `pub fn preview(spec: &ToolSpec, input: &str, live_limit: usize) -> Preview`.
    - Roda a ferramenta com as opções padrão.
    - `before` e `after` são o começo de cada texto, até 90 caracteres e 2 linhas, com "…" quando cortado.
    - Se `input.len() > live_limit`, devolve `Big`.
    - Se a ferramenta der erro, devolve `Error` com até 80 caracteres.
    - Com entrada vazia, devolve `Empty`.

- [x] **Step 1: Testes**
  - `set_comes_first_and_is_selected`
  - `starts_on_favorites_or_text_when_empty`
  - `category_tools_do_not_repeat_favorites_first`
  - `step_tool_clamps_at_ends` (com 8 ferramentas, −1 no início fica em 0 e +20 vai para 7)
  - `step_cat_remembers_tool_per_category`
  - `empty_category_has_no_focus`
  - `preview_formats_json` (Formatar JSON sobre `{"b":1,"a":2}` dá `after` começando com `{`)
  - `preview_big_text` (entrada maior que `live_limit` dá `Big`)
  - `preview_error_is_short` (JSON inválido dá `Error`, com tamanho até 80)
  - `preview_empty_input`
- [x] **Step 2: Rodar e ver falhar.** Comando: `cargo test -p toolbox-settings picker::`. Esperado: FAIL, porque o código ainda não compila.
- [x] **Step 3: Implementar** o que está em Interfaces.
- [x] **Step 4: Rodar.** Os testes passam e os gates ficam verdes.
- [x] **Step 5: Commit:** `git commit -m "feat(estudio): lógica do seletor de duas rodas e da prévia"`

### Task 2: Seletor na tela no lugar do anel

Desenha as duas colunas e o cartão com prévia à direita, liga a roda, as setas e o Enter, e remove o anel e as abas de cima.

**Files:**
- Modify: `apps/toolbox-settings/src/studio/mod.rs` (desenho do anel → seletor, `top_bar` sem abas, `keys`, roda, testes do anel)
- Modify: `apps/toolbox-settings/src/studio/overlay.rs` (remove `orbit`/`link` se ficarem sem uso)
- Modify: `apps/toolbox-settings/src/studio/ring.rs` (remove `ring_list`, `visible`, `wheel`, `slot_pos`, `slot_pos_f`, `fade`, `SLOTS` se ficarem sem uso; `Layout` ganha os retângulos do seletor)
- Modify: `apps/toolbox-settings/src/studio/rail.rs` (remove a reordenação da sobreposição)
- Modify: `crates/toolbox-core/src/studio/chain.rs` (permite encaixar e reabrir passos consecutivos com a mesma ferramenta)
- Test: `apps/toolbox-settings/src/studio/mod.rs`, `apps/toolbox-settings/src/studio/ring.rs`

**Interfaces:**
- Consumes: Task 1 (`Picker`, `tools`, `preview`, `Preview`).
- Produces:
  - campos `picker: picker::Picker`, `picker_spin: Option<ring::Spin>` e `preview_cache: Option<(ToolRef, u64, picker::Preview)>` em `StudioApp`. O `u64` é um hash da entrada, e a prévia é refeita só quando a ferramenta em foco ou a entrada mudam;
  - `#[cfg(test)] picker_rects: Vec<(ToolRef, egui::Rect)>` e `#[cfg(test)] preview_rect: Option<egui::Rect>`.

- [x] **Step 1: Testes.** Os testes do anel (clique, arraste, roda sobre o véu ou sobre o cartão, troca de categoria) são substituídos por:
  - `wheel_moves_tool_focus` (um degrau para baixo, fora dos cartões, avança o foco em 1)
  - `shift_wheel_and_arrows_change_category`
  - `arrows_ignored_inside_input`
  - `enter_applies_focused_tool` (a cadeia ganha um passo com a ferramenta em foco)
  - `click_on_row_focuses_and_click_on_preview_applies`
  - `preview_recomputed_only_on_change` (dois quadros iguais calculam a prévia uma vez; use um contador de teste)
  - `fast_wheel_retargets_spin` (cinco degraus em 100 ms deixam o foco em +5 e uma única animação)
  - `picker_does_not_overlap_cards` (em 1366×768 e 3840×2160, os retângulos do seletor não cruzam os cartões e ficam dentro da tela)
  - `header_has_no_category_tabs` (o accesskit não acha "Favoritas" na barra de cima)

  Os demais testes da Órbita, do Simples e dos atalhos continuam passando.
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar** com os valores da prancha `Sel23`, na base 1440×900, escalados por `Layout.scale`.
  - **Posições:**
    - os cartões (Entrada, passos, Resultado) e as barras de cima e de baixo andam **−200 px** em x;
    - o seletor começa em `x0 = 1010`.
  - **Coluna de categorias:**
    - em `x0+14`, com o nome em maiúsculas na cor da categoria, 56 px entre linhas, centrada em y 450;
    - a categoria em foco tem 13 px e opacidade 1. As outras têm 11 px e opacidade `max(0.2, 1 − 0.3·|distância|)`.
    - um divisor vertical de 1 px fica em `x0+108`, de y 250 a 650.
  - **Coluna de ferramentas:** em `x0+124`, com 296 px de largura.
    - **O item em foco** é um cartão centrado em y 450. Ele tem fundo `rgb(18,19,24)`, borda de 1 px na cor de destaque, raio 14 e brilho suave, e contém:
      - o ícone num círculo de 32 px na cor de destaque, o nome (15 px, negrito) e a descrição (12 px, `#8A919D`);
      - a caixa da prévia em mono 11 px: `before` e, embaixo, `→ after`, ou o texto de `Big` ou `Error`;
      - o rodapé "Encaixar como passo N" com a tecla `Enter`.
    - **Os outros itens** são linhas de 50 px, com ícone de 26 px na cor da categoria e o nome em 13 px. Eles ficam 120 px acima ou abaixo do cartão, com opacidade `max(0.12, 1 − 0.22·|distância|)`, e não aparecem fora de y 150–760.
    - O foco desliza com `picker_spin`: as linhas e o cartão interpolam a posição. A prévia aparece quando a animação termina.
  - **Dica:** em `x0+14`, y 780: "roda: ferramenta · Shift + roda ou ← →: categoria".
  - **Barra de cima:** "Estúdio" e "Buscar Ctrl K", sem as abas, sem os atalhos 1–4 e sem o contador.
  - **Entrada:**
    - roda fora dos cartões, ou sobre o seletor, move o foco;
    - Shift+roda ou ←/→ trocam a categoria;
    - ↑/↓ movem o foco;
    - Enter (sem foco num campo) ou clique no cartão aplica;
    - clique numa linha só foca.
  - O slot tracejado da coluna de passos passa a dizer "escolha ao lado e aperte Enter".
- [x] **Step 4: Rodar.** Os gates ficam verdes 3 vezes, no laço com pipefail e checagem de `FAILED`.
- [ ] **Step 5: Conferência manual (usuário).** Abrir pelo gesto, girar a roda, trocar de categoria, ver a prévia e encaixar com Enter.
- [ ] **Step 6: Commit:** `git commit -m "feat(estudio): seletor de duas rodas com prévia no lugar do anel"`
