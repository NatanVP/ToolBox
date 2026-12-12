# Levantamento de estilo por tema (ToolBox), base da leva de estilização

Somente leitura, sobre o código de 2026-12-09. Nada foi editado, compilado ou testado; tudo foi confirmado direto no código (grep e leitura). Números de linha valem para aquela data.

## 0. Como o tema chega a cada superfície

- O catálogo tem 10 temas embutidos em `crates/toolbox-radial/themes/*.toml` (bauhaus, bege, blocos, comando, cyberpunk, fosforo, jellykit, memphis, noturno, pixel). A herança está em `crates/toolbox-core/src/theme.rs`.
- Todos os 10 definem `[window]`, `[pill]`, `[notice]`, `[info]` e `[recording]`.
- Tokens que existem (`theme.rs`): `palette` (7 cores), `font` (família, peso, tamanho), `ring`, `item`, `item_focus`, `label`, `center`, `backdrop`, `icons`, `pill` (:754), `recording` (:795), `notice` e `info` (`MessageTokens` :802), `window` (:811) e `motion`.
- **`WindowTokens` (:811) tem só**: `background`, `border`, `field`, `text`, `dim`, `highlight`, `star` e `radius`. Não tem sombra, largura de borda, opacidade, fonte própria, altura de linha nem formas.
- **Menu radial, gavetas e pílulas** escolhem o tema pelo nível. A cadeia é botão (`buttons.*.theme`), depois gaveta (`MenuItem.theme`), depois o geral (`effective_theme`, `crates/toolbox-core/src/menu.rs:203`). Cada item ainda pode ter um `pill_theme` (`menu.rs:236`, aplicado em `overlay.rs:1411`).
- **Todas as janelas do daemon** (histórico, frases, prévia, Pedir à IA, pin, menu do pin, Perguntar sobre a tela) recebem **só o tema geral** (`config.theme`). O caminho é `Job::ClipTheme` (`apps/toolboxd/src/main.rs:657` e `:924`), depois `Backend::set_clip_theme` (`apps/toolboxd/src/worker.rs:301`), que chama `clip.set_theme`, `text.set_theme` e `capture.set_pin_theme`. Em `text_tools.rs:243` o tema inicial é `Theme::toolbox()`. Nenhuma delas conhece o tema do botão ou da gaveta que a abriu.
- **A janela de configurações e o Estúdio** não usam `Theme`. Usam `WindowPalette` (`apps/toolbox-settings/src/window_style.rs`), com 12 paletas escritas à mão (`ANOTADO` :82, `TOOLBOX` :108, `COMANDO` :132, `NOTURNO` :156, `JELLYKIT` :180, `FOSFORO` :209, `PIXEL` :238, `BAUHAUS` :267, `MEMPHIS` :291, `CYBERPUNK` :325, `BLOCOS` :354, `BEGE` :383). Elas **duplicam** os TOMLs: mudar um `.toml` não muda a janela. Só o ramo "Seguir o menu" com tema desconhecido (`following`, `window_style.rs:447`) deriva de `Theme.palette`, e mesmo ele reaproveita `..COMANDO`.
- **Pílulas "Anotado"**: `settings.window_theme = "anotado"` (o padrão) faz **todas as pílulas** saírem num `Skin::annotated_pills()` fixo (`skin.rs:1026-1050`: grafite `#111318`, texto `#e8eaf0`, lilás `#9aa2ff`, âmbar `#f2b766`, Sora). Isso vale "seja qual for o tema do menu" (`overlay.rs:1401`, `apps/toolboxd/src/main.rs:136`). Como o padrão é "anotado", **a pílula de quem não mexeu na configuração nunca mostra o tema escolhido**.

## 1. Superfícies, uma a uma

Legenda: **T** = vem do tema ativo, **F** = fixo no código, **M** = mistura.

### 1.1 Menu radial (anel, itens, rótulos, centro, fundo/backdrop)
- Arquivo: `crates/toolbox-radial/src/skin.rs` (`draw_ring` :2800, `draw_item` :3014, `draw_center` :3298, `draw_badge` :3214), `backdrops/*`, `ambient.rs`, `glyphs.rs`. Overlay em `crates/toolbox-linux/src/overlay.rs`.
- Cores, fontes, raios e sombras: **T** quase tudo (`ring`, `item`, `item_focus`, `label`, `center`, `backdrop`, `icons`, `font`, movimento).
- Respeita o tema do usuário: sim. Respeita o tema por gaveta e por botão: **sim**, é a única superfície que respeita (`Session::theme_at`, `overlay.rs:1644`).
- Fixo:
  - `skin.rs:3260` e `:3262`: texto do selo (badge) `#111318` ou branco, escolhido pela luminância, e não por token.
  - `ambient.rs:368` (`#141414`), `:384` e `:399` (`#e63946`), `:393` e `:399` (`#1d3557`), `:400` (`#f4a300`): decoração do Bauhaus, dentro do próprio tema (aceitável, é a identidade dele).
  - `glyphs.rs:511` e `:896`: conversões e alfa, sem cor de marca.
  - `lib.rs:3659`: vermelho de um teste.

### 1.2 Gavetas (submenus)
- Arquivo: `overlay.rs` (`Session`, `level_theme`), `skin.rs` (centro como botão de voltar, `draw_center`).
- Fonte das cores: **T**, pelo tema do nível. Respeita o tema por gaveta: sim. Nada fixo próprio.

### 1.3 Pílulas: trabalho, aviso (notice/info), clicável, cor (conta-gotas), gravação
- Arquivos: `skin.rs` (`render_pill` :3651, `render_pill_message` :3749, `render_pill_color` :3804, `render_pill_recording` :3845, `panel_background` :3464), escolha do `Skin` em `overlay.rs:1401` (`Skins::pill`) e desenho em `overlay.rs:3260-3271`.
- Cores e raio: **T** (`pill`, `notice`, `info`, `recording`), incluindo `border_sides`, `indicator` e fonte (`pill.font`).
- Respeita o tema do usuário: **parcial**. Com o padrão `window_theme = "anotado"`, `Skins::pill` devolve o `Skin::annotated_pills()` e ignora o tema completamente. Só com "Seguir o menu" ou outro tema embutido na janela a pílula segue o tema (o tema por botão/gaveta, via `PillHandle::with_theme`, `overlay.rs:380`, e o `pill_theme` do item).
- Fixo:
  - `skin.rs:1027-1039`: todo o visual "Anotado" (grafite, texto, lilás, âmbar, borda `255,255,255,23`, trilho `255,255,255,31`, fonte Sora, raio `PILL_HEIGHT/2`).
  - `lib.rs:975` `PILL_HEIGHT = 36`; `skin.rs:58-62` (espaços e arcos); `overlay.rs:612-637` o "×" de dispensar (cor vem de `info.text`, mas largura `1.8`, raio `4.5` e posição fixos).
  - Sem token de sombra nem de altura: nenhum tema consegue sombra na pílula.

### 1.3b Descrição do item (cartão de descrição sob o menu)
- Arquivo: `skin.rs:3598` (`render_description`), chamado em `overlay.rs:2886`.
- Cores: **T** (`pill.fill`, `pill.text`). Raio: **M** (`pill.radius` limitado por `DESCRIPTION_RADIUS_MAX = 12`, `skin.rs:73`). Mesma ressalva do "Anotado" (usa o `Skin` do menu, então **segue** o tema do nível; não passa pelo desvio das pílulas).

### 1.4 Janela do histórico do clipboard (e Frases)
- Arquivos: `crates/toolbox-linux/src/clip_window.rs` (desenho do painel `:1255-1460`), peças em `clip_widgets.rs`, ligação em `apps/toolboxd/src/clip_ui.rs`.
- Cores: **T** via `Palette::new(&WindowTokens)` (`clip_widgets.rs:112`). O fundo e o campo são forçados a opaco (`Rgba::new(…, 255)`, `:114`), mas o painel é pintado a 0,97 (`clip_window.rs:1274`).
- Fonte: **T** (`skin.window_text`, família do tema, `skin.rs:3350`). Raio do painel: **T** (`tokens.radius`). Linhas selecionadas: **T** e bem feitas, usam `item.shape`, `item.radius`, `item.shadow`, `item_focus.border` (`clip_window.rs:1385-1430`).
- Respeita o tema escolhido: sim. Tema por gaveta/botão: **não** (recebe só o geral).
- Fixo:
  - `clip_window.rs:1274`: opacidade `0.97`; `:1280`: borda de `1.0` px (ignora a largura de borda do tema).
  - `clip_window.rs:1550` (selo `18×18`, raio `5`); `:1687` (botão "Colar em sequência" raio `8`); `:1456` (barra de foco `3 px`, raio `1.5`); `:1631` (traço `1.2`); `:2456-2457` (ícone do aviso).
  - `clip_widgets.rs:35` `BUTTON_RADIUS = 8`, `:34` `BUTTON_H = 32`, `:110` `SELECTED_ALPHA = 0.16`, `:33` `MIN_CONTRAST = 4.5` (esta é uma regra de legibilidade, deve ficar).
  - `clip_window.rs:1060-1070`: `PANEL_W=600`, `ROW_H=52`, etc. (geometria igual em todos os temas).
  - Sem sombra do painel (`tokens` não tem).

### 1.5 Prévia antes de substituir (Texto com IA) e Editar por voz
- Os dois usam o mesmo cartão: `clip_window.rs::show_preview` (:248) e `render_preview` (:2278), com `PreviewCard { title, before, after }` (:222). O Editar por voz é a mesma tela com o título dele; **não há cartão separado**.
- Cores, fonte, raio: **T** como em 1.4. Botões (`Colar`, `Copiar`, `Refazer`, `Mais curto`, `Cancelar`) vêm de `button_style` (`clip_widgets.rs:161`), todos derivados de `highlight`, `text`, `field`.
- Respeita o tema do usuário: sim. Por gaveta/botão: não.
- Fixo: `clip_window.rs:135` `DIFF_REMOVED = (240,86,92)` e `:136` `DIFF_ADDED = (74,222,128)` (vermelho/verde do diff, iguais em qualquer tema, inclusive nos claros); `:2346-2348` onde são usados; `:111-143` dimensões (`PREVIEW_W=560`, `PREVIEW_H=360`, `CARD_FOOTER_H=52`…).

### 1.6 Pedir à IA (campo de instrução) e o campo "perguntar" das frases
- `clip_window.rs::show_prompt` (:312), `render_prompt` (:2114), `render_ask` (:2083).
- Fonte das cores: **T**, igual a 1.4. Fixo: `PROMPT_H=208`, `PROMPT_FIELD_Y=108`, `ASK_H=172`, `ASK_FIELD_Y=72` (`clip_window.rs:138-143`). Por gaveta/botão: não.

### 1.7 Imagem fixada (pin)
- `crates/toolbox-linux/src/pin.rs`, `render_pin` (:1140).
- Cores: **M**. A borda é `window.border` (T). A **sombra é fixa**: preto em 4 camadas `(6,4,0.08) (4,3,0.12) (2,2,0.16) (0.5,1,0.18)` (`pin.rs:1151` e `:1159-1163`), raio `(spread+2).min(8)`, e o raio da borda `2.0` (`:1202`), largura `1.0`. `PIN_SHADOW_PAD = 12` (`:105`).
- Respeita o tema escolhido: **parcial** (só a cor da borda). Por gaveta/botão: não. Troca de tema em tempo real: sim (`PinCommand::SetTheme`, `:1764`).

### 1.7b Menu do pin (botão direito na imagem)
- `pin.rs::render_context_menu` (:1212). Cores: **T** (`window.background`, `border`, `highlight`, `text`) e raio `window.radius` limitado a `6..12` (`:1226`). Fonte: **T**.
- Fixo: `MENU_W=212`, `MENU_ITEM_H=32`, `MENU_SEP_H=9`, `MENU_TEXT_SIZE=13` (`pin.rs:131-136`); opacidade do fundo `0.97` e borda `1.0` (`:1234-1241`); destaque do hover `0.18` (`:1255-1262`). Sem sombra do cartão. Por gaveta/botão: não.

### 1.8 Seletor radial de janelas: "Apps e janelas"
- Usa o **menu radial comum** (itens com ícone e rótulo do app); a ordem vem do `window_switcher.rs`. Cores: **T** pelo nível, como 1.1. Por gaveta/botão: sim (é um nível do menu). Nada fixo próprio relevante.

### 1.9 Seletor "Miniaturas" (cartões com a imagem da janela)
- `skin.rs::render_window_thumbnails` (:834 aprox.) e `render_thumbnail_card` (:899), com a camada em `overlay.rs:3531`. O `Skin` usado é o do nível (`skins.skin(Some(&session.level_theme))`), então **só a fonte** acompanha o tema.
- **Tudo o mais é fixo, azul-noite**: véu `Color::from_rgba8(9,12,20,218)` (`skin.rs:843`); indicador de página `234,239,250,165` (`:855`); cartão `33,45,67` (em foco) e `24,30,44` (`:917` e `:919`); contorno do ícone `172,191,226` (`:980`); título `[242,245,255]` (~`:1000`); borda `137,184,255` (foco) e `76,87,108` (`:1008` e `:1010`); raio `12 × fator` (`:~913`).
- Respeita o tema: **não** (pior caso de cor). Por gaveta/botão: só a fonte.

### 1.10 Cartão "Perguntar sobre a tela"
- `crates/toolbox-linux/src/screen_ask.rs` (`render_card` :297).
- Cores: **T** via `Palette::new(&skin.theme().window)` (`:306`); raio e borda do cartão `tokens.radius` e `tokens.border` (`:353-358`); botões por `button_style`. Fonte: **T**.
- Fixo: o fundo é **opaco** (`colors.bg`, `1.0`, `:353`), enquanto o histórico e o menu do pin usam `0.97`: incoerência entre janelas; borda `1.0` (`:358`); dimensões `CARD_W=520`, `PAD=12`, `HEADER_H=36`, `FOOTER_H=44`, `TEXT_SIZE=13`, `LINE_H=19` (`:275-291`); título `14` (`:~372`). Sem sombra. Respeita o tema escolhido: sim; por gaveta/botão: não.

### 1.11 Bandeja do sistema (tray)
- `tray.rs`: ícone SNI e menu `dbusmenu`, desenhados pelo KDE. **Não segue tema do ToolBox** (e não deve; fora do escopo).

### 1.12 Janela de configurações (páginas: Menu, Tema, Geral, Frases, Apps, Ditado…)
- `apps/toolbox-settings/src/window_style.rs` (paleta e `visuals`, :548), usada por `lib.rs`, `widgets.rs`, `widgets_shell.rs`, `menu_page.rs`, `theme_page.rs`, `phrases_page.rs`, `general_page.rs`, `apps_list.rs`, `win_switcher.rs`, `export.rs`.
- Cores e fontes: **T indireto**, via 12 `WindowPalette` copiadas à mão (ver seção 0), com fontes e raios próprios por paleta (`font_body`, `font_title`, `radius`, `radius_card`, `border_width`, `shadow`, `primary_style`). É a superfície que mais "parece" o tema, mas com cópia manual.
- Respeita o tema escolhido: **sim** por escolha própria (`window_theme`, independente do menu), com "Seguir o menu" derivando só parte.
- Fixo fora das paletas: `lib.rs:1845` (`Color32::RED`, erro de ação); `widgets.rs:85` e `:1054` (`WHITE` sobre `danger`); `:1389` (`200,150,100,128`); `widgets_menu.rs:39-66` (escuro `#10121a`, claro `#f8f9fc` e 7 cores de categoria, duas versões); `menu_page.rs:3153-3164` (verde `#4cc38a`/`#146138`, âmbar `#f5a623`/`#b4690e`); `theme_page.rs:915`, `welcome_page.rs:420`, `widgets_shell.rs:285-293`.

### 1.13 Estúdio (receitas e ferramentas de texto, janela única sobreposta)
- Não existe crate `toolbox-studio`. O Estúdio é `apps/toolbox-settings/src/studio/{mod,overlay,view,ring,picker}.rs` e `studio_page.rs`, com lógica em `crates/toolbox-core/src/studio/*`.
- Cores: **M**. Só alterna **escuro/claro** (`p.dark`): no escuro ignora a paleta e usa uma **paleta escura única** em `studio/overlay.rs:34-52` (`#14151a`, `#16171c`, `#1c1e24`, `15,16,21`, brancos com alfa 8/10/15/20/26, texto branco, `138,145,157`, verde `74,222,128`). A paleta do tema só entra no ramo claro (`:54-72`).
- Fixo: `overlay.rs:9-10` (`PICKER_MUTED`, `RECIPES_COLOR`); `overlay.rs:7` `VEIL_ALPHA = 0.68`; `studio_page.rs:1342-1344` e `studio/ring.rs:102-105` e `:200-215` (azul `147,197,253`, lilás `196,181,253`, turquesa `94,234,212`, amarelo `252,211,77`: **cores de categoria idênticas em qualquer tema**); `studio_page.rs:1675-1678` (`RECIPE_COLOR`, `STAR_COLOR`); `studio_page.rs:3001-3005` (`fixed_dark_colors`, um teste que **documenta** as cores fixas); `studio/view.rs:138-146` e `:238-239` (verde e vermelho do diff); `studio/mod.rs:2616` (sombra `from_black_alpha(180|80)`).
- Respeita o tema escolhido: **parcial**: no escuro, quase nada muda de um tema escuro para outro (só o acento, via `p.accent`).

### 1.14 Assistente de primeiros passos
- `apps/toolbox-settings/src/welcome_page.rs` (seção `Section::Welcome`, "Primeiros passos", `lib.rs:68`), com 10 usos de `window_style::current()` (`:252`, `:329`, `:375`, `:399`, `:466`).
- Cores: **T indireto** (`WindowPalette`). Fixo: `:420` (preenchimento `from_rgba_unmultiplied`); `:590-598` só no teste (renderiza com `TOOLBOX`, `NOTURNO` e `BEGE`). Respeita o tema: sim (pela paleta da janela).

### 1.15 Prévia do menu dentro das configurações (páginas Tema/Menu)
- `apps/toolbox-settings/src/preview.rs`: desenha um `Skin` real (`:140`), então **segue o tema** que está sendo editado, com as cenas de exemplo. Fixo: `DESK = (59,70,86)` (`:164`, o "papel de parede" da prévia) e `:359` e `:369` (marcas de exemplo). Por gaveta: mostra o tema escolhido na página.

### 1.16 Outras superfícies achadas
- **Autotestes ao vivo** (`crates/toolbox-linux/examples/*`, `overlay_thumbnail_live.rs`): usam `Theme::toolbox()`. Não são produto.
- **Galeria/bench** (`crates/toolbox-radial/examples/theme_gallery.rs`, `theme_bench.rs`): referência dos temas, úteis para verificação visual da leva.
- **Captura (`capture.rs`) e conta-gotas**: só PNG e cor do portal; a pílula do conta-gotas segue 1.3.
- **KRunner** (`krunner.rs`) e **bandeja**: do sistema.

## 2. Tabela-resumo: segue o tema? (do pior para o melhor)

| # | Superfície | Segue o tema? | Principal motivo |
|---|---|---|---|
| 1 | Miniaturas (seletor) | **não** | Cartões, véu, bordas e título fixos (`skin.rs:843-1010`); só a fonte vem do tema |
| 2 | Pílulas (trabalho, aviso, clicável, gravação) com o padrão "Anotado" | **não** (no padrão) | `Skin::annotated_pills()` fixo ignora o tema (`skin.rs:1026`, `overlay.rs:1401`) |
| 3 | Estúdio (modo escuro) | **parcial, quase não** | Paleta escura única (`studio/overlay.rs:34-52`) e cores de categoria fixas |
| 4 | Imagem fixada (pin) | **parcial** | Só a borda; sombra e raio fixos (`pin.rs:1159-1202`) |
| 5 | Configurações: componentes (verdes/âmbar/danger, categorias) | **parcial** | Paletas à mão duplicadas + cores fixas (`widgets_menu.rs:39-66`, `menu_page.rs:3153`) |
| 6 | Prévia / Editar por voz | **parcial** | Cores, fonte e raio do tema, mas diff verde/vermelho fixo (`clip_window.rs:135-136`) e sem tema por gaveta |
| 7 | Cartão Perguntar sobre a tela | **parcial** | Cores e raio do tema; opacidade, borda e geometria fixas; sem sombra |
| 8 | Menu do pin | **parcial** | Cores do tema; geometria, 0,97 e borda fixos; sem sombra |
| 9 | Histórico do clipboard / Frases / Pedir à IA | **parcial (bom)** | Cores, fonte, forma das linhas do tema; sem sombra, borda e opacidade fixas, sem tema por gaveta |
| 10 | Assistente de primeiros passos | **parcial (bom)** | Paleta da janela (cópia manual); um preenchimento fixo |
| 11 | Configurações (páginas) | **sim** (com ressalvas do item 5) | 12 paletas independentes, escolha própria |
| 12 | Prévia do menu nas configurações | **sim** | Usa o `Skin` real |
| 13 | Pílulas com "Seguir o menu"/tema embutido, e Descrição do item | **sim** | `pill`, `notice`, `info`, `recording` |
| 14 | Gavetas, "Apps e janelas" | **sim** | Tema por nível |
| 15 | Menu radial | **sim** | Tokens completos, tema por gaveta e por botão |

Observação sobre o tema "por gaveta/botão": **só o menu radial, as gavetas e as pílulas (fora do "Anotado")** o respeitam. Todas as janelas do daemon (itens 4 a 9) usam o tema geral.

## 3. Ordem proposta para a leva de estilização

Critério: o que mais aparece, com menor risco de quebrar teste ou layout.

1. **Miniaturas** (`skin.rs:843-1010`): tirar as cores fixas e derivar de `window` e `palette`/`item` do tema. Um dos poucos lugares onde o usuário vê "o mesmo azul" em todos os 10 temas, e a mudança fica quase só em `skin.rs`.
2. **Pílulas e o padrão "Anotado"**: decidir (com o usuário) se "Anotado" continua dono das pílulas por padrão ou se vira "Seguir o menu". É o que o usuário mais enxerga no dia a dia. Para cada tema, conferir `pill.font`, `border_sides` e `indicator`.
3. **Tokens de janela completos** em `WindowTokens` (`theme.rs:811`): adicionar `shadow`, `border_width`, `opacity` (fundo) e, se fizer sentido, `font` e `radius_inner`. Preencher os 10 TOMLs (com herança, o `toolbox` define o padrão). Isso destrava os itens 4 a 9 de uma vez.
4. **Janelas do daemon usando os novos tokens**: `clip_window.rs:1274-1280`, `screen_ask.rs:353-358`, `pin.rs:1159-1241`. Unificar `0,97` vs opaco, borda e sombra do painel; transformar em constantes derivadas de `WindowTokens` em `clip_widgets.rs` (já há a `Palette` compartilhada).
5. **Pin**: sombra e borda por tema (`pin.rs:1151-1202`). Cuidado: a sombra só é pintada fora da imagem (máscara `outside`), e `PIN_SHADOW_PAD` é parte da geometria (testes em `pin.rs:3115`, `:4033`, `:4079`).
6. **Cores semânticas** (diff, sucesso, perigo) como tokens do tema (`clip_window.rs:135-136`, `studio/view.rs:138-146`, `:238-239`) para legibilidade em temas claros (Bege, Bauhaus) e nos tons neon.
7. **Tema por gaveta/botão nas janelas**: passar o nome do tema do nível ao abrir a janela (hoje só o geral chega). Mudança de contrato (IPC, `ClipTheme`); deixar por último.
8. **Configurações e Estúdio**: gerar as 12 `WindowPalette` a partir dos TOMLs (ou testar a igualdade), e fazer o Estúdio escuro usar `p.*` em vez de `studio/overlay.rs:34-52`. Maior volume (165 literais em `window_style.rs`, 26 em `studio_page.rs`, 21 em `studio/overlay.rs`) e mexe numa janela que já funciona; ficar para o fim.

## 4. Riscos

- **Layouts e testes de pixel**: `clip_window.rs:4585-4631` e `pin.rs:3339-3374` testam pixels e alfa específicos (por exemplo `alpha == 247`, que é o 0,97). Mudar opacidade ou borda quebra esses testes de propósito; atualizar junto, e conferir os dois tamanhos de tela (escala 1 e 2).
- **Legibilidade**: `legible()` (`clip_widgets.rs:81`) força contraste 4,5:1 e já corrige texto; novas cores (sombra, borda, diff) precisam do mesmo cuidado em Bege (claro) e Cyberpunk/Fósforo (neon).
- **Compatibilidade de TOML**: `deny_unknown_fields` (`theme.rs:356`). Novo token com valor padrão herdado do `toolbox`; temas de usuário existentes não podem quebrar (todo campo novo precisa de `#[serde(default)]` ou herança garantida). Conferir a validação (`Theme::validate`, :2005) e o editor da página Tema (`theme_page.rs`, `theme_model.rs`).
- **Desempenho**: o menu fechado não pode renderizar nem ter timer (AGENTS.md). Sombra de painel é custo só na abertura da janela; manter o cache por tema já usado em `Skins`.
- **Decisão de produto pendente**: o "Anotado" é um visual da janela e das pílulas, escolhido de fábrica. Mudar o padrão afeta todos os usuários e as capturas de tela da documentação.
- **Paletas duplicadas**: se a leva alterar os TOMLs sem gerar as paletas das configurações, a janela e o menu ficam de novo fora de sincronia. Um teste de igualdade (cores de `palette` do TOML contra a `WindowPalette` de mesmo nome) evita a regressão.
- **Escopo do pin**: a imagem fixada pode ficar horas na tela; sombra mais pesada aumenta `PIN_SHADOW_PAD` e o buffer SHM (`MAX_TOTAL_PIN_SHM_BYTES`, `pin.rs:111`). Medir antes de aumentar.
- **Limites do levantamento**: tudo foi lido, nada foi executado. Não conferi visualmente cada tema; as linhas citadas valem para o código daquela data e podem mudar com as correções de controle/voz que estavam em andamento.
