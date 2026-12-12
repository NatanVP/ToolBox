# 01 — CursorPie (sebastvnd/cursorpie)

Fase 0 do ToolBox, só pesquisa. Data: 2026-12-02. Clone: `research/repos/cursorpie` (`git clone --depth 200`, HEAD `e68b6e4`, 2026-12-01).
Análise **estática**: `cargo`/`rustc` não estão instalados, nada foi compilado nem executado.
Legenda: **[verificado]** = lido no código, docs ou GitHub; **[inferência]** = conclusão minha, não testada.

## Resumo executivo

- O CursorPie é um menu radial em **Rust + egui/eframe 0.36**, sob licença **MIT**. O projeto é grande, com cerca de **160 mil linhas de Rust**, e muito novo: o primeiro commit é de 2026-10-09. Ele cobre macOS, Windows, Linux X11 e, em nível **experimental**, Linux Wayland.
- No Wayland, a captura do botão funciona assim: o programa faz **`EVIOCGRAB` no evdev do mouse físico** e repassa tudo o que não consome para um **clone uinput** desse mouse. Isso exige uma regra udev (`TAG+="uaccess"` em `/dev/uinput` e nos mouses). É exatamente o mecanismo de que o ToolBox precisa.
- A janela do menu **não é nativa Wayland**: é uma janela X11 via **XWayland**, com o backend x11 forçado no winit. Para saber a posição do ponteiro e as janelas, ele usa um **KWin script gerado em tempo de execução**, carregado por D-Bus (`org.kde.kwin.Scripting`).
- Pela documentação do próprio projeto, **nada do caminho Wayland foi executado num Plasma 6.8 real** (`docs/developer/WAYLAND_SUPPORT.md:3-4,60-63`). Os 10 spikes de validação (SW1–SW10) estão em aberto.
- O modelo de botões **não bate com o ToolBox**. O gatilho do pie só aceita os botões 2, 5, 6 e 7 (`src/config/sanitize.rs:181`). Voltar e avançar (3 e 4) ficam reservados a "modos" de ação imediata, sem a lógica "clique curto mantém a ação original, longo abre o menu".
- **Recomendação: não forkar. O melhor é escrever um núcleo próprio e se inspirar nele, copiando trechos pontuais (MIT, com atribuição):** o codec e o clone uinput, o filtro de mouses, o watchdog/fail-open, o script KWin e o mapa de coordenadas XWayland↔KWin. O fork não compensa por quatro motivos: o tamanho, o escopo bem maior que o nosso (flows, painéis, extensão de navegador, "smart pie", updater), o estado não validado no Wayland e a dependência de XWayland para a janela.

## 1. Identidade, licença e atividade

| Item | Valor | Evidência |
|---|---|---|
| Licença | **MIT**, "Copyright (c) 2026 Sebastvnd". O crate `diag` também é MIT | `LICENSE`, `Cargo.toml:7`, `diag/Cargo.toml` |
| Licenças de assets | Inter (OFL), Phosphor e Isometra têm arquivos próprios | `assets/fonts/LICENSE-*.txt` |
| Versão | 0.10.2, edition 2024, MSRV 1.90 | `Cargo.toml:3-5` |
| Tamanho | 96 MB de clone (gifs e site junto); ~160.7k linhas `.rs` em `src/`+`tools/`+`diag/`; 1942 `#[test]`; 244 blocos `unsafe {` | `wc -l`, `grep -c` |
| Workspace | `cursorpie` (app), `tools` (CLI de dev: ci, bump, kanban, user…) e `diag` (log JSON sem dependências) | `Cargo.toml` `[workspace] members` |
| Popularidade | 17 estrelas, 2 forks; criado em 2026-10-09; último push em 2026-12-01 | `gh repo view` |
| Commits | 126 no histórico raso. Autores: ErnobaCreativeTools (90), sebastvnd (22+7+6) e 1 commit de autor "Claude" (`eb8b1e3`, "Add Linux support for X11 sessions") | `git shortlog -sn` |
| Issues | Só 3, todas fechadas: #7 (spaces com 2 monitores, macOS), #8 (lag no macOS), #10 (AppImage). Nenhuma issue de Wayland/KDE, o que é coerente com "não testado" | `gh issue list` |
| PRs | #1–#6 e #9, todos merged. O #4 trouxe detecção por mouse e botões extras | `gh pr list` |

**Observação de qualidade [inferência]:** o ritmo é intenso (cerca de 160k linhas em 8 semanas) e a documentação é muito extensa e bem estruturada. Ela marca cada afirmação com [src], [code] ou [assume], e o commit `eb8b1e3` é de autoria "Claude". Tudo isso sugere desenvolvimento fortemente assistido por IA. O código tem bons sinais (testes puros, fixtures, CI em 3 sistemas). O risco está no outro lado: há muito código escrito "sem compilador" e "sem rodar" (`WAYLAND_SUPPORT.md:94`, "not run, not compiled where it was written").

## 2. Árvore e dependências (Cargo.toml)

- **UI:** `eframe 0.36` (no Linux: `default-features = false`, features `accesskit, default_fonts, glow, x11`) e `egui_extras` (svg). O renderer é **glow/OpenGL**, e o comentário diz para nunca ativar `wgpu` no Linux nem no Windows (`Cargo.toml`, bloco `target.'cfg(target_os = "linux")'`).
- **Opcional `liquid-glass`** (padrão): `rust-glass 0.2`, que puxa `wgpu` para renderizar o "vidro" fora da tela, numa thread separada.
- **Linux:** `winit 0.30` (só para o trait `EventLoopBuilderExtX11`) e `zbus 5` (blocking + async-io, sem tokio) para KWin, logind e GNOME.
- **Geral:** `serde`/`serde_json`, `image 0.25` (vários codecs), `tiff`, `raw-window-handle`.
- **Não usa** `rdev`, `evdev` (crate) nem `input-linux`. As ioctls de evdev/uinput são escritas à mão (`src/platform/linux/evdev_io.rs`, `uinput.rs`), assim como a ligação com xlib (`src/platform/linux/xlib.rs`).
- Módulos relevantes: `src/tap/` (máquina de gestos: `trigger.rs`, `side_buttons.rs`, `gesture.rs`, `wayland.rs`, `linux.rs`), `src/platform/linux/` (backend, x11, evdev, uinput, inputdev, wayland/{kwin,bus,coords,hyprland,sway,gnome,logind}) e `src/ui/pie/` (desenho).

## 3. Renderização do menu

- É **uma única janela eframe persistente**. Ela fica "estacionada" fora da tela (`PARK = -8000.0`, `src/ui/app/standby.rs:47,164`) e é reposicionada a cada abertura, sem ser recriada.
- Atributos: `with_active(false)` e `with_taskbar(false)` (`src/lib.rs:184,188`). A cada exibição: `InnerSize`, `Decorations(false)`, `MousePassthrough`, `WindowLevel::AlwaysOnTop` e `OuterPosition` (`src/ui/app/windows.rs:209-219`). O posicionamento é reenviado e conferido quando o WM pode recentralizar (`windows.rs:228-234`).
- **No Linux força X11 mesmo em sessão Wayland.** `event_loop_builder_hook` chama `builder.with_x11()` sempre que `DISPLAY` existe (`src/platform/linux/backend.rs:1135-1145`). O motivo está explicado no `Cargo.toml`: o accesskit ativa `winit/wayland`, e no Wayland o winit não posiciona janelas nem as mantém no topo.
- **Não usa override-redirect nem layer-shell.** É uma janela X11 normal, com always-on-top e entrada de mouse passante. O layer-shell nativo (milestone W3) está "not started" (`WAYLAND_SUPPORT.md:117`).
- A posição sob o cursor no XWayland usa uma conversão linear entre a saída do KWin e o monitor X correspondente, para funcionar com escala fracionária e mista (`src/platform/linux/wayland/coords.rs`, `to_window_point`). Os docs dizem que isso **não foi medido** (SW1).

## 4. Captura dos botões, clique curto vs longo, gestos

### X11
Grab passivo XInput2 e XTest para reinjetar (`src/platform/linux/x11.rs`, `src/tap/linux.rs`). Só o botão do meio pode ser gatilho no X11 (`docs/user/known-issues.md:108`).

### Wayland [verificado no código, **não executado** pelo autor]
- Ele faz `EVIOCGRAB` no `/dev/input/eventN` de cada mouse elegível e cria um **clone uinput** com nome, IDs, todos os botões e eixos REL (inclusive hi-res e roda horizontal). O resultado é `Verdict::Keep`, que escreve no clone, ou `Drop`, que engole o evento (`src/tap/wayland.rs:1-5`, `src/platform/linux/uinput.rs`).
- Filtro de dispositivo: precisa ter REL X/Y e botões esquerdo e do meio, sem eixos absolutos, e nunca pode ser um `/devices/virtual/`, o que evita ler o próprio clone (`src/platform/linux/inputdev.rs`, `parse_mouse_nodes`).
- Segurança: o clone "assenta" por 400 ms antes do grab (`CLONE_SETTLE`, `wayland.rs:71`). Um watchdog solta todos os grabs se o loop ficar 250 ms em silêncio (`STALL`, `wayland.rs:75`). Também solta tudo na tela de bloqueio, em troca de VT ou de seat (`platform/linux/wayland/logind.rs`). Há tratamento de `SYN_DROPPED` (`wayland.rs:170`) e hotplug com rescan a cada 1 s.
- O teclado **nunca é aberto**. Atalhos são enviados por um teclado virtual uinput (`platform/linux/wayland/mod.rs`).
- Regra udev do pacote (`packaging/linux/70-cursorpie.rules`): `uaccess` para `uinput`, `ID_INPUT_MOUSE` e `ID_INPUT_TOUCHPAD`.

### Clique curto vs longo e gestos
- Constantes: `pie_hold_ms` = 150 ms por padrão, `DRAG_TOLERANCE` = 6 pt e `FLICK_DISTANCE` = 14 pt (`src/tap/mod.rs:119-121`, `src/tap/trigger.rs:252-270`).
- Se o gatilho é solto antes do tempo de hold, o clique é reenviado ao app. Se vira arrasto, o "drag hand-back" devolve press + motion. Com o pie aberto vale o "flick": mover na direção da fatia e soltar. Soltar no centro cancela. Segurar mais tempo abre Settings (`settings_hold_ms`).
- **Botões laterais (voltar/avançar)** são tratados em `src/tap/side_buttons.rs`: enviam a ação do "modo" ativo do perfil ou passam adiante. Não há long-press para abrir menu neles. O sanitizador força `trigger_button ∈ {2,5,6,7}` e cai para 2 (meio) em qualquer outro valor (`src/config/sanitize.rs:181-183`, teste em `:450-457`). Voltar e avançar são `BACK = 3` e `FORWARD = 4` (`src/mouse.rs:34-36`).
  → Para o ToolBox (longo em "voltar" abre o pie, longo em "avançar" chama o ditado), **a máquina de estados precisaria ser alterada**.

### Posicionamento no cursor, perfis por app
- No Wayland/KDE, o pressionamento pede o ponteiro ao KWin e espera no máximo 25 ms (`kwin::sample_pointer`, `WAYLAND_SUPPORT.md:82`). O KWin script lê `workspace.cursorPos`, `stackingOrder` e `activeWindow` e envia por `callDBus`. Ele também registra um atalho interno para "sync" (`src/platform/linux/wayland/kwin.rs:106-198`). O script é carregado a partir de `$XDG_RUNTIME_DIR` sem tocar em `kwinrc` (decisão D4).
- Perfis por app usam `desktopFileName`/`resourceClass` normalizados como id de desktop-entry. O hit test é puro (`platform/linux/toplevels.rs`). Há adaptadores para KDE, Hyprland (socket), Sway (sem ponteiro) e GNOME (extensão); **nenhum foi executado em máquina real** (`docs/user/linux.md`, "None of these adapters has been run").

## 5. Plataformas e o que realmente funciona no Wayland/KDE

| Plataforma | Status declarado | Evidência |
|---|---|---|
| macOS 11+ | Supported | `README.md` (tabela) |
| Windows 10/11 | Supported · stable | idem |
| Linux X11 | Pre-stable, sem tray | `docs/user/linux.md` |
| Linux Wayland (Plasma 6.8+) | **Experimental: "written and unit tested, but not yet run on real Plasma"** | `docs/user/linux.md`, `docs/user/known-issues.md:134-148`, `WAYLAND_SUPPORT.md:60-63` |

Pendências declaradas no Wayland: os spikes SW1–SW10, injeção de falhas (kill -9, travamento, desconexão), latência e CPU a 1000/8000 Hz, preservação da aceleração por dispositivo no clone (SW2), vazamento de hover para o app embaixo do pie (SW5), animação e foco da janela XWayland e um teclado de atalho que **não existe no Wayland** (`WAYLAND_SUPPORT.md:105-122`).

O único commit pós-Wayland com correção de comportamento é `f79f7db` ("Fix wayland black box and false position on trackpad", 2026-11-15). Ele indica que alguém rodou pelo menos uma parte no Wayland, mas o status nos docs não mudou **[inferência]**.

## 6. Riscos para o ToolBox

1. **Mouse "morto":** um grab sem forwarding deixa o usuário sem mouse. O projeto mitiga com watchdog e fail-open, mas sem medição (SW9 aberto).
2. **Permissão de sistema:** uma regra udev em `/etc/udev/rules.d` exige sudo. **Isso precisa de autorização explícita do usuário**, e nesta fase não foi feito nada.
3. **Aceleração e configurações do mouse** podem não valer no clone uinput (SW2).
4. **XWayland como dependência da UI:** posição com escala fracionária, foco e animações do KWin não estão verificados.
5. **Manutenção:** um mantenedor principal, projeto de 8 semanas, escopo crescendo (flows, painéis, browser bridge, smart pie, updater). O fork herdaria todo esse peso.
6. **Conflito de mecanismo com o Handy e outras ferramentas:** dois programas não podem fazer `EVIOCGRAB` no mesmo nó **[inferência]**. Se o Input Remapper ou outro programa já agarrar o mouse, há conflito.

## 7. Veredito: fork, reaproveitar ou núcleo próprio?

**Núcleo próprio, inspirado no CursorPie, reaproveitando componentes pequenos com atribuição MIT.**

| Componente | Decisão | Motivo |
|---|---|---|
| `uinput.rs` + `evdev_io.rs` (ioctls, clone, codec) | **Reusar ou adaptar** (MIT) | É o núcleo exato de que o ToolBox precisa, tem testes de fixture e não tem dependências pesadas |
| `inputdev.rs` (filtro de mouses, ignorar `/devices/virtual/`) | **Reusar ou adaptar** | Evita loop com o próprio clone e com o ydotool |
| Loop `tap/wayland.rs` (watchdog 250 ms, settle 400 ms, logind, SYN_DROPPED) | **Inspirar** | A estrutura é ótima, mas está acoplada à máquina de estados deles |
| KWin script + `bus.rs` (cursorPos, stackingOrder, activeWindow) | **Inspirar** | É curto e o ToolBox escreverá o seu próprio |
| `coords.rs` (XWayland↔KWin com escala mista) | **Inspirar** | Só serve se o ToolBox também usar XWayland |
| Máquina de gestos (`tap/trigger.rs`, `side_buttons.rs`) | **Descartar** | O modelo de botões é incompatível (lateral não é gatilho de hold) |
| Janela eframe via XWayland | **Descartar como alvo final** | O ToolBox deve avaliar layer-shell nativo (ver relatório 02, seção 8) |
| Flows, painéis, browser extension, smart, updater, liquid-glass | **Descartar** | Fora do escopo |

## 8. Perguntas em aberto

- O caminho evdev+uinput do CursorPie funciona hoje num Plasma 6.8 real? Só dá para responder com compilação e um teste manual, que precisa da regra udev, portanto de autorização.
- Os IDs de vendor/product do clone fazem o KDE aplicar a mesma aceleração (SW2)?
- O Input Remapper (se instalado) e um grab do ToolBox podem coexistir?

## Referências

- Repositório: https://github.com/sebastvnd/cursorpie (HEAD `e68b6e4`)
- `docs/developer/WAYLAND_SUPPORT.md`, `docs/developer/LINUX_MIGRATION.md`, `docs/user/linux.md`, `docs/user/known-issues.md`
- `packaging/linux/70-cursorpie.rules`
- Commits: `d80f4a6` (Wayland supported, 2026-11-07), `a3eec65`, `f79f7db`, `0157f1a` (Hyprland), `eb8b1e3` (Linux X11)
- Issues #7, #8, #10; PRs #1–#6, #9
- winit e Wayland (sem posição nem always-on-top): https://docs.rs/winit/latest/winit/window/struct.Window.html, https://github.com/rust-windowing/winit/issues/806 (citados pelo projeto; não verifiquei diretamente)
