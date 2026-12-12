# Temas com prévia ao vivo, Menu com abas Mouse e Controle, modo escuro — plano

Mockups aprovados: (protótipo interno) (artboards Temas, Menu, Escuro, Desenhos).
Desenhos de referência: `docs/research/desenhos/mouse.svg` e `docs/research/desenhos/controle.svg`.

Divisão: Tasks 1 e 2 na worktree `ToolBox-tme` (branch `tme/temas`); Tasks 3 e 4 na worktree `ToolBox-menu` (branch `tme/menu`). As duas mexem em `general_page.rs` e `lib.rs`; o orquestrador resolve o merge.

### Task 1: Modo escuro automático
A janela de configurações (e o Estúdio) ganha a paleta Adesivo escura e escolhe sozinha entre clara e escura pelo esquema de cores do sistema.

**Files:**
- Modify: `apps/toolbox-settings/src/window_style.rs`
- Modify: `crates/toolbox-linux/src/kde.rs`
- Modify: `apps/toolbox-settings/src/lib.rs`
- Test: `apps/toolbox-settings/src/window_style.rs`
- Test: `crates/toolbox-linux/src/kde.rs`

- [x] **Step 1: Paleta `ADESIVO_ESCURO`**
  Valores do mockup: bg/panel `#171a23`, surface `#222736`, surface_2 `#2f3547`, border e sombra `#07080c`, text `#f3ecdf`, muted `#aeb5c7`, accent `#f2a93b` (texto sobre ele `#1b2033`), accent_2 `#2bb3a3`, danger_text claro o bastante para 4,5:1, `dark: true`. Os testes de contraste que valem para a Adesivo clara passam a valer para as duas.
- [x] **Step 2: Detectar o esquema do sistema**
  Em `kde.rs`, função pura que lê `[Colors:Window] BackgroundNormal` do `kdeglobals` (luminância < 0,5 → escuro), com testes de exemplo claro, escuro, ausente e malformado. Ordem: kdeglobals → `ctx.system_theme()` do egui → clara. Sem polling: reavaliar ao abrir e quando a janela ganha foco.
- [x] **Step 3: `WindowPalette::active()` escolhe a paleta**
  Sem opção nova na config. O seletor antigo `window_theme` continua ignorado. O indicador "Janela: automática · claro/escuro" no canto das abas é opcional.
- [x] **Step 4: Conferência visual**
  KWin isolado, nas duas paletas (forçar por variável de ambiente só de teste, por exemplo `TOOLBOX_WINDOW_SCHEME=escuro`), capturas 1280 de todas as abas.
- [ ] **Step 5: Commit**
  `git commit -m "feat(configurações): modo escuro automático pelo esquema do sistema"`

### Task 2: Temas com prévia ao vivo e toda a animação
A página Temas mostra a prévia grande ao lado dos ajustes, animando em tempo real, e passa a ter tudo que era de animação na página Geral.

**Files:**
- Modify: `apps/toolbox-settings/src/theme_page.rs`
- Modify: `apps/toolbox-settings/src/preview.rs`
- Modify: `apps/toolbox-settings/src/general_page.rs`
- Modify: `apps/toolbox-settings/src/lib.rs`
- Test: `apps/toolbox-settings/src/theme_page.rs`

- [x] **Step 1: Prévia sem o círculo**
  A prévia fica num cartão com cabeçalho: o nome do tema em Rubik grande, a linha "Prévia ao vivo · 1.0× · forte" e o botão "Repetir". O palco é um retângulo arredondado com o fundo do tema. Some o disco cinza atrás da prévia e o título pequeno amarelo desenhado em cima dela.
- [x] **Step 2: Ajustes ao lado da prévia**
  Prévia à esquerda (~55%) e ajustes à direita, que rolam sozinhos. A prévia não sai da tela ao rolar. Com a janela estreita, a prévia vai para cima.
- [x] **Step 3: Animação em tempo real**
  Enquanto a página está visível, a prévia anima em loop (abre, segura, fecha), na velocidade, intensidade e pacote escolhidos. Mudar qualquer um desses reinicia a animação. Página fora da tela = nenhum repaint.
- [x] **Step 4: Trazer a animação da página Geral**
  Para Temas vão: velocidade, intensidade, loop com o menu aberto, respeitar reduzir movimento do KDE e fundo padrão. Some a "Demonstração", porque a prévia a substitui. No topo dos ajustes entra o seletor "Ajustar: Este tema | Todos os temas": "Todos os temas" grava os valores globais; "Este tema" grava a sobrescrita do tema, como hoje.
- [x] **Step 5: Página Geral só com o resto**
  O rótulo passa a ser "Geral". Ficam Texto com IA e backup. O controle sai na Task 3. Atualizar a busca (`lib.rs`) para os ajustes que mudaram de página.
- [x] **Step 6: Conferência visual**
  KWin isolado, capturas 900 e 1280, claro e escuro (se a Task 1 já estiver na branch).
- [ ] **Step 7: Commit**
  `git commit -m "feat(temas): prévia ao vivo ao lado dos ajustes e toda a animação na página Temas"`

### Task 3: Menu com abas Mouse e Controle
A página Menu ganha as abas Mouse e Controle. Cada item do anel mostra, por fora, a tecla e o botão do controle dele.

**Files:**
- Modify: `apps/toolbox-settings/src/menu_page.rs`
- Modify: `apps/toolbox-settings/src/widgets_menu.rs`
- Modify: `apps/toolbox-settings/src/menu_model.rs`
- Modify: `apps/toolbox-settings/src/pad_section.rs`
- Modify: `apps/toolbox-settings/src/pad_mouse_section.rs`
- Modify: `apps/toolbox-settings/src/general_page.rs`
- Modify: `apps/toolbox-settings/src/lib.rs`
- Test: `apps/toolbox-settings/src/menu_page.rs`

- [x] **Step 1: Abas Mouse | Controle**
  Um seletor grande no topo da página. A aba Mouse tem o conteúdo de hoje. A aba Controle mostra:
  - o desenho do controle;
  - os botões definidos, com "Trocar": abrir o menu (`gamepad.trigger`), Alt+Tab (`gamepad.switcher`) e liga/desliga do modo mouse;
  - o anel do menu que o controle abre;
  - o comportamento: todo o conteúdo de `pad_section` e `pad_mouse_section`, que sai da página Geral.
- [x] **Step 2: Selos no anel**
  Por fora de cada item vão dois selos:
  - **tecla:** `item.key`, em keycap branco;
  - **botão do controle:** `item.pad_button`, em selo redondo escuro com o nome em âmbar.

  Na aba do aparelho, o selo dele fica forte e o outro, apagado (~45%). Sem atalho, sem selo.
- [x] **Step 3: Atalhos dentro da gaveta**
  Os selos cheios da gaveta são os atalhos dela, que abrem a gaveta. Se itens lá dentro têm atalho, a gaveta mostra também uma pílula tracejada com ícone de pasta e "dentro:", com até 3 selos pequenos e "+N". A dica (hover) lista "Nome · atalho". Clicar na pílula abre a gaveta no anel.
- [x] **Step 4: Inspetor**
  O item escolhido mostra "Tecla no menu" e "Botão do controle", cada um com Gravar. Usar os cartões que já existem (`item_key_card`, `item_pad_button_card`).
- [x] **Step 5: Conferência visual**
  KWin isolado, as duas abas, capturas 900 e 1280.
- [ ] **Step 6: Commit**
  `git commit -m "feat(menu): abas Mouse e Controle e selos de tecla e botão em cada item"`

### Task 4: Mouse e controle desenhados
Os desenhos atuais do mouse e do controle dão lugar aos SVGs escolhidos pelo usuário (mouse "M1" e controle "S2", traço fino no jeito da tela de controle do Steam), recoloridos pela paleta, com os botões em uso destacados e linhas de chamada.

**Files:**
- Modify: `apps/toolbox-settings/Cargo.toml`
- Modify: `apps/toolbox-settings/src/widgets_menu.rs`
- Modify: `apps/toolbox-settings/src/menu_page.rs`
- Create: `apps/toolbox-settings/assets/mouse.svg`
- Create: `apps/toolbox-settings/assets/controle.svg`
- Test: `apps/toolbox-settings/src/widgets_menu.rs`

- [x] **Step 1: Rasterizar com resvg**
  Copiar `docs/research/desenhos/mouse.svg` e `controle.svg` para `assets/` e embutir com `include_str!`. Usar `resvg` (a mesma versão do `toolbox-linux`, `default-features = false`, com a linha de motivo). Antes de rasterizar, trocar as quatro cores neutras pelas da paleta:
  - `#1b2033` (contorno) → `text`;
  - `#a3a8b3` (linhas internas) → `muted` com alfa;
  - `#f6f1e7` (preenchimento) → `surface`;
  - `#f2a93b` (destaque) → `accent`.

  Mudar o atributo do elemento pelo id. Guardar a textura em cache por (paleta, botões em uso, botão em foco, ppp). Funciona no claro e no escuro.
- [x] **Step 2: Estados dos botões**
  - **Botão com atalho:** preenchido com `accent`.
  - **Botão em foco** (hover na linha ou no desenho): contorno mais grosso.
  - **Gatilho (`lt`/`rt`) sem atalho:** contorno tracejado. Com atalho: cheio, e a seta (`seta-lt`/`seta-rt`) aparece em cima dele. Sem atalho, a seta some.
  - **Mouse:** a `seta` aponta os laterais (sempre visível). `botao-frente` e `botao-tras` são as áreas clicáveis, com o mesmo comportamento de hoje.
- [x] **Step 3: Trocar os desenhos**
  - `annotated_mouse`/`mouse_side_profile` dão lugar ao `mouse.svg`.
  - O espaço reservado da aba Controle dá lugar ao `controle.svg`.
  - As áreas clicáveis vêm das coordenadas do SVG escaladas, mantendo os chamados de acessibilidade.
- [x] **Step 4: Linhas de chamada**
  De cada botão em uso sai uma linha fina até uma ficha com o botão e a função (por exemplo "L1 · Segurar: abrir o menu"). As fichas ficam dos dois lados, sem se cruzar. Clicar na ficha ou no botão abre a troca.
- [x] **Step 5: Conferência visual**
  KWin isolado, claro e escuro, capturas.
- [ ] **Step 6: Commit**
  `git commit -m "feat(menu): mouse e controle redesenhados a partir dos SVGs de referência"`
