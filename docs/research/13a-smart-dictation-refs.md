# Referências para Smart Dictation

Pesquisa estática para o cenário ToolBox: Handy/Parakeet já entrega texto segmentado por pausas e o ToolBox fará uma chamada semântica de IA, seguida de validações locais. Os modelos locais desta pesquisa são apenas referência documental; não foram baixados nem executados. Os repositórios foram clonados em `research/repos/sd/` e inspecionados sem executar seus programas.

## Resumo executivo

O melhor desenho para Natural é reservar a IA para reconstruir a intenção, a pontuação e a estrutura do discurso, com instruções pt-BR explícitas, conservadoras e sem papel de assistente. Regras locais devem tratar apenas transformações inequívocas (comandos falados isolados, duplicação literal óbvia e normalizações de formato com contexto suficiente); toda regra de lista/número precisa de guardas contra falsos positivos.

OpenWispr documenta um pipeline determinístico em sete estágios e validação de saída; OpenWhisper tem prompts por nível bastante alinhados ao caso; OpenWhispr fornece prompt pt localizado, testes de validação e modelos Apache 2.0, mas o model card os descreve como English-first e relata desempenho menor em outros idiomas. Voquill tem um prompt direto que cobre várias necessidades, mas é AGPLv3 fora de `enterprise/`; VoiceInk é GPL-3.0 e sua página descreve um refinador fechado/local, com limites de plataforma. Wispr Flow é proprietário: serve apenas como referência comportamental.

**Recomendação:** adotar como ideia o conservadorismo e a ordem das transformações de OpenWispr, o conjunto de salvaguardas/prompts do OpenWhisper, o prompt pt e os testes adversariais do OpenWhispr; implementar as regras próprias do ToolBox sem copiar texto/código GPL/AGPL. Uma chamada semântica única deve ter fallback para a transcrição/regras determinísticas se falhar ou for rejeitada. Não assumir que os modelos OpenWhispr sejam adequados a português sem avaliação própria.

## Escopo e método

- Clones rasos: OpenWhisper `d8c7714cf5d743d1e27373e5b0b3e098165ae1e4`; OpenWhispr `08c90ec51d962860ffb3ab8a32303ab8a799b61f`; VoiceInk `c7a2e2755250ba0c89309bfefcf99dc8a1c3d0af`; Voquill `2a38947a34e17b30b07af7252474a26d79bd2284`.
- OpenWispr, VoiceInk Refine e Wispr Flow foram avaliados pelas páginas públicas indicadas nas referências; não foi fixado commit para documentação web.
- Arquivo:linha abaixo se refere ao clone indicado. A linha de licença informa o cabeçalho/declaração verificável, não uma interpretação jurídica independente.
- “Não verificado” indica que a documentação/código consultados não confirmaram o ponto. Nenhum teste foi executado.

## Licenças e reuso

| Referência | Licença verificada | Commit/versão consultada | Reuso de código/prompt |
|---|---|---|---|
| OpenWispr | A página do projeto aponta licença MIT (rodapé da página “Open source”; consultar fonte vinculada para confirmar licença do código). A página de cleanup em si não é um arquivo LICENSE com linha; **licença exata do texto/documentação: não verificada**. | Documentação web consultada em 2026-12-03; commit não aplicável. | Tratar como ideia até confirmar licença do repositório/arquivo específico; não copiar texto extenso da documentação. |
| OpenWhisper | MIT, `research/repos/sd/openwhisper/LICENSE:1` (“MIT License”). | `d8c7714cf5d743d1e27373e5b0b3e098165ae1e4`. | Código e prompt podem ser reutilizados com atribuição e preservação do aviso MIT. Ainda avaliar compatibilidade e adaptar ao pt-BR. |
| OpenWhispr | MIT, `research/repos/sd/openwhispr/LICENSE:1` (“MIT License”). | `08c90ec51d962860ffb3ab8a32303ab8a799b61f`. | Código e prompt podem ser reutilizados com atribuição e aviso MIT. Model cards também indicam Apache 2.0 para os pesos; ver seção específica. |
| VoiceInk | GNU GPL versão 3, `research/repos/sd/voiceink/LICENSE:1-2`. | `c7a2e2755250ba0c89309bfefcf99dc8a1c3d0af`; página Refine sem commit. | Para ToolBox proprietário/independente, inspiração apenas; não copiar código/prompt sem análise de compatibilidade GPL. |
| Voquill | AGPLv3 para conteúdo fora de `enterprise/`, `research/repos/sd/voquill/LICENCE:1-10`; código em `enterprise/` sob licença empresarial (termos exatos não analisados). | `2a38947a34e17b30b07af7252474a26d79bd2284`. | Inspiração apenas; não copiar código/prompt AGPL. Evitar qualquer conteúdo `enterprise/`. |
| Wispr Flow | Produto proprietário; não foi encontrada licença de reuso nas páginas de suporte consultadas. | Artigo atualizado segundo a própria página em 2026; não há commit. | Comportamento como ideia; nenhum código/prompt reutilizável. |
| OpenWhispr Cleanup 2B/4B | Model cards identificam Apache 2.0 (`License: apache-2.0`; para 2B declara explicitamente licença Apache 2.0 em “Training data”). Confirmar avisos e licenças da base Qwen/dados antes de redistribuição. | Cards consultados em 2026-12-03; hash/commit imutável do card não fixado. | Pesos sob Apache 2.0 conforme card; não fazem parte da arquitetura pretendida e não foram baixados. |

## Técnicas por referência

### OpenWispr — regras determinísticas

Documentação: [Cleanup and polish](https://openwispr.dev/docs/cleanup-and-polish.html). Diz que a maior parte da legibilidade vem de código e que o modelo só roda depois; descreve sete etapas ordenadas (linhas web 9, 25-39). Como não há checkout local do código, os detalhes a seguir são afirmações documentadas pelo produto, não auditoria da implementação.

- **Pausas/pontuação:** a página confirma pontuação/capitalização e que capitalização ocorre após quebras (l. 30, 39); não especifica heurística para os segmentos do Parakeet nem recuperação do ponto que já veio em cada chunk. Reconstrução de frase por pausa: parcialmente documentada.
- **Listas:** reconhece sequências ordinais/cardinais e transforma “new line”/“new paragraph” em quebras (l. 38, 45). Requer sequência que comece em 1; marcadores explícitos precisam de ao menos 2 itens, números sem marcador e ordinais/cardinais precisam de 3; sequência deve ser consecutiva e item vazio aborta (l. 45). Lista implícita não é documentada; provável não conversão quando não satisfaz a sequência (inferência).
- **Parágrafos:** identifica mudanças de assunto? A página de formatação/contexto consultada descreve quebra explícita por comando, mas a detecção automática de tópico não ficou confirmada.
- **Backtrack:** resolução determinística de troca de valor, reinício completo e reparo inline; exemplo de terça para quarta (l. 34).
- **Comandos falados:** lista documenta new line/new paragraph (l. 38). A página geral também descreve formas faladas para URL, caminho, e-mail, pontuação e flags (l. 36); catálogo preciso de português não verificado.
- **Números:** regra contextual: decimais sempre; número falado com duas ou mais palavras; perto de unidade/rótulo/moeda/%; “one” após determinante ou antes de “of” não converte; caso unitário restante só converte a partir de dez (l. 44). Exemplo é inglês; não extrapolar os limiares para pt-BR sem testes.
- **Tom/anti-isms/modos:** limpeza ajustável por intensidade e contexto de código/terminal (l. 48-50); não há detalhe suficiente na página consultada para atribuir modos clean/natural/professional/concise/custom ou política anti-travessão.
- **Validação/fallback:** a página diz que a saída do modelo é checada antes de ser aceita (l. 9), mas os limites exatos não foram confirmados na página consultada nesta revisão. Fallback detalhado: não verificado.
- **Testes/eval/pt:** não consultados no código-fonte; suporte a pt-BR não verificado. Embora a documentação use exemplos ingleses, não prova ausência de suporte.

### OpenWhisper — config.py e presets

Clone MIT acima. `config.py:540-547` tem prompt base de limpeza, preservação de significado/tom/nomes e saída sem preâmbulo. Os níveis e regras estão em `config.py:551-610`; presets são compostos em `config.py:612-638`.

- **Pontuação/segmentos:** corrige pontuação/capitalização e erros óbvios (`config.py:540-546`, `556-558`), mas reconstrução específica de pontos adicionados pelo chunking do Parakeet não está codificada no prompt. A IA pode reagrupar as sentenças no nível médio/alto; extensão exata não especificada.
- **Listas explícitas:** “first/second”, “one/two”, “bullet”, “number one” podem virar lista numerada/bullets sem marcadores falados; senão manter prosa (`config.py:578-582`). Detecção implícita não é descrita; instrução “clearly lists” é a guarda contra falsos positivos.
- **Parágrafos:** nível médio/alto deve quebrar em parágrafos onde muda o tópico (`config.py:584-585`). Para app desconhecido e terminal, proíbe quebras e mantém lista inline (`590-599`).
- **Autocorreção:** exemplos `actually`, `no wait`, `sorry`, `scratch that`, `I mean`, `make that`; mantém a versão corrigida apenas quando há retratação clara; protege “I actually like it” (`570-576`).
- **Comandos/números:** regras incorporam pontuação básica e palavras faladas; números/datas/horas/moeda/%/telefone/e-mail/URL específicos não são cobertos no prompt visto (config.py:540-546, 556-610): não verificado.
- **Tom e anti-isms:** preserva voz e termos (`545`, `568-569`, `608-610`); retorno só do texto sem preâmbulo/citações (`546`, `610`). Não ordena proibição específica de travessão. Light mantém palavras/ordem/estrutura (`560-563`); Medium e High removem falsos começos e estreitam gramática, sem apagar pontos (`564-569`).
- **Modos:** light/medium/high, não os nomes pedidos; `config.py:551-552`, composição `612-638`. Customizabilidade está indicada por campos de prompt e regras aprendidas (`540`, `640-641`), mas sem avaliar UI.
- **Validação/fallback/testes:** configuração tem timeout/retry (`519-535`), mas a lógica de fallback e testes de cleanup não foi analisada nesta tarefa; não verificado.
- **Português:** o prompt explicitamente exige mesma língua (`601-603`) e correções na língua falada (`573`), mas qualidade pt-BR não medida.

### OpenWhispr — prompts, validações e modelos documentais

Clone MIT acima. Prompt pt localizado em `src/locales/pt/prompts.json:2` (texto sem acentos no arquivo), inclui remover muletas/falsos começos, corrigir gramática/ortografia/pontuação, preservar tom/estilo/vocabulário/intenção, autocorreções, pontuação falada, números/datas/horários/moeda, reparo contextual e listas/parágrafos apenas quando melhorarem a leitura. `src/config/prompts/registry.ts:11-18` orienta saída em texto simples, sem introdução, e usa linhas para itens.

- **Pausas e listas:** prompt pt delega decisões de formatação ao modelo e não detalha segmentação por chunk; listas/parágrafos só quando melhorarem a leitura (`pt/prompts.json:2`). Estratégia concreta extraída: avaliar intenção/semântica em vez de converter toda enumeração em lista. Risco: instrução vaga.
- **Backtrack:** apenas versão corrigida (`pt/prompts.json:2`); prompt não define gatilhos/condições detalhados.
- **Comandos falados e dados:** fala de “pontuação falada”; normalização de números, datas, horários e moeda; telefone, e-mail e URL não foram explicitamente vistos no prompt (`pt/prompts.json:2`).
- **Tom/anti-isms/modos:** preservação de estilo e vocabulário; saída sem comentários meta (`pt/prompts.json:2`). Travessão não é mencionado no prompt pt. O registry indica texto simples e proíbe introdução/formatos Markdown em certo fluxo (`registry.ts:11-18`); não confundir com prompt universal de cleanup.
- **Validações locais:** `src/utils/cleanupOutput.ts:19-58` rejeita uma resposta que duplica praticamente o transcript, comparando tokens e levando em conta stutter real; teste específico em `test/services/cleanupOutputValidation.test.js:9-48` e cobertura de provedores/saída em `67-105`. É salvaguarda concreta de corrupção, não valida semântica/números.
- **Fallback:** teste documenta que texto original permanece em erro de cleanup em fluxo de histórico (`cleanupOutputValidation.test.js:108-130`), mas o comportamento para toda chamada ao vivo não foi confirmado; fallback geral não verificado.
- **Modos/testes:** prompt customizável e tom/contexto existem na arquitetura (`registry.ts:34-51`), mas presets exatos clean/natural/professional/concise não verificados. Existe teste automatizado de saída duplicada, não um benchmark pt-BR de qualidade.
- **Português:** há prompt pt, evidência de suporte linguístico de instrução; isso não demonstra qualidade regional medida.

#### Model cards OpenWhispr (sem inferência de benchmark próprio)

- [2B GGUF](https://huggingface.co/OpenWhispr/openwhispr-cleanup-2b-GGUF): card identifica Apache 2.0, Qwen3.5-2B fine-tune LoRA convertido, 2B parâmetros, quantização Q4_K_M 1,27 GB (`Model card`, linhas web 250-286, 293-311). Relata teste congelado de 1.938 linhas com 72,4% de aprovação e conjunto de 530 habilidades com 84,9% (269-273). O próprio card diz “English first” e desempenho bem menor em outras línguas e mudança ocasional de números (274-278). Não equivale a avaliação pt-BR.
- [4B GGUF](https://huggingface.co/OpenWhispr/openwhispr-cleanup-4b-GGUF): Apache 2.0, Qwen3.5-4B base/fine-tune, 4B parâmetros, Q4_K_M 2,71 GB (card web 293-311 e 318-326). O conteúdo detalhado consultado é alinhado ao 2B; não confirmado se a métrica 72,4%/84,9% é idêntica/medida para esse artefato, portanto não atribuir esses números ao 4B.
- O card informa tamanho de arquivo, não VRAM. Estimar que RX 6600 de 8 GB baste seria inferência dependente de runtime, contexto, KV cache, camadas GPU e reserva gráfica; **VRAM/latência no RX 6600: não verificado**. Nenhum peso foi baixado.

### VoiceInk — Refine

Página [VoiceInk Refine](https://tryvoiceink.com/docs/voiceink-refine), mais código de prompt em `research/repos/sd/voiceink/VoiceInk/Core/Enhancement/AIPrompts.swift` (commit informado). Página descreve modelo de melhoria pós-transcrição, local, com tarefa fixa de pontuação/capitalização, formatação falada, remoção de muletas/repetições e autocorreção, preservando significado e tom (linhas web 42-64). Exige Mac Apple Silicon com 16 GB de RAM (47-51); sem prompt customizado nem contexto de seleção/clipboard/tela (62-67).

- **Técnicas:** o prompt local `VoiceInk/Core/Enhancement/AIPrompts.swift:9-19` especifica mesma língua, preservar palavras/tom/formalidade, corrigir limites de sentença, remover repetição acidental, remover versão rejeitada em correção clara, comandos de pontuação/quebra (linha 15), formatos numéricos incluindo moeda, %, medidas, telefones, e-mail e URL sem adivinhar (16), parágrafos por ideia/assunto/tom (17), lista para enumeração clara preservando menções conectadas em prosa (18). São instruções do prompt, não algoritmo determinístico demonstrado.
- **Modos/anti-isms/validação/testes:** não confirmados na página Refine; fallback e eval do modelo não verificados. Prompt exige só texto final sem explicações/respostas/comentários/labels/metadata (`AIPrompts.swift:51-53`); não há menção verificada de anti-travessão.
- **Português:** instrução de manter idioma não comprova qualidade pt-BR nem disponibilidade desse Refine para Linux. Página documenta requisito exclusivo de Mac Apple Silicon; é inspiração de escopo, não dependência técnica para ToolBox.

### Voquill — prompt Polished e estilos

`scripts/prompts/polished.txt:1-10` é conciso e cobre gramática/pontuação/formatação, remoção de preenchimentos/falsos começos/repetições, parágrafos, listas, autocorreção, datas/horas/números e proibição explícita de em dash; pede JSON. `README.md:32-51` documenta estilos Polished, Verbatim e Chat e glossário/dicionário pessoal. Licença AGPLv3 em `LICENCE:1-10` (com ressalva de `enterprise/`).

- **Pausas/listas/parágrafos:** sem algoritmo determinístico; o prompt pede formatação de listas e parágrafos “when appropriate” (linha 4-5), sem limiar/condição; listas implícitas dependem do modelo.
- **Backtrack:** mantém só versão corrigida (`linha 7`).
- **Comandos e números:** converte símbolos falados, datas/horas/números (`linhas 6 e 8`); não enumera moeda/%/telefone/e-mail/URL nem frases de comando como nova linha/vírgula.
- **Tom/anti-isms:** “sem alterar escolha de palavras” (linha 1) e não usar travessão (linha 9). Não há regra visível contra introdução de IA; formato JSON reduz ambiguidade de extração, mas exige parser/validação.
- **Modos/glossário/vícios contextuais:** README lista Polished/Verbatim/Chat e dicionário; vícios contextuais não verificados. Modos clean/natural/professional/concise/custom exatos não encontrados.
- **Testes/eval/português:** o repositório contém testes gerais de utilities e serviços, mas benchmark de cleanup/pt-BR não confirmado. `docs/prompt.md:11` declara idioma de saída EN para aquele prompt, portanto não é evidência de suporte ao português; suporte geral em outros modos não verificado.

### Wispr Flow — comportamento publicado, proprietário

Artigo [Smart Formatting & Backtrack](https://docs.wisprflow.ai/articles/5373093536-how-do-i-use-smart-formatting-and-backtrack): níveis None/Light/Medium e formatação por estilo (linhas web 15-34); listas por sequência numérica/ordinal (55); pontuação e quebras por comando explícito e parágrafo por troca de assunto (60-69); backtrack remove tentativa abandonada, mas só correções claras e mantém usos comuns de “actually” (72-75). Explica trailing-period por estilo (84-91) e não aplica correção de palavras mal ouvidas na descrição de Smart Formatting (17).

Fallback/undo: a página consultada nesta passagem não confirma de modo confiável o mecanismo de falha; não verificado. Idiomas desta página: não disponíveis em linhas consultadas, e a própria página limita plataformas listadas; pt-BR não verificado. Licença proprietária: adotar apenas ideias. Comportamento útil para benchmark do ToolBox, mas não copiar prompts/código.

## Avaliação para o ToolBox

### As 10 regras mais valiosas para Natural em pt-BR

1. Preservar sentido, ordem das ideias, nomes, termos técnicos e personalidade; não transformar fala casual em texto corporativo.
2. Reconstruir pontuação a partir do texto inteiro: ponto de chunk do ASR é indício de pausa, não prova de fim de frase; juntar fragmentos quando sintaxe/continuidade indicarem que pertencem à mesma frase.
3. Remover “ah”, “é”, “tipo”, “né”, “assim” apenas quando forem muletas inequívocas; preservar quando tiverem função pragmática ou significado.
4. Resolver “não, pera”, “quer dizer”, “na verdade”, “corrigindo”, “melhor”, “desculpa” apenas com retratação clara; apagar a tentativa abandonada inteira e manter correções parciais que ainda pertençam ao enunciado.
5. Criar lista com sequência explícita e itens recuperáveis; eliminar “primeiro ponto/segundo ponto” como marcadores só quando forem enumeração real. Para estrutura implícita, usar lista apenas quando sintaxe paralela, enumeração e contexto convergirem; na dúvida, prosa.
6. Separar parágrafos em mudança de assunto perceptível, não em toda pausa curta; respeitar comandos de nova linha/parágrafo quando forem metalinguísticos e não conteúdo citado.
7. Converter comandos de pontuação isolados (“vírgula”, “ponto”, “interrogação”) e de linha/quebra com limites contextuais; preservar palavras quando estiverem sendo discutidas (“escreve a palavra vírgula”).
8. Preservar números, datas, horários, moeda, porcentagens, telefones, endereços de e-mail e URLs sem “corrigir” ou inventar dígitos; normalizar apenas quando a forma falada for inequívoca.
9. Retornar somente o texto pronto para inserção: sem “Aqui está”, prefácios, explicações, aspas decorativas ou travessão; pontuação preferencial com vírgulas, ponto e dois-pontos.
10. Uma saída curta demais, duplicada, vazia, com idioma trocado ou metacomentário falha validação; então manter o original determinístico e permitir desfazer/restaurar a transcrição crua.

### Regras determinísticas com melhor relação valor/risco

| Regra | Risco de falso positivo pt-BR | Guarda recomendada |
|---|---|---|
| Limpar espaços repetidos e normalizar espaços antes de pontuação | Muito baixo; não alterar espaços dentro de URL/código. | Proteção de tokens URL/e-mail/código antes de normalizar. |
| Remover duplicação literal adjacente (“eu eu”, “que que”) | Médio: repetição pode ser ênfase, gaguejo expressivo ou construção legítima (“que que aconteceu?”). | Remover apenas sequências idênticas curtas, conservando “que que” quando formar pergunta/estrutura; revisão semântica. |
| Substituir marcadores de chunk “. + início em minúscula” por espaço/vírgula | Alto: pode juntar frases reais e siglas/abreviações; causalidade da pontuação do Handy precisa ser confirmada. | Não fazer globalmente. Tratar fronteiras como metadado se disponível; pedir IA para resegmentar texto completo. |
| Comando explícito “nova linha/novo parágrafo” | Médio: pode ser conteúdo citado ou instrução sobre a expressão. | Só comando em posição de fronteira discursiva e sem moldura de citação/meta (“a expressão ‘novo parágrafo’”). |
| Pontuação falada (“vírgula”, “ponto final”) | Alto: palavras podem ser assunto ou nome de opção. | Exigir forma isolada/entonação indisponível/textual e região de comando; preferir IA se ambíguo. |
| Lista numérica sequencial começando em primeiro/um | Médio-alto: datas, ranking, “primeiro eu…” narrativo. | Mínimo de dois ou três itens completos consecutivos; não converter em passos se os itens não forem recuperáveis; abortar se há lacuna. |
| Datas/horas/moeda/% em formato numérico | Alto em números falados, separadores decimais e moedas sem contexto. | Converter apenas expressão reconhecida com unidade/indicador; respeitar locale pt-BR (1.234,56; 14h30; R$) e nunca alterar valor; validação do valor original. |
| Endereço de e-mail/URL reconhecível | Médio: fala literal de símbolos pode ser conteúdo. | Exigir padrão sintático válido e fronteira de comando; nunca completar domínio por inferência. |
| Restaurar transcrição crua se output está vazio/duplicado ou falha | Baixo; recusar saída legítima curta seria inconveniente. | Limiares proporcionais com exceção para comandos curtos; nunca substituir por texto inventado. |

**Não recomendadas como regras locais na primeira versão:** detecção automática de mudança semântica, remoção lexical ampla de “tipo/né/assim”, inferência de lista implícita e reescrita gramatical. São dependentes de contexto e variam regionalmente; deixe para a chamada semântica e proteja a saída com testes.

### Validações pós-IA e fallback propostos

Aplicar validações baratas sem uma segunda chamada de IA: (1) resposta não vazia; (2) saída não duplicada nem repetição literal da entrada; (3) faixa de razão de tokens/tamanho calibrada por corpus, com exceções para ditados curtos e fala muito disfluente; (4) idioma não mudou; (5) ausência de prefixos meta conhecidos; (6) JSON apenas se prompt/schema realmente exigirem e parser validar campo/tipo; (7) tokens protegidos (nomes, números/dígitos, e-mails/URLs) não desapareceram nem foram alterados sem regra explícita. Se falhar timeout, erro de rede ou validação, retornar transcrição determinística original, não resultado parcial. Manter original para undo.

Essas são recomendações para o ToolBox, não alegações de implementação concluída. A comparação de tokens pode sinalizar falsamente transcrições curtas, nomes desconhecidos, números por extenso normalizados e correções legítimas; os testes devem cobrir esses casos.

## Riscos e limites

- Chunking de ASR destrói parte da evidência prosódica; string com pontos finais não permite inferir com certeza se era fim de frase. Prompt deve explicitamente avisar que períodos repetidos podem vir de segmentação por pausa, mas não deve simplesmente removê-los.
- Regras em pt-BR devem contemplar variação regional e registro oral; “tipo”, “né”, “assim”, “bom”, “então” podem carregar intenção, não apenas ruído.
- Reescrita semântica única pode inventar, apagar ressalvas ou deslocar correções. Limitar mudanças e validar preservação de dados concretos; oferecer original/undo.
- Listas implícitas e fronteiras de parágrafo são decisões de sentido. Conversão agressiva prejudica mensagens e texto corrido; aplicação depende do destino/editor, se essa informação existir.
- Os exemplos e avaliações dos modelos OpenWhispr são predominantemente ingleses. Seus próprios cards afirmam desempenho inferior em outras línguas e risco de alterar números; não usar como substituto da IA hospedada sem avaliação pt-BR.
- Tamanho GGUF não é consumo de VRAM. RX 6600 8 GB: adequação em tempo de execução não verificada; modelo local é fora do requisito atual.
- As páginas dos produtos são fonte primária das afirmações do fornecedor, mas não validação independente de qualidade. Sem avaliação comparativa em transcrições reais e consentidas, nenhum modo pode ser declarado superior.
- Licenças: OpenWispr não teve licença do arquivo de implementação confirmada; Voquill separa `enterprise/`; prompt publicado pode estar sob a licença geral do repositório. Revisar arquivos e atribuições antes de qualquer reutilização.

## Referências

### Documentação e páginas de produto

- OpenWispr, [Cleanup and polish](https://openwispr.dev/docs/cleanup-and-polish.html).
- VoiceInk, [VoiceInk Refine](https://tryvoiceink.com/docs/voiceink-refine).
- Wispr Flow, [Smart Formatting & Backtrack](https://docs.wisprflow.ai/articles/5373093536-how-do-i-use-smart-formatting-and-backtrack).
- OpenWhispr, [Cleanup 2B GGUF](https://huggingface.co/OpenWhispr/openwhispr-cleanup-2b-GGUF) e [Cleanup 4B GGUF](https://huggingface.co/OpenWhispr/openwhispr-cleanup-4b-GGUF).

### Repositórios e arquivos consultados

- OpenWhisper, [`config.py`](../../research/repos/sd/openwhisper/config.py) (linhas 519-641), [`LICENSE`](../../research/repos/sd/openwhisper/LICENSE).
- OpenWhispr, [`src/locales/pt/prompts.json`](../../research/repos/sd/openwhispr/src/locales/pt/prompts.json), [`src/config/prompts/registry.ts`](../../research/repos/sd/openwhispr/src/config/prompts/registry.ts), [`src/utils/cleanupOutput.ts`](../../research/repos/sd/openwhispr/src/utils/cleanupOutput.ts), [`test/services/cleanupOutputValidation.test.js`](../../research/repos/sd/openwhispr/test/services/cleanupOutputValidation.test.js), [`LICENSE`](../../research/repos/sd/openwhispr/LICENSE).
- VoiceInk, [`AIPrompts.swift`](../../research/repos/sd/voiceink/VoiceInk/Core/Enhancement/AIPrompts.swift), [`LICENSE`](../../research/repos/sd/voiceink/LICENSE).
- Voquill, [`polished.txt`](../../research/repos/sd/voquill/scripts/prompts/polished.txt), [`README.md`](../../research/repos/sd/voquill/README.md), [`LICENCE`](../../research/repos/sd/voquill/LICENCE), [`docs/prompt.md`](../../research/repos/sd/voquill/docs/prompt.md).

## Referência final: técnica → fonte → licença → decisão

| Técnica | Fonte | Licença | Decisão |
|---|---|---|---|
| Corrigir backtrack só quando retratação é clara | OpenWispr docs; OpenWhisper config; Wispr Flow docs | OpenWispr por confirmar; MIT; proprietário | Adotar como ideia; implementação própria |
| Só estruturar lista com sequência consistente e itens preenchidos | OpenWispr docs | Licença do código não confirmada | Adotar como ideia, adaptada a pt-BR |
| Listas faladas/markers “primeiro/segundo” e prose fallback | OpenWhisper `config.py:578-582` | MIT | Adotar como código/prompt com atribuição, ou reescrever |
| Parágrafos por mudança real de tópico e cuidado com destino | OpenWhisper `config.py:584-599`; Wispr Flow docs | MIT; proprietário | Adotar como ideia; não inserir quebras em destino incerto |
| Comandos explícitos de linha/parágrafo/pontuação | OpenWispr/Wispr docs; OpenWhispr pt prompt | Por confirmar/proprietário/MIT | Adotar como ideia, com guards de contexto |
| Números convertidos apenas com contexto | OpenWispr docs; OpenWhispr pt prompt | Por confirmar; MIT | Adotar como ideia; implementar e testar locale pt-BR |
| Preservar tom, idioma, intenção e nomes; texto sem preâmbulo | OpenWhisper `config.py:540-547,601-610`; OpenWhispr pt | MIT | Adotar como prompt com atribuição, adaptar à tarefa ToolBox |
| Proibir travessão | Voquill `polished.txt:9` | AGPLv3 | Adotar como ideia; escrever regra própria |
| Modos de intensidade e verbatim vs polish | OpenWhisper presets; Wispr Flow styles; Voquill README | MIT; proprietário; AGPLv3 | Adotar como ideia, mapear ao contrato Natural/custom |
| Rejeição de output duplicado e retorno ao original | OpenWhispr validator/tests | MIT | Adotar como código com atribuição ou implementar equivalente; testar curtos |
| Prompt pt-BR de cleanup | OpenWhispr `src/locales/pt/prompts.json:2` | MIT | Adotar como prompt com atribuição; revisar acentos e políticas |
| Modelo local 2B/4B | Model cards OpenWhispr | Apache 2.0 conforme cards | Descartar para arquitetura atual; manter apenas referência documental |
| VoiceInk Refine local/macOS | VoiceInk docs/repo | GPL-3.0 | Descartar como dependência; inspiração de escopo apenas |
| Prompt Polished completo | Voquill `scripts/prompts/polished.txt` | AGPLv3 | Não reutilizar; inspiração apenas |

