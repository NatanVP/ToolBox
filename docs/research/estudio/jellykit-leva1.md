# Estúdio, Leva 1: levantamento das 47 ferramentas no jellykit

Consulta em **4 de dezembro de 2026**, em https://jellykit.site, com o CLI `agent-browser` (Chromium headless, JavaScript ligado). Cada página foi aberta, o painel de opções foi lido pelos controles do formulário (rótulo, tipo e padrão) e cada ferramenta recebeu duas entradas: uma comum e uma de borda. Nenhum HTML, JS, texto ou ícone do site foi salvo no repositório; os rótulos aparecem entre aspas só para identificar o controle.

Convenções:
- **Opções**: `"rótulo"` · tipo · padrão. Tipos: *segmentado* (grupo de botões, um ativo), *caixa* (checkbox), *rádio*, *número* (com mín.–máx.), *lista* (select), *texto*, *chave* (switch).
- **Testes**: entrada → saída observada.
- **Recomendação**: manter / cortar / fazer melhor. Os ids e formatos são os das tabelas das Tasks 4 a 8 do plano.

## Achados gerais

1. **CRLF não pôde ser observado.** O `<textarea>` do navegador converte CRLF em LF antes de o JS do site ler o texto, então nenhuma ferramenta do jellykit "preserva" CRLF. No Estúdio a entrada chega pelo stdin, com CRLF intacto: toda ferramenta de linhas deve detectar a quebra dominante e devolvê-la (Review Focus 1).
2. **O site é anglocêntrico.** Palavras vazias, `&` → `and` no slug, singular de `itens` → `Iten` no TypeScript, frase terminada em `Dr.`, telefones e documentos dos EUA. É onde dá para fazer melhor em pt-BR.
3. **Vírgula decimal não existe.** Estatística, IN do SQL e Extrair números tratam a vírgula como separador (`3,5` vira `3` e `5`). O Estúdio deve aceitar vírgula decimal quando a pessoa escolher pt-BR (padrão).
4. **Erros de parse** de JSON e YAML trazem linha e coluna; XML diz só "Not well-formed" e Comparar JSON diz só que é inválido. No Estúdio, todos com linha e coluna (Review Focus 2).
5. **Muitas páginas são a mesma ferramenta com outro padrão** (Text Cleaner cobre trim, ordenar, inverter, embaralhar, tirar HTML e aspas; um único conversor cobre hex, binário, octal, \u, base32, rot13 e morse). Isso confirma a decisão do spec de juntar parecidas em uma ferramenta com variantes.
6. **Saída ao vivo** em tudo (sem botão Aplicar), cópia por botão; geradores têm "Regenerate/New/Shuffle". Bate com o spec.

## Mapa de URLs

| id | página(s) principal(is) no jellykit |
|---|---|
| `text.clean` | /tools/text-cleaner/ (+ trim-whitespace, remove-extra-spaces, remove-empty-lines, remove-duplicate-lines, smart-quotes: mesma ferramenta com outro padrão) |
| `text.case` | /tools/case-converter/ (+ camel-case, snake-case… uma página por caixa) |
| `text.sort` | /tools/sort-lines/, /tools/reverse-lines/, /tools/shuffle-lines/ (todas = Text Cleaner) |
| `text.replace` | /tools/find-replace/ |
| `text.extract` | /tools/extract-urls/ (+ emails, numbers, phone-numbers, hashtags, mentions: aba Extract do Text Cleaner) |
| `text.stats` | /tools/text-analyzer/ (+ word-counter, character-counter, line-counter, reading-time: mesma página) |
| `text.compare` | /tools/text-diff/ = /tools/diff-checker/ |
| `text.unaccent` | sem equivalente — proposta própria |
| `text.affix` | sem equivalente — proposta própria |
| `text.join_split` | sem equivalente direto (/tools/line-break-formatter/ é para legenda de Instagram) — proposta própria |
| `text.number_lines` | /tools/line-numbers/ |
| `text.slug` | /tools/slug-generator/ |
| `text.lorem` | /tools/lorem-ipsum/ |
| `text.redact` | /tools/text-redactor/ |
| `text.invisible` | /tools/whitespace-visualizer/ |
| `text.strip_html` | /tools/strip-html-tags/ (= Text Cleaner com "Strip HTML tags") |
| `text.markdown_html` | /tools/markdown-to-html/, /tools/html-to-markdown/ |
| `text.markdown_toc` | /tools/markdown-toc/ |
| `text.fancy` | /tools/fancy-text-generator/, /tools/fancy-to-plain-text/ |
| `text.markdown_format` | /tools/markdown-formatter/ |
| `text.repeated` | /tools/duplicate-word-finder/, /tools/repeated-phrase-finder/ (mesma página, abas) |
| `dev.codec` | /tools/base64/, base64-decode, url-encoder, url-decoder, html-entities, html-decode, hex-encoder, binary-converter, unicode-converter, base32-encoder, rot13, morse-code |
| `dev.hash` | /tools/hash-generator/ |
| `dev.json` | /tools/json-formatter/ (= json-validator, JSON Studio), /tools/json-sort-keys/, json-minifier, json-escape, json-unescape (uma página com lista "Operation") |
| `dev.yaml_json` | /tools/yaml-json/ |
| `dev.xml` | /tools/xml-formatter/ |
| `dev.sql` | /tools/sql-formatter/, /tools/sql-minifier/ |
| `dev.html_css` | /tools/html-formatter/, html-minifier, css-formatter, css-minifier |
| `dev.regex` | /tools/regex-tester/ |
| `dev.jwt` | /tools/jwt-decoder/ |
| `dev.uuid` | /tools/uuid-generator/, /tools/nanoid-generator/ |
| `dev.timestamp` | /tools/timestamp-converter/ |
| `dev.password` | /tools/password-generator/, /tools/random-string/ |
| `dev.base` | /tools/number-base-converter/ |
| `dev.url` | /tools/url-parser/ = /tools/url-cleaner/ |
| `dev.cron` | /tools/cron-helper/ |
| `dev.json_ts` | /tools/json-to-typescript/ |
| `dev.gitignore` | /tools/gitignore-generator/ |
| `data.csv_table` | /tools/csv-studio/ |
| `data.csv_clean` | /tools/csv-cleaner/ |
| `data.csv_json` | /tools/csv-to-json/, /tools/json-to-csv/ |
| `data.delimiter` | /tools/csv-delimiter-converter/ |
| `data.csv_validate` | /tools/csv-validator/ |
| `data.stats` | /tools/statistics-calculator/ |
| `data.json_tree` | /tools/json-viewer/ |
| `data.json_compare` | /tools/json-diff/ |
| `data.sql_in` | /tools/sql-in-clause/ |

---

# Texto

## text.clean — Limpar texto

URL: https://jellykit.site/tools/text-cleaner/

**Opções** (aba "Clean"; a aba "Extract" é o `text.extract`). Todas caixas, aplicadas em conjunto:
- `"Trim whitespace on each line"` · caixa · ligada
- `"Remove extra spaces"` · caixa · desligada
- `"Remove empty lines"` · caixa · ligada
- `"Remove duplicate lines"` · caixa · ligada
- `"Remove duplicates (ignore case)"` · caixa · desligada
- `"Remove leading line numbers"` · caixa · desligada
- `"Sort A → Z"`, `"Sort Z → A"`, `"Sort naturally (2 before 10)"`, `"Sort by length"`, `"Reverse line order"`, `"Shuffle lines"` · caixas · desligadas
- `"Remove URLs"`, `"Remove email addresses"`, `"Strip HTML tags"`, `"Smart quotes → straight quotes"` · caixas · desligadas

**Testes**
1. `"  banana  ⏎Ação⏎⏎bola⏎banana⏎10 itens⏎2 itens"` (padrões) → `"banana⏎Ação⏎bola⏎10 itens⏎2 itens"`: aparou, tirou a linha vazia e a segunda `banana`, manteve a primeira ocorrência e a ordem.
2. Só espaços e tab (`"   ⏎\t⏎"`) → `""`. Sem aviso; a quebra final some.

**Recomendação**
- Manter: trim por linha, colapsar espaços, tirar linhas vazias, deduplicar (com opção de ignorar caixa), tirar numeração no início, aspas tipográficas → retas, tirar URLs/e-mails.
- Cortar daqui: ordenar/inverter/embaralhar (vão para `text.sort`) e tirar HTML (vai para `text.strip_html`). Uma ferramenta, um assunto.
- Melhor: preservar CRLF e a presença ou ausência de quebra final; tratar NBSP e tab como espaço no "colapsar"; opção "deduplicar ignorando acentos"; padrões mais conservadores (só trim e linhas vazias ligados; deduplicar desligado, porque apaga conteúdo).

## text.case — Caixa

URL: https://jellykit.site/tools/case-converter/

**Opções**: nenhuma. A página mostra todas as saídas de uma vez, cada uma com botão de copiar: lowercase, UPPERCASE, Title Case, Sentence case, camelCase, PascalCase, snake_case, SCREAMING_SNAKE, kebab-case, Train-Case, dot.case, path/case, aLtErNaTiNg, iNVERSE.

**Testes**
1. `"olá mundo-cruel_XMLHttpRequest v2"` → camel `oláMundoCruelXmlHttpRequestV2`, snake `olá_mundo_cruel_xml_http_request_v2`, Title `Olá Mundo-Cruel_Xmlhttprequest V2`. Quebra siglas (`XMLHttp` → `xml_http`), mantém acentos nos casos de código.
2. Duas linhas (`"primeira linha⏎segunda Linha"`) → camel `primeiraLinha⏎segundaLinha`: converte por linha.

**Recomendação**
- Manter: as 11 variantes do plano; conversão por linha; separação de palavras por espaço, `-`, `_`, `.`, `/` e fronteira minúscula→maiúscula com siglas.
- Cortar: aLtErNaTiNg e iNVERSE (brincadeira, cabem em `text.fancy` se alguém pedir). Train-Case fica de fora da Leva 1.
- Melhor: Title Case em pt-BR com exceções (`de`, `da`, `do`, `e`, `em`…) como opção ligada; opção "remover acentos nos casos de código" (camel/snake/kebab/constant/dot/path), ligada por padrão, porque `olá_mundo` raramente é identificador válido; manter siglas (`XMLHttpRequest`) num modo "preservar siglas".

## text.sort — Ordenar linhas

URLs: https://jellykit.site/tools/sort-lines/, /reverse-lines/, /shuffle-lines/ (são o Text Cleaner com outra caixa marcada).

**Opções**: as caixas de ordenação do Text Cleaner (ver `text.clean`), mais as de limpeza junto.

**Testes**
1. `"item 10⏎Água⏎bola⏎ação⏎Item 2⏎zebra"` com "Sort naturally" → `ação⏎Água⏎bola⏎Item 2⏎item 10⏎zebra`: comparação sem caixa, ciente de acentos (`ação` antes de `Água`) e com números naturais.
2. Mesma entrada com "Sort A → Z" → `ação⏎Água⏎bola⏎item 10⏎Item 2⏎zebra` (lexical: `10` antes de `2`).

**Recomendação**
- Manter: az, za, natural, por tamanho, inverter, embaralhar (as variantes do plano).
- Melhor: colação pt-BR explícita (`Ação` < `Bola`, `é` junto de `e`), estável; opções "ignorar caixa" (ligada), "deduplicar ao ordenar", "linhas vazias no fim"; preservar CRLF e quebra final; "por tamanho" com desempate alfabético.

## text.replace — Localizar e substituir

URL: https://jellykit.site/tools/find-replace/

**Opções**
- `"Find"` · texto · exemplo `dog`
- `"Replace with"` · texto · exemplo `cat`
- `"Regex"` · caixa · desligada
- `"Match case"` · caixa · desligada
- `"Whole words"` · caixa · **ligada**

Mostra a contagem de substituições ("1 replaced").

**Testes**
1. Find `a`, Replace `X`, `"banana Ana A casa"` (palavra inteira, sem caixa) → `"banana Ana X casa"`, "1 replaced".
2. Regex `(\w+)@(\w+)` → `$2 at $1` em `"ana@ex e bob@corp"` → `"ex at ana e corp at bob"`. Regex inválida `([` → mensagem "Invalid pattern" e a saída fica igual à entrada.

**Recomendação**
- Manter: texto/regex, caixa, palavra inteira, grupos `$1`, contagem.
- Melhor: palavra inteira desligada por padrão (surpreende quem troca um trecho); `\b` ciente de Unicode (`ação` é uma palavra); opção "ignorar acentos"; escapes `\n` e `\t` no campo de troca; erro de regex com a posição; várias regras em sequência (lista de pares) como extensão futura.

## text.extract — Extrair

URL: https://jellykit.site/tools/extract-urls/ (aba "Extract" do Text Cleaner)

**Opções**
- tipo · rádio · URLs | Emails | Hashtags | Mentions | Numbers | Phone numbers (padrão conforme a página)
- um botão-alternância sem rótulo visível (provavelmente "únicos")

**Testes** com `"Veja https://ex.com/a?b=1, www.site.com.br e http://x.y/z. Mail: ana.b@example.com; tel (11) 99999-0000 e +55 11 4000-0000. #rust #ação @ana 3,5 -2 1.000,50 42"`:
1. URLs → `https://ex.com/a?b=1`, `www.site.com.br`, `http://x.y/z` (tira a pontuação final). E-mails → `ana.b@example.com`. Hashtags → `#rust`, `#ação`. Menções → `@ana`.
2. Números → `1, 11, 99999, -0000, 55, 4000, -0000, 3, 5, -2, 1.000, 50, 42`: quebra telefone e `3,5`. Telefones → `11) 99999-0000`, `+55 11 4000-0000`, `5 -2 1.000` (falso positivo e parêntese cortado).

**Recomendação**
- Manter: os 6 tipos; um item por linha; URLs com e sem esquema.
- Melhor: números com vírgula decimal e milhar pt-BR (`3,5`, `1.000,50`) e opção en-US; telefones BR (`(11) 99999-0000`, `+55 11 …`) sem pegar sequências numéricas soltas; opção "sem repetidos" (ligada) e "ordenar"; contagem no rodapé.

## text.stats — Contar e analisar

URL: https://jellykit.site/tools/text-analyzer/ (= word-counter, character-counter, line-counter, reading-time)

**Opções**
- `"Reading speed (words per minute)"` · número · 238 (50–1000)

Mostra: palavras, caracteres (com e sem espaço), frases, parágrafos, linhas, palavras únicas, bytes UTF-8, tempo de leitura e de fala, média de palavras por frase e de letras por palavra, palavra mais longa, palavras mais frequentes (sem palavras vazias).

**Testes**
1. `"Olá, mundo! Isto é um teste. Dr. Silva chegou às 9h.⏎⏎Segundo parágrafo aqui...⏎"` → 14 palavras, 80 caracteres, **5 frases** (conta `Dr.` como fim), 2 parágrafos, 4 linhas (conta a quebra final como linha), 84 bytes.
2. Frequentes: `é` e `um` foram filtrados, `9h` entrou como palavra. Sem acentos quebrados.

**Recomendação**
- Manter: os contadores, bytes, tempo de leitura (com velocidade editável), frequentes.
- Melhor: abreviações pt-BR (`Dr.`, `Sr.`, `Sra.`, `p.ex.`, `etc.`) não terminam frase; linha final vazia não conta; palavras vazias em pt-BR; contagem de caracteres por grafema (emoji = 1); saída Info sem mexer no Resultado (como o plano define).

## text.compare — Comparar textos

URL: https://jellykit.site/tools/text-diff/ (= diff-checker)

**Opções**
- modo · segmentado · `"Text / code"` (ativo) | `"JSON (semantic)"`
- visão · segmentado · `"Side by side"` (ativo) | `"Unified"`
- `"Ignore whitespace"` · caixa · desligada
- `"Ignore case"` · caixa · desligada
- botões Swap, Export patch, Load sample

**Testes**
1. `"linha um⏎linha dois⏎linha três"` × `"linha um⏎linha 2⏎linha três⏎nova"` → lado a lado com números de linha, "+2 −1", "2 additions, 1 deletion".
2. A linha trocada (`dois` → `2`) aparece como remoção + adição; não há destaque dentro da linha (nenhum elemento de palavra marcado).

**Recomendação**
- Manter: ignorar espaços e caixa, contagem +/−, Swap, exportar patch unificado.
- Melhor: destaque por palavra dentro da linha alterada; padrão Entrada × Resultado (spec), com "colar outro texto"; opção "ignorar quebra final e CRLF × LF"; o modo JSON fica em `data.json_compare`.

## text.unaccent — Remover acentos

Sem equivalente — proposta própria.

**Opções sugeridas**
- `"Manter ç"` · caixa · desligada
- `"Também ligaduras e símbolos"` (`æ` → `ae`, `ß` → `ss`, `ø` → `o`, `“”` → `""`) · caixa · ligada
- `"Só minúsculas"` · caixa · desligada

**Testes propostos**
1. `"Ação, pão e café à noite"` → `"Acao, pao e cafe a noite"`.
2. `"Straße, Ærø, naïve, 😀, 中文"` → `"Strasse, AEro, naive, 😀, 中文"` (o que não tem forma ASCII fica como está).

**Recomendação**: NFD e remoção das marcas combinantes (categoria Mn), mais a tabela pequena de ligaduras; não mexer em emoji nem em escritas sem latim.

## text.affix — Prefixo e sufixo por linha

Sem equivalente — proposta própria.

**Opções sugeridas**
- `"Prefixo"` · texto · vazio
- `"Sufixo"` · texto · vazio
- `"Pular linhas vazias"` · caixa · ligada
- `"Remover em vez de adicionar"` · caixa · desligada (tira o prefixo/sufixo quando presente)
- aceitar `\t` e `{n}` (número da linha) nos campos

**Testes propostos**
1. Prefixo `- [ ] `, `"comprar pão⏎⏎ligar"` → `"- [ ] comprar pão⏎⏎- [ ] ligar"`.
2. Prefixo `'`, sufixo `',` em `"a⏎b"` → `"'a',⏎'b',"`; com CRLF a quebra continua CRLF.

**Recomendação**: simples e previsível; nada de interpretar o texto.

## text.join_split — Juntar e quebrar linhas

Sem equivalente direto. O /tools/line-break-formatter/ é para legenda de Instagram ("Keep blank lines", "Trim lines", "Collapse extra spaces", "Move hashtags to the end", todas ligadas; espaçador "Dots" ou "Blank line"). Teste: `"  Primeira  linha  #tag⏎⏎⏎fim"` → `"Primeira linha⏎⠀⏎fim⏎⠀⏎.⏎.⏎.⏎#tag"` (usa o caractere braille vazio U+2800 como linha "em branco"). Não serve de base.

**Opções sugeridas**
- variante · segmentado · `join` | `split` | `wrap`
- join: `"Separador"` · texto · `", "`; `"Pular vazias"` · caixa · ligada; `"Aparar cada item"` · caixa · ligada
- split: `"Quebrar em"` · texto · `","`; `"Regex"` · caixa · desligada; `"Aparar"` · caixa · ligada
- wrap: `"Largura"` · número · 80 (10–500); `"Quebrar palavras longas"` · caixa · desligada

**Testes propostos**
1. join com `", "` em `"a⏎ b ⏎⏎c"` → `"a, b, c"`; split com `","` em `"a, b,,c"` → `"a⏎b⏎⏎c"` (ou sem a vazia se "pular vazias").
2. wrap 20 em um parágrafo com acentos e emoji: quebra por largura de grafema, nunca no meio de palavra (a não ser com a opção).

## text.number_lines — Numerar linhas

URL: https://jellykit.site/tools/line-numbers/

**Opções**
- modo · segmentado · `"Add numbers"` (ativo) | `"Remove numbers"`
- `"Start at"` · número · 1
- `"Separator"` · texto · `". "`
- `"Align numbers"` · caixa · ligada
- `"Skip empty lines"` · caixa · desligada

**Testes**
1. `"alfa⏎⏎beta⏎"` → `"1. alfa⏎2. ⏎3. beta⏎4. "`: numera a linha vazia **e a quebra final** (cria um `4. ` que não existia). Com "Skip empty lines" → `"1. alfa⏎⏎2. beta⏎"`.
2. Remover em `"1. alfa⏎ 2) beta⏎10 - gama"` → `"alfa⏎beta⏎gama"`: reconhece `.`, `)` e ` - `.

**Recomendação**
- Manter: adicionar e remover, início, separador, alinhar, pular vazias.
- Melhor: quebra final nunca vira linha numerada; alinhamento com zeros ou espaços à escolha; preservar CRLF.

## text.slug — Slug de URL

URL: https://jellykit.site/tools/slug-generator/

**Opções**
- separador · segmentado · `"hyphen -"` (ativo) | `"underscore _"` | `"dot ."`
- `"Max length"` · número · 0 = sem limite (0–200)
- `"Lowercase"` · caixa · ligada
- `"Drop stop words (a, the, of…)"` · caixa · desligada

Um slug por linha.

**Testes**
1. `"Ação & Reação: o Guia — 2ª edição!"` → `acao-and-reacao-o-guia-2a-edicao` (`&` vira `and`, `ª` vira `a`).
2. `"  The end of the world  "` → `the-end-of-the-world`; com palavras vazias → `end-world`, mas o `o` do português continua.

**Recomendação**
- Manter: separador, limite (cortar em fronteira de palavra), minúsculas, uma por linha.
- Melhor: `&` → `e` em pt-BR (opção de idioma); palavras vazias pt-BR (`o`, `a`, `de`, `da`, `do`, `e`, `em`, `para`…) quando a opção está ligada; nunca deixar separador duplicado nem nas pontas.

## text.lorem — Lorem ipsum

URL: https://jellykit.site/tools/lorem-ipsum/

**Opções**
- unidade · segmentado · `"Paragraphs"` (ativo) | `"Sentences"` | `"Words"`
- `"How many"` · número · 3 (1–50)
- `"Start with “Lorem ipsum…”"` · caixa · ligada
- `"Wrap in <p> tags"` · caixa · desligada
- botões Shuffle e Copy

**Testes**
1. Padrão → 3 parágrafos começando por "Lorem ipsum dolor sit amet, consectetur adipiscing elit.", parágrafos separados por linha em branco.
2. Words com 3 → `lorem ipsum dolor` em minúsculas e sem ponto; rodapé "3 words · 17 characters".

**Recomendação**: igual (Generate com "Gerar" e "Gerar de novo"); vocabulário próprio do latim de domínio público; opção `<p>`; quantidade até 100.

## text.redact — Ocultar dados sensíveis

URL: https://jellykit.site/tools/text-redactor/

**Opções**
- tipos · caixas (com contagem do que achou) · `"Email addresses"` ligada, `"Phone numbers"` ligada, `"Payment card numbers"` ligada, `"IBANs"` ligada, `"IP addresses"` ligada, `"URLs"` desligada, `"US Social Security numbers"` ligada
- estilo · segmentado · `"█████"` (ativo) | `"[EMAIL]"` | `"•••• 4242"` (parcial)
- `"Also redact these words or names (one per line)"` · área de texto

**Testes** com `"Ana: ana@example.com, cel (11) 99999-0000, cartão 4111 1111 1111 1111, CPF 123.456.789-09, IP 192.0.2.1, https://x.com"`:
1. Blocos → e-mail, cartão, IP e **o CPF** cobertos; **o celular BR passou**.
2. Rótulos → `[EMAIL]`, `[CARD]`, `[IP]` e o CPF virou `[PHONE]`. Parcial → `a••@ex.com`, `•••• •••• •••• 1111`, `•••.•••.•89-09`.

**Recomendação**
- Manter: tipos com contagem, três estilos, lista de palavras extras.
- Melhor: padrões BR — CPF (com dígito verificador), CNPJ, celular/fixo BR com e sem DDD/+55, CEP, placa, chave Pix aleatória; cartão com Luhn; trocar SSN/IBAN por opções desligadas; rótulos em português (`[E-MAIL]`, `[CPF]`); nunca logar o que achou.

## text.invisible — Caracteres invisíveis

URL: https://jellykit.site/tools/whitespace-visualizer/

**Opções**: nenhuma configurável; botões `"Remove invisible characters"` e `"Copy cleaned text"`. Mostra o texto com símbolos (`→` tab, `·` espaço, `⍽` NBSP, `⟦ZW⟧` largura zero, `¶` fim de linha), uma tabela por tipo com contagem e aviso de espaço no fim da linha.

**Testes**
1. `"a\tb c​d e  ⏎fim"` → `a→b⍽c⟦ZW⟧d·e··¶⏎fim`, "No-break space ×1, Zero-width space ×1, Space ×3, Tab ×1", "Trailing whitespace on 1 line", "2 suspicious invisible characters".
2. Remover em `"a\tb c​d"` → `"a\tb cd"`: NBSP vira espaço, largura zero some, tab fica.

**Recomendação**
- Manter: as duas variantes do plano (`show`, `remove`), contagem por tipo.
- Melhor: no `show`, o Resultado não deve ser poluído (Info com a lista + realce na visualização); no `remove`, opções por classe (NBSP → espaço, largura zero e BOM, marcas bidi U+202A–202E/2066–2069, soft hyphen) e "espaço no fim da linha".

## text.strip_html — Remover tags HTML

URL: https://jellykit.site/tools/strip-html-tags/ (Text Cleaner com a caixa marcada)

**Opções**: as do Text Cleaner; nenhuma específica.

**Testes**
1. `"<p>Olá &amp; <b>mundo</b></p><script>alert(1)</script><br>linha 2 &lt;tag&gt;"` → `"Olá & mundolinha 2 <tag>"`: decodifica entidades e some com o `<script>` inteiro, mas **cola os blocos** (`mundolinha`).
2. `"<ul><li>um</li><li>dois</li></ul>a<br/>b &nbsp;c <!-- x -->"` → `"umdoisab  c "`: listas e `<br>` também colados.

**Recomendação**
- Manter: decodificar entidades, descartar `<script>`/`<style>`/comentários.
- Melhor: blocos (`p`, `div`, `li`, `h1–h6`, `tr`, `br`) viram quebra de linha; `li` com `- ` opcional; colapsar espaços; opção "manter links como `texto (url)`".

## text.markdown_html — Markdown ⇄ HTML

URLs: https://jellykit.site/tools/markdown-to-html/, https://jellykit.site/tools/html-to-markdown/

**Opções**: nenhuma nas duas.

**Testes**
1. MD → HTML com título, negrito, link, lista, tabela GFM, `<script>` e bloco ```` ```rs ```` → HTML com `<table>` com `<thead>`, `<pre><code class="language-rs">`, e o `<script>` **removido** (saída sanitizada).
2. HTML → MD com `h2`, `em`, `a`, `ul` e uma tabela sem cabeçalho → `## Sub`, `_você_`, `[link](https://a.b)`, `- a`, e a tabela virou `| 1 |⏎| --- |` (a primeira linha virou cabeçalho).

**Recomendação**
- Manter: GFM (tabelas, tachado, listas de tarefa), sanitização, classe `language-*`.
- Melhor: opção "sanitizar HTML" (ligada) e "HTML completo com `<html>`" (desligada); no sentido inverso, ênfase com `*` ou `_` à escolha e tabela sem cabeçalho com cabeçalho vazio em vez de promover a linha.

## text.markdown_toc — Sumário de Markdown

URL: https://jellykit.site/tools/markdown-toc/

**Opções**
- profundidade · segmentado · `"H1–H2"` | `"H1–H3"` (ativo) | `"All"`
- `"Numbered"` · caixa · desligada

**Testes**
1. `# Guia`, `## Instalação rápida`, `### Passo 1: baixar`, outro `## Instalação rápida`, um `# não é título` dentro de bloco de código e um `####` → lista aninhada com âncoras estilo GitHub (`#instalação-rápida`, depois `#instalação-rápida-1`), ignora o bloco de código e corta o H4.
2. Com "Numbered" → `1.` em todos os níveis (numeração do Markdown, não `1.1`).

**Recomendação**: igual; adicionar "nível mínimo" (pular o H1 do título), escolher indentação (2 ou 4) e âncora com acentos (GitHub) ou sem acentos.

## text.fancy — Texto estilizado

URLs: https://jellykit.site/tools/fancy-text-generator/, https://jellykit.site/tools/fancy-to-plain-text/

**Opções**: modo · segmentado · `"Style my text"` | `"Back to plain text"`. Mostra 28 estilos de uma vez (negrito, itálico, negrito itálico, sem serifa ×4, manuscrito, manuscrito negrito, fraktur ×2, duplo traço, monoespaçado, largura total, versalete, círculo, círculo cheio…), cada um com botão de copiar.

**Testes**
1. `"Olá Ação 123"` → negrito `𝐎𝐥á 𝐀çã𝐨 𝟏𝟐𝟑`: **as letras acentuadas ficam sem estilo**; círculo cheio põe `Á Ç Ã` em maiúscula comum.
2. De volta: `"𝐎𝐥𝐚́ 𝘪𝘵𝘢 ⓑⓤⓑ ʇxǝʇ S̶t̶r̶ sᴍᴀʟʟ"` → `"Olá ita bub txet Str small"`: o de ponta-cabeça não é desvirado (`txet`).

**Recomendação**
- Manter: as variantes do plano (bold, italic, script, strike, upside, smallcaps, bubble, plain).
- Melhor: acentos por decomposição (letra estilizada + marca combinante), para `Ação` sair inteiro no estilo; `plain` desfaz também o de ponta-cabeça (inverte a ordem); aviso curto de que leitores de tela soletram esses caracteres.

## text.markdown_format — Formatar Markdown

URL: https://jellykit.site/tools/markdown-formatter/

**Opções**: nenhuma.

**Testes**
1. `"Titulo⏎===⏎* um⏎+ dois⏎⏎⏎⏎#Sem espaço⏎1) a⏎1) b⏎texto   com espaços   ⏎"` → `"# Titulo⏎- um⏎- dois⏎⏎# Sem espaço⏎⏎1) a⏎1) b⏎texto   com espaços⏎"`: título setext vira ATX, marcadores viram `-`, linhas em branco repetidas viram uma, conserta `#Sem`, apara o fim da linha. Não pôs linha em branco depois do título nem renumerou a lista.
2. Tabela desalinhada, bloco de código com `*  nao mexer` e `- [ ] tarefa` → nada mudou (só ganhou a quebra final): não alinha tabelas, respeita o bloco de código.

**Recomendação**
- Manter: ATX, marcador único, uma linha em branco, conserto de `#Título`, respeitar código.
- Melhor: linha em branco antes e depois de títulos, listas e blocos; alinhar tabelas (por largura de grafema); listas numeradas `1.` sequenciais ou todas `1.` (opção); opções de marcador (`-`/`*`) e ênfase.

## text.repeated — Palavras e frases repetidas

URLs: https://jellykit.site/tools/duplicate-word-finder/, https://jellykit.site/tools/repeated-phrase-finder/ (mesma página com abas)

**Opções**
- aba · segmentado · `"Words"` | `"Phrases"`
- Words: `"Ignore common words (the, and, of…)"` · caixa · ligada; `"Min length"` · número · 3 (1–20)
- Phrases: `"Min words"` · número · 2 (2–8)

Mostra palavras dobradas ("the the") e uma tabela contagem × palavra/frase.

**Testes**
1. `"O gato gato subiu. O gato e o cachorro e o gato dormiram, dormiram muito no no sofá."` → `gato` 4, `dormiram` 2; dobradas: `gato gato` e `no no`. `dormiram, dormiram` não conta como dobrada (vírgula no meio).
2. Frases em `"em outras palavras, o projeto atrasou. Em outras palavras, o projeto acabou. o projeto ficou caro."` → `o projeto` 3, `em outras palavras o projeto` 2: ignora caixa e pontuação e funde frases sobrepostas na maior.

**Recomendação**: Info com as duas listas; palavras vazias pt-BR; dobradas também com vírgula no meio (opção); clicar no item realça as ocorrências na visualização.

---

# Dev

## dev.codec — Codificar e decodificar

URLs: /tools/base64/, /base64-decode/, /url-encoder/, /url-decoder/, /html-entities/, /html-decode/, /hex-encoder/, /binary-converter/, /unicode-converter/, /base32-encoder/, /rot13/, /morse-code/

**Opções**
- Base64: origem · segmentado · `"Text"` | `"File"`; direção · `"Encode"` | `"Decode"`; botão `"Use output as input"`. Decodifica Base64 e Base64URL.
- URL: direção · `"Encode"` | `"Decode"`; modo · `"Component"` (ativo) | `"Full URL"` | `"Form (+)"`; no decodificar, `"Treat + as space"` · caixa · ligada.
- HTML: direção; `"Escape quotes"` · caixa · ligada; `"Encode non-ASCII as &#x…;"` · caixa · desligada.
- Conversor único: `"Format"` · lista · Hex | Binary | Octal | Decimal bytes | Unicode code points | Escaped (\u) | Base32 | ROT13 | Morse code; direção `Text → X` | `X → Text`; separador · `"Space"` (ativo) | `"None"` | `"Comma"` | `"Line"`; `"Uppercase"` · caixa · desligada (hex).

**Testes**
1. `"Olá & <ação> 😀 a=b?c/d"`: Base64 = `btoa` dos bytes UTF-8 (com `=`); URL Component = `encodeURIComponent`, Full = `encodeURI`, Form usa `+`; HTML → `Olá &amp; &lt;ação&gt; 😀 &quot;q&quot; &#39;x&#39;`, com não-ASCII → `Ol&#xE1; … &#x1F600;`. `"Aé 😀"` → hex `41 c3 a9 20 f0 9f 98 80` (bytes UTF-8), `\u` → `Aé \u{1F600}`, `foobar` → base32 `MZXW6YTBOI======`.
2. Bordas: Base64 `"não é base64!"` → erro "Invalid character “ã”" com a lista do alfabeto; URL `%ZZ` → "malformed percent-escape"; HTML `&eacute;&nbsp;&bogus;` → `é`, NBSP e `&bogus;` mantido; hex `zz` → saída vazia sem mensagem; morse de `"SOS ação 1?"` → `... --- ... / .- --- / .---- ..--..` (**ç, ã e o são perdidos em silêncio**); morse desconhecido → descartado.

**Recomendação**
- Manter: as 10 variantes do plano com direção; Base64URL e sem `=`; modos de URL; aspas e não-ASCII no HTML; separadores.
- Melhor: Base64 que aceita quebras de linha e espaços ao decodificar e avisa se o resultado não é UTF-8 válido (mostrar hex); `\u` com par substituto (`😀`) ou `\u{…}` à escolha; morse que troca acentos pela letra base e avisa o que não tem código; erro com posição em hex/binário.

## dev.hash — Hash

URL: https://jellykit.site/tools/hash-generator/

**Opções**
- origem · segmentado · `"Text"` | `"Files"`
- saída · segmentado · `"Hex"` (ativo) | `"Base64"`
- `"Uppercase"` · chave · desligada
- `"HMAC"` · chave · desligada (abre o campo da chave)
- `"Expected hash"` · texto · vazio (compara)

Mostra SHA-256, SHA-384, SHA-512 e SHA-1 ("legacy") ao mesmo tempo. **Sem MD5**, apesar do título da página.

**Testes**
1. `"abc"` → SHA-256 `ba7816bf…`, SHA-1 `a9993e36…`, SHA-512 `ddaf35a1…` (vetores corretos), "3 bytes (UTF-8)".
2. Vazio → SHA-256 `e3b0c442…` (hash da string vazia, sem aviso).

**Recomendação**: Info com todos os algoritmos do plano (MD5 e SHA-1 marcados como legados), ou Text com o escolhido; hex/Base64, maiúsculas, HMAC com chave, comparar com o esperado (ignorando caixa e espaços). Aviso discreto quando a entrada termina em quebra de linha (causa comum de hash "errado"), com opção "ignorar quebra final".

## dev.json — JSON

URLs: https://jellykit.site/tools/json-formatter/ (= json-validator, JSON Studio), https://jellykit.site/tools/json-sort-keys/ (lista de operações)

**Opções**
- Formatter: visão · `"Raw"` | `"Tree"` | `"Table"` | `"Schema"` | `"YAML"` | `"CSV"`; indentação · `"2 spaces"` (ativo) | `"4 spaces"` | `"Tab"`; botões `"Beautify"`, `"Minify"`, Open, Sample.
- Página de operações: `"Operation"` · lista · Minify | Sort keys | Flatten | Unflatten | Escape as string | Unescape string | JSONPath query | To TypeScript; indentação `"2"` | `"4"`.

**Testes**
1. `{"b":1,"a":[1,2,{"ç":"ã"}],"n":1.0e3,"big":12345678901234567890}` → formatado em 2 espaços, ordem preservada, `1.0e3` vira `1000` e **`big` perde precisão** (`12345678901234567000`). Ordenar chaves em `{"b":1,"a":{"z":1,"y":[{"d":1,"c":2}]}}` → ordena em todos os níveis, inclusive dentro de arrays.
2. `{⏎  "a": 1,⏎  "b": [1,⏎}` → "Line 4, column 1 — Unexpected “}”: a value was expected (trailing comma?)" e botão "Go to error". Escapar `linha "1"⏎\tção` → `"linha \"1\"\n\tção"` (não escapa o não-ASCII).

**Recomendação**
- Manter: as variantes do plano (format, minify, validate, sort_keys, escape, unescape), indentação 2/4/tab, erro com linha, coluna e dica.
- Melhor: números preservados exatamente como vieram (serde_json com `arbitrary_precision` + `preserve_order`); validate como Info ("válido · 3 chaves · profundidade 4"); escape com opção `\uXXXX` para não-ASCII. Flatten/unflatten e JSONPath ficam fora da Leva 1.

## dev.yaml_json — YAML ⇄ JSON

URL: https://jellykit.site/tools/yaml-json/

**Opções**
- modo · segmentado · `"Format YAML"` | `"YAML → JSON"` (ativo) | `"JSON → YAML"`
- indentação · segmentado · `"2"` (ativo) | `"4"`

**Testes**
1. YAML com `ver: 1.10`, `cod: 0123`, `no: no`, `sim`, âncora `&a` e alias `*a` → JSON com `1.1`, `"0123"`, `"no"` (YAML 1.2: `no` não é booleano), alias expandido.
2. JSON → YAML com `"yes"`, `"1.10"`, `null`, `[]` e texto com `\n` → `a: 'yes'`, `b: '1.10'` (aspas onde precisa), `e: |-` (bloco literal). YAML quebrado (`a: [1,⏎b: 2`) → "Line 2, column 1: deficient indentation".

**Recomendação**: igual (YAML 1.2, aspas só quando necessário, bloco literal para multilinha, erro com linha e coluna); `1.10` → aviso de que vira `1.1` em JSON, ou preservar o literal com precisão arbitrária. Vários documentos (`---`) viram array JSON.

## dev.xml — Formatar XML

URL: https://jellykit.site/tools/xml-formatter/

**Opções**
- modo · segmentado · `"Format"` (ativo) | `"Minify"` | `"Validate"`
- indentação · segmentado · `"2"` (ativo) | `"4"` | `"Tab"`

**Testes**
1. `<?xml…?><r a="1"><!-- c --><x>texto <b>misto</b></x><e/><![CDATA[<raw>]]></r>` → indentado, mantém declaração, comentário, `<e/>` e CDATA; mas **quebra o conteúdo misto** (`texto` e `<b>misto</b>` em linhas separadas, o que muda o texto).
2. `<r><x></r>` → só "Error · Not well-formed", sem linha nem coluna.

**Recomendação**: quick-xml; conteúdo misto e `xml:space="preserve"` não são reindentados; erro com linha, coluna e a tag esperada; validate como Info.

## dev.sql — Formatar SQL

URLs: https://jellykit.site/tools/sql-formatter/, https://jellykit.site/tools/sql-minifier/

**Opções**
- modo · segmentado · `"Format"` | `"Minify"`
- `"Dialect"` · lista · Standard SQL (padrão) | PostgreSQL | MySQL | MariaDB | SQLite | SQL Server | Oracle PL/SQL | BigQuery | Snowflake | Redshift | Spark SQL | DuckDB | Trino/Presto
- palavras-chave · segmentado · `"UPPER"` (ativo) | `"lower"` | `"Preserve"`
- `"Indent width"` · número · 2 (1–8)

**Testes**
1. `select a, count(*) as n from t join u on u.id=t.uid where nome = 'São -- x' and b in (1,2) group by a order by n desc; -- fim` → cláusulas em linhas próprias, colunas indentadas, `count(*)` em minúscula (função não é palavra-chave), `=` com espaços, string com `--` intacta, comentário final mantido.
2. Minificar `SELECT a -- comentário⏎, b /* bloco */⏎FROM t⏎WHERE x = 'a  b'` → `SELECT a ,b FROM t WHERE x='a  b'`: tira comentários, preserva espaço dentro da string, deixa um ` ,` estranho.

**Recomendação**: sqlformat (format) + minificador próprio que respeita strings, identificadores entre aspas e comentários `--`/`/* */`; caixa das palavras-chave e indentação; dialeto só se o sqlformat suportar (senão, cortar).

## dev.html_css — Formatar HTML e CSS

URLs: https://jellykit.site/tools/html-formatter/, /html-minifier/, /css-formatter/, /css-minifier/

**Opções**
- linguagem · segmentado · `"HTML"` | `"CSS"`
- modo · segmentado · `"Beautify"` | `"Minify"`
- indentação (Beautify) · `"2"` (ativo) | `"4"` | `"Tab"`

**Testes**
1. HTML `<div><p>Oi <b>você</b></p><pre>  manter…</pre><br><img src=a.png></div>` → indentado, inline (`<b>`) na mesma linha, void sem barra; **o `<pre>` ganhou quebra e indentação** (muda o conteúdo). Minificar com comentário e `<pre>` → comentário removido, espaços colapsados (`<p> Oi você </p>`), `<pre>` preservado.
2. CSS `a{color:red;background:url("a;b.png")}@media (max-width:600px){a{color:blue}}` → formatado, `;` dentro de `url("…")` respeitado, sem `;` final no último item. Minificar com comentário e `content: "  x  "` → `a{content:"  x  ";color:red}`.

**Recomendação**: as 4 variantes do plano; `<pre>`, `<textarea>`, `<script>` e `<style>` com conteúdo intocado no Beautify; `;` final opcional; strings e comentários `/*! … */` preservados no CSS.

## dev.regex — Testador de regex

URL: https://jellykit.site/tools/regex-tester/

**Opções**
- `"Regular expression"` · texto
- flags · botões-alternância · `g` (ligada) | `i` | `m` | `s` | `u` | `y`
- `"Replace"` · alternância · desligada; abre `"Replacement"` · texto, e mostra `"Replacement result"`
- botões `"Pattern library"`, `"Cheatsheet"`

Lista os matches com posição (`5–12`), grupos numerados e nomeados, tempo ("2 matches · 0.0 ms").

**Testes**
1. `(?<ano>\d{4})-(\d{2})` em `"venc 2025-03 e 2026-12; ç 2024-1"` → 2 matches com `<ano>` e `$2`; `2024-1` não casa. Substituir `(\d{4})-(\d{2})` → `$2/$1` em `"em 2025-03 ok"` → `"em 03/2025 ok"`.
2. `(a` → "/(a/dg: Unterminated group" (mensagem do motor JS).

**Recomendação**: Info com matches, posições em caracteres (não bytes), grupos nomeados; modo substituir como Text (o plano já prevê); flags `i`, `m`, `s`, `x` do crate regex (sem lookaround: avisar quando a regex usa `(?=`/`(?<=` ou retrovisor, em vez de só falhar); limite de tamanho de autômato para não travar.

## dev.jwt — Decodificar JWT

URL: https://jellykit.site/tools/jwt-decoder/

**Opções**: nenhuma além do campo `"JWT"`; verificação HMAC opcional ("Verify with shared secret (HS256)").

**Testes**
1. `Bearer <HS256 com sub, name "Ação", iat, exp>` → tira o `Bearer `, mostra cabeçalho e payload formatados, acentos corretos, tabela de claims (`iat` "Issued at" e `exp` "Expires at" com data local e "há 3 anos"), selo EXPIRED, aviso de que decodificar não verifica assinatura.
2. `abc.def` → "A JWT has 3 parts separated by dots; this has 2."

**Recomendação**: igual, em Info; nomes das claims registradas em português (`iss`, `sub`, `aud`, `exp`, `nbf`, `iat`, `jti`); datas em pt-BR com fuso local; verificação HMAC com `hmac` (opção chave); nunca mandar a chave para log.

## dev.uuid — UUID e Nano ID

URLs: https://jellykit.site/tools/uuid-generator/, https://jellykit.site/tools/nanoid-generator/

**Opções**
- tipo · segmentado · `"v4 · random"` (ativo) | `"v7 · time-ordered"` | `"Nano ID"`
- `"How many"` · número · 10 (1–10000)
- `"Uppercase"`, `"Hyphens"`, `"Braces"` · alternâncias (UUID)
- Nano ID: `"Length"` · número · 21 (4–64); alfabeto personalizável
- botão `"Regenerate"`; campo `"UUID to inspect"` (decodifica versão e data do v7)

**Testes**
1. v4 → `66dad309-ab9d-4534-9466-…` (versão 4 na posição certa); v7 → três ids com o mesmo prefixo de tempo `01a2440a-ca8b-7…`, crescentes.
2. Nano ID padrão → 21 caracteres do alfabeto URL-safe (`bNlGEfngr5muMjmzIk6Pj`).

**Recomendação**: igual (Generate); quantidade 1–1000 como o plano; v7 monotônico dentro do mesmo milissegundo; inspecionar um UUID colado no Resultado como Info (versão, variante, data do v7) fica para depois.

## dev.timestamp — Timestamp ⇄ data

URL: https://jellykit.site/tools/timestamp-converter/

**Opções**
- `"Timestamp or date"` · texto
- unidade · segmentado · `"Auto"` (ativo) | `"s"` | `"ms"` | `"µs"` | `"ns"`
- botão `"Now"`; fusos extras (`"Add time zone"` · lista IANA)
- conversor reverso: `"Date & time"` · data-hora local; `"In time zone"` · lista (padrão do sistema)

**Testes**
1. `1700000000` → segundos/ms, ISO `2023-11-14T22:13:20.000Z`, local `terça-feira, 14 de novembro de 2023 às 19:13:20 BRT`, RFC 2822, relativo "há 3 anos", dia do ano 318 e semana ISO 46, lista de fusos. `1700000000123` → detectado como ms.
2. `2026-12-04 10:30` (sem fuso) → tratado como hora local (`13:30Z`). `ontem` → "Couldn’t read that as a date", com exemplos.

**Recomendação**: Transform por linha (o plano: `to_date`, `to_unix`; vazio = agora); detecção s/ms/µs/ns por magnitude; data sem fuso = local, com aviso; formatos de saída escolhíveis (ISO, local pt-BR, RFC 2822, só data); aceitar `dd/mm/aaaa hh:mm` pt-BR.

## dev.password — Senha e texto aleatório

URLs: https://jellykit.site/tools/password-generator/, https://jellykit.site/tools/random-string/

**Opções**
- tipo · segmentado · `"Password"` (ativo) | `"Passphrase"` | `"Random string"` | `"Secret key"`
- Password: `"Length"` · deslizante · 20 (6–128); `"Lowercase a–z"`, `"Uppercase A–Z"`, `"Digits 0–9"`, `"Symbols !@#"` · caixas · ligadas; `"Avoid look-alikes (Il1O0)"` · caixa · desligada; `"How many"` · número · 5 (1–50)
- Passphrase: `"Words"` · 6; `"Separator"` · `-`; `"Capitalize words"` · ligada; `"Add a digit"` · ligada
- Random string: `"Length"` · 32 (1–256); conjunto · `"A-z 0-9"` (ativo) | `"a-z 0-9"` | `"Hex"` | `"Digits"` | `"Base58"` | `"Custom"`
- Secret key: `128-bit` | `192-bit` | `256-bit` | `384-bit` | `512-bit` (hex/Base64/Base64URL)

**Testes**
1. Padrão → 5 senhas de 20 caracteres, "Excellent · 130 bits of entropy", gerado com `crypto.getRandomValues`.
2. Passphrase padrão → 6 palavras com `-`, capitalizadas e com um dígito.

**Recomendação**: variantes `password` e `string` do plano; garantir ao menos um de cada classe marcada; entropia em bits no painel; RNG do sistema (`getrandom`); passphrase com lista de palavras pt-BR de licença livre fica para depois (não copiar a lista do site).

## dev.base — Base numérica

URL: https://jellykit.site/tools/number-base-converter/

**Opções**
- modo · segmentado · `"Number bases"` (ativo) | `"Roman numerals"` | `"Number to words"`
- `"Number"` · texto · 255
- `"From base"` · lista · 2–36 (padrão Decimal)
- `"Custom base"` · número · 5 (2–36)

Mostra binário, octal, decimal, hexa, base 32, base 36 e a base personalizada ao mesmo tempo, mais complemento de dois (int8/16/32).

**Testes**
1. `ff` (base 16) → `11111111`, `377`, `255`, `7v`, `73`, int16/int32. `18446744073709551617` (base 10) → convertido exato (inteiros de qualquer tamanho).
2. `-5` → `-101` e complemento de dois `11111011`; `1.5` → "“.” isn’t a valid base-10 digit"; `12a` → idem com `a`.

**Recomendação**: Transform por linha (de/para 2–36, como o plano); inteiros grandes (u128 ou BigUint); prefixos `0x`, `0b`, `0o` aceitos e detectados; `_` e espaço como separador de dígitos ignorados; romanos e por extenso ficam fora.

## dev.url — Analisar e limpar URL

URL: https://jellykit.site/tools/url-parser/ (= url-cleaner)

**Opções**
- `"Remove all parameters"` · caixa · desligada
- `"Remove #fragment"` · caixa · desligada
- botão `"Copy clean link"`

Mostra o link limpo (tira `utm_*`, `fbclid`, `gclid` e outros rastreadores), as partes (protocolo, host, porta, caminho, segmentos decodificados, query, fragmento, origem, usuário) e a tabela de parâmetros com selo TRACKING.

**Testes**
1. `https://user:pw@Example.com:8080/a/b%20c?utm_source=x&id=7&fbclid=abc&q=a+b#sec` → limpo `https://user:pw@example.com:8080/a/b%20c?id=7&q=a+b#sec` ("Removed: utm_source, fbclid"), host em minúscula, `b c` decodificado nos segmentos, `q = a b`. **Mantém `user:pw` no link limpo.**
2. `example.com/a?x=1` (sem esquema) → assume `https://`.

**Recomendação**: `parse` (Info) e `clean` (Text) como no plano, por linha; no `clean`, remover credenciais (`user:pw@`) por padrão; lista de rastreadores ampliada (`utm_*`, `fbclid`, `gclid`, `mc_eid`, `igshid`, `si`, `ref_src`…) e editável no config; desembrulhar redirecionadores comuns (`google.com/url?q=`) como opção.

## dev.cron — Cron explicado

URL: https://jellykit.site/tools/cron-helper/

**Opções**: `"Cron expression"` · texto · `0 9 * * 1-5`; botões de exemplo (a cada 5 min, toda hora, dias úteis 9h, domingo 2h30, dia 1, a cada 6 h, dias 1 e 15, `@daily`). Mostra os campos rotulados, a descrição em inglês e as 8 próximas execuções no fuso local. Aceita nomes (MON, JAN) e um 6º campo inicial como segundos.

**Testes**
1. `*/15 9-18 * * 1-5` → campos separados e próximas: seg., 7/12/2026 09:00, 09:15, 09:30…
2. `0 0 31 2 *` → "At 00:00, on day 31 of the month, in February", **sem aviso de que nunca roda**. `0 0 * * 8 x` → "“x” isn’t valid in the day of week field".

**Recomendação**: Info com a descrição em português ("A cada 15 minutos, das 9h às 18h59, de segunda a sexta"), próximas 5–10 execuções em pt-BR, aviso quando nunca roda; erro por campo; aceitar `@daily`/`@hourly`/`@reboot` e 6 campos.

## dev.json_ts — JSON → TypeScript

URL: https://jellykit.site/tools/json-to-typescript/ (operação "To TypeScript" da página de JSON)

**Opções**: nenhuma.

**Testes**
1. `{"id":1,"nome-completo":"x","tags":["a"],"end":{"rua":"r","cep":null},"itens":[{"a":1},{"a":2,"b":"x"}],"vazio":[]}` → `interface Root` com `"nome-completo"` entre aspas, `tags: string[]`, `end: End`, `cep: null`, `vazio: unknown[]`, e `interface Iten { a: number; b?: string; }`: junta os objetos do array e marca `b` opcional, mas **singulariza `itens` como `Iten`** (regra do inglês).
2. `[1,"a",null]` → `export type Root = (number | string | null)[];`.

**Recomendação**: igual; nome do tipo filho = chave em PascalCase sem singularizar (ou singular só com `-s` em inglês e opção); opções "nome da raiz" (`Root`), `interface`/`type`, `null` → opcional; `readonly` opcional.

## dev.gitignore — Gerador de .gitignore

URL: https://jellykit.site/tools/gitignore-generator/

**Opções**: modelos · botões-alternância · Node.js, Next.js, macOS e VS Code ligados por padrão; também React, Python, Go, Rust, Java/Gradle/Maven, .NET, Ruby/Rails, PHP/Composer, Swift/Xcode, Android, Terraform, Docker, Windows, Linux, JetBrains IDEs, Vim/Emacs. `"Your own rules"` · área de texto. Rodapé "4 templates · 33 rules".

**Testes**
1. Padrão → seções `# Node.js` (inclui `.env`, `dist/`), `# Next.js`, `# macOS`, `# VS Code` (com `!.vscode/settings.json` etc.): 33 regras.
2. Só Rust + Linux → `# Rust` (`target/`, `**/*.rs.bk`, `*.pdb`) e `# Linux` (`*~`, `.fuse_hidden*`, `.directory`, `.Trash-*`, `.nfs*`): 8 regras.

**Recomendação**: Generate com múltipla escolha (a lista do plano); nenhum modelo ligado por padrão (ou o último usado); deduplicar regras entre modelos; **escrever os nossos modelos** ou usar github/gitignore (CC0-1.0, com atribuição), como o spec decide; não copiar os do site.

---

# Dados

## data.csv_table — Tabela CSV

URL: https://jellykit.site/tools/csv-studio/

**Opções**: só arquivo (`"Choose file"`, arrastar); não aceita colar. Depois de abrir: abas `"Table"` | `"Columns"` | `"Chart"`; resumo (linhas, colunas, % de vazios, duplicadas, delimitador); tipo inferido por coluna (`TEXT`, `INTEGER`…); painel de limpeza (o mesmo do CSV Cleaner); exportar CSV/TSV/JSON.

**Testes** (arquivo `nome,idade,cidade⏎  Ana ,30,SP⏎Ana,30,SP⏎Bia,,RJ⏎,,⏎Carl,41,BH⏎`):
1. → "4 rows · 3 columns · Missing values: 8.3% · Duplicates: 0 · Delimiter: Comma"; `idade` INTEGER; o vazio aparece como `-`. A linha `,,` toda vazia foi descartada na leitura.
2. `  Ana ` e `Ana` não contam como duplicadas (o trim não é aplicado antes da contagem).

**Recomendação**: Table no Resultado (o plano), com delimitador automático (`,` `;` tab `|`), cabeçalho fixo, tipo por coluna, contagem de vazios; nada de gráfico na Leva 1; a linha toda vazia aparece (não some em silêncio).

## data.csv_clean — Limpar CSV

URL: https://jellykit.site/tools/csv-cleaner/

**Opções** (só arquivo; mesma interface do CSV Studio): `"Trim spaces"`, `"Dedupe"`, `"Empty rows"`, `"Empty columns"` · botões de ação; localizar e substituir (`"All columns"` | `"Selected column"`, `"Regex"`, `"Match case"`, `"Whole cell"`, `"Replace all"`); por coluna: renomear, converter, dividir, apagar; `"Merge columns"`; Undo.

**Testes**: mesmos do `data.csv_table` (é a mesma tela): 4 linhas, 1 vazio, 0 duplicadas antes do trim.

**Recomendação**: Transform de texto com caixas em vez de botões de ação: aparar células (ligada), tirar linhas vazias (ligada), tirar colunas vazias, deduplicar linhas (depois do trim), normalizar aspas (só quando precisa) e quebras de linha; mantém o delimitador de entrada. Operações por coluna ficam fora da Leva 1.

## data.csv_json — CSV ⇄ JSON

URLs: https://jellykit.site/tools/csv-to-json/, https://jellykit.site/tools/json-to-csv/

**Opções**
- direção · segmentado · `"JSON → CSV"` | `"CSV → JSON"`
- delimitador · segmentado · `"Comma"` (ativo) | `"Semicolon"` | `"Tab"` | `"Pipe"`
- duas alternâncias sem rótulo, ligadas (pelo comportamento: "primeira linha é cabeçalho" e "inferir tipos")

**Testes**
1. CSV com `;`, `"São Paulo; SP"`, vazio e `"Carl ""C"""` → array de objetos; detectou `;` mesmo com Comma marcado; `30` virou número, o vazio virou `null`, aspas escapadas certas.
2. JSON → CSV `[{"a":1,"b":{"c":"x,y"}},{"a":2,"d":[1,2]}]` → `a;b.c;d⏎1;x,y;⏎2;;"1; 2"`: achata objetos em `b.c`, une colunas de todas as linhas, junta arrays com `; `.

**Recomendação**: igual; opção "inferir tipos" explícita (com `007` e CEP mantidos como texto quando têm zero à esquerda); vírgula decimal pt-BR (`3,5`) como número só com a opção pt-BR; JSON → CSV com BOM opcional para o Excel.

## data.delimiter — Trocar delimitador

URL: https://jellykit.site/tools/csv-delimiter-converter/

**Opções**
- `"Input delimiter"` · lista · Detect (padrão) | Comma | Tab | Semicolon | Pipe
- `"Output delimiter"` · lista · Comma (padrão) | Tab | Semicolon | Pipe
- aspas · segmentado · `"When needed"` (ativo) | `"Always"`
- `"Trim cells"` · caixa · ligada
- `"Windows line endings"` · caixa · desligada

**Testes**
1. `nome;idade;cidade⏎Ana; 30 ;"São Paulo, SP"⏎Bia;;Rio⏎"Carl ""C""";41;BH` → `nome,idade,cidade⏎Ana,30,"São Paulo, SP"⏎Bia,,Rio⏎"Carl ""C""",41,BH`: detectou `;`, aparou ` 30 `, pôs aspas só onde a vírgula aparece.
2. Aspas "Always" → todas as células entre aspas, inclusive o cabeçalho e o vazio (`""`).

**Recomendação**: igual (o plano já prevê de/para com auto); preservar a quebra de linha da entrada por padrão (em vez de forçar LF) e oferecer LF/CRLF; trim desligado por padrão (mudar delimitador não deveria mexer em conteúdo).

## data.csv_validate — Validar CSV

URL: https://jellykit.site/tools/csv-validator/

**Opções**: `"Input delimiter"` · lista · Detect (padrão) | Comma | Tab | Semicolon | Pipe.

**Testes**
1. `a,b,a⏎1,2,3⏎4,5⏎6,"7,8⏎9,10,11,12` → 4 problemas: "Line 4 Quoted field unterminated", "Line 1 Header “a” appears 2 times", "Line 3 Row has 2 fields, header has 3", "Line 4 Row has 2 fields…"; resumo "3 rows × 3 columns".
2. `a,b⏎1,2⏎3,4` → "✓ Valid: 2 rows, 2 columns, comma-separated".

**Recomendação**: igual, em Info, com linha **e coluna** de cada problema; também avisar cabeçalho vazio, espaços antes/depois de aspas, mistura de LF/CRLF e BOM.

## data.stats — Estatística

URL: https://jellykit.site/tools/statistics-calculator/

**Opções**: `"Numbers"` · área de texto ("Separate with commas, spaces or new lines…"); botão sem rótulo (provavelmente exemplo/limpar).

Mostra média, mediana, moda, contagem e soma, mín./máx./amplitude, desvio padrão e variância (amostra e população), quartis e IQR, P10/P90/P95/P99, outliers (1,5 × IQR), médias geométrica e harmônica, assimetria e CV, e um histograma. Os números saem em formato pt-BR (`8,5625`).

**Testes**
1. `1,5⏎2.5⏎3⏎10⏎abc⏎ -4 ⏎1.000,50` → **8 valores**: `1,5` virou `1` e `5`; `1.000,50` virou `1` e `50`; `abc` ignorado sem aviso. Média 8,5625, outlier 50.
2. `7` → média, mediana 7; desvio da amostra `-` (indefinido), população 0; "No repeats".

**Recomendação**: Info; entrada um número por linha (ou coluna escolhida de um CSV, como o plano diz); vírgula decimal pt-BR aceita (`3,5`, `1.000,50`) com detecção por linha e opção fixa; contar e mostrar as linhas ignoradas; sem histograma na Leva 1.

## data.json_tree — JSON em árvore

URL: https://jellykit.site/tools/json-viewer/ (visão "Tree" do JSON Studio)

**Opções**: visão · segmentado · `"Raw"` | `"Tree"` (ativo) | `"Table"` | `"Schema"` | `"YAML"` | `"CSV"`; indentação; Open, Sample, Copy, Export.

**Testes**
1. Exemplo do site → árvore com chaves e índices de array, objetos profundos recolhidos como `{5 keys}`, "Valid JSON · 526 B".
2. `{"a":[1,{"b":null}],"c":"x"}` → árvore com `{1 key}` recolhido e painel "Document": Size 28 B, Depth 4, Keys 3 (3 unique), Objects 2, Arrays 1, Values 3.

**Recomendação**: Tree no Resultado (o plano), recolher acima do 2º nível, copiar caminho (`$.a[1].b`) e valor do nó, busca por chave/valor, resumo do documento; erro com linha e coluna como no `dev.json`.

## data.json_compare — Comparar JSON

URL: https://jellykit.site/tools/json-diff/ (modo "JSON (semantic)" do Diff Checker)

**Opções**: as do `text.compare`, com o modo `"JSON (semantic)"` ativo.

**Testes**
1. `{"a":1,"b":[1,2],"c":{"d":"x"}}` × `{"c":{"d":"y"},"b":[1,2,3],"a":1}` → normaliza os dois (ordena chaves e formata) e faz diff de linhas: "+3 −2" (`2` → `2,`, `+ 3`, `"x"` → `"y"`). A ordem das chaves é ignorada.
2. Lado direito `{"a":1,}` → "The modified text is not valid JSON. Switch to Text mode or fix the JSON.", sem linha e coluna.

**Recomendação**: diff estrutural de verdade (lista de caminhos: `$.c.d: "x" → "y"`, `$.b[2]: adicionado 3`), além da visão por linhas; erro com linha e coluna; opção "arrays como conjunto (ignorar ordem)"; números comparados pelo valor (`1.0` = `1`).

## data.sql_in — Lista → IN do SQL

URL: https://jellykit.site/tools/sql-in-clause/

**Opções**
- `"Dialect"` · lista · PostgreSQL (padrão) | MySQL/MariaDB | SQLite | SQL Server (muda a citação do identificador: `"id"`, `` `id` ``, `[id]`)
- `"Column"` · texto · `id`
- aspas · segmentado · `"Auto"` (ativo) | `"'Always'"` | `"Never"`
- `"Remove duplicates"` · caixa · ligada

**Testes**
1. `10⏎20⏎10⏎O'Brien⏎ abc ⏎⏎007` → `"id" IN (⏎  '10', '20', 'O''Brien', 'abc', '007'⏎)`: deduplica, apara, pula vazias, escapa `'`; no Auto, um valor não numérico põe aspas em todos.
2. `1⏎2⏎3,5⏎-4` → `"id" IN (⏎  1, 2, 3, 5, -4⏎)`: a vírgula separa itens (`3,5` virou dois).

**Recomendação**: igual, mais: separar só por quebra de linha (ou opção "também vírgula/;"); `007` e números com zero à esquerda ficam como texto no Auto; quebrar em blocos de N (Oracle tem limite de 1000) como opção; coluna vazia gera só a lista `(…)`.

---

## Resumo para as Tasks 4 a 8

- **Preservar CRLF e quebra final** em toda ferramenta de linhas (o site não pode mostrar isso; nós podemos).
- **pt-BR de verdade**: colação na ordenação, palavras vazias, abreviações, `&` → `e`, telefones/CPF/CNPJ/CEP no Ocultar, vírgula decimal em Extrair, Estatística e CSV.
- **Erros com linha e coluna** em JSON, YAML, XML, CSV e Comparar JSON.
- **Não estragar conteúdo**: `<pre>` no HTML, conteúdo misto no XML, números grandes no JSON, blocos de código no Markdown.
- **Cortes** em relação ao site: gráficos, JSONPath, flatten, romanos/por extenso, dialetos de SQL que o formatador não cobre, aLtErNaTiNg/iNVERSE, ferramentas só de arquivo.
- Ferramentas sem equivalente (`text.unaccent`, `text.affix`, `text.join_split`): seguir as opções propostas aqui.
