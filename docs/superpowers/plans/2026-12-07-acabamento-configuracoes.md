# Acabamento das configurações e das janelas — plano de implementação

> **Para agentes:** cada agente trabalha na própria worktree e só nas tarefas dele. Cada tarefa vira um commit, e só o orquestrador commita. Os passos usam `- [ ]`.

**Objetivo:** tirar a cara de "cru, inacabado" das telas que o usuário apontou em 2026-12-07, usando o acabamento que ele já aprovou como referência.
- Na página Estúdio das configurações: linhas de 52 px, cartões de raio 12, campos de 36 px, abas sublinhadas, trilho segmentado, estados de hover e foco.
- Na janela do Estúdio: "janela única".

**Arquitetura:** as varreduras dos agentes (internas, não publicadas) trazem os itens com arquivo:linha e a correção proposta, e cada tarefa abaixo aponta para os itens dela.

| Tarefa | Agente | Área |
|---|---|---|
| 1 | Antigravity | página Menu |
| 2 | Claude 2 | Temas |
| 3 | Codex | Geral, Backup, Frases, Primeiros passos, barra lateral e rodapé |
| 4 e 5 | a definir | janelas do daemon e sobras da janela do Estúdio, quando as outras duas varreduras chegarem |

**Tech Stack:** Rust, egui/eframe 0.38.

**Spec:** o desenho "Configurações 3 · Página Menu" (`CfgMenu`) e o da página Estúdio (`CfgLista` e `CfgColecoes`) no canvas (protótipo interno), mais as varreduras.

## Global Constraints

- **Cores:** sempre da paleta do tema (`window_style::current()`): `bg`, `panel`, `surface`, `surface_2`, `border`, `text`, `muted`, `accent`, `danger`, `danger_text`.
  - **Nenhuma cor fixa**, salvo as das categorias e a estrela amarela, e mesmo essas precisam ter contraste no tema claro.
  - Teste cada tela em um tema escuro e um claro.
- **Medidas:**

  | Elemento | Medida |
  |---|---|
  | Campos e botões | 36 px |
  | Linhas de lista | 52 px |
  | Cartões | raio 12, margem 16 |
  | Distância entre grupos | 12 px |
  | Título de seção | 13–15 px negrito |
  | Ajuda | 12 px em `muted` |

- **Estados:** todo controle clicável tem hover, anel de foco de 2 px em `accent`, cursor de mão e desligado a 40% de opacidade.
- **Widgets compartilhados:** use os de `widgets.rs`. Uma função nova compartilhada é **acrescentada no fim** do `widgets.rs`, sem mudar as que já existem. Mudança em widget existente só na Task 3.
- **Regras gerais:**
  - as do `AGENTS.md`;
  - sem `unwrap`/`expect` fora de testes, sem dependência nova, sem repintura ociosa;
  - nunca use `ui.dnd_drag_source`;
  - os testes atuais continuam passando, e só mudam os rótulos que o plano manda mudar.
- **Gates exatos:** `systemd-run --user --scope -p MemoryMax=3G bash -c 'export CARGO_BUILD_JOBS=2; set -o pipefail; cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace 2>&1 | tee /tmp/gates-X.log && ! grep -q FAILED /tmp/gates-X.log'`
- **Segredos:** nunca imprima arquivos de configuração ou credencial inteiros.

## Review Focus

- O inspetor do Menu, com nome longo e descrição longa, não estoura a largura e não sobrepõe campos. Teste na Task 1.
- Tema claro (Bege): nenhuma tela some contraste. Testes nas Tasks 1, 2 e 3.
- Janela estreita (900 px): as colunas viram uma e nada fica cortado. Testes nas Tasks 1 e 3.
- O rodapé de salvar não muda de altura quando aparece erro. Teste na Task 3.
- O modo Avançado dos Temas continua acessível e grava igual. Teste na Task 2.

---

### Task 1: Página Menu acabada (Antigravity)

Aplicar o desenho `CfgMenu` e os 18 itens da varredura do Codex (varredura interna dos agentes, não publicada).

**Files:**
- Modify: `apps/toolbox-settings/src/menu_page.rs`
- Modify: `apps/toolbox-settings/src/widgets.rs` (só acréscimos no fim)
- Test: `apps/toolbox-settings/src/menu_page.rs`

Valores do desenho `CfgMenu`:

- **Cabeçalho.**
  - À esquerda: "Menu" em 22 px negrito, com a explicação em `muted` embaixo.
  - À direita, na mesma linha: "Descrições" com o interruptor e o trilho "Radial | Lista".
- **Abas dos botões do mouse.** Sublinhadas, em 36 px: "Botão da frente · <o que faz>" e "Botão de trás · <o que faz>".
  - À direita da mesma faixa fica "Tema deste botão:", com um seletor de 28–36 px: bolinha da cor, nome e seta para baixo.
- **Caminho.**
  - "Menu principal › Gaveta", com o nível atual em negrito e os anteriores clicáveis.
  - À direita: a confirmação verde do que acabou de entrar e uma pílula com 8 bolinhas mais "N de 8 vagas".
- **Três painéis.** Todos com cartão de raio 12, fundo `panel` e borda `border`.
  - **Catálogo**, com 240 px:
    - cabeçalho "Catálogo";
    - busca de 34 px;
    - grupos em maiúsculas de 11 px;
    - linhas de 36 px com ícone em quadrado de 26 px; o "+" aparece no hover.
  - **Prévia**, no centro: o radial maior e a dica "clique para editar · arraste para trocar".
  - **Inspetor**, com cerca de 390 px:
    - cabeçalho com ícone em quadrado de 44 px, o nome em 16 px, "Vaga N · <gaveta>" em 12 px e o menu ⋯;
    - os campos Nome (36 px) e Descrição (56–64 px);
    - Ícone numa linha: miniatura de 36 px, nome amigável e o botão "Trocar…" de 36 px à direita, com o id técnico só no tooltip;
    - para a ação Frases, um cartão "SUAS FRASES · N" com as primeiras frases e o botão primário "Editar frases…";
    - "Ajustes da ação" como cabeçalho recolhível de 36 px, com seta;
    - "Tema desta pílula" como linha de 36 px com o valor efetivo e a seta, abrindo o seletor ancorado;
    - "Tirar do menu" separado por um divisor, em `danger_text`.
- **Rodapé.** Uma faixa estável de 40 px:
  - à esquerda, "N mudanças não salvas" com a bolinha amarela;
  - à direita, Desfazer (fantasma, Ctrl Z), Descartar (secundário) e Salvar (primário, Ctrl S).
- **Os demais itens da varredura do Codex:**
  - lista com linhas de 52 px;
  - seletor de ícones com busca e grade rolável de até 240 px;
  - vazio do inspetor em cartão;
  - diálogo de remoção com raio 12.

- [x] **Step 1: Testes**
  - `inspector_fields_have_36px_and_fit_width` (nome e descrição longos não estouram)
  - `icon_row_shows_friendly_name_and_tooltip_id`
  - `button_tabs_are_underlined_and_theme_picker_on_right`
  - `breadcrumb_ancestors_clickable_and_slots_pill`
  - `catalog_rows_and_plus_on_hover`
  - `phrases_inspector_card_lists_phrases_and_opens_page`
  - `menu_page_light_theme_has_contrast`
  - `narrow_900px_stacks_without_clipping`
  - `footer_height_stable_with_error`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
- [x] **Step 4: Gates 3×**
- [ ] **Step 5: Commit** — `git commit -m "feat(settings): página Menu com o acabamento das configurações"`

### Task 2: Página Temas acabada (Claude 2)

Aplicar os itens 1–3 e 12–16 da segunda varredura do Claude (varredura interna dos agentes, não publicada).

**Files:**
- Modify: `apps/toolbox-settings/src/theme_page.rs`
- Modify: `apps/toolbox-settings/src/widgets.rs` (só acréscimos no fim)
- Test: `apps/toolbox-settings/src/theme_page.rs`

- **Ajustes visíveis.** Os ajustes simples (cor, fundo, forma, fonte) aparecem sempre, sem depender de "Novo tema". As abas sublinhadas "Simples | Avançado" ficam no topo da coluna.
- **Quatro cartões.** Fundo, Movimento, Animação e Aparência, com raio 12, `surface`, margem 16 e título de 13 px.
- **"Usar o padrão".** Vira a ação textual "↺ padrão" à direita do título do grupo, só quando há algo ajustado. "Personalizar por momento" vira uma linha recolhível.
- **Seletores.** Forma e Fonte usam o mesmo trilho segmentado dos outros.
- **Cartões de versão e de pacote.** Grade de tamanho fixo, nome cortado com dica, hover e foco.
- **Prévia.** Fica num cartão. As cenas viram um trilho segmentado, e "Testar na tela" tem largura total e 36 px.
- **Modais.** Os de apagar e trocar usam `crate::confirm`.
- **Avançado.** Linhas de 52 px: o rótulo à esquerda e o campo de 36 px (cerca de 220 px de largura) à direita, com cada tabela num cartão.

- [x] **Step 1: Testes**
  - `simple_controls_visible_without_new_theme`
  - `groups_are_cards_with_titles`
  - `reset_action_only_when_overridden`
  - `shape_and_font_use_segmented_rail`
  - `version_cards_fixed_size_with_hover_focus`
  - `advanced_rows_label_left_field_right`
  - `theme_page_light_theme_has_contrast`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
- [x] **Step 4: Gates 3×**
- [ ] **Step 5: Commit** — `git commit -m "feat(settings): página Temas com grupos em cartões e ajustes sempre visíveis"`

### Task 3: Geral, Backup, Frases, Primeiros passos, barra lateral e rodapé (Codex)

Aplicar os itens 4–11 e 17–20 da segunda varredura do Claude (varredura interna dos agentes, não publicada).

**Files:**
- Modify: `apps/toolbox-settings/src/general_page.rs`
- Modify: `apps/toolbox-settings/src/export.rs`
- Modify: `apps/toolbox-settings/src/phrases_page.rs`
- Modify: `apps/toolbox-settings/src/welcome_page.rs`
- Modify: `apps/toolbox-settings/src/lib.rs` (barra lateral e rodapé)
- Modify: `apps/toolbox-settings/src/widgets.rs` (`card_button` ganha hover e foco; `section` com fundo `surface` e raio 12)
- Test: os mesmos arquivos

- **Geral.** Uma coluna central de no máximo 720 px, ou colunas de largura igual. Cartões de raio 12 em `surface`, com linhas de 52 px e divisória. A demonstração tem o rótulo à esquerda e o controle à direita.
- **Backup.** Numa seção própria, com o campo "Arquivo" de 36 px, dois botões e a confirmação num quadro de aviso só quando houver uma lista.
- **Primeiros passos.**
  - As cores vêm da paleta. O selo é uma pílula com fundo a 13%.
  - Os cartões ficam numa largura máxima de 720 px, em linhas de 52 px.
  - O comando fica numa caixa `bg` de raio 8, com Copiar na mesma linha.
  - No topo, o progresso "N de M" com uma barra.
- **Frases.**
  - Fichas de 26 px em pílula, com mono de 12 px.
  - "+ Nova frase" com largura total e 36 px.
  - Um único estado vazio, centralizado.
  - Margem interna de 10×8 nos campos.
  - A prévia vazia diz "A prévia aparece aqui".
- **Barra lateral.** Linhas de 36 px com ícone. O item ativo tem um traço de 3 px em `accent`, hover e foco.
- **Rodapé de salvar.** Altura fixa de 60 px, só a divisória em cima e o estado na mesma linha (cortado e em `danger_text` se for erro), com botões de 36 px.

- [x] **Step 1: Testes**
  - `general_cards_equal_width_and_one_column_below_900px`
  - `backup_confirmation_only_with_list`
  - `welcome_colors_follow_theme`
  - `welcome_command_box_with_copy`
  - `phrases_chips_and_single_empty_state`
  - `sidebar_active_marker_and_focus`
  - `save_footer_fixed_height_with_error`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
- [x] **Step 4: Gates 3×**
- [ ] **Step 5: Commit** — `git commit -m "feat(settings): Geral, Backup, Frases, Primeiros passos e rodapé com o mesmo acabamento"`
