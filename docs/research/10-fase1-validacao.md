# 10 — Fase 1: validação ao vivo e medições

Data do roteiro: 2026-12-02. Máquina: a mesma de `00-decisoes.md` (CachyOS, Plasma 6.8.3 Wayland, Ryzen 5 5500, RX 6600, dois monitores 1080p a ~144 Hz).
Plano: Task 9 de `docs/superpowers/plans/2026-12-02-fase1-prova-de-conceito.md`.

Este documento é um **roteiro para executar junto com o usuário**. Cada item tem uma caixa para marcar e as tabelas começam vazias. Preencha **Resultado** com ✅ (passou), ❌ (falhou) ou ⚠️ (passou com ressalva), e use **Obs.** para o que você viu. Uma falha vira linha na seção 9 (falhas e riscos para a Fase 2).

## 0. Critérios de aprovação

| Meta | Origem | Critério de aprovação na Fase 1 | Como medir |
|---|---|---|---|
| RAM do núcleo < 100 MB | metas do projeto | PSS do `toolboxd` em repouso **< 100 MiB** (esperado: < 15 MiB; spikes: 2,9 MiB input + 4,1 MiB overlay) | seção 7.1 |
| CPU em repouso ~0 | D9, AGENTS.md | `toolboxd` em repouso por 60 s: **CPU < 0,1 %** de um núcleo e **wakeups < 1/s** com o menu fechado | seção 7.1 |
| Menu < 50 ms | D4 | `first_frame_ms` (com `ring=true`) **< 50 ms** em todas as aberturas; p50 esperado ~20 ms | seção 7.3 |
| Repasse do mouse sem atraso perceptível | D2 | p99 da latência de repasse **< 1 ms** (spike: p99 60–65 µs) | seção 7.4 |
| Mouse nunca preso | AGENTS.md | após `kill -9`, o mouse responde em **< 1 s**, sem reiniciar a sessão | seção 6 |
| Foco não muda | D4/D5 | o app de baixo continua com o foco (cursor de texto piscando, título ativo) com o menu aberto e depois dele | seções 2 e 3 |
| Ditado no app certo | D7 | o texto ditado aparece **no app que estava em foco**, nos 3 apps | seção 4 |
| Handy (informativo) | D7 | registrar RAM/CPU/VRAM; não reprova a Fase 1, só orienta a Fase 2 | seção 7.2 |

A Fase 1 é aprovada quando os itens das seções 1–6 passam (⚠️ aceitável se estiver anotado na seção 9) e as medições das linhas 1–5 da tabela acima ficam dentro do critério.

## Preparação (uma vez)

- [ ] **P1. Gates verdes no commit testado.** Anote o commit: `git rev-parse --short HEAD` → `________`

  ```bash
  cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
  ```

- [ ] **P2. Build de release** (as medições valem para release, não debug): `cargo build --release -p toolboxd`. Binário: `target/release/toolboxd`.
- [ ] **P3. Handy rodando** (`pgrep -x handy`) e com o modelo Parakeet configurado. Anote a versão: `handy --version` → `________`
- [ ] **P4. Configuração de teste** em `~/.config/toolbox/config.toml`. Se já existir, faça uma cópia antes (`cp config.toml config.toml.bak`). Menu de teste com uma ação por direção e um submenu (8 itens, em sentido horário a partir do topo, como o daemon desenhar; anote a ordem real no 1º teste):

  ```toml
  [input]
  long_press_ms = 250
  bypass_fullscreen = true
  excluded_apps = []

  [buttons]
  back = { type = "radial_menu" }
  forward = { type = "dictation", mode = "plain" }

  [[menu.items]]
  label = "Copiar"
  icon = "edit-copy"
  action = { type = "keys", combo = "ctrl+c" }

  [[menu.items]]
  label = "Colar"
  icon = "edit-paste"
  action = { type = "keys", combo = "ctrl+v" }

  [[menu.items]]
  label = "Terminal"
  icon = "utilities-terminal"
  action = { type = "launch", command = ["konsole"] }

  [[menu.items]]
  label = "Site"
  icon = "internet-web-browser"
  action = { type = "open_url", url = "https://example.org" }

  [[menu.items]]
  label = "Pasta"
  icon = "folder"
  action = { type = "open_path", path = "/tmp" }

  [[menu.items]]
  label = "Ditado"
  icon = "audio-input-microphone"
  action = { type = "dictation", mode = "plain" }

  [[menu.items]]
  label = "Cancelar ditado"
  icon = "process-stop"
  action = { type = "dictation_cancel" }

  [[menu.items]]
  label = "Mais"
  icon = "view-more-symbolic"

    [[menu.items.items]]
    label = "Arquivos"
    icon = "system-file-manager"
    action = { type = "launch", command = ["dolphin"] }

    [[menu.items.items]]
    label = "Kate"
    icon = "kate"
    action = { type = "launch", command = ["kate"] }
  ```

- [ ] **P5. Subir o daemon com prazo máximo** (regra de segurança: teste ao vivo tem duração máxima; SIGTERM solta o grab). Num Konsole dedicado:

  ```bash
  RUST_LOG=info timeout -s TERM 1200 target/release/toolboxd 2>&1 | tee /tmp/toolboxd-fase1.log
  ```

  20 minutos por sessão. Para encerrar antes: `target/release/toolboxd ctl quit`. Deixe um segundo terminal aberto para os comandos `ctl` e para o `measure.sh`.
- [ ] **P6. Plano de fuga conhecido:** se o mouse travar, `Ctrl+C` no terminal do daemon (o foco do teclado não depende do mouse), ou `Ctrl+Alt+F3` → login → `pkill -TERM toolboxd`. O watchdog solta o grab se o laço travar por mais de 250 ms.
- [ ] **P7. O log mostra** `mouse agarrado` com o dispositivo certo (o nó com BTN_SIDE/BTN_EXTRA, risco aberto 5). Dispositivo: `________`

## 1. Clique curto e longo nos dois botões

Curto = apertar e soltar rápido (< 250 ms). Longo = segurar ~1 s. Esperado:

- **Voltar curto:** o app volta (navegador, Dolphin) ou nada visível (Konsole). Nunca abre menu.
- **Avançar curto:** o app avança. Nunca grava.
- **Voltar longo:** abre o menu sob o cursor e **não** volta a página.
- **Avançar longo:** grava enquanto segura (ícone do Handy) e **não** avança a página. Para este teste, fale nada ou cancele; o ditado é testado na seção 4.

| # | App | Gesto | Esperado | Resultado | Obs. |
|---|---|---|---|---|---|
| 1.1 | Firefox (com histórico) | voltar curto | volta 1 página | | |
| 1.2 | Firefox | avançar curto | avança 1 página | | |
| 1.3 | Firefox | voltar longo | menu abre; página não muda | | |
| 1.4 | Firefox | avançar longo | grava; página não muda | | |
| 1.5 | Firefox | 10 voltar curtos rápidos | 10 voltas, nenhuma perdida ou dobrada | | |
| 1.6 | Dolphin (entrar em 2 pastas) | voltar curto | pasta anterior | | |
| 1.7 | Dolphin | avançar curto | pasta seguinte | | |
| 1.8 | Dolphin | voltar longo | menu abre; pasta não muda | | |
| 1.9 | Dolphin | avançar longo | grava; pasta não muda | | |
| 1.10 | Konsole | voltar curto | nada estranho (sem caracteres digitados) | | |
| 1.11 | Konsole | avançar curto | idem | | |
| 1.12 | Konsole | voltar longo | menu abre | | |
| 1.13 | Konsole | avançar longo | grava | | |
| 1.14 | qualquer | clique esquerdo/direito/roda e mover o mouse com o daemon ligado | tudo normal, sem atraso perceptível | | |
| 1.15 | qualquer | segurar voltar e, com ele preso, clicar com o esquerdo | registrar o que acontece | | |

## 2. Menu radial

### 2.1 Em cada monitor

| # | Onde | Ação | Esperado | Resultado | Obs. |
|---|---|---|---|---|---|
| 2.1.1 | monitor B, centro | voltar longo | anel centrado no cursor, no monitor B | | |
| 2.1.2 | monitor A, centro | voltar longo | anel centrado no cursor, no monitor A | | |
| 2.1.3 | monitor B, perto da borda que encosta no monitor A | voltar longo | anel no monitor B (pode cortar; anotar) | | |
| 2.1.4 | monitor A, canto | voltar longo | anel no monitor A (pode cortar; anotar) | | |
| 2.1.5 | monitor B e monitor A | `toolboxd ctl menu` com o cursor em cada um | abre no monitor do cursor, modo clique | | |
| 2.1.6 | qualquer | abrir e fechar 20 vezes seguidas | nenhuma abertura falha; RSS volta ao valor de repouso (seção 7.1) | | |

### 2.2 Arrastar e soltar por direção (marking menu, D11)

Segure voltar, arraste na direção do item e solte. Anote a ordem real dos itens na 1ª linha.

Ordem observada (do topo, horário): `________`

| # | Direção | Item esperado | Resultado | Obs. |
|---|---|---|---|---|
| 2.2.1 | ↑ | | | |
| 2.2.2 | ↗ | | | |
| 2.2.3 | → | | | |
| 2.2.4 | ↘ | | | |
| 2.2.5 | ↓ | | | |
| 2.2.6 | ↙ | | | |
| 2.2.7 | ← | | | |
| 2.2.8 | ↖ | | | |
| 2.2.9 | arrasto curto (perto do centro, fora da zona morta) | item da direção, ou nada se dentro da zona morta | | |
| 2.2.10 | gesto rápido (soltar < 150 ms depois do limiar) | item da direção | | |

### 2.3 Soltar no centro e clicar; submenu; cancelar

| # | Ação | Esperado | Resultado | Obs. |
|---|---|---|---|---|
| 2.3.1 | voltar longo, soltar **sem mover** | menu fica aberto (modo clique) | | |
| 2.3.2 | em seguida, clique esquerdo num item | item executa, menu fecha | | |
| 2.3.3 | arrastar até "Mais" e soltar | abre o submenu (Arquivos, Kate) | | |
| 2.3.4 | no submenu, clicar em "Arquivos" | Dolphin abre | | |
| 2.3.5 | no submenu, arrastar até "Kate" (se o submenu aceitar arrasto) | Kate abre; anotar como o submenu se comporta | | |
| 2.3.6 | menu aberto, **clique direito** | fecha sem executar nada | | |
| 2.3.7 | menu aberto (modo clique), **clique esquerdo fora do anel** | fecha sem executar nada, e o clique **não** vaza para o app de baixo (anotar se vazar) | | |
| 2.3.8 | menu aberto, ESC | não fecha (teclado `none`, D4); só anotar | | |
| 2.3.9 | menu aberto sobre o Kate com texto | foco continua no Kate: depois de fechar, digitar sem clicar entra no Kate | | |

## 3. Ações

Antes de cada `keys`, selecione um texto num app (Kate ou Firefox).

| # | Ação | Onde | Esperado | Resultado | Obs. |
|---|---|---|---|---|---|
| 3.1 | `launch` Terminal | qualquer | Konsole abre, desanexado (fechar o toolboxd não fecha o Konsole) | | |
| 3.2 | `open_url` Site | qualquer | example.org abre no navegador padrão | | |
| 3.3 | `open_path` Pasta | qualquer | /tmp abre no Dolphin | | |
| 3.4 | `keys ctrl+c` | Kate, texto selecionado | texto copiado (colar com Ctrl+V do teclado real confirma) | | |
| 3.5 | `keys ctrl+v` | Kate, outra linha | texto colado | | |
| 3.6 | `keys ctrl+c` / `ctrl+v` | Firefox (campo de texto) | idem | | |
| 3.7 | `keys ctrl+c` | Konsole | registrar: no Konsole Ctrl+C é SIGINT, não copiar (comportamento esperado do app) | | |
| 3.8 | `launch` com binário inexistente (editar `command = ["nao-existe"]`, `toolboxd ctl reload`) | qualquer | log de erro (`IntegrationError`), daemon continua | | |

## 4. Ditado push-to-talk (avançar longo)

Segure avançar, fale uma frase curta conhecida (ex.: "teste de ditado número um"), solte. Esperado: o Handy transcreve e o texto aparece **no app em foco**, sem trocar de janela. Faça cada app 2 vezes. Antes de começar, anote se o modelo está carregado (seção 7.2).

| # | App | Campo | Frase | Texto inserido? | No app certo? | Tempo soltar→texto (s) | Resultado | Obs. |
|---|---|---|---|---|---|---|---|---|
| 4.1 | Firefox | barra de busca de um site | | | | | | |
| 4.2 | Firefox | idem, 2ª vez | | | | | | |
| 4.3 | Konsole | prompt do shell (não aperte Enter) | | | | | | |
| 4.4 | Konsole | idem, 2ª vez | | | | | | |
| 4.5 | Kate | documento novo | | | | | | |
| 4.6 | Kate | idem, 2ª vez | | | | | | |
| 4.7 | Kate | segurar avançar < 0,5 s sem falar | nada inserido, Handy não fica gravando | | | | | |
| 4.8 | Kate | ditado pelo **menu** (item Ditado) e depois item Cancelar ditado | grava e cancela sem inserir | | | | | |
| 4.9 | qualquer | avançar longo, soltar, e repetir em < 1 s | o estado do toggle não dessincroniza (risco aberto 1) | | | | | |

Se o texto não aparecer em nenhum app, anote se ele foi para o clipboard (risco aberto 2: o Handy prefere `kwtype`/`dotool`/`ydotool`, nenhum instalado; o plano B é o ToolBox colar com Ctrl+V).

## 5. Pausa e tela cheia

| # | Ação | Esperado | Resultado | Obs. |
|---|---|---|---|---|
| 5.1 | `toolboxd ctl pause`; voltar longo no Firefox | **nenhum** menu; o botão age como o original (pode voltar a página) | | |
| 5.2 | ainda pausado: avançar longo | não grava | | |
| 5.3 | `toolboxd ctl resume`; voltar longo | menu volta a abrir | | |
| 5.4 | `toolboxd ctl toggle` duas vezes | pausa e retoma | | |
| 5.5 | vídeo em tela cheia no Firefox (F11 ou botão do player); voltar longo | gestos desligados (sem menu); log da janela ativa em tela cheia | | |
| 5.6 | sair da tela cheia; voltar longo | gestos voltam | | |
| 5.7 | jogo ou app em tela cheia (Steam, se houver) | idem 5.5 | | |
| 5.8 | trocar de monitor com uma janela em tela cheia no outro | gestos seguem a janela **ativa**, não a visível | | |

## 6. Segurança: matar o daemon

| # | Ação | Esperado | Resultado | Tempo até o mouse responder | Obs. |
|---|---|---|---|---|---|
| 6.1 | `kill -9 $(pgrep -x toolboxd)` com o mouse parado | mouse livre; clique/rolagem normais | | | |
| 6.2 | subir de novo; segurar voltar (menu aberto) e, de outro terminal, `kill -9` | menu some, mouse livre, nenhum botão preso (testar clicar e arrastar uma janela) | | | |
| 6.3 | subir de novo; segurar avançar (gravando) e `kill -9` | mouse livre; anotar se o Handy fica gravando | | | |
| 6.4 | `toolboxd ctl quit` | sai limpo; `$XDG_RUNTIME_DIR/toolbox.sock` apagado; script KWin descarregado | | | |
| 6.5 | segunda instância com a primeira rodando | recusa (EBUSY/socket em uso) sem afetar a primeira | | | |

Depois de 6.1–6.3, conferir que não ficou script do KWin carregado e que voltar/avançar funcionam como sempre.

## 7. Medições

Ferramenta: `scripts/measure.sh` (só lê `/proc` e `/sys`; nada de root). Ajuda: `scripts/measure.sh -h`. Salve os JSON em `/tmp/fase1-*.json` e copie os números para as tabelas.

### 7.1 toolboxd em repouso (60 s)

Menu fechado, sem tocar nos botões laterais durante a medição. Mover o mouse normalmente é permitido em 7.1b.

```bash
scripts/measure.sh -d 60 -j /tmp/fase1-toolboxd-repouso.json toolboxd    # 7.1a: mouse parado
scripts/measure.sh -d 60 -j /tmp/fase1-toolboxd-movendo.json toolboxd    # 7.1b: mexendo o mouse o tempo todo
```

| Medida | Critério | 7.1a mouse parado | 7.1b mouse em movimento | Depois de 20 aberturas do menu (2.1.6) |
|---|---|---|---|---|
| RSS (MiB) | — | | | |
| PSS (MiB) | < 100 | | | |
| HWM (MiB) | — | | | |
| CPU % (1 núcleo) | < 0,1 (parado) | | | |
| wakeups/s | < 1 (parado) | | | |
| threads | — | | | |
| fds | estável | | | |

Em 7.1b a CPU sobe por causa do repasse; anotar o valor como custo por movimento, não como reprovação.

### 7.2 Handy: modelo frio, quente e descarregado

O Handy descarrega o modelo após inatividade (padrão 5 min). Medir com os filhos (`-c`, inclui os processos WebKit da interface).

```bash
# frio: Handy recém-aberto, nenhum ditado ainda (ou > 5 min sem ditar)
scripts/measure.sh -d 60 -c -j /tmp/fase1-handy-frio.json handy
# quente: logo depois de um ditado (até 1 min)
scripts/measure.sh -d 60 -c -j /tmp/fase1-handy-quente.json handy
# durante o 1º ditado depois do frio: inicie a medição e dite por ~10 s
scripts/measure.sh -d 30 -c -j /tmp/fase1-handy-carregando.json handy
# descarregado: depois de 6 min sem ditar
scripts/measure.sh -d 60 -c -j /tmp/fase1-handy-descarregado.json handy
```

| Estado | RSS total (MiB) | PSS total (MiB) | CPU % | wakeups/s | VRAM fdinfo (MiB) | VRAM da placa início → fim (MiB) | Latência 1º ditado (s) | Obs. |
|---|---|---|---|---|---|---|---|---|
| Frio | | | | | | | | |
| Carregando (1º ditado) | | | | | | | | |
| Quente | | | | | | | | |
| Descarregado (> 5 min) | | | | | | | | |

A VRAM da placa (`mem_info_vram_used`) varia ±100 MiB com o resto da área de trabalho (veja o exemplo no fim): use a coluna fdinfo, por processo, como número principal, e a da placa só se a variação for bem maior que isso.

### 7.3 Tempo até o 1º frame do menu

O overlay registra no log `primeiro frame apresentado` com `first_frame_ms` (tempo de `wp_presentation` entre o pedido e o frame na tela) e `ring=true` quando o frame já tem o anel. Abra o menu 20 vezes (metade em cada monitor) e extraia:

```bash
grep 'primeiro frame apresentado' /tmp/toolboxd-fase1.log | grep 'ring=true' \
  | sed -E 's/.*first_frame_ms=([0-9.]+).*/\1/' | sort -n \
  | awk '{v[NR]=$1} END{printf "n=%d p50=%.1f p90=%.1f máx=%.1f ms\n", NR, v[int(NR*0.5+0.5)], v[int(NR*0.9+0.5)], v[NR]}'
```

| Monitor | n | p50 (ms) | p90 (ms) | máx (ms) | Critério (< 50 ms) |
|---|---|---|---|---|---|
| monitor B | | | | | |
| monitor A | | | | | |
| 1ª abertura depois de subir o daemon | 1 | — | — | | |

Para separar por monitor, anote a ordem das aberturas ou faça as 10 de um monitor, rode o comando, e depois as 10 do outro.

### 7.4 Latência de repasse

O módulo de input registra o histograma ao fim de cada sessão de captura (`sessão de captura encerrada`, com `frames`, `p50_us`, `p99_us`). Encerre o daemon com `toolboxd ctl quit` depois de uma sessão de uso normal (mexer bastante o mouse) e extraia:

```bash
grep 'sessão de captura encerrada' /tmp/toolboxd-fase1.log
```

| Sessão | Duração (min) | frames | p50 (µs) | p99 (µs) | Critério (p99 < 1000 µs) |
|---|---|---|---|---|---|
| 1 | | | | | |
| 2 | | | | | |

Referência do spike (07): p50 18–21 µs, p99 60–65 µs. O atraso percebido do clique curto é o tempo em que o botão ficou pressionado (inevitável, D3), não esta latência.

## 8. Resumo da execução

| Seção | Passou | Falhou | Ressalvas |
|---|---|---|---|
| 1. Curto/longo | | | |
| 2. Menu | | | |
| 3. Ações | | | |
| 4. Ditado | | | |
| 5. Pausa e tela cheia | | | |
| 6. Segurança | | | |
| 7. Medições | | | |

Veredito da Fase 1: `________`

## 9. Falhas e riscos para a Fase 2

| # | Item do roteiro | O que aconteceu | Gravidade (bloqueia / incomoda / cosmético) | Hipótese | Encaminhamento |
|---|---|---|---|---|---|
| | | | | | |

Riscos abertos herdados de `00-decisoes.md`, para confirmar ou fechar aqui:

- [ ] Sincronia do toggle do Handy (D7) → item 4.9.
- [ ] Inserção de texto do Handy no KDE (D7) → seção 4.
- [ ] Escala fracionária e monitores com escalas diferentes (D4) → os dois monitores estão em 1920x1080; se houver tempo, testar com escala 125 % num deles (mudança de configuração do KDE: só com autorização do usuário).
- [ ] Watchdog do loop de input e restart do KWin (D2, D6) → seção 6; restart do KWin fica fora deste roteiro.
- [ ] Mouses com várias interfaces evdev → P7.

## Apêndice A: exemplo do `measure.sh`

Execução de teste em 2026-12-02, sem o daemon rodando: o próprio shell (`$$`, com `-c`, que pegou o `tee` do pipeline), o `plasmashell` e o `handy` com os filhos (processos WebKit da interface).

```text
$ scripts/measure.sh -d 15 -c -j /tmp/ex.json $$ plasmashell handy
Medindo 7 processo(s) por 15 s (amostra de RSS a cada 1 s)...

Duração real: 15.16 s   CLK_TCK: 100   Data: 2026-12-02 22:19:07

PID      NOME               RSS MiB   máx MiB   PSS MiB   HWM MiB    CPU %  wakeup/s   vcsw/s threads   fds  VRAM MiB
156894   zsh                    4.8       4.8       1.7       4.8     0.00       0.0      0.0       1     5       0.0
156898   tee                    2.8       2.8       0.4       2.8     0.00       0.1      0.1       1     4       0.0
1543     plasmashell          332.5     332.5     254.7     536.3     0.13       8.6      7.5     105    76     233.4
85720    handy                 50.2      50.2      16.4     237.5     0.07      20.6     20.5      44    73       4.0
85752    WebKitNetworkPr       15.8      15.8       1.0      62.4     0.00       0.0      0.0      11    27       0.0
85770    WebKitWebProces       89.3      89.3      43.9     413.6     0.00       2.0      2.0      48    34     196.2
85799    WebKitWebProces       55.6      55.6      16.7     237.6     0.00       0.0      0.0      38    30      52.1
         TOTAL                551.0               334.7               0.20      31.3                            485.8

VRAM da placa (mem_info_vram_used):
  card1    início   1677.0 MiB   fim   1761.3 MiB   Δ    +84.4 MiB
```

Trecho do JSON (`-j`), um objeto por processo:

```json
{"duration_s":15.16,"clk_tck":100,"timestamp":"2026-12-02T22:19:07-03:00","processes":[
  {"pid":85720,"name":"handy","alive":true,"rss_kb":51424,"rss_min_kb":51424,"rss_max_kb":51424,
   "hwm_kb":243228,"pss_start_kb":16748,"pss_kb":16759,"cpu_pct":0.07,"wakeups_s":20.6,
   "vcsw_s":20.5,"ivcsw_s":0.1,"threads":44,"fds":73,"vram_kb":4140}, ...],
 "gpu":[{"card":"card1","vram_used_start_b":1758453760,"vram_used_end_b":1846902784}]}
```

Observações já visíveis no exemplo, para conferir na seção 7.2:

- O Handy ocioso acorda ~20 vezes por segundo (20,6 wakeups/s) com CPU ~0,07 %. Não é um problema do ToolBox, mas é o número a comparar quando o modelo estiver carregado.
- A interface do Handy (WebKit) segura ~250 MiB de VRAM e ~60 MiB de PSS mesmo escondida; o processo `handy` em si tem 16 MiB de PSS com o modelo provavelmente descarregado (HWM de 237 MiB indica que ele já esteve carregado).
- A VRAM da placa variou +84 MiB em 15 s sem nada do ToolBox rodando: ruído da área de trabalho. Por isso o critério usa o fdinfo por processo.
- Processos de outro usuário (ex.: pid 1) aparecem com PSS, fds, wakeups e VRAM em 0, porque o kernel não os expõe sem root.

---

## Resultado da 1ª execução ao vivo (2026-12-02, `main` 0c3876e, build release)

Daemon completo (`toolboxd`, config padrão), mouse real (`/dev/input/eventN`), dois monitores, Handy 0.10.2 com **Parakeet Ultra**.

**Relato do usuário:** "parece que todos os botões deram certo" — curto/longo nos dois botões, menu (arrastar e soltar, centro + clique, cancelar) e ditado.

**Log do daemon (sem nenhum WARN/ERROR próprio):** 13 ações executadas pelo menu (6 `dictation`, 4 `launch`, 3 `keys`).

| Medida | Resultado | Meta | OK |
|---|---|---|---|
| 1º frame com o anel (`ring=true`, 13 aberturas) | 21,8–28,9 ms | < 50 ms | ✅ |
| Sondagem por monitor (`ring=false`) | 5,4–9,6 ms | — | — |
| Repasse do mouse na sessão (8.174 eventos) | p50 20 µs, p99 67 µs | imperceptível | ✅ |
| `toolboxd` RSS / PSS (30 s, mouse em uso) | 8,3 MiB / 5,6 MiB (+1,4 MiB do guardião KWin) | < 100 MB | ✅ |
| `toolboxd` CPU (30 s) | 0,07% | ~0 | ✅ |
| `toolboxd` wakeups | 40/s com o mouse em movimento (1 por lote de eventos) | sem polling | ✅ |
| Handy + WebKit (modelo descarregado) | RSS 375 MiB, PSS 265 MiB, CPU 0,07%, ~20 wakeups/s, VRAM ~250 MiB (WebKit) | externo | ⚠️ |
| `toolboxd ctl quit` | exit 0, socket removido, grab solto | limpo | ✅ |

**Observações para a Fase 2**
1. O peso do conjunto está no Handy (UI Tauri/WebKit), não no ToolBox. Avaliar fechar a janela do Handy (`--start-hidden`/`--no-tray`) e medir de novo; o modelo em si só entra em VRAM ao ditar.
2. Ainda não confirmado item a item: inserção do texto ditado em Konsole/Kate, menu no segundo monitor com escala diferente, tela cheia desligando gestos (na partida de um teste anterior o KWin informou o Brave como `fullscreen=true`: conferir se era tela cheia real).
3. Rodar o roteiro completo das seções 1–7 para preencher as tabelas acima item a item.

## Memória do daemon (2026-12-03, Fase 3, Task 5)

O "pico de 152 MB" que o `systemctl --user status` mostrou é o `MemoryPeak` do **cgroup** do serviço. Esse número soma o cache de página dos arquivos lidos (tema de ícones, fontes, binário), que o kernel devolve sob pressão. Não é memória do processo.

Medição com o daemon instalado (main `57ada18`), depois de horas de uso com menu, clipboard e ditado pelo ChatGPT:

| Medida | Valor |
|---|---|
| `VmRSS` do processo principal | 9,7 MB (anônima 1,6 MB; arquivos mapeados 8,2 MB) |
| `VmHWM` (pico de RSS do processo) | 22,8 MB |
| Guardião (processo filho) | 0,9 MB |
| cgroup agora: `anon` / `file` / `kernel` | 1,6 MB / 10,0 MB / 1,1 MB |
| cgroup `MemoryPeak` | 148 MB (cache de página, reclamável) |

Conclusão: dentro da meta de 50–100 MB com folga; nada a corrigir. Para medir memória, use `VmRSS`/`VmHWM` (`scripts/measure.sh`), não o `MemoryPeak` do cgroup.
