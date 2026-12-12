# Spike 09 — ponte persistente KWin

Cargo standalone descartável. Sem Tokio. Executar na sessão KDE Wayland do usuário:

```sh
cd research/spikes/kwin  # a partir da raiz do repositório
cargo build --locked
timeout 30 ./target/debug/toolbox-kwin-spike
timeout 30 python lifecycle.py
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

O ensaio normal consulta o cursor 100 vezes, alterna fullscreen da janela inicial, foca outra janela normal e reativa a anterior, restaurando o estado inicial antes de medir 12 segundos de repouso. Portanto, muda temporariamente foco/fullscreen de janelas existentes. Captions são transportadas pelo barramento de sessão, mas os logs só preservam presença/tipo, estados e nomes de saídas. Nenhuma configuração privada é lida.

`bridge.js` é a fonte; o executável grava uma cópia temporária `.runtime-<pid>.js` nesta pasta e carrega esse caminho com o nome `toolbox-spike-09`, usando `org.kde.kwin.Scripting.loadScript` e `org.kde.kwin.Script.run`. Não instala scripts de usuário nem modifica configuração KDE.

O script mantém sinais de janela ativa/fullscreen. Como JS de script não exporta um servidor D-Bus próprio, ele deixa uma chamada `Next` pendente no processo Rust. Um comando devolvido nessa chamada produz `Report` de resposta e outra chamada `Next`. Eventos de janela usam `Report` independentemente do canal de comandos. Há resposta idle após 10 segundos para renovar a chamada pendente; nenhum polling de cursor.

O nome `dev.toolbox.Spike` exige posse com DoNotQueue antes de tocar no script. Um segundo processo guardião possui `dev.toolbox.Spike.Guardian`; só após confirmar sua inicialização o processo principal carrega o script. EOF no pipe de vida descarrega o script, inclusive se o principal recebe SIGKILL. O guardião tem grupo de processos separado para sobreviver ao timeout padrão. Saída normal também chama unloadScript explicitamente e remove a cópia temporária. O nome fixo permite limpar script residual na próxima inicialização.

Limites: matar principal **e** guardião pode deixar script até limpeza/reinício; falhas de D-Bus/KWin não foram injetadas. O guardião não reverte mudanças de foco/fullscreen interrompidas no meio do ensaio. Não há autenticação entre processos do mesmo usuário, controle de flood nem identificadores de requisição para múltiplos comandos concorrentes: o spike serializa uma requisição de cada vez. Não usar como daemon de produto.

Resultados e metodologia: `../../../docs/research/09-spike-kwin.md`. Os logs gerados (`run.log`, `lifecycle.log`, `gates.log`) não são versionados.
