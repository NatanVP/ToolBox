# 02 — Kando (kando-menu/kando)

Fase 0 do ToolBox, só pesquisa. Data: 2026-12-02. Clone: `research/repos/kando` (`--depth 200`, HEAD `a4f3886`, 2026-12-02, versão 3.0.1).
Análise estática. Legenda: **[verificado]** = lido no código, docs ou GitHub; **[inferência]** = conclusão minha, não testada.

## Resumo executivo

- O Kando é o menu radial de referência: **MIT**, Electron 45 + TypeScript, cerca de 6,7 mil estrelas, mantido desde 2023 por Simon Schneegans (autor do Fly-Pie e do Burn-My-Windows). Linguagem e arquitetura não servem para reuso direto no ToolBox (Rust), mas **o modelo de dados, os parâmetros de gesto e as lições de Wayland são ouro**.
- **No KDE Wayland, o Kando não posiciona uma janela pequena sob o cursor.** Ele abre uma **janela transparente do tamanho da work area** do monitor do ponteiro, com tipo `toolbar` e always-on-top `screen-saver`, e desenha o menu **dentro dela**, na coordenada do ponteiro. O ponteiro e a janela ativa vêm de um **plugin de efeito KWin em C++** (`kando-menu/kwin-integration`, D-Bus `menu.kando.KWinIntegration`). O fallback é um **KWin script** de uso único carregado via `org.kde.kwin.Scripting`. A injeção de teclas e do mouse usa o **portal RemoteDesktop**, e os atalhos usam o **portal GlobalShortcuts**.
- **O Kando não captura botões do mouse**: o #433 continua aberto desde 2024. Para usar botões, a recomendação é uma ferramenta externa (Input Remapper no Linux) que converte o botão em atalho de teclado. O tutorial usa `if_tap(...)` com limiar de 150 ms para "toque = função original, segurar = menu".
- **Foco:** por padrão a janela do menu **toma o foco** (necessário para o "turbo mode" e para o teclado) e o devolve com `hide()`. A opção `keepInputFocus` (não focável) **está quebrada no Linux desde o Electron 38.2** (#1477, aberta, reportada justamente em **CachyOS + Plasma 6.7**).
- **Recomendação: inspirar, não reusar código.** Replicar no ToolBox o esquema de menus e condições, o algoritmo de marking mode e os parâmetros de gesto. Evitar o caminho "botão → atalho de teclado → app" e a janela em tela cheia.

## 1. Licença e atividade

| Item | Valor | Evidência |
|---|---|---|
| Licença do código | **MIT** (SPDX por arquivo, REUSE) | `LICENSE.md`, `REUSE.toml`, cabeçalhos `SPDX-License-Identifier: MIT` |
| Outros | Temas de menu CC0-1.0 (ex.: `assets/menu-themes/default/theme.json5`), docs CC-BY-4.0, fontes OFL-1.1, sons `LicenseRef-Pixabay` | `LICENSES/`, `REUSE.toml` |
| Plugin KWin | `kando-menu/kwin-integration`: código **MIT** (`src/input/PointerInput.cpp` SPDX), README CC-BY-4.0. A API do GitHub não identifica uma licença única | `gh api` |
| Versão / stack | 3.0.1, `electron ^45.3.2` | `package.json:4,67` |
| Atividade | 707 commits no histórico raso. Schneegans (438), dependabot (51), Linkazen (29), CTW (25). Push em 2026-12-01; 254 forks | `git shortlog`, `gh repo view` |

## 2. Posicionamento no cursor no KDE Wayland

Fluxo verificado no código:

1. O backend é escolhido por `XDG_CURRENT_DESKTOP=KDE` + `XDG_SESSION_TYPE=wayland` → `KDEWaylandBackend` (`src/main/backends/index.ts`).
2. `init()` tenta o D-Bus `menu.kando.KWinIntegration` em `/menu/kando/KWinIntegration` (`src/main/backends/linux/kde/wayland/backend.ts:92-108`). Esse é um **plugin de efeito KWin** (`KWin::EffectPluginFactory`, `kwin-integration/src/main.cpp`) com `GetWMInfo`, `GetOpenWindows`, `FocusWindow` e `Ping`. Ele também usa um `KWin::InputEventSpy` (`src/input/PointerInput.cpp:17`). É instalado em `/usr/lib/qt6/plugins/kwin/effects/plugins` (**precisa de sudo**) e **tem de casar exatamente com a versão do KWin** (README do plugin).
3. Sem o plugin, entra o **fallback** (`kde/wayland/fallback.ts`). Ele grava um script `get-info.js` que faz `callDBus('menu.kando.Kando', …, 'sendWMInfo', caption, resourceClass, workspace.cursorPos.x, .y)`. A cada abertura, executa `loadScript` + `run` + `stop`, com timeout de 1 s (`fallback.ts`, métodos `init`, `getWMInfo`, `startScript`). Sem o plugin, a listagem e o foco de janelas ficam indisponíveis (`backend.ts:171-212`).
4. A janela do menu é criada com `transparent`, `frame:false`, `skipTaskbar`, `hasShadow:false`, `type: menuWindowType`, ou seja `'toolbar'` no KDE, e com o tamanho da work area (`src/main/menu-window.ts:120-128`; `backend.ts:49-79`). O comentário diz: "the 'dock' window type makes the window not receive any keyboard events".
5. Ao abrir, chama `setBounds(info.workArea)` e envia ao renderer `mousePosition = pointer − workArea.origin` dividido pelo zoom. O **menu é desenhado nessa posição dentro da janela cheia** (`menu-window.ts:314-325`). Em seguida vêm `setAlwaysOnTop(true,'screen-saver')` e `focus()` após 100 ms (`menu-window.ts:392-401`).
6. `warpMouse` move o ponteiro com `RemoteDesktop.movePointer` (relativo) quando o menu é empurrado para longe da borda (`menu-window.ts:940-950`).

**Electron no Wayland [inferência]:** o código não tem nenhuma flag `ozone`, então o Electron 45 usa o padrão dele (Wayland nativo quando disponível). Num toplevel xdg nativo o cliente não escolhe a posição. Isso explica a escolha de **cobrir a work area inteira**, que se assemelha a uma janela "maximizada" que o KWin posiciona, e também explica os bugs de monitor errado e offset em multimonitor (#1360).

## 3. Foco e retorno de foco

- O padrão é a janela **focável**. O turbo mode (selecionar segurando uma tecla) exige foco. `keepInputFocus` → `setFocusable(false)` (`menu-window.ts:149-155`).
- `hideOnFocusOut`: fecha o menu no evento `blur` (`menu-window.ts:158-166`).
- O retorno de foco no Linux é feito por um simples `super.hide()`, e o compositor devolve o foco à janela anterior (`menu-window.ts`, `hideWindow`). Há um comentário com o link para "previous-window-focus-electron".
- Problemas: **#1477** (aberta): `keepInputFocus` não funciona no Linux desde o Electron 38.2.0. O usuário perde o controle do jogo ao abrir o menu (CachyOS, Plasma 6.7.3). O contorno relatado é uma regra de janela do KWin. **#1527** (fechada): o menu ficava aberto depois de alt-tab. **#1444** (fechada): o menu escondido atrás de janelas causava navegação acidental.

## 4. Multimonitor e escala

- A work area vem do monitor do ponteiro. A conversão usa o zoom do webContents (`menu-window.ts:324-334`).
- Issues: **#1360** (aberta): offset crescente e menu "encolhido" ao alternar entre monitores de resoluções diferentes no KDE Wayland. O PR #1427 é a tentativa de correção. **#1168** (fechada): o warp do ponteiro passava do alvo com escala. **#1370**: escala errada depois de rotação. **#811**: tamanho errado em multimonitor.

## 5. Modelo de dados (menus e submenus)

`src/common/settings-schemata/menu-settings-v2.ts` (Zod):

- `MENU_SETTINGS_SCHEMA_V2` = `{ version, menus[], collections[] }` (`:438-449`).
- `MENU_SCHEMA_V2`: `root`, `shortcut`, `shortcutID` (o ID usado no portal ou CLI), `useFixedPosition` + `fixedMenuPosition`, `anchored`, `hoverMode`, `conditions`, `tags` (`:357-408`).
- `MENU_CONDITIONS_SCHEMA_V2`: `appName`, `windowName` (texto ou regex) e `screenArea {xMin,xMax,yMin,yMax}` (`:325-341`). **É assim que funcionam os "perfis por app"**: vários menus no mesmo atalho, escolhidos por condição.
- Itens: `root` / `button` / `submenu`, com `name`, `icon`, `iconTheme` e **`angle` opcional para fixar a direção** (`:202-277`).
- Ações (3.0, "workflows"): `execute-command` (`detached`, `isolated`), `execute-macro` (keyDown/keyUp com delay), `simulate-hotkey`, `open-uri`, `open-file`, `open-menu`, `focus-window`, `set-clipboard`, `send-websocket-message`, `send-tcp-message`, `delay`, `close-menu`, `close-submenu`, `inhibit-shortcuts` e `open-settings` (`:19-167`). Um workflow pode ter `quickSelectKey` (`:186-191`).
- `collections`: agrupam menus por tags (`:416-427`).

## 6. Seleção por gesto (marking menu) e parâmetros

`src/menu-renderer/input-methods/gesture-detector.ts` + `general-settings-v1.ts:140-240`:

| Parâmetro | Padrão | Papel |
|---|---|---|
| `centerDeadZone` | 50 px | Clicar no centro seleciona o pai |
| `minParentDistance` | 150 px | Distância do pai ao abrir um submenu perto dele |
| `dragThreshold` | 15 px | Distingue clique de arrasto |
| `gestureMinStrokeLength` | 150 px | Traço mínimo |
| `gestureMinStrokeAngle` | 20° | Quina mínima para contar como mudança de direção |
| `gestureJitterThreshold` | 10 px | Ignora tremor |
| `gesturePauseTimeout` | 100 ms | Parar o ponteiro seleciona o item |
| `fixedStrokeLength` | 0 | Se > 0, seleciona ao passar de `centerDeadZone + fixedStrokeLength` |
| `enableMarkingMode` / `enableTurboMode` | true | Arrastar com o botão segurado / passar com a tecla segurada |
| `rmbSelectsParent`, `warpMouse`, `returnPointerToMenuOpeningPosition`, `hoverModeNeedsConfirmation` | — | Comportamentos finos |

Algoritmo (`gesture-detector.ts:78-160`): ponto inicial S e final E do traço. Quando o traço passa do comprimento mínimo, uma mudança de direção acima do ângulo mínimo indica uma **quina** e emite `selection` em E. Sem quina, E avança. Uma pausa de 100 ms também seleciona. No `anchored` mode, marking e turbo ficam desativados (`src/menu-renderer/menu.ts:190-199`).

## 7. Temas

Pasta `assets/menu-themes/<id>/` com `theme.json5` (metadados, `engineVersion`, `maxMenuRadius`, `drawChildrenBelow`, `drawSelectionWedges`, `colors` expostas como CSS vars) e `theme.css` com `presets/` (ex.: `default/theme.json5`). Temas incluídos: default, clean-circle, neon-lights, purity e rainbow-labels. Há também temas de som (`SoundThemeDescription`, `src/common/index.ts:412`).

## 8. Integração com o Input Remapper

Tutorial em https://kando.menu/input-remapper-tutorial/ (texto original na discussão #1183):

- **Opção 1:** botão → `KEY_LEFTCTRL + KEY_LEFTSHIFT + KEY_F1`. Latência zero, mas **o botão perde a função original**.
- **Opção 2 (long press):** macro `if_tap( key( BTN_RIGHT ), modify( KEY_LEFTCTRL, modify( KEY_LEFTSHIFT, key (KEY_F1 ))).wait( 100 ).hold( KEY_LEFTCTRL ), 150 )`. Um toque mantém a função original e um hold de 150 ms abre o menu. Depois do atalho, o Ctrl **fica segurado enquanto o botão estiver pressionado**, e o Kando entende isso como turbo mode, de modo que soltar o botão seleciona [inferência sobre o mecanismo; o tutorial não explica]. Lado negativo: **perde-se o hold/drag original do botão**.
- **Opção 3:** segurar direito + tocar esquerdo alterna entre os menus do mesmo atalho.
- O tutorial **não fala** de Wayland, permissões, daemon root nem grupo `input`.
- Armadilhas relacionadas: **#1547** (aberta): desde o Electron 43, atalhos enviados *enquanto um botão lateral está segurado* são ignorados (macOS/BetterMouse; o maintainer diz que é bug do Electron/Chromium). **#1563** (aberta): no Hyprland, abrir o menu com o botão segurado sobre outra janela cancela o marking mode porque o grab implícito do ponteiro continua na janela de baixo.

**Conclusão para o ToolBox:** o padrão `if_tap` com 150 ms é exatamente o "curto = voltar, longo = menu" pretendido. Ainda assim, **fazer isso dentro do ToolBox (evdev+uinput, como no CursorPie) é melhor que encadear Input Remapper → atalho → app**. O encadeamento traz grab implícito na janela errada (#1563), modificador "preso" e dependência de foco.

## 9. Issues de Wayland relevantes (amostra)

| # | Estado | Tema |
|---|---|---|
| 1607 | fechada (PR #1608) | Plasma 6.8.2: o token de restauração do portal RemoteDesktop era descartado e o diálogo aparecia a cada login |
| 1546, 1514, 1530 | fechadas | O portal GlobalShortcuts reabria o diálogo de atalhos ou perdia binds depois do reboot (Plasma ≤ 6.4 = portal v1, ver `backend.ts:284-295`) |
| 1412, 1516 | fechadas | `DBusError "An app id is required"` derrubava o startup no KDE Wayland |
| 1520 | fechada | Flatpak: atalhos registrados não disparavam |
| 855 | fechada | Abrir o Kando repetidamente derrubava o dbus-broker e o kwin_wayland (ligado ao script por abertura) |
| 1407 | fechada | Tipo `toolbar` ignorado: animações de janela "Normal" do KWin rodam no menu em tela cheia |
| 1477, 1360, 1563, 1547 | abertas | Foco, multimonitor, grab implícito, botão lateral segurado |
| 433, 1616 (PR #1615) | abertas | Pedido de gatilho nativo por botão ou hold do mouse |

## 10. Técnicas de overlay sem roubar foco no KDE Wayland

| Técnica | Funciona no KWin? | Foco | Posição sob o cursor | Custos e riscos |
|---|---|---|---|---|
| **`zwlr_layer_shell_v1`** (camada `overlay`, `keyboard_interactivity = none`) | **Sim**: o KWin implementa o protocolo (citado pelo CursorPie: `kwin/src/wayland/layershell_v1.cpp`; o Kando usa layer-shell no backend wlroots, `wlroots/native/protocols/wlr-layer-shell-unstable-v1.xml`) | **Não rouba**. Com `on_demand`, aceita teclado ao ser clicado | Não há "posição absoluta": usa âncoras + margens, ou uma superfície do tamanho da saída com o desenho no ponto do cursor. O cursor precisa vir de fora (KWin script/efeito) ou da primeira `wl_pointer.enter`/`motion` da própria superfície | Em Rust: `smithay-client-toolkit` + render próprio (wgpu/glow/tiny-skia). Não existe via winit/eframe (os dois relatórios concordam). **Recomendado** como alvo |
| **KWin script** (`workspace.cursorPos`, `activeWindow`, `callDBus`) | Sim (o Kando e o CursorPie usam) | Não cria janela; só informa e ativa | Fornece o ponteiro e as janelas | É JS dentro do compositor, sem sandbox; a API muda entre versões; carregar por abertura é lento e instável (#855) → **script persistente** |
| **Efeito/plugin KWin C++** (abordagem do Kando ≥3.0) | Sim | Pode espiar entrada (`InputEventSpy`) | Exato | Binário preso à versão exata do KWin, instalado em `/usr/lib` (sudo), recompilado a cada Plasma. **Evitar** |
| **`org_kde_plasma_surface.open_under_cursor` / `set_position`** (protocolo plasma-shell) | Klipper usa, mas o KWin pode restringir a clientes confiáveis [não verificado] | — | Sim | Específico do KDE e incerto; vale um spike |
| **X11 override-redirect via XWayland** | Funciona para clientes X | O override-redirect não recebe foco do WM | O cliente posiciona em coordenadas X | Coordenadas X ≠ KWin com escala fracionária (o "scale X11 apps" do KDE muda tudo); o mouse só chega se estiver sobre janelas X; depende do XWayland (o CursorPie usa uma janela X normal + always-on-top, não override-redirect) |
| **Toplevel xdg + regra de janela do KWin** (o caminho do Kando) | Sim | Toma foco salvo regra "não aceitar foco"; o `setFocusable(false)` do Electron está quebrado (#1477) | Só com a janela cobrindo a work area | Animações de abertura (#1407); bugs de multimonitor (#1360) |

**Recomendação para o ToolBox [inferência fundamentada]:** usar **uma superfície layer-shell `overlay` por monitor, com `keyboard_interactivity=none`**, mais o **ponteiro vindo do próprio grab evdev, ancorado por um KWin script persistente** (posição absoluta no press). A entrada do menu durante o hold chega pelo grab evdev (movimento relativo + posição inicial). Isso dispensa foco e grab implícito na janela de baixo (o problema #1563 desaparece porque o botão é engolido no evdev). Fallback: janela X11 override-redirect via XWayland.

## 11. Ideias de UX a replicar

1. **Menus com condições** (`appName`/`windowName` regex + `screenArea`) no lugar de "perfis" fixos; vários menus no mesmo gatilho.
2. **Marking mode com parâmetros explícitos** (comprimento mínimo de 150 px, quina de 20°, jitter de 10 px, pausa de 100 ms) e **`fixedStrokeLength`** como modo simples.
3. **Turbo mode:** tecla ou botão segurado + passar por cima = seleção; soltar = confirma. No ToolBox o "botão segurado" é o próprio botão lateral.
4. **Zona morta central** (50 px) = cancelar ou voltar ao pai; `rmbSelectsParent`.
5. **`angle` fixo por item** para memória muscular estável.
6. **Empurrar o menu para longe da borda + `warpMouse`**, com cuidado com escala (#1168).
7. **Temas declarativos** (json5 + CSS vars) e temas de som; `quickSelectKey` por item.
8. **Fallback em camadas**: o melhor backend disponível, com um banner que explica o que falta (`settingsWindowBanner`, `backend.ts:63-66`).

## 12. Armadilhas a evitar

- Janela em tela cheia que toma foco: quebra jogos (#1477), dispara animações (#1407) e gera offset multimonitor (#1360).
- Botão → atalho de teclado → app: modificadores presos, grab implícito na janela de baixo (#1563), bugs do Chromium (#1547).
- Script KWin carregado e descarregado **por abertura**: latência e o crash do dbus-broker (#855). Prefira script persistente + D-Bus.
- Plugin binário do KWin: quebra a cada versão e exige sudo.
- Portais: o token de restauração precisa ser persistido sem validações frágeis (#1607). O GlobalShortcuts v1 reabre diálogos (#1546).
- Electron: regressões fora do controle do projeto (38.2, 43). Em Rust nativo esse risco não existe.

## 13. Recomendação

**Inspirar (não forkar nem reusar código):** a stack (Electron/TS) é incompatível com o núcleo Rust do ToolBox. Vale portar **conceitos com atribuição** (MIT): esquema de menus e condições, algoritmo do gesture detector e valores padrão, formato de tema. O plugin `kwin-integration` deve ser **descartado** como dependência; o fallback via KWin script serve de **inspiração**.

## Perguntas em aberto

- O KWin 6.8 permite que um cliente comum use `org_kde_plasma_surface.set_position`/`open_under_cursor`? (spike)
- Uma layer-shell `overlay` com `keyboard_interactivity=none` recebe `wl_pointer.enter` quando o botão físico está engolido pelo grab evdev? Hipótese: sim, porque o clone uinput continua enviando movimento; precisa de teste.
- Um KWin script persistente com `cursorPosChanged` tem latência e CPU aceitáveis a 144 Hz?

## Referências

- https://github.com/kando-menu/kando (HEAD `a4f3886`): `src/main/backends/linux/kde/wayland/{backend,fallback}.ts`, `src/main/menu-window.ts`, `src/common/settings-schemata/{menu-settings-v2,general-settings-v1}.ts`, `src/menu-renderer/input-methods/gesture-detector.ts`, `assets/menu-themes/default/theme.json5`, `src/main/backends/linux/wlroots/native/protocols/`
- https://github.com/kando-menu/kwin-integration (`src/main.cpp`, `src/input/PointerInput.cpp`, `src/dbus/KandoIntegrationAdaptor.cpp`, README)
- Tutorial: https://kando.menu/input-remapper-tutorial/ (discussão https://github.com/orgs/kando-menu/discussions/1183); Input Remapper: https://github.com/sezanzeb/input-remapper; lista de ferramentas: https://kando.menu/opening-menus/
- Issues: #433, #855, #1168, #1360, #1407, #1412, #1477, #1514, #1516, #1520, #1527, #1530, #1546, #1547, #1563, #1607, #1616; PRs #1427, #1608, #1615
- Pedido de portal para janela focada e ponteiro: https://github.com/flatpak/xdg-desktop-portal/issues/304 (citado em `backend.ts:28-31`)
