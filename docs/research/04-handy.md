# 04 — Handy como serviço externo de ditado

Consulta em 02/12/2026. Fase 0, análise estática: não iniciamos gravação, CLI de controle, downloads de modelos nem instalação de dependências. Não compilado: cargo/rustc não estão disponíveis no PATH. Nenhum commit criado.

## Resumo executivo

**Recomendação: reusar Handy como aplicativo externo; não embutir nem forkar inicialmente.** Seu CLI real aceita `--toggle-transcription`, `--toggle-post-process` e `--cancel`. O plugin de instância única encaminha argumentos para o processo existente. É possível simular push-to-talk com duas chamadas toggle, mas **não há start/stop idempotentes nem consulta de estado no CLI auditado**. Portanto, a integração inicial deve declarar essa limitação; para push-to-talk confiável, propor upstream uma interface explícita de início/fim/estado com confirmação.

O checkout atual usa Tauri 2, Rust, React/TypeScript e transcribe-cpp/GGUF. Parakeet V3 inclui português, mas licença dos pesos é CC-BY-4.0, separada da MIT do Handy. No KDE Wayland, o código evita wtype e prefere kwtype quando disponível; clipboard e ferramentas de injeção continuam dependendo da configuração do usuário. Não é seguro concluir “instalar Handy resolve automaticamente a inserção no KDE”.

## Snapshot, licença e stack

Clone `research/repos/Handy`, profundidade 50. HEAD `e95d488805ed95268f5f0e7482b806c4d9851d51`, 27/11/2026. Caminhos `src-tauri/...` e demais evidências abaixo são relativos a esse checkout.

| Evidência | Constatação |
|---|---|
| `LICENSE:1–21`; `src-tauri/Cargo.toml:7` | **MIT**, copyright 2025 CJ Pais; preservar aviso de copyright e licença em cópias substanciais. Não torna todos os modelos/dependências MIT. |
| `src-tauri/Cargo.toml:32` | Tauri 2.11.5; no Linux, integração de janela/webview sujeita a WebKitGTK e compositor. |
| `package.json:45–71` | React 18.3.1, TypeScript/Vite; não é uma biblioteca Rust simples de ASR. |
| `src-tauri/Cargo.toml:83–89,179–189` | transcribe-cpp 0.5.0; modelos passam por GGUF/ggml; backend Vulkan habilitado para Linux. Isso não prova offload efetivo na RX 6600 nem desempenho. |
| `src-tauri/Cargo.toml:105–106` | Plugins global-shortcut e single-instance 2.3.2. |
| Commit `792625e`, PR #2573 | Atualização recente de transcribe-cpp; documentação antiga de motores/modelos pode divergir do estado auditado. |
| Commit `e95d488`, PR #2580 | Conexão direta com provedores de pós-processamento loopback. |

A página handy.computer divulga ditado local e uso de tecla pressionada. Esse material de apresentação não define a semântica do CLI: a fonte prevalece. Também não se deve confundir transcrição local com pós-processamento por provedor remoto.

## CLI confirmado no código

`src-tauri/src/cli.rs:4–77` deriva Parser do clap. Campos snake_case com `#[arg(long)]` originam opções kebab-case:

| Opção | Efeito verificado |
|---|---|
| `--toggle-transcription` | Alterna gravação normal. |
| `--toggle-post-process` | Alterna gravação com pós-processamento. |
| `--cancel` | Cancela operação corrente na instância existente; não significa concluir e inserir texto. |
| `--start-hidden`, `--no-tray`, `--debug` | Comportamento de inicialização; não reconfiguram por si a instância existente. |
| `--transcribe-file` / `-f`, `--model`, `--device-index`, `--list-devices`, `--list-models`, `--repeat`, `--json` | Caminho headless de arquivo/listagem/benchmark. Não fornecem start/stop do microfone nem status de gravação. |

O README confirma as opções de controle em `README.md:90–112`. Não foram encontradas opções `--start-recording`, `--stop-recording` ou `--status` no parser auditado. Não inventar flags a partir dos comandos internos Tauri.

### Instância única e IPC

`src-tauri/src/lib.rs:907–932`: inicializa `tauri_plugin_single_instance`; callback verifica os argumentos e chama `signal_handle::send_transcription_input`, ou cancelamento. A segunda instância transmite argumentos e sai. Se ambas as flags toggle forem passadas, o `if/else if` dá precedência a `--toggle-transcription`; não são duas ações.

O fonte do pacote publicado **tauri-plugin-single-instance 2.3.2** foi consultado em memória, sem instalação: `src/platform_impl/linux.rs:25–28,57–79` usa barramento D-Bus de sessão, interface `org.SingleInstance.DBus` e método `ExecuteCallback` para transmitir argv/cwd. Esse transporte é detalhe do plugin, não uma API Handy de estado/controle estável. Preferir o executável oficial a construir dependência num nome D-Bus interno.

`src-tauri/src/lib.rs:907–912` exclui o modo headless da instância única para não perder comandos de arquivo quando a GUI está aberta. `lib.rs:1154` trata o toggle no primeiro lançamento: o comentário referencia issue **#2554**, em que o comando era ignorado sem Handy previamente aberto. A correção está presente no HEAD, mas é necessário verificar a versão distribuída/instalada antes de depender dela. O encerramento do processo CLI não confirma que o microfone já começou a gravar.

`src-tauri/src/signal_handle.rs:18–23,27–35`: SIGUSR2 alterna ditado em Unix. **Não usar SIGUSR1 no Linux:** foi removido por conflito com garbage collector WebKitGTK, issue **#1660**, que causava gravações fantasmas. O CLI é a alternativa para pós-processamento.

## Push-to-talk: o que é e o que o CLI permite

Internamente existem Toggle, PushToTalk e HoldOrToggle, documentados em `src-tauri/src/transcription_coordinator.rs:216,252` e `src-tauri/src/settings.rs:410–415`. Entretanto, `transcription_coordinator.rs:677–687` define explicitamente a entrada externa como `ShortcutActivation::Toggle`, pressionamento verdadeiro e duração zero, isenta de debounce. Mudar a configuração do atalho para push-to-talk **não converte o CLI** em eventos press/release.

Mapeamento possível, como proposta:

1. ToolBox detecta BTN_EXTRA pressionado e aguarda limiar T para distinguir do avançar curto.
2. Se chega a T ainda segurado, executa `handy --toggle-transcription` uma vez e marca sessão local como iniciada pelo ToolBox.
3. Ao soltar após longo, executa a mesma opção uma segunda vez; Handy encerra e transcreve **se estava gravando**.
4. Se solta antes de T, reemite avançar e não chama Handy. Se deseja pós-processamento, usar consistentemente `--toggle-post-process` no par.

Isso é push-to-talk **simulado**, com início em T, não no instante do press. É incompatível com capturar garantidamente a fala desde o press mantendo curto = ação original. Também é possível oferecer toggle puro no longo, sem segunda chamada no release, mas muda o comportamento esperado e precisa de decisão de UX.

### Riscos de dessincronização e mitigação

- Handy já gravava por outro atalho: primeira chamada pode parar; segunda pode iniciar outra gravação e deixá-la ativa.
- Falha de inicialização, modelo descarregado/carregando, permissão de microfone ou operação ocupada: primeira chamada pode não ter o efeito esperado; a segunda não é um stop idempotente.
- Soltura durante cold start: processos concorrentes, entrega e processamento podem acontecer em ordem desfavorável. Serializar chamadas no ToolBox reduz concorrência, mas não prova prontidão do áudio.
- Escape/cancelamento, outro toggle, crash ou reinício entre press/release invalidam a paridade local. Não tentar “corrigir” enviando toggles cegos.
- ToolBox morre enquanto grava: o release não chega ao Handy. Precisa haver cancelamento manual visível no Handy; watchdog que só conhece estado local também não garante verdade do processo remoto.

Mitigação inicial: Handy já aberto; uma operação ToolBox por vez; indicar estado como estimado, não confirmado; botão cancelar explícito; não intercalar atalhos de outros controladores durante o gesto. Não garantir correção absoluta por essas medidas. Solução robusta a propor upstream: `start(session_id)`, `stop(session_id)`, `status`, respostas/eventos de estado e política para reentrada. Fork MIT é possível se upstream não atender, mas manutenção adicional só se esse requisito for obrigatório.

## Inserção de texto no Wayland/KDE

`src-tauri/src/clipboard.rs:168–193,246–281,629–650` confirma detecção de ferramentas e tratamentos por compositor:

- Modo direto automático no KDE Wayland: prefere **kwtype**, descrito pelo código como KDE Fake Input; executa processo externo. A alegação do comentário não foi validada por teste do protocolo nesta máquina.
- **wtype** é evitado em KDE/GNOME; o fonte registra ausência de `zwp_virtual_keyboard_manager_v1` nesses compositores. Não recomendar wtype como solução universal para Plasma.
- Fallback de digitação direta: **dotool**, depois **ydotool** quando disponíveis. Esses caminhos podem requerer uinput/daemon/permissões; instalar um executável não comprova que ele pode injetar.
- Clipboard: há escrita por **wl-copy** e caminho de colagem com combinação de teclas; `clipboard.rs:956–988` seleciona fluxo de paste e restauração. Colocar texto no clipboard não injeta automaticamente Ctrl+V numa janela Wayland. O usuário pode colar manualmente se esse for o fallback escolhido.
- Existem configurações de paste Direct, CtrlV, ShiftInsert, CtrlShiftV, None e ExternalScript (`settings.rs:163` em diante). Não executar script configurado desconhecido nem assumir que todas as aplicações aceitam a mesma combinação.

ToolBox não deve ganhar acesso root para contornar essas dependências. Na UX, abrir radial que toma foco antes de disparar ditado pode trocar o destino da colagem: preservar/recuperar contexto explicitamente e testar terminais, navegador e campos protegidos. A captura do mouse e a inserção do texto são problemas separados.

### Verificação local adicional, somente leitura

```text
command -v handy: /usr/bin/handy
pacman -Q handy-bin: handy-bin 0.10.2-1
command -v kwtype wtype dotool ydotool wl-copy: nenhum caminho encontrado
```

O Handy já está instalado, mas não foi executado nem inspecionada sua configuração privada. Ausência dessas ferramentas no PATH observado **não prova falha de todas as modalidades**; pode haver configuração alternativa, clipboard interno ou outro ambiente de lançamento. Tampouco a versão do pacote prova que seu binário é idêntico ao HEAD auditado.

## Parakeet V3, português e recursos

`src-tauri/src/catalog/catalog.json:407–454`: modelo `parakeet-tdt-0.6b-v3`, repositório `handy-computer/parakeet-tdt-0.6b-v3-gguf`, revisão `85ac09ea12fc4b1112fa76810059364bc6adc9de`, licença **CC-BY-4.0**, idioma `pt` e languageDetection=true. O catálogo anuncia 627M parâmetros, Q8_0 como quantização padrão da entrada, além de F32/F16/Q6_K/Q5_K_M/Q4_K_M. O cartão original NVIDIA também identifica CC-BY-4.0 e português entre 25 idiomas. Preservar atribuição dos pesos; não redistribuir sob MIT por associação com o aplicativo.

`src-tauri/src/managers/model.rs:787–791` contém migração de modelos Parakeet V3 antigos para GGUF; o backend atual difere de instruções antigas de ONNX. `managers/transcription.rs:2325` observa que V3 ignora hints de idioma e autodetecta. Suporte a português não demonstra precisão em PT-BR, nomes próprios e code-switching nesta máquina; corpus local futuro é necessário.

### RAM/VRAM: separar disco, relatos e medição

- Catálogo: Q8_0 = **739.508.576 bytes** (~705 MiB) em disco; F16 = 1.255.869.856; F32 = 2.508.435.616. Esses números **não são consumo de RAM nem VRAM**.
- Issue [#1792](https://github.com/cjpais/Handy/issues/1792): usuário relata ~110 MB RSS ao iniciar e, após quatro dias, 591.200 kB RSS + 2.078.708 kB swap, versão 0.9.4/CachyOS/Hyprland. É relato histórico de crescimento do processo, não orçamento do modelo nem benchmark desta máquina; a página consultada marca o issue como fechado.
- Issue [#1279](https://github.com/cjpais/Handy/issues/1279): relato distinto de crescimento do WebKitWebProcess durante transcrição Linux. Não somar ambos como um consumo típico.
- Não foi localizada nesta pesquisa uma medição reproduzível de VRAM do Handy atual com RX 6600 + Parakeet V3. Vulkan habilitado no build Linux não demonstra ocupação específica nem obriga uso da GPU.

Futura validação: medir RSS/PSS de todos os processos e VRAM com modelo frio/quente, após unload, gravação e pós-processamento; medir tempo até pronto e latência final no Ryzen 5 5500. Não dimensionar a integração a partir de tamanho de download ou multiplicar relatos antigos por fatores arbitrários.

### Descarregamento por inatividade

`src-tauri/src/settings.rs:150–160`: Never, Immediately, Min2, **Min5 padrão**, Min10, Min15, Hour1 e Sec15 de debug. `managers/transcription.rs:310–365`: watcher verifica a cada dez segundos, renova atividade enquanto grava ou processa arquivo, e descarrega quando excede o timeout. Immediately é tratado após transcrição, evitando unload no meio de gravação. `managers/transcription.rs:444–449` descreve espera pela saída do worker.

Logo, o timeout não é uma garantia de descarregamento no milissegundo exato; haverá granularidade do watcher e tempo do unload. Liberar modelo reduz sua parcela de recursos, mas não implica encerrar GUI/WebKit nem zerar RSS. A próxima gravação pode sofrer cold start; avaliar modelo sempre carregado versus economia de memória.

## Pós-processamento LLM

`src-tauri/src/settings.rs:731–829` define provedores; `llm_client.rs:449,593` monta `/chat/completions` ou `/messages`:

| Provedor | Base URL padrão | Formato |
|---|---|---|
| OpenAI | `https://api.openai.com/v1` | OpenAI Chat Completions |
| Z.AI | `https://api.z.ai/api/paas/v4` | Compatível OpenAI |
| OpenRouter | `https://openrouter.ai/api/v1` | Compatível OpenAI |
| Anthropic | `https://api.anthropic.com/v1` | Messages |
| Groq | `https://api.groq.com/openai/v1` | Compatível OpenAI |
| Cerebras | `https://api.cerebras.ai/v1` | Compatível OpenAI |
| AWS Bedrock Mantle | `https://bedrock-mantle.us-east-1.api.aws/v1` | Compatível OpenAI |
| Custom | `http://localhost:11434/v1`, editável | OpenAI por padrão; há seleção de formato |

Apple Intelligence aparece apenas em macOS ARM64, portanto não é opção nativa deste alvo Linux. Custom permite servidor local compatível, como Ollama com interface apropriada; não significa suporte a todo endpoint/modelo sem configuração. Commit e95d488 e `llm_client.rs:274` evitam proxy para loopback. **Quando o provedor é remoto, o texto transcrito sai da máquina**; a promessa de áudio local não deve ser estendida ao pós-processamento. Nenhuma chave ou configuração privada foi consultada.

## Distribuição Arch/AUR/Flatpak e issues KDE

Consulta direta à API AUR em 02/12/2026 retornou **handy 0.10.2-1** (fonte upstream GitHub) e **handy-bin 0.10.2-1** (URL handy.computer). São pacotes AUR; isso não demonstra revisão oficial Arch nem qualidade do PKGBUILD. Não houve instalação. O workflow `/.github/workflows/build.yml:699–701` publica `.deb`, `.AppImage` e `.rpm`; não são pacotes Arch nativos.

Flatpak: issue **#1555** acompanha Wayland e publicação Flathub; sua existência não comprova publicação. Consulta `https://flathub.org/api/v2/appstream/com.pais.handy` retornou **HTTP 404**. Conclusão limitada: não foi confirmado pacote Flathub nesse ID/endpoint; não afirmar que inexiste sob qualquer outro nome nem recomendar instalação fictícia. Packaging em PR/fork também não equivale a versão oficial publicada.

Issues relevantes e escopo:

- [#1729](https://github.com/cjpais/Handy/issues/1729): travamento AppImage em CachyOS/KDE Wayland ao interagir com controles; relato aponta backend GTK como variável. Não reproduzido e não é prova de falha na RX 6600.
- [#1555](https://github.com/cjpais/Handy/issues/1555): discussão de inserção, atalhos e Flatpak; útil para acompanhar lacunas, sem tomar sugestões como funcionalidades lançadas.
- [#1660](https://github.com/cjpais/Handy/issues/1660): conflito SIGUSR1/GC; restrição incorporada no fonte auditado.
- [#2554](https://github.com/cjpais/Handy/issues/2554): toggle no primeiro lançamento; tratamento presente no fonte auditado.
- `README.md:429–448` discute renderer WebKitGTK: >=2.54 prefere shared memory, versões anteriores desabilitam DMA-BUF; referencia #2166 para atualização parcial de overlay. São workarounds documentados, **nenhuma variável de ambiente foi alterada** nesta pesquisa.

## Decisão e perguntas em aberto

**Reusar externamente** mantém ASR, modelos, atualizações e UX no Handy. **Inspirar-se** na separação entre coordenador de estado e atalhos. **Forkar apenas se** start/stop confirmado for requisito imediato e upstream não oferecer API adequada. Não descartar por bugs históricos sem testar a versão alvo.

Pendências: a versão instalada contém correção #2554? Qual modo de inserção já está configurado e funciona no Plasma? Usuário quer ditado enquanto segura após T ou toggle por gesto longo? Qual tolerância ao cold start e perda dos primeiros T ms? Qual RAM/VRAM real e precisão PT-BR? Será necessário kwtype ou helper uinput, e com quais permissões específicas? Essas perguntas não autorizam instalar, gravar ou mudar configurações.

## Referências

- [Handy no commit auditado](https://github.com/cjpais/Handy/tree/e95d488805ed95268f5f0e7482b806c4d9851d51), arquivos/linhas acima; [site oficial](https://handy.computer/).
- [Plugin single-instance 2.3.2: fonte Linux](https://docs.rs/crate/tauri-plugin-single-instance/2.3.2/source/src/platform_impl/linux.rs); pacote publicado consultado via API crates.io, sem instalação.
- [Parakeet V3 original, licença e idiomas](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3); [GGUF usado pelo catálogo](https://huggingface.co/handy-computer/parakeet-tdt-0.6b-v3-gguf).
- [AUR handy](https://aur.archlinux.org/packages/handy), [AUR handy-bin](https://aur.archlinux.org/packages/handy-bin); [API AUR consultada](https://aur.archlinux.org/rpc/v5/search/handy?by=name).
- [Consulta Flathub com 404](https://flathub.org/api/v2/appstream/com.pais.handy), resultado registrado na consulta desta data.
- Issues #1279, #1555, #1660, #1729, #1792 e #2554 estão vinculadas nas seções correspondentes.
