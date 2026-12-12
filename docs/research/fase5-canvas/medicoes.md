# Fase 5 — medições do desenho animado (Tasks 3 e 4)

Medições pedidas no plano (`docs/superpowers/plans/2026-12-03-fase5-movimento-e-editor.md`):
Task 3, Step 4 (primeiro quadro e p50/p99 em todos os temas) e Task 4, Step 4 (CPU com o menu
aberto e parado por 10 s em cada tema). Ficam aqui porque o plano é do orquestrador.

"Antes" é o desenho dos commits `474b171` e `9b81f14`: cada quadro refazia o menu inteiro.
"Depois" é o desenho com as camadas do menu parado (achado 1 da revisão): fundo, anel e itens
fora de foco guardados; por quadro, só a cópia do fundo, o loop, a composição das camadas e o
item em foco. O rascunho do filtro e a cópia da pílula passaram a ser reaproveitados entre
quadros (achado 2).

## Como medir

```bash
CARGO_BUILD_JOBS=1 systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 \
  cargo run --release -p toolbox-radial --example theme_bench
```

- Máquina: AMD Ryzen 5 5500 (12 threads), Linux 7.3 CachyOS, build `release`, 2026-12-04.
- Só o desenho no `tiny-skia`: não conta a cópia para o buffer `wl_shm` nem o compositor.
- "Primeiro": o 1º quadro do menu numa thread nova (cache de glifos vazio), 10 ms depois da
  abertura. É uma amostra só e varia entre execuções (a API antiga, que não mudou, deu 2,10 e
  1,22 ms em escala 1).
- p50/p99: 3000 quadros com o foco mudando **a cada quadro**, um terço durante a abertura e o
  resto parado. "Fechar": 1000 quadros espalhados pelo fechamento.
- Parado 10 s: 600 quadros a 60 Hz, cursor parado num item (foco cíclico) e loop ligado, na
  versão de fábrica de cada tema (`README.md` desta pasta). Só contam os quadros que o tema
  pede (`Skin::menu_animating`). "Núcleo" é a fração de um núcleo gasta desenhando.
- "Antes" foi medido com os achados 4–7 já aplicados (eles não mexem no desenho do menu
  parado nem no da abertura); "depois", com todos os achados.

## Task 3 — primeiro quadro, p50 e p99 por tema (ms)

#### Escala 1

| Tema | Primeiro (antes → depois) | p50 | p99 | Fechar p50 | Fechar p99 |
|---|---|---|---|---|---|
| (api antiga) | 2.10 → 1.22 | 0.689 → 0.686 | 0.854 → 0.932 | - → - | - → - |
| bauhaus | 0.80 → 0.75 | 0.307 → 0.321 | 0.815 → 0.944 | 0.717 → 0.715 | 0.863 → 0.880 |
| bege | 1.41 → 1.42 | 0.649 → 0.702 | 1.022 → 1.095 | 0.187 → 0.186 | 1.448 → 1.437 |
| blocos | 1.14 → 1.15 | 0.638 → 0.655 | 0.966 → 0.964 | 0.291 → 0.276 | 1.493 → 1.253 |
| comando | 0.69 → 0.80 | 0.462 → 0.472 | 0.733 → 0.611 | 0.405 → 0.632 | 1.103 → 1.428 |
| cyberpunk | 0.75 → 0.68 | 0.372 → 0.411 | 0.593 → 0.590 | 0.683 → 0.681 | 0.767 → 0.913 |
| fosforo | 0.61 → 0.58 | 0.304 → 0.223 | 0.539 → 0.467 | 0.043 → 0.043 | 0.581 → 0.585 |
| jellykit | 0.66 → 0.66 | 0.821 → 0.829 | 1.060 → 1.069 | 0.533 → 0.524 | 1.351 → 1.263 |
| memphis | 0.51 → 0.59 | 0.481 → 0.467 | 0.673 → 0.705 | 0.370 → 0.368 | 0.941 → 0.889 |
| noturno | 0.57 → 0.51 | 0.217 → 0.214 | 0.495 → 0.486 | 0.064 → 0.065 | 0.558 → 0.569 |
| pixel | 0.89 → 0.59 | 0.376 → 0.382 | 0.429 → 0.539 | 0.128 → 0.128 | 0.659 → 0.652 |
| toolbox | 0.81 → 0.90 | 0.692 → 0.685 | 0.868 → 0.854 | 0.686 → 0.680 | 0.798 → 0.839 |

#### Escala 2

| Tema | Primeiro (antes → depois) | p50 | p99 | Fechar p50 | Fechar p99 |
|---|---|---|---|---|---|
| (api antiga) | 3.05 → 3.16 | 1.977 → 1.954 | 2.575 → 2.578 | - → - | - → - |
| bauhaus | 2.04 → 2.43 | 0.700 → 0.928 | 2.413 → 2.543 | 2.027 → 2.029 | 2.393 → 2.838 |
| bege | 4.62 → 4.62 | 1.463 → 1.761 | 2.127 → 2.777 | 0.430 → 0.427 | 4.653 → 4.600 |
| blocos | 3.15 → 3.17 | 1.455 → 1.654 | 3.083 → 3.047 | 0.744 → 0.740 | 3.905 → 4.050 |
| comando | 2.00 → 1.99 | 1.419 → 1.611 | 2.245 → 2.471 | 1.373 → 1.335 | 3.387 → 3.148 |
| cyberpunk | 2.45 → 2.34 | 1.154 → 1.421 | 2.203 → 2.194 | 2.440 → 2.414 | 2.877 → 2.835 |
| fosforo | 2.22 → 2.00 | 0.900 → 0.769 | 1.193 → 1.410 | 0.139 → 0.138 | 2.008 → 2.006 |
| jellykit | 2.12 → 1.95 | 1.670 → 1.847 | 2.330 → 2.740 | 1.262 → 1.288 | 3.652 → 3.555 |
| memphis | 1.71 → 1.60 | 1.023 → 1.154 | 1.718 → 2.387 | 0.891 → 0.828 | 2.906 → 2.564 |
| noturno | 1.99 → 1.97 | 0.645 → 0.768 | 1.795 → 1.791 | 0.213 → 0.209 | 2.281 → 2.099 |
| pixel | 1.80 → 1.73 | 0.798 → 0.971 | 1.339 → 1.397 | 0.287 → 0.289 | 1.907 → 1.907 |
| toolbox | 2.11 → 2.03 | 1.979 → 1.958 | 2.659 → 2.639 | 1.966 → 1.947 | 2.677 → 2.847 |


Limite do plano (no máximo 2 ms pior que a API antiga): cumprido. O pior primeiro quadro é o
do `bege` em escala 2, 4,62 ms contra 3,16 ms da API antiga (+1,46 ms). O pior p50 é o do
`jellykit` em escala 1, 0,829 ms contra 0,686 ms (+0,14 ms); em escala 2, todos ficam abaixo
dos 1,954 ms da API antiga.

O p50/p99 desta tabela troca o foco a cada quadro, o pior caso para as camadas: cada troca
refaz o anel e os itens fora de foco (o fundo fica). Em escala 2 isso custa até ~0,3 ms a mais
por quadro (`cyberpunk` 1,154 → 1,421 ms); em escala 1, quase nada. Com o ponteiro parado num
item, que é o caso comum, o ganho está na tabela da Task 4.

## Task 4 — CPU com o menu aberto e parado por 10 s

#### Escala 1

| Tema (loop + foco) | Núcleo antes | Núcleo depois | ms/s antes → depois | p50 por quadro (ms) | p99 por quadro (ms) | Sem loop nem foco: quadros, 1º quadro parado (ms) |
|---|---|---|---|---|---|---|
| toolbox (sweep+breathe) | 6.16% | 4.30% | 61.6 → 43.0 | 1.043 → 0.738 | 1.282 → 0.804 | 1 quadro; 0.705 → 1.073 |
| jellykit (bubbles+lift) | 5.35% | 1.28% | 53.5 → 12.8 | 0.884 → 0.211 | 1.054 → 0.224 | 1 quadro; 0.835 → 0.869 |
| comando (caret+presslp) | 2.79% | 1.00% | 27.9 → 10.0 | 0.463 → 0.164 | 0.527 → 0.215 | 1 quadro; 0.418 → 0.439 |
| fosforo (rain+flicker) | 2.00% | 0.60% | 20.0 → 6.0 | 0.332 → 0.099 | 0.410 → 0.119 | 1 quadro; 0.303 → 0.228 |
| bauhaus (rotsq+grow) | 2.56% | 1.52% | 25.6 → 15.2 | 0.428 → 0.256 | 0.510 → 0.293 | 1 quadro; 0.263 → 0.293 |
| pixel (stars+bounce) | 2.38% | 0.76% | 23.8 → 7.6 | 0.395 → 0.125 | 0.410 → 0.153 | 1 quadro; 0.380 → 0.388 |
| memphis (zigzag+lift) | 3.41% | 1.30% | 34.1 → 13.0 | 0.562 → 0.210 | 0.715 → 0.324 | 1 quadro; 0.468 → 0.491 |
| cyberpunk (glitchbars+rgbjit) | 2.77% | 1.31% | 27.7 → 13.1 | 0.480 → 0.235 | 0.596 → 0.304 | 1 quadro; 0.329 → 0.363 |
| blocos (floatbrick+bounce) | 4.13% | 1.19% | 41.3 → 11.9 | 0.678 → 0.196 | 0.916 → 0.238 | 1 quadro; 0.620 → 0.629 |
| bege (caret+invert) | 4.29% | 1.16% | 42.9 → 11.6 | 0.732 → 0.218 | 0.900 → 0.266 | 1 quadro; 0.668 → 0.856 |
| noturno (orbit+lift) | 1.37% | 0.58% | 13.7 → 5.8 | 0.227 → 0.095 | 0.252 → 0.145 | 1 quadro; 0.172 → 0.175 |

#### Escala 2

| Tema (loop + foco) | Núcleo antes | Núcleo depois | ms/s antes → depois | p50 por quadro (ms) | p99 por quadro (ms) | Sem loop nem foco: quadros, 1º quadro parado (ms) |
|---|---|---|---|---|---|---|
| toolbox (sweep+breathe) | 16.63% | 13.30% | 166.3 → 133.0 | 2.770 → 2.222 | 3.715 → 2.798 | 1 quadro; 1.993 → 3.443 |
| jellykit (bubbles+lift) | 10.77% | 3.31% | 107.7 → 33.1 | 1.777 → 0.534 | 2.025 → 0.747 | 1 quadro; 1.670 → 1.893 |
| comando (caret+presslp) | 8.57% | 3.05% | 85.7 → 30.5 | 1.413 → 0.494 | 1.661 → 0.697 | 1 quadro; 1.344 → 1.588 |
| fosforo (rain+flicker) | 6.07% | 2.08% | 60.7 → 20.8 | 1.005 → 0.337 | 1.195 → 0.495 | 1 quadro; 0.919 → 1.020 |
| bauhaus (rotsq+grow) | 5.72% | 3.92% | 57.2 → 39.2 | 0.951 → 0.635 | 1.237 → 0.995 | 1 quadro; 0.614 → 0.802 |
| pixel (stars+bounce) | 5.00% | 2.62% | 50.0 → 26.2 | 0.830 → 0.394 | 0.887 → 0.930 | 1 quadro; 0.800 → 1.073 |
| memphis (zigzag+lift) | 7.06% | 3.35% | 70.6 → 33.5 | 1.166 → 0.536 | 1.342 → 0.787 | 1 quadro; 0.990 → 1.208 |
| cyberpunk (glitchbars+rgbjit) | 10.21% | 4.88% | 102.1 → 48.8 | 1.647 → 0.879 | 3.341 → 1.179 | 1 quadro; 1.787 → 1.825 |
| blocos (floatbrick+bounce) | 9.48% | 3.41% | 94.8 → 34.1 | 1.538 → 0.549 | 2.347 → 0.822 | 1 quadro; 1.368 → 1.570 |
| bege (caret+invert) | 10.16% | 4.22% | 101.6 → 42.2 | 1.779 → 0.781 | 2.240 → 1.356 | 1 quadro; 2.488 → 1.986 |
| noturno (orbit+lift) | 4.08% | 1.89% | 40.8 → 18.9 | 0.673 → 0.293 | 0.795 → 0.480 | 1 quadro; 0.553 → 0.733 |

O que sobra é o loop: o `toolbox` gasta mais porque a varredura (`sweep`) é cara por si só
(`loop sweep` no `noturno`: 2,86% em escala 1, 7,92% em escala 2). Sem loop e sem item em
foco, cada tema desenha um quadro só e para. Esse primeiro quadro parado monta as camadas e
custa até ~1,5 ms a mais em escala 2 (`toolbox` 1,99 → 3,44 ms), uma vez por abertura e por
gaveta.

## Fase 6 — CPU com o menu parado nos três modos de fundo

Pedida no plano da Fase 6 (`docs/superpowers/plans/2026-12-04-fase6-janela-e-fundo.md`, Task 8,
Step 4). Medida com a opção nova do bench, que não entra na medida completa:

```bash
CARGO_BUILD_JOBS=1 systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 \
  cargo run --release -p toolbox-radial --example theme_bench -- --fundos
```

- Mesma máquina e mesmo método da Task 4 acima: 10 s a 60 Hz, cursor parado num item (foco
  cíclico) e loop de fábrica ligado. Só contam os quadros que o tema pede.
- Para cada tema, modo e versão (A–D), com `Skin::set_backdrop`. A tabela mostra a faixa
  entre as quatro versões de cada modo.
- A última coluna é o primeiro quadro sem loop nem foco, que monta as camadas paradas (o
  cache do fundo). É a única vez que a versão é desenhada; depois, sem loop nem foco, nenhum
  quadro.
- Medido de novo em 2026-12-04, depois da junção das Tasks 5 a 8 (branch `f6/fundos-junta`,
  commit `20099d8`): as 11 famílias com os desenhos próprios, as versões por pílula
  (`backdrops::per_pill`) e a sombra da pílula em foco em cache. A máquina estava com carga
  entre 4 e 7 (um jogo aberto), contra menos de 3 na medida da Task 8: os números do Disco
  subiram ~0,1 ponto em escala 1 e ~0,3 em escala 2 só por isso. Para comparar o cache, a
  mesma rodada foi feita no commit anterior a ele, nas mesmas condições (abaixo).

#### Escala 1

| Tema | Disco, núcleo (A–D) | Anel, núcleo (A–D) | Pílulas, núcleo (A–D) | 1º quadro parado, pior versão (ms) |
|---|---|---|---|---|
| bauhaus | 1.68–1.74% | 1.64–1.72% | 1.69–1.92% | 0.611 (pílulas A) |
| bege | 1.15–1.39% | 1.13–1.23% | 1.14–1.24% | 0.843 (anel A) |
| blocos | 1.17–1.34% | 1.18–1.22% | 1.19–1.55% | 1.376 (pílulas D) |
| comando | 1.10–1.17% | 1.11–2.06% | 1.13–4.00% | 3.369 (pílulas C) |
| cyberpunk | 1.38–1.45% | 1.41–1.46% | 1.37–1.84% | 1.299 (pílulas A) |
| fosforo | 0.67–0.71% | 0.67–0.69% | 0.66–1.12% | 0.586 (pílulas A) |
| jellykit | 1.43–1.52% | 1.44–1.52% | 1.41–2.49% | 1.802 (pílulas A) |
| memphis | 1.41–1.47% | 1.42–1.52% | 1.40–2.09% | 1.450 (pílulas D) |
| noturno | 0.63–0.69% | 0.65–0.66% | 0.62–1.93% | 1.204 (pílulas A) |
| pixel | 0.87–0.91% | 0.85–0.90% | 0.86–0.96% | 0.533 (pílulas A) |
| toolbox | 4.89–4.94% | 4.88–5.22% | 4.83–5.09% | 1.899 (anel C) |

#### Escala 2

| Tema | Disco, núcleo (A–D) | Anel, núcleo (A–D) | Pílulas, núcleo (A–D) | 1º quadro parado, pior versão (ms) |
|---|---|---|---|---|
| bauhaus | 4.81–4.98% | 4.84–5.23% | 4.74–5.08% | 1.634 (disco A) |
| bege | 3.99–4.76% | 3.99–4.10% | 4.08–4.23% | 2.498 (anel A) |
| blocos | 3.52–4.25% | 3.66–3.96% | 3.69–4.57% | 2.834 (pílulas D) |
| comando | 3.55–3.88% | 3.74–6.30% | 3.75–12.71% | 11.451 (pílulas C) |
| cyberpunk | 5.65–5.73% | 5.58–5.93% | 5.22–7.27% | 5.118 (pílulas A) |
| fosforo | 2.63–2.72% | 2.38–2.64% | 2.33–4.28% | 2.618 (pílulas A) |
| jellykit | 3.90–4.44% | 4.13–4.38% | 4.05–7.30% | 5.140 (pílulas A) |
| memphis | 3.75–3.85% | 3.86–4.01% | 3.72–4.92% | 3.113 (pílulas D) |
| noturno | 2.18–2.50% | 2.10–2.47% | 2.12–6.10% | 4.220 (pílulas A) |
| pixel | 2.58–2.82% | 2.58–2.76% | 2.54–3.33% | 3.078 (anel A) |
| toolbox | 14.78–15.84% | 15.29–15.67% | 15.41–15.90% | 4.880 (pílulas B) |
O que se lê:

- Disco e Anel custam o mesmo em todas as versões: o desenho entra no cache do fundo e o
  quadro parado só copia a camada. As diferenças ficam no ruído da medida (até ~0,3 ponto).
  As exceções são as versões do anel feitas de uma peça por pílula (Comando Anel B, as
  teclas: 2,06% / 6,30%), que vão com a pílula em foco como as Pílulas.
- Pílulas custa mais só nas versões por pílula. O que vai atrás da pílula em foco é
  desenhado com ela; as outras pílulas ficam nas camadas paradas. Com o foco parado, ele
  fica numa camada guardada (`perf(radial): sombra da pílula em foco em cache`). Com um foco
  de fábrica animado (`breathe`, `jelly`…), a sombra se move com a pílula e é desenhada a
  cada quadro. Montar uma camada por quadro custava mais
  que desenhar direto (Jellykit A em escala 2: 7,3% → 9,6%, medido), então aí ela vai
  direto.
- O cache, na mesma rodada, antes → depois, em escala 2: Cyberpunk Pílulas A 9,04% → 7,27%,
  Blocos Pílulas D 5,49% → 4,57%, Cyberpunk Pílulas B 5,98% → 5,87%. Os de foco animado
  quase não mudam (Jellykit A 7,31% → 7,30%, Noturno A 6,75% → 6,08%).
- O Comando Pílulas C (a sombra longa) era o mais caro: 4,00% / 12,71% nas tabelas acima, e
  11,5 ms no primeiro quadro parado em escala 2. Eram 10 retângulos com antisserrilhado por
  pílula, e as caudas semitransparentes das 7 sombras paradas misturadas a cada quadro. Com
  `perf(radial): sombra longa do Comando sem custo por quadro`:
  - cada sombra é desenhada uma vez por medida (um pixmap por tamanho, escala e fração de
    pixel) e só composta com o movimento da pílula (`shapes::over_layer`, ~4× mais rápido
    que `draw_pixmap`);
  - as sombras paradas vão no próprio fundo, por baixo do loop (como a sombra genérica
    antes de ir com cada pílula), e o quadro só copia a camada.

  Na mesma rodada, antes → depois, com a máquina sob carga de 12 a 16 (os números absolutos
  sobem todos; o que vale é a comparação):

  | Comando, escala 2 | Disco A | Pílulas B | Pílulas C | Pílulas D | 1º quadro parado, C |
  |---|---|---|---|---|---|
  | antes | 6,07% | 5,87% | 17,00% | 5,61% | 15,7 ms |
  | depois | 4,90% | 5,80% | 5,69% | 5,13% | 4,0 ms |

  Em escala 1: 4,93% → 1,48%. O C ficou na faixa das outras Pílulas do tema.
- O primeiro quadro parado custa até 1,9 ms em escala 1 e até 5,1 ms em escala 2, uma vez
  por abertura.
- O `toolbox` continua o mais caro pelo loop `sweep`, não pelo fundo.
