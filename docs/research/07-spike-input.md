# 07 — Spike: captura dos botões laterais (EVIOCGRAB + clone uinput)

Data: 2026-12-02. Máquina: CachyOS, KDE Plasma 6.8.3 Wayland, `rustc 1.100.1`. Mouse: mouse USB com botões laterais, `/dev/input/eventN`.
Código: `research/spikes/input-grab/` (cargo standalone, descartável). Sem sudo, sem commit e sem mudança de configuração do sistema.
**Só afirmo o que medi.** O que depende de cliques físicos do usuário ficou pendente (§7).

## 1. Resumo

- **O mecanismo funciona neste Plasma 6.8.3.** Com `EVIOCGRAB` no eventN, o KWin passa a usar o clone uinput como ponteiro (`ListPointers` mostrou `eventX` durante a execução e o removeu depois). O clone tem o mesmo nome, vendor e product, e o KWin mostra as mesmas propriedades de ponteiro.
- **A latência adicionada no repasse de movimento é desprezível:** p50 **12 µs**, p99 **34 µs**, máx 333 µs (n = 3000 quadros pelo caminho real do eventN).
- **Repouso:** **1 acordada em 20 s**, **0 ticks de CPU em 10 s**, RSS de **~2,9 MiB**. O binário release tem 755 KiB.
- **Máquina curto/longo validada em circuito fechado** (mouse falso → spike → clone agarrado pelo verificador; nada chega ao desktop): **19/19 verificações PASS**. O longo dispara pelo timer entre 250,2 e 250,8 ms, de 160 a 801 µs depois do limiar.
- **Segurança:** SIGINT, SIGTERM, panic e fim de `--duration` soltam o grab sincronamente e o clone some. Após **SIGKILL** o kernel solta o grab de forma **assíncrona, em 18–52 ms** (medido). A ferramenta recusa dispositivos virtuais, inclusive o próprio clone. Uma segunda instância falha com `EBUSY`, sem efeito colateral.
- **Pendente:** o teste com cliques físicos reais (curto e longo em voltar/avançar dentro de apps reais). O comando está pronto na §7.
- **Recomendação:** adotar este desenho no ToolBox (libc + ioctls à mão, máquina pura, guardas RAII e watchdog) e validar a sessão com o usuário antes de seguir.

## 2. Decisão de crate: `libc` + ioctls à mão (não o crate `evdev`)

| Critério | `evdev` (crate) | ioctls à mão + `libc` (escolhido) |
|---|---|---|
| Dependências | crate + transitivas (nix/bitvec, conforme a versão) | **só `libc`** (1 crate baixado: `libc v0.2.191`) |
| Controle do timestamp | abstrai `input_event` | lemos e escrevemos `input_event` cru. Isso permitiu medir a latência com o timestamp evdev e descobrir que **o uinput preserva o timestamp escrito** (§5) |
| Escrita em lote | API por evento ou por lote | um `write()` por lote lido (todos os quadros juntos) |
| Código | menos linhas | ~300 linhas em `sys.rs`, com o teste `ioctl_numbers_match_kernel_headers` conferindo cada número |
| Referência | — | mesmo caminho do CursorPie (MIT, atribuído no topo de `sys.rs` e `device.rs`) |

Justificativa: o spike precisa de poucos ioctls (`EVIOCGRAB`, `EVIOCSCLOCKID`, `EVIOCGNAME`/`GID`/`GBIT`/`GKEY`, `UI_SET_*`, `UI_DEV_SETUP`/`CREATE`/`DESTROY`, `UI_GET_SYSNAME`) e de controle total sobre timestamps e lotes. O crate `evdev` continua sendo opção legítima para o produto se preferirmos menos `unsafe`; a troca fica isolada em `sys.rs`.

## 3. Arquitetura do spike

| Arquivo | Papel | Testes |
|---|---|---|
| `src/sm.rs` | **Máquina de estados pura** (tempo entra como argumento): `Press`/`Release`/`Tick`/`Resync`/`Shutdown` → `Click`/`LongStart`/`LongEnd`; `next_deadline()` | 10: curto, longo por timer, release exatamente no limiar (= longo), dois botões simultâneos, release perdido (pendente e longo), release sem press, resync, **troca de limiar** com botão pendente, shutdown |
| `src/translate.rs` | Puro: quadro a quadro até `SYN_REPORT`. Engole `BTN_SIDE`/`BTN_EXTRA` (e o `MSC_SCAN` que vira quadro vazio), repassa o resto **no mesmo quadro**, sintetiza press+release do clique curto e trata `SYN_DROPPED` (descarta até o próximo `SYN_REPORT` e corrige com `EVIOCGKEY` os botões presos no clone) | 6 |
| `src/device.rs` | Escolha pelo sysfs: precisa de REL_X/Y, BTN_LEFT e BTN_SIDE ou BTN_EXTRA, sem ABS e **nunca sob `/devices/virtual/`** | 4 (com os bitmaps reais desta máquina) |
| `src/sys.rs` | ioctls, `GrabGuard` (ungrab no `Drop`) e `Uinput` (`UI_DEV_DESTROY` no `Drop`) | 2 |
| `src/engine.rs` | Loop com `poll` | 1 |
| `src/main.rs` | CLI, `signalfd` (SIGINT/SIGTERM no `poll`), watchdog, `--verify-clone`, `--probe`, `--inject-motion` | — |
| `src/selftest.rs` | Circuito fechado (§4.2) | — |

**Ordem de segurança do loop** (`engine.rs`): (1) cria o clone; (2) assenta `--settle-ms` (300 ms); (3) espera **nenhum botão pressionado** (`EVIOCGKEY`) e confere de novo após o grab; (4) `EVIOCGRAB`; (5) descarta o buffer anterior ao grab (o KWin já o recebeu).

**Sem polling:** o `poll` não tem timeout de gesto enquanto nenhum botão lateral está pendente. O único timeout é o fim de `--duration` (ou do panic de teste). Enquanto há um pendente, o timeout é `press + limiar`.

**Camadas de saída:** `--duration` (padrão 20 s, máx 120 s); SIGINT/SIGTERM via `signalfd`; `Drop` dos guardas em erro ou panic (`panic = "unwind"`); um **watchdog** numa thread separada (dorme `duration + settle + 7 s`, solta o grab e chama `exit(3)` se o loop travar); e, por último, o kernel soltando o grab ao fechar o fd.

## 4. Testes e saídas reais

### 4.1 Gates (`research/spikes/input-grab`)

```
$ cargo fmt --check                                → rc=0
$ cargo clippy --all-targets -- -D warnings        → Finished … rc=0
$ cargo test                                       → running 23 tests … test result: ok. 23 passed; 0 failed
```

### 4.2 Autoteste em circuito fechado (curto/longo sem tocar no mouse do usuário)

`timeout 40 ./target/release/input-grab --selftest`. Ele cria um mouse falso via uinput (`eventX`), o spike o agarra e clona (`eventY`), e o verificador agarra o clone **antes** de qualquer injeção. O KWin vê os dois dispositivos, mas não recebe nenhum evento deles.

```
SHORT BTN_SIDE held=100.1ms -> press+release no clone
LONG_START BTN_SIDE held=250.3ms
LONG_END BTN_SIDE held=400.1ms
SHORT BTN_EXTRA held=80.1ms -> press+release no clone
LONG_START BTN_EXTRA held=250.8ms
LONG_END BTN_EXTRA held=603.8ms
SHORT BTN_SIDE held=120.1ms -> press+release no clone
LONG_START BTN_EXTRA held=250.2ms
LONG_END BTN_EXTRA held=400.2ms
LONG_START BTN_SIDE held=250.2ms
LONG_END BTN_SIDE held=450.0ms
PASS A/G movimento: REL_X=2050 REL_Y=-2050 (esperado 2050/-2050)
PASS B rodas (inclusive hi-res) repassadas exatas
PASS C esquerdo / direito / meio: press+release repassados
PASS D voltar curto: press+release no clone só depois do release físico
PASS E voltar longo: BTN_SIDE nunca chega ao clone
PASS E LONG_START disparado pelo timer antes do release: 250.3 ms após o press
PASS E LONG_END no release
PASS F avançar curto: press+release no clone
PASS G avançar longo: BTN_EXTRA nunca chega ao clone
PASS G movimento durante o hold passa: 50/50 quadros
PASS H simultâneos: voltar curto repassado, avançar longo engolido
PASS I SYN_DROPPED visto (1) e resync feito (1)
PASS I voltar segurado através do SYN_DROPPED: resync → longo, nada no clone
PASS J nenhum botão preso no clone ao final
PASS J só os curtos chegaram: BTN_SIDE 2 (esperado 2), BTN_EXTRA 1 (esperado 1)
PASS K repouso 3 s: 0 acordadas, 0 ticks de CPU
PASS clone nunca emite SYN_DROPPED/outros SYN
latência engine (ts evdev da fonte → após write no clone), µs: n=2108 p50=11 p99=90 max=935
disparo do longo além do limiar, µs: [273, 801, 160, 207]
engine: eventos in 6384 out 6354 | acordadas 2087 | CPU 20.0 ms em 7.9 s | VmRSS 3196 KiB
RESULTADO: 0 falha(s)
```

O `SYN_DROPPED` foi provocado de verdade: o engine foi pausado e 6000 quadros transbordaram o buffer do evdev.

### 4.3 Mouse real, 20 s, sem o usuário mexer (execução 1)

`timeout 25 ./target/release/input-grab --duration 20 --verify-clone`

```
GRAB ativo em "<nome do mouse>" (+300 ms); clone = /dev/input/eventX
saída: duração atingida | espera p/ grab: 0 ms | eventos: entrada 0
CPU do loop: 0.1 ms em 20.0 s (0.000% de um núcleo) | acordadas do poll: 1
memória: VmRSS 2956 KiB | VmHWM 2956 KiB
```

Probe do eventN: antes `LIVRE`, durante `OCUPADO (EBUSY)`, depois `LIVRE`. Nenhum clone restou em `--list`.

### 4.4 Mouse real com movimento injetado pelo caminho real (execução 2)

O usuário não mexeu no mouse, então eu gerei os eventos. `--inject-motion /dev/input/eventN 3000` escreve 3000 quadros `REL_X ±1` (soma zero, cursor parado na prática) **no próprio nó do mouse físico**. Com o grab ativo, o kernel entrega o que é escrito no nó apenas ao dono do grab (`input_inject_event` só passa quando `dev->grab` é o handle do evdev). Os eventos então percorrem o caminho real **eventN → spike → clone → KWin**. O injetor **recusa** se o nó não estiver agarrado (testado: `RECUSADO: /dev/input/eventN não está agarrado; nada injetado`, rc = 1).

```
== KWin ponteiros durante: eventA eventN eventB eventC eventX
eventN:  enabled: true leftHanded: false name: <nome do mouse> naturalScroll: false pointerAcceleration: 0 pointerAccelerationProfileFlat: false product: <pid> scrollFactor: 1 vendor: <vid>
eventX: enabled: true leftHanded: false name: <nome do mouse> naturalScroll: false pointerAcceleration: 0 pointerAccelerationProfileFlat: false product: <pid> scrollFactor: 1 vendor: <vid>
injetados 3000 quadros (±1, soma 0) em 3.18 s
ticks de CPU em 10 s de repouso (t≈8→18 s): 0 (CLK_TCK=100)
eventos: entrada 6000 | saída no clone 6000 | SYN_DROPPED 0 | resyncs 0
verificação: leitor do clone (sem grab) recebeu 6000 eventos
latência repasse de movimento (ts evdev → após write no clone), µs: n=3000 p50=12 p99=34 max=333
CPU do loop: 31.9 ms em 20.0 s (0.159% de um núcleo) | acordadas do poll: 3001
memória: VmRSS 2928 KiB | VmHWM 2928 KiB
== depois: PROBE eventN LIVRE; ponteiros KWin: eventA eventN eventB eventC
```

### 4.5 Segurança

| Caso | Comando | Resultado medido |
|---|---|---|
| SIGINT | `timeout -s INT 2 … --duration 20` | `saída: sinal 2`; eventN `LIVRE` logo depois; clone removido do KWin |
| SIGTERM | `timeout -s TERM 2 …` | `saída: sinal 15`; `LIVRE`; clone removido |
| panic | `--panic-after-ms 1000` | `panicked at src/engine.rs:158`, rc = 101; `LIVRE`; clone removido |
| SIGKILL | `kill -9` + `wait`, 3 rodadas; e `timeout -s KILL 2` | **livre 18 / 18 / 21 ms** após o `wait`; com `timeout -s KILL`, o 1º probe ainda veio `OCUPADO` e ficou **livre 52 ms** depois (2 probes ocupados). O kernel solta o grab de forma assíncrona após um SIGKILL |
| Fim de duração | `--duration 20` | `saída: duração atingida`, `LIVRE` |
| Dispositivo virtual | `--device /dev/input/eventV` | `ERRO: … é um dispositivo virtual: recusado`, rc = 1 |
| O próprio clone | `--device /dev/input/eventX` durante uma execução | recusado, rc = 1 |
| 2ª instância no eventN | `--device /dev/input/eventN` durante uma execução | `ERRO: Device or resource busy (os error 16)`, rc = 1; a 1ª seguiu normal e soltou ao fim |
| Watchdog (loop travado) | — | **não testado** (exigiria travar o loop); coberto por desenho |

## 5. Achados técnicos

1. **O uinput preserva o timestamp do evento escrito.** No autoteste, o timestamp dos eventos no clone menos o momento da injeção na fonte deu p50 de 1 µs. Ou seja, o clone carrega o timestamp da **fonte**, não o da escrita. Consequências: (a) a latência só pode ser medida no engine (timestamp evdev → depois do `write`); (b) o libinput no KWin recebe os timestamps originais do mouse, o que é bom para aceleração e velocidade.
2. **O KWin trata o clone como ponteiro comum** e mostrou para ele as mesmas propriedades do eventN. Não consigo afirmar que é a configuração do usuário sendo aplicada (e não o padrão), porque o eventN também está nos valores padrão (aceleração 0, perfil adaptativo). O teste definitivo é sensorial (§7).
3. **A espera de botões soltos antes do grab** evita um botão "preso" no KWin (press visto pelo KWin, release capturado pelo spike). Nas execuções reais a espera foi de 0 ms.
4. **Quadro só com `MSC_SCAN`** (o que sobra de um press lateral engolido) não é emitido, para não gerar quadros vazios.
5. **O custo por quadro repassado** é de ~10,6 µs de CPU (31,9 ms / 3000 quadros, ~1 kHz). Um mouse a 1000 Hz em movimento contínuo custaria **~1% de um núcleo** [extrapolação linear, não medida]. A 8000 Hz não foi medido.

## 6. O que funcionou e o que falhou

**Funcionou (medido):** grab + clone no Plasma 6.8.3; o KWin aceita o clone; repasse íntegro de movimento, rodas hi-res e horizontais, esquerdo, direito e meio; curto vira press+release no release; longo dispara pelo timer sem esperar o release e nunca emite o botão; dois botões independentes; recuperação de `SYN_DROPPED` sem botão preso; zero acordadas e zero CPU em repouso; todas as saídas soltam o grab.

**Falhou ou ressalvas:**
- Na primeira tentativa de medição eu usei `pgrep -f`, que pegou o processo do ambiente de desenvolvimento (a linha de comando dele continha o texto da tarefa). Troquei por `pgrep -x`. Não houve impacto no mouse.
- A métrica "ponta a ponta" do autoteste não mede latência (achado 1). Ela foi mantida no código só como prova de preservação do timestamp.
- **Não medido:** cliques físicos reais; se apps reais aceitam o clique sintetizado com press e release sem intervalo (o libinput tem debounce de botões; **risco aberto**); a sensação de aceleração (SW2); taxa de 8000 Hz; o watchdog de travamento.

## 7. Pendente: sessão com o usuário (comando pronto)

```sh
cd research/spikes/input-grab  # a partir da raiz do repositório
timeout 50 ./target/release/input-grab --duration 45 --verify-clone
```

Durante os 45 s, num navegador ou no Dolphin:
1. Clique **curto** em voltar e depois em avançar: a página deve voltar e avançar normalmente (linha `SHORT …`).
2. **Segure** voltar por mais de 250 ms: deve aparecer `LONG_START BTN_SIDE` **sem** a página voltar; ao soltar, `LONG_END`. O mesmo com avançar.
3. Segure os dois ao mesmo tempo; clique curto em um enquanto segura o outro.
4. Mexa, role a roda (inclusive inclinação horizontal, se houver), clique e arraste com os botões esquerdo, direito e do meio. Tudo deve se comportar igual, com a mesma velocidade de ponteiro.
5. Depois do fim, confirme que o mouse segue normal. Se algo travar, o mouse volta sozinho em ≤ 45 s, ou na hora com Ctrl+C no terminal.

Para testar outro limiar: `--threshold-ms 300`.

## 8. Recomendação

1. **Adotar** no ToolBox o desenho do spike: `libc` + ioctls isolados num módulo `sys`, máquina de estados pura com testes, tradutor por quadro, guardas RAII, `signalfd`, watchdog independente e espera de botões soltos antes do grab.
2. **Antes de seguir**, rodar a sessão da §7 com o usuário, sobretudo para fechar o risco do debounce do libinput no clique sintetizado. Se falhar, inserir um intervalo de 5–10 ms entre o press e o release sintetizados (mudança local em `emit_clicks`).
3. **Produto:** substituir `--duration` por um modo daemon com watchdog de "coração" (como o CursorPie: soltar se o loop ficar mudo, sem acordadas periódicas em repouso), tratar hotplug (`POLLHUP` já encerra limpo; falta reabrir) e pausar o grab na tela de bloqueio (logind).
4. Para o avançar longo → Handy (ditado): ligar `LongStart`/`LongEnd` a iniciar e parar a gravação num spike próprio. Este spike não tocou no Handy.

## Referências

- Código: `research/spikes/input-grab/src/{sm,translate,device,sys,engine,main,selftest}.rs`
- CursorPie (MIT): `research/repos/cursorpie/src/platform/linux/{evdev_io,inputdev,uinput}.rs`, `src/tap/wayland.rs`; relatório `docs/research/01-cursorpie.md`
- Kernel: `include/uapi/linux/input.h` (EVIOCGRAB, EVIOCSCLOCKID), `include/uapi/linux/uinput.h`, `Documentation/input/event-codes.rst` (SYN_DROPPED), `drivers/input/input.c` (`input_inject_event`) e `drivers/input/misc/uinput.c`. São referências de comportamento, confirmadas aqui só pelo efeito medido.
- KWin D-Bus: `org.kde.KWin.InputDeviceManager.ListPointers` e `org.kde.KWin.InputDevice` (`GetAll`)
