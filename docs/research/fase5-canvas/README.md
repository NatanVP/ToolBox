# Referência da Fase 5 (canvas aprovado)

Canvas: (protótipo interno). Os arquivos desta pasta geraram o canvas e são a especificação visual da Fase 5. Não são código de produto.

| Arquivo | O que define |
|---|---|
| `anim.py` | As 44 animações (11 temas × versões A–D). Cada versão tem seis momentos: abrir, foco, seleção, fechar, loop e pílula. `OPEN`, `CLOSE`, `FOCUS`, `SELECT`, `PILLIN` e `L()` (loops) descrevem cada movimento em quadros-chave. `V` diz que movimento cada versão usa em cada momento. |
| `themes.py` | O visual de cada tema no quadro pequeno: cores, formas, anel, centro e pílula. |
| `icons.py` | Os ícones aprovados, um desenho por ação, em traço ou em pixel. Também traz a animação de foco de cada ação (`ICON_CSS`, `icon_anim_css`). |
| `boards2.py` | O tratamento de ícone de cada tema (`big_icon`, `icon_filter`, `tile_bg`) e a fusão entre temas ao entrar numa gaveta (`fusion_board`: tempos e propriedades). |
| `configuracoes.dc.html` | O protótipo clicável da janela de configurações: layout, textos e comportamento. |

## Escolhas do usuário (2026-12-04)

A versão de fábrica de cada tema:

| Tema | Versão |
|---|---|
| ToolBox | D · Foco suave |
| Jellykit | C · Bolhas |
| Paleta de comandos | D · Teclas |
| Terminal de fósforo | D · Chuva |
| Bauhaus | A · Giro |
| Arcade 8-bit | D · Sprites caindo |
| Memphis | D · Ziguezague |
| HUD cyberpunk | A · Falha |
| Blocos de montar | B · Empilhar |
| Retrocomputação bege | A · Digitação |
| Minimal noturno | B · Subida suave |

Regras:
- As quatro versões de cada tema vão para o app.
- Nas configurações, um seletor de pacote (A–D) escolhe tudo de uma vez. Cada momento pode ser trocado, mas só entre as quatro versões do mesmo tema. Um tema próprio usa as versões do tema de origem.
- O ícone "Texto com IA" em pixel (Fósforo, Arcade e Bege) ficou ruim e precisa ser redesenhado. Os outros ícones foram aprovados como estão.
- A fusão por gaveta e a janela de configurações foram aprovadas.

## Compatibilidade com temas da Fase 4

Um tema do usuário que declara `[animation]` sem declarar `[motion]` preserva sua
animação como versão única (`from_legacy`), mesmo herdando de um tema com quatro
versões, sem aviso. Se declarar `[motion]` (pacote ou letras), esse bloco prevalece:
`[animation]` é ignorado por inteiro com aviso. A versão A de cada tema pronto
preserva a duração e o atraso do `[animation]` legado; digitação usa 40 ms por item
com atraso de 110 ms.
