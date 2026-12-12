# Estúdio: correções da revisão cruzada — plano de implementação

> **Para agentes:** siga as tarefas na ordem. Cada tarefa é um commit, e só o orquestrador commita. Passos com `- [ ]`.

**Objetivo:** corrigir os defeitos que o Claude e o Claude 2 acharam na revisão dos commits `d61ec77..bffb132`. O orquestrador conferiu no código os mais graves.

**Arquitetura:** só correções, sem mudar o desenho. Este plano roda **depois** da Task 2 de `2026-12-06-estudio-seletor.md`, que troca o anel pelo seletor e remove as abas 1–4. Os números de linha abaixo são do commit `bffb132`; procure pelo nome da função.

**Tech Stack:** Rust, egui/eframe 0.38, `toml_edit` 0.23. Essa dependência já está em `apps/toolbox-settings`, e `storage.rs` já a usa.

**Spec:** `docs/superpowers/specs/2026-12-05-estudio-sobreposicao-design.md` e os planos `2026-12-05-estudio-acabamento.md` e `2026-12-06-estudio-seletor.md`.

## Global Constraints

- Regras do `AGENTS.md`:
  - sem polling nem repintura ociosa;
  - sem `unwrap()`/`expect()` fora de testes;
  - nenhuma dependência nova;
  - logs sem texto do usuário.
- Gates:
  - `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` e `cargo test --workspace`;
  - com `set -o pipefail`, conferindo que não aparece `FAILED`;
  - sob `systemd-run --user --scope -p MemoryMax=3G`, com `CARGO_BUILD_JOBS=2`.
- **Testes de teclado** mandam o que o sistema real manda: `Event::Key` **e também** `Event::Text` com a letra. O helper de teste precisa mandar os dois.
- Nunca imprima arquivos de configuração ou credencial inteiros (`*.json` de `~/.config` e de `~/.local/state`, `.env`, `auth*`, `*credentials*`). Use `jq 'paths'`, `stat` ou `grep -c`. Se um segredo aparecer, pare e avise.

## Review Focus

- Digitar sem foco nunca apaga passos. Teste na Task 1.
- O touchpad não pula várias ferramentas num deslize curto. Teste na Task 1.
- Os comentários do `studio.toml` sobrevivem a qualquer gravação feita pela janela. Teste na Task 2.
- Trocar Órbita → Simples → Órbita devolve a cadeia da Órbita. Teste na Task 2.
- A prévia mostra o mesmo resultado que o encaixe vai dar (variante e padrões da pessoa). Teste na Task 2.

---

### Task 1: Teclado, roda e cliques

Os atalhos de uma letra não podem destruir o trabalho quando a pessoa digita. A roda do touchpad conta distância, não eventos. Clique durante a animação não pode acertar a ferramenta errada.

**Files:**
- Modify: `apps/toolbox-settings/src/studio/mod.rs` (`keys`, a busca por digitação, a roda, `reset`, `back_to`, `undo`, testes)
- Modify: `apps/toolbox-settings/src/studio/chain.rs` (ou onde estiver `Chain`), só se o snapshot de desfazer morar lá
- Test: `apps/toolbox-settings/src/studio/mod.rs`

**Interfaces:**
- Produces:
  - `StudioApp.undo_snapshot: Option<Chain>` (ou o equivalente no `Chain`). `reset()`, `back_to()` e remover passo pelo `Del` guardam a cadeia anterior, e `undo()` restaura o snapshot inteiro antes de recorrer ao desfazer de um passo;
  - `StudioApp.wheel_accum: f32` e `const WHEEL_STEP_POINTS: f32 = 50.0`.

- [x] **Step 1: Ajustar o helper e escrever os testes**
  - O helper de atalho manda `Key` e `Text`.
  - Testes novos:
    - `typing_without_focus_never_resets` ("remover" digitado sem foco não muda a cadeia);
    - `shortcut_text_is_swallowed` (depois de `D`, nenhum popup de busca abre e nenhum campo recebe "d");
    - `undo_restores_after_reset_and_back_to`;
    - `touchpad_small_deltas_accumulate` (10 eventos de 8 pt movem 1 passo; um evento `Line` de 1 move 1);
    - `shortcuts_respect_mode` (no Simples, `S`, `B` e `Del` não fazem nada);
    - `click_during_spin_does_nothing_wrong` (clique durante a animação do seletor não aplica ferramenta nenhuma).
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
  - **A busca por digitação sai:**
    - "digitar sem foco abre a busca" deixa de existir;
    - a busca abre com `Ctrl K` e também com `/`;
    - o texto do espaço tracejado ("…ou digite…") passa a dizer "escolha ao lado e aperte Enter".
  - **Atalhos de uma letra** (`R`, `S`, `B`, `D`, `Del`):
    - quando um dispara, o `Event::Text` daquela tecla é removido da fila no mesmo quadro;
    - `R`, `B` e `Del` só valem na Órbita, `S` também.
  - **Roda:**
    - `MouseWheelUnit::Point` soma `delta.y` em `wheel_accum` e dá um passo a cada `WHEEL_STEP_POINTS`, guardando o resto;
    - `Line` e `Page` contam um passo por unidade.
  - **Durante a animação do seletor** (`picker_spin` ativo), os cliques nas linhas e no cartão são ignorados; Enter vale.
  - **`update_cfg`:** se o fechamento devolver `false`, nada é gravado. A janela relê a configuração e mostra o aviso "A ordem mudou em outra janela; recarreguei".
- [x] **Step 4: Rodar** os gates. Esperado: verdes.
- [ ] **Step 5: Commit** — `git commit -m "fix(estudio): atalhos não apagam passos, roda do touchpad por distância e desfazer completo"`

### Task 2: Gravação, prévia e troca de modo

O `studio.toml` deve ser gravado sem perder comentários. A prévia deve usar as mesmas opções do encaixe. A troca de modo não pode jogar fora a cadeia.

**Files:**
- Modify: `apps/toolbox-settings/src/studio/mod.rs` (`update_cfg`, `switch_mode`, uso da prévia, testes)
- Modify: `apps/toolbox-settings/src/studio/picker.rs` (`preview`, `new`, `excerpt`, testes)
- Modify: `apps/toolbox-settings/src/storage.rs` (função de gravação do studio.toml com `toml_edit`, se for o melhor lugar)
- Test: `apps/toolbox-settings/src/studio/mod.rs`, `apps/toolbox-settings/src/studio/picker.rs`

**Interfaces:**
- Produces:
  - `picker::preview(spec: &ToolSpec, values: &OptionValues, input: &str, live_limit: usize) -> Preview`. O chamador passa os valores resolvidos como no `select` (`values_for_variant` ou `values_for`);
  - `StudioApp.orbit_chain: Option<Chain>`, que guarda a cadeia da Órbita ao ir para o Simples e a restaura na volta;
  - a gravação do studio.toml feita pela janela edita só as chaves que mudaram, num `toml_edit::DocumentMut` lido do disco, como a página Estúdio faz.

- [x] **Step 1: Testes**
  - `window_save_keeps_comments`: o studio.toml tem `# minhas notas`; trocar o modo e mudar uma favorita mantém o comentário, e o valor muda.
  - `orbit_chain_survives_mode_round_trip`: abre a receita "Dois", vai para o Simples e volta para a Órbita; os 2 passos voltam.
  - `preview_uses_variant_and_user_defaults`: com a favorita `text.case#camel`, a prévia é igual ao que o encaixe produz.
  - `missing_set_is_skipped_in_picker`: com a pílula de um conjunto apagado, o seletor abre em Favoritas ou em Texto.
  - `excerpt_zero_is_safe`.
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar** conforme as Interfaces.
  - No Simples, `select`/`apply` continuam trocando o único passo, mas a cadeia da Órbita fica guardada em `orbit_chain`.
  - `excerpt` usa `saturating_sub`.
- [x] **Step 4: Rodar** os gates 3 vezes no laço com pipefail. Esperado: verdes.
- [ ] **Step 5: Commit** — `git commit -m "fix(estudio): studio.toml mantém comentários, prévia igual ao encaixe e cadeia preservada ao trocar de modo"`
