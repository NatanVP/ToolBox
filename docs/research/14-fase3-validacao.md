# Fase 3 — Roteiro de validação

Data: 2026-12-03. Commits: `4fa62fe` (Task 1), `76a54a7` (Task 2), `1422699` (Task 4),
`0d58129` (Task 3) e o commit da Task 6 (menus). Detalhes da captura em
[`14b-captura-validacao.md`](14b-captura-validacao.md).

## Gates automáticos

`cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` e
`cargo test --workspace` (3 rodadas, sob `systemd-run --user --scope -p MemoryMax=3G`):
522 aprovados, 0 falhas, 14 ignorados (testes ao vivo).

## Incidente de memória (resolvido)

Um teste de estresse de revisor (`JsonFormat` com 1 000 000 de `[`) foi a 9 GB e o OOM killer
derrubou o ambiente de desenvolvimento. Causa: o `serde_json` com `IgnoredAny` não limita a profundidade, e a
indentação crescia com o quadrado dela. Correções: `MAX_JSON_DEPTH = 128`, teto de saída de
16 MiB (`OutputTooLarge`), orçamento de bytes nos aliases do YAML e `MAX_INPUT` de 1 MiB.
Regra nova para agentes: teste de estresse só com `systemd-run --user --scope -p MemoryMax=2G`.

## Roteiro manual (usuário)

Depois de `scripts/install-user.sh` e `toolboxd doctor` sem falhas:

| # | Passo | Esperado |
|---|---|---|
| 1 | Selecione uma frase com erro num editor → Texto com IA → Corrigir | A frase corrigida substitui a seleção; o clipboard anterior volta |
| 2 | Selecione texto em português → Texto com IA → Traduzir | Inglês no lugar |
| 3 | Sem seleção, num Konsole → Texto com IA → Corrigir | Aviso "nada selecionado"; nenhum Ctrl+C enviado |
| 4 | Selecione `{"a":1,"b":[1,2]}` → Ferramentas de texto → JSON e YAML → Formatar JSON | JSON indentado no lugar |
| 5 | Ferramentas de texto → Gerar → UUID (cursor num editor) | UUID colado no cursor |
| 6 | Selecione `1796306709` → Datas → Unix → data | Data no fuso local |
| 7 | Selecione uma URL → Gerar → QR code; cole num editor de imagem | QR do texto |
| 8 | Imagens → Capturar região | Diálogo do KDE; PNG novo em `~/Imagens` |
| 9 | Imagens → Conta-gotas; clique num pixel | `#RRGGBB` no clipboard |
| 10 | Imagens → Copiar texto da tela; recorte um trecho com texto | Texto no clipboard (exige `tesseract-data-por`/`eng`) |
| 11 | Copie 2 PNG no Dolphin → Imagens → Editar imagem copiada → Para JPEG | Dois `.jpg` novos ao lado; originais intactos |
| 12 | Copie 2 PDFs no Dolphin → PDF copiado → Juntar | Um PDF novo ao lado |
| 13 | `toolboxd ctl reload` com o config novo | Sem erro de validação |

## Pendências conhecidas

- PRIMARY velha de outro app pode ir para a IA quando nada está selecionado (documentado).
- Terminais embutidos (VS Code, painel do Kate/Dolphin) não são detectados pelo `app_id`: sem
  seleção, o Ctrl+C de reserva copia a linha inteira.
- O arquivo temporário que o próprio portal grava na captura não é apagado pelo ToolBox.
- Mudar o fuso do sistema exige reiniciar o daemon para as datas.
- Depois de reinstalar o binário com o daemon rodando, o auxiliar só volta após reiniciar o
  daemon (o `install-user.sh` já reinicia).
