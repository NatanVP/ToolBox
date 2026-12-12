# Indicador visual de IA trabalhando

O usuário não sabe quando a IA está processando: hoje só a dica da bandeja muda. Escolha dele (2026-12-03): **pílula perto do cursor**, com animação e o nome da ação, mais o ícone da bandeja.

### Task 1: Pílula de "processando"
Uma pílula pequena (spinner + "Corrigindo…") aparece onde o item do menu foi escolhido enquanto a IA ou uma ferramenta lenta trabalha, e some quando termina; a bandeja troca de ícone no mesmo período.

**Files:**
- Modify: `crates/toolbox-linux/src/overlay.rs`
- Modify: `crates/toolbox-linux/src/tray.rs`
- Modify: `crates/toolbox-radial/src/lib.rs`
- Modify: `apps/toolboxd/src/text_tools.rs`
- Modify: `apps/toolboxd/src/dictation.rs`
- Modify: `apps/toolboxd/src/main.rs`
- Modify: `apps/toolboxd/src/worker.rs`
- Modify: `crates/toolbox-linux/src/capture.rs`
- Create: `apps/toolboxd/src/activity.rs`
- Create: `crates/toolbox-linux/examples/pill_live.rs`
- Test: `crates/toolbox-radial/src/lib.rs`
- Test: `crates/toolbox-linux/src/overlay.rs`

Requisitos:
- Superfície layer-shell própria e pequena (não a de tela cheia do menu): `Layer::Overlay`, região de entrada vazia (cliques passam), sem teclado, na saída onde o menu foi usado.
- Posição: o ponto onde o item foi escolhido (último cursor da sessão), deslocado ~24 px para baixo e para a direita, sempre dentro da tela (mesma ideia do `fit_center`). Sem posição conhecida (ditado pelo botão, `ctl`): centro de baixo da última saída usada, acima do painel.
- Desenho com tiny-skia no estilo do menu radial: fundo escuro translúcido arredondado, arco girando e o rótulo com `draw_text`. Escala fracionária como no menu.
- Animação só por frame callback enquanto visível. Prazo duro de 90 s: some sozinha. Nada roda com a pílula fechada.
- Aparece só se a operação passar de 150 ms (sem piscar nas transformações rápidas).
- Rótulos fixos, nunca conteúdo: "Corrigindo…", "Traduzindo…", "Resumindo…", "Reescrevendo…" (formal, informal, mais curto, custom), "Reescrevendo ditado…", "Lendo texto…" (OCR), "Processando arquivos…" (imagens e PDF).
- Fecha em todo desfecho: sucesso, erro, recusa, cancelamento e pânico (guarda com Drop).
- Bandeja: ícone `process-working` (ou equivalente do tema Breeze) e dica com o rótulo enquanto houver trabalho.

- [x] **Step 1: Desenho e posição da pílula (puro, testado)**
- [x] **Step 2: Superfície no overlay, ligação ao daemon e bandeja**
- [x] **Step 3: Commit** `git commit -m "feat(overlay): pílula de processamento da IA perto do cursor"`

Pendências da revisão (médias, raras): a bandeja não tem prazo próprio de 90 s se uma guarda ficar presa; a posição e a saída não são guardadas por trabalho, então um trabalho antigo pode aparecer no ponto da escolha mais recente.
