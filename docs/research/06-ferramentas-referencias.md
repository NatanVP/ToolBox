# 06 — Ferramentas, referências de produto e planos B de transcrição

Consulta em **2 de dezembro de 2026**. Alvo informado: CachyOS, KDE Plasma 6.8/Wayland, Ryzen 5 5500, RX 6600 8 GB, 144 Hz e múltiplos monitores. **Não houve execução desses apps no alvo.** Features anunciadas por terceiros são identificadas como documentação, não teste realizado. Prioridades e escolhas de arquitetura são recomendações desta pesquisa.

## Resumo executivo

**Recomendação: inspirar-se na seleção rápida de Raycast/PowerToys e no tratamento de autocorreções do Wispr Flow; reusar Handy externamente no MVP.** Começar por poucas ações frequentes, com comportamento previsível e sem IA obrigatória. Não tentar portar a suíte PowerToys inteira nem reproduzir o catálogo Jellykit.

As implementações do PowerToys são MIT, mas dependem fortemente de APIs Windows: portar comportamento e algoritmos selecionados é plausível; recompilar sua UI no Linux não é a estratégia. Jellykit não apresentou licença/repositório de seu código nas páginas verificadas: usar como referência de organização e tarefas, sem copiar código. Raycast e Wispr Flow são referências proprietárias; ideias públicas não concedem direito sobre código, marcas ou assets.

Planos B, se o Handy não atender: **Vocalinux externo** pela orientação Linux/Wayland; **Unhush externo** pela interface de acionamento e endpoints; **Murmur** para aprender arquitetura Rust e reescrita local, com ressalva Wayland; **whisper.cpp** como motor, se futuramente houver motivo suficiente para assumir toda a cadeia de ditado.

## 1. Jellykit: inventário e situação de reuso

A [home](https://jellykit.site/) anuncia 546 ferramentas e 12 categorias, enquanto a navegação mostra 13 famílias incluindo Career. As contagens das famílias se sobrepõem; **não devem ser somadas como total único**. O número anunciado não foi auditado ferramenta a ferramenta. A lista abaixo registra as ferramentas/famílias verificadas nas páginas de catálogo, em português e de forma condensada; os links levam às listas completas, não a uma promessa de inclusão no ToolBox.

| Família e quantidade exibida | Ferramentas verificadas de interesse |
|---|---|
| [Imagens — 99](https://jellykit.site/images/) | Editor de fotos, moldura de screenshot, compressão, conversão PNG/JPEG/WebP/AVIF, redimensionamento, corte, rotação, metadados EXIF/GPS, remoção de metadados, otimização, processamento em lote, GIFs, favicon/ICO, ícones de app, remoção de fundo sólido/branco, extração de assinatura, chroma key, memes, texto sobre imagem, ASCII art, spritesheet, imagem placeholder, Base64, extração de frames, captura de webcam, fundos/gradientes/padrões. |
| [PDF — 61](https://jellykit.site/pdf/) | Visualizar/editar/anotar, juntar/dividir, comprimir, extrair/excluir/reordenar/rotacionar/duplicar páginas, inverter ordem, assinar, imagens↔PDF, texto, metadados, marcas d'água, numeração/Bates, comparar, redigir com remoção de conteúdo, inspecionar fontes/anexos/cores/estrutura, converter DOCX/PPTX/HTML/Markdown, proteger/trocar senha, booklet/N-up, recortar/redimensionar margens, intercalar frente/verso. Funções de desbloqueio do catálogo **não são recomendação de contornar proteção**. |
| [Dados — 38](https://jellykit.site/data/) | CSV Studio, JSON Studio, análise/limpeza/gráficos de CSV, duplicatas, valores ausentes, separar/unir colunas, ordenar/filtrar, CSV↔JSON, CSV↔TSV, delimitadores, validar/formatar CSV, estatística/desvio/percentis, YAML↔JSON, validar/minificar/ordenar/explorar JSON, schema, diff, flatten/unflatten, escape/unescape, JSONPath, TypeScript, INSERT SQL e dados fictícios. |
| [Desenvolvimento — 134](https://jellykit.site/developer/) | Regex/teste e padrões, diff, JWT, Base64, URL encode/decode, entidades HTML, hashes/HMAC, UUID/Nano ID, timestamps, formatar/minificar SQL, formatar YAML e converter YAML↔JSON. |
| [Texto — 68](https://jellykit.site/text/) | Editor/prévia Markdown, limpeza de texto, análise de palavras/frases/parágrafos e tempo de leitura, contagem de palavras/caracteres/bytes, maiúsculas/minúsculas e estilos de identificadores, deduplicar/ordenar linhas. |
| [Design — 45](https://jellykit.site/design/) | Seletor e conversor de cor HEX/RGB/HSL/HSV/OKLCH, paletas, gradientes CSS, sombras, border-radius, contraste WCAG, escala tipográfica, combinações de fontes, visualizar SVG. |
| [Arquivos — 17](https://jellykit.site/files/) | Inspetor de tipo/assinatura/metadados/hex, ZIP abrir/criar/extrair, detector por conteúdo, tamanho de pastas, renomeação em lote, duplicatas por hash, comparação binária, contagem por tipo, contact sheet e imagens em lote. |
| [Utilitários — 90](https://jellykit.site/utilities/) | Unidades (comprimento, massa, temperatura, velocidade, área), proporção de imagem, epoch/timestamp, juros compostos e QR para texto, URL, Wi-Fi e contato. |
| [Negócios — 32](https://jellykit.site/business/) | Fatura, recibo, orçamento, conta simples, relatório de despesas, packing slip, margem/markup/lucro e QR. |
| [Social — 33](https://jellykit.site/social/) | Imagem e redimensionamento para redes, presets de post/story/header, contador de caracteres por plataforma, formatação de legendas/hashtags e limpeza de parâmetros de rastreamento de URL. |
| [Segurança — 36](https://jellykit.site/security/) | Gerador de senhas e redação/ocultação de texto, como destaques da categoria. Não foi auditada a qualidade criptográfica. |
| [Mídia — 41](https://jellykit.site/media/) | Inspeção de áudio/vídeo, waveform, corte WAV, metadados, extração de frames/thumbnails, vídeo→GIF, frames de GIF, espectrograma, extrair áudio, volume e fades. |
| Career — 1 | Família presente na navegação; a página correspondente não ficou acessível na consulta. Nome e implementação da ferramenta **não confirmados**. |

A [página de contato](https://jellykit.site/contact/) identifica Abhinav Jha. Não encontrei link de repositório ou licença do produto na home, contato e privacidade, nem na busca pública realizada. **“Não localizado” não significa “não existe”. Licença exata do código: não identificada; nenhuma permissão de cópia confirmada. Recomendação: inspirar.**

O [centro de privacidade](https://jellykit.site/privacy/) afirma processamento no navegador via JS/WASM/Canvas/workers e operação offline após cache; isso é alegação documentada, não inspeção de rede nesta pesquisa. Declara Umami próprio para visitas e limitações de memória, formatos e OCR offline. Para ToolBox, adotar tarefas pequenas locais, favoritos e preview; não repetir afirmações como “zero rede” sem medir a implementação. Não confundir software gratuito com software aberto.

## 2. Wispr Flow: comportamentos públicos úteis

O [Smart Formatting & Backtrack](https://docs.wisprflow.ai/articles/5373093536-how-do-i-use-smart-formatting-and-backtrack) documenta remoção de tentativas abandonadas e substituição por autocorreções claras, preservando casos ambíguos e frases em que “actually” não representa correção. Há modos/campos onde a saída permanece sem formatação. **Inspirar esse limite conservador**, em vez de “melhorar” livremente tudo que foi falado.

O [Auto Cleanup](https://docs.wisprflow.ai/articles/4283510616-Auto-Cleanup%3A-control-how-much-Flow-edits-your-dictation) expõe níveis None/Light/Medium. A [documentação do dicionário](https://docs.wisprflow.ai/articles/4052411709-Teach-Flow-your-words-with-the-dictionary) permite termos técnicos, nomes e correções recorrentes. O [changelog](https://wisprflow.ai/whats-new) descreve recuperar a versão bruta com “Undo AI edit”. Esses são comportamentos a avaliar, não evidência de precisão em português ou de execução offline.

Requisitos derivados para ToolBox: preservar original, permitir desativar reescrita, oferecer glossário, resolver autocorreções sem inventar, preservar identificadores e nunca responder/executar o conteúdo ditado. Modos de **ditar texto** e **dar comandos ao app** precisam de ativação inequívoca; não interpretar automaticamente uma frase como autorização de ação. O prompt e os casos de avaliação estão em [05-ia-assinaturas.md](05-ia-assinaturas.md).

Licença: produto proprietário sob [Wispr Terms of Service, atualizados em 19/08/2026](https://wisprflow.ai/terms-of-service), **nenhuma licença aberta de implementação verificada**. **Inspirar**, sem copiar código, interface literal, sons, marca ou prompts privados. Não fazer acesso a endpoints não publicados.

## 3. PowerToys: MIT, mas com fronteira Windows

Checkout: `research/repos/codex2-evidence/PowerToys`, commit `7c59a32c7202650c69f82e47aa35033fd9cb63c2`, 02/12/2026. Licença exata do repositório: **MIT**, `LICENSE:1–21`. Preservar copyright/licença ao copiar trechos; revisar avisos e licenças das dependências e assets separadamente. O Image Resizer preserva atribuição a Brice Lambson em seus próprios arquivos.

| Recurso | Evidência em arquivo:linha | Caminho Linux proposto; decisão |
|---|---|---|
| Color Picker | `src/modules/colorPicker/ColorPickerUI/Mouse/MouseInfoProvider.cs:62–66,106–110` captura pixels via GDI `CopyFromScreen`/`GetPixel`; `Helpers/ColorHelper.cs:12–19` contém conversões. | Usar `PickColor` do portal Screenshot; `palette` para formatos. Se precisar de lupa/preview, captura mediada e coordenadas próprias. **Inspirar UX e reusar algoritmos selecionados**, atribuindo origem; não portar hook/GDI. |
| Text Extractor | Nome na `README.md:38`; implementação atual em **PowerOCR**, `src/modules/PowerOCR/PowerOCR.Core/Ocr/WindowsOcrRecognizer.cs:11–45`, depende de `Windows.Media.Ocr` e `OcrEngine`. | Screenshot mediada, recorte local e Tesseract via `leptess`, com dados `por` e `eng`. **Inspirar** o fluxo selecionar→OCR→copiar; não reutilizar o backend OCR Windows. |
| Image Resizer | `src/modules/imageresizer/ui/Models/ResizeOperation.cs:1–4,14–16,63–94`: MIT/Brice, WinRT/BitmapDecoder e cálculo de dimensões. | Arquivos selecionados por diálogo, `image`/`fast_image_resize`, presets, manter proporção, preview e saída em arquivo novo. **Reusar regras/algoritmos auditados ou reimplementar**; shell integration Windows deve ser substituída. |
| Colar texto simples | `src/modules/AdvancedPaste/AdvancedPaste.Core/HeadlessTransformService.cs:19`: plain text preserva texto; `AdvancedPaste/Services/PasteFormatExecutor.cs:42–44` separa transformações IA. | Obter texto e oferecer cópia `text/plain`; colagem automática depende de backend/permissão Wayland validado. **Inspirar**; não precisa de IA nem de portar Semantic Kernel/WinRT. |

O [Text Extractor documentado pela Microsoft](https://learn.microsoft.com/en-us/windows/powertoys/text-extractor) usa overlay de seleção, copia resultado para clipboard, admite Esc e recomenda revisão porque OCR pode errar. Os pacotes de idioma de OCR Windows não são redistribuídos para Linux por consequência da licença MIT do PowerToys.

Um commit recente encontrado no histórico raso dos módulos é `d24f6b4`, 30/11/2026, PR [#52339](https://github.com/microsoft/PowerToys/pull/52339), sobre nomes dos testes UI. É referência de manutenção, **não correção funcional comprovada nem teste executado**. Não se infere estabilidade Wayland de testes Windows.

### Portais e múltiplos monitores

O [portal Screenshot](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Screenshot.html) documenta screenshot e seleção de cor pelo compositor. `ashpd` é candidato Rust; `zbus` para D-Bus quando necessário. Não assumir captura irrestrita, mesma coordenada física em telas com escalas diferentes, nem atualização de overlay a 144 Hz. Testar cancelamento/negação de permissão, monitor com origem negativa, escalas mistas, troca de monitor e suspensão.

O [portal Clipboard](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Clipboard.html) **não abre sua própria sessão**: estende sessões de RemoteDesktop/InputCapture. Sua existência não prova que um gerenciador comum possa vigiar todo o clipboard em segundo plano. `arboard`/`wl-clipboard-rs` são candidatos, mas o protocolo/backend aceito pelo KWin e a sobrevivência do dono do clipboard precisam de validação. Copiar texto e simular Ctrl+V são operações diferentes. Evitar depender de XTEST ou de permissões uinput implícitas.

## 4. Raycast: referência de produto, não base de código

A [plataforma de extensões](https://developers.raycast.com/) usa TypeScript/React/Node e uma Store com componentes de UI do host. Ideias úteis: comando com título claro, busca, atalho, favoritos, ações contextuais e configuração por extensão. **Não pressupor compatibilidade binária ou de API com um host Rust/Linux**, nem executar extensões npm arbitrárias no MVP.

O [Clipboard History](https://www.raycast.com/core-features/clipboard-history) documenta busca por texto/imagem/cor/link, fixação e armazenamento local criptografado, com exclusão padrão de dados transitórios/senhas. Inspirar favoritos, limites de retenção e botão de apagar. **A exclusão automática de senhas do Raycast não garante que o ToolBox consiga reconhecer todo segredo no Wayland**; começar com histórico desativado por padrão, opção de pausar e exclusões verificáveis.

A [API AI de extensões](https://developers.raycast.com/api-reference/ai) permite `AI.ask`, tem verificação de disponibilidade e pode depender de Raycast Pro. Não é uma API pública de assinatura para usar fora do Raycast. A página comercial [Raycast AI](https://www.raycast.com/core-features/ai) mostra comandos/agentes e contexto. Inspirar receitas escolhidas pelo usuário, como “corrigir português”, “encurtar” e “organizar em lista”; não copiar mecanismos privados nem promessa de acesso aos modelos.

Licença exata do produto: **licença proprietária sob Raycast Terms of Service**, [termos atualizados em 19/06/2026](https://www.raycast.com/terms-of-service). Algumas extensões podem ter licença própria; não foi feita auditoria delas. **Inspirar apenas** no escopo desta pesquisa.

## 5. Matriz priorizada para o ToolBox

Esta é uma **proposta de corte de escopo**, não um roadmap já aprovado. MVP corresponde ao primeiro núcleo usável após a pesquisa e a validação de input/radial; Fase 3 corresponde à expansão de ferramentas e IA. Frequência é estimativa de uso de uma central de produtividade, não telemetria do usuário. Utilidade: 1–5; complexidade: B/M/A. “Offline” inclui modelos/dados previamente baixados quando indicados. Crates são candidatas, sem compilação nem auditoria transitiva.

| Prioridade / ferramenta | Utilidade | Frequência estimada | Complexidade | Offline | Crate/integração candidata | Fase proposta |
|---|---:|---|---|---|---|---|
| P0 Acionar Handy externo | 5 | Várias vezes/dia | B na integração; A no input | Sim, modelo local | Processo via biblioteca padrão; CLI Handy | **MVP** |
| P0 Ações radiais favoritas: abrir app/URL/pasta | 5 | Várias vezes/dia | M | Sim, exceto URL remota | `std::process`, D-Bus/`zbus`, portal OpenURI | **MVP** |
| P0 Copiar texto sem formatação | 5 | Diária | M em Wayland | Sim | `arboard`/`wl-clipboard-rs` | **MVP**; inserção automática só após backend validado |
| P1 Snippets explícitos/favoritos | 4 | Diária | B/M | Sim | `serde_json`, clipboard | **MVP**, sem expansão de voz própria |
| P1 Converter caixa e limpar espaços/linhas | 4 | Diária | B | Sim | `regex` e biblioteca padrão | **MVP**, ação explícita sobre texto fornecido |
| P1 Histórico de clipboard com busca/fixação | 5 | Diária | A | Sim | `rusqlite` + integração KDE a validar | **Fase 3**, opt-in e retenção limitada |
| P1 Reescrever ditado/seleção com preview | 5 | Diária | A | Sim com LLM local; nuvem opcional | Trait do relatório 05, `reqwest`/`tokio` | **Fase 3**; no MVP usar pós-processamento Handy |
| P1 Seletor de cor e conversor HEX/RGB | 4 | Semanal/diária em design | M | Sim | `ashpd` PickColor + `palette` | **Fase 3** |
| P1 Screenshot→texto OCR | 5 | Semanal | A | Sim com dados OCR | `ashpd`, `image`, `leptess` | **Fase 3** |
| P1 Redimensionar/comprimir imagens | 4 | Semanal | M | Sim | `image`, `fast_image_resize` | **Fase 3** |
| P2 JSON formatar/validar e diff de texto | 4 | Semanal em desenvolvimento | B/M | Sim | `serde_json`, `similar` | **Fase 3** |
| P2 UUID, Base64, URL encode/decode, SHA-256 | 3 | Semanal em desenvolvimento | B | Sim | `uuid`, `base64`, `sha2`; parser de URL a selecionar | **Fase 3**, sem tratar codificação como criptografia |
| P2 QR de texto/URL | 3 | Semanal | B | Sim | `qrcode`, `image` | **Fase 3** |
| P2 Inspecionar/remover metadados de imagem | 4 | Ocasional | M | Sim | `image`; biblioteca EXIF a auditar | **Fase 3**, avisar se houver recodificação |
| P2 Markdown preview e contagem de texto | 3 | Semanal | M | Sim | `pulldown-cmark` + renderizador seguro | **Fase 3** |
| P2 Conversor de unidades/timestamps | 3 | Semanal | B/M | Sim | Biblioteca padrão; crates de unidades/data a selecionar | **Fase 3**, sem avaliar expressão como código |
| P2 Renomear arquivos em lote | 4 | Ocasional | A pela segurança | Sim | Biblioteca padrão, `regex` | **Depois**, plano de mudanças e reversão |
| P3 ZIP e deduplicação de arquivos | 3 | Ocasional | M/A | Sim | `zip`, `sha2` | **Depois**, limites e defesa contra path traversal |
| P3 PDF juntar/dividir/organizar | 4 | Ocasional | A | Sim | Biblioteca PDF a auditar; não escolhida | **Depois**, preservar documento original |
| P3 SVG converter/preview | 3 | Ocasional | M/A | Sim | `resvg`; impedir referências externas | **Depois** |
| P3 Áudio/vídeo cortar/converter | 3 | Ocasional | A | Sim | FFmpeg externo a auditar; licença varia com build | **Depois** |
| P3 Ecossistema de extensões | 4 | Indireta | A | Depende da extensão | Contrato de subprocesso/WASM a pesquisar | **Depois**, capacidades explícitas e isolamento |
| P4 Faturas, social, carreira, calculadoras financeiras | 2 | Não estabelecida | M/A | Em parte | Sem crate escolhida | **Depois ou descartar** até demanda concreta |

MVP deve incluir diagnóstico de Handy ausente, cancelamento e ação curta preservada; não pode depender de adicionar o usuário a grupos ou de mudar udev sem autorização. O gesto curto/long press e a abertura do radial são requisitos informados, não implementações verificadas por este relatório. A seleção de crates não resolve captura global de botões sob Wayland.

Critério para trazer ferramenta à Fase 3: demanda real, entrada/saída clara, implementação local possível ou consentimento remoto explícito, licença auditável e experiência de erro/cancelamento. Não colocar trabalho de IA/OCR no thread de renderização. Desempenho a 144 Hz é requisito de validação futura, sem números inventados.

### Licenças das crates candidatas verificadas

Metadados consultados na API pública crates.io estão em `research/repos/codex2-evidence/crates-candidates.tsv`. **Não são versões fixadas para implementação** e não incluem dependências transitivas:

- MIT: `ashpd`, `zbus`, `rusqlite`, `leptess`, `tokio`, `zip`, `pulldown-cmark`.
- MIT OR Apache-2.0 (ou expressão equivalente invertida): `image`, `fast_image_resize`, `arboard`, `wl-clipboard-rs`, `regex`, `serde_json`, `uuid`, `qrcode`, `palette`, `reqwest`, `secrecy`, `secret-service`, `async-trait`, `base64`, `sha2`, `resvg`.
- Apache-2.0: `similar`.

O binding `leptess` não elimina a dependência nativa Tesseract/Leptonica e seus dados. Nenhum pacote foi instalado. Listar redistribuições e conferir licenças efetivas de binários/modelos na fase de implementação.

## 6. Planos B de transcrição

As quatro análises abaixo têm aproximadamente meia página cada. Caminhos de evidência são relativos ao checkout indicado; todos os clones foram feitos com `--depth 50`. Commits são a revisão efetivamente lida, não promessa de release estável.

### Vocalinux — melhor candidato externo para avaliar em Linux

Repositório [VocaHQ/vocalinux](https://github.com/VocaHQ/vocalinux); checkout `research/repos/codex2-evidence/vocalinux`, commit `aef07fa594e19351f2cce57ab7c89fc30434f42a` (01/12/2026). Licença exata declarada no pacote: **AGPL-3.0-only**, `pyproject.toml:12–13`; texto AGPLv3 em `LICENSE:1–5`. Não classificá-lo como MIT nem assumir “or later”. A licença exige cuidado ao incorporar código; invocar um executável separado é arquiteturalmente diferente de copiar sua implementação, sem dispensar análise de obrigações ao distribuir/modificar.

O `README.md:35–54` descreve Python, whisper.cpp como padrão, outros motores locais, API remota opcional e injeção via xdotool/IBus/wtype/ydotool/clipboard. `docs/USER_GUIDE.md:101,127–159,200–202` explica motores, atalho KDE e que a aceleração depende das bibliotecas realmente carregadas: detectar GPU no host não prova que a build usada possui Vulkan. O pipeline permite script de pós-processamento com **stdin→stdout**, timeout padrão de 10 s e fallback para texto original (`USER_GUIDE.md:278–293`). Esse contrato é interessante para um futuro adaptador de reescrita sem acoplar captura ao ToolBox.

Riscos: dependências Python/nativas, diferenças de empacotamento, configuração de injeção e ausência de ensaio em CachyOS/KWin 6.8. A documentação alerta que terminal sob KDE Wayland pode exigir selecionar Ctrl+Shift+V manualmente (`USER_GUIDE.md:33`); não prometer autodetecção universal. O HEAD corresponde ao PR [#1099](https://github.com/VocaHQ/vocalinux/pull/1099), sobre reportar causa real de falha de transcrição remota, não um benchmark local. **Recomendação: reusar externamente como plano B, inspirar-se no contrato de texto; não incorporar código AGPL ao núcleo sem decidir compatibilidade/licença.** Instalações, grupos ou permissões sugeridas pelo upstream não foram executados; documentar impacto e obter autorização se forem necessários depois.

### Murmur — arquitetura Rust interessante, Wayland não comprovado

Nome ambíguo: há vários projetos “Murmur”. Nesta análise foi escolhido [EricSekyere/murmur](https://github.com/EricSekyere/murmur), que declara Linux e Rust/Tauri; isso não identifica automaticamente o projeto que o usuário tinha em mente. Checkout `research/repos/codex2-evidence/murmur`, commit `e2fa905fe7daacd5660c891f0aeb743c254e8aa0` (01/12/2026, merge PR [#170](https://github.com/EricSekyere/murmur/pull/170)). Licença exata do repositório **MIT**, `LICENSE:1–21`; pesos e bibliotecas nativas continuam com licenças próprias.

O README descreve captura local, VAD, Whisper/Parakeet, preview, histórico, snippets, perfis, correção de vocabulário técnico e reescrita local. A arquitetura separa `murmur-core`, `murmur-app`, CLI e MCP; o callback de áudio alimenta uma fila, enquanto inferência roda em worker (`README.md:93–105`). É uma referência útil para evitar bloquear áudio/renderização e para separar inserção, ASR e transformação. Isso é leitura da arquitetura/documentação, não auditoria de toda a execução.

A tabela de instalação menciona **Linux X11** (`README.md:39`); o caminho Wayland em `crates/murmur-core/src/output/keyboard.rs:734–758` troca digitação por clipboard+paste. Em `keyboard.rs:765–791`, o código escreve clipboard, espera, chama paste e tenta restaurar só o texto anterior. Isso não comprova colagem funcional no KWin, preservação de HTML/imagens ou ausência de corrida com outro clipboard manager. Não anunciar “Wayland pronto” apenas porque há um ramo com esse nome.

Riscos: amplitude de escopo, dependências de inferência e integração de foco/teclas ainda a testar, vocabulário voltado a código sem avaliação de pt-BR, conflito com histórico global. **Recomendação: inspirar arquitetura e eventualmente reusar componentes MIT selecionados; não trocar Handy por ele sem validar inserção e acionamento no alvo.** Os outros projetos homônimos não foram auditados e não herdam esta conclusão/licença.

### Unhush — integração Linux explícita, serviço local ou nuvem

Repositório [propriaworks/unhush](https://github.com/propriaworks/unhush); checkout `research/repos/codex2-evidence/unhush`, commit `657352ea22c0738fe1c3a26005c2365032d02746` (27/10/2026). Licença **MIT**, `LICENSE:1–22`, com copyrights Tarak Shaw e Justin Briggs. O `README.md:13–25` documenta toggle global, saída por paste/type/clipboard, Whisper por endpoint OpenAI/Groq/custom, VAD e passe opcional de LLM. “Local-first” não significa que a configuração padrão de todos os endpoints seja offline: a própria descrição admite envio de áudio para API e servidor local configurável.

É especialmente relevante porque o README distingue atalhos de compositor e saída de texto. `README.md:183–205` explica execução sob XWayland na sessão Wayland e integração GlobalShortcuts; também alerta para aparência sob escala fracionária. A seção de acionamento externo documenta FIFO de comando no runtime do usuário e remoção ao sair (`README.md:239–247`), um contrato potencialmente mais útil do que simular teclas. Essa interface precisa de validação da versão empacotada antes de depender dela.

As opções paste/type dependem de ydotool; clipboard manual elimina essa dependência (`README.md:143–147,399–401`). A instalação sugerida pelo upstream altera permissões de `/dev/uinput` e udev (`README.md:54–55`): **não executada e exigiria autorização específica**, conforme regras desta pesquisa. O indicador da janela de destino ainda não é implementado em KDE Wayland (`README.md:178–179,587`), embora o upstream relate maior volume de testes Wayland em KDE. Nenhuma dessas afirmações prova compatibilidade com Plasma 6.8 neste computador.

Riscos: Electron/XWayland, múltiplos monitores/escalas, permissões de injeção, vazamento involuntário de áudio se endpoint remoto for escolhido e prompt de pós-processamento com transcrição misturada às instruções. **Recomendação: reusar externamente como segundo plano B; inspirar-se no acionamento por IPC e modo clipboard, não adotar mudanças de sistema automaticamente.**

### whisper.cpp — motor de ASR, não substituto completo de Handy

Repositório [ggml-org/whisper.cpp](https://github.com/ggml-org/whisper.cpp); checkout `research/repos/codex2-evidence/whisper.cpp`, commit `197887742188b0ca0368e350b6815e57a80e1375` (01/12/2026). Licença do código **MIT**, `LICENSE:1–21`. O commit corresponde ao PR [#4224](https://github.com/ggml-org/whisper.cpp/pull/4224), correção de dependência git no CI CPU, sem implicar ganho de reconhecimento. Verificar separadamente licença/proveniência de cada peso/modelo que for baixado ou distribuído.

O projeto fornece motor Whisper em C/C++, CLI e exemplos; não entrega sozinho atalhos, tray, seleção de microfone, inserção Wayland e política de histórico de um produto de ditado. `README.md:136–144` apresenta aproximadamente 75/142/466 MiB em disco para tiny/base/small e 1,5/2,9 GiB para medium/large, com consumo de memória maior. São números documentados para aqueles modelos, não medições no Ryzen/RX nem memória garantida de toda a aplicação. Para português, selecionar variantes multilíngues; `.en` se destina ao inglês.

Há caminho Vulkan documentado (`README.md:444–451`, opção de build `GGML_VULKAN=1`) e HIP/ROCm (`README.md:454–462`). Isso comprova existência de backends, **não aceleração testada na RX 6600**. A opção Vulkan é a primeira hipótese de avaliação para o hardware informado. Não foram executados CMake, download de modelos, testes de microfone nem benchmark.

Riscos: assumir captura/VAD/chunking, cancelamento, progresso, português técnico, eco, alucinações no silêncio, colagem e manutenção de binding FFI se o ToolBox virar dono do ASR. Uma build com backend correto e fallback CPU precisa ser auditável. **Recomendação: reusar como motor somente se a dependência externa Handy se mostrar insuficiente; no MVP, inspirar-se e manter a transcrição fora do núcleo.** Não há motivo demonstrado nesta fase para forkar whisper.cpp.

## Riscos e recomendação final

| Objeto | Classificação clara | Limite da decisão |
|---|---|---|
| Jellykit | **Inspirar** | Licença/repo não localizados; catálogo não equivale a código reutilizável. |
| Wispr Flow | **Inspirar** | Só comportamentos públicos; sem inferência sobre backend privado. |
| PowerToys | **Inspirar + reusar partes MIT auditadas** | Reescrever integração Windows para portais/Linux; não forkar a suíte inteira. |
| Raycast | **Inspirar** | Produto proprietário; extensões e AI do host não são API geral para ToolBox. |
| Handy | **Reusar externamente no MVP** | Pós-processamento/inserção permanecem nele; sem teste runtime nesta fase. |
| Vocalinux / Unhush | **Reusar externamente como planos B** | Validar KDE, instalação/permissões e contratos de acionamento. |
| Murmur | **Inspirar / reusar componentes MIT selecionados** | Homônimo explicitado; Wayland não comprovado. |
| whisper.cpp | **Reusar como motor em fase posterior, se necessário** | Transferiria responsabilidades hoje cobertas por Handy. |

Questões abertas: quais ferramentas o usuário usa diariamente? Há preferência por copiar ou colar automaticamente? Qual retenção de clipboard é aceitável? O “Murmur” pretendido é o repositório analisado? Os portais de cor/screenshot e os protocolos clipboard da instalação KDE atendem à experiência desejada? É possível operar Handy/planos B sem nova permissão de dispositivo? Essas perguntas não impedem o corte recomendado de MVP.

## Referências e validação

Referências primárias estão vinculadas junto às afirmações. Fontes locais: checkouts e SHAs citados; `research/repos/codex2-evidence/web/wispr-formatting.txt`, com URL/data e texto público; `crates-candidates.tsv`, com licença declarada e repositório de cada candidata. Relatório complementar: [05-ia-assinaturas.md](05-ia-assinaturas.md).

Validação desta entrega: análise estática e conferência de arquivos/linhas/licenças, sem testes de produto. Não existe implementação de produto para testar nesta fase e `cargo`/`rustc` não estão disponíveis. Não foram instalados pacotes, aplicadas regras, alterados grupos/configurações, iniciados apps de ditado ou criados commits. As alterações deste trabalho ficam nos dois relatórios e em `research/repos/codex2-evidence/`.

Saída real da verificação estrutural: `PASS 06-ferramentas-referencias.md: UTF-8, seções, blocos Markdown, links locais e espaços`. Registro completo: `research/repos/codex2-evidence/validation.txt`.
