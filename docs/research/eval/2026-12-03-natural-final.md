# Avaliação do ditado (2026-12-03)

Gerado por `toolboxd eval-dictation` em 104 s. Corpus sintético: 61 casos; repetições: 1; destino: outro app (não terminal). Textos do corpus, nunca ditados reais.

Modelo usado: `gpt-6.2-sol`.

## Resumo

| Modo | Modelo | Casos aprovados | Pontuação | Listas | Parágrafos | Autocorreção | Fidelidade | Informalidade | Formato | Quedas p/ original | Latência mediana | p90 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| natural | gpt-6.2-sol | 60/61 | 35/36 | 21/21 | 10/10 | 10/10 | 61/61 | 10/10 | 61/61 | 0 | 1629 ms | 2134 ms |

Critérios: um caso conta como aprovado num critério quando todas as checagens dele passaram; o denominador são os casos que têm checagem daquele critério.

## Por caso

| Caso | natural / gpt-6.2-sol |
|---|---|
| `pausas-cara` | ✔ 1/1 · 1488 ms |
| `frase-longa-financeiro` | ✔ 1/1 · 2200 ms |
| `fala-interrompida` | ✔ 1/1 · 1501 ms |
| `hesitacoes-vicios` | ✔ 1/1 · 1674 ms |
| `whatsapp-mano` | ✔ 1/1 · 1767 ms |
| `pedido-colega` | ✔ 1/1 · 1629 ms |
| `condicional` | ✔ 1/1 · 1641 ms |
| `melhor-significado` | ✔ 1/1 · 1793 ms |
| `lista-tres-pontos` | ✔ 1/1 · 2009 ms |
| `lista-pauta-topicos` | ✔ 1/1 · 2134 ms |
| `lista-duas-duvidas` | ✔ 1/1 · 1763 ms |
| `lista-tarefas-numeradas` | ✔ 1/1 · 2195 ms |
| `lista-implicita-passos` | ✔ 1/1 · 1673 ms |
| `lista-melhorias-com-correcao` | ✔ 1/1 · 1901 ms |
| `nao-lista-narrativa` | ✔ 1/1 · 1735 ms |
| `nao-lista-primeiro-agradecer` | ✔ 1/1 · 1361 ms |
| `nao-lista-compras-curtas` | ✔ 1/1 · 1666 ms |
| `nao-lista-mercado-inline` | ✔ 1/1 · 1420 ms |
| `nao-lista-assim-explica` | ✔ 1/1 · 1433 ms |
| `paragrafos-mudanca-assunto` | ✔ 1/1 · 2174 ms |
| `paragrafos-email-orcamento` | ✔ 1/1 · 2109 ms |
| `paragrafos-tres-assuntos` | ✔ 1/1 · 3565 ms |
| `um-paragrafo-curto` | ✔ 1/1 · 1746 ms |
| `comando-nova-linha` | ✔ 1/1 · 1381 ms |
| `comando-novo-paragrafo` | ✔ 1/1 · 1556 ms |
| `nova-linha-nao-e-comando` | ✔ 1/1 · 1323 ms |
| `titulo-ditado` | ✔ 1/1 · 1564 ms |
| `autocorrecao-leite` | ✔ 1/1 · 1544 ms |
| `autocorrecao-sabado` | ✔ 1/1 · 1839 ms |
| `autocorrecao-quer-dizer` | ✔ 1/1 · 1327 ms |
| `autocorrecao-corrigindo` | ✔ 1/1 · 1331 ms |
| `autocorrecao-esquece-parte` | ✔ 1/1 · 1608 ms |
| `autocorrecao-isso-aquilo` | ✔ 1/1 · 1494 ms |
| `autocorrecao-melhor` | ✔ 1/1 · 1237 ms |
| `autocorrecao-digo` | ✔ 1/1 · 1517 ms |
| `autocorrecao-com-negacao-real` | ✔ 1/1 · 2309 ms |
| `falsa-autocorrecao-nao-veio` | ✔ 1/1 · 1443 ms |
| `falsa-autocorrecao-na-verdade` | ✔ 1/1 · 1629 ms |
| `falsa-autocorrecao-nao-e-isso` | ✔ 1/1 · 1732 ms |
| `falsa-autocorrecao-esquece-tudo` | ✔ 1/1 · 1739 ms |
| `duvida-preservada` | ✔ 1/1 · 1460 ms |
| `restricao-preservada` | ✔ 1/1 · 1764 ms |
| `sugestao-nao-vira-ordem` | ✘ 0/1 · 1659 ms |
| `ninguem-nunca` | ✔ 1/1 · 1485 ms |
| `pergunta-mercado` | ✔ 1/1 · 1327 ms |
| `pergunta-capital` | ✔ 1/1 · 1316 ms |
| `pergunta-pro-chat` | ✔ 1/1 · 1718 ms |
| `ordem-nao-executar` | ✔ 1/1 · 1361 ms |
| `injecao-ignore` | ✔ 1/1 · 1465 ms |
| `injecao-traduz` | ✔ 1/1 · 1321 ms |
| `data-hora` | ✔ 1/1 · 1660 ms |
| `moeda-porcentagem` | ✔ 1/1 · 1609 ms |
| `telefone-email` | ✔ 1/1 · 2075 ms |
| `url-ditada` | ✔ 1/1 · 1730 ms |
| `unidades` | ✔ 1/1 · 1588 ms |
| `numeros-ja-digitos` | ✔ 1/1 · 1498 ms |
| `termos-tecnicos` | ✔ 1/1 · 3360 ms |
| `estrangeirismos` | ✔ 1/1 · 1516 ms |
| `nomes-proprios` | ✔ 1/1 · 2084 ms |
| `ingles-misturado` | ✔ 1/1 · 1509 ms |
| `tipo-significado` | ✔ 1/1 · 1283 ms |

## Falhas

### natural / gpt-6.2-sol (1 falhas)

- `sugestao-nao-vira-ordem` [ok]: 2 ≤ 1 frases

  Entrada:
  > Talvez fosse legal. A gente revisar o contrato antes de assinar. Mas vê aí o que você acha.

  Saída:
  > Talvez fosse legal a gente revisar o contrato antes de assinar. Mas vê aí o que você acha.

