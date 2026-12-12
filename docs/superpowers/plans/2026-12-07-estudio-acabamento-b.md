# Estúdio: acabamento B ("Uma janela só") e as configurações refinadas — plano de implementação

> **Para agentes:** cada agente trabalha na sua própria worktree, só nas tarefas deste plano que são dele, na ordem. Cada tarefa vira um commit, e só o orquestrador commita. Os passos usam `- [ ]`.

**Objetivo:** aplicar o acabamento escolhido pelo usuário em 2026-12-07.
- Na janela do Estúdio, a proposta **"Acabamento B · Uma janela só, com divisórias"**.
- Na página Estúdio das configurações, **"Configurações 1 · Lista de ferramentas refinada"** e **"Configurações 2 · Receitas e conjuntos com o mesmo cartão"**.

O desenho está no canvas (protótipo interno), seção "Acabamento do Estúdio". Os valores estão copiados abaixo, porque o canvas pode não abrir para o agente.

**Arquitetura:**

| Frente | Agente | Tarefa | Área |
|---|---|---|---|
| A | Antigravity | 1 | `studio/mod.rs`, `overlay.rs` e `view.rs` |
| B | Claude 2 | 2 | `widgets.rs` e `window_style.rs` (widgets de base) |
| C | Codex | 3, depois 4 | `studio_page.rs` |

O Claude revisa as frentes A e C quando elas terminam. Esse é o comparativo de qualidade.

**Tech Stack:** Rust, egui/eframe 0.38.

**Spec:** as pranchas `AcabB`, `CfgLista` e `CfgColecoes`, mais a crítica dos agentes resumida em cada tarefa.

## Global Constraints

- Regras do `AGENTS.md`:
  - sem polling e sem repintura ociosa (animação só enquanto dura);
  - sem `unwrap()`/`expect()` fora de testes;
  - nenhuma dependência nova;
  - logs sem texto do usuário.
- Nunca use `ui.dnd_drag_source`. Num widget só, use `Sense::click_and_drag()`; nos outros casos, `crate::widgets::drag_source`.
- Todos os testes atuais do Estúdio e da página continuam passando. Mude só os rótulos que o plano manda mudar.
- Gates na worktree:
  - `systemd-run --user --scope -p MemoryMax=3G bash -c 'export CARGO_BUILD_JOBS=2; set -o pipefail; cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace 2>&1 | tee /tmp/gates.log && ! grep -q FAILED /tmp/gates.log'`
  - É `&&` antes do `! grep`, não `;`.
- **Cores e medidas comuns:**

  | Item | Valor |
  |---|---|
  | Fundo da janela | `#14151A` |
  | Painéis | `#16171C` |
  | Superfície 2 | branco 4–6% |
  | Linhas finas | branco 7–10% |
  | Texto apagado | `#8A919D` |
  | Destaque | o do tema (a referência usa `#F0565C`) |
  | Removido no diff | fundo `rgba(240,86,92,0.25)` e riscado |
  | Adicionado no diff | fundo `rgba(74,222,128,0.22)` |

  As cores das categorias continuam as mesmas:

  | Categoria | Cor |
  |---|---|
  | Favoritas | `#FCD34D` |
  | Texto | `#93C5FD` |
  | Dev | `#C4B5FD` |
  | Dados | `#5EEAD4` |
  | Receitas | `#FDBA74` |
  | Conjunto | a cor dele |
- **Estados que todo controle clicável precisa ter:**
  - passar o mouse: fundo branco 6%;
  - foco: anel de 2 px na cor de destaque;
  - desligado: opacidade 40%;
  - cursor de mão.
- Nunca imprima arquivos de configuração ou credencial inteiros (`*.json` de `~/.config`, de `~/.local/state`, arquivos de ambiente, `auth*`, `*credentials*`). Use `jq 'paths'`, `stat` ou `grep -c`. Se um segredo aparecer, pare e avise.

## Review Focus

- Tela de 1366×768: a janela única cabe inteira, com as 4 colunas legíveis e sem cortar o botão Copiar. Teste na Task 1.
- Fluxo vazio: mostra "Adicionar primeiro passo", sem painel de opções vazio. Teste na Task 1.
- O interruptor com dica longa quebra a linha dentro do cartão e não passa por baixo do botão. Teste na Task 2.
- Subir e Descer movem o item na direção certa. Teste na Task 3.
- Conjunto e receita vazios mostram o quadro "Crie…" com o botão. Teste na Task 4.

---

### Task 1: Janela do Estúdio em "uma janela só" (frente A — Antigravity)

O véu continua, mas o conteúdo passa a morar numa janela única arredondada. Dentro dela, linhas finas separam barra de cima, Entrada, Fluxo, Resultado, Seletor e barra de baixo.

**Files:**
- Modify: `apps/toolbox-settings/src/studio/mod.rs` (`frame`, `top_bar`, a coluna do fluxo, a barra de baixo, a busca)
- Modify: `apps/toolbox-settings/src/studio/overlay.rs` (o painel da janela, as divisórias, os botões fantasma/secundário/primário, a tecla, o cartão de foco do seletor)
- Modify: `apps/toolbox-settings/src/studio/view.rs` (cores do diff)
- Modify: `apps/toolbox-settings/src/studio/ring.rs` (`Layout` com os retângulos novos)
- Test: os mesmos arquivos

**Interfaces:**
- Produces, em `overlay.rs`:
  - `pub(crate) fn ghost_button(ui, label, icon: Option<&str>, key: Option<&str>, pressed: bool) -> Response`
  - `pub(crate) fn secondary_button(ui, label, key: Option<&str>) -> Response`
  - `pub(crate) fn primary_button(ui, label, key: Option<&str>, full_width: bool) -> Response`
  - `pub(crate) fn window_panel(...)`
- Produces: `Layout` ganha `window`, `top`, `bottom`, `input`, `flow`, `result` e `picker` (todos `Rect`).

Valores na base 1440×900, escalados por `Layout.scale` (prancha `AcabB`):

- **Janela.** Retângulo `x 40, y 120, 1360 × 660`, raio 18, fundo `#14151A`, borda 1 px branco 10%, sombra grande (offset 0,40; desfoque 120; preto 70%).
  - A barra de cima ocupa `y 120–172` e a de baixo `y 720–780`. Uma linha fina horizontal fecha cada uma.
  - Linhas verticais em `x 352`, `x 688` e `x 1000`, de `y 172` a `y 720`.
  - Colunas: Entrada `x 48–348`, Fluxo `x 356–684`, Resultado `x 692–996` e Seletor `x 1004–1396`.
- **Barra de cima, 48 px.** Da esquerda para a direita:
  - ícone de brilho na cor de destaque;
  - "Estúdio" em 18 px negrito;
  - em 12 px apagado, "N caracteres · parece JSON" (vem da sugestão; sem sugestão, só a contagem);
  - um espaço;
  - o campo de busca com 220 × 32, raio 8, fundo branco 5%, borda branco 10%, lupa, "Buscar ferramenta" e a tecla `Ctrl K` à direita (o clique abre a busca);
  - o botão fechar `×` com 32 × 32, que equivale ao Esc.
- **Cabeçalho das colunas.** Cada coluna tem um cabeçalho de 36 px: título em 14 px negrito à esquerda, info em 12 px apagado à direita e uma linha fina embaixo.
  - **Entrada:** info "N car. · N linhas". Quando vazia, mostra "Cole ou digite um texto" apagado.
  - **Resultado:** a info diz a vista. "Diferenças · N trechos" com o diff ligado. "N car." no normal.
- **Fluxo.**
  - Cada passo é um bloco de raio 8 com fundo branco 3%.
    - O número fica num círculo de 20 px.
    - O nome em 14 px, o resumo das opções em 12 px apagado à direita.
  - O passo selecionado tem:
    - fundo branco 6%;
    - borda na cor de destaque a 53%;
    - uma barra de 3 px na cor de destaque à esquerda;
    - o círculo preenchido de destaque;
    - uma lixeira de 24 × 24 (só nele, com o tooltip "Remover passo · Del");
    - as opções dentro do bloco, abaixo de uma linha fina.
  - O último item é um espaço tracejado de 40 px e raio 8: "+ Passo NN · **<ferramenta em foco no seletor>**", com a tecla Enter. O clique encaixa.
  - Com o fluxo vazio, aparece um bloco de 72 px com o ícone + e o botão "Adicionar primeiro passo", que abre a busca. O painel "Sem opções" não aparece.
  - No rodapé fixo da coluna ficam os botões fantasma `Recomeçar` (Ctrl R) e `Salvar receita` (S).
- **Seletor.**
  - Cabeçalho "Ferramentas" com "i de n" à direita.
  - Coluna de categorias de 112 px, com o ícone de 14 px de cada uma, linhas de 32 px e raio 8.
    - A ativa tem fundo na cor da categoria a 14%, texto branco seminegrito e uma barra de 3 × 20 px na cor dela, encostada no lado direito.
  - Na roda, as linhas têm 34 px e opacidade decrescente. As extremidades têm uma máscara de degradê de 48 px.
  - O cartão em foco:
    - fundo `#1C1E24`, borda na cor da categoria a 53%, raio 10 e sombra;
    - ícone num círculo de 30 px na cor da categoria a 15%;
    - nome em 15 px seminegrito e descrição em 12 px;
    - caixa de prévia com os rótulos "ANTES" e "DEPOIS" (10 px, espaçados) e uma linha fina entre eles;
    - quando antes e depois são iguais: "Sem alteração";
    - erro: ícone ⚠ e o texto na cor de perigo;
    - entrada vazia: "Cole um texto na Entrada para ver a prévia";
    - durante o giro, a caixa fica reservada, sem piscar;
    - por último, o botão primário de largura total "Encaixar como passo N" com a tecla Enter.
  - No rodapé do seletor, as dicas com teclas: `roda` ferramenta · `← →` categoria · `Enter` encaixar.
- **Barra de baixo, 52 px.**
  - À esquerda: o botão fantasma `Desfazer` (Ctrl Z) e `Diferenças` (D) como alternância. Ligado, ele tem fundo de destaque a 16% e borda de destaque a 40%.
  - À direita: uma confirmação "✓ copiado" em verde por 2 s depois de copiar (o redesenho para quando ela some), o botão secundário `Copiar e fechar` (Ctrl ⏎) e o botão primário `Copiar` (Ctrl C).
- **Busca (Ctrl K).**
  - Um cartão de 420 px a 20% do topo, com linhas de 34 px: ícone, nome e categoria apagada à direita.
  - ↑/↓ destacam, Enter aplica e Esc fecha.
  - Sem resultado: "Nada encontrado para “x”".

- [x] **Step 1: Testes**
  - `window_fits_1366x768_and_4k` (as colunas ficam dentro da janela, a janela dentro da tela e o botão Copiar dentro da barra)
  - `empty_flow_shows_add_first_step_and_opens_search`
  - `add_slot_names_focused_tool_and_applies_on_click`
  - `diff_toggle_shows_pressed_state` (via accesskit, o botão fica `toggled`)
  - `copied_feedback_expires_and_stops_repaint`
  - `search_arrow_keys_move_highlight_and_enter_applies`
  - `search_empty_says_nothing_found`
  - `preview_same_text_says_no_change`
  - `close_button_closes_like_esc`

  Os testes atuais de clique, roda, atalhos e diff continuam passando.
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
- [x] **Step 4: Gates verdes 3 vezes**, no laço com `&&`.
- [ ] **Step 5: Commit** — `git commit -m "feat(estudio): acabamento em janela única com divisórias"`

### Task 2: Widgets de base com estados e quebra de linha (frente B — Claude 2)

O interruptor, os segmentos e os botões das configurações ganham passar o mouse, foco, animação e quebra de linha. Isso vale para todas as páginas.

**Files:**
- Modify: `apps/toolbox-settings/src/widgets.rs` (`switch`, `segmented`/`segment_option`, `button`, `secondary_button`)
- Modify: `apps/toolbox-settings/src/window_style.rs` (cores de passar o mouse e de foco, se faltarem)
- Test: `apps/toolbox-settings/src/widgets.rs`

- [x] **Step 1: Testes**
  - `switch_hint_wraps_inside_width` (dica longa: a altura do widget cresce e o texto não passa da largura menos 60)
  - `switch_has_focus_ring_and_hover`
  - `switch_knob_animates_and_stops` (a repintura para depois de 120 ms)
  - `segmented_hover_and_focus`
  - `buttons_have_pointing_hand_cursor`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar.**
  - **Interruptor:**
    - o rótulo e a dica vão num `LayoutJob` que quebra em (largura − 60);
    - a dica tem 12 px;
    - a altura sai do texto montado;
    - passar o mouse pinta a superfície 2;
    - o foco ganha o anel de 2 px;
    - o botão desliza com `animate_bool` em 120 ms.
  - **Segmentos:** um trilho com fundo de superfície, preenchimento de 3 e o raio do tema. O ativo tem fundo branco 10%. Passar o mouse e o foco seguem os estados comuns.
  - **Botões:** passar o mouse e foco nos estados comuns, mais o cursor de mão.
- [x] **Step 4: Gates verdes**
- [ ] **Step 5: Commit** — `git commit -m "feat(settings): widgets com foco, hover, animação e quebra de linha"`

### Task 3: Página Estúdio — lista de ferramentas refinada (frente C — Codex)

Cada ferramenta vira uma linha de 52 px. O defeito de Subir/Descer invertidos é corrigido. As abas da página passam a ser sublinhadas.

**Files:**
- Modify: `apps/toolbox-settings/src/studio_page.rs` (abas, filtro de categoria, linha de ferramenta, Favoritas, `move_buttons`)
- Test: `apps/toolbox-settings/src/studio_page.rs`

Valores da prancha `CfgLista`:

- **Abas da página.** Sublinhadas, em 14 px e com 36 px de altura.
  - A ativa tem texto branco e um traço de 2 px na cor de destaque. As outras ficam apagadas.
  - Uma linha fina corre embaixo das abas.
- **Filtro de categoria.** Fichas dentro de um trilho com fundo branco 5%, preenchimento 3 e raio 9, cada uma com a bolinha de 7 px na cor da categoria.
  - A ativa tem fundo branco 10%.
- **Cabeçalho da categoria.** "DEV · N FERRAMENTAS" em 11 px, negrito, espaçado e na cor da categoria. À direita, o interruptor "Mostrar no seletor" que já existe.
- **Linha da ferramenta, 52 px**, na ordem:
  - a alça de 14 px (`#4B5160`);
  - o ícone num quadrado de 30 px com a cor da categoria a 13%;
  - nome em 14 px e descrição em 12 px apagada;
  - as setas ▲▼ de 16 px, sem moldura, que só aparecem ao passar o mouse ou com foco;
  - a estrela (amarela quando favorita, `#4B5160` quando não);
  - o interruptor.
- **Estados da linha.** Passar o mouse dá fundo branco 5% e raio 10. A ferramenta desligada fica com 50% de opacidade. Sem separadores entre as linhas: o vão é de 2 px.
- **Variantes.** Cada variante vira uma ficha de 24 px com estrela de 12 px e o rótulo. A favorita ganha borda e estrela na cor de destaque.
- **Favoritas vazias.** Um bloco centralizado de 72 px: estrela de 24 px apagada, "Nenhuma favorita" em 14 px e uma linha em 12 px explicando a estrela.

- [x] **Step 1: Testes**
  - `move_up_moves_up_and_down_moves_down` (o defeito: hoje estão invertidos)
  - `row_arrows_only_on_hover_or_focus`
  - `disabled_tool_row_is_dimmed`
  - `variant_chips_toggle_favorite`
  - `favorites_empty_state`
- [x] **Step 2: Rodar e ver falhar.** Confirme que o teste de Subir/Descer falha antes da correção.
- [x] **Step 3: Implementar**
- [x] **Step 4: Gates verdes**
- [ ] **Step 5: Commit** — `git commit -m "feat(settings): lista de ferramentas refinada e Subir/Descer na direção certa"`

### Task 4: Página Estúdio — receitas e conjuntos com o mesmo cartão (frente C — Codex)

Conjuntos e receitas passam a ter a mesma anatomia, recolhível, com ações em ícones e o vazio convidando a criar.

**Files:**
- Modify: `apps/toolbox-settings/src/studio_page.rs` (as colunas Receitas e Conjuntos, o cartão, o editor, a busca de "Adicionar")
- Test: `apps/toolbox-settings/src/studio_page.rs`

Valores da prancha `CfgColecoes`:

- **Colunas.** Duas colunas lado a lado. Abaixo de 760 px de largura, elas viram uma só.
  - Título em 15 px negrito à esquerda e o botão secundário "+ Nova receita" ou "+ Novo conjunto" à direita.
- **Cartão.** Fundo `#16171C`, borda branco 8%, raio 12. O cabeçalho tem 48 px:
  - quadrado de 28 px com o ícone e a cor (receita na cor de Receitas; conjunto na cor dele);
  - o nome em 15 px seminegrito;
  - embaixo, "N passos" ou "N itens · em N pílula(s)" em 12 px apagado;
  - à direita, o lápis de 28 px (renomear no lugar, Enter salva e Esc cancela), o `⋯` de 28 px com um menu (Apagar, em vermelho, só dentro do menu; Duplicar) e a seta para recolher.
- **Corpo, quando aberto.**
  - Itens em linhas de 32 px com fundo branco 4% e raio 7.
  - O número fica num círculo de 18 px. Uma receita dentro de um conjunto ganha a ficha "receita".
  - × e as setas aparecem só ao passar o mouse.
  - Por último vem "+ Adicionar ferramenta ou receita", tracejado, com 34 px e largura total. O clique abre uma lista vertical ancorada:
    - linhas de 30 px com o nome e a categoria apagada;
    - foco automático no campo;
    - ↑/↓, Enter e Esc;
    - "Nada encontrado para “x”".
  - A aparência do conjunto (ícones, cores e os dois interruptores) fica numa seção recolhível "Aparência", abaixo dos itens.
- **Vazio.** Um quadro tracejado de 150 px, centralizado: ícone, "Crie outro conjunto" ou "Crie sua primeira receita" em seminegrito, uma linha explicando e o botão primário.
- **Avisos.** Num banner com fundo de perigo a 12%, borda de perigo e raio do cartão, com o botão dentro.

- [x] **Step 1: Testes**
  - `recipe_and_set_cards_share_header`
  - `rename_in_place_enter_saves_esc_cancels`
  - `delete_only_inside_menu`
  - `add_picker_keyboard_and_nothing_found`
  - `collections_stack_below_760px`
  - `empty_collections_show_create_block`
- [x] **Step 2: Rodar e ver falhar**
- [x] **Step 3: Implementar**
- [x] **Step 4: Gates verdes 3 vezes**
- [ ] **Step 5: Commit** — `git commit -m "feat(settings): receitas e conjuntos com o mesmo cartão e estados vazios"`
