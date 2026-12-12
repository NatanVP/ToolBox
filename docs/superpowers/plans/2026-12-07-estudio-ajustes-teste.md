# Estúdio e IA: ajustes do primeiro teste — plano de implementação

> **Para agentes:** cada agente trabalha na própria worktree, nas tarefas deste plano que lhe cabem, em ordem. Cada tarefa vira um commit, e só o orquestrador commita. Os passos usam `- [ ]`.

**Objetivo:** corrigir o que o usuário achou ao testar a Leva 1 (2026-12-07) e criar o "Pedir à IA" no menu, com o resultado indo para a área de transferência.

**Arquitetura:** três frentes paralelas, cada uma numa worktree, separadas pela área do código:

| Frente | Agente | Tarefas | Área |
|---|---|---|---|
| A | Codex | 1 e 2 | Estúdio: janela e diferenças |
| B | Claude | 3 | daemon e janela layer-shell |
| C | Claude 2 | 4 e 5 | config do Estúdio, seletor e página de configurações |

A Task 6 é uma análise sem código, feita depois que as frentes forem juntadas.

**Tech Stack:** Rust; egui/eframe 0.38; smithay-client-toolkit + tiny-skia (janelas do daemon); o cliente ChatGPT que já existe.

**Spec:** as falas do usuário de 2026-12-07, reproduzidas em cada tarefa.

## Global Constraints

- Regras do `AGENTS.md`:
  - sem polling e sem repintura ociosa;
  - sem `unwrap()`/`expect()` fora de testes;
  - nenhuma dependência nova sem justificativa no `Cargo.toml`;
  - logs sem texto do usuário (nem o prompt, nem o texto selecionado).
- O texto só vai para o ChatGPT por ação explícita do usuário.
- Gates na worktree: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` e `cargo test --workspace`.
  - Rode com `set -o pipefail` e confira que não sai `FAILED`.
  - Rode sob `systemd-run --user --scope -p MemoryMax=3G`, com `CARGO_BUILD_JOBS=2`.
- Nunca use `ui.dnd_drag_source`.
- Nunca imprima arquivos de configuração ou credencial inteiros (`*.json` de `~/.config` e `~/.local/state`, `.env`, `auth*`, `*credentials*`). Use `jq 'paths'`, `stat` ou `grep -c`. Se um segredo aparecer, pare e avise.

## Review Focus

- **studio.toml antigo com `modo = "simples"`:** abre na Órbita, sem aviso de erro, e o campo é ignorado sem apagar o resto. Teste na Task 1.
- **Diferença com uma palavra trocada no meio de uma linha longa:** só essa palavra fica grifada (tirada em vermelho, nova em verde). Teste na Task 2.
- **Pedir à IA sem nada selecionado:** usa o texto da área de transferência. Sem nenhum dos dois, mostra um aviso curto e não abre o cartão. Teste na Task 3.
- **Receita apagada que estava dentro de um conjunto:** o conjunto continua abrindo, sem o item. Teste na Task 5.
- **Todas as categorias desligadas:** o seletor mostra as favoritas e os conjuntos. Sem nada, mostra "Nada aqui" e a busca continua funcionando. Teste na Task 4.

---

### Task 1: Tirar o modo Simples (frente A)

Fala do usuário: "remova o Órbita e o Simples e deixe só o Órbita… o Simples ficou muito feio… o atual está perfeito".

**Files:**
- Delete: `apps/toolbox-settings/src/studio/simple.rs`
- Modify: `apps/toolbox-settings/src/studio/mod.rs` (troca de modo, barra de baixo, atalhos por modo, `orbit_chain`)
- Modify: `apps/toolbox-settings/src/studio/overlay.rs` (aba usada só pelo Simples e pela troca de modo)
- Modify: `apps/toolbox-settings/src/storage.rs` (gravação sem a chave antiga)
- Modify: `apps/toolbox-settings/src/studio_page.rs` (o seletor "Estilo do Estúdio" sai)
- Modify: `crates/toolbox-core/src/studio/config.rs`
- Test: os mesmos arquivos

**Interfaces:**
- Produces:
  - `StudioConfig` deixa de ter `mode`.
  - A chave `modo` de arquivos antigos é aceita e ignorada. Gravações feitas por `toml_edit` removem só essa chave e mantêm o resto do arquivo.

- [x] **Step 1: Testes**
  - `old_toml_with_simple_mode_opens_orbit`
  - `saving_drops_only_the_mode_key`
  - `no_mode_switch_in_bottom_bar` (o accesskit não acha "Simples")
  - Remover os testes do Simples que deixarem de fazer sentido.
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
- [x] **Step 4: Gates verdes**
- [ ] **Step 5: Commit** — `git commit -m "refactor(estudio): remove o modo Simples e fica só a Órbita"`

### Task 2: "Ver diferenças" grifando o que mudou (frente A)

Fala do usuário: "o texto diferente não fica grifado, ele não compara os dois textos para identificar o que mudou".

**Files:**
- Modify: `apps/toolbox-settings/src/studio/view.rs` (diferença por palavras e o desenho)
- Modify: `apps/toolbox-settings/src/studio/mod.rs` (de onde a vista tira os dois textos)
- Test: `apps/toolbox-settings/src/studio/view.rs` e `apps/toolbox-settings/src/studio/mod.rs`

- [x] **Step 1: Reproduzir.** Com `superpowers:systematic-debugging`, ache a causa antes de corrigir:
  - que textos a vista compara: Entrada contra Resultado, ou o resultado contra ele mesmo;
  - se o grifo é desenhado;
  - se o cache (`diff_cache`) fica velho.

  Reproduzido em memória. A vista da ferramenta tinha prioridade sobre "Ver diferenças". O desenho usava fundo verde nas inserções e somente risco nas remoções. Quando a Entrada aguardava Aplicar, o cache reaproveitava o texto anterior. Um passo novo já invalidava o cache.
  O botão Rodar ficava abaixo da área visível quando a instrução ocupava muitas linhas, mesmo dentro do limite de 500 caracteres.
- [x] **Step 2: Testes**
  - `diff_highlights_changed_word_inside_long_line`
  - `diff_compares_input_against_result`
  - `diff_cache_invalidates_on_new_step`
  - `identical_texts_say_no_differences`
  - `diff_updates_when_input_is_waiting_for_apply`
  - `ai_run_button_is_visible_with_a_long_instruction`
- [x] **Step 3: Implementar.** Requisitos:
  - partes removidas com fundo vermelho translúcido e riscadas;
  - partes adicionadas com fundo verde translúcido;
  - o resto do texto normal;
  - uma linha de resumo no topo: "N trechos mudaram".
  - colocar Rodar acima do campo de instrução no passo de IA.
- [x] **Step 4: Gates verdes**
- [ ] **Step 5: Commit** — `git commit -m "fix(estudio): Ver diferenças compara entrada e resultado e grifa o que mudou"`

### Task 3: "Pedir à IA" pelo menu, com o resultado na área de transferência (frente B)

Fala do usuário: "selecione o texto, ele copie, e eu informe à IA o prompt de como quero que ela mude o texto… a IA reescreve o texto e já coloca o resultado na minha área de transferência".

**Files:**
- Modify: `crates/toolbox-core/src/action.rs` (`Action::AskAi`, TOML `type = "ask_ai"`)
- Modify: `crates/toolbox-linux/src/clip_window.rs` ou um módulo irmão (o cartão "Pedir à IA", reaproveitando o modo cartão da prévia)
- Modify: `apps/toolboxd/src/` (`worker.rs` e `text_tools.rs`: copiar a seleção, abrir o cartão, chamar a IA com o prompt, pôr o resultado na área de transferência)
- Modify: `apps/toolbox-settings/src/menu_model.rs` (o item "Pedir à IA" na gaveta de Texto com IA do catálogo)
- Modify: `apps/toolboxd/src/default_config.toml` (o item já na gaveta de Texto com IA)
- Test: os mesmos arquivos

**Interfaces:**
- Produces:
  - `Action::AskAi`, repetível. O Repetir refaz com o mesmo prompt sobre a seleção nova.
  - O cartão tem:
    - o começo do texto pego (2 linhas, apagado);
    - um campo "O que fazer com este texto?" com foco;
    - a dica "Enter envia · Esc cancela".
  - Enquanto a IA trabalha, a pílula da IA que já existe aparece. No fim: "Resultado copiado".

- [x] **Step 1: Testes**
  - `ask_ai_uses_selection_then_clipboard_fallback`
  - `ask_ai_without_text_shows_notice`
  - `ask_ai_sends_prompt_and_text_and_copies_result` (cliente falso)
  - `ask_ai_esc_sends_nothing`
  - `ask_ai_error_keeps_clipboard_intact`
  - `ask_ai_prompt_never_logged`
  - `ask_ai_is_repeatable_with_same_prompt`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar.**
  - O prompt vai como instrução, e o texto como conteúdo, no mesmo formato do `text_ai` custom que já existe.
  - Os últimos 5 prompts ficam **só em memória**, para ↑/↓ no campo.
  - Ditado no campo **não** entra agora. Fica anotado para a próxima leva ("Editar por voz").
- [x] **Step 4: Gates verdes** 3 vezes, no laço.
- [ ] **Step 5: Commit** — `git commit -m "feat(ia): Pedir à IA com prompt livre e resultado na área de transferência"`

### Task 4: Ligar e desligar categorias do seletor (frente C)

Fala do usuário: "na primeira aba de ferramentas (texto, devs e dados), quero poder ativar e desativar o que vai aparecer".

**Files:**
- Modify: `crates/toolbox-core/src/studio/config.rs` (`hidden_categories: Vec<Category>`, com `#[serde(default)]`)
- Modify: `apps/toolbox-settings/src/studio/picker.rs` (`new` pula as escondidas)
- Modify: `apps/toolbox-settings/src/studio_page.rs` (um interruptor "Mostrar no seletor" no cabeçalho de cada categoria da primeira aba)
- Test: os mesmos arquivos

- [x] **Step 1: Testes**
  - `hidden_category_not_in_picker`
  - `all_hidden_shows_favorites_and_sets`
  - `nothing_visible_shows_empty_and_search_still_works`
  - `toggle_saved_keeping_comments`
  - `hidden_category_tools_still_found_by_search`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
- [x] **Step 4: Gates verdes**
- [ ] **Step 5: Commit** — `git commit -m "feat(estudio): ligar e desligar categorias do seletor"`

### Task 5: Receitas no Estúdio e dentro dos conjuntos (frente C)

Fala do usuário: "criei uma receita nova, mas ela não aparece em nenhum lugar do estúdio e não consigo adicioná-la aos conjuntos".

**Files:**
- Modify: `apps/toolbox-settings/src/studio/picker.rs` (uma categoria "Receitas", depois dos conjuntos, com as receitas salvas. Escolher uma aplica todos os passos dela de uma vez)
- Modify: `crates/toolbox-core/src/studio/config.rs` (o item de conjunto aceita uma receita, se ainda não aceitar)
- Modify: `apps/toolbox-settings/src/studio_page.rs` ("Adicionar" no conjunto oferece também as receitas)
- Test: os mesmos arquivos

- [x] **Step 1: Reproduzir.** Primeiro, confirme por que uma receita criada pela página não aparece: se é gravação, leitura ou só falta mostrar. Escreva a causa no relatório.
- [x] **Step 2: Testes**
  - `saved_recipe_appears_in_picker`
  - `picking_recipe_applies_all_steps`
  - `set_can_hold_recipe_and_tool`
  - `deleted_recipe_in_set_is_skipped`
  - `recipe_category_hidden_when_no_recipes`
- [x] **Step 3: Implementar.** No seletor, a receita mostra no cartão de prévia o resultado da receita inteira, com o mesmo limite de texto grande da prévia.
- [x] **Step 4: Gates verdes**, 3 vezes no laço.
- [ ] **Step 5: Commit** — `git commit -m "feat(estudio): receitas no seletor e dentro dos conjuntos"`

### Task 6 [ANÁLISE]: Por que a interface do Estúdio parece crua

Ouvir os agentes e montar propostas de acabamento no canvas, para o usuário escolher.

Fala do usuário: "a UI do estúdio inteiro está muito crua… esquisita, parece inacabada".

**Files:**
- Create: pranchas novas no canvas (protótipo interno) (seção "Acabamento do Estúdio")

- [ ] **Step 1: Crítica dos três agentes.** Cada um lê o código de desenho e diz onde a interface parece inacabada, com 8 pontos concretos.
  - Código lido: `studio/mod.rs`, `overlay.rs`, `view.rs`, `studio_page.rs` e `window_style.rs`.
  - Pontos de olhar: espaçamento, hierarquia, estados vazios, foco, alinhamento, tipografia, ícones e transições.
- [ ] **Step 2: Propostas no canvas.** O orquestrador desenha de 4 a 6 propostas no canvas, para a janela do Estúdio e para a página Estúdio das configurações.
- [ ] **Step 3: O usuário escolhe.** A escolha vira um plano próprio.
- [ ] **Step 4: Commit** — `git commit -m "docs(estudio): análise do acabamento e propostas"`
