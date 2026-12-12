# Task 3 — Captura, conta-gotas e OCR

Implementação na branch `f3/captura`, sem alterar menus padrão, unidade instalada ou configuração real do usuário. Integração dos menus fica com o orquestrador. Não foi aberto diálogo do portal nem alterado o clipboard real durante o desenvolvimento.

## Uso e consentimento

Ações de exemplo para itens de menu TOML (inserir no nível escolhido pelo orquestrador):

```toml
[[menu.items]]
label = "Capturar região"
action = { type = "screenshot", region = true }

[[menu.items]]
label = "Capturar tela"
action = { type = "screenshot", region = false, directory = "~/Imagens" }

[[menu.items]]
label = "Copiar cor HEX"
action = { type = "pick_color", format = "hex" } # também rgb ou hsl

[[menu.items]]
label = "Texto do recorte (local)"
action = { type = "ocr", language = "auto" }
```

`cloud_consent` é um campo da ação **dentro da configuração TOML**, desativado quando omitido. O aceite anterior do login para ditado não autoriza enviar pixels. Exemplo de opt-in, que o usuário pode escolher adicionar:

```toml
[[menu.items]]
label = "Texto do recorte (ChatGPT se não houver Tesseract)"
action = { type = "ocr", language = "auto", cloud_consent = true }
```

O modelo pode ser escolhido com `model = "id-do-modelo"` nessa ação. Quando omitido, usa a escolha automática já existente do provedor SIWC; a disponibilidade efetiva de visão depende do modelo e da conta. Falha retorna aviso, sem copiar uma resposta parcial nem instalar dependências. Nenhuma imagem foi enviada para serviço real nos testes.

Tesseract tem preferência se o executável já existir no PATH. O auxiliar consulta os idiomas instalados: `auto` usa `por+eng`, `por` ou `eng`, nessa ordem de disponibilidade. Outra combinação pode ser declarada com `language = "por+eng"`; se os dados não existirem, a operação falha claramente. Não há instalação, download de modelos ou fallback remoto após uma falha do Tesseract. Sem Tesseract, o ChatGPT só é contatado quando `cloud_consent = true`. Se o config tem `[dictation.providers.chatgpt]` com `consent = false` explícito, o OCR remoto é recusado mesmo assim, com o aviso "OCR remoto bloqueado: consentimento do ChatGPT revogado no config"; `consent` omitido não interfere.

Capturas são arquivos novos, por padrão em `$HOME/Imagens`, com publicação exclusiva e nomes `captura-<timestamp>-<n>.png`. Aceita pasta absoluta ou `~/...`. Cor e OCR substituem o clipboard por escolha explícita da ação; a propriedade da seleção fica viva no daemon. Um cancelamento ou erro preserva o clipboard anterior. O OCR apenas transcreve e copia: não cola, executa instruções ou responde ao conteúdo da imagem.

## Portal e execução

Usa exclusivamente `org.freedesktop.portal.Screenshot.Screenshot` e `PickColor`. A assinatura de `Request.Response` acontece antes da chamada; token e caminho são previstos para evitar perder respostas rápidas. Cancelamento (`1`) é distinguido de falha; após 60 s pendentes envia `Request.Close`. Chamadas D-Bus têm prazo de 5 s. Sem polling periódico nem Tokio. Um diálogo por vez, numa thread própria, sem prender input ou o worker do ditado.

Em portal versão 3, usa `AvailableTargets`/`target` quando suportados. Em versão 2, `interactive=true` é uma dica de personalização: o usuário pode precisar escolher a região na interface do compositor. Não há garantia de seleção automática de região nos portais antigos. O conta-gotas retorna sRGB e a conversão local gera HEX, RGB ou HSL, validando valores finitos em `[0,1]`. Fonte primária: [interface Screenshot](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Screenshot.html).

Salvar em Imagens e executar Tesseract usa o mesmo executável em modo privado, iniciado por `systemd-run --user --collect --quiet --wait --pipe`, com `MemoryMax=1G`, `RuntimeMaxSec=60`, `NoNewPrivileges=yes` e `PrivateNetwork=yes`. Assim o auxiliar não herda `ProtectSystem=strict` do daemon. O argv é literal, sem shell; imagem/configuração do pedido seguem por stdin, nunca por argumentos ou logs. Fallback direto somente se `systemd-run` não existir; nesse caso o sandbox original pode impedir gravação e gera aviso. Não afrouxa a unidade do daemon.

Na integração com a Task 4, o lançamento ficou num módulo só (`crates/toolbox-linux/src/isolated.rs`): o mesmo argv do `systemd-run`, o fallback só em `NotFound`, o encerramento do grupo de processos (só enquanto o líder não foi recolhido) e a saudação `toolbox-capture-worker/1`, que separa falha do isolamento (a unidade nem subiu) de falha do trabalho. O auxiliar ignora `SIGXFSZ` (passar do teto de arquivo vira `EFBIG` e o temporário é apagado) e grava com o prefixo `.toolbox-parcial-`; sobras com mais de 1 h na pasta de capturas são apagadas na gravação seguinte. Cor e texto do OCR vão para o clipboard pelo monitor do histórico do daemon; só com o histórico desligado a captura abre uma conexão própria ao compositor.

O auxiliar limita seu espaço virtual a 1 GiB (igual ao `MemoryMax=1G` da unidade), CPU a 30 s e tamanho de arquivo a 32 MiB. PNG recebido tem teto de 32 MiB/40 megapixels (cobre 8K e duas telas 4K) e dimensões máximas de 16384; lê só arquivo regular sem seguir symlink final. É uma checagem estrutural do cabeçalho, não uma auditoria completa do PNG. O Tesseract interpreta o conteúdo apenas no auxiliar limitado. Texto OCR tem teto de 2 MiB; stdout/JSON são limitados. O processo transitório e seus descendentes têm o teto de memória/prazo do serviço.

Dependência de produção adicionada: `tempfile` (MIT OR Apache-2.0, defaults desativados), já presente como dependência de teste. D-Bus, JSON, base64, HTTP e PNG de teste reutilizam dependências existentes. Nenhum pacote instalado no sistema.

## Validação automática e manual

Testes automáticos usam cores/URIs sintéticas, PNG gerado no teste, diretório temporário, executável Tesseract falso criado pelo teste e servidor HTTP em loopback com credenciais fictícias. Há teste do argv do serviço, ausência de consentimento de imagem, corpo multimodal, leitura de idiomas instalados e publicação de duas capturas sem sobrescrita. O teste de integração do binário usa apenas `--toolbox-capture-worker`, sem daemon/compositor.

**Comandos manuais, não executados por este agente:** após compilar, o usuário pode abrir exatamente um diálogo por comando. O resultado é descartado: não cria uma cópia adicional nem altera clipboard. O próprio portal pode produzir seu arquivo temporário de captura.

```bash
systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 target/debug/toolboxd portal-check region
systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 target/debug/toolboxd portal-check screen
systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 target/debug/toolboxd portal-check color
```

Escolher/cancelar uma vez, conferir retorno em até cerca de 65 s. Não repetir em laço. Estes comandos são para o binário desta worktree, sem iniciar/reiniciar o daemon instalado. O caminho do binário pode variar se `CARGO_TARGET_DIR` estiver configurado; usar o executável recém-compilado correspondente. Testes reais de salvamento sob a unidade e de OCR remoto permanecem manuais e não foram realizados com imagens/conta do usuário.

## Saída real dos gates desta entrega

- `cargo fmt --all --check`: exit 0, sem saída.
- `CARGO_BUILD_JOBS=1 cargo clippy --workspace --all-targets -- -D warnings`: exit 0, `Finished dev profile` em 1,00 s na verificação final.
- Três execuções de `systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 env CARGO_BUILD_JOBS=1 cargo test --workspace`: exit 0 nas três. Em cada uma: core 97 aprovados; Linux 183 aprovados e 12 ignorados; radial 8 aprovados; daemon 137 aprovados e 1 ignorado; integração do auxiliar 1 aprovado. Total **426 aprovados, 0 falhas, 13 ignorados preexistentes**, por execução. Logs locais: `/tmp/toolbox-cap-B-final1.log`, `final2.log` e `final3.log` com o mesmo prefixo.
- `git diff --check`: exit 0.

Pendências de validação: interação real com portal KDE/escala e cancelamento; captura salva sob a unidade instalada; qualidade de Tesseract real e disponibilidade de visão por modelo/conta. Nenhum teste real de compositor ou serviço remoto foi realizado, conforme o escopo. Commit pendente do orquestrador.
