# 17 — Nível do microfone na pílula

Data: 2026-12-03. Worktree `f4/mic`. Não houve instalação nem reinício do daemon, alteração do KDE, captura de teclado ou gravação de áudio em disco.

## Decisão

Usar `parec` como processo efêmero, iniciado por `isolated::spawn_stream`, sem shell, com stdout raw em pipe. Argumentos literais: `--raw --format=s16le --rate=16000 --channels=1 --latency-msec=30 --process-time-msec=30 --client-name=ToolBox nível`. Sem `--device`, o servidor escolhe a fonte padrão. Se o Handy estiver configurado com outra fonte, o medidor ainda segue a fonte padrão, conforme o escopo desta tarefa. O Handy continua responsável pelo ditado; não compartilhamos nem interceptamos seu áudio.

O crate `pipewire` **é MIT**, e exige a biblioteca nativa `libpipewire-0.3` e bindings SPA. Conferidos o LICENSE do pacote 0.9.2 usado no spike e a [licença publicada do crate](https://docs.rs/crate/pipewire/0.9.2/source/LICENSE); a [documentação do binding](https://docs.rs/pipewire/0.9.2/pipewire/) descreve o cliente e seu main loop. O spike usa 0.9.2 fixado e tem atribuição ao commit upstream e licença junto ao fonte. Não adicionamos essa dependência ao produto. O utilitário `parec`/`pacat` é LGPL-2.1-or-later, conforme o [cabeçalho do fonte oficial](https://github.com/pulseaudio/pulseaudio/blob/master/src/utils/pacat.c); apenas executamos o binário já instalado, sem copiar seu código.

`Launcher::spawn` entrega aplicações ao systemd e não preserva stdout nem devolve `Child`. Por isso acrescentamos uma entrada de fluxo ao módulo `isolated`, que mantém pipes e posse do filho, sem usar o serviço de arquivos (`PrivateNetwork`/protocolo/RuntimeMaxSec=60 não são o contrato deste medidor). O filho tem grupo próprio, `PDEATHSIG=SIGKILL`, core dump e escrita em arquivos regulares limitados a zero. Ao finalizar, matamos o grupo e fazemos wait, sem depender de um cliente systemd intermediário.

## Método reproduzível e medidas

Protótipo em `research/spikes/mic-bench/`: cliente `pipewire-rs` com captura S16LE mono 16 kHz, RMS em janelas de 480 amostras, latência solicitada de 30 ms. Nunca imprime amostras ou o conteúdo do áudio. O script compara os dois comandos e o protótipo em três execuções de cinco segundos por cliente, sempre com prazo e recolhimento do filho. O script descarta PCM recebido em memória; o arquivo de resultados contém somente métricas.

```bash
systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 env CARGO_BUILD_JOBS=1 cargo build --release --manifest-path research/spikes/mic-bench/Cargo.toml
systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 python3 research/spikes/mic-bench/measure.py
```

RSS é o maior `VmRSS` observado por execução; CPU vem de utime+stime em `/proc/PID/stat`, normalizada para um núcleo. Primeiro nível é o intervalo entre iniciar o cliente e obter uma janela completa de 30 ms; no binding, a marcação começa na entrada do executável. A cadência dos processos é medida na entrega pelo pipe, incluindo rajadas. Valores muito pequenos significam várias janelas entregues juntas, não latência submilissegundo do microfone. PipeWire nativo instalado: 1.6.12. O servidor/hardware, o custo do Handy e o desenho da pílula não entram nestes números. Compilações concorrentes na máquina podem aumentar o tempo de abertura; não são medidas acústicas de ponta a ponta.

Os resultados brutos ficam em `research/spikes/mic-bench/measurements.txt`.

| Cliente (3 × 5 s) | RSS observado | CPU de um núcleo | Primeiro nível | Entregas pelo pipe |
|---|---:|---:|---:|---|
| `pipewire` 0.9.2 (spike release) | 7,40–7,43 MiB | 0–0,20% | 213–579 ms (mediana 419 ms) | callback nativo; cadência não instrumentada |
| `pw-record` | 8,37–8,40 MiB | 0,20–0,40% | 292–626 ms (mediana 311 ms) | rajadas; p95 entre janelas ~130 ms |
| `parec` | 5,34–5,51 MiB | 0–0,20% | 224–561 ms (mediana 247 ms) | medianas 23,7–26,6 ms; p95 46–52 ms |

O contador de CPU tem resolução de ticks: zero em cinco segundos significa abaixo de um tick contabilizado, não ausência de trabalho. O leitor Python não calcula RMS nos processos externos; o binding calcula. O pequeno custo adicional de RMS/suavização no daemon não foi isolado nesta medição. A grande variação de abertura impede afirmar uma vantagem de latência de inicialização entre os três caminhos; a diferença de buffering do `pw-record` aparece na cadência.

A decisão favorece o menor custo observado e o pipe com entrega mais regular, sem novos bindings no daemon. O binding nativo permitiria controlar os buffers diretamente, mas não demonstrou vantagem suficiente de memória/CPU para justificar a integração adicional nesta tarefa. Os números são do cliente isolado, **não** uma estimativa do acréscimo de RSS caso o binding fosse embutido no daemon. `pw-record` funciona, mas seu stdout apresentou rajadas por buffering, apesar do pedido de 30 ms. Se `parec` não existir, a fonte estiver indisponível ou o servidor falhar, conserva-se a animação anterior; não se instala nada automaticamente.

## Fluxo, privacidade e desenho

- `Sessions::started` liga a guarda de gravação já existente; `stopped`/`cancelled` e falhas a derrubam. A guarda da pílula agora também possui o medidor. Substituição e unwind têm a mesma limpeza.
- O medidor tem uma thread e um filho somente durante a gravação. O único timeout de `poll(2)` é o prazo absoluto de 90 s. O outro fd é o cancelamento da guarda; não há timer periódico nem leitura quando ocioso. O filho também morre se o daemon morrer.
- Cada janela tem 960 bytes na pilha (480 amostras S16LE). Calculamos `sqrt(mean(sample²))`, normalizado por 32768. A janela é sobrescrita e zerada; nada é persistido, enviado ao log ou guardado em coleções. Só o nível vai para um `AtomicU32` compartilhado pela operação da pílula e sua surface.
- O nível visual mapeia -60…0 dBFS em 0…1; ataque 0,83 e decaimento 0,12 por janela (~17 ms / ~235 ms). As barras mantêm envelopes e senoides diferentes; o nível governa sua amplitude. Silêncio real produz barras mínimas. Ausência de nível usa exatamente a animação anterior.
- O desenho lê o nível nos frame callbacks existentes, sem comandos por amostra, wakeups de desenho por janela ou frames extras quando a pílula está fechada. Abertura/erro/fim usam o canal normal do overlay; erros geram `DaemonEvent::IntegrationError` com frase fixa.

## Verificação

Testes puros cobrem silêncio, escala cheia negativa, sinais alternados, amostra incompleta, ataque/decaimento, saturação visual e fallback. Filhos falsos cobrem cancelamento, EOF, executável ausente, prazo e 32 ciclos de unwind/encerramento; a guarda do overlay continua testada do início ao fim. Nos testes unitários o comando de captura é substituído por `sleep`, preservando thread, pipes, prazo e Drop sem abrir o microfone físico. O spike acima é a verificação real da captura nesta máquina.

Para validação visual manual após integração pelo orquestrador: iniciar um ditado curto, falar e silenciar; verificar barras mínimas no silêncio e resposta rápida à voz; parar/cancelar e conferir ausência do cliente `ToolBox nível`; segurar uma sessão até 90 s para conferir o prazo. Este trabalhador não instalou nem reiniciou o daemon, portanto não afirma ter validado a pílula ao vivo.

### Saída dos gates na worktree

Todos executados sob `systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0`; Clippy, testes e check com `CARGO_BUILD_JOBS=1`. Sem OOM observado.

| Comando | Resultado final real |
|---|---|
| `cargo fmt --all --check` | código 0, sem saída |
| `cargo clippy --workspace --all-targets -- -D warnings` | código 0; `Finished dev profile [unoptimized + debuginfo] target(s) in 42.64s` |
| `cargo test --workspace` — 1ª execução | código 0; 606 passed, 0 failed, 15 ignored |
| `cargo test --workspace` — 2ª execução | código 0; 606 passed, 0 failed, 15 ignored |
| `cargo test --workspace` — 3ª execução | código 0; 606 passed, 0 failed, 15 ignored |
| `cargo check -p toolbox-linux --features overlay-example --all-targets` | código 0; `Finished dev profile [unoptimized + debuginfo] target(s) in 1m 32s` |

Contagens somadas das nove saídas `test result` por execução, incluindo testes de documentação; os 15 ignorados são preexistentes. Os sete novos testes passaram nas três rodadas, incluindo os 32 ciclos de unwind sob o mesmo teto. Os logs locais completos estão em `research/spikes/mic-bench/gate-*.txt` (ignorados pelo git). Sem commit: reservado ao orquestrador, conforme solicitado.
