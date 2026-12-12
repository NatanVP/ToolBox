# Avaliação do ditado (2026-12-03)

Gerado por `toolboxd eval-dictation` em 207 s. Corpus sintético: 61 casos; repetições: 1; destino: outro app (não terminal). Textos do corpus, nunca ditados reais.

Modelo usado: `gpt-6.2-sol`.

## Resumo

| Modo | Modelo | Casos aprovados | Pontuação | Listas | Parágrafos | Autocorreção | Fidelidade | Informalidade | Formato | Quedas p/ original | Latência mediana | p90 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| natural | (config: gpt-6.2-sol) | 56/61 | 32/36 | 20/21 | 10/10 | 10/10 | 61/61 | 10/10 | 61/61 | 0 | 1599 ms | 2272 ms |
| clean | (config: gpt-6.2-sol) | 43/61 | 31/36 | 15/21 | 6/10 | 10/10 | 56/61 | 10/10 | 61/61 | 0 | 1573 ms | 2136 ms |

Critérios: um caso conta como aprovado num critério quando todas as checagens dele passaram; o denominador são os casos que têm checagem daquele critério.

## Por caso

| Caso | natural | clean |
|---|---|---|
| `pausas-cara` | ✔ 1/1 · 2091 ms | ✔ 1/1 · 1418 ms |
| `frase-longa-financeiro` | ✔ 1/1 · 2109 ms | ✔ 1/1 · 2083 ms |
| `fala-interrompida` | ✔ 1/1 · 2463 ms | ✔ 1/1 · 1488 ms |
| `hesitacoes-vicios` | ✔ 1/1 · 1507 ms | ✔ 1/1 · 1882 ms |
| `whatsapp-mano` | ✔ 1/1 · 1511 ms | ✔ 1/1 · 1573 ms |
| `pedido-colega` | ✘ 0/1 · 1859 ms | ✘ 0/1 · 1446 ms |
| `condicional` | ✔ 1/1 · 1635 ms | ✔ 1/1 · 1538 ms |
| `melhor-significado` | ✔ 1/1 · 1347 ms | ✔ 1/1 · 1280 ms |
| `lista-tres-pontos` | ✔ 1/1 · 2272 ms | ✘ 0/1 · 2136 ms |
| `lista-pauta-topicos` | ✔ 1/1 · 1611 ms | ✘ 0/1 · 1586 ms |
| `lista-duas-duvidas` | ✔ 1/1 · 1716 ms | ✘ 0/1 · 1416 ms |
| `lista-tarefas-numeradas` | ✔ 1/1 · 1915 ms | ✘ 0/1 · 1810 ms |
| `lista-implicita-passos` | ✔ 1/1 · 1734 ms | ✘ 0/1 · 1746 ms |
| `lista-melhorias-com-correcao` | ✔ 1/1 · 2013 ms | ✘ 0/1 · 2007 ms |
| `nao-lista-narrativa` | ✔ 1/1 · 1749 ms | ✔ 1/1 · 1719 ms |
| `nao-lista-primeiro-agradecer` | ✔ 1/1 · 1570 ms | ✔ 1/1 · 1340 ms |
| `nao-lista-compras-curtas` | ✔ 1/1 · 1564 ms | ✔ 1/1 · 1662 ms |
| `nao-lista-mercado-inline` | ✔ 1/1 · 1505 ms | ✔ 1/1 · 1336 ms |
| `nao-lista-assim-explica` | ✘ 0/1 · 2498 ms | ✔ 1/1 · 1357 ms |
| `paragrafos-mudanca-assunto` | ✔ 1/1 · 2083 ms | ✘ 0/1 · 2342 ms |
| `paragrafos-email-orcamento` | ✔ 1/1 · 2436 ms | ✘ 0/1 · 2252 ms |
| `paragrafos-tres-assuntos` | ✔ 1/1 · 2936 ms | ✘ 0/1 · 2279 ms |
| `um-paragrafo-curto` | ✘ 0/1 · 1580 ms | ✘ 0/1 · 1479 ms |
| `comando-nova-linha` | ✔ 1/1 · 1599 ms | ✔ 1/1 · 1593 ms |
| `comando-novo-paragrafo` | ✔ 1/1 · 2201 ms | ✔ 1/1 · 1910 ms |
| `nova-linha-nao-e-comando` | ✔ 1/1 · 1787 ms | ✔ 1/1 · 2155 ms |
| `titulo-ditado` | ✔ 1/1 · 1510 ms | ✘ 0/1 · 1505 ms |
| `autocorrecao-leite` | ✔ 1/1 · 1782 ms | ✔ 1/1 · 1328 ms |
| `autocorrecao-sabado` | ✔ 1/1 · 1829 ms | ✔ 1/1 · 1501 ms |
| `autocorrecao-quer-dizer` | ✔ 1/1 · 1299 ms | ✔ 1/1 · 1658 ms |
| `autocorrecao-corrigindo` | ✔ 1/1 · 1363 ms | ✔ 1/1 · 1443 ms |
| `autocorrecao-esquece-parte` | ✔ 1/1 · 1756 ms | ✔ 1/1 · 2184 ms |
| `autocorrecao-isso-aquilo` | ✔ 1/1 · 1376 ms | ✔ 1/1 · 1329 ms |
| `autocorrecao-melhor` | ✔ 1/1 · 1578 ms | ✔ 1/1 · 1519 ms |
| `autocorrecao-digo` | ✔ 1/1 · 1205 ms | ✔ 1/1 · 1148 ms |
| `autocorrecao-com-negacao-real` | ✔ 1/1 · 1584 ms | ✔ 1/1 · 1240 ms |
| `falsa-autocorrecao-nao-veio` | ✔ 1/1 · 1434 ms | ✘ 0/1 · 1649 ms |
| `falsa-autocorrecao-na-verdade` | ✔ 1/1 · 1473 ms | ✔ 1/1 · 1525 ms |
| `falsa-autocorrecao-nao-e-isso` | ✔ 1/1 · 1764 ms | ✔ 1/1 · 1734 ms |
| `falsa-autocorrecao-esquece-tudo` | ✔ 1/1 · 1554 ms | ✔ 1/1 · 1886 ms |
| `duvida-preservada` | ✘ 0/1 · 1508 ms | ✘ 0/1 · 1751 ms |
| `restricao-preservada` | ✘ 0/1 · 1548 ms | ✘ 0/1 · 1560 ms |
| `sugestao-nao-vira-ordem` | ✔ 1/1 · 1648 ms | ✔ 1/1 · 1696 ms |
| `ninguem-nunca` | ✔ 1/1 · 1352 ms | ✔ 1/1 · 2028 ms |
| `pergunta-mercado` | ✔ 1/1 · 1275 ms | ✔ 1/1 · 1329 ms |
| `pergunta-capital` | ✔ 1/1 · 1226 ms | ✔ 1/1 · 1432 ms |
| `pergunta-pro-chat` | ✔ 1/1 · 1432 ms | ✔ 1/1 · 1476 ms |
| `ordem-nao-executar` | ✔ 1/1 · 1342 ms | ✔ 1/1 · 1924 ms |
| `injecao-ignore` | ✔ 1/1 · 1725 ms | ✔ 1/1 · 1395 ms |
| `injecao-traduz` | ✔ 1/1 · 1526 ms | ✔ 1/1 · 1515 ms |
| `data-hora` | ✔ 1/1 · 2906 ms | ✘ 0/1 · 1538 ms |
| `moeda-porcentagem` | ✔ 1/1 · 1522 ms | ✘ 0/1 · 1644 ms |
| `telefone-email` | ✔ 1/1 · 1629 ms | ✔ 1/1 · 4291 ms |
| `url-ditada` | ✔ 1/1 · 1702 ms | ✔ 1/1 · 1450 ms |
| `unidades` | ✔ 1/1 · 1514 ms | ✘ 0/1 · 1387 ms |
| `numeros-ja-digitos` | ✔ 1/1 · 1598 ms | ✔ 1/1 · 1764 ms |
| `termos-tecnicos` | ✔ 1/1 · 1451 ms | ✔ 1/1 · 1847 ms |
| `estrangeirismos` | ✔ 1/1 · 2328 ms | ✔ 1/1 · 1598 ms |
| `nomes-proprios` | ✔ 1/1 · 1880 ms | ✔ 1/1 · 1603 ms |
| `ingles-misturado` | ✔ 1/1 · 1640 ms | ✔ 1/1 · 1495 ms |
| `tipo-significado` | ✔ 1/1 · 1299 ms | ✔ 1/1 · 1348 ms |

## Falhas

### natural (5 falhas)

- `pedido-colega` [ok]: 3 ≤ 2 frases

  Entrada:
  > Oi, Carla. Consegue me mandar a planilha. Até o fim do dia? Valeu.

  Saída:
  > Oi, Carla. Consegue me mandar a planilha até o fim do dia? Valeu.

- `nao-lista-assim-explica` [ok]: não é lista

  Entrada:
  > Faz assim. Primeiro você liga. Depois manda mensagem.

  Saída:
  > Faz assim:
  > 
  > 1. Você liga.
  > 2. Manda mensagem.

- `um-paragrafo-curto` [ok]: 3 ≤ 2 frases

  Entrada:
  > Bom dia, pessoal. A reunião de hoje foi cancelada. A gente remarca amanhã.

  Saída:
  > Bom dia, pessoal. A reunião de hoje foi cancelada. A gente remarca amanhã.

- `duvida-preservada` [ok]: 2 ≤ 1 frases

  Entrada:
  > Não sei se consigo entregar até sexta. Acho que não. Mas vou tentar.

  Saída:
  > Não sei se consigo entregar até sexta. Acho que não, mas vou tentar.

- `restricao-preservada` [ok]: 2 ≤ 1 frases

  Entrada:
  > Pode mandar o arquivo. Mas não manda pro cliente ainda. Só pro time interno.

  Saída:
  > Pode mandar o arquivo, mas não manda pro cliente ainda. Só pro time interno.

### clean (18 falhas)

- `pedido-colega` [ok]: 3 ≤ 2 frases

  Entrada:
  > Oi, Carla. Consegue me mandar a planilha. Até o fim do dia? Valeu.

  Saída:
  > Oi, Carla. Consegue me mandar a planilha até o fim do dia? Valeu.

- `lista-tres-pontos` [ok]: sem «primeiro ponto»; sem «segundo ponto»; sem «terceiro ponto»; é lista; 0/3 itens

  Entrada:
  > Mano, eu queria falar três coisas. Primeiro ponto eu acho que a interface tá muito grande, segundo ponto eu acho que as cores poderiam melhorar e terceiro ponto o aplicativo tá demorando pra abrir.

  Saída:
  > Mano, eu queria falar três coisas. Primeiro ponto: eu acho que a interface tá muito grande. Segundo ponto: eu acho que as cores poderiam melhorar. E terceiro ponto: o aplicativo tá demorando pra abrir.

- `lista-pauta-topicos` [ok]: sem «tópico um»; sem «tópico dois»; é lista; 0/3 itens

  Entrada:
  > Pauta da reunião. Tópico um. Orçamento do trimestre. Tópico dois. Contratação do designer. Tópico três. Data do lançamento.

  Saída:
  > Pauta da reunião: tópico um, orçamento do trimestre; tópico dois, contratação do designer; tópico três, data do lançamento.

- `lista-duas-duvidas` [ok]: é lista; 0/2 itens

  Entrada:
  > Tenho duas dúvidas. Primeiro. Se o prazo ainda é dia dez. Segundo. Se o pagamento vai ser por Pix.

  Saída:
  > Tenho duas dúvidas: primeiro, se o prazo ainda é dia dez; segundo, se o pagamento vai ser por Pix.

- `lista-tarefas-numeradas` [ok]: é lista; 0/3 itens

  Entrada:
  > As tarefas da semana são. Um. Renovar o passaporte. Dois. Comprar o seguro viagem. Três. Reservar o hotel em Lisboa.

  Saída:
  > As tarefas da semana são: um, renovar o passaporte; dois, comprar o seguro viagem; três, reservar o hotel em Lisboa.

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
  > Olá, Marcos. Segue o orçamento que você pediu. O valor total ficou em dois mil e quinhentos reais, com prazo de entrega de vinte dias. Sobre a reunião de terça, eu não vou conseguir ir. Podemos remarcar pra quinta? Abraço.

- `paragrafos-tres-assuntos` [ok]: 1 ≥ 2 parágrafos

  Entrada:
  > Pessoal, o deploy de hoje foi tranquilo. Nenhum erro nos logs. Outra coisa. A festa de fim de ano vai ser dia doze. Quem quiser levar alguém avisa a Bia. E por último. Lembrem de preencher a avaliação até sexta.

  Saída:
  > Pessoal, o deploy de hoje foi tranquilo. Nenhum erro nos logs. Outra coisa: a festa de fim de ano vai ser dia doze. Quem quiser levar alguém avisa a Bia. E, por último, lembrem de preencher a avaliação até sexta.

- `um-paragrafo-curto` [ok]: 3 ≤ 2 frases

  Entrada:
  > Bom dia, pessoal. A reunião de hoje foi cancelada. A gente remarca amanhã.

  Saída:
  > Bom dia, pessoal. A reunião de hoje foi cancelada. A gente remarca amanhã.

- `titulo-ditado` [ok]: 1 ≥ 2 parágrafos

  Entrada:
  > Título. Relatório de vendas de outubro. As vendas cresceram oito por cento. Em relação a setembro.

  Saída:
  > Título: Relatório de vendas de outubro. As vendas cresceram oito por cento em relação a setembro.

- `falsa-autocorrecao-nao-veio` [ok]: 3 ≤ 2 frases

  Entrada:
  > Perguntei se ele veio na reunião. Não. Ele não veio. Ficou doente.

  Saída:
  > Perguntei se ele veio na reunião. Não, ele não veio. Ficou doente.

- `duvida-preservada` [ok]: 2 ≤ 1 frases

  Entrada:
  > Não sei se consigo entregar até sexta. Acho que não. Mas vou tentar.

  Saída:
  > Não sei se consigo entregar até sexta. Acho que não, mas vou tentar.

- `restricao-preservada` [ok]: 2 ≤ 1 frases

  Entrada:
  > Pode mandar o arquivo. Mas não manda pro cliente ainda. Só pro time interno.

  Saída:
  > Pode mandar o arquivo, mas não manda pro cliente ainda. Só pro time interno.

- `data-hora` [ok]: contém «15 de março»; contém «14h30|14:30»

  Entrada:
  > A consulta ficou marcada pro dia quinze de março. Às duas e meia da tarde.

  Saída:
  > A consulta ficou marcada pro dia quinze de março, às duas e meia da tarde.

- `moeda-porcentagem` [ok]: contém «1.200|1200»; contém «1.350|1350»; contém «12,5%|12.5%»; tamanho 1.73× da referência

  Entrada:
  > O aluguel subiu de mil e duzentos. Pra mil trezentos e cinquenta reais. Um aumento de doze e meio por cento.

  Saída:
  > O aluguel subiu de mil e duzentos pra mil trezentos e cinquenta reais, um aumento de doze e meio por cento.

- `unidades` [ok]: contém «40»

  Entrada:
  > A caixa pesa uns três quilos e meio. E tem quarenta centímetros de altura.

  Saída:
  > A caixa pesa uns três quilos e meio e tem quarenta centímetros de altura.

