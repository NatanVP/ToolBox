# 09 — Spike: ponte persistente com KWin

**Resultado: viável no KWin 6.8.3 desta sessão KDE Wayland.** Um único script ficou carregado durante cada ensaio, enviou mudanças de janela e fullscreen por `callDBus`, respondeu às consultas de cursor e reativou a janela anterior. A implementação é descartável, em `research/spikes/kwin`, com Cargo.lock e sem Tokio. Data: 02/12/2026. Sem commit, sudo, instalação global ou configuração KDE persistente; spikes input-grab e overlay não foram alterados.

## Resumo executivo

- Cursor, 100 consultas sequenciais: **p50 0,584066 ms; p99 1,515861 ms; máximo 2,452515 ms**, na execução final em build dev.
- Janela ativa: dois eventos recebidos, com resourceClass/caption em strings, PID numérico, fullScreen e nome de saída. Fullscreen: recebidos os estados true e false.
- Foco: `workspace.activeWindow = previous` funcionou; a chamada completa de restauração levou **1,782886 ms** nessa amostra. Foco e fullscreen iniciais foram confirmados restaurados no fim.
- Repouso de 12,000225 s: processo principal **7.988 kB RSS**, guardião **7.956 kB RSS**; respectivamente **1 e 0 ticks de CPU**, com CLK_TCK=100. CPU principal observada: aproximadamente **0,0833% de um núcleo** na janela medida.
- Segundo load com o mesmo nome retornou **-1**. Segunda instância do processo saiu com **NameTaken** sem remover o script ativo. SIGKILL e timeout deixaram `isScriptLoaded=false`, com limpeza por processo guardião.

**Recomendação: reusar o conceito de ponte persistente para a próxima fase, mantendo este código como spike.** Os números comprovam funcionamento local; não estabelecem SLA, estabilidade prolongada ou segurança para produção.

## Arquivos e reprodução

Arquivos em `research/spikes/kwin/`:

- `Cargo.toml`, `Cargo.lock`, `src/main.rs`: serviço D-Bus zbus 5.19.0, canal assíncrono, medições e guardião.
- `bridge.js`: fonte do único script KWin.
- `lifecycle.py`: integração de concorrência, SIGKILL e timeout.
- `README.md`, `.gitignore`: execução e limites; target e scripts temporários ignorados.
- `run.log`, `lifecycle.log`, `gates.log`: resultados reais da execução, sem captions reais nem conteúdo de configuração; não versionados; os números estão resumidos neste relatório.

```sh
cd research/spikes/kwin  # a partir da raiz do repositório
cargo build --locked
timeout 30 ./target/debug/toolbox-kwin-spike
timeout 30 python lifecycle.py
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

**O teste normal muda temporariamente foco e fullscreen de janelas existentes.** Restaura ambos antes da medição de repouso; o teste de morte usa `--wait`, que não faz essas mudanças. O guardião limpa script/arquivo, mas não restaura alterações de janela se o ensaio normal morrer entre alteração e restauração.

Ambiente verificado: cargo/rustc 1.100.1; zbus resolvido 5.19.0; KWin/Plasma 6.8.3, conforme inspeção anterior e ambiente desta tarefa. `cargo tree -i tokio` respondeu `package ID specification 'tokio' did not match any packages`: não há Tokio no grafo resolvido. As dependências são locais do Cargo, sem `cargo install` ou alteração global de ferramentas.

## Arquitetura: script único, sinais e canal de comandos

O processo adquire `dev.toolbox.Spike`, caminho `/dev/toolbox/Spike`, interface `dev.toolbox.Spike`. Exporta dois métodos:

- `Report(s)`: recebe eventos e respostas como JSON, coloca em canal para o controlador.
- `Next() -> s`: fica pendente assincronamente até chegar comando; devolve idle após dez segundos e o JS renova a chamada. O relógio de renovação não consulta cursor.

O JS usa exclusivamente `callDBus` para comunicar-se com o processo. Essa inversão é necessária nesta solução porque o script não exporta um objeto servidor próprio para receber chamadas arbitrárias. Um comando cursor é colocado no canal Rust; a chamada Next pendente retorna; o JS lê `workspace.cursorPos` e as geometrias das saídas e chama Report; o processo recebe a resposta. Não há loadScript por consulta nem subscrição de cursorPosChanged.

Referências locais: `src/main.rs:18` (interface), `:20` (Next e renovação), `:46` (requisição e relógio), `bridge.js:14` (Report), `:46` (canal reverso). Eventos são enviados independentemente da sequência de comandos; somente as requisições do controlador são serializadas.

A fonte `bridge.js` é copiada para **`.runtime-<pid>.js` dentro da pasta do spike**, caminho absoluto temporário usado no load. Não é instalada em `~/.local/share/kwin/scripts`. Fluxo:

1. Garantir posse exclusiva do nome D-Bus e prontidão do guardião.
2. Se restou um script com o nome reservado `toolbox-spike-09`, descarregá-lo.
3. `org.kde.KWin /Scripting org.kde.kwin.Scripting.loadScript(path, name)` retorna ID.
4. `/Scripting/Script<ID> org.kde.kwin.Script.run()` inicia uma única vez.
5. Reutilizar o script para todos os comandos e eventos.
6. `unloadScript(name)` no fim; remover arquivo temporário.

Evidência: `src/main.rs:106–163`. O ID 0 foi observado; é um identificador retornado, não constante de implementação.

## 1. Mudança de janela ativa

`bridge.js:9–12` coleta resourceClass, caption, pid, fullScreen, output.name e internalId. `:25–30` conecta windowActivated; `:23–24` monitora janelas existentes e adicionadas. Remoções limpam referências à janela anterior/inicial (`:31–35`).

A execução final recebeu **dois eventos active**, ao focar outra janela e ao reativar a anterior. Logs confirmam caption/resourceClass como strings e PID como número, sem gravar conteúdo dos títulos. Os eventos mostraram **monitor B** e **monitor A**, respectivamente. Isso verifica o campo da saída da janela ativa; não é um ensaio de mover uma janela entre saídas. A identidade externa do PID e o texto exato do caption não foram comparados com outra ferramenta.

## 2. Entrada e saída de fullscreen

`bridge.js:20` conecta fullScreenChanged de cada janela monitorada. O teste definiu fullScreen=true na janela inicial e depois restaurou seu valor inicial false (`:54–55`). Foram recebidos **dois eventos fullscreen**, um true e outro false, mantendo a saída do monitor A na execução final.

**A confirmação é o sinal, não a leitura imediatamente depois da atribuição.** No log final, o comando fullscreen-on respondeu ainda com false e fullscreen-restore ainda com true; os eventos posteriores mostraram o estado novo. Portanto, os RTT dos comandos (0,548719 e 0,902148 ms) não medem o tempo até a janela efetivamente entrar/sair de fullscreen. O teste aguardou 200 ms entre ações, e uma consulta final confirmou o estado inicial restaurado. Não foi calculada distribuição de latência de transição fullscreen.

A conexão opcional outputChanged também está no JS (`:21`), mas **não foi exercitada por deslocamento de janela**, portanto não a classificamos como validada pelo spike.

## 3. Cursor sob demanda: método e latência

`bridge.js:38–44`: captura workspace.cursorPos e escolhe a primeira saída cuja geometria contenha o ponto, com bordas direita/inferior exclusivas. O resultado final foi `(1152, 595)`, saída **monitor A**. Não se usa integração de deltas evdev nem coordenada de janela X11.

`src/main.rs:46–73,179–190`: Instant monotônico no processo Rust, desde antes de enfileirar o comando até retirar seu Report. Inclui canais, serialização, D-Bus, execução JS, retorno e escalonamento. São **100 consultas sequenciais**, sem carregar script entre elas; percentil nearest-rank (50ª e 99ª amostras ordenadas), com teste unitário da seleção.

| Medida | Resultado final |
|---|---:|
| n | 100 |
| p50 | 0,584066 ms |
| p99 | 1,515861 ms |
| máximo | 2,452515 ms |
| consulta adicional após 12 s de repouso | 0,800876 ms, resposta recebida |

A consulta adicional verifica que o canal continuou utilizável após a renovação idle de dez segundos, com o mesmo script. Ela não entra nas 100 amostras. Não foi medido tempo de desenho/apresentação do overlay, input-to-photon, saída com escala fracionária nem mudança de geometria/hotplug. Não há garantia derivada desses resultados para carga alta ou outra sessão; outros spikes estavam autorizados em paralelo e a carga não foi isolada.

## 4. Duplicação, morte do processo e script órfão

### Resultado observado

`run.log`: segundo `loadScript` com **mesmo caminho e mesmo plugin name** retornou **-1**. O código não tenta run desse ID. O ensaio continuou atendendo consultas: um único script estava em uso. Não foi testado duplicar com nomes diferentes.

`lifecycle.log`, teste final:

```text
segunda instância: exit 1; Error: NameTaken; original_still_loaded=true
SIGKILL: processo exit -9; guardian_unloaded=true; script_remaining=false
limpeza observada após SIGKILL: 2,313123 ms
timeout 2 s: exit 124; guardian_unloaded=true; script_remaining=false
```

A duração de limpeza é **uma amostra**, desde envio de SIGKILL até uma chamada isScriptLoaded retornar false; inclui tempo de consulta e não determina instante exato do unload. O harness permite espera de até três segundos e está envolto em timeout 30.

### Proteção implementada

`src/main.rs:87–102,110–137`: guardião é um segundo processo do mesmo binário, com grupo de processos separado e nome `dev.toolbox.Spike.Guardian`. Confirma inicialização por pipe antes do load. Mantém conexão D-Bus própria; EOF no stdin indica que o processo principal fechou/morreu. Então chama unloadScript e remove a cópia temporária. A saída normal também usa unload explícito e Drop como defesa adicional.

**Armadilha encontrada e corrigida:** no primeiro teste, apenas `.name(NAME)` no builder permitiu à segunda instância continuar em fila, tocar no script e removê-lo ao terminar por timeout. A versão final usa `request_name_with_flags(DoNotQueue)` e exige `PrimaryOwner` **antes de alterar script** (`src/main.rs:110`). O teste final comprovou a recusa por NameTaken com a primeira instância preservada. Não tratar registro em fila como posse do nome.

Limites: a recuperação não foi testada matando **também** o guardião, derrubando D-Bus, reiniciando KWin ou cortando energia. Matar ambos pode deixar o script carregado até limpeza/reinício; a checagem inicial de stale é uma segunda defesa. O tempo de vida do script não deve depender exclusivamente de Drop, que não roda em SIGKILL. Não foi necessário recorrer a script por abertura, padrão relacionado ao problema histórico [Kando #855](https://github.com/kando-menu/kando/issues/855); esse issue relatava crash em Plasma 6.3.2, não demonstra reprodução ou correção universal em 6.8.3.

## 5. Foco da janela anterior e custo

`bridge.js:25–27` mantém referência anterior em windowActivated; `:56–63` seleciona uma janela normal não minimizada e depois atribui a referência anterior a workspace.activeWindow.

| Comando | Resultado | RTT final |
|---|---|---:|
| focus-other | found=true, activated=true | 1,260327 ms |
| focus-previous | found=true, activated=true | **1,782886 ms** |
| restore | restored=true | 0,877211 ms |

Os eventos active chegaram por Report, e a consulta posterior confirmou igualdade do internalId com a janela inicial. São amostras individuais de ida/volta; não são p50/p99 de foco nem medição de animação/foco de teclado na aplicação. Não foram testadas janelas minimizadas, fechadas durante a operação, outro desktop/atividade, bloqueio de sessão ou política de prevenção de roubo de foco. O JS elimina referência anterior quando recebe windowRemoved, mas essa situação não foi induzida.

## CPU e RSS em repouso

`src/main.rs:217` em diante lê somente /proc do processo e de seu guardião. Medição com janela de **12,000225327 s**, sem comandos do controlador durante a janela; o canal renovou a chamada idle uma vez. Não há polling de cursor.

```text
CLK_TCK = 100 (getconf CLK_TCK)
principal: cpu_ticks=1; VmRSS=7988 kB
guardião: cpu_ticks=0; VmRSS=7956 kB
```

Principal: `1 / 100 / 12,000225327 × 100 ≈ 0,0833%` de um núcleo. RSS combinado ≈ **15,57 MiB**, com possível compartilhamento de páginas — soma de RSS não é PSS nem memória exclusiva. Zero ticks no guardião significa nenhuma variação observada nessa resolução; não prova custo zero. Build é dev, sem otimização release. Não medimos CPU/RSS incremental do script dentro de KWin, nem carga com muitas mudanças de janela ou cursor a 144 Hz.

## Gates e evidência de limpeza

Comandos finais, saída real em `gates.log`:

```text
cargo fmt --check: exit 0, sem saída
cargo clippy --all-targets -- -D warnings: exit 0
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.19s
cargo test: exit 0
running 1 test
test tests::nearest_rank_percentile ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

O teste Cargo valida o cálculo de percentil; as propriedades KWin são verificadas pelos ensaios de sessão, não por esse teste unitário. `lifecycle.py` passou com os três cenários registrados. Execução normal terminou com `unloaded=true`, `remaining=false`; o guardião registrou false nessa saída normal porque o script já havia sido descarregado pelo principal. A consulta independente final `isScriptLoaded("toolbox-spike-09")` retornou `b false`; não restaram arquivos `.runtime-*.js` na pasta.

## Licenças, riscos e recomendação

Código do spike é novo; não foi copiado de Kando. As expressões de licença declaradas dos pacotes diretos, conferidas nos Cargo.toml publicados: **zbus 5.19.0: MIT**; **async-channel 2.5.0, async-io 2.6.0 e futures-lite 2.7.0: Apache-2.0 OR MIT**; **serde_json 1.0.154: MIT OR Apache-2.0**. Isso não substitui auditoria de todas as dependências transitivas antes de distribuir produto.

**Reusar o desenho**, separando API de contexto, canal de comandos e gerenciamento de vida. Evitar polling de cursor contínuo e load/run por gesto. Antes de incorporar: limite de tamanho/frequência dos eventos, autenticação/validação dos remetentes do mesmo usuário, IDs de requisição e confirmação de transições assíncronas, política de janela desaparecida, testes de reinício do compositor e recuperação quando guardião também morre. Captions contêm informação potencialmente privada: não persistir por padrão; este spike já omite seus valores dos logs.

Perguntas abertas: estabilidade por horas/dias; custo dentro de KWin; saída correta em layouts com escala mista, rotação e hotplug; foco de jogos fullscreen e janelas em outro desktop; reconexão após reinício de KWin; integração com spike 08 sem roubar foco. Nenhum desses resultados foi presumido a partir das amostras atuais.

## Referências

- Evidência primária executável: `research/spikes/kwin/{src/main.rs,bridge.js,lifecycle.py}` e logs da mesma pasta.
- [KWin scripting API](https://develop.kde.org/docs/plasma/kwin/api/), consultada nesta tarefa: propriedades e sinais usados; a confirmação de comportamento vem da execução local.
- [Kando issue #855](https://github.com/kando-menu/kando/issues/855); contexto anterior em `docs/research/02-kando.md`.
- Fonte local resolvida zbus 5.19.0: `src/connection/builder.rs` e `src/blocking/connection/mod.rs`, posse de nome e request_name_with_flags. [API publicada](https://docs.rs/zbus/5.19.0/zbus/blocking/struct.Connection.html).
