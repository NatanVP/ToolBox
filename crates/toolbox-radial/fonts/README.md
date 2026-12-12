# Fontes dos temas prontos

Subconjuntos Latin-1 (U+0020–007E, U+00A0–00FF e U+2026) de fontes da SIL Open Font License
1.1, uma instância estática por família, no peso que o tema usa. A licença de cada uma fica ao
lado, em `OFL.txt`. Origem: [google/fonts](https://github.com/google/fonts), commit
`ea38d571f5afd617cab890d5e86377c75ced3e99`, pasta `ofl/<família>`.

Para gerar de novo: `crates/toolbox-radial/fonts/subset.sh <diretório de download vazio>`.

O `toolbox-radial` embute os arquivos com `include_bytes!`, mas só interpreta (e guarda na
memória) a fonte que um tema ativo pede; o Fira Sans dos rótulos padrão continua em `src/lib.rs`
(a licença dele fica em `fira-sans/OFL.txt`). O `scripts/package-release.sh` leva todos os
`OFL.txt` para `licenses/fonts/<família>/` no pacote do release.

| Família no tema | Origem | Peso | Temas |
|---|---|---|---|
| `DM Sans` | DM Sans (variável, opsz 14) | 500 | jellykit |
| `DM Mono` | DM Mono Medium | 500 | jellykit (rótulos) |
| `Inter` | Inter (variável, opsz 14) | 500 | comando, noturno |
| `JetBrains Mono` | JetBrains Mono (variável) | 500 | comando (rótulos e selos) |
| `ToolBox Terminal` | IBM Plex Mono Regular | 400 | fosforo |
| `ToolBox Console` | IBM Plex Sans (variável, wdth 100) | 600 | bege |
| `Jost` | Jost (variável) | 700 | bauhaus |
| `ToolBox Arcade` | Press Start 2P Regular | 400 | pixel |
| `Rubik` | Rubik (variável) | 800 | memphis |
| `Rajdhani` | Rajdhani Bold | 700 | cyberpunk |
| `Nunito` | Nunito (variável) | 800 | blocos |
| `ToolBox Blocks` | Titan One Regular | 400 | blocos (centro) |
| `VT323` | VT323 Regular | 400 | bege (centro e pílula) |
| `Sora` | Sora (variável, mantida) | 100–800 | janela de configurações e pílulas ("Anotado") |

IBM Plex ("Plex"), Titan One ("Titan") e Press Start 2P ("Press Start 2P") declaram Reserved
Font Name. Como o subconjunto é uma versão modificada, essas fontes saem com nome interno e de
arquivo `ToolBox …`, como a OFL exige; o crédito aos autores segue no `OFL.txt` e nesta tabela.
