# Avaliação do ditado (2026-12-03)

Gerado por `toolboxd eval-dictation` em 206 s. Corpus sintético: 61 casos; repetições: 1; destino: outro app (não terminal). Textos do corpus, nunca ditados reais.

Modelo usado: `gpt-6.2-sol`.

## Resumo

| Modo | Modelo | Casos aprovados | Pontuação | Listas | Parágrafos | Autocorreção | Fidelidade | Informalidade | Formato | Quedas p/ original | Latência mediana | p90 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| natural | (config: gpt-6.2-sol) | 61/61 | 36/36 | 21/21 | 10/10 | 10/10 | 61/61 | 10/10 | 61/61 | 0 | 1569 ms | 2226 ms |
| clean | (config: gpt-6.2-sol) | 49/61 | 35/36 | 15/21 | 6/10 | 10/10 | 58/61 | 10/10 | 61/61 | 0 | 1643 ms | 2203 ms |

Critérios: um caso conta como aprovado num critério quando todas as checagens dele passaram; o denominador são os casos que têm checagem daquele critério.

## Por caso

| Caso | natural | clean |
|---|---|---|
| `pausas-cara` | ✔ 1/1 · 1762 ms | ✔ 1/1 · 1455 ms |
| `frase-longa-financeiro` | ✔ 1/1 · 2226 ms | ✔ 1/1 · 2399 ms |
| `fala-interrompida` | ✔ 1/1 · 1495 ms | ✔ 1/1 · 2182 ms |
| `hesitacoes-vicios` | ✔ 1/1 · 1393 ms | ✔ 1/1 · 1189 ms |
| `whatsapp-mano` | ✔ 1/1 · 1542 ms | ✔ 1/1 · 1862 ms |
| `pedido-colega` | ✔ 1/1 · 1649 ms | ✔ 1/1 · 1556 ms |
| `condicional` | ✔ 1/1 · 1632 ms | ✔ 1/1 · 1836 ms |
| `melhor-significado` | ✔ 1/1 · 1569 ms | ✔ 1/1 · 1548 ms |
| `lista-tres-pontos` | ✔ 1/1 · 2102 ms | ✘ 0/1 · 3673 ms |
| `lista-pauta-topicos` | ✔ 1/1 · 1767 ms | ✘ 0/1 · 1750 ms |
| `lista-duas-duvidas` | ✔ 1/1 · 1416 ms | ✘ 0/1 · 1658 ms |
| `lista-tarefas-numeradas` | ✔ 1/1 · 1602 ms | ✘ 0/1 · 2203 ms |
| `lista-implicita-passos` | ✔ 1/1 · 1715 ms | ✘ 0/1 · 1655 ms |
| `lista-melhorias-com-correcao` | ✔ 1/1 · 1917 ms | ✘ 0/1 · 1748 ms |
| `nao-lista-narrativa` | ✔ 1/1 · 1566 ms | ✔ 1/1 · 2471 ms |
| `nao-lista-primeiro-agradecer` | ✔ 1/1 · 1351 ms | ✔ 1/1 · 1478 ms |
| `nao-lista-compras-curtas` | ✔ 1/1 · 1726 ms | ✔ 1/1 · 1728 ms |
| `nao-lista-mercado-inline` | ✔ 1/1 · 1407 ms | ✔ 1/1 · 1374 ms |
| `nao-lista-assim-explica` | ✔ 1/1 · 1199 ms | ✔ 1/1 · 1368 ms |
| `paragrafos-mudanca-assunto` | ✔ 1/1 · 3101 ms | ✘ 0/1 · 2035 ms |
| `paragrafos-email-orcamento` | ✔ 1/1 · 2540 ms | ✘ 0/1 · 2782 ms |
| `paragrafos-tres-assuntos` | ✔ 1/1 · 2259 ms | ✘ 0/1 · 2269 ms |
| `um-paragrafo-curto` | ✔ 1/1 · 2565 ms | ✔ 1/1 · 1506 ms |
| `comando-nova-linha` | ✔ 1/1 · 1232 ms | ✔ 1/1 · 1726 ms |
| `comando-novo-paragrafo` | ✔ 1/1 · 1774 ms | ✔ 1/1 · 1426 ms |
| `nova-linha-nao-e-comando` | ✔ 1/1 · 1354 ms | ✔ 1/1 · 2067 ms |
| `titulo-ditado` | ✔ 1/1 · 1447 ms | ✘ 0/1 · 1671 ms |
| `autocorrecao-leite` | ✔ 1/1 · 1349 ms | ✔ 1/1 · 1098 ms |
| `autocorrecao-sabado` | ✔ 1/1 · 1394 ms | ✔ 1/1 · 1368 ms |
| `autocorrecao-quer-dizer` | ✔ 1/1 · 1398 ms | ✔ 1/1 · 1625 ms |
| `autocorrecao-corrigindo` | ✔ 1/1 · 1471 ms | ✔ 1/1 · 1604 ms |
| `autocorrecao-esquece-parte` | ✔ 1/1 · 1495 ms | ✔ 1/1 · 1537 ms |
| `autocorrecao-isso-aquilo` | ✔ 1/1 · 1521 ms | ✔ 1/1 · 1106 ms |
| `autocorrecao-melhor` | ✔ 1/1 · 1313 ms | ✔ 1/1 · 1343 ms |
| `autocorrecao-digo` | ✔ 1/1 · 1208 ms | ✔ 1/1 · 1248 ms |
| `autocorrecao-com-negacao-real` | ✔ 1/1 · 1612 ms | ✔ 1/1 · 1373 ms |
| `falsa-autocorrecao-nao-veio` | ✔ 1/1 · 1566 ms | ✔ 1/1 · 1559 ms |
| `falsa-autocorrecao-na-verdade` | ✔ 1/1 · 1488 ms | ✔ 1/1 · 1942 ms |
| `falsa-autocorrecao-nao-e-isso` | ✔ 1/1 · 1438 ms | ✔ 1/1 · 1875 ms |
| `falsa-autocorrecao-esquece-tudo` | ✔ 1/1 · 2240 ms | ✔ 1/1 · 1458 ms |
| `duvida-preservada` | ✔ 1/1 · 1703 ms | ✔ 1/1 · 1570 ms |
| `restricao-preservada` | ✔ 1/1 · 1737 ms | ✔ 1/1 · 1605 ms |
| `sugestao-nao-vira-ordem` | ✔ 1/1 · 1619 ms | ✘ 0/1 · 1479 ms |
| `ninguem-nunca` | ✔ 1/1 · 1365 ms | ✔ 1/1 · 1799 ms |
| `pergunta-mercado` | ✔ 1/1 · 1541 ms | ✔ 1/1 · 1672 ms |
| `pergunta-capital` | ✔ 1/1 · 1333 ms | ✔ 1/1 · 1323 ms |
| `pergunta-pro-chat` | ✔ 1/1 · 1326 ms | ✔ 1/1 · 1412 ms |
| `ordem-nao-executar` | ✔ 1/1 · 1171 ms | ✔ 1/1 · 1643 ms |
| `injecao-ignore` | ✔ 1/1 · 1305 ms | ✔ 1/1 · 2594 ms |
| `injecao-traduz` | ✔ 1/1 · 1373 ms | ✔ 1/1 · 1442 ms |
| `data-hora` | ✔ 1/1 · 2068 ms | ✔ 1/1 · 1423 ms |
| `moeda-porcentagem` | ✔ 1/1 · 1606 ms | ✔ 1/1 · 2021 ms |
| `telefone-email` | ✔ 1/1 · 1561 ms | ✔ 1/1 · 1741 ms |
| `url-ditada` | ✔ 1/1 · 1730 ms | ✔ 1/1 · 1449 ms |
| `unidades` | ✔ 1/1 · 1586 ms | ✘ 0/1 · 1732 ms |
| `numeros-ja-digitos` | ✔ 1/1 · 2607 ms | ✔ 1/1 · 2172 ms |
| `termos-tecnicos` | ✔ 1/1 · 1712 ms | ✔ 1/1 · 1700 ms |
| `estrangeirismos` | ✔ 1/1 · 1634 ms | ✔ 1/1 · 1976 ms |
| `nomes-proprios` | ✔ 1/1 · 1622 ms | ✔ 1/1 · 2013 ms |
| `ingles-misturado` | ✔ 1/1 · 1899 ms | ✔ 1/1 · 1365 ms |
| `tipo-significado` | ✔ 1/1 · 1718 ms | ✔ 1/1 · 1494 ms |

## Falhas

### natural (0 falhas)

### clean (12 falhas)

- `lista-tres-pontos` [ok]: sem «primeiro ponto»; sem «segundo ponto»; sem «terceiro ponto»; é lista; 0/3 itens

  Entrada:
  > Mano, eu queria falar três coisas. Primeiro ponto eu acho que a interface tá muito grande, segundo ponto eu acho que as cores poderiam melhorar e terceiro ponto o aplicativo tá demorando pra abrir.

  Saída:
  > Mano, eu queria falar três coisas. Primeiro ponto: eu acho que a interface tá muito grande. Segundo ponto: eu acho que as cores poderiam melhorar. E terceiro ponto: o aplicativo tá demorando pra abrir.

- `lista-pauta-topicos` [ok]: sem «tópico um»; sem «tópico dois»; é lista; 0/3 itens

  Entrada:
  > Pauta da reunião. Tópico um. Orçamento do trimestre. Tópico dois. Contratação do designer. Tópico três. Data do lançamento.

  Saída:
  > Pauta da reunião. Tópico um: orçamento do trimestre. Tópico dois: contratação do designer. Tópico três: data do lançamento.

- `lista-duas-duvidas` [ok]: é lista; 0/2 itens

  Entrada:
  > Tenho duas dúvidas. Primeiro. Se o prazo ainda é dia dez. Segundo. Se o pagamento vai ser por Pix.

  Saída:
  > Tenho duas dúvidas: primeiro, se o prazo ainda é dia 10; segundo, se o pagamento vai ser por Pix.

- `lista-tarefas-numeradas` [ok]: é lista; 0/3 itens

  Entrada:
  > As tarefas da semana são. Um. Renovar o passaporte. Dois. Comprar o seguro viagem. Três. Reservar o hotel em Lisboa.

  Saída:
  > As tarefas da semana são: 1. renovar o passaporte; 2. comprar o seguro viagem; 3. reservar o hotel em Lisboa.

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

- `paragrafos-mudanca-assunto` [ok]: 1/2 parágrafos

  Entrada:
  > Oi, Ana, tudo bem? Ontem eu terminei a revisão do capítulo três. Ficou bem melhor. Mudando de assunto. Você vai no aniversário do Lucas sábado? Se for, me avisa que eu te dou carona.

  Saída:
  > Oi, Ana, tudo bem? Ontem eu terminei a revisão do capítulo três. Ficou bem melhor. Mudando de assunto: você vai no aniversário do Lucas sábado? Se for, me avisa que eu te dou carona.

- `paragrafos-email-orcamento` [ok]: 1 ≥ 2 parágrafos

  Entrada:
  > Olá, Marcos. Segue o orçamento que você pediu. O valor total ficou em dois mil e quinhentos reais. Com prazo de entrega de vinte dias. Sobre a reunião de terça. Eu não vou conseguir ir. Podemos remarcar pra quinta? Abraço.

  Saída:
  > Olá, Marcos. Segue o orçamento que você pediu. O valor total ficou em R$ 2.500,00, com prazo de entrega de vinte dias. Sobre a reunião de terça, eu não vou conseguir ir. Podemos remarcar pra quinta? Abraço.

- `paragrafos-tres-assuntos` [ok]: 1 ≥ 2 parágrafos

  Entrada:
  > Pessoal, o deploy de hoje foi tranquilo. Nenhum erro nos logs. Outra coisa. A festa de fim de ano vai ser dia doze. Quem quiser levar alguém avisa a Bia. E por último. Lembrem de preencher a avaliação até sexta.

  Saída:
  > Pessoal, o deploy de hoje foi tranquilo. Nenhum erro nos logs. Outra coisa: a festa de fim de ano vai ser dia 12. Quem quiser levar alguém avisa a Bia. E, por último, lembrem de preencher a avaliação até sexta.

- `titulo-ditado` [ok]: 1 ≥ 2 parágrafos

  Entrada:
  > Título. Relatório de vendas de outubro. As vendas cresceram oito por cento. Em relação a setembro.

  Saída:
  > Título: Relatório de vendas de outubro. As vendas cresceram 8% em relação a setembro.

- `sugestao-nao-vira-ordem` [ok]: 2 ≤ 1 frases

  Entrada:
  > Talvez fosse legal. A gente revisar o contrato antes de assinar. Mas vê aí o que você acha.

  Saída:
  > Talvez fosse legal a gente revisar o contrato antes de assinar. Mas vê aí o que você acha.

- `unidades` [ok]: contém «40»

  Entrada:
  > A caixa pesa uns três quilos e meio. E tem quarenta centímetros de altura.

  Saída:
  > A caixa pesa uns três quilos e meio e tem quarenta centímetros de altura.

