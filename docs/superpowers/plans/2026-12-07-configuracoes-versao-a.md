# Configurações versão A, página Menu D1 e papéis dos botões — plano de implementação

> **Para agentes:** cada agente trabalha na própria worktree, só nas tarefas dele. Uma tarefa vira um commit, e só o orquestrador commita. Os passos usam `- [ ]`.

**Objetivo:** aplicar o que o usuário escolheu em 2026-12-07.
- As configurações inteiras ficam na **versão A · Anotado**, com uma mudança dele: o item ativo da barra lateral é marcado por uma **linha embaixo**, não por uma bolinha ao lado.
- A página Menu fica no estilo **D1 · O mouse anotado**.
- Cada botão lateral pode abrir **o próprio menu radial**, fazer **uma ação** ou apertar **um atalho de teclado** (ex.: Alt+Tab).

**Referência visual:** canvas (protótipo interno), pranchas `CfgV1` (versão A) e `D1Anotado`. Os valores estão copiados aqui.

**Arquitetura:**
- **Task 1 (Claude):** os tipos novos no core e no daemon. A Task 3 depende da Task 1a; a Task 2 corre em paralelo.

| Tarefa | Agente | Depende de |
|---|---|---|
| 1 Papéis dos botões (core + daemon) | Claude | — |
| 2 Moldura da versão A + Geral, Temas, Estúdio, Frases, Primeiros passos | Claude 2 | — |
| 3 Página Menu D1 | Antigravity | Task 1a (os tipos) |

**Tech Stack:** Rust, egui/eframe 0.38, serde/toml, toml_edit.

**Spec:** as escolhas acima e as pranchas.

## Global Constraints

- **Identidade (versão A e D1):**

  | Item | Valor |
  |---|---|
  | Fonte | Sora |
  | Fundo | `#111318` |
  | Painel | `#171A21` |
  | Superfície | `#1F232C` |
  | Linhas | branco 9% |
  | Texto | `#E8EAF0` |
  | Texto secundário | `#8D94A3` |
  | Destaque | `#9AA2FF`, com o texto sobre ele em `#10121A` |

  Essas cores são o **tema de janela "Anotado"**, novo e padrão. Os outros temas de janela continuam funcionando: tudo vem da paleta (`window_style::current()`), sem cor fixa.
- **Sem cara de modelo pronto:**
  - nada de rótulo pequeno acima de título;
  - nada de cartões todos iguais como estrutura;
  - nada de números de passo decorativos;
  - nada de instrução do tipo "1. segure 2. aponte 3. solte";
  - textos dizem a ação ("Segurar abre o menu radial").
- **Medidas:** linhas de lista com no mínimo 56 px, controles de 36–38 px, texto funcional com no mínimo 11 px.
- **Regras do `AGENTS.md`:** sem `unwrap`/`expect` fora de testes, sem dependência nova, sem repintura ociosa, logs sem texto do usuário, `launch` sem shell. Nunca use `ui.dnd_drag_source`.
- **Arquivos compartilhados:**
  - função nova no `widgets.rs` vai **num arquivo novo do próprio agente** (`widgets_menu.rs`, `widgets_shell.rs`), nunca no fim do `widgets.rs`, para evitar conflito;
  - nomes de função únicos.
- **Gates exatos:** `systemd-run --user --scope -p MemoryMax=3G bash -c 'export CARGO_BUILD_JOBS=2; set -o pipefail; cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace 2>&1 | tee /tmp/gates-X.log && ! grep -q FAILED /tmp/gates-X.log'`, 3 vezes.
- **Segredos:** nunca imprima arquivos de configuração ou credencial inteiros.

## Review Focus

- `config.toml` antigo (`[buttons.back] type = "radial_menu"`, sem menu próprio no da frente) abre igual a hoje. Teste na Task 1.
- Botão da frente com atalho Alt+Tab: segurar manda a combinação uma vez, e o mouse nunca fica preso. Teste na Task 1.
- Apagar o menu da frente, que era usado por um papel: a config acusa o erro com o nome do campo e não derruba o daemon. Teste na Task 1.
- Barra lateral com a linha embaixo do item ativo, em tema claro e escuro. Teste na Task 2.
- Trocar o modo de um botão na página Menu e salvar grava o papel certo, mantendo os comentários. Teste na Task 3.

---

### Task 1: Papéis dos botões — menu próprio, uma ação ou um atalho (Claude)

O que o pressionamento longo de cada botão faz passa a ter três modos de verdade, e o botão da frente pode ter um menu radial só dele.

**Files:**
- Modify: `crates/toolbox-core/src/config.rs` (`ButtonRole`, `ButtonsFile`/`ButtonEntry`, validação, menus extras)
- Modify: `crates/toolbox-core/src/menu.rs`, se precisar de um id de menu
- Modify: `apps/toolboxd/src/` (`logic.rs`, `main.rs` e `worker.rs`: abrir o menu certo; executar a ação ou o atalho no gesto longo)
- Modify: `apps/toolboxd/src/default_config.toml` (exemplo comentado)
- Test: os mesmos arquivos

**Interfaces (1a — publicar primeiro, porque a Task 3 usa):**
- `ButtonRole::RadialMenu { menu: Option<String> }`:
  - `None` usa o menu principal (`[menu]`); `Some(nome)` usa `[menus.<nome>]`;
  - o formato antigo `type = "radial_menu"` sem `menu` continua válido;
  - **não** é preciso manter um construtor antigo. Ajuste todos os usos.
- `ButtonRole::Action { action: Action }`:
  - qualquer `Action` existente (incluindo `Keys { combo }` para atalhos como "Alt+Tab");
  - no TOML: `type = "action"` e `action = { type = "keys", combo = "Alt+Tab" }`.
- `Config.menus: BTreeMap<String, Menu>`, com `#[serde(default)]`. O menu principal continua em `menu`.
- **Validação:** o nome de menu usado por um papel precisa existir. Senão, o erro cita `buttons.forward.menu`.

- [x] **Step 1: Testes**
  - `old_buttons_config_still_parses_and_round_trips`
  - `forward_radial_menu_uses_named_menu`
  - `missing_named_menu_is_a_config_error_with_field`
  - `action_role_parses_keys_combo`
  - `long_press_with_action_role_runs_it_once`: no gesto longo a ação roda uma vez; soltar não repete; o clique curto continua sendo o original
  - `long_press_with_keys_role_never_holds_the_mouse`: o grab sempre solta
  - `repeat_records_button_action`: o Repetir lembra a ação feita pelo botão
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3a: Implementar os tipos e a validação no core, gates verdes, e avisar o orquestrador** com o ask-back "Task 1a pronta". O orquestrador commita para a Task 3 começar.
- [x] **Step 3b: Implementar o daemon**
- [x] **Step 4: Gates 3×**
- [ ] **Step 5: Commit** — `git commit -m "feat(botões): cada botão abre o próprio menu, faz uma ação ou aperta um atalho"`

### Task 2: Moldura da versão A e páginas das configurações (Claude 2)

A barra lateral, o cabeçalho de página, as linhas e o rodapé seguem a versão A em todas as páginas, menos no conteúdo da página Menu, que é a Task 3.

**Files:**
- Modify: `apps/toolbox-settings/src/lib.rs` (barra lateral, cabeçalho da página, rodapé de salvar)
- Modify: `apps/toolbox-settings/src/window_style.rs` (o tema de janela "Anotado", que vira o padrão)
- Create: `apps/toolbox-settings/src/widgets_shell.rs` (linha de configuração, título de seção, interruptor da versão A, se precisar)
- Modify: `general_page.rs`, `theme_page.rs`, `studio_page.rs`, `phrases_page.rs`, `welcome_page.rs` e `export.rs`
- Test: os mesmos arquivos

**Valores da prancha `CfgV1`:**
- **Barra lateral.** 230 px, borda direita de 1 px, "ToolBox" em 16 px negrito no topo, itens de texto com 40 px de altura.
  - **Item ativo:** texto principal, peso 600 e uma **linha de 2 px na cor de destaque embaixo do rótulo**, da largura do texto. Sem bolinha.
  - **Inativos:** texto secundário. O hover clareia o texto.
- **Cabeçalho de página.** Título em 26 px, peso 600; embaixo, uma frase em texto secundário que diz para que serve a página; depois, uma linha divisória.
- **Conteúdo.** Coluna de até 860 px, com 64 px de margem lateral.
  - **Linhas de configuração:** o título em 14 px e a ajuda em 12 px secundária à esquerda; o controle à direita; altura mínima de 56 px; hover branco 4%; raio 10.
  - **Seções:** título em 15 px, peso 600, sem caixa em volta.
- **Rodapé.** 64 px, com uma linha em cima. À esquerda, o estado ("Tudo salvo" / "N mudanças não salvas" / "Salvo."). À direita, "Descartar" (secundário) e "Salvar" (primário).
- **Páginas:**
  - **Temas:** prévia redonda e grade de temas em linhas de 52 px; "Ajustes do tema X" em linhas.
  - **Estúdio:** abas sublinhadas Texto | Dev | Dados e linhas com ícone, nome, estrela e interruptor (sem trocar o comportamento atual).
  - **Frases:** lista à esquerda; editor com fichas de campo e "Vai colar assim".
  - **Geral:** linhas e a seção "Cópia de segurança".
  - **Primeiros passos:** "Está tudo pronto para usar." e as verificações em linhas.

- [x] **Step 1: Testes**
  - `sidebar_active_has_underline_not_dot`
  - `page_header_title_and_sentence`
  - `setting_rows_min_height_and_control_right`
  - `footer_states_text`
  - `anotado_is_default_window_theme_and_others_still_work`
  - `light_theme_contrast_in_shell`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
- [x] **Step 4: Gates 3×**
- [ ] **Step 5: Commit** — `git commit -m "feat(settings): versão A das configurações com linha no item ativo"`

### Task 3: Página Menu no estilo D1 (Antigravity)

O mouse anotado no lugar do cabeçalho de abas. Cada botão diz o que faz e tem 3 modos, e a gaveta com tema mostra a etiqueta com pincel.

**Files:**
- Modify: `apps/toolbox-settings/src/menu_page.rs`, `menu_model.rs`
- Create: `apps/toolbox-settings/src/widgets_menu.rs`
- Test: os mesmos arquivos

**Interfaces:**
- Consumes: Task 1a (`ButtonRole::RadialMenu { menu }`, `ButtonRole::Action { action }`, `Config.menus`).

**Valores da prancha `D1Anotado`:**
- **Mouse.** Desenhado com o `Painter`, de lado e com cerca de 285×437 px, à esquerda. Os dois botões laterais são clicáveis, e o ativo fica preenchido com a cor de destaque.
  - Linhas finas (branco 18%) saem de cada botão até o rótulo: "Botão da frente" no alto e "Botão de trás" embaixo.
  - Sob cada rótulo, a frase do que ele faz: "Segurar abre o menu radial", "Segurar aperta Alt+Tab" ou "Segurar faz Captura".
- **Abaixo do mouse.** O trilho de modos "Menu radial | Uma ação | Atalho", de 320 px, para o botão escolhido.
- **Menu radial.** O anel de vagas no centro, com o caminho de navegação ("Menu principal › Gaveta") e "N de 8 vagas".
  - A gaveta com tema próprio mostra, embaixo do nome, uma **etiqueta** com o ícone de pincel e o nome do tema, sobre a cor do tema, com texto de 11 px.
- **Uma ação.** Um cartão central com o ícone grande da ação e "Segurar o botão faz só isso, sem abrir menu". A ação se escolhe na lista de ações.
- **Atalho.** Um campo grande com as teclas ("Alt+Tab"), fichas prontas (Alt+Tab, Meta+Tab, Meta, Ctrl+Alt+T, Meta+D, Print) e uma linha de ajuda.
- **Direita.** O inspetor do item, com o nome e, se for gaveta, os temas em bolinhas mais "Abrir gaveta" e "Tirar do menu". Embaixo, a lista de ações com busca (linhas de 36 px, ícone na cor da categoria).
- **Botão da frente com "Menu radial".** Ele ganha o próprio menu: na primeira vez, cria `[menus.frente]` vazio.

- [x] **Step 1: Testes**
  - `mouse_buttons_select_and_show_sentence`
  - `mode_switch_writes_role`
  - `keys_mode_presets_and_custom_combo`
  - `action_mode_picks_from_list`
  - `forward_gets_own_menu`
  - `drawer_theme_tag_shown`
  - `menu_page_light_theme_contrast`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
- [x] **Step 4: Gates 3×**
- [ ] **Step 5: Commit** — `git commit -m "feat(settings): página Menu com o mouse anotado e os modos de cada botão"`
