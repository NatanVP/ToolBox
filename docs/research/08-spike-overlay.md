# Spike 08 — overlay radial no KDE Wayland

Executado em **02/12/2026** em `research/spikes/overlay/`, projeto Cargo standalone, sem workspace na raiz. Foram lidos antes [01-cursorpie.md](01-cursorpie.md) e [02-kando.md](02-kando.md). Esta entrega é descartável, não código do produto.

## Resumo e recomendação

**Aprovar layer-shell nativo, camada Overlay e teclado None como caminho principal.** No ambiente testado foi possível abrir uma superfície transparente, receber coordenadas locais do ponteiro e desenhar um anel de oito fatias sem alterar a janela ativa. Não foi necessário XWayland, egui, wgpu ou plugin binário KWin.

**Para a próxima implementação, preferir inicialmente destruir/recriar a surface**, com primeiro buffer transparente e região de entrada total, obtendo `wl_pointer.enter` antes de mostrar o anel. Funcionou em cada abertura nova no monitor do ponteiro. Há uma ressalva real: **remapear a mesma surface sem buffer não repetiu `enter` quando o ponteiro permaneceu parado**. Região vazia também não fornece posição. Um script KWin persistente é uma alternativa funcional para entrada passante ou posição disponível antes do primeiro commit, mas o cache de 100 ms deste observador não é uma solução pronta para posição exata no instante do gesto.

Escala fracionária real, clique físico de cancelamento, ESC global e coexistência com o grab evdev do spike de entrada **não foram validados**. O ambiente estava com as duas saídas em escala 1; não foi alterada a configuração para fabricar outro cenário.

## Ambiente efetivamente observado

Comandos:

```sh
cargo --version
rustc --version
printenv WAYLAND_DISPLAY XDG_RUNTIME_DIR
timeout 5 wayland-info
qdbus6 org.kde.KWin /KWin org.kde.KWin.supportInformation
```

Saída relevante, resumida sem conteúdo de janelas/configurações:

- Cargo/Rust **1.100.1**; KWin **6.8.3**, Qt **6.12.1**, Operation Mode **Wayland**.
- Socket Wayland da sessão em `$XDG_RUNTIME_DIR`; conexão Wayland e D-Bus funcionaram diretamente. **Não houve bloqueio de sandbox nem necessidade de execução elevada.**
- Compositor OpenGL ES; renderer **AMD Radeon RX 6600**, radeonsi/navi23/ACO.
- Monitor A: o da esquerda, 1920×1080, escala 1, **144,000 Hz**.
- Monitor B: o da direita, lado a lado com o A, 1920×1080, escala 1, **144,001 Hz**.
- Globals anunciados: `zwlr_layer_shell_v1` v5, `wp_presentation` v2, `wp_viewporter` v1 e `wp_fractional_scale_manager_v1` v1.

A identificação de compositor/renderer foi registrada localmente, num log não versionado. Não foram abertos/grabados dispositivos evdev/uinput, acionado Handy, instalado pacote ou modificado arquivo de sistema. A disponibilidade de udev/Handy informada pelo usuário não foi requisito deste spike.

## Implementação e dependências

Arquivos em `research/spikes/overlay/`:

- `Cargo.toml`, `Cargo.lock`, `src/main.rs` e `src/handlers.rs`: cliente Wayland, renderizador e testes.
- `measure.py`: suíte de sete cenários, processos limitados por `timeout`, coleta de RSS/CPU e logs.
- `observer.py`, `kwin-observer.js`: script observacional KWin carregado **uma vez** e retirado ao encerrar; amostras do cursor, ID da janela ativa e propriedades do próprio overlay.
- `focus-check.py`: verificação separada de foco/skipTaskbar/skipPager.
- `README.md`, `SCTK-LICENSE.txt` e `simple_layer.reference.rs`: reprodução e atribuição.
- `logs/`: saídas reais, amostras e resultados consolidados, gerados localmente e não versionados; os números estão resumidos neste relatório.

Cinco dependências diretas, resolvidas nesta execução: SCTK **0.19.2**, wayland-client **0.31.15**, wayland-protocols **0.32.13**, tiny-skia **0.11.4** e libc **0.2.191**. SCTK foi fixado numa versão com exemplo/API conhecidos para reduzir o spike; não é recomendação de versão para o produto. Features padrão do SCTK e exportação PNG do tiny-skia estão desativadas. Não há runtime async, acesso GPU próprio ou toolkit de janelas xdg-toplevel. Cargo home/artefatos estão dentro da pasta do spike e ignorados no seu `.gitignore`.

O esqueleto de handlers foi adaptado do exemplo MIT `examples/simple_layer.rs` do SCTK 0.19.2; licença original preservada, copyright Victor Berger. Não houve cópia de CursorPie. O script KWin foi escrito para este teste, inspirado na abordagem descrita em 01/02. O observador usa dbus-python/GLib já presentes; não foram instalados módulos Python.

Pontos verificáveis de implementação: `src/main.rs:142` abre a surface; `:204` escolhe `KeyboardInteractivity::None`; `:226` desmonta ou destrói; `:250` desenha; `:396` trata callback de frame; `:469` trata ponteiro; `:542` trata preferred_scale; `:589` trata apresentação. `src/main.rs:120` contém seleção por direção, com zona morta de 40 e raio externo de 150 unidades lógicas. O código não reposiciona o anel próximo à borda, portanto ele pode ficar cortado.

## Comandos exatos e método de medição

Executados na pasta do spike:

```sh
CARGO_HOME="$PWD/.cargo-home" cargo build --release
python measure.py > logs/measurement-summary.log 2>&1
python focus-check.py
WAYLAND_DEBUG=client timeout 8 target/release/toolbox-overlay-spike --input full --hide unmap --cycles 2 --open-ms 500 --closed-ms 400 > logs/unmap-protocol.log 2>&1
```

Cada comando de cenário está integralmente registrado em `logs/results.json` e no início do respectivo `.log`. Exemplo exato do cenário principal:

```sh
timeout 15 target/release/toolbox-overlay-spike --cycles 3 --open-ms 700 --closed-ms 900 --input full --hide destroy
```

A suíte realizou **20 aberturas em sete processos**, todos com exit **0**. Nos seis cenários não animados foram três aberturas de 700 ms, com 900 ms fechado. No animado foram duas de 2.200 ms; seu comando inclui overrides ao final, e o parser usa a última ocorrência:

```sh
timeout 15 target/release/toolbox-overlay-spike --cycles 3 --open-ms 700 --closed-ms 900 --input full --animate --open-ms 2200 --cycles 2
```

RSS veio de `/proc/<pid>/status`, CPU de utime+stime em `/proc/<pid>/stat`, amostrados pelo processo observador a cada aproximadamente **50 ms**. A CPU em repouso exclui os primeiros **150 ms** após cada fechamento e transições entre fases. `CLK_TCK=100`, resolução de **10 ms** de CPU. O observador KWin é outro processo/custo e não está incluído na CPU/RSS do cliente.

Latência de apresentação usa o `clock_id` anunciado por `wp_presentation` (**1**, CLOCK_MONOTONIC), `clock_gettime` no pedido de abrir e timestamp do evento `presented`. Há duas categorias distintas: `ring=false` é o buffer transparente de sondagem; `ring=true` é o primeiro buffer com anel. **Callback `wl_surface.frame` não foi usado como prova de apresentação.**

## Resultados medidos

Tempos abaixo são **pedido de abrir → apresentação do primeiro anel**, não o primeiro buffer transparente. N amostras por cenário, sem pretensão estatística ampla:

| Cenário | Enter / aberturas | Primeiro anel apresentado, ms | RSS fechado, KiB | CPU fechado |
|---|---:|---|---:|---|
| Full, destruir, output nulo | 3/3 | 22,359; 19,187; 22,607 | 4.176–4.200 | 0 ticks / 2,114 s |
| Empty, destruir, output nulo | 0/3 | Não há anel: posição desconhecida | 3.540–3.940 | 0 ticks / 2,113 s |
| Full, manter sem buffer | 1/3 | 20,502 apenas na primeira abertura | 12.348–20.460 | 0 ticks / 2,112 s |
| Full, saída monitor B explícita | 3/3 | 38,822; 21,609; 25,394 | 4.140–4.164 | 0 ticks / 2,113 s |
| Full, saída monitor A explícita, cursor em monitor B | 0/3 | Não há anel: ponteiro não está na surface | 3.512–3.912 | 0 ticks / 2,113 s |
| Empty + cursor do script, saída escolhida pelo snapshot | 0/3, conforme esperado | 20,117; 16,929; 13,134 | 3.700–4.112 | 0 ticks / 2,112 s |
| Full, destruir, animado | 2/2 | 27,571; 22,752 | 4.676 | 0 ticks / 1,408 s |

Zero ticks foi reportado como **0,0000%** pelo coletor nessas janelas, não significa CPU matematicamente zero nem uma medição longa de consumo energético. Com resolução de 10 ms e apenas cerca de dois segundos por cenário, a conclusão suportada é **nenhum incremento detectado**, coerente com `poll` bloqueante até a próxima abertura. Não há timers de repaint durante o estado fechado e nenhum callback tardio foi registrado pela instrumentação.

A política “destruir” também substitui o pool shm por um pool mínimo; “manter sem buffer” retém o pool. Portanto, a diferença de RAM compara **essas políticas completas**, não prova que o objeto `wl_surface` sozinho custe 8–16 MiB. Cada buffer de 1920×1080 ARGB ocupa aproximadamente 7,91 MiB. O benchmark não usa cache de imagem persistente nem pool idealmente pré-alocado para o produto.

### 1. Coordenada ao abrir: sim, com ressalvas

Com surface nova/full, os enters do cenário principal chegaram em **6,279; 5,155; 5,652 ms** após o pedido, sem movimento necessário durante essas aberturas. A região full cobre a saída, inclusive pixels transparentes. O primeiro buffer é transparente; só após `enter` o anel é desenhado nas coordenadas locais recebidas. Isso evita o lampejo inicial de um anel no centro da tela.

Com input vazio, houve zero enter. Sem script, o spike mantém o buffer transparente porque não sabe onde pôr o anel. Esse caso **não valida um menu passante completo**.

Com a mesma surface remapeada, apenas a primeira abertura recebeu enter. Uma repetição adicional com `WAYLAND_DEBUG=client` confirmou um `wl_pointer.enter`, um `leave` no primeiro unmap, novo configure/ack/attach/commit e apresentação na reabertura, mas **nenhum segundo enter**. Evidência: `logs/unmap-protocol.log`. A causa não foi isolada entre comportamento KWin, estado de protocolo e estratégia do cliente; não classificar como bug confirmado do KWin. Não presumir que esconder/reexibir garante uma nova posição inicial.

Não houve grab do mouse, pressão longa nem botão físico engolido nesta execução. A interação dessa solução com um grab evdev ativo continua pendente, inclusive a possibilidade de um grab implícito do ponteiro já existente na janela de baixo.

### 2. Script KWin persistente e seleção da saída

`observer.py` carregou `kwin-observer.js` por `org.kde.kwin.Scripting.loadScript`, assinatura `ss`, e executou `/Scripting/ScriptN`. O script permaneceu carregado durante toda a suíte, consultando `workspace.cursorPos`, `activeWindow`, `screens` e propriedades do overlay. O próximo pedido é cadenciado por resposta D-Bus atrasada em 100 ms; **não houve load/unload a cada abertura**. Não foram criados atalhos globais nem escritos ajustes KWin.

O cenário empty-script leu snapshots com idades **27,711; 14,111; 100,717 ms** no pedido de abrir, converteu global→local e desenhou o anel nos três ciclos sem pointer.enter. O menor tempo até apresentação não deve ser confundido com posição mais fresca: esse caminho tem uma desatualização que o teste mede explicitamente. Não foi implementado/medido RPC de amostragem fresca sob demanda nem a variante por sinal `cursorPosChanged` com throttling de 16 ms.

Na suíte principal, com cursor parado em monitor B, output nulo resultou em monitor B nas três surfaces novas. Na execução piloto anterior, com o usuário movimentando o ponteiro entre telas, a primeira surface ficou em monitor A e as duas seguintes em monitor B (`logs/first-run.log`). **Isso é compatível com escolha pelo cursor nesta sessão**, não garantia de política universal do KWin. A saída explícita foi respeitada em ambos os monitores; monitor A não recebeu enter enquanto o ponteiro estava em monitor B. Recomenda-se escolher explicitamente a saída se já houver coordenada global confiável; caso contrário, validar a saída real por `wl_surface.enter`.

### 3. Escala e desenho a 144 Hz

O cliente ligou fractional-scale e viewporter; aceita preferred_scale em unidades de 1/120 e dimensiona o buffer usando essa escala, preservando coordenadas lógicas no viewport. **Nenhum evento preferred_scale fracionário foi observado**; os outputs anunciaram escala 1. Todas as apresentações medidas usaram buffers 1920×1080 para surfaces lógicas do mesmo tamanho. Escalas mistas, 125/150%, rotação e transição de um menu aberto entre saídas permanecem não testadas.

Na rodada animada:

```text
SUMMARY frames=629 callbacks=627 pointer_enters=2 keyboard_events=0
draw_us_median=1635.874 draw_us_p95=2207.452
frame_ms_median=7.000 frame_ms_p95=7.000
```

O custo local inclui renderizar o anel com tiny-skia, limpar/preencher shm, preparar damage/commit e é medido com `Instant`. Não é tempo GPU/compositor. A apresentação anunciou intervalo **6.944.396 ns** em monitor B, compatível com os 144,001 Hz. O callback usa timestamp em milissegundos: 7 ms é a resolução observada, não FPS exato. Somente os primeiros buffers de cada fase tiveram feedback de apresentação; **não foi aferida apresentação de cada um dos 629 commits, jank visual ou desempenho sob carga de jogo**.

Não foram comparados wgpu/egui: o caminho CPU/shm já respondeu à hipótese principal sem acrescentar outra stack. Não há base medida para afirmar que ele vence uma implementação GPU otimizada. O anel destaca a direção sob o ponteiro; a animação de benchmark também percorre destaques automaticamente para manter frames mesmo com o mouse parado.

### 4. Foco e barra de tarefas

O observador capturou **396 snapshots** durante a suíte, com **um único ID de janela ativa** antes, durante e após as aberturas. O cliente criou `wl_keyboard` para instrumentação, mas registrou **zero keyboard.enter e zero key** em todos os cenários. Não foi chamado método de ativação/foco.

Um teste separado (`python focus-check.py`) produziu **27 snapshots**, novamente um único ID ativo. A própria janela layer-shell apareceu em `workspace.stackingOrder` com:

```text
skipTaskbar=True, skipPager=True, dock=False, normalWindow=True
SCRIPT_UNLOADED True
```

Portanto, a evidência para ausência de entrada na barra é **skipTaskbar medido**, não uma suposição de que layer surfaces nunca aparecem na lista de janelas. Não foi feita inspeção visual da barra de tarefas. Ao final, a consulta `isScriptLoaded toolbox-overlay-spike-observer` retornou **false**; o script temporário foi descarregado.

### 5. Clique fora e ESC

A implementação recebe cliques de ponteiro quando full. Clique com distância fora de 40–150 unidades lógicas chama fechamento com `reason=outside_click`; clique numa fatia fecha com `reason=selection`, sem executar comando. A zona e direções foram exercitadas em testes unitários. **Nenhum clique físico foi registrado nos logs da suíte**: o cancelamento por clique foi implementado, mas sua entrega real pelo KWin ainda exige a reprodução manual abaixo.

`keyboard_interactivity=None` não fornece ESC ao overlay. O spike **não implementa cancelamento global por ESC**; o teclado permanece no app anterior. Para o produto: cancelar pelo release/gesto da própria captura de mouse; se ESC for requisito, integrar uma rota global autorizada de teclado/atalho e medi-la separadamente, ou aceitar foco sob outra modalidade. Não trocar para OnDemand/Exclusive alegando preservar o mesmo comportamento de foco.

Full intercepta cliques fora do anel em toda a saída, inclusive sobre conteúdo transparente. Reduzir a input region ao anel ou torná-la vazia elimina essa via de cancelamento de clique externo; então será necessário evento externo de input/cancelamento. O teste não encaminha cliques externos para a janela anterior.

Comando manual, depois de compilar e posicionar o cursor num app de teste durante os dois segundos iniciais:

```sh
cd research/spikes/overlay  # a partir da raiz do repositório
timeout 15 target/release/toolbox-overlay-spike --input full --hide destroy --cycles 1 --delay-ms 2000 --open-ms 10000 --closed-ms 300
```

Mover entre fatias e clicar no centro/fora do anel deve produzir `CLICK ...` e `HIDE ... reason=outside_click`; uma fatia deve produzir `reason=selection`. O timeout limita a experiência. Pressionar ESC nesse teste afetará o aplicativo anterior e **não** é um teste de cancelamento implementado no spike.

## Gates — saída real

Executados na pasta do spike com `CARGO_HOME="$PWD/.cargo-home"`:

```text
$ cargo fmt --check
EXIT 0
$ cargo clippy --all-targets -- -D warnings
Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.76s
EXIT 0
$ cargo test
running 4 tests
test tests::cardinal_sectors ... ok
test tests::percentile ... ok
test tests::deadzone_and_outside ... ok
test tests::wrap_and_diagonal ... ok
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
EXIT 0
```

O registro integral dos gates ficou num log local, não versionado. São testes de seleção/zona morta/wrap angular e percentil, **não testes automatizados de foco, clique ou escala fracionária**. A execução real Wayland é a evidência complementar acima. Houve duas rodadas de medição; a tabela usa a última, registrada em `results.json`/`analysis.json`. Pilotos não foram misturados às estatísticas da tabela.

## O que funcionou, falhou e fica pendente

**Funcionou medido:** layer-shell Overlay em KWin 6.8.3; transparência; coordenadas via enter em surface nova/full; output explícito; posição via script persistente com input vazio; primeiro anel apresentado em aproximadamente 13–39 ms nas amostras que tinham posição; teclado/foco preservados; skipTaskbar/skipPager; repaint cadenciado próximo ao refresh; nenhum incremento de CPU detectado fechado; unload do script e os três gates.

**Falhou/limitou a hipótese:** input vazio não fornece enter; remap da mesma surface não forneceu nova coordenada com ponteiro parado; primeiro commit ocorre antes da posição no caminho enter, exigindo buffer de sondagem; cache KWin de até cerca de 101 ms é velho para ancoragem precisa; anel pode ficar cortado nas bordas; não há cancelamento ESC global. Na prototipagem do observador houve erro de overload D-Bus (`Fewer items found in D-Bus signature than in Python arguments`); a assinatura `ss` explícita corrigiu o carregamento. O primeiro fetch de `LICENSE` upstream retornou HTTP 404; a licença correta `LICENSE.txt` foi preservada a partir do pacote SCTK baixado.

**Próximo teste recomendado:** combinar a superfície nova/full com a captura evdev real do botão lateral, verificando enter com botão engolido e seleção ao release; repetir input passante com amostragem KWin fresca sob demanda, caso seja necessário; validar escala fracionária sem assumir cobertura pelo teste em escala 1; realizar os cliques manuais; escolher uma política de ESC. Este spike não concede nem aplica novas permissões de dispositivo.

## Referências e artefatos

- [SCTK e exemplo usado](https://github.com/Smithay/client-toolkit/blob/v0.19.2/examples/simple_layer.rs); licença preservada em `research/spikes/overlay/SCTK-LICENSE.txt`.
- [wlr-layer-shell](https://wayland.app/protocols/wlr-layer-shell-unstable-v1), [presentation-time](https://wayland.app/protocols/presentation-time), [documentação SCTK](https://docs.rs/smithay-client-toolkit/0.19.2/smithay_client_toolkit/). O comportamento relatado é o observado, não uma extensão das garantias dos protocolos.
- [Código do spike](../../research/spikes/overlay/src/main.rs), [instruções](../../research/spikes/overlay/README.md). Os resultados brutos (`logs/`) não são versionados.

Nenhum commit foi criado. As alterações deste trabalho estão apenas na pasta do spike e neste relatório.
