# Estúdio: acabamento, roda animada e modo Simples — plano de implementação

> **Para agentes:** siga as tarefas na ordem; cada uma é um commit (só o orquestrador commita). Passos com `- [ ]`.

**Objetivo:** aplicar o acabamento escolhido pelo usuário ("Linha fina + teclado"), animar o giro do anel ("Deslizar suave") e criar o modo Simples ("Básico 1").

**Arquitetura:** parte da sobreposição do plano `2026-12-05-estudio-sobreposicao.md` (commits d61ec77..6c49a85). O desenho fica em `apps/toolbox-settings/src/studio/overlay.rs` e `mod.rs`. A lógica pura do anel fica em `ring.rs`. O modo Simples entra num módulo novo, `studio/simple.rs`. O modo escolhido é gravado no `studio.toml`, com o tipo em `toolbox-core`.

**Tech Stack:** Rust, egui/eframe 0.38.

**Spec:** `docs/superpowers/specs/2026-12-05-estudio-sobreposicao-design.md`, com as escolhas do usuário de 2026-12-05.

**Referência visual:** o canvas (protótipo interno), nas pranchas abaixo. Os valores que importam estão copiados aqui e na Task de cada uma.
- "E · Linha fina + teclado" (`UiMistura`);
- "Roda 1 · Deslizar suave" (`AnimSuave`);
- "Básico 1 no acabamento E" (`SimplesMistura`).

## Global Constraints

- Regras do `AGENTS.md`:
  - sem polling e sem repintura ociosa;
  - sem `unwrap()`/`expect()` fora de testes;
  - nenhuma dependência nova;
  - logs sem texto do usuário.
- Gates: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` e `cargo test --workspace`.
  - Rode com `set -o pipefail` e confira que não aparece `FAILED`.
  - Rode sob `systemd-run --user --scope -p MemoryMax=3G`.
- Nunca use `ui.dnd_drag_source`. Num widget só, use `Sense::click_and_drag()`; senão, `crate::widgets::drag_source`.
- **Atalhos de uma tecla** (1–4, R, S, B, D, Del, /) só valem quando nenhum campo de texto tem foco (`ctx.memory(|m| m.focused().is_none())`), e nunca com a busca aberta.
- **Ctrl+C** chega no egui como `egui::Event::Copy`, não como tecla. Ele copia o Resultado só quando nenhum campo de texto tem foco; com um campo focado, o egui copia a seleção, como hoje.
- **Cores do acabamento E:**

  | Elemento | Valor |
  |---|---|
  | linhas finas | `rgba(255,255,255,0.10)` |
  | linhas finas dos cartões | `0.08` |
  | texto apagado | `#8A919D` |
  | números e teclas | `#5D636E` e `#6F7682` |
  | raio dos cartões | 10 |
  | fundo dos cartões | `rgba(14,15,19,0.90)` |

- **Cores das categorias** (sublinhado da aba e título no Simples): Favoritas `#FCD34D`, Texto `#93C5FD`, Dev `#C4B5FD`, Dados `#5EEAD4`.
- Nunca imprima arquivos de configuração ou credencial inteiros (`*.json` de `~/.config` e de `~/.local/state`, `.env`, `auth*`, `*credentials*`). Use `jq 'paths'`, `stat` ou `grep -c`. Se um segredo aparecer, pare e avise.

## Review Focus

- **Ctrl+C dentro da Entrada com texto selecionado:** copia a seleção, não o Resultado. Teste na Task 1.
- **Digitar "1", "r" ou "d" dentro da Entrada:** vira texto, não atalho. Teste na Task 1.
- **Roda girada várias vezes rápido:** o anel acompanha sem enfileirar animações e para na casa certa. Teste na Task 2.
- **Modo Simples aberto por uma receita ou por um conjunto:** a receita força a Órbita (tem vários passos); o conjunto mostra as ferramentas dele primeiro. Teste na Task 3.
- **studio.toml antigo, sem o campo `modo`:** abre na Órbita e não reescreve nada até a pessoa mudar algo. Teste na Task 3.

---

### Task 1: Acabamento "Linha fina + teclado"

Troca pílulas e caixas por linhas finas, abas sublinhadas e ações em texto com o atalho ao lado.

**Files:**
- Modify: `apps/toolbox-settings/src/studio/mod.rs` (`top_bar`, coluna de passos, pílula de baixo, `keys`, testes)
- Modify: `apps/toolbox-settings/src/studio/overlay.rs` (`card` com raio e fundo do acabamento E; helpers novos)
- Test: `apps/toolbox-settings/src/studio/mod.rs`

**Interfaces:**
- Produces, em `overlay.rs`:
  - `pub(crate) fn keycap(ui: &mut egui::Ui, text: &str)`: monoespaçada 10 px, cor `#6F7682`, borda de 1 px `rgba(255,255,255,0.12)`, raio 4;
  - `pub(crate) fn action(ui: &mut egui::Ui, label: &str, key: &str, primary: bool) -> egui::Response`: texto `#9AA1AD` seguido de `keycap`. Com `primary`, o texto é branco, seminegrito e com sublinhado de 2 px na cor de destaque;
  - `pub(crate) fn tab(ui: &mut egui::Ui, number: usize, label: &str, color: Color32, selected: bool) -> egui::Response`: o número em `#5D636E` e o nome. Selecionada, ganha texto branco e um sublinhado de 2 px na cor da categoria.

- [x] **Step 1: Testes**
  - `shortcut_numbers_switch_tabs`: tecla `2` sem foco muda `tab` para `Category(Text)`; `1` volta para `Favorites`.
  - `shortcuts_are_text_inside_input`: com o foco na Entrada, `r` e `1` não disparam Recomeçar nem a troca de aba.
  - `copy_event_copies_result_only_without_focus`: `Event::Copy` sem foco chama o copier com o Resultado. Com foco na Entrada, o copier não é chamado.
  - `ctrl_enter_copies_and_closes`.
  - `d_toggles_diff`.
  - `del_removes_selected_step`.
  - `b_goes_back_to_selected_step`.
  - Os testes atuais continuam passando. Ajuste só os rótulos que mudarem ("Salvar como receita" vira "Receita").
- [x] **Step 2: Rodar e ver falhar.** `cargo test -p toolbox-settings studio::`. Esperado: os testes novos falham.
- [x] **Step 3: Implementar.** Valores da prancha `UiMistura`, na base 1440×900:
  - **Barra de cima:**
    - linha de 936 px centrada, com borda inferior fina;
    - da esquerda para a direita: "Estúdio" (15 px, negrito), as abas `1 Favoritas`, `2 Texto`, `3 Dev`, `4 Dados` (e o conjunto aberto, sem número), espaço, `roda ↕ a–b de n` em mono 11 px `#5D636E` (só com mais de 14 itens), e "Buscar" com a tecla `Ctrl K`.
  - **Coluna de passos:**
    - cabeçalho "FLUXO" com as ações `Recomeçar R` e `Receita S`;
    - cada passo é uma linha com borda superior fina, número `01` em mono, nome e um resumo das opções à direita;
    - o passo selecionado tem a borda superior na cor de destaque, as opções recuadas 30 px, a ação `Voltar até aqui B` e um × com `Del`;
    - o espaço final tem borda tracejada: "03  clique no anel ou digite para buscar". Digitar sem foco abre a busca com a letra.
  - **Barra de baixo:** linha de 936 px com borda superior fina, com `Desfazer Ctrl Z` e `Ver diferenças D` à esquerda, e `Copiar e fechar Ctrl ⏎` e `Copiar Ctrl C` (primária) à direita.
  - Entrada e Resultado continuam cartões, mas com raio 10 e o fundo acima.
- [x] **Step 4: Rodar.** Os testes passam e os gates ficam verdes.
- [ ] **Step 5: Commit.** `git commit -m "feat(estudio): acabamento em linhas finas com atalhos à mostra"`

### Task 2: Roda girando com "Deslizar suave"

Cada degrau da roda desliza o anel uma casa pela elipse em 280 ms, com a ferramenta que sai encolhendo e a que entra crescendo.

**Files:**
- Modify: `apps/toolbox-settings/src/studio/ring.rs`, `apps/toolbox-settings/src/studio/mod.rs`
- Test: `apps/toolbox-settings/src/studio/ring.rs`, `apps/toolbox-settings/src/studio/mod.rs`

**Interfaces:**
- Consumes: `ring::{visible, wheel, slot_pos, Layout, SLOTS}`.
- Produces, em `ring.rs`:
  - `pub const SPIN_MS: f32 = 280.0;`
  - `pub fn ease_out(t: f32) -> f32`: a curva `cubic-bezier(.22,1,.36,1)` resolvida numericamente, com t limitado a [0,1];
  - `pub struct Spin { pub from: f32, pub to: f32, pub started: f64 }`, com `pub fn value(&self, now: f64) -> f32` (posição contínua do anel, em casas) e `pub fn done(&self, now: f64) -> bool`;
  - `pub fn slot_pos_f(layout: &Layout, slot: f32) -> Pos2`: posição para uma casa fracionária, interpolada **pelo ângulo da elipse**, não em linha reta;
  - `pub fn fade(slot: f32) -> f32`: 1 nas casas de 0 a 13; cai até 0 entre 13 e 14 e entre 0 e −1. O tamanho é `0.4 + 0.6·fade`.

- [x] **Step 1: Testes**
  - `ease_out_endpoints_and_monotonic`: 0 dá 0, 1 dá 1, e a curva é crescente em 100 amostras.
  - `spin_value_reaches_target_after_duration`.
  - `retarget_mid_spin_starts_from_current_value`: um segundo degrau a 100 ms parte de `value(now)`, sem pular, e o alvo vira `to + 1`.
  - `slot_pos_f_matches_integer_slots`: `slot_pos_f(l, 3.0) == slot_pos(l, 3)` com tolerância de 0,5 px.
  - `half_slot_stays_on_ellipse`: o ponto satisfaz a equação da elipse com tolerância de 1 %.
  - `fade_edges`.
  - Em `mod.rs`:
    - `wheel_starts_spin_and_requests_repaint`: depois do evento de roda, `repaint_delay` é zero.
    - `spin_finishes_and_goes_idle`: após 300 ms simulados sem eventos, `repaint_delay == Duration::MAX`.
    - `reduced_motion_spins_instantly`.
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar.**
  - `StudioApp` ganha `spin: Option<ring::Spin>`. A roda atualiza `ring_offset` como hoje e cria ou retoma a animação a partir do valor atual.
  - Ao desenhar, cada ferramenta visível e a que acabou de sair usam `slot_pos_f` e `fade`.
  - Clique e arraste continuam valendo só nas casas inteiras. Durante a animação, os retângulos usados nos testes são os da posição final.
  - Com movimento reduzido no tema, a animação não roda.
- [x] **Step 4: Rodar.** Os testes passam e os gates ficam verdes.
- [ ] **Step 5: Commit.** `git commit -m "feat(estudio): anel desliza suave a cada degrau da roda"`

### Task 3: Modo Simples ("Básico 1")

Um modo de uma ferramenta por vez, com a lista à esquerda e o antes/depois lado a lado. Ele é escolhido no topo e nas configurações.

**Files:**
- Modify: `crates/toolbox-core/src/studio/config.rs` (campo `mode`)
- Create: `apps/toolbox-settings/src/studio/simple.rs`
- Modify: `apps/toolbox-settings/src/studio/mod.rs` (troca de modo, `frame`, testes)
- Modify: `apps/toolbox-settings/src/studio_page.rs` (seletor "Estilo do Estúdio")
- Test: `crates/toolbox-core/src/studio/config.rs`, `apps/toolbox-settings/src/studio/mod.rs`, `apps/toolbox-settings/src/studio_page.rs`

**Interfaces:**
- Produces:
  - em `toolbox-core`: `pub enum StudioMode { Orbit, Simple }` (padrão `Orbit`; serde `"orbita"`/`"simples"`) e o campo `pub mode: StudioMode` em `StudioConfig`, com `#[serde(default, rename = "modo")]`. Ele só é gravado quando difere do padrão;
  - em `simple.rs`: `pub(crate) fn draw(app: &mut StudioApp, ui: &mut egui::Ui)` e `pub(crate) fn tools(cfg: &StudioConfig, opened_set: Option<&str>) -> Vec<(Option<Category>, ToolRef)>`. A lista traz o conjunto aberto primeiro e depois Texto, Dev e Dados, na ordem de `cfg.ordered`.

- [x] **Step 1: Testes**
  - No core:
    - `old_studio_toml_defaults_to_orbit`;
    - `mode_roundtrip_and_omitted_when_default`.
  - Em `mod.rs`:
    - `simple_mode_replaces_the_step` (escolher uma segunda ferramenta deixa a cadeia com 1 passo, o da nova);
    - `switching_mode_saves_studio_toml`;
    - `recipe_open_forces_orbit`;
    - `set_tools_come_first_in_simple_list`;
    - `slash_focuses_search_in_simple`;
    - `copy_and_close_in_simple`.
  - Em `studio_page.rs`: `studio_page_mode_selector_saves`.
- [x] **Step 2: Rodar e ver falhar.**
- [x] **Step 3: Implementar.** Valores da prancha `SimplesMistura`:
  - **Barra de cima:** linha de 900 px com "Estúdio", as abas `Simples` e `Órbita` (sublinhado na cor de destaque) e "Esc fecha" à direita. Clicar numa aba troca o modo e grava.
  - **Corpo:** 900×470.
    - **Esquerda, 200 px:** "Procurar" com a tecla `/`, títulos das categorias em maiúsculas na cor delas, e as ferramentas. A selecionada tem uma barra de 2 px na cor de destaque à esquerda e texto branco.
    - **Direita:** nome (18 px, negrito) e descrição, e as opções.
      - Opções de escolha viram texto com sublinhado na escolhida.
      - Interruptores continuam interruptores (reuse `view::options` quando servir).
      - Dois cartões lado a lado: "ANTES", com a Entrada editável, e "DEPOIS", com o Resultado ou a vista, com a borda na cor de destaque.
  - **Barra de baixo:** "Para encadear ferramentas, use a Órbita.", seguido de `Copiar e fechar Ctrl ⏎` e `Copiar Ctrl C`.
  - Sem anel, sem véu diferente: o véu e a abertura são os mesmos da Órbita.
  - Na página Estúdio das configurações, entra um seletor "Estilo do Estúdio: Órbita / Simples" que grava `modo`.
- [x] **Step 4: Rodar.** Os gates ficam verdes 3 vezes, no laço com pipefail e checagem de `FAILED`.
- [ ] **Step 5: Conferência manual (usuário).** Abrir pelo gesto, trocar Simples ↔ Órbita, girar a roda e usar os atalhos.
- [ ] **Step 6: Commit.** `git commit -m "feat(estudio): modo Simples com uma ferramenta por vez e antes/depois"`
