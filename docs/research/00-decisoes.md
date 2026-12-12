# 00 — Decisões técnicas da Fase 0

Data: 2026-12-02. Plataforma validada: CachyOS, KDE Plasma 6.8.3 (KWin 6.8.3) Wayland, Ryzen 5 5500, RX 6600, dois monitores 1080p a ~144 Hz.
Cada decisão aponta para a evidência nos relatórios 01–09 desta pasta. **Medido** = número obtido nesta máquina; **inferência** = ainda precisa de validação.

## Resumo

| # | Decisão | Evidência |
|---|---|---|
| D1 | Núcleo próprio em Rust. Não forkar o CursorPie nem o Kando | 01, 02 |
| D2 | Captura: `EVIOCGRAB` no evdev do mouse + clone uinput, ioctls via `libc` (sem crate evdev) | 03, 07 (medido) |
| D3 | Curto/longo: os laterais esperam; o resto passa na hora. Limiar padrão 250 ms | 03, 07 (medido) |
| D4 | Menu: wlr-layer-shell (camada overlay, teclado `none`) via smithay-client-toolkit, desenhado com tiny-skia em shm. Sem egui/wgpu na Fase 1 | 02, 08 (medido) |
| D5 | Posição do cursor e monitor: `wl_pointer.enter` da surface recém-criada. O KWin script fica como plano B | 08 (medido) |
| D6 | Integração com o KWin: um único script persistente, que envia eventos para o nosso nome D-Bus (zbus 5, blocking, sem Tokio) | 09 (medido) |
| D7 | Ditado: Handy externo, pelo CLI oficial (`--toggle-transcription`, `--toggle-post-process`, `--cancel`). Push-to-talk simulado com dois toggles | 04, verificado no binário 0.10.2 |
| D8 | IA de reescrita: na Fase 1 e no MVP, usar o pós-processamento do próprio Handy. Provedores próprios (trait) só na Fase 3 | 05 |
| D9 | Sem Tokio, Electron, webview ou polling. Threads + canais da std + `poll(2)` | 07, 08, 09 |
| D10 | Licença do ToolBox: MIT OR Apache-2.0. Trechos MIT do CursorPie e do Kando com atribuição; nada de código GPL (Input Remapper) | 01, 02, 03, decisão do usuário |
| D11 | Menu em marking menu: segurar voltar, arrastar na direção e soltar escolhe; soltar no centro deixa o menu aberto para clicar | 02, decisão do usuário |

## D1 — Núcleo próprio

- O CursorPie (MIT) tem ~160 mil linhas, oito semanas de vida e nenhum teste real no Plasma 6.8 (`WAYLAND_SUPPORT.md:3-4`). Também força XWayland para a janela e não sabe fazer curto e longo no mesmo botão (`src/config/sanitize.rs:181`). O fork herdaria escopo, dívida e a dependência de X11.
- O Kando (MIT) é Electron, não captura botões (#433) e no Linux a opção de não roubar foco está quebrada (#1477).
- O que se aproveita: o desenho do clone uinput, o filtro de dispositivos e o watchdog do CursorPie; o modelo de menus e os parâmetros de gesto do Kando.

## D2/D3 — Captura dos botões laterais (validado com o mouse real)

Spike `research/spikes/input-grab`, dependência única `libc`. Duas execuções ao vivo com o usuário (logs brutos não versionados; resumo em `07-spike-input.md`):

| Métrica | Execução 1 (45 s) | Execução 2 (60 s) |
|---|---|---|
| Latência de repasse do movimento, p50 / p99 | 18 µs / 60 µs | 21 µs / 65 µs |
| Disparo do longo além do limiar (máx.) | 0,34 ms | 0,11 ms |
| CPU do loop | 0,095% de um núcleo | 0,054% de um núcleo |
| RSS | 2,9 MiB | 2,9 MiB |
| SYN_DROPPED | 0 | 0 |
| Gestos | 20 curtos, 4 longos | 5 curtos, 1 longo |

- No navegador, voltar e avançar funcionaram no clique curto e não dispararam no longo, segundo o relato do usuário ("parece que deu certo").
- O clique curto chega ao app com um atraso igual ao tempo em que o botão ficou pressionado (68–160 ms nos testes), não com o limiar inteiro. É inevitável: o requisito pede para suprimir o botão original no longo (03, seção "Comparação").
- Segurança medida (07): SIGINT, SIGTERM, panic e fim de prazo soltam o grab na hora; SIGKILL solta em 18–52 ms (o kernel fecha o fd); uma segunda instância recebe EBUSY. **Pendente:** watchdog de travamento do loop.
- Permissão: regra udev `uaccess` instalada com autorização do usuário (`packaging/linux/70-toolbox.rules`), só para mouses e uinput. Teclados ficam fora. Nada roda como root.

## D4/D5 — Overlay do menu

Spike `research/spikes/overlay`, KWin 6.8.3 real (08):
- Layer-shell overlay + `keyboard_interactivity=none`: a janela ativa não mudou em 396 amostras, a surface não aparece na barra de tarefas e o teclado nunca recebe foco. **O "retornar o foco ao aplicativo anterior" sai de graça, porque o foco nunca sai.**
- Uma surface **nova**, cobrindo a saída, recebe `wl_pointer.enter` com a posição na hora em que aparece, no monitor do ponteiro. Remapear a **mesma** surface não gera um novo enter. Decisão: destruir e recriar a cada abertura.
- Primeiro anel apresentado em 19–23 ms (`wp_presentation`), dentro da meta de < 50 ms. RSS fechado: ~4,1 MiB destruindo a surface, contra 12–20 MiB mantendo-a. CPU com o menu fechado: zero ticks.
- Animação: frame callbacks a cada ~7 ms (144 Hz), desenho p50 de 1,6 ms com tiny-skia na CPU. Não há motivo para GPU na Fase 1.
- **Pendentes:** escala fracionária real, clique fora com o mouse físico, ESC (o teclado `none` não recebe teclas; na Fase 1, cancela-se com clique direito ou soltando no centro + clique fora), e a interação com o grab do evdev. A expectativa é que funcione, porque o movimento passa pelo clone e chega ao compositor normalmente.

## D6 — KWin

Spike `research/spikes/kwin` (09): o script persistente entrega mudanças de janela ativa (resourceClass, pid, fullScreen, saída) e consulta o cursor com p50 de 0,58 ms. Ele restaura o foco com `workspace.activeWindow` em 1,8 ms e é limpo por um processo guardião se o daemon morrer com SIGKILL. Usos: perfis por aplicativo, desligar os gestos em tela cheia ou jogos, e plano B da posição do cursor. Armadilha: usar `request_name_with_flags(DoNotQueue)` e exigir PrimaryOwner antes de carregar o script.

## D7 — Handy

- Handy 0.10.2 instalado (`handy-bin`, AUR). CLI confirmado: `--toggle-transcription`, `--toggle-post-process`, `--cancel`. Não há start, stop nem consulta de estado (04; `transcription_coordinator.rs:677-687` trata a entrada externa sempre como toggle).
- Push-to-talk simulado: no LONG_START do botão avançar chamamos o toggle; no LONG_END, outro toggle. A gravação só começa em T = 250 ms. Por isso, o ToolBox precisa indicar com clareza "pode falar" (Fase 1: o indicador do próprio Handy; Fase 2: o nosso).
- Riscos: sem estado consultável, uma chamada perdida inverte a sincronia. Mitigações: serializar as chamadas, `--cancel` como saída de emergência, e proposta upstream de start/stop/status.
- Modelo: Parakeet TDT 0.6B v3 (705 MB, pt, velocidade 0,96 na tabela do Handy). Pesos CC-BY-4.0. Descarregar após inatividade: opção do Handy, padrão 5 min.
- Inserção de texto no KDE: o Handy prefere `kwtype`, depois `dotool`/`ydotool`; nenhum está instalado. Validar na Fase 1. Plano B: o Handy só copia, e o ToolBox cola com Ctrl+V pelo próprio teclado virtual uinput.

## D8 — IA

- Sign in with ChatGPT: oficial, e cobre o app desktop pessoal reescrevendo texto com a cota Plus/Pro (termos de 04/11/2026). O DevKit é **não comercial**, então implementar o protocolo documentado em vez de embutir o DevKit. Fase 3.
- Claude por assinatura em app de terceiro: ambíguo. Usar API key ou nada.
- Local: Ollama com Qwen3 4B / Qwen2.5 7B são candidatos. A RX 6600 está fora da lista ROCm do Ollama, então avaliar Vulkan. Nenhum benchmark de qualidade pt-BR foi feito.
- O trait `RewriteProvider` e o prompt-base estão em `05-ia-assinaturas.md`.

## Riscos abertos

1. Sincronia do toggle do Handy (D7).
2. Inserção de texto do Handy no KDE (D7).
3. Escala fracionária e monitores com escalas diferentes (D4).
4. Watchdog do loop de input e reação a restart do KWin (D2, D6).
5. Mouses com várias interfaces evdev (o grab precisa pegar só o nó com BTN_SIDE/BTN_EXTRA).

## D12 — Modos de ditado pelo hook oficial do Handy (2026-12-03)

O Handy 0.10.2 executa `~/.local/share/com.pais.handy/hooks/transcription` com o texto no stdin e cola o stdout (README; tag v0.10.2). O ToolBox instala esse hook como link simbólico para o `toolboxd` (modo hook por `argv[0]`), que pede a reescrita ao daemon por um socket 0600 no modo escolhido pelo gesto ou pelo menu. Em qualquer falha, devolve o texto original. Assim o ToolBox não toca no clipboard nem na configuração do Handy. Provedores: `RewriteProvider` síncrono (Ollama nativo, OpenAI-compatível; SIWC na Fase 3), com HTTP bloqueante (`ureq`) e sem Tokio. Opções descartadas, com evidência: `docs/research/11-modos-de-ditado.md` §2.

## D13 — Estúdio: programa próprio, texto pelo stdin, cópia pela IPC (2026-12-05)

O Estúdio, a mega ferramenta de Texto, Dev e Dados inspirada no jellykit, é o binário `toolbox-studio`. Ele sai do mesmo pacote do `toolbox-settings`, que virou biblioteca com dois binários, para os dois dividirem os widgets e as paletas sem criar um crate novo. As ferramentas são funções puras em `toolbox_core::studio` (um `ToolSpec` por ferramenta e uma `Chain` de passos).

Na pílula, o daemon lê a seleção na thread das ferramentas de texto e inicia a janela com `systemd-run --user --scope`. Assim a janela não morre quando o daemon reinicia, e o texto chega **só pelo stdin**, nunca por argv nem por disco.

No Wayland, o que uma janela copia morre com ela. Por isso o "Copiar" manda o texto ao daemon pela IPC (`studio-copy <n>` + n bytes, até 2 MiB, socket 0600), e o monitor de clipboard mantém a oferta. Sem daemon, a janela copia sozinha e avisa.

Do jellykit só se copia o comportamento: o site não tem licença, e as anotações estão em `docs/research/estudio/jellykit-leva1.md`. Spec: `docs/superpowers/specs/2026-12-04-estudio-leva1-design.md`.

D14 — Estúdio em tela cheia transparente com eframe, validada pelo usuário no KWin (2026-12-05): cobre o painel e preserva o desktop sob o véu; layer-shell exigiria integrar egui/EGL manualmente e novas dependências para o mesmo efeito visual (spec: `docs/superpowers/specs/2026-12-05-estudio-sobreposicao-design.md`).
