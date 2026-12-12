# Ideias para o ToolBox — Leva 1 (as 7 ★) — plano de implementação

> **Para agentes:** cada agente trabalha na própria worktree, nas tarefas que este plano lhe dá, em ordem. Uma tarefa = um commit, e quem commita é só o orquestrador. Os passos usam `- [ ]`.

**Objetivo:** implementar as 7 ideias marcadas com ★ no canvas (protótipo interno). Cada ideia tem uma prancha com o desenho; o nome da prancha está na tarefa.

**Arquitetura:** três frentes paralelas, cada uma numa worktree própria, separadas pela área do código:

| Frente | Quem | Área | Tarefas |
|---|---|---|---|
| A | Codex | Estúdio | 1, 2 |
| B | Claude | Ações, menu radial e daemon | 3, 4, 5 |
| C | Claude 2 | Instalação, KDE e configurações | 6, 7 |

O orquestrador junta as frentes no `main`, uma tarefa por vez, e roda os gates a cada junção.

**Tech Stack:** Rust; egui/eframe 0.38; smithay-client-toolkit, layer-shell e tiny-skia (janelas do daemon); zbus (D-Bus); toml/toml_edit.

**Spec:** as pranchas do canvas e as decisões abaixo. Por decisão do orquestrador, a Leva 1 não tem spec separada.

## Global Constraints

- Regras do `AGENTS.md`, todas:
  - sem polling e sem repintura ociosa;
  - sem `unwrap()`/`expect()` fora de testes;
  - cada dependência nova precisa de uma linha no `Cargo.toml` dizendo por que existe (prefira nenhuma);
  - logs sem teclas, sem clipboard, sem títulos de janela e sem texto do usuário;
  - nada roda como root;
  - ações `launch` sem shell.
- **Privacidade:** texto do usuário só sai da máquina (ChatGPT) por ação explícita dele (um clique ou um item do menu escolhido). Nunca em segundo plano.
- **Gates** (dentro da própria worktree): `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` e `cargo test --workspace`.
  - Rode com `set -o pipefail` e confira que não há `FAILED`.
  - Rode sob `systemd-run --user --scope -p MemoryMax=3G`, com `CARGO_BUILD_JOBS=2`.
- **Visual:** o acabamento "Linha fina + teclado" do Estúdio vale para telas egui novas. As janelas do daemon seguem o tema atual do menu.
- **Idioma:** textos de interface e comentários em português com acentos; identificadores em inglês.
- **Segredos:** nunca imprima arquivos de configuração ou credencial inteiros (`*.json` de `~/.config`, de `~/.local/state`, `.env`, `auth*`, `*credentials*`). Use `jq 'paths'`, `stat` ou `grep -c`. Se um segredo aparecer, pare e avise.
- **Arquivos do KDE:** escrever `.desktop` e o plugin do KRunner em `~/.local/share` é permitido só pelo instalador (`scripts/install-user.sh`). Remover fica com `scripts/uninstall-user.sh`. O usuário autorizou em 2026-12-07 ("pode fazer tudo").

## Review Focus

- Texto grande ou binário no clipboard ao usar Repetir, Frases ou KRunner: nada trava nem estoura memória. Teste na Task 3 e na Task 6.
- ChatGPT fora do ar ou sem login: o passo de IA e a prévia mostram um erro curto, sem pânico e sem perder o texto. Teste na Task 2 e na Task 5.
- Conjunto renomeado ou apagado enquanto o Estúdio está aberto: o seletor não quebra. Teste na Task 1.
- Frase com campo `{perguntar:…}` cancelada com Esc: nada é colado. Teste na Task 4.
- Instalador rodado duas vezes, ou desinstalado: os `.desktop` e o plugin não duplicam nem ficam órfãos. Teste na Task 6.

---

### Task 1: Conjuntos como categorias fixas (frente A, prancha `IdConjuntos`)

Os conjuntos ganham ícone, cor e "mostrar no seletor". Os marcados aparecem sempre como categorias no seletor do Estúdio, depois de Dados.

**Files:**
- Modify: `crates/toolbox-core/src/studio/config.rs` (`ToolSet`)
- Modify: `apps/toolbox-settings/src/studio/picker.rs` (`new`, `tools`)
- Modify: `apps/toolbox-settings/src/studio_page.rs` (editor do conjunto)
- Modify: `apps/toolbox-settings/src/storage.rs` (gravação com `toml_edit`, se precisar)
- Test: os mesmos arquivos

**Interfaces:**
- Produces:
  - `ToolSet { name, tools, icon: Option<String>, color: Option<String>, in_picker: bool }`.
  - Os campos novos usam `#[serde(default)]`. `in_picker` vale `true` por padrão.
  - `icon` é um nome do conjunto fixo de ícones do Estúdio. `color` é um hex `#RRGGBB` validado.

- [x] **Step 1: Testes**
  - `old_toolset_defaults` (studio.toml antigo abre com `in_picker = true` e sem ícone ou cor)
  - `sets_in_picker_after_data_in_order`
  - `hidden_set_not_in_picker_but_opens_by_pill`
  - `invalid_color_ignored_with_warning`
  - `set_renamed_while_open_keeps_picker_valid`
  - `studio_page_edits_icon_color_and_flag`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
  - No seletor, o nome da categoria vem em maiúsculas e na cor do conjunto (sem cor: a de destaque), com o ícone antes do nome.
  - O editor na página Estúdio segue a prancha:
    - campo Nome;
    - grade de 7 ícones;
    - 6 cores: `#FDBA74`, `#F9A8D4`, `#93C5FD`, `#5EEAD4`, `#C4B5FD` e `#FCD34D`;
    - interruptores "Mostrar no seletor do Estúdio" e "Pílula no menu radial". O segundo só cria ou remove a pílula usando o mecanismo que já existe.
- [x] **Step 4: Gates verdes**
- [ ] **Step 5: Commit** — `git commit -m "feat(estudio): conjuntos com ícone e cor como categorias fixas do seletor"`

### Task 2: Passo de IA no Estúdio (frente A, prancha `IdPassoIA`)

Uma ferramenta "Pedir à IA", com uma instrução livre, que entra na cadeia e nas receitas. Ela só roda quando a pessoa aperta Rodar.

**Files:**
- Modify: `crates/toolbox-core/src/studio/` (a ferramenta e uma marca de "manual/assíncrona" no `ToolSpec` ou no passo)
- Modify: `apps/toolbox-settings/src/studio/mod.rs` (rodar numa thread, estado "rodando", resultado no passo)
- Modify: `apps/toolbox-settings/Cargo.toml`, só se precisar de `toolbox-linux` para o cliente ChatGPT já existente. Não crie outro cliente.
- Test: os mesmos

**Interfaces:**
- Consumes: o cliente ChatGPT que já existe em `crates/toolbox-linux/src/rewrite/chatgpt*.rs`, o mesmo que o `TextAi` usa.
- Produces: a ferramenta `ai.ask` (nome "Pedir à IA", categoria Texto), com a opção `instrucao` (texto livre, até 500 caracteres).

- [x] **Step 1: Testes** (o cliente fica atrás de um trait com uma implementação falsa nos testes)
  - `ai_step_never_runs_live`: mudar a entrada ou as opções não chama o cliente.
  - `ai_step_runs_on_button_in_thread`: o resultado chega e não há repintura ociosa depois.
  - `ai_error_is_short_and_keeps_input`: erro curto, e a entrada fica intacta.
  - `recipe_with_ai_step_round_trips`.
  - `ai_step_in_recipe_waits_for_run`: abrir a receita não chama a IA.
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
  - O passo mostra o rótulo "não roda sozinho" e o botão `Rodar`. Enquanto roda: "Pedindo à IA…" e o botão Cancelar.
  - Sem login no ChatGPT, o passo mostra "Entre com o ChatGPT nas configurações". Use a mensagem e o mecanismo que o `TextAi` já tem.
  - Os passos depois dele esperam o resultado.
- [x] **Step 4: Gates verdes**
- [ ] **Step 5: Commit** — `git commit -m "feat(estudio): passo Pedir à IA que só roda sob comando"`

### Task 3: Repetir a última ação (frente B, prancha `IdRepetir`)

O daemon lembra a última ação repetível e a refaz por um item de menu ou por `toolboxd ctl repetir`.

**Files:**
- Modify: `crates/toolbox-core/src/action.rs` (`Action::Repeat`)
- Modify: `apps/toolboxd/src/` (`worker.rs`/`logic.rs`: guardar a última ação; `main.rs`/`ipc.rs`: `ctl repetir`)
- Modify: `apps/toolbox-settings/src/menu_model.rs` e `menu_page.rs` (oferecer o item "Repetir")
- Test: os mesmos

**Interfaces:**
- Produces:
  - `Action::Repeat` (TOML `type = "repeat"`).
  - O IPC aceita o comando `repetir`.
  - Ações repetíveis: `TextAi`, `Transform`, `ImageTool`, `PdfTool`, `Screenshot`, `Ocr`, `PickColor` e `Snippet` (Task 4).
  - Não repetíveis: `Repeat`, `Dictation*`, `Launch`, `Keys`, `ClipboardHistory` e `Studio`.

- [x] **Step 1: Testes**
  - `repeat_without_history_is_noop_with_notice`
  - `repeat_reruns_last_repeatable`
  - `non_repeatable_does_not_replace_last`
  - `repeat_is_not_recorded_as_last`
  - `ctl_repetir_parses`
  - `last_action_not_persisted_to_disk`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
  - A última ação fica só em memória.
  - O rótulo do item no menu radial é "Repetir" e, na linha de baixo, o nome da última ação (por exemplo "Corrigir"). Isso só vale se o menu já suportar rótulo dinâmico; se não suportar, fica só "Repetir".
  - O log registra só o tipo da ação.
- [x] **Step 4: Gates verdes**
- [ ] **Step 5: Commit** — `git commit -m "feat(menu): ação Repetir e toolboxd ctl repetir"`

### Task 4: Frases prontas (frente B, prancha `IdSnippets`)

Textos salvos com campos, colados no app ativo. Uma janela com busca lista as frases.

**Files:**
- Modify: `crates/toolbox-core/src/` (config: `[[snippets]]` com `name` e `text`; expansão dos campos como função pura)
- Modify: `crates/toolbox-core/src/action.rs` (`Action::Snippets` abre a lista; `Action::Snippet { name }` cola direto)
- Modify: `crates/toolbox-linux/src/clip_window.rs` (um modo "frases" na janela do histórico: mesma busca e teclado, mais um campo de texto para `{perguntar}`)
- Modify: `apps/toolboxd/src/` (ligar as ações; colar pelo caminho que o clipboard já usa)
- Modify: `apps/toolbox-settings/src/` (uma seção "Frases" para criar, editar e apagar)
- Test: os mesmos

**Interfaces:**
- Produces:
  - `pub fn expand(text: &str, ctx: &SnippetCtx) -> Expansion`, onde `Expansion` é `Ready(String)` ou `NeedsInput(Vec<String>)` (rótulos dos `{perguntar:…}`).
  - Campos: `{data}` (dd/mm/aaaa), `{data:FORMATO}` (`dd`, `mm`, `aaaa`, `HH`, `MM`), `{hora}` (HH:MM), `{clipboard}`, `{seleção}` (e também `{selecao}`), `{perguntar:rótulo}`.
  - `{{` e `}}` escrevem chaves literais.

- [x] **Step 1: Testes**
  - `expand_date_time_formats`
  - `expand_clipboard_and_selection`
  - `ask_fields_collected_in_order`
  - `literal_braces`
  - `unknown_field_left_as_is`
  - `esc_on_ask_pastes_nothing`
  - `snippet_config_round_trip_keeps_comments`
  - `big_clipboard_field_truncated_at_1mb`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
  - A lista segue a prancha: busca no topo (com `/`), nome em negrito e a primeira linha do texto em mono embaixo.
  - Enter cola. Com campos `{perguntar}`, a janela pede cada um em sequência antes de colar.
  - A configuração padrão traz 2 frases de exemplo ("Data de hoje" e "Assinatura").
- [x] **Step 4: Gates verdes**
- [ ] **Step 5: Commit** — `git commit -m "feat(clipboard): frases prontas com campos e janela de busca"`

### Task 5: Prévia antes de substituir (frente B, prancha `IdPrevia`)

Com a opção ligada, o Texto com IA mostra antes/depois num cartão junto ao cursor, em vez de colar direto.

**Files:**
- Modify: `crates/toolbox-core/src/` (config: `text_ai.preview: bool`, padrão `false`)
- Modify: `crates/toolbox-linux/src/clip_window.rs` ou um módulo irmão (um cartão layer-shell com teclado `on_demand`, no padrão do `clip_window`)
- Modify: `apps/toolboxd/src/worker.rs` ou `text_tools.rs` (o fluxo do `TextAi`)
- Modify: `apps/toolbox-settings/src/general_page.rs` (o interruptor "Mostrar prévia antes de substituir")
- Test: os mesmos

**Interfaces:**
- Produces: as ações do cartão — `Colar` (Enter), `Copiar` (Ctrl+C), `Refazer` (R), `Mais curto` (M) e `Cancelar` (Esc).
  - Refazer e Mais curto chamam a IA de novo, com o mesmo texto de origem.

- [x] **Step 1: Testes**
  - `preview_off_keeps_current_flow`
  - `preview_paste_uses_result`
  - `preview_cancel_pastes_nothing_and_keeps_clipboard`
  - `shorter_reuses_original_input`
  - `ai_error_shows_in_card`
  - A parte layer-shell só tem testes de lógica, mais um autoteste ou comando manual documentado.
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
  - O cartão tem 560 px de largura e duas colunas: antes, riscado e apagado; depois, com borda de destaque.
  - Os botões ficam embaixo, e o cartão aparece perto do cursor.
  - Fechar destrói a surface e devolve o foco, como faz o `clip_window`.
- [x] **Step 4: Gates verdes**
- [ ] **Step 5: Commit** — `git commit -m "feat(ia): prévia antes de substituir no Texto com IA"`

### Task 6: Menu do KDE e KRunner (frente C, prancha `IdKRunner`)

Três entradas no menu de apps ("ToolBox", "ToolBox — Estúdio", "ToolBox — Configurações") e um plugin D-Bus do KRunner que acha ações do menu e ferramentas do Estúdio pelo nome.

**Files:**
- Create: `packaging/` (os `.desktop` e o `.desktop` do plugin do KRunner; ou outra pasta que siga o padrão do repo)
- Modify: `scripts/install-user.sh` e `scripts/uninstall-user.sh`
- Modify: `apps/toolboxd/src/` (um serviço D-Bus `org.kde.krunner1` via zbus, que já é dependência; e uma ação "aplicar ferramenta do Estúdio no clipboard")
- Modify: `apps/toolboxd/src/doctor.rs` (conferir se as entradas estão instaladas)
- Test: os mesmos, mais um script de teste do instalador sob `HOME` temporário

**Interfaces:**
- Produces:
  - o serviço D-Bus `org.toolbox.krunner` no objeto `/runner`, com `Match`, `Actions` e `Run`;
  - `toolboxd ctl estudio-aplicar <tool_id>`: roda a ferramenta no clipboard e põe o resultado no clipboard.

- [x] **Step 1: Testes**
  - `match_finds_menu_items_and_studio_tools_without_accents`
  - `match_limits_results_to_10`
  - `run_dispatches_action`
  - `installer_is_idempotent_and_uninstall_cleans`, com `HOME` temporário e o instalador rodado duas vezes
  - `doctor_reports_desktop_entries`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
  - Ações rápidas no `.desktop` do ToolBox: "Pausar" e "Abrir clipboard".
  - O KRunner mostra no subtítulo "ToolBox · Estúdio · aplica no clipboard" ou "ToolBox · ação".
  - Nenhum texto do clipboard vai para o log.
- [x] **Step 4: Gates verdes**
- [ ] **Step 5: Commit** — `git commit -m "feat(kde): entradas no menu de apps e plugin do KRunner"`

### Task 7: Assistente da primeira execução (frente C, prancha `IdAssistente`)

Uma página "Primeiros passos" no `toolbox-settings`, que roda o diagnóstico e mostra cada item como cartão, com a ação para resolver.

**Files:**
- Modify: `apps/toolboxd/src/doctor.rs` e `main.rs` (`toolboxd doctor --json`: lista de `{id, título, estado: ok|atenção|falta, detalhe, comando?}`; sem segredos)
- Create: `apps/toolbox-settings/src/welcome_page.rs`
- Modify: `apps/toolbox-settings/src/lib.rs` e `main.rs` (abrir nesta página na primeira execução, enquanto `~/.local/state/toolbox/welcome_done` não existir; também acessível pelo menu lateral)
- Test: os mesmos

**Interfaces:**
- Consumes: `toolboxd doctor --json`, chamado como processo, sem shell.
- Produces: `welcome_page::WelcomePage`, com `fn ui(&mut self, ui)` no padrão das outras páginas.

- [x] **Step 1: Testes**
  - `doctor_json_shape_and_no_secrets` (nenhum campo traz token nem conteúdo de arquivo de credencial)
  - `welcome_shows_cards_by_state`
  - `copy_command_copies_exact_text`
  - `retest_reruns_doctor`
  - `welcome_done_marker_written_on_continue`
  - `doctor_missing_binary_shows_friendly_error`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
  - A página segue a prancha: "Bem-vindo ao ToolBox", o passo atual, os cartões com bolinha de estado e um selo, e os botões "Copiar comando", "Entrar com ChatGPT" (o fluxo que já existe), "Testar de novo" e "Continuar".
  - O diagnóstico roda numa thread, para não travar a interface.
- [x] **Step 4: Gates verdes 3× no laço**
- [ ] **Step 5: Commit** — `git commit -m "feat(settings): assistente de primeiros passos com o diagnóstico em cartões"`
