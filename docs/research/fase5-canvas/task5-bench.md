# Medições dos pacotes de fábrica — Task 5

Data: 2026-12-04. `theme_bench` em release, neste worktree, com os pacotes resolvidos do catálogo (sem tabela paralela no benchmark).

Comando:

```bash
CARGO_BUILD_JOBS=1 systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 cargo run --release -p toolbox-radial --example theme_bench
```

Primeiro quadro: cache de glifos vazio numa thread nova, abertura em 10 ms. P50: 3000 quadros, um terço na abertura e dois terços com o menu aberto, foco alternando. Os números medem desenho na CPU, sem compositor nem cópia ao buffer. Houve compilação concorrente dos gates; são amostras desta execução, sem isolamento de carga e sem comparação causal com versões anteriores.

| Tema | Pacote | Primeiro 1× (ms) | P50 1× (ms) | Primeiro 2× (ms) | P50 2× (ms) |
|---|---|---:|---:|---:|---:|
| toolbox | D | 1.59 | 0.732 | 6.55 | 2.571 |
| jellykit | C | 1.20 | 0.860 | 3.25 | 1.978 |
| comando | D | 0.83 | 0.482 | 2.43 | 1.658 |
| fosforo | D | 0.62 | 0.314 | 2.96 | 1.029 |
| bauhaus | A | 1.04 | 0.323 | 2.38 | 0.828 |
| pixel | D | 0.53 | 0.393 | 2.10 | 0.831 |
| memphis | D | 0.53 | 0.502 | 1.93 | 1.107 |
| cyberpunk | A | 0.87 | 0.390 | 2.89 | 1.394 |
| blocos | B | 1.05 | 0.656 | 3.52 | 1.656 |
| bege | A | 1.48 | 0.671 | 4.71 | 1.659 |
| noturno | B | 0.91 | 0.243 | 3.11 | 0.861 |

As versões prontas declaram duração de 300 ms explicitamente, sem depender do `[animation]` legado; os atrasos e os períodos não sobrescritos seguem os padrões dos movimentos já implementados. A API antiga por fração conserva o desenho legado para manter a referência histórica de pixels. O caminho por tema usa o pacote escolhido; intensidade zero é comparada ao quadro legado aberto, sem atualizar o hash de referência.
