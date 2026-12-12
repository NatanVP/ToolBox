# Smart Dictation: resultados e limites (2026-12-03)

## Causas dos problemas relatados

| Problema | Causa | Correção |
|---|---|---|
| Excesso de pontos e frases picadas | O Handy (Parakeet, `long_form_chunking`) corta o áudio nas pausas e cada pedaço sai com maiúscula e ponto | O prompt avisa que pontos e maiúsculas do ASR marcam pausas e não são confiáveis, e o modelo reconstrói a pontuação. O Handy não foi alterado |
| Nada vira lista nem parágrafo | O modo `corrigido` exigia "um parágrafo de tamanho parecido" | Novo modo `natural` com regras de lista, parágrafo e dois-pontos e 8 exemplos pt-BR |
| Correção rasa | Instrução curta e genérica | 7 regras objetivas e exemplos |

## Arquitetura

Transcrição do Handy → `smart::apply_spoken_commands` ("nova linha"/"novo parágrafo", só quando o pedaço inteiro entre pausas é o comando) → **uma** chamada de IA (ChatGPT via SIWC; outros provedores continuam valendo) → `smart::tidy`, com três funções:
- recusa respostas de assistente e recusas do modelo;
- tira negrito e títulos não ditados (nunca dentro de código);
- troca por vírgula o travessão acrescentado (um intervalo entre dígitos fica) e normaliza as listas, inclusive as aninhadas.

Depois vem `smart::check_fidelity`:
- negações: uma negação ligada ao verbo nunca pode sumir;
- números, comparados um a um, inclusive por extenso;
- URLs, e-mails, siglas e nomes;
- uma pergunta não pode virar resposta.

Qualquer recusa cola a transcrição original, com os comandos falados aplicados. Um ditado que só contém comando não chama a IA.

Autocorreções:
- **Marcadores fortes** ("não, pera", "quer dizer", "na verdade", "corrigindo", "esquece essa parte"): descartam o trecho corrigido.
- **Marcadores fracos** ("não" ou "melhor" sozinhos entre pausas): trocam **um** item da mesma categoria. "Vamos amanhã, não, sábado" vira "Vamos sábado".
- **Negação ligada ao verbo** ("não funciona", "não vou"): nunca é liberada.

Modos: `raw`, `clean`, **`natural` (padrão)**, `profissional`, `conciso`, `programacao`, `topicos`, `prompt` e `custom` (um `[[dictation.modes]]` com `instruction`). Os nomes antigos continuam valendo: `corrigido` → natural, `plain`/`normal` → raw.

## Avaliação (`toolboxd eval-dictation`)

O corpus tem 61 casos sintéticos pt-BR (`crates/toolbox-core/tests/data/smart-dictation-ptbr.toml`). A entrada imita o Handy, com ponto em cada pausa. Os casos cobrem:
- mensagens pessoais e profissionais;
- listas explícitas, implícitas e casos que não devem virar lista;
- parágrafos;
- autocorreções reais e falsas;
- perguntas, números, datas, termos técnicos e injeção.

Todas as rodadas foram feitas na conta ChatGPT do usuário, com chamadas reais. Relatórios em `docs/research/eval/`.

| Variante | Aprovados | Listas | Parágrafos | Mediana | p90 |
|---|---|---|---|---|---|
| Linha de base (`corrigido` antigo, gpt-6.2-sol) | 43–45/61 | 15/21 | 4/10 | 1589–1707 ms | 2092–2339 ms |
| `clean`, gpt-6.2-sol | 49/61 | 15/21 | 6/10 | 1643 ms | 2203 ms |
| `natural` v1, gpt-6.2-sol | 61/61 | 21/21 | 10/10 | 1569 ms | 2226 ms |
| `natural`, gpt-6.1-terra | 60/61 | | | 2889 ms | 4684 ms |
| `natural`, gpt-6-luna | 56/61 | | | 2371 ms | 5044 ms |
| **`natural` final, com as validações da revisão, gpt-6.2-sol** | **60/61, 0 quedas** | 21/21 | 10/10 | ~1,6 s | ~2,2 s |

O `clean` não reorganiza listas nem parágrafos, como pedido.

A única falha do natural final é `sugestao-nao-vira-ordem`. O modelo manteve 2 frases onde o caso pede 1; não é perda de conteúdo.

**Modelo padrão:** gpt-6.2-sol, o primeiro listado na conta, escolhido automaticamente. Foi o mais rápido e o mais preciso. O luna, que parecia mais leve, foi mais lento e inventou um horário. Não há modelos nano/mini nesta conta.

## Referências

As pesquisas estão em `13a-smart-dictation-refs.md` e `13b-smart-dictation-refs.md`. Nenhum texto de terceiros foi copiado: a implementação e os prompts são próprios. As ideias aproveitadas vêm de:
- Tidia (MIT): layout na mesma chamada e guarda de fidelidade;
- Diction (MIT): listas e comandos de quebra;
- OpenWhisper e OpenWhispr (MIT): presets e validação de saída;
- freeflow (MIT): preservação de registro;
- humanizer (MIT): regras anti-"cara de IA".

GPL e AGPL (VoiceInk, Voquill, Sayso, punct_restore) e o Wispr Flow serviram só de inspiração de comportamento.

Descartados:
- respunct (modelo local de 433 MB que apaga a pontuação antes de reconstruir);
- LanguageTool (LGPL, só como serviço separado; pesado);
- modelos locais do OpenWhispr (o usuário não quer modelo local; pt-BR não comprovado).

## Limites

- O corpus é sintético: a fala real do usuário pode ter padrões que ele não cobre. Ajuste com casos reais (sem guardar ditados no repositório).
- Os exemplos obrigatórios estão no próprio prompt. A evidência de generalização vem dos outros 57 casos.
- `raw` não aplica "nova linha".
- O `long_form_chunking` do Handy continua ligado. Desligá-lo pode reduzir os pontos na origem, mas é configuração do Handy e depende do usuário.
- Cada ditado nos modos de IA custa uma chamada na cota ChatGPT. As avaliações deste dia usaram cerca de 620 chamadas.
