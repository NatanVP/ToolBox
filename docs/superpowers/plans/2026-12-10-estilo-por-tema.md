# Leva de estilização: tudo segue o tema — plano

Base: `docs/research/2026-12-09-levantamento-estilo.md`, conferido no código em 2026-12-10. A janela de configurações fica de fora: ela é sempre Adesivo. Feito pelo orquestrador, a pedido do usuário, na worktree `ToolBox-estilo` (branch `estilo/temas`).

### Task 1: Tokens de janela completos
`WindowTokens` ganha largura de borda, sombra dura, opacidade e as cores de "certo" e "errado". Os campos são opcionais, com padrão, e cada tema que tem identidade própria preenche os dele.

**Files:**
- Modify: `crates/toolbox-core/src/theme.rs`
- Modify: `crates/toolbox-radial/themes/*.toml`
- Test: `crates/toolbox-core/src/theme.rs`

- [x] **Step 1: Campos novos com padrão**
  `border_width` (1), `opacity` (0,97), `shadow` (`HardShadow`, invisível), `ok` e `danger` (verde e vermelho legíveis). Temas antigos e de usuário continuam abrindo.
- [x] **Step 2: Valores por tema**
  Sombra dura e borda grossa onde é a identidade (Memphis, Blocos, Bauhaus, Pixel, Jellykit), opacos onde o tema é chapado, e cores de diff que funcionam nos temas claros.
- [ ] **Step 3: Commit**
  `git commit -m "feat(temas): janela com borda, sombra, opacidade e cores de diff por tema"`

### Task 2: Alt+Tab com miniaturas segue o tema
Véu, cartões, bordas, título e dica do seletor de miniaturas passam a vir do tema do nível. Nada mais azul-noite fixo.

**Files:**
- Modify: `crates/toolbox-radial/src/skin.rs`
- Test: `crates/toolbox-radial/src/skin.rs`

- [x] **Step 1: Cores e forma do tema**
  - **Véu:** cor do fundo da janela do tema.
  - **Cartão:** cores e borda do `item`; em foco, as do `item_focus`, com halo.
  - **Sombra:** a sombra dura do `item`.
  - **Raio:** o do `item`.
  - **Textos:** título na cor do rótulo; dica e indicador de página na cor `dim`.
- [ ] **Step 2: Commit**
  `git commit -m "feat(miniaturas): seletor de janelas com o visual do tema"`

### Task 3: Pílulas sempre com o tema
O visual "Anotado" fixo deixa de mandar nas pílulas: o `window_theme` legado era "anotado" por padrão e escondia o tema de quase todo mundo.

**Files:**
- Modify: `crates/toolbox-linux/src/overlay.rs`
- Modify: `apps/toolboxd/src/main.rs`
- Modify: `crates/toolbox-radial/src/skin.rs`

- [x] **Step 1: Tirar o desvio das pílulas**
  As pílulas seguem o tema do nível, o `pill_theme` do item ou o tema geral.
- [ ] **Step 2: Commit**
  `git commit -m "fix(pílulas): seguem o tema; o visual Anotado fixo sai"`

### Task 4: Janelas do daemon com os tokens novos
Histórico, Frases, Pedir à IA, prévia e Editar por voz, Perguntar sobre a tela, imagem fixada e menu dela passam a usar borda, sombra, opacidade e cores de diff do tema.

**Files:**
- Modify: `crates/toolbox-linux/src/clip_window.rs`
- Modify: `crates/toolbox-linux/src/clip_widgets.rs`
- Modify: `crates/toolbox-linux/src/screen_ask.rs`
- Modify: `crates/toolbox-linux/src/pin.rs`

- [x] **Step 1: Painéis e cartões**
  Opacidade, largura de borda e sombra dura vindas de `window`.
- [x] **Step 2: Diff e imagem fixada**
  O diff usa `ok` e `danger`. A imagem fixada usa a borda e a sombra do tema.
- [ ] **Step 3: Commit**
  `git commit -m "feat(janelas): histórico, prévia, perguntar e imagem fixada com borda e sombra do tema"`

### Task 5: Estúdio com a cara do tema
O Estúdio deixa de usar a paleta da janela de configurações (fixa, Adesivo) e a paleta escura única. Ele passa a seguir o tema do menu, claro ou escuro, com cores de categoria tiradas da paleta do tema.

**Files:**
- Modify: `apps/toolbox-settings/src/studio/overlay.rs`
- Modify: `apps/toolbox-settings/src/studio/mod.rs`
- Modify: `apps/toolbox-settings/src/studio/ring.rs`
- Modify: `apps/toolbox-settings/src/studio/view.rs`

- [x] **Step 1: Paleta do Estúdio a partir do tema**
  O fundo, os cartões, o texto, o realce e a borda vêm de `window`, e a fonte vem do tema. As cores das categorias vêm de `palette` e o diff de `ok`/`danger`.
- [ ] **Step 2: Commit**
  `git commit -m "feat(estúdio): visual de cada tema, claro ou escuro"`

### Task 6: Conferência visual
Uma galeria de capturas de cada superfície nos 10 temas, para o usuário conferir num artefato.

**Files:**
- Create: `crates/toolbox-radial/examples/surfaces_gallery.rs`

- [ ] **Step 1: Galeria**
  Gerar as capturas e publicar no artefato.
- [ ] **Step 2: Commit**
  `git commit -m "test(temas): galeria das superfícies em todos os temas"`
