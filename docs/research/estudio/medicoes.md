# Estúdio, Leva 1: medições (2026-12-05)

Máquina do usuário (CachyOS, KDE Plasma 6 Wayland), build `--release`.

## Tamanho dos binários

| Binário | Antes (Fase 6, instalado) | Depois (Leva 1) |
|---|---|---|
| toolboxd | 17,3 MB | 20,5 MB |
| toolbox-settings | 19,8 MB | 24,5 MB |
| toolbox-studio | — | 20,0 MB |

O `toolboxd` cresceu 3,3 MB porque a validação do config confere se o `tool` de uma pílula existe, e isso liga o registro de ferramentas, com regex, markdown, XML e SQL. O código só é mapeado quando usado, então a memória do daemon parado não muda de forma visível. Se isso incomodar, dá para validar só o formato do id no daemon e deixar a checagem de existência para a página do menu.

## Memória e CPU da janela

| Situação | RSS | CPU parada |
|---|---|---|
| Texto pequeno ("oi"), Limpar texto aplicado | ~100 MB | 0 |
| 1 MB de texto, antes da correção | 543 MB | 0 |
| 1 MB de texto, depois da correção (prévia de 64 KB acima de 256 KB) | 120 MB | 0 |

A CPU parada foi medida pelo `/proc/<pid>/stat` em 5 s com a janela aberta: 0 ticks. Não há repintura sem evento.

## O que não foi medido

O tempo entre soltar o botão do mouse e a janela pintada (meta do spec: 300 ms) não foi medido. Depende do gesto real e do compositor, e fica para o usuário sentir.
