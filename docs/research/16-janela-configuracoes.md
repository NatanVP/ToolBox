# 16 — Toolkit da janela de configurações

Data: 2026-12-03. Worktree `f4/config`. Plataforma: CachyOS, KDE Plasma 6.8 Wayland, RX 6600 (Mesa 26.3.1), Ryzen 5 5500, rustc 1.100.1. Nada foi instalado no sistema, o daemon não foi reiniciado e nenhuma configuração do KDE foi alterada. Os spikes abriram janelas na tela por até 4 s, sem receber teclado nem mouse.

## Decisão

**egui/eframe 0.38 (MIT OR Apache-2.0), backend `glow`, só `wayland`, num binário separado (`apps/toolbox-settings`) aberto sob demanda.** A prévia do menu é o pixmap do `toolbox-radial`, enviado como textura. O daemon não ganha nenhuma dependência nova.

Por quê, em uma linha: é o único candidato permissivo que já traz **seletor de cor, arrastar e soltar, IME e acessibilidade (AT-SPI via AccessKit)**. O custo é RAM com a janela aberta: ~84 MiB de PSS, dos quais ~53 MiB são o driver OpenGL do Mesa. Fechada, a janela custa zero, porque o processo termina.

O iced fica como plano B, se a RAM aberta virar problema. Com renderizador tiny-skia, mediu 11 MiB de PSS e abriu mais rápido. Em troca, não tem acessibilidade nem seletor de cor e não traz arrastar para reordenar listas, e tudo isso teríamos de escrever. Slint está fora por licença. A pilha própria (tiny-skia + SCTK) está fora pelo tamanho do trabalho.

## Comparação

| Critério | egui/eframe 0.38 | iced 0.14 | Slint 1.19 | tiny-skia + SCTK (atual) |
|---|---|---|---|---|
| Licença do toolkit | MIT OR Apache-2.0 | MIT | GPL-3.0-only OR Royalty-free-2.0 OR comercial — **vetado** | MIT/Apache (já no projeto) |
| Licenças da árvore (`cargo metadata`) | permissivas; duas com escolha (`r-efi`: MIT OR …; `self_cell`: Apache-2.0 OR GPL-2.0) — usamos o lado permissivo; fonte padrão Ubuntu-font-1.0 + OFL | permissivas; mesmas duas com escolha | — | — |
| Wayland nativo no KDE | sim, medido (abre sem `DISPLAY`) | sim, medido (abre sem `DISPLAY`) | sim (winit), não medido | sim (é o overlay atual) |
| RSS / PSS aberta (medido) | 90,5–90,7 / 83,7–84,2 MiB | 15,0–15,1 / 11,1 MiB | não medido | ~4–20 MiB (08, só o menu) |
| Primeiro quadro entregue ao compositor (mediana de 7) | 56,2 ms (54,6–57,9) | 39,6 ms (37,9–42,8) | — | 19–23 ms (08, anel) |
| CPU ociosa com a janela aberta | 0,00% (redesenho só com evento) | 0,00% | — | 0 |
| Binário release (strip, thin LTO) | 11,2 MiB | 6,0 MiB | — | — |
| Pacotes na árvore (`cargo tree`, únicos) | ~270 | ~189 | — | — |
| Tokio na árvore | não | não (`thread-pool`) | — | não |
| Campos de texto, acentos, IME | sim: `WindowEvent::Ime` (`egui-winit-0.38.0/src/lib.rs:443`); teclas mortas pelo xkbcommon do winit | sim: `WindowEvent::Ime` → `input_method` (`iced_winit-0.14.1/src/conversion.rs:320`) | sim | não: precisaria de `zwp_text_input_v3` e de um editor de texto próprio |
| Seletor de cor | pronto: `color_edit_button_srgba`, `color_picker_color32` (`egui-0.38.0/src/widgets/color_picker.rs:547,580`) | não há; no spike, 3 deslizadores RGB | sim | não |
| Arrastar para ordenar | primitivas prontas: `Ui::dnd_drag_source` / `dnd_drop_zone` (`egui-0.38.0/src/ui.rs:2904,2963`) | só `pane_grid`; lista reordenável seria widget próprio | sim | não |
| Acessibilidade | AccessKit → AT-SPI (`accesskit_unix` 0.24.1, MIT OR Apache-2.0, zbus 5 `async-io`, sem Tokio) | nenhuma integração (nenhuma referência a `accesskit` em `iced_winit`/`iced_widget` 0.14) | sim | nenhuma |
| Prévia do menu (pixmap tiny-skia) | textura `ColorImage::from_rgba_premultiplied`, sem conversão; 2,1–2,6 ms por prévia de 320 px | `image::Handle::from_rgba` exige alfa **não** pré-multiplicado: desfazer a multiplicação por pixel; 2,0–2,2 ms | — | nativo |

### Slint: por que está vetado

O crate `slint` 1.19.1 declara `GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0`. A GPL é proibida pelo `AGENTS.md`. A opção sem royalties ([texto da licença](https://raw.githubusercontent.com/slint-ui/slint/master/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md)) é uma licença própria da SixtyFPS, sem aprovação da OSI, e:
- vale só para "Desktop, Mobile, or Web Application" e não permite "Embedded Systems";
- obriga a mostrar o widget `AboutSlint` num "About" acessível pelo menu principal, ou o selo do Slint na página de download;
- proíbe distribuir um aplicativo "that exposes the APIs, in part or in total, of the Software".

Ela não equivale a MIT/Apache: impõe obrigações a quem redistribui o ToolBox (MIT OR Apache-2.0). Por isso o Slint não foi medido.

### A pilha própria (tiny-skia + SCTK)

É a mais leve e já desenha o menu, o histórico de clipboard e a pílula. Mas a janela de configurações precisa de quase tudo o que ela não tem: layout de formulários, rolagem, foco por teclado, campo de texto com seleção, IME (`text-input-v3`), seletor de cor, listas reordenáveis e acessibilidade. Escrever isso seria um toolkit novo, com o risco de acessibilidade nula. Fica descartada para esta janela e continua sendo o caminho certo para o overlay (D4).

## Método reproduzível

Os spikes ficam fora do workspace (`exclude = ["research"]`), cada um com o próprio `[workspace]`:
- `research/spikes/settings-egui/`: o candidato principal. Mostra a lista de 10 temas, a prévia em pixmap do `toolbox-radial` (o tema é simulado tingindo o RGBA com a cor de destaque, porque o desenho ainda não recebe `Theme`), o campo do nome e um seletor de cor.
- `research/spikes/settings-iced/`: a mesma tela em iced com renderizador tiny-skia (a cor vem de 3 deslizadores).

```bash
cd research/spikes/settings-egui
systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 env CARGO_BUILD_JOBS=1 cargo build --release
(cd ../settings-iced && systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 env CARGO_BUILD_JOBS=1 cargo build --release)
systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 python3 measure.py target/release/toolbox-settings-egui-spike
systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 python3 measure.py ../settings-iced/target/release/toolbox-settings-iced-spike
systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 python3 first_commit.py target/release/toolbox-settings-egui-spike 7
systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 python3 first_commit.py ../settings-iced/target/release/toolbox-settings-iced-spike 7
```

- `measure.py` abre a janela 5 vezes com prazo (`SPIKE_EXIT_MS=4000`) e **sem `DISPLAY`**: se abriu, abriu em Wayland. Registra o RSS de pico, o RSS e o PSS (`smaps_rollup`) aos 3,5 s, e a CPU (utime+stime) entre 1,5 s e 3,5 s. A amostragem de 50 ms existe só no script de medida.
- `first_commit.py` liga `WAYLAND_DEBUG=1` e mede do `exec` até o primeiro `wl_surface.attach` + `commit`, ou seja, o primeiro quadro entregue ao KWin. Só lê linhas de `get_registry` e `wl_surface`; eventos de teclado não são interpretados nem impressos. O próprio `WAYLAND_DEBUG` acrescenta algum custo, igual nos dois. O "primeiro `view`" do iced (~8 ms) foi descartado como métrica, porque roda antes de a janela existir.
- Resultados brutos: `research/spikes/settings-egui/measurements.txt`. A primeira execução fria do egui levou 1,27 s até o primeiro `update` (cache de shaders e páginas do Mesa); as seguintes, ~41–85 ms.

Composição do RSS do egui com a janela aberta (`/proc/PID/smaps`): `libLLVM` 34,4 MiB, `libgallium` 18,4 MiB, heap 9,8 MiB, anônimo 9,6 MiB, binário 9,0 MiB. Ou seja, ~60% é o driver GL. O wgpu (Vulkan) não foi medido: a expectativa é igual ou maior, e o `glow` basta para uma janela de formulários.

## Consequências para a Task 6

- Crate novo `apps/toolbox-settings` (binário), dependendo de `toolbox-core` (temas, config) e `toolbox-radial` (prévia). Proposta de dependência: `eframe = { version = "0.38", default-features = false, features = ["glow", "wayland", "accesskit"] }`. A justificativa vai numa linha no `Cargo.toml`, e o daemon não muda.
- Sem `default_fonts`: carregar a fonte OFL que o `toolbox-radial` já embute, para não trazer a Ubuntu Font License e o Hack. Se faltarem glifos, usar Noto (OFL).
- O `accesskit_winit` liga a feature `x11` do winit por padrão, então o backend X11 entra na compilação, embora não seja usado no Wayland. Avaliar `default-features = false` no `accesskit_winit` via `[patch]`/feature, se o tamanho importar. Não é bloqueante.
- Redesenho só por evento (CPU ociosa 0,00% medida). Nada de `request_repaint` contínuo: a prévia é refeita só quando o tema muda (2–3 ms).
- Atualizar a prévia "ao vivo" significa redesenhar o pixmap a cada mudança de token. Isso cabe folgado em um quadro.
- A ordem dos itens no editor do menu usa `dnd_drag_source`/`dnd_drop_zone`, com botões ↑/↓ como alternativa acessível por teclado.

## Pendências (validação manual)

1. Leitor de tela: o Orca não está instalado (`which orca` vazio) e não instalamos pacotes. Validar com o Orca se a árvore AccessKit aparece no AT-SPI e se os rótulos são lidos.
2. IME e acentos digitados de verdade (teclas mortas `´`+`a`, fcitx5/ibus pelo `text-input-v3` do KWin): pede um teste com o usuário digitando. O spike não injeta teclas.
3. Escala fracionária: a prévia em pixmap deve ser gerada no tamanho físico (`pixels_per_point`) para não ficar borrada.
4. Tempo de compilação: o primeiro build release do eframe com `CARGO_BUILD_JOBS=1` levou ~5–6 min sob o teto de 2 GiB. Com jobs paralelos, o build parou no meio, sem erro nem `Finished` (provável OOM pelo teto).

## Decisão do usuário (2026-12-03)
Aprovado o egui/eframe para a janela de configurações, ciente dos ~85–90 MB só enquanto ela está aberta.
