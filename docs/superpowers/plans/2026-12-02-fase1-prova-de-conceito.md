# Fase 1 — Prova de conceito do ToolBox

**Objetivo:** um daemon `toolboxd` que, no KDE Plasma 6.8 Wayland, (1) preserva voltar/avançar no clique curto, (2) abre o menu radial sob o cursor ao segurar voltar (arrastar e soltar escolhe), (3) faz push-to-talk no Handy ao segurar avançar, e (4) executa ações básicas, com medições de desempenho.

**Base:** `docs/research/00-decisoes.md` (D1–D11) e os spikes `research/spikes/{input-grab,overlay,kwin}`, todos validados nesta máquina.

**Gates de toda tarefa:** `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. Regras gerais em `AGENTS.md`.

## Arquitetura (threads + canais, sem Tokio)

```text
 input (evdev grab + uinput)  ──LongStart/LongEnd──▶
 overlay (layer-shell)        ──Menu(Selected/Cancelled)──▶   laço principal (toolboxd)
 kwin (D-Bus)                 ──ActiveWindow──▶                 decide e chama:
 ipc (socket Unix 0600)       ──Ctl──▶                          overlay.open/release/close
                                                                handy.toggle/cancel
                                                                actions.run · input.set_enabled
```

Todos enviam `toolbox_core::DaemonEvent` por um único `std::sync::mpsc::Sender`.

## Interfaces fixadas (`crates/toolbox-linux`)

Cada módulo é dono de um arquivo e expõe só isto (detalhes internos livres):

```rust
// input.rs (Task 3)
pub struct InputHandle;  // solta o grab no Drop
impl InputHandle {
    pub fn spawn(cfg: &toolbox_core::config::InputConfig, tx: Sender<DaemonEvent>) -> io::Result<Self>;
    pub fn set_enabled(&self, enabled: bool); // false = laterais passam direto
    pub fn set_threshold_ms(&self, ms: u32);
    /// `false` = o botão passa direto, sem gesto (papel `Disabled`). Aprovado pelo orquestrador.
    pub fn set_long_press(&self, button: SideButton, enabled: bool);
    pub fn shutdown(self);
}
// keyboard.rs (Task 3)
pub trait KeySink: Send { fn send_combo(&self, combo: &str) -> io::Result<()>; }
pub struct VirtualKeyboard; // uinput; implementa KeySink; NUNCA lê teclados reais
// overlay.rs (Task 5)
pub enum OpenMode { HeldButton, Click }
pub struct OverlayHandle;
impl OverlayHandle {
    pub fn spawn(tx: Sender<DaemonEvent>) -> io::Result<Self>;
    pub fn open(&self, menu: toolbox_core::Menu, mode: OpenMode);
    pub fn release_held(&self); // LongEnd do botão que abriu: seleciona o item sob o ponteiro
    pub fn close(&self);
}
// kwin.rs (Task 6)
pub struct KwinHandle; // descarrega o script no Drop
impl KwinHandle { pub fn spawn(tx: Sender<DaemonEvent>) -> io::Result<Self>; }
// handy.rs (Task 7)
pub struct Handy;
impl Handy {
    pub fn new(binary: String) -> Self;
    pub fn toggle(&mut self, mode: DictationMode) -> io::Result<()>;
    pub fn cancel(&mut self) -> io::Result<()>;
    pub fn is_recording(&self) -> bool; // estado presumido (o CLI não informa)
}
// actions.rs (Task 7)
pub fn run(action: &Action, keys: &dyn KeySink, handy: &mut Handy) -> io::Result<()>;
```

Geometria e desenho ficam em `crates/toolbox-radial` (Task 4), sem dependência de SO:

```rust
pub struct RadialLayout { /* centro, raio interno/externo, n fatias */ }
pub fn layout(n_items: usize, scale: f32) -> RadialLayout;
pub fn hit(layout: &RadialLayout, dx: f32, dy: f32) -> Hit; // Hit::Center | Hit::Item(i) | Hit::Outside
pub fn render(pixmap: &mut tiny_skia::PixmapMut, layout: &RadialLayout, labels: &[&str], hovered: Option<usize>, t_anim: f32);
```

## Distribuição

| Task | Quem | Paralelo com |
|---|---|---|
| 1 | Claude Code 1 (orquestrador) | — |
| 2, 3 | Claude Code 2 (autor do spike 07) | 4, 5, 6, 7 |
| 4, 5 | Codex 2 (autor do spike 08) | 2, 3, 6, 7 |
| 6, 7 | Codex (autor do spike 09 e do relatório 04) | 2, 3, 4, 5 |
| 8, 9 | Claude Code 1 | depois de 2–7 |

---

### Task 1: Esqueleto do workspace e contratos

Cria o workspace Cargo, as licenças, o `AGENTS.md` e os tipos compartilhados do `toolbox-core`.

**Files:**
- Create: `Cargo.toml`, `clippy.toml`, `AGENTS.md`, `LICENSE-MIT`, `LICENSE-APACHE`, `.gitignore`
- Create: `crates/toolbox-core/src/{lib,event,action,menu,config,gesture}.rs`
- Create: `crates/toolbox-linux/src/{lib,input,keyboard,overlay,kwin,handy,actions}.rs` (stubs)
- Create: `docs/research/00-decisoes.md`
- Test: `crates/toolbox-core/src/{action,menu,config}.rs`

- [x] **Step 1: Workspace com 4 membros e dependências fixadas**
- [x] **Step 2: Tipos `DaemonEvent`, `Action`, `Menu`, `Config` com validação e testes**
- [x] **Step 3: Stubs dos módulos Linux com as interfaces acima**
- [x] **Step 4: Gates verdes**
- [x] **Step 5: Commit** — `git commit -m "chore: esqueleto do workspace, contratos do núcleo e decisões da Fase 0"`

### Task 2: Máquina de gestos no núcleo

Porta a máquina de estados curto/longo do spike 07 para `toolbox-core::gesture`, pura e testada.

**Files:**
- Modify: `crates/toolbox-core/src/gesture.rs`
- Test: `crates/toolbox-core/src/gesture.rs`

- [x] **Step 1: Portar `research/spikes/input-grab/src/sm.rs` usando `SideButton` do core**
- [x] **Step 2: Saídas: repassar curto (press+release), `LongStart`, `LongEnd`, `next_deadline()`**
- [x] **Step 3: Testes: curto, longo, dois botões, release perdido/resync, troca de limiar, botão desabilitado (`ButtonRole::Disabled` passa direto)**
- [x] **Step 4: Gates verdes**
- [x] **Step 5: Commit** — `git commit -m "feat(core): máquina de gestos curto/longo dos botões laterais"`

### Task 3: Captura evdev/uinput e teclado virtual

Implementa `InputHandle` e `VirtualKeyboard` no `toolbox-linux`, a partir do spike 07, com watchdog.

**Files:**
- Modify: `crates/toolbox-linux/src/input.rs`, `crates/toolbox-linux/src/keyboard.rs`, `crates/toolbox-linux/Cargo.toml`
- Create: `crates/toolbox-linux/src/sys.rs` (ioctls)
- Test: `crates/toolbox-linux/src/input.rs` (filtro de dispositivos, tradução de eventos)

- [x] **Step 1: Portar descoberta de dispositivo, clone uinput, grab e repasse (spike 07)**
- [x] **Step 2: Usar `toolbox_core::gesture`; enviar `LongStart`/`LongEnd` pelo canal**
- [x] **Step 3: `set_enabled`/`set_threshold_ms` por canal de controle (eventfd/pipe), sem polling**
- [x] **Step 4: Watchdog: laço sem resposta por 250 ms solta o grab; `SIGINT`/`SIGTERM`/panic/Drop soltam o grab**
- [x] **Step 5: Hotplug mínimo: mouse removido → `IntegrationError`, solta e tenta de novo quando voltar (inotify em `/dev/input`)**
- [x] **Step 6: `VirtualKeyboard` uinput com `send_combo("ctrl+v")`, só escrita**
- [x] **Step 7: Gates verdes + execução curta ao vivo com `--duration` documentada**
- [x] **Step 8: Commit** — `git commit -m "feat(linux): captura dos botões laterais com grab evdev, clone uinput e watchdog"`

### Task 4: Geometria e desenho do menu radial

Cria `toolbox-radial`: layout, seleção por direção (marking menu) e desenho com tiny-skia.

**Files:**
- Modify: `crates/toolbox-radial/src/lib.rs`, `crates/toolbox-radial/Cargo.toml`
- Test: `crates/toolbox-radial/src/lib.rs`

- [x] **Step 1: `layout` e `hit` com zona morta central, fatias iguais, item 0 no topo, sentido horário**
- [x] **Step 2: Seleção por direção: fora do anel continua escolhendo pela direção (marking menu)**
- [x] **Step 3: `render` com anel, destaque da fatia, rótulos (fonte embutida leve ou glifos simples) e animação de abertura de 120 ms**
- [x] **Step 4: Testes de `hit` (8 direções, zona morta, n = 2..8) e um teste de render que confere pixels-chave**
- [x] **Step 5: Gates verdes**
- [x] **Step 6: Commit** — `git commit -m "feat(radial): geometria, seleção por direção e desenho do menu"`

### Task 5: Overlay layer-shell do menu

Implementa `OverlayHandle` a partir do spike 08: surface nova a cada abertura, posição pelo `wl_pointer.enter`.

**Files:**
- Modify: `crates/toolbox-linux/src/overlay.rs`, `crates/toolbox-linux/Cargo.toml`
- Test: `crates/toolbox-linux/src/overlay.rs` (máquina de estados do overlay)

- [x] **Step 1: Thread Wayland própria; recebe comandos por canal + fd acordável; nada roda com o menu fechado**
- [x] **Step 2: `open`: cria surface overlay cobrindo a saída sob o ponteiro, buffer transparente, centro no `enter`**
- [x] **Step 3: `HeldButton`: segue o ponteiro; `release_held` escolhe o item por direção; soltar no centro muda para `Click`**
- [x] **Step 4: `Click`: clique esquerdo escolhe, direito ou clique fora cancela; envia `DaemonEvent::Menu`**
- [x] **Step 5: Submenu: escolher um item com `items` reabre o anel no ponto atual com os filhos**
- [x] **Step 6: Destruir a surface ao fechar; medir tempo até o 1º frame e RSS fechado**
- [x] **Step 7: Gates verdes**
- [x] **Step 8: Commit** — `git commit -m "feat(linux): overlay layer-shell do menu radial sem roubar foco"`

Validação das Tasks 4/5 nesta worktree (`fase1/menu`):
- Fonte: Fira Sans Regular OFL-1.1, subconjunto Latin-1 + reticências de 49.832 bytes, renomeado ToolBox Labels, com licença completa no `lib.rs`. `fontdue` entrega bitmap diretamente para o tile tiny-skia; dispensa fontes do sistema e um adaptador de outlines. Rótulos de 14 px em até três linhas, com largura limitada. Ícones adiados.
- Exemplo no próprio arquivo atribuído: `timeout 20 cargo run --release -p toolbox-linux --features overlay-example --example overlay -- --duration 1` (três aberturas automáticas, sem daemon e sem grab). Exit 0 no KWin Wayland, num dos monitores.
- Medido via `wp_presentation`, da chamada pública `open` até apresentação: primeiro buffer transparente 15,021 / 19,400 / 17,142 ms; primeiro anel 28,910 / 26,345 / 24,086 ms. RSS fechado 5.376 / 5.960 / 5.960 KiB, 300 ms após fechamento. A thread fica em `poll(-1)` com fd acordável quando fechada, sem timers ou callbacks de desenho.
- Outra rodada de três aberturas de 2 s: anel 22,248 / 26,905 / 24,693 ms; RSS fechado 5.320–5.904 KiB. A instrumentação continua pedindo feedback até um buffer do anel ser realmente apresentado, inclusive se o compositor descartar um anterior.
- Testes puros: quatro no radial e seis na máquina do overlay (HeldButton distante, centro→Click, release antes do enter, fora/direito, submenu/caminho e release em Click). Os três gates na raiz passaram; 18 testes do workspace. Clippy/test também passaram com a feature do exemplo (seis testes repetidos no binário do exemplo).
- Falha de integração exercitada: `WAYLAND_DISPLAY=toolbox-test-absent timeout 5 target/release/examples/overlay --duration 1` retorna exit 1 com `IntegrationError` e `Could not find wayland compositor`, sem panic.
- Pendentes de integração: mouse realmente agarrado pelo módulo de input, cliques físicos/submenus com o usuário, escala fracionária/mista real e medição visual de foco no daemon completo (Task 9). Nenhuma configuração do KDE/sistema foi alterada; nenhum teclado foi aberto para leitura. Anel perto da borda pode ficar cortado.
- Cargo.lock da raiz é reservado à consolidação do orquestrador: Cargo o regenerou nos gates e ele foi restaurado, sem inclusão nestes commits. As novas dependências estão nos manifests dos crates atribuídos.

### Task 6: Ponte KWin

Implementa `KwinHandle` a partir do spike 09: script persistente que publica a janela ativa.

**Files:**
- Modify: `crates/toolbox-linux/src/kwin.rs`, `crates/toolbox-linux/Cargo.toml`
- Create: `crates/toolbox-linux/src/kwin_script.js`
- Test: `crates/toolbox-linux/src/kwin.rs` (parsing das mensagens)

- [x] **Step 1: Nome D-Bus próprio com `DoNotQueue` + PrimaryOwner antes de carregar o script**
- [x] **Step 2: Script persistente envia `ActiveWindow` (app_id, pid, fullscreen, saída) em mudança de foco e de tela cheia**
- [x] **Step 3: Descarregar o script no Drop; guardião para SIGKILL (como no spike)**
- [x] **Step 4: Gates verdes**
- [x] **Step 5: Commit** — `git commit -m "feat(linux): ponte KWin com janela ativa e tela cheia"`

### Task 7: Ações e Handy

Implementa `actions::run` e `Handy` com push-to-talk simulado e serialização das chamadas.

**Files:**
- Modify: `crates/toolbox-linux/src/actions.rs`, `crates/toolbox-linux/src/handy.rs`
- Test: `crates/toolbox-linux/src/handy.rs`, `crates/toolbox-linux/src/actions.rs`

- [x] **Step 1: `Handy::toggle`/`cancel` chamando o CLI com argv, timeout curto, sem shell; estado presumido**
- [x] **Step 2: Iniciar o Handy (`--start-hidden`) se não estiver rodando; detectar binário ausente**
- [x] **Step 3: `actions::run`: launch (sem shell, desanexado), open_url/open_path (`xdg-open`), keys (`KeySink`), dictation, dictation_cancel**
- [x] **Step 4: Testes com binário falso (script em diretório temporário) registrando os argv recebidos**
- [x] **Step 5: Gates verdes**
- [x] **Step 6: Commit** — `git commit -m "feat(linux): executor de ações e integração com o Handy"`

### Task 8: Daemon toolboxd

Liga todas as peças no laço principal, com IPC local e logs.

**Files:**
- Modify: `apps/toolboxd/src/main.rs`, `apps/toolboxd/Cargo.toml`
- Create: `apps/toolboxd/src/ipc.rs`
- Create: `packaging/linux/toolboxd.service`

- [x] **Step 1: Carregar `~/.config/toolbox/config.toml` (padrão se ausente) e iniciar as threads**
- [x] **Step 2: Laço: back longo → `overlay.open(HeldButton)`; LongEnd → `release_held`; forward longo → `handy.toggle`; LongEnd → `handy.toggle`**
- [x] **Step 3: `ActiveWindow` em tela cheia ou em `excluded_apps` → `input.set_enabled(false)`**
- [x] **Step 4: IPC: socket 0600 em `$XDG_RUNTIME_DIR/toolbox.sock`; `toolboxd ctl pause|resume|toggle|menu|reload|quit`**
- [x] **Step 5: Logs `tracing` sem conteúdo sensível; unidade systemd de usuário (não ativada)**
- [x] **Step 6: Gates verdes**
- [x] **Step 7: Commit** — `git commit -m "feat(daemon): toolboxd liga captura, menu, KWin, Handy e IPC"`

### Task 9 [ANÁLISE]: Validação ao vivo e medições

Testa o fluxo completo com o usuário no Plasma e registra os números.

**Files:**
- Create: `docs/research/10-fase1-validacao.md`

- [x] **Step 1: Roteiro: curto/longo nos dois botões, menu em cada monitor, submenu, cancelamento, ditado em 3 apps (navegador, Konsole, editor)**
- [x] **Step 2: Medir RSS/CPU em repouso do toolboxd e do Handy (modelo frio e quente), tempo até o 1º frame, latência de repasse**
- [x] **Step 3: Registrar falhas e riscos que vão para a Fase 2**
- [x] **Step 4: Commit** — `git commit -m "docs: validação ao vivo e medições da Fase 1"`
