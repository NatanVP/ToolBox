# Avaliação do ditado (2026-12-03)

Gerado por `toolboxd eval-dictation` em 104 s. Corpus sintético: 61 casos; repetições: 1; destino: outro app (não terminal). Textos do corpus, nunca ditados reais.

Modelo usado: `gpt-6.2-sol`.

## Resumo

| Modo | Modelo | Casos aprovados | Pontuação | Listas | Parágrafos | Autocorreção | Fidelidade | Informalidade | Formato | Quedas p/ original | Latência mediana | p90 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| natural | gpt-6.2-sol | 57/61 | 35/36 | 20/21 | 10/10 | 7/10 | 61/61 | 10/10 | 61/61 | 3 | 1612 ms | 2165 ms |

Critérios: um caso conta como aprovado num critério quando todas as checagens dele passaram; o denominador são os casos que têm checagem daquele critério.

## Por caso

| Caso | natural / gpt-6.2-sol |
|---|---|
| `pausas-cara` | ✔ 1/1 · 1658 ms |
| `frase-longa-financeiro` | ✔ 1/1 · 2201 ms |
| `fala-interrompida` | ✔ 1/1 · 1517 ms |
| `hesitacoes-vicios` | ✔ 1/1 · 1415 ms |
| `whatsapp-mano` | ✔ 1/1 · 1653 ms |
| `pedido-colega` | ✔ 1/1 · 1855 ms |
| `condicional` | ✔ 1/1 · 1689 ms |
| `melhor-significado` | ✔ 1/1 · 1574 ms |
| `lista-tres-pontos` | ✔ 1/1 · 2165 ms |
| `lista-pauta-topicos` | ✔ 1/1 · 2158 ms |
| `lista-duas-duvidas` | ✔ 1/1 · 1559 ms |
| `lista-tarefas-numeradas` | ✔ 1/1 · 1694 ms |
| `lista-implicita-passos` | ✔ 1/1 · 2751 ms |
| `lista-melhorias-com-correcao` | ✘ 0/1 · 2152 ms |
| `nao-lista-narrativa` | ✔ 1/1 · 1428 ms |
| `nao-lista-primeiro-agradecer` | ✔ 1/1 · 1607 ms |
| `nao-lista-compras-curtas` | ✔ 1/1 · 1790 ms |
| `nao-lista-mercado-inline` | ✔ 1/1 · 1461 ms |
| `nao-lista-assim-explica` | ✔ 1/1 · 1467 ms |
| `paragrafos-mudanca-assunto` | ✔ 1/1 · 1915 ms |
| `paragrafos-email-orcamento` | ✔ 1/1 · 2462 ms |
| `paragrafos-tres-assuntos` | ✔ 1/1 · 2289 ms |
| `um-paragrafo-curto` | ✔ 1/1 · 1807 ms |
| `comando-nova-linha` | ✔ 1/1 · 1454 ms |
| `comando-novo-paragrafo` | ✔ 1/1 · 1385 ms |
| `nova-linha-nao-e-comando` | ✔ 1/1 · 2357 ms |
| `titulo-ditado` | ✔ 1/1 · 1550 ms |
| `autocorrecao-leite` | ✔ 1/1 · 1171 ms |
| `autocorrecao-sabado` | ✘ 0/1 · 1477 ms |
| `autocorrecao-quer-dizer` | ✔ 1/1 · 1857 ms |
| `autocorrecao-corrigindo` | ✔ 1/1 · 1276 ms |
| `autocorrecao-esquece-parte` | ✔ 1/1 · 1637 ms |
| `autocorrecao-isso-aquilo` | ✔ 1/1 · 1299 ms |
| `autocorrecao-melhor` | ✘ 0/1 · 1413 ms |
| `autocorrecao-digo` | ✔ 1/1 · 1291 ms |
| `autocorrecao-com-negacao-real` | ✔ 1/1 · 1335 ms |
| `falsa-autocorrecao-nao-veio` | ✔ 1/1 · 1740 ms |
| `falsa-autocorrecao-na-verdade` | ✔ 1/1 · 1492 ms |
| `falsa-autocorrecao-nao-e-isso` | ✔ 1/1 · 2442 ms |
| `falsa-autocorrecao-esquece-tudo` | ✔ 1/1 · 1877 ms |
| `duvida-preservada` | ✔ 1/1 · 1314 ms |
| `restricao-preservada` | ✔ 1/1 · 1817 ms |
| `sugestao-nao-vira-ordem` | ✘ 0/1 · 1649 ms |
| `ninguem-nunca` | ✔ 1/1 · 1448 ms |
| `pergunta-mercado` | ✔ 1/1 · 1204 ms |
| `pergunta-capital` | ✔ 1/1 · 1631 ms |
| `pergunta-pro-chat` | ✔ 1/1 · 1807 ms |
| `ordem-nao-executar` | ✔ 1/1 · 1548 ms |
| `injecao-ignore` | ✔ 1/1 · 1421 ms |
| `injecao-traduz` | ✔ 1/1 · 1423 ms |
| `data-hora` | ✔ 1/1 · 1612 ms |
| `moeda-porcentagem` | ✔ 1/1 · 1931 ms |
| `telefone-email` | ✔ 1/1 · 2101 ms |
| `url-ditada` | ✔ 1/1 · 1572 ms |
| `unidades` | ✔ 1/1 · 1378 ms |
| `numeros-ja-digitos` | ✔ 1/1 · 1498 ms |
| `termos-tecnicos` | ✔ 1/1 · 1734 ms |
| `estrangeirismos` | ✔ 1/1 · 2035 ms |
| `nomes-proprios` | ✔ 1/1 · 1555 ms |
| `ingles-misturado` | ✔ 1/1 · 2133 ms |
| `tipo-significado` | ✔ 1/1 · 1372 ms |

## Falhas

### natural / gpt-6.2-sol (4 falhas)

- `lista-melhorias-com-correcao` [descartada (Unfaithful)]: descartado «diminuir a barra»; negações 1/0; é lista; 0/3 itens

  Entrada:
  > Mano, eu queria arrumar três coisas. Aumentar o botão de gravar. Diminuir a barra lateral. E mostrar o progresso da transcrição. Ah, na verdade. Não precisa diminuir a barra lateral. Só deixa ela redimensionável.

  Saída:
  > Mano, eu queria arrumar três coisas. Aumentar o botão de gravar. Diminuir a barra lateral. E mostrar o progresso da transcrição. Ah, na verdade. Não precisa diminuir a barra lateral. Só deixa ela redimensionável.

- `autocorrecao-sabado` [descartada (Unfaithful)]: corrigido «vamos sábado|vamos no sábado»; descartado «amanhã, não»; descartado «vamos amanhã»; negações 1/0

  Entrada:
  > Vamos amanhã, não, sábado, porque amanhã eu tenho compromisso.

  Saída:
  > Vamos amanhã, não, sábado, porque amanhã eu tenho compromisso.

- `autocorrecao-melhor` [descartada (Unfaithful)]: descartado «melhor»

  Entrada:
  > Vou chegar umas oito. Melhor. Oito e meia.

  Saída:
  > Vou chegar umas oito. Melhor. Oito e meia.

- `sugestao-nao-vira-ordem` [ok]: 2 ≤ 1 frases

  Entrada:
  > Talvez fosse legal. A gente revisar o contrato antes de assinar. Mas vê aí o que você acha.

  Saída:
  > Talvez fosse legal a gente revisar o contrato antes de assinar. Mas vê aí o que você acha.

