# Relatórios do `toolboxd eval-dictation`

Gerados pelo avaliador (`apps/toolboxd/src/eval.rs`) com o corpus sintético
`crates/toolbox-core/tests/data/smart-dictation-ptbr.toml` (61 casos). Nenhum texto aqui é ditado
real do usuário.

| Arquivo | O que rodou |
|---|---|
| `2026-12-03-linha-de-base.md` | Linha de base: modo `corrigido` com o pipeline e o prompt anteriores ao Smart Dictation (corpus antes do ajuste de 5 limites de frases) |
| `2026-12-03-natural-clean-v1.md` | Primeira versão do Smart Dictation, `natural` e `clean` (mesmo corpus da linha de base) |
| `2026-12-03-natural-clean.md` | Versão final: `natural` e `clean`, corpus final |
| `2026-12-03-natural-modelos.md` | `natural` em `gpt-6-luna` e `gpt-6.1-terra` (o atual, `gpt-6.2-sol`, está no anterior) |
| `2026-12-03-corrigido-antigo.md` | `corrigido` antigo (binário da linha de base) rodado de novo com o corpus final |

Ajuste do corpus entre a v1 e a final: cinco limites de `max_sentences` (`pedido-colega`,
`um-paragrafo-curto`, `duvida-preservada`, `restricao-preservada`,
`falsa-autocorrecao-nao-veio`) recusavam textos bons ("Não sei se consigo entregar até sexta.
Acho que não, mas vou tentar."). O `corrigido` antigo foi medido de novo com o corpus final para
a comparação ficar justa.
