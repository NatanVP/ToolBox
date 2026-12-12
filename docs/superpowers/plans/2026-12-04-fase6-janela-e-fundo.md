# Fase 6 — janela com cara própria, fundo do menu e velocidade — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** O fundo do menu ganha três modos com 4 versões criativas por tema; a velocidade da animação fica separada da intensidade; a janela de configurações ganha controles próprios, três páginas e um visual por tema; temas do usuário podem ser apagados.

**Architecture:** O núcleo (`toolbox-core`) ganha as chaves novas e as funções "valor efetivo" (tema vence global). O `toolbox-radial` separa tempo (velocidade) de amplitude (intensidade) e ganha um módulo `backdrops/` com os 132 desenhos parados, que entram no cache do fundo. A janela (`toolbox-settings`) ganha `widgets.rs`, paletas de janela por tema e as páginas reorganizadas: Temas, Menu e Animação e geral.

**Tech Stack:** Rust, tiny-skia, egui/eframe, toml/toml_edit.

**Spec:** `docs/superpowers/specs/2026-12-04-fase6-janela-e-fundo-design.md`. Protótipo aprovado: (protótipo interno). As fontes das telas estão em `docs/research/fase6-canvas/` (Task 1 copia).

## Global Constraints

- Sem as chaves novas, nada muda: fundo `disco` versão A, velocidade 1,0, intensidade `medio` com o mesmo movimento de hoje.
- Velocidade entre 0,25 e 1,5; fora disso, a validação do config dá erro, e o tema inválido cai no padrão com aviso, como hoje.
- Fechamento só visual: desfecho e soltura da entrada imediatos em qualquer velocidade.
- Nada desenha nem acorda com o menu fechado; os fundos são parados e ficam no cache do fundo.
- Não recriar personagens, logos ou telas de jogos ou produtos reais.
- Nenhum widget padrão do egui à vista (`ComboBox`, `checkbox`, `ui.button` cru) nas três páginas.
- Gates do AGENTS.md: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` e `cargo test --workspace`, 3 vezes.
- Comentários em português com acentos; identificadores em inglês; sem `unwrap`/`expect` fora de teste.

## Review Focus

1. Tema do usuário criado na Fase 4 ou 5 (com `base`) abre com os fundos da família de origem e não perde nada ao salvar. Teste em Task 2.
2. Apagar o tema que está em uso como geral, de botão, de gaveta e do histórico, sem recarregar a janela: tudo volta a herdar, e o geral volta a `toolbox`. Teste em Task 9.
3. Fusão entre uma gaveta com anel e outra só com pílulas: a mistura não pisca nem deixa um disco fantasma. Teste em Task 4.
4. Velocidade 0,25× com "reduzir movimento" do KDE em 0: continua sem animação, e o fechamento é instantâneo. Teste em Task 3.
5. Tela com escala 2 e menu perto da borda: os fundos não passam do tile nem cortam pílulas. Teste em Task 4.

---

### Task 1: Chaves novas e valores efetivos no núcleo

Config e tema ganham modo de fundo, versão por modo, velocidade, loop por tema e família.

**Files:**
- Modify: `crates/toolbox-core/src/config.rs`
- Modify: `crates/toolbox-core/src/theme.rs`
- Create: `docs/research/fase6-canvas/` (copiar `Main.dc.html`, `Menu.dc.html` e `Geral.dc.html` do protótipo, com um README de uma linha cada)
- Test: os módulos `tests` dos mesmos arquivos

**Interfaces:**
- Produces:
  - `pub enum BackdropMode { Disco, Anel, Pilulas }`, serde `"disco" | "anel" | "pilulas"` (aceita `"pílulas"`), `Default = Disco`;
  - em `Backdrop`, `mode: Option<BackdropMode>`, `disco`, `anel` e `pilulas` como `Option<VariantLetter>`;
  - `Backdrop::letter(&self, mode) -> VariantLetter`, padrão A;
  - em `ThemeMotion`, `speed: Option<f32>` e `loop_on: Option<bool>` (chave TOML `loop_on`; `loop` continua sendo a letra);
  - `Theme::family: String` (`#[serde(skip)]`): o primeiro tema embutido da cadeia `base`, preenchido por `ThemeCatalog::resolve`; para os embutidos, o próprio nome;
  - em `Config`, `menu_backdrop: BackdropMode` e `motion_speed: f32` (padrão 1.0, validado em `0.25..=1.5`);
  - `Config::backdrop_mode(&self, &Theme) -> BackdropMode`;
  - `Config::motion_speed_for(&self, &Theme) -> f32`;
  - `Config::motion_loop_for(&self, &Theme) -> bool`;
  - `Config::time_scale(&self, &Theme) -> f32`: `0.0` se a intensidade efetiva é `Sem`, senão `1.0 / speed`;
  - `Config::motion_amplitude(&self, &Theme) -> f32`;
  - `MotionIntensity::amplitude(self) -> f32`: Sem 0.0, Sutil 0.5, Médio 1.0, Exagerado 1.45;
  - remove `Config::motion_scale` e `MotionIntensity::scale`; quem usava passa a usar `time_scale` e `motion_amplitude`.

- [x] **Step 1: Escrever os testes que falham**
  - `backdrop_defaults_keep_todays_look`: um config vazio dá `backdrop_mode(&toolbox) == Disco`, `letter(Disco) == A`, `time_scale == 1.0` e `motion_amplitude == 1.0`.
  - `theme_overrides_win_over_global`: um tema com `[backdrop] mode = "anel"`, `anel = "C"` e `[motion] speed = 0.5`, `loop_on = false`, sobre um global `pilulas` com `motion_speed = 1.2`, dá `Anel`, `C`, `time_scale == 2.0` e `motion_loop_for == false`.
  - `speed_out_of_range_is_rejected`: `motion_speed = 0.1` dá `ConfigError::Invalid`.
  - `sem_intensity_stops_time`: `motion_intensity = "sem"` dá `time_scale == 0.0` em qualquer velocidade.
  - `user_theme_family_is_builtin_root`: um tema do usuário `meu` com `base = "pixel"` e um `meu2` com `base = "meu"` resolvem com `family == "pixel"`.
- [x] **Step 2: Rodar e ver falhar** — `cargo test -p toolbox-core backdrop_ theme_overrides speed_out sem_intensity user_theme_family`. Esperado: FAIL (tipos não existem).
- [x] **Step 3: Implementar.** Os tipos e as funções do bloco Interfaces. Ajustar os chamadores de `motion_scale`: `apps/toolboxd/src/main.rs:101` passa a montar `(time_scale * kde, amplitude)`, e `apps/toolbox-settings/src/theme_page.rs:306` faz o mesmo (a Task 3 troca o `Skin`; até lá, passe `time_scale` para `set_motion_scale`).
- [x] **Step 4: Rodar os gates** — esperado: tudo verde.
- [x] **Step 5: Commit** — `git commit -m "feat(core): modo e versões do fundo, velocidade e loop por tema"`

### Task 2: Compatibilidade dos temas e do config antigos

Os arquivos das Fases 4 e 5 continuam abrindo iguais, e a escrita preserva as chaves novas.

**Files:**
- Modify: `crates/toolbox-core/src/theme.rs` (`retain_changes` e afins, se precisarem das chaves novas)
- Modify: `apps/toolbox-settings/src/theme_model.rs`, `apps/toolbox-settings/src/storage.rs` (`update_preferences` grava `menu_backdrop` e `motion_speed`)
- Test: `apps/toolbox-settings/src/storage.rs`, `crates/toolbox-core/src/theme.rs`

**Interfaces:**
- Consumes: Task 1.
- Produces:
  - `ThemeDraft::set_backdrop(&mut self, &ThemeCatalog, mode: Option<BackdropMode>, letter: Option<VariantLetter>) -> Result<(), String>` (`None` limpa a sobrescrita);
  - `ThemeDraft::set_speed(&mut self, &ThemeCatalog, Option<f32>) -> Result<(), String>`;
  - `ThemeDraft::set_loop_on(&mut self, &ThemeCatalog, Option<bool>) -> Result<(), String>`.

- [x] **Step 1: Testes que falham**
  - `fase5_user_theme_round_trips`: um tema do usuário do formato da Fase 5 (`base`, `[motion] pack = "B"`) passa por `saved_source` sem nenhuma chave nova.
  - `draft_writes_only_changed_backdrop_keys`: `set_backdrop(Some(Anel), Some(D))` grava só `[backdrop] mode` e `anel`.
  - `preferences_write_speed_and_backdrop_keeping_comments`: `update_preferences` com `motion_speed = 0.6` e `menu_backdrop = Pilulas` preserva os comentários existentes.
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar** os setters (no padrão de `set_intensity`) e a escrita em `update_preferences`.
- [x] **Step 4: Gates.**
- [x] **Step 5: Commit** — `git commit -m "feat(config): gravar fundo, velocidade e loop sem mexer no resto"`

### Task 3: Tempo e amplitude separados no menu

A velocidade estica ou encurta o tempo; a intensidade aumenta ou diminui o tamanho do movimento.

**Files:**
- Modify: `crates/toolbox-radial/src/skin.rs:720-750` (troca `set_motion_scale`)
- Modify: `crates/toolbox-radial/src/motion.rs` (quadros-chave interpolados por amplitude)
- Modify: `crates/toolbox-radial/src/glyphs.rs` (`focus_cycle_ms` recebe o tempo)
- Modify: `crates/toolbox-linux/src/overlay.rs` e `apps/toolboxd/src/main.rs` (`set_themes` leva os dois valores)
- Test: `crates/toolbox-radial/src/lib.rs` (testes existentes de `set_motion_scale`), `motion.rs`

**Interfaces:**
- Consumes: `Config::time_scale`, `Config::motion_amplitude` e `Config::motion_loop_for` (Task 1).
- Produces:
  - `Skin::set_motion(&mut self, time_scale: f32, amplitude: f32)`, que substitui `set_motion_scale`;
  - `Skin::time_scale(&self) -> f32` e `Skin::amplitude(&self) -> f32`;
  - `Overlay::set_themes(Vec<(Theme, MotionSettings)>)`, com `pub struct MotionSettings { time_scale: f32, amplitude: f32, loop_on: bool }`, o loop agora por tema.

- [x] **Step 1: Testes que falham**
  - `half_speed_doubles_open_duration`: `set_motion(2.0, 1.0)` dá a duração total da abertura igual a 2× a de `set_motion(1.0, 1.0)`.
  - `amplitude_scales_transform_not_time`: com `set_motion(1.0, 0.5)`, no quadro do meio da abertura "Elástico", o `scale` está a meio caminho entre 1 e o valor do quadro-chave, e a duração não muda.
  - `zero_time_scale_is_instant_close`: `set_motion(0.0, 1.0)`: o primeiro quadro já é o final.
  - `kde_zero_beats_slow_speed` (`apps/toolboxd/src/main.rs`): velocidade 0,25 com KDE 0 dá `time_scale == 0.0`.
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar.**
  - A amplitude interpola cada propriedade do quadro-chave para o valor neutro: translate e rotate para 0, scale para 1, opacity e blur intactos: `neutral + (v - neutral) * amplitude`.
  - O tempo multiplica as durações, os atrasos, os períodos de foco e de loop, a fusão (`FUSION_MS`) e o ciclo dos ícones, exatamente onde `motion_scale` multiplicava.
- [x] **Step 4: Gates**, e mais `cargo run -p toolbox-radial --example theme_bench --release` sem regressão de p50 acima de 2 ms em `docs/research/fase5-canvas/medicoes.md`.
- [x] **Step 5: Commit** — `git commit -m "feat(radial): velocidade muda o tempo, intensidade muda o movimento"`

### Task 4: Infraestrutura dos fundos e versões A genéricas

Um módulo `backdrops/` escolhe o desenho por família, modo e versão. As versões A genéricas fazem os três modos funcionarem em qualquer tema.

**Files:**
- Create: `crates/toolbox-radial/src/backdrops/mod.rs` (despacho, contexto, utilitários)
- Create: `crates/toolbox-radial/src/backdrops/generic.rs`
- Modify: `crates/toolbox-radial/src/skin.rs` (`draw_backdrop` vira chamada ao módulo; o cache do fundo guarda o resultado; a camada de foco recebe o que depende do foco)
- Modify: `crates/toolbox-linux/src/overlay.rs` (fusão por modo)
- Test: `crates/toolbox-radial/src/backdrops/mod.rs`

**Interfaces:**
- Consumes: `Backdrop::letter`, `BackdropMode` e `Theme::family` (Task 1).
- Produces:
  - `pub(crate) struct BackdropCtx<'a> { center: (f32, f32), inner: f32, outer: f32, plate: f32, scale: f32, tile: f32, theme: &'a Theme, items: &'a [ItemGeom], panel: bool }`, com `ItemGeom { center: (f32, f32), angle: f32, size: (f32, f32) }`;
  - `pub(crate) fn draw(pix: &mut PixmapMut, ctx: &BackdropCtx, mode: BackdropMode, letter: VariantLetter, transform: Transform)`, que despacha para `families::<family>::draw(...)` e cai em `generic` se a família não tem a versão;
  - `pub(crate) fn draw_focus(pix, ctx, mode, letter, focused: Option<usize>, transform)`, para versões que acompanham o foco (Bege pílulas D, Noturno pílulas C), vazio por padrão;
  - `Skin::set_backdrop(&mut self, mode: BackdropMode, letter: VariantLetter)`, que invalida o cache.
  - Versões genéricas: Disco A, o desenho de hoje (código atual de `draw_backdrop`, com padrões); Anel A, a faixa de `inner - 8` a `outer + 8` na cor do fundo e com o mesmo padrão (no tema com painel, moldura com o mesmo recorte); Pílulas A, sombra suave atrás de cada pílula, sem fundo.

- [x] **Step 1: Testes que falham**
  - `anel_center_and_corners_are_transparent`: com Anel A no tema `pixel`, o pixel do centro, fora do botão de voltar, e o do canto do tile têm alfa 0; um pixel no meio da faixa tem alfa maior que 0.
  - `pilulas_has_no_plate`: Pílulas A deixa alfa 0 a meio caminho entre duas pílulas e no centro.
  - `disco_a_matches_phase5_hash`: Disco A dá o mesmo hash de pixels de hoje em `toolbox`, `pixel` e `memphis` (sem regressão).
  - `all_variants_stay_inside_tile_at_scale_2`: para toda família × modo × letra, desenhando com escala 2 e o menu no canto, nada passa do tile e nenhuma pílula fica coberta (alfa sobre o retângulo de cada pílula igual ao do desenho sem fundo).
  - `fusion_between_anel_and_pilulas_never_draws_a_disc` (`overlay.rs`): na mistura em t = 0,5, o pixel do centro tem alfa 0.
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar.** As famílias ainda sem desenho próprio caem no genérico. Mantenha `backdrop_apart` funcionando para a fusão.
- [x] **Step 4: Gates** e o bench (CPU parada igual à da Fase 5).
- [x] **Step 5: Commit** — `git commit -m "feat(radial): três modos de fundo com versões por família"`

### Task 5: Fundos de ToolBox, Comando e Noturno

As 12 versões de cada família, como no catálogo do spec.

**Files:**
- Create: `crates/toolbox-radial/src/backdrops/toolbox.rs`, `comando.rs`, `noturno.rs`
- Modify: `crates/toolbox-radial/src/backdrops/mod.rs` (registrar)
- Test: nos mesmos arquivos

**Interfaces:** Consumes: `BackdropCtx`, `draw` e `draw_focus` (Task 4). Cada arquivo expõe `pub(super) fn draw(pix, ctx, mode, letter, transform) -> bool`: `false` quando a versão não existe, e aí entra o genérico.

- [x] **Step 1: Testes que falham** — `<familia>_variants_are_distinct`: os 12 desenhos de cada família dão 12 hashes diferentes entre si (e o Disco A igual ao de hoje).
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar** os conceitos do catálogo do spec ("ToolBox", "Comando", "Noturno"). As cores vêm da paleta do tema (`accent`, `surface`, `border`, `backdrop.color`), para os temas do usuário herdarem as cores deles. Noturno Pílulas C usa `draw_focus`.
- [x] **Step 4: Gates**, mais o bench.
- [x] **Step 5: Commit** — `git commit -m "feat(radial): fundos de ToolBox, Comando e Noturno"`

### Task 6: Fundos de Jellykit, Memphis e Bauhaus

**Files:** Create `backdrops/jellykit.rs`, `memphis.rs`, `bauhaus.rs`; Modify `backdrops/mod.rs`.
**Interfaces:** iguais às da Task 5.

- [x] **Step 1: Testes que falham** — `<familia>_variants_are_distinct` para as três.
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar** os conceitos do catálogo do spec. O Memphis Disco A é o confete de hoje.
- [x] **Step 4: Gates**, mais o bench.
- [x] **Step 5: Commit** — `git commit -m "feat(radial): fundos de Jellykit, Memphis e Bauhaus"`

### Task 7: Fundos de Fósforo, Arcade e Bege

**Files:** Create `backdrops/fosforo.rs`, `pixel.rs`, `bege.rs`; Modify `backdrops/mod.rs`.
**Interfaces:** iguais às da Task 5. Desenhos em pixel usam células inteiras (`(x * s).round()`), como os ícones da Fase 5. O texto ASCII usa a `Face` do tema, só Latin-1.

- [x] **Step 1: Testes que falham** — `<familia>_variants_are_distinct`, mais `pixel_backdrops_snap_to_whole_cells`: em escala 2, toda borda das versões do Arcade cai em pixel inteiro (sem alfa parcial fora do antisserrilhado do texto).
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar** os conceitos do catálogo do spec. Moedas e tijolos genéricos, sem personagens. Bege Pílulas D (cursor no foco) usa `draw_focus`.
- [x] **Step 4: Gates**, mais o bench.
- [x] **Step 5: Commit** — `git commit -m "feat(radial): fundos de Fósforo, Arcade e Bege"`

### Task 8: Fundos de Cyberpunk e Blocos

**Files:** Create `backdrops/cyberpunk.rs`, `blocos.rs`; Modify `backdrops/mod.rs`.
**Interfaces:** iguais às da Task 5.

- [x] **Step 1: Testes que falham** — `<familia>_variants_are_distinct` para as duas.
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar** os conceitos do catálogo do spec.
- [x] **Step 4: Gates**, mais o bench, e atualizar `docs/research/fase5-canvas/medicoes.md` com uma seção "Fase 6", com a CPU parada nos três modos por tema.
- [x] **Step 5: Commit** — `git commit -m "feat(radial): fundos de Cyberpunk e Blocos"`

### Task 9: Widgets próprios, visual da janela por tema e apagar tema

A base da janela nova: controles com a cara do ToolBox, 11 visuais de janela e a exclusão de temas do usuário.

**Files:**
- Create: `apps/toolbox-settings/src/widgets.rs`
- Modify: `apps/toolbox-settings/src/window_style.rs` (11 paletas + `seguir`)
- Modify: `apps/toolbox-settings/src/storage.rs` (`delete_user_theme`)
- Modify: `apps/toolbox-settings/src/main.rs` (fontes por visual)
- Test: nos mesmos arquivos

**Interfaces:**
- Consumes: `Config` (Task 1).
- Produces:
  - `widgets::segmented<T: PartialEq + Copy>(ui, id, value: &mut T, options: &[(T, &str)]) -> Response`;
  - `widgets::switch(ui, on: &mut bool, label: &str, hint: Option<&str>) -> Response`;
  - `widgets::card_button(ui, selected: bool, add_contents) -> Response`;
  - `widgets::slider_with_chip(ui, value: &mut f32, range, chip: String) -> Response`;
  - `widgets::primary_button`, `secondary_button` e `danger_button(ui, text) -> Response`;
  - `widgets::search_field(ui, text: &mut String, hint: &str) -> Response`;
  - `widgets::theme_swatch(ui, theme: &Theme, selected: bool) -> Response`, a miniatura do menu;
  - `widgets::section(ui, title: &str, add_contents)`, o bloco com título em versalete e cartão;
  - todos leem a paleta de `window_style::current()`.
  - `WindowPalette` ganha `font_body: &'static str`, `font_title: &'static str`, `radius: f32`, `radius_card: f32`, `border_width: f32`, `shadow: Option<Shadow>`, `primary_style: PrimaryStyle { Flat, HardShadow, Bevel }`;
  - `WindowPalette::for_window_theme(&str, global_menu_theme: &Theme)`: `seguir` segue o tema GERAL do menu;
  - valores das 11 paletas: os de `W` em `docs/research/fase6-canvas/Geral.dc.html`;
  - `storage::delete_user_theme(dir: &Path, name: &str) -> io::Result<PathBuf>`: move para `dir/.apagados/<nome>-AAAAMMDD-HHMMSS.toml` e devolve o caminho; recusa nome embutido e caminho com separador;
  - `Config::forget_theme(&mut self, name: &str)` (em `toolbox-core`): troca as referências (geral, botões, gavetas, itens, histórico) para herdar; o geral volta para `toolbox`.

- [x] **Step 1: Testes que falham**
  - `every_window_palette_has_readable_text`: para as 11 paletas, `text` sobre `panel` e `surface`, e `muted` sobre `panel`, com contraste de pelo menos 4,5:1.
  - `seguir_follows_global_menu_theme`.
  - `old_window_theme_values_still_work`: `comando`, `noturno` e `jellykit`.
  - `delete_user_theme_moves_to_backup_and_refuses_builtin`: recusa `pixel` e `../x`.
  - `forget_theme_resets_every_reference`: o tema `meu` usado como geral, botão de trás, gaveta "Apps", item "Captura" e histórico; depois de `forget_theme("meu")`, tudo herda e o geral é `toolbox`.
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar.** As fontes vêm de `crates/toolbox-radial/fonts`, carregadas em `egui::FontDefinitions` como famílias nomeadas. O Press Start 2P só nos títulos.
- [x] **Step 4: Gates.**
- [x] **Step 5: Commit** — `git commit -m "feat(config): widgets próprios, visual da janela por tema e apagar tema"`

### Task 10: Página Temas e moldura da janela

A página Temas do protótipo, com a moldura comum: barra lateral, busca Ctrl K e barra de salvar.

**Files:**
- Modify: `apps/toolbox-settings/src/main.rs` (`Section` com três valores; barra lateral com ícones e marcador; barra fixa de Desfazer/Salvar com contagem; busca Ctrl K)
- Modify: `apps/toolbox-settings/src/theme_page.rs`, `apps/toolbox-settings/src/preview.rs`
- Test: `apps/toolbox-settings/src/main.rs` e `theme_page.rs` (lógica sem interface)

**Interfaces:**
- Consumes: widgets e `delete_user_theme`/`forget_theme` (Task 9); setters do rascunho (Task 2); `Skin::set_backdrop` e `set_motion` (Tasks 3–4).
- Produces:
  - `fn search_index() -> &'static [(&'static str, Section, &'static str)]` (rótulo, página, âncora);
  - `fn pending_count(&self) -> usize`.

- [x] **Step 1: Testes que falham**
  - `search_finds_speed_and_backdrop`: "velo" acha Velocidade (Temas e Geral); "anel" acha Fundo do menu.
  - `deleting_own_theme_is_pending_until_save_and_undoable`: apagar marca uma alteração; Desfazer restaura; o arquivo só sai ao salvar.
  - `theme_filter_mine_lists_only_user_themes`.
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar** o layout de `docs/research/fase6-canvas/Main.dc.html`:
  - galeria 3 colunas com `theme_swatch`, filtros Todos, Escuros, Claros e Meus, e lixeira com confirmação nos temas do usuário;
  - prévia sobre uma área de trabalho falsa, com os botões Abrir, Selecionar e Fechar;
  - "Fundo do menu" segmentado e 4 cartões de versão do modo escolhido;
  - "Animação de fundo" (`set_loop_on`);
  - velocidade e intensidade, com "usar o padrão";
  - cartões do pacote A–D e "Personalizar por momento".
- [x] **Step 4: Gates.**
- [x] **Step 5: Commit** — `git commit -m "feat(config): página Temas nova com fundos, velocidade e apagar tema"`

### Task 11: Página Menu com os temas e página Animação e geral

A página Onde sai. O tema de gaveta, pílula, histórico e botão passa a ser escolhido no editor do Menu. A página Geral fica como no protótipo.

**Files:**
- Modify: `apps/toolbox-settings/src/menu_page.rs`, `apps/toolbox-settings/src/menu_model.rs`
- Modify: `apps/toolbox-settings/src/where_page.rs` → renomear para `general_page.rs` (só a página Geral; o resto sai)
- Modify: `apps/toolbox-settings/src/main.rs`
- Test: `menu_model.rs`, `general_page.rs`

**Interfaces:**
- Consumes: widgets (Task 9); `Section` e a moldura (Task 10).
- Produces: `MenuModel::set_item_theme(&mut self, path: &[usize], theme: Option<String>)`, que vale para gaveta, item e histórico; e `MenuModel::set_button_theme(&mut self, button: Button, theme: Option<String>)`.

- [x] **Step 1: Testes que falham**
  - `inspector_theme_kind_follows_item`: gaveta → "Tema desta gaveta"; ação → "Tema desta pílula"; ação de clipboard → "Tema da janela do histórico".
  - `item_theme_undo_and_save_round_trip`.
  - `button_theme_switcher_edits_that_button_only`.
  - `general_page_writes_window_theme_speed_and_default_backdrop`.
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar** os layouts de `Menu.dc.html` e `Geral.dc.html`:
  - no Menu: catálogo à esquerda; no topo, a troca de botão com o tema de cada um; grade de temas no painel.
  - na Geral: "Tema desta janela" em grade (troca na hora); velocidade com a bolinha de demonstração (anima só enquanto a página está visível); intensidade; chaves; fundo padrão; cartões de exportar e importar.
- [x] **Step 4: Gates**, mais `scripts/install-user.sh` e a conferência da data de `~/.local/bin/toolbox-settings`.
- [x] **Step 5: Commit** — `git commit -m "feat(config): temas escolhidos no Menu e página Animação e geral nova"`
