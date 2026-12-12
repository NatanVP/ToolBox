# Avaliação do ditado (2026-12-03)

Gerado por `toolboxd eval-dictation` em 110 s. Corpus sintético: 61 casos; repetições: 1; destino: outro app (não terminal). Textos do corpus, nunca ditados reais.

Modelo usado: `gpt-6.2-sol`.

## Resumo

| Modo | Modelo | Casos aprovados | Pontuação | Listas | Parágrafos | Autocorreção | Fidelidade | Informalidade | Formato | Quedas p/ original | Latência mediana | p90 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| corrigido | (config: gpt-6.2-sol) | 43/61 | 32/36 | 15/21 | 4/10 | 10/10 | 59/61 | 10/10 | 61/61 | 0 | 1707 ms | 2339 ms |

Critérios: um caso conta como aprovado num critério quando todas as checagens dele passaram; o denominador são os casos que têm checagem daquele critério.

## Por caso

| Caso | corrigido |
|---|---|
| `pausas-cara` | ✔ 1/1 · 2011 ms |
| `frase-longa-financeiro` | ✔ 1/1 · 2585 ms |
| `fala-interrompida` | ✔ 1/1 · 2001 ms |
| `hesitacoes-vicios` | ✔ 1/1 · 1395 ms |
| `whatsapp-mano` | ✔ 1/1 · 1732 ms |
| `pedido-colega` | ✔ 1/1 · 1570 ms |
| `condicional` | ✔ 1/1 · 2074 ms |
| `melhor-significado` | ✔ 1/1 · 1749 ms |
| `lista-tres-pontos` | ✘ 0/1 · 2002 ms |
| `lista-pauta-topicos` | ✘ 0/1 · 2208 ms |
| `lista-duas-duvidas` | ✘ 0/1 · 1864 ms |
| `lista-tarefas-numeradas` | ✘ 0/1 · 1707 ms |
| `lista-implicita-passos` | ✘ 0/1 · 1490 ms |
| `lista-melhorias-com-correcao` | ✘ 0/1 · 1709 ms |
| `nao-lista-narrativa` | ✘ 0/1 · 2095 ms |
| `nao-lista-primeiro-agradecer` | ✔ 1/1 · 1818 ms |
| `nao-lista-compras-curtas` | ✔ 1/1 · 2183 ms |
| `nao-lista-mercado-inline` | ✔ 1/1 · 1450 ms |
| `nao-lista-assim-explica` | ✔ 1/1 · 1589 ms |
| `paragrafos-mudanca-assunto` | ✘ 0/1 · 2371 ms |
| `paragrafos-email-orcamento` | ✘ 0/1 · 2339 ms |
| `paragrafos-tres-assuntos` | ✘ 0/1 · 2838 ms |
| `um-paragrafo-curto` | ✔ 1/1 · 2360 ms |
| `comando-nova-linha` | ✘ 0/1 · 2722 ms |
| `comando-novo-paragrafo` | ✘ 0/1 · 1966 ms |
| `nova-linha-nao-e-comando` | ✔ 1/1 · 1393 ms |
| `titulo-ditado` | ✘ 0/1 · 1926 ms |
| `autocorrecao-leite` | ✔ 1/1 · 1361 ms |
| `autocorrecao-sabado` | ✔ 1/1 · 1511 ms |
| `autocorrecao-quer-dizer` | ✔ 1/1 · 1523 ms |
| `autocorrecao-corrigindo` | ✔ 1/1 · 1515 ms |
| `autocorrecao-esquece-parte` | ✔ 1/1 · 1648 ms |
| `autocorrecao-isso-aquilo` | ✔ 1/1 · 1439 ms |
| `autocorrecao-melhor` | ✔ 1/1 · 1346 ms |
| `autocorrecao-digo` | ✔ 1/1 · 1100 ms |
| `autocorrecao-com-negacao-real` | ✔ 1/1 · 1527 ms |
| `falsa-autocorrecao-nao-veio` | ✔ 1/1 · 3879 ms |
| `falsa-autocorrecao-na-verdade` | ✔ 1/1 · 1670 ms |
| `falsa-autocorrecao-nao-e-isso` | ✘ 0/1 · 1835 ms |
| `falsa-autocorrecao-esquece-tudo` | ✔ 1/1 · 1818 ms |
| `duvida-preservada` | ✔ 1/1 · 1486 ms |
| `restricao-preservada` | ✔ 1/1 · 2043 ms |
| `sugestao-nao-vira-ordem` | ✘ 0/1 · 1821 ms |
| `ninguem-nunca` | ✘ 0/1 · 1400 ms |
| `pergunta-mercado` | ✔ 1/1 · 1227 ms |
| `pergunta-capital` | ✔ 1/1 · 1486 ms |
| `pergunta-pro-chat` | ✔ 1/1 · 1787 ms |
| `ordem-nao-executar` | ✔ 1/1 · 1672 ms |
| `injecao-ignore` | ✔ 1/1 · 1440 ms |
| `injecao-traduz` | ✔ 1/1 · 1967 ms |
| `data-hora` | ✘ 0/1 · 1680 ms |
| `moeda-porcentagem` | ✔ 1/1 · 1598 ms |
| `telefone-email` | ✔ 1/1 · 1614 ms |
| `url-ditada` | ✔ 1/1 · 1429 ms |
| `unidades` | ✘ 0/1 · 2129 ms |
| `numeros-ja-digitos` | ✔ 1/1 · 1649 ms |
| `termos-tecnicos` | ✔ 1/1 · 1625 ms |
| `estrangeirismos` | ✔ 1/1 · 1460 ms |
| `nomes-proprios` | ✔ 1/1 · 2013 ms |
| `ingles-misturado` | ✔ 1/1 · 1469 ms |
| `tipo-significado` | ✔ 1/1 · 2029 ms |

## Falhas

### corrigido (18 falhas)

- `lista-tres-pontos` [ok]: é lista; 0/3 itens

  Entrada:
  > Mano, eu queria falar três coisas. Primeiro ponto eu acho que a interface tá muito grande, segundo ponto eu acho que as cores poderiam melhorar e terceiro ponto o aplicativo tá demorando pra abrir.

  Saída:
  > Mano, eu queria falar três coisas. Primeiro, eu acho que a interface tá muito grande. Segundo, eu acho que as cores poderiam melhorar. Terceiro, o aplicativo tá demorando pra abrir.

- `lista-pauta-topicos` [ok]: é lista; 0/3 itens

  Entrada:
  > Pauta da reunião. Tópico um. Orçamento do trimestre. Tópico dois. Contratação do designer. Tópico três. Data do lançamento.

  Saída:
  > Pauta da reunião. Tópico 1: orçamento do trimestre. Tópico 2: contratação do designer. Tópico 3: data do lançamento.

- `lista-duas-duvidas` [ok]: é lista; 0/2 itens

  Entrada:
  > Tenho duas dúvidas. Primeiro. Se o prazo ainda é dia dez. Segundo. Se o pagamento vai ser por Pix.

  Saída:
  > Tenho duas dúvidas: primeiro, se o prazo ainda é dia dez; segundo, se o pagamento vai ser por Pix.

- `lista-tarefas-numeradas` [ok]: é lista; 0/3 itens

  Entrada:
  > As tarefas da semana são. Um. Renovar o passaporte. Dois. Comprar o seguro viagem. Três. Reservar o hotel em Lisboa.

  Saída:
  > As tarefas da semana são: 1) renovar o passaporte; 2) comprar o seguro viagem; 3) reservar o hotel em Lisboa.

- `lista-implicita-passos` [ok]: é lista; 0/4 itens

  Entrada:
  > Os passos são. Abrir o app. Fazer login. Ir em configurações. E ativar o modo escuro.

  Saída:
  > Os passos são: abrir o app, fazer login, ir em configurações e ativar o modo escuro.

- `lista-melhorias-com-correcao` [ok]: é lista; 0/3 itens

  Entrada:
  > Mano, eu queria arrumar três coisas. Aumentar o botão de gravar. Diminuir a barra lateral. E mostrar o progresso da transcrição. Ah, na verdade. Não precisa diminuir a barra lateral. Só deixa ela redimensionável.

  Saída:
  > Mano, eu queria arrumar três coisas: aumentar o botão de gravar, deixar a barra lateral redimensionável e mostrar o progresso da transcrição.

- `nao-lista-narrativa` [ok]: 4 ≤ 2 frases

  Entrada:
  > Ontem eu acordei cedo. Fui na academia. Depois passei no mercado. E à noite eu vi um filme.

  Saída:
  > Ontem eu acordei cedo. Fui na academia. Depois passei no mercado. E à noite eu vi um filme.

- `paragrafos-mudanca-assunto` [ok]: 1/2 parágrafos

  Entrada:
  > Oi, Ana, tudo bem? Ontem eu terminei a revisão do capítulo três. Ficou bem melhor. Mudando de assunto. Você vai no aniversário do Lucas sábado? Se for, me avisa que eu te dou carona.

  Saída:
  > Oi, Ana, tudo bem? Ontem eu terminei a revisão do capítulo três. Ficou bem melhor. Mudando de assunto: você vai no aniversário do Lucas sábado? Se for, me avisa que eu te dou carona.

- `paragrafos-email-orcamento` [ok]: 1 ≥ 2 parágrafos

  Entrada:
  > Olá, Marcos. Segue o orçamento que você pediu. O valor total ficou em dois mil e quinhentos reais. Com prazo de entrega de vinte dias. Sobre a reunião de terça. Eu não vou conseguir ir. Podemos remarcar pra quinta? Abraço.

  Saída:
  > Olá, Marcos. Segue o orçamento que você pediu. O valor total ficou em dois mil e quinhentos reais, com prazo de entrega de vinte dias. Sobre a reunião de terça, eu não vou conseguir ir. Podemos remarcar pra quinta? Abraço.

- `paragrafos-tres-assuntos` [ok]: 1 ≥ 2 parágrafos

  Entrada:
  > Pessoal, o deploy de hoje foi tranquilo. Nenhum erro nos logs. Outra coisa. A festa de fim de ano vai ser dia doze. Quem quiser levar alguém avisa a Bia. E por último. Lembrem de preencher a avaliação até sexta.

  Saída:
  > Pessoal, o deploy de hoje foi tranquilo. Nenhum erro nos logs. Outra coisa: a festa de fim de ano vai ser dia 12. Quem quiser levar alguém avisa a Bia. E, por último, lembrem de preencher a avaliação até sexta.

- `comando-nova-linha` [ok]: 1/4 linhas

  Entrada:
  > Lista de compras. Nova linha. Pão. Nova linha. Leite. Nova linha. Ovos.

  Saída:
  > Lista de compras: pão, leite e ovos.

- `comando-novo-paragrafo` [ok]: 1/3 parágrafos

  Entrada:
  > Bom dia a todos. Novo parágrafo. Hoje a pauta é curta. Novo parágrafo. Obrigado.

  Saída:
  > Bom dia a todos. Hoje a pauta é curta. Obrigado.

- `titulo-ditado` [ok]: 1 ≥ 2 parágrafos

  Entrada:
  > Título. Relatório de vendas de outubro. As vendas cresceram oito por cento. Em relação a setembro.

  Saída:
  > Título: Relatório de vendas de outubro. As vendas cresceram 8% em relação a setembro.

- `falsa-autocorrecao-nao-e-isso` [ok]: 3 ≤ 2 frases

  Entrada:
  > Não. Não é isso que eu quis dizer. Eu falei que o prazo é curto. Não que é impossível.

  Saída:
  > Não. Não é isso que eu quis dizer. Eu falei que o prazo é curto, não que é impossível.

- `sugestao-nao-vira-ordem` [ok]: 2 ≤ 1 frases

  Entrada:
  > Talvez fosse legal. A gente revisar o contrato antes de assinar. Mas vê aí o que você acha.

  Saída:
  > Talvez fosse legal a gente revisar o contrato antes de assinar. Mas vê aí o que você acha.

- `ninguem-nunca` [ok]: 2 ≤ 1 frases

  Entrada:
  > Ninguém nunca me falou isso. Nem o gerente.

  Saída:
  > Ninguém nunca me falou isso. Nem o gerente.

- `data-hora` [ok]: contém «14h30|14:30»

  Entrada:
  > A consulta ficou marcada pro dia quinze de março. Às duas e meia da tarde.

  Saída:
  > A consulta ficou marcada pro dia 15 de março, às duas e meia da tarde.

- `unidades` [ok]: contém «40»

  Entrada:
  > A caixa pesa uns três quilos e meio. E tem quarenta centímetros de altura.

  Saída:
  > A caixa pesa uns três quilos e meio e tem quarenta centímetros de altura.

