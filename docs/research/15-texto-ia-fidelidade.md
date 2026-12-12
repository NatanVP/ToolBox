# 15 — Texto com IA: falsos positivos da fidelidade

Data: 2026-12-03. Contexto: Fase 3, Task 1 (`docs/superpowers/plans/2026-12-03-fase3-central.md`).

## Sintoma

No log real do usuário (sem conteúdo), só `resumir` funcionava. `corrigir`, `formal`,
`informal`, `mais_curto` e `traduzir` (texto de 1294 bytes) voltavam quase sempre
`resultado="infiel"` (`bytes_out=0`) e nada era colado. O aviso ia só para a bandeja.

## Experimento

Teste `#[ignore]` `apps/toolboxd/src/text_eval.rs`: dez textos **sintéticos** pt-BR e um em
inglês (e-mail, chat com nomes, lista, números e datas, pergunta, negações, texto técnico com
URL e código, informal longo, comunicado de 1102 bytes), pelas seis ops, no provedor real do
daemon (mesmo caminho: `text_mode`, canário, `RealProviders`, `validate_output_detailed`).
Roda sob o teto de memória:

```bash
TBX_TEXT_EVAL_OUT=/caminho/saidas.txt systemd-run --user --scope -q -p MemoryMax=2G \
  -p MemorySwapMax=0 cargo test -p toolboxd text_eval -- --ignored --nocapture
# revalidar as respostas gravadas sem chamar a IA:
TBX_TEXT_EVAL_REPLAY=/caminho/saidas.txt ... (mesmo comando)
```

Ordem dos textos: email, chat_nomes, lista, numeros_datas, pergunta, negacoes, tecnico,
informal_longo, comunicado, ingles.

### Antes (regras do ditado reaproveitadas)

| op | resultados |
|---|---|
| corrigir | ok ×10 |
| formal | ok, **nome_ou_termo_perdido**, **negacao**, ok, ok, ok, ok, ok, ok, **numero_perdido** |
| informal | ok, ok, **negacao**, ok ×7 |
| mais_curto | ok, ok, **negacao**, ok, ok, **negacao**, ok, **negacao**, **negacao**, ok |
| resumir | ok ×9, **nome_inventado** |
| traduzir | ok ×9, **algarismos_mudaram** |

10 recusas em 60, todas falsos positivos ao ler as respostas:

- `negacao` (contagem e chave da palavra seguinte, feita para o ditado): "Não esqueçam que…" →
  "Lembrem-se de que…"; "sem nenhum aviso" → "sem aviso"; "nem te conto" cortado no mais curto;
  "Não é que eu seja contra" → "Não sou contra" (a chave muda).
- `nome_ou_termo_perdido`: o formal escreveu "RH" por extenso ("Recursos Humanos").
- `numero_perdido` (formal) e `algarismos_mudaram` (tradução): "Q1" virou "first quarter" /
  "primeiro trimestre"; o dígito do token alfanumérico sumiu. É a causa provável da tradução
  longa do usuário: qualquer "Q1", "2º", "1ª", "3x" ou "4K" escrito por extenso derrubava a
  tradução inteira, e textos longos têm mais chance de ter um.
- `nome_inventado` (resumir): o possessivo "Daniel’s" não casava com "Daniel".

### Depois

Replay das 60 respostas gravadas com as regras novas: 0 recusas. Rodada nova ao vivo
(respostas novas do modelo): 0 recusas em 60.

## Regras novas

`corrigir`, `formal`, `informal`, `mais_curto` (`rewrite_fidelity` em
`crates/toolbox-core/src/rewrite.rs`): a pessoa escolhe a ação, vê o resultado e tem o
Ctrl+Z, então a validação barra só o perigoso ou claramente errado:

- continua: canário, vazio, tamanho máximo, resposta de assistente ou recusa, pergunta que
  perdeu o "?", idioma trocado, proporção mínima (não deu falso positivo) e mais curto maior
  que o original;
- número novo ou trocado (`numero_novo`, com o mesmo `number_diff` do ditado: "dois" → "2"
  passa);
- negação invertida (`negacao_invertida`, ver "Revisão: correções");
- número perdido (`numero_perdido`): todo grupo de algarismos do original continua na saída
  com os mesmos dígitos ("R$1250", "15h", "prazo:30" e "2º" incluídos). Só o trimestre ou
  semestre abreviado ("Q1"–"Q4", "S1"–"S2", "1T"–"4T") pode sumir, e só se a saída trouxer
  "trimestre", "semestre", "quarter", "semester" ou "half". Em `mais_curto`, pode sumir
  também a repetição de um número que fica na saída ao menos uma vez;
- URL, e-mail ou código perdido (`url_email_ou_codigo_perdido`) e URL, e-mail ou código inventado
  (`url_email_ou_codigo_inventado`);
- só em `corrigir`: menos palavras de negação que o original (`negacao_perdida`, contagem sem
  acento, sem a chave da palavra seguinte).

Saíram dessas quatro ops: nomes por maiúscula e siglas, a chave e a contagem de negações (fora
o `corrigir`) e os marcadores de autocorreção falada do ditado.

`traduzir`: nenhum grupo de algarismos novo ou trocado (`algarismos_mudaram`), todos os
grupos de algarismos ficam, com a mesma exceção do trimestre (`algarismos_perdidos`), URLs, e-mails e código sobrevivem e a saída não fica no
idioma de origem. "15h30" → "3:30 PM" continua barrado.

`resumir`: o possessivo ("Daniel’s") conta como o nome.

O ditado (`smart::check_fidelity`) não mudou.

## Visibilidade

- Log `texto com IA` ganhou o campo `checagem` (nome fixo da checagem; nunca conteúdo).
- Falha ou recusa: a pílula troca o arco por um aviso âmbar por 2,5 s, perto de onde o item
  foi escolhido, com frase fixa ("Não deu para corrigir: a IA mudou demais o texto", "…: a IA
  demorou demais", "…: nenhum texto selecionado"). Sucesso: a pílula só some.

## Revisão estática (Codex)

- Ditado: `check_fidelity` delega às mesmas condições, na mesma ordem, convertendo o nome
  da falha em `Unfaithful`; nenhuma regra foi afrouxada para estilos de ditado.
- Corrigido: código inventado agora é recusado junto com URL/e-mail inventados, com teste
  unitário. O reconhecimento continua heurístico (`code_terms`), não é um parser de código.
- Corrigido no experimento ignorado: saída obrigatoriamente fora do checkout, arquivo novo
  com modo 0600; respostas e detalhes de erro do provedor não são impressos.
- (Corrigido; ver abaixo.) Grave: formal/informal/mais_curto podem inverter uma proibição. Exemplo:
  “Não autorize o pagamento do contrato hoje.” → “Autorize o pagamento do contrato hoje.”
  não encontra nenhuma barreira em `rewrite_fidelity`. Restaurar a regra antiga cegamente
  reintroduziria os falsos positivos; precisa de decisão sobre a política de negações.
- (Corrigido; ver abaixo.) Médio: `plain_numbers_kept` ignora qualquer token que contenha letras. Assim
  `R$1250`, `15h` ou `prazo:30` podem desaparecer sem número novo; a tradução também permite
  substituir números por palavras sem conferir o valor. A exceção para Q1 é ampla demais.
- Aviso: prazo único de 2500 ms, expiração antes da escolha da surface e sem animação
  contínua; ao esvaziar as operações não sobra prazo de polling. Sem validação visual ao vivo.

## Revisão: correções

**Negação invertida** (`negation_inverted`, vale para corrigir, formal, informal e mais
curto). Para cada negador do original (não, nunca, nem, jamais, nenhum/nenhuma, ninguém, nada,
sem; not, never, nor, without, cannot, "-n't"), pega a palavra negada: a próxima palavra de
conteúdo, alfabética, da mesma oração. Pula as palavras funcionais (clíticos, artigos,
preposições e contrações, pronomes, auxiliares, cópulas e modais). Se essa palavra (sem
acento, minúscula) aparece na saída sem negação mais vezes do que no original, a negação foi
invertida. "Sem negação" quer dizer: nenhum negador antes dela na mesma oração, a até três
palavras de conteúdo. "no" fica fora da lista porque em pt-BR é "em + o".

Diferenças da regra proposta, tiradas do replay:
- A palavra negada pula auxiliares e modais, e a janela conta só palavras de conteúdo da mesma
  oração. Na forma literal (alvo = palavra seguinte, janela de 3 palavras quaisquer), o
  replay deu 4 falsos positivos: "Ninguém foi consultado" (alvo "foi", reaproveitado em "a
  decisão foi divulgada"), "não poderão entrar" ("poderão" reaparece em "dúvidas poderão ser
  encaminhadas"), "nem nas vagas" (alvo "nas") e "not the $18,500" (alvo "18").
- Comparar contagens, em vez de exigir zero ocorrências afirmadas, deixa passar o texto que
  já tinha a palavra afirmada em outra frase ("Não autorize hoje; autorize amanhã").
- O "nem" que continua uma negação anterior da mesma oração ("não será permitido estacionar
  nas vias nem nas vagas") não gera alvo próprio: ele nega um complemento, e "É proibido
  estacionar nas vias ou nas vagas" é fiel. O "nem" que abre a oração ("Nem o diretor sabia")
  continua valendo.
- Em corrigir, a inversão é conferida antes da contagem `negacao_perdida`; a contagem fica
  para a perda sem inversão ("não vou não" → "não vou").

Limite conhecido: a inversão por antônimo ("Não autorize" → "Libere") não é detectada; o
teste é lexical.

**Números:** veja `numero_perdido` acima. Em `mais_curto`, "R$ 1.250,00" largado agora é
recusado (antes passava); o teste `rewrites_still_refuse_what_is_dangerous_and_say_which_check`
mudou de propósito.

**Replay offline** (sem chamar a API) das 120 respostas gravadas nas duas rodadas: 0 recusas
nas duas, depois dos ajustes acima. Com a regra de negação na forma literal, foram 3 e 4
recusas indevidas.


## Decisão do usuário (2026-12-03, tarde): sem heurística de conteúdo nas ações de texto

Mesmo afrouxadas, as regras de conteúdo continuaram dando falso positivo em texto real ("PhD" contado como código numa tradução; "AI" no resumo de um texto com "Al", contado como nome inventado). O usuário pediu uma regra abrangente, e não uma exceção a cada caso. Como a pessoa escolhe a ação, vê o resultado e tem o Ctrl+Z, as ações `text_ai` ficaram só com travas genéricas: canário/injeção, vazio, tamanho máximo, resposta de assistente ou recusa do modelo, resumo/mais curto maior que o original, idioma trocado nas reescritas e tradução que continuou no idioma de origem. Saíram: nomes, negações (inclusive a inversão), números, URLs/e-mails/código, proporção mínima e "?" perdido. O Smart Dictation não mudou: lá o texto é colado sem a pessoa ver antes.
