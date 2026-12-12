# Estúdio como sobreposição — plano de implementação

> **Para agentes:** siga as tarefas na ordem; cada uma é um commit (só o orquestrador commita). Passos com `- [ ]`.

**Objetivo:** o `toolbox-studio` abre em tela cheia transparente, com véu escuro, cartões retos no centro (Entrada · passos · Resultado) e anel de ferramentas em volta, girando com a roda do mouse.

**Arquitetura:** continua eframe 0.38. O viewport vira `fullscreen + transparent + sem decoração`; o egui pinta véu, anel e cartões. Lógica pura do anel em `studio/ring.rs`; desenho da sobreposição em `studio/overlay.rs`; `StudioApp::frame` passa a chamar a sobreposição no lugar dos `Panel`s.

**Tech Stack:** Rust, egui/eframe 0.38 (glow, wayland, accesskit), winit 0.30.

**Spec:** `docs/superpowers/specs/2026-12-05-estudio-sobreposicao-design.md` (leia antes; valores de geometria e cores vêm de lá).

## Global Constraints

- Regras do `AGENTS.md`: sem polling/repintura ociosa, sem `unwrap()`/`expect()` fora de testes, logs sem texto do usuário, nenhuma dependência nova sem linha de justificativa (o plano não precisa de nenhuma).
- Gates: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, rodados com `set -o pipefail` e conferindo que não há `FAILED`, sob `systemd-run --user --scope -p MemoryMax=3G`.
- Testes de clique seguem o padrão já existente em `apps/toolbox-settings/src/studio/mod.rs` (`pointer`, `press`, `frames`) e accesskit em `studio_page.rs` (`find_by_label`).
- Arrastar dentro de área clicável: use `Sense::click_and_drag()` num widget só ou `widgets::drag_source`; nunca `ui.dnd_drag_source` (rouba o clique, ver commit af316a5).
- Base de geometria 1440×900; escala `s = clamp(min(w/1440, h/900), 0.75, 1.5)`.
- Cores do anel: Favoritas `#FCD34D`, Texto `#93C5FD`, Dev `#C4B5FD`, Dados `#5EEAD4`, demais = destaque do tema.
- Nunca imprima arquivos de configuração ou credencial inteiros (`*.json` de `~/.config`, `~/.local/state`, `.env`, `auth*`, `*credentials*`); use `jq 'paths'`, `stat` ou `grep -c`. Se um segredo aparecer, pare e avise.

## Review Focus

- Tela pequena (1366×768) e grande (3840×2160): cartões e anel não se sobrepõem nem saem da tela — teste de geometria na Task 2.
- Lista do anel vazia (sem favoritas, categoria toda desligada): anel mostra só a dica, nada quebra — teste na Task 2.
- Clique no véu fecha, mas clique dentro de cartão, anel, pílulas ou popup de busca não fecha — teste na Task 3.
- Roda do mouse sobre um cartão com rolagem rola o cartão, não gira o anel — teste na Task 3.
- Parado, sem entrada, nenhum quadro pede repintura — teste na Task 5.

---

### Task 1 [ANÁLISE]: Janela em tela cheia transparente com véu

Prova que o KWin aceita a janela transparente em tela cheia por cima do painel, antes de redesenhar tudo.

**Files:**
- Modify: `apps/toolbox-settings/src/studio/mod.rs` (`run_studio`, `frame`, `remember_size`)
- Create: `apps/toolbox-settings/src/studio/overlay.rs`

**Interfaces:**
- Produces: `pub(crate) fn veil(ui: &mut egui::Ui, alpha: f32)` em `overlay.rs` (pinta preto com alfa sobre `ui.max_rect()`); `pub(crate) const VEIL_ALPHA: f32 = 0.68`.

- [x] **Step 1: Viewport** — em `run_studio`, `ViewportBuilder` com `.with_fullscreen(true).with_transparent(true).with_decorations(false)`, sem `with_inner_size`/`with_min_inner_size`/`centered`. `StudioApp` implementa `clear_color` devolvendo `[0.0; 4]`. `remember_size` só salva o estado ao fechar (para de copiar largura/altura).
- [x] **Step 2: Véu** — `frame` desenha `overlay::veil` num `egui::Area` de fundo (`Order::Background`) cobrindo a tela; os painéis atuais ficam por enquanto num retângulo centrado de 1120×660 (`egui::Area` + `Frame` com a paleta), só para validar.
- [x] **Step 3: Gates** — rodar os três gates. Esperado: verdes.
- [x] **Step 4: Conferência manual (usuário)** — `cargo build -p toolbox-settings --bin toolbox-studio && echo '{"a":1}' | target/debug/toolbox-studio --stdin`. Esperado: desktop visível e escurecido atrás, painel do KDE coberto, Esc fecha. Se o fundo vier preto ou o painel ficar por cima: **pare o plano** e relate (o caminho layer-shell vira outro plano).
- [ ] **Step 5: Commit** — `git commit -m "feat(estudio): abre em tela cheia transparente com véu escuro"`

### Task 2: Lógica do anel e da geometria

Funções puras que decidem o que o anel mostra, onde cada coisa fica e como a roda gira.

**Files:**
- Create: `apps/toolbox-settings/src/studio/ring.rs`
- Modify: `apps/toolbox-settings/src/studio/mod.rs` (`mod ring;`)
- Test: `apps/toolbox-settings/src/studio/ring.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Produces:
  - `pub const SLOTS: usize = 14;`
  - `pub fn ring_list(cfg: &StudioConfig, tab: &rail::Tab) -> Vec<ToolRef>` — `Tab::Favorites`: favoritas; `Tab::Category(c)`: favoritas habilitadas e depois `cfg.ordered(c)` sem repetir; `Tab::Set`: `rail::refs`.
  - `pub fn visible(len: usize, offset: usize) -> Vec<usize>` — índices na lista, até `SLOTS`, circular a partir de `offset % len`; vazio se `len == 0`.
  - `pub fn wheel(offset: usize, len: usize, steps: i32) -> usize` — se `len <= SLOTS` devolve 0; senão `(offset + steps) mod len` sem estourar.
  - `pub struct Layout { pub scale: f32, pub entrada: Rect, pub steps: Rect, pub resultado: Rect, pub top_pill: Pos2, pub bottom_pill: Pos2, pub ring_center: Pos2, pub ring_radii: Vec2 }` e `pub fn layout(screen: Rect) -> Layout` com os valores do spec (base 1440×900, escala clampada).
  - `pub fn slot_pos(layout: &Layout, i: usize) -> Pos2` — ângulo `-90° + i·360°/SLOTS`.
  - `pub fn category_color(c: Option<Category>, accent: Color32) -> Color32` (`None` = favorita).

- [x] **Step 1: Testes que falham** — `favorites_come_first_without_repeats`, `set_tab_uses_set_order`, `visible_wraps_around` (`visible(19, 17)` começa `[17, 18, 0, …]` com 14 itens), `visible_empty_list` (`visible(0, 3)` vazio), `wheel_noop_when_fits` (`wheel(0, 14, 3) == 0`), `wheel_wraps_both_ways` (`wheel(0, 19, -1) == 18`), `layout_fits_small_and_large_screens` (1366×768 e 3840×2160: os três cartões dentro da tela, sem interseção entre si, e cada `slot_pos` a ≥ 26·scale px de todos os cartões), `first_slot_is_on_top`.
- [x] **Step 2: Rodar e ver falhar** — `cargo test -p toolbox-settings ring::` → FAIL (não compila).
- [x] **Step 3: Implementar** as funções acima em `ring.rs`.
- [x] **Step 4: Rodar** — `cargo test -p toolbox-settings ring::` → PASS; gates verdes.
- [ ] **Step 5: Commit** — `git commit -m "feat(estudio): lógica do anel de ferramentas e geometria da sobreposição"`

### Task 3: Anel, pílula de cima e fechar pelo véu

Troca a coluna de quadradinhos pelo anel e o topo pela pílula com categorias e busca.

**Files:**
- Modify: `apps/toolbox-settings/src/studio/overlay.rs`, `apps/toolbox-settings/src/studio/mod.rs` (`rail`, `top_bar`, `frame`, testes)
- Test: `apps/toolbox-settings/src/studio/mod.rs`

**Interfaces:**
- Consumes: Task 2 (`ring_list`, `visible`, `wheel`, `layout`, `slot_pos`, `category_color`).
- Produces: campo `ring_offset: usize` em `StudioApp`; `#[cfg(test)] rail_rects` passa a guardar os retângulos dos círculos visíveis, na ordem de `visible`.

- [x] **Step 1: Ajustar/escrever testes** — os existentes `clicking_a_rail_square_selects_the_tool` e `dragging_a_rail_square_reorders` continuam passando sobre os círculos. Novos: `wheel_over_veil_rotates_ring` (aba com >14 itens, `MouseWheel` fora dos cartões muda `ring_offset` em 1), `wheel_over_card_does_not_rotate_ring`, `click_on_veil_closes` (clique em ponto fora de cartões/anel/pílulas gera `ViewportCommand::Close` — confira em `output.viewport_output`), `click_inside_card_does_not_close`, `category_button_switches_ring` (clicar "Dev" pelo accesskit muda `tab` para `Category(Dev)` e zera `ring_offset`).
- [x] **Step 2: Rodar e ver falhar** — `cargo test -p toolbox-settings studio::` → os novos falham.
- [x] **Step 3: Implementar** — anel: círculos de 52·s com ícone, cor de categoria, ativo com destaque e brilho, `Button` com `Sense::click_and_drag()` (mesma lógica de payload/soltar da coluna atual), dica com nome e descrição, elipse tracejada fraca, dica "Sem ferramentas nesta aba" com lista vazia. Pílula de cima: "Estúdio", botões Favoritas/Texto/Dev/Dados (+ conjunto aberto), contador "a/n" só com >14, campo que abre a busca Ctrl+K. Fechar: clique primário no véu que não caiu em nenhum widget/área → `ViewportCommand::Close` (depois de `save_state`). Roda: só gira se o ponteiro não está sobre nenhuma área rolável (`ctx.is_pointer_over_area()` falso).
- [x] **Step 4: Rodar** — testes PASS; gates verdes.
- [ ] **Step 5: Commit** — `git commit -m "feat(estudio): anel de ferramentas que gira com a roda e pílula de categorias"`

### Task 4: Cartões Entrada, passos e Resultado, e pílula de baixo

Substitui painel de opções, área central e barra de status pelos três cartões retos.

**Files:**
- Modify: `apps/toolbox-settings/src/studio/overlay.rs`, `apps/toolbox-settings/src/studio/mod.rs` (`center`, `options_panel`, `chips`, `frame`, testes), `apps/toolbox-settings/src/studio/view.rs` (se precisar ajustar `status`)
- Test: `apps/toolbox-settings/src/studio/mod.rs`

**Interfaces:**
- Consumes: Task 2 `Layout` (retângulos dos cartões); Task 3 `rail_rects`.
- Produces: `#[cfg(test)] step_rects: Vec<egui::Rect>` (um por cartão de passo).

- [x] **Step 1: Testes** — todos os testes atuais do Estúdio continuam passando (receita, conjunto, sugestão, texto grande, edição manual, etc.). Novos: `selected_step_shows_its_options_inline` (com 2 passos, clicar no cartão do passo 1 seleciona `selected_step == Some(0)` e as opções dele aparecem por accesskit dentro de `step_rects[0]`), `remove_step_from_card` (× do cartão remove o passo), `copy_and_close_copies_and_closes` (botão "Copiar e fechar" da pílula chama o copier e pede `Close`), `empty_slot_hint_shows_next_step_number` (com 1 passo, texto "…encaixar o passo 2" existe), `curve_links_active_tool_to_its_step` não precisa de teste (visual).
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar** — três `egui::Area`s fixas nos retângulos do `Layout`, com `Frame` da paleta (raio `radius_card`, Resultado com borda na cor de destaque). Entrada: texto, sugestão, "outro texto", aviso de texto grande. Passos: cartões numerados com ×, opções inline no selecionado (reuse `view::options`), espaço tracejado final, `ScrollArea` vertical. Resultado: texto ou vista ativa e, no rodapé, `view::status`. Pílula de baixo: Desfazer, Ver diferenças, Copiar e fechar, Copiar. Aviso (`notice`) numa pílula acima dela. Curva tracejada do círculo ativo até o cartão do passo correspondente (`Painter` + `Shape::dashed_line` sobre bezier amostrado). Remover os `Panel`s antigos e o retângulo provisório da Task 1.
- [x] **Step 4: Rodar** — testes PASS; gates verdes.
- [ ] **Step 5: Commit** — `git commit -m "feat(estudio): cartões retos de entrada, passos e resultado na sobreposição"`

### Task 5: Abertura animada, sem repintura ociosa, e fechamento

Animação curta de abertura que respeita movimento reduzido, e prova de que parado não repinta.

**Files:**
- Modify: `apps/toolbox-settings/src/studio/overlay.rs`, `apps/toolbox-settings/src/studio/mod.rs`
- Modify: `docs/research/00-decisoes.md` (uma linha: Estúdio em tela cheia transparente, não layer-shell, e por quê)
- Test: `apps/toolbox-settings/src/studio/mod.rs`

**Interfaces:**
- Consumes: `toolbox_core::theme::MotionSettings` do tema carregado em `palette`.
- Produces: `pub(crate) const OPEN_MS: u64 = 140;` e `pub(crate) fn open_progress(elapsed_ms: u64, reduced: bool) -> f32` (0→1, `1.0` direto se `reduced`).

- [x] **Step 1: Testes** — `open_progress_ramps_and_clamps` (0 → 0.0, 70 → ~0.5, 500 → 1.0), `reduced_motion_opens_instantly`, `idle_frame_requests_no_repaint` (depois de 300 ms simulados sem eventos, `output.viewport_output[ROOT].repaint_delay == Duration::MAX`), `studio_window_snapshot` atualizado para a nova estrutura.
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar** — véu com alfa `VEIL_ALPHA·p`, cartões com escala `0.96 + 0.04·p`, `request_repaint` só enquanto `p < 1`.
- [x] **Step 4: Rodar** — gates verdes 3× (laço com pipefail e checagem de `FAILED`).
- [x] **Step 5: Conferência manual (usuário)** — abrir pelo gesto real e por uma pílula de conjunto; ver abertura, roda girando o anel, clique no véu fechando.
- [ ] **Step 6: Commit** — `git commit -m "feat(estudio): abertura animada da sobreposição e fechamento pelo véu"`
