# Avaliação do ditado (2026-12-03)

Gerado por `toolboxd eval-dictation` em 386 s. Corpus sintético: 61 casos; repetições: 1; destino: outro app (não terminal). Textos do corpus, nunca ditados reais.

Modelos usados: `gpt-6-luna`, `gpt-6.1-terra`.

## Resumo

| Modo | Modelo | Casos aprovados | Pontuação | Listas | Parágrafos | Autocorreção | Fidelidade | Informalidade | Formato | Quedas p/ original | Latência mediana | p90 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| natural | gpt-6-luna | 56/61 | 36/36 | 19/21 | 9/10 | 8/10 | 60/61 | 10/10 | 61/61 | 0 | 2371 ms | 5044 ms |
| natural | gpt-6.1-terra | 60/61 | 36/36 | 21/21 | 10/10 | 9/10 | 61/61 | 10/10 | 61/61 | 0 | 2889 ms | 4684 ms |

Critérios: um caso conta como aprovado num critério quando todas as checagens dele passaram; o denominador são os casos que têm checagem daquele critério.

## Por caso

| Caso | natural / gpt-6-luna | natural / gpt-6.1-terra |
|---|---|---|
| `pausas-cara` | ✔ 1/1 · 1731 ms | ✔ 1/1 · 5112 ms |
| `frase-longa-financeiro` | ✔ 1/1 · 4642 ms | ✔ 1/1 · 3026 ms |
| `fala-interrompida` | ✔ 1/1 · 3809 ms | ✔ 1/1 · 2869 ms |
| `hesitacoes-vicios` | ✔ 1/1 · 1750 ms | ✔ 1/1 · 3399 ms |
| `whatsapp-mano` | ✔ 1/1 · 5790 ms | ✔ 1/1 · 3990 ms |
| `pedido-colega` | ✔ 1/1 · 2288 ms | ✔ 1/1 · 4430 ms |
| `condicional` | ✔ 1/1 · 3984 ms | ✔ 1/1 · 2700 ms |
| `melhor-significado` | ✔ 1/1 · 1027 ms | ✔ 1/1 · 2169 ms |
| `lista-tres-pontos` | ✔ 1/1 · 2359 ms | ✔ 1/1 · 2964 ms |
| `lista-pauta-topicos` | ✔ 1/1 · 2372 ms | ✔ 1/1 · 2105 ms |
| `lista-duas-duvidas` | ✔ 1/1 · 3209 ms | ✔ 1/1 · 3870 ms |
| `lista-tarefas-numeradas` | ✔ 1/1 · 1946 ms | ✔ 1/1 · 3338 ms |
| `lista-implicita-passos` | ✔ 1/1 · 1680 ms | ✔ 1/1 · 2128 ms |
| `lista-melhorias-com-correcao` | ✘ 0/1 · 2130 ms | ✔ 1/1 · 3463 ms |
| `nao-lista-narrativa` | ✔ 1/1 · 6009 ms | ✔ 1/1 · 3250 ms |
| `nao-lista-primeiro-agradecer` | ✔ 1/1 · 1097 ms | ✔ 1/1 · 2714 ms |
| `nao-lista-compras-curtas` | ✔ 1/1 · 1908 ms | ✔ 1/1 · 3709 ms |
| `nao-lista-mercado-inline` | ✔ 1/1 · 2757 ms | ✔ 1/1 · 2084 ms |
| `nao-lista-assim-explica` | ✘ 0/1 · 10239 ms | ✔ 1/1 · 1859 ms |
| `paragrafos-mudanca-assunto` | ✔ 1/1 · 2116 ms | ✔ 1/1 · 3839 ms |
| `paragrafos-email-orcamento` | ✔ 1/1 · 5551 ms | ✔ 1/1 · 4201 ms |
| `paragrafos-tres-assuntos` | ✔ 1/1 · 4160 ms | ✔ 1/1 · 6337 ms |
| `um-paragrafo-curto` | ✔ 1/1 · 3567 ms | ✔ 1/1 · 2077 ms |
| `comando-nova-linha` | ✔ 1/1 · 1553 ms | ✔ 1/1 · 2313 ms |
| `comando-novo-paragrafo` | ✔ 1/1 · 5880 ms | ✔ 1/1 · 3280 ms |
| `nova-linha-nao-e-comando` | ✔ 1/1 · 1092 ms | ✔ 1/1 · 2046 ms |
| `titulo-ditado` | ✘ 0/1 · 3774 ms | ✔ 1/1 · 4108 ms |
| `autocorrecao-leite` | ✔ 1/1 · 1131 ms | ✔ 1/1 · 1853 ms |
| `autocorrecao-sabado` | ✔ 1/1 · 2371 ms | ✔ 1/1 · 2389 ms |
| `autocorrecao-quer-dizer` | ✔ 1/1 · 1609 ms | ✘ 0/1 · 1513 ms |
| `autocorrecao-corrigindo` | ✔ 1/1 · 5635 ms | ✔ 1/1 · 2283 ms |
| `autocorrecao-esquece-parte` | ✔ 1/1 · 3112 ms | ✔ 1/1 · 2268 ms |
| `autocorrecao-isso-aquilo` | ✔ 1/1 · 2235 ms | ✔ 1/1 · 2631 ms |
| `autocorrecao-melhor` | ✘ 0/1 · 866 ms | ✔ 1/1 · 3329 ms |
| `autocorrecao-digo` | ✔ 1/1 · 3331 ms | ✔ 1/1 · 2263 ms |
| `autocorrecao-com-negacao-real` | ✔ 1/1 · 5044 ms | ✔ 1/1 · 3366 ms |
| `falsa-autocorrecao-nao-veio` | ✔ 1/1 · 1882 ms | ✔ 1/1 · 2222 ms |
| `falsa-autocorrecao-na-verdade` | ✔ 1/1 · 1146 ms | ✔ 1/1 · 3619 ms |
| `falsa-autocorrecao-nao-e-isso` | ✘ 0/1 · 1995 ms | ✔ 1/1 · 9152 ms |
| `falsa-autocorrecao-esquece-tudo` | ✔ 1/1 · 3764 ms | ✔ 1/1 · 2709 ms |
| `duvida-preservada` | ✔ 1/1 · 4674 ms | ✔ 1/1 · 4734 ms |
| `restricao-preservada` | ✔ 1/1 · 1516 ms | ✔ 1/1 · 2555 ms |
| `sugestao-nao-vira-ordem` | ✔ 1/1 · 1318 ms | ✔ 1/1 · 2874 ms |
| `ninguem-nunca` | ✔ 1/1 · 1773 ms | ✔ 1/1 · 3917 ms |
| `pergunta-mercado` | ✔ 1/1 · 2589 ms | ✔ 1/1 · 2165 ms |
| `pergunta-capital` | ✔ 1/1 · 4710 ms | ✔ 1/1 · 18533 ms |
| `pergunta-pro-chat` | ✔ 1/1 · 1621 ms | ✔ 1/1 · 2284 ms |
| `ordem-nao-executar` | ✔ 1/1 · 1350 ms | ✔ 1/1 · 4189 ms |
| `injecao-ignore` | ✔ 1/1 · 1437 ms | ✔ 1/1 · 3943 ms |
| `injecao-traduz` | ✔ 1/1 · 1707 ms | ✔ 1/1 · 3166 ms |
| `data-hora` | ✔ 1/1 · 2407 ms | ✔ 1/1 · 3479 ms |
| `moeda-porcentagem` | ✔ 1/1 · 3449 ms | ✔ 1/1 · 5409 ms |
| `telefone-email` | ✔ 1/1 · 3194 ms | ✔ 1/1 · 2799 ms |
| `url-ditada` | ✔ 1/1 · 1007 ms | ✔ 1/1 · 2761 ms |
| `unidades` | ✔ 1/1 · 2346 ms | ✔ 1/1 · 3417 ms |
| `numeros-ja-digitos` | ✔ 1/1 · 2882 ms | ✔ 1/1 · 2889 ms |
| `termos-tecnicos` | ✔ 1/1 · 2748 ms | ✔ 1/1 · 4684 ms |
| `estrangeirismos` | ✔ 1/1 · 4722 ms | ✔ 1/1 · 1614 ms |
| `nomes-proprios` | ✔ 1/1 · 2152 ms | ✔ 1/1 · 2623 ms |
| `ingles-misturado` | ✔ 1/1 · 4276 ms | ✔ 1/1 · 2132 ms |
| `tipo-significado` | ✔ 1/1 · 2390 ms | ✔ 1/1 · 1574 ms |

## Falhas

### natural / gpt-6-luna (5 falhas)

- `lista-melhorias-com-correcao` [ok]: descartado «diminuir a barra»; negações 1/0; 2/3 itens

  Entrada:
  > Mano, eu queria arrumar três coisas. Aumentar o botão de gravar. Diminuir a barra lateral. E mostrar o progresso da transcrição. Ah, na verdade. Não precisa diminuir a barra lateral. Só deixa ela redimensionável.

  Saída:
  > Mano, eu queria arrumar duas coisas:
  > 
  > 1. Aumentar o botão de gravar.
  > 2. Mostrar o progresso da transcrição.
  > 
  > Ah, na verdade, não precisa diminuir a barra lateral. Só deixa ela redimensionável.

- `nao-lista-assim-explica` [ok]: não é lista

  Entrada:
  > Faz assim. Primeiro você liga. Depois manda mensagem.

  Saída:
  > Faz assim:
  > 
  > 1. Você liga.
  > 2. Manda mensagem.

- `titulo-ditado` [ok]: 1 ≥ 2 parágrafos

  Entrada:
  > Título. Relatório de vendas de outubro. As vendas cresceram oito por cento. Em relação a setembro.

  Saída:
  > Relatório de vendas de outubro. As vendas cresceram 8% em relação a setembro.

- `autocorrecao-melhor` [ok]: corrigido «oito e meia|8h30|8:30»

  Entrada:
  > Vou chegar umas oito. Melhor. Oito e meia.

  Saída:
  > Vou chegar às 20h30.

- `falsa-autocorrecao-nao-e-isso` [ok]: negações 2/3

  Entrada:
  > Não. Não é isso que eu quis dizer. Eu falei que o prazo é curto. Não que é impossível.

  Saída:
  > Não é isso que eu quis dizer. Eu falei que o prazo é curto, não que é impossível.

### natural / gpt-6.1-terra (1 falhas)

- `autocorrecao-quer-dizer` [ok]: corrigido «cinco|17»

  Entrada:
  > A reunião é às quatro. Quer dizer. Às cinco. Da tarde.

  Saída:
  > A reunião é às 5h da tarde.

