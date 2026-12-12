# Overlay — spike descartável

Standalone, sem workspace na raiz. Executar nesta pasta. Não instala nada nem altera configurações. O binário cobre uma saída temporariamente; `timeout` limita a execução. `keyboard_interactivity=none` preserva o destino do teclado.

```sh
CARGO_HOME="$PWD/.cargo-home" cargo build --release
CARGO_HOME="$PWD/.cargo-home" cargo fmt --check
CARGO_HOME="$PWD/.cargo-home" cargo clippy --all-targets -- -D warnings
CARGO_HOME="$PWD/.cargo-home" cargo test
python measure.py
```

Dependências diretas: SCTK 0.19.2 para layer-shell/seat/output/shm e scaffolding conhecido; `wayland-client` para conexão e dispatch; `wayland-protocols` para presentation-time/fractional-scale/viewport; tiny-skia sem PNG para o anel; libc para `poll` bloqueante e relógio POSIX. Versões resolvidas em Cargo.lock. Não há egui, wgpu ou runtime async. Cargo home e artefatos ficam nesta pasta. O observador usa Python com dbus-python/GLib já disponíveis no sistema, sem instalar pacotes.

`measure.py` carrega uma vez o script KWin observacional, executa sete cenários limitados por `timeout 15`, amostra `/proc` a cada 50 ms e descarrega o script no `finally`. Não coleta títulos, conteúdo de janelas, teclado físico ou credenciais. `observer.py`/`kwin-observer.js` amostram cursor, ID da janela ativa e propriedades do overlay; o snapshot é cacheado a cada aproximadamente 100 ms. Esse cache não equivale a posição fresca no instante do gesto. `focus-check.py` verifica separadamente skipTaskbar/skipPager durante uma abertura.

Teste manual de ponteiro/clique, depois de compilar:

```sh
timeout 15 target/release/toolbox-overlay-spike --input full --hide destroy --cycles 1 --delay-ms 2000 --open-ms 10000 --closed-ms 300
```

Durante o atraso, posicionar o ponteiro no app de teste. O primeiro buffer é transparente; após pointer.enter o anel de 8 fatias aparece. Mover no anel destaca a direção. Clicar fora do anel ou na zona central imprime `reason=outside_click`; clicar numa fatia imprime `reason=selection`. Nenhuma ação de produto é executada. ESC não fecha este spike: sem foco de teclado ele continua sendo entregue ao app anterior. A superfície não solicita ativação.

Outros parâmetros: `--input empty`, `--hide unmap`, `--output <saída>` (no `measure.py`, as duas saídas vêm de `SPIKE_OUTPUT_A` e `SPIKE_OUTPUT_B`), `--animate`, `--cursor-file logs/cursor.tsv`. Para input vazio com anel, o observador deve estar executando e fornecer o arquivo de cursor; o teste `empty-script` na suíte faz isso. `auto` sem arquivo envia output nulo; com arquivo escolhe explicitamente a saída cujo retângulo contém o cursor cacheado. A posição é convertida de global para local. A escala fracionária é negociada se o compositor enviar preferred_scale; a sessão medida tinha escala 1 em ambas as telas.

`--hide destroy` destrói surface/viewport/fractional-scale e substitui o pool por um pool mínimo. `unmap` envia attach(NULL) e retém objetos/pool: essa é uma comparação de políticas de retenção completas, não uma medição isolada do custo do objeto wl_surface. Anel próximo da borda pode ficar cortado; não há reposicionamento/warp do cursor.

Logs finais (gerados localmente em `logs/`, não versionados): `logs/results.json`, `logs/analysis.json`, `logs/*-samples.json`, logs de cada cenário e `logs/gates.log`. `first-run.log` e `observer-probe.log` são pilotos/diagnóstico e não a base da tabela final. O primeiro teste do observador encontrou uma ambiguidade de overload D-Bus; a implementação final usa assinatura `ss` explícita.

Handlers adaptados do exemplo MIT de [smithay-client-toolkit 0.19.2](https://github.com/Smithay/client-toolkit/blob/v0.19.2/examples/simple_layer.rs), preservado em `simple_layer.reference.rs`; licença em `SCTK-LICENSE.txt`. Não foi copiado código CursorPie. O script KWin próprio foi inspirado nos relatórios 01/02. Relatório: `../../../docs/research/08-spike-overlay.md`.
