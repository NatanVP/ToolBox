# Pendências da Fase 3 — plano

Fecha as limitações conhecidas que ficaram depois da integração da Fase 3. Cada task roda numa worktree própria, com os gates sob `systemd-run --user --scope -p MemoryMax=2G -p MemorySwapMax=0`, e só o orquestrador faz commit.

### Task 1: Miniaturas do histórico decodificadas fora do daemon
As miniaturas PNG do histórico do clipboard deixam de ser decodificadas dentro do `toolboxd` e passam pelo auxiliar isolado (`isolated.rs`), como as conversões de imagem.

**Files:**
- Modify: `crates/toolbox-linux/src/clip_window.rs`
- Modify: `crates/toolbox-linux/src/isolated.rs`
- Test: `crates/toolbox-linux/src/clip_window.rs`

- [x] **Step 1: Teste que falha: `make_thumb` não decodifica no processo do daemon**
- [x] **Step 2: Operação de miniatura no auxiliar (limites de RLIMIT_AS, CPU, pixels e bytes), resposta RGBA reduzida**
- [x] **Step 3: `clip_window` pede as miniaturas ao auxiliar, fora da thread de desenho, com falha silenciosa (sem miniatura)**
- [x] **Step 4: Gates e commit**
  `git commit -m "fix(clipboard): miniaturas do histórico decodificadas no auxiliar isolado"`

### Task 2: Seleção nova não é apagada pela limpeza do PRIMARY; prazo da bandeja; pílula por tarefa
A limpeza do PRIMARY depois de colar só age se o PRIMARY ainda for nosso; o ícone da bandeja ganha o mesmo prazo de 90 s da pílula; a pílula guarda a posição de cada tarefa.

**Files:**
- Modify: `crates/toolbox-linux/src/selection.rs`
- Modify: `crates/toolbox-linux/src/clipboard.rs`
- Modify: `apps/toolboxd/src/activity.rs`
- Modify: `crates/toolbox-linux/src/overlay.rs`

- [x] **Step 1: Teste que falha: seleção feita logo depois de colar sobrevive**
- [x] **Step 2: `clear_primary` só limpa se a oferta atual do PRIMARY é a nossa (`OWN_MIME`/contador)**
- [x] **Step 3: Prazo de 90 s no ícone da bandeja e posição da pílula por tarefa, com testes**
- [x] **Step 4: Gates e commit**
  `git commit -m "fix(selecao): PRIMARY só é limpo se ainda for nosso; bandeja com prazo; pílula por tarefa"`

### Task 3: Fuso relido, arquivo temporário do portal apagado, OCR em português
O fuso horário passa a valer sem reiniciar o daemon; o PNG temporário da captura pelo portal é apagado depois de lido; o OCR em `auto` usa `por`+`eng` quando instalados.

**Files:**
- Modify: `crates/toolbox-linux/src/localtime.rs`
- Modify: `crates/toolbox-linux/src/capture.rs`
- Modify: `crates/toolbox-linux/src/ocr.rs`

- [x] **Step 1: Teste que falha: troca de fuso percebida sem reiniciar**
- [x] **Step 2: Fuso relido quando `/etc/localtime` ou `TZ` mudam, sem `setenv` em processo com threads**
- [x] **Step 3: Apagar o temporário do portal só quando ele está numa pasta temporária, nunca nas Imagens do usuário**
- [x] **Step 4: OCR `auto` prefere `por+eng` entre os idiomas instalados, com teste**
- [x] **Step 5: Gates e commit**
  `git commit -m "fix(fase3): fuso relido, temporário do portal apagado e OCR em por+eng"`

### Task 5: Pílula "Gravando…" do ToolBox no ditado, no lugar do aviso do Handy
Enquanto o botão do ditado está pressionado, a pílula do ToolBox mostra "Gravando…"; depois disso o aviso do próprio Handy é desligado (`overlay_style` = `none`; o `overlay_position` = `none` foi aposentado no Handy).

**Files:**
- Modify: `apps/toolboxd/src/activity.rs`
- Modify: `apps/toolboxd/src/dictation.rs`
- Modify: `apps/toolboxd/src/worker.rs`

- [x] **Step 1: Teste que falha: LONG_START do ditado liga a pílula "Gravando…" e LONG_END a troca pelo estado seguinte**
- [x] **Step 2: Implementação sem timer periódico, com prazo máximo**
- [x] **Step 3: Desligar o aviso do Handy (com o Handy fechado, backup do arquivo)**
- [x] **Step 4: Gates e commit**
  `git commit -m "feat(ditado): pílula Gravando do ToolBox no lugar do aviso do Handy"`

### Task 4: Fechar a Fase 3
Worktrees antigas removidas, HANDOFF e memória com o estado final, reinstalação e `toolboxd doctor`.

**Files:**
- Modify: `HANDOFF-fase3.md`

- [x] **Step 1: Remover as worktrees `../ToolBox-wt/{sel,txt,arq,cap}` (já integradas)**
- [x] **Step 2: Integrar as Tasks 1–3, reinstalar, doctor**
- [x] **Step 3: HANDOFF e memória atualizados**
- [x] **Step 4: Commit**
  `git commit -m "docs(fase3): fechamento da Fase 3 e pendências resolvidas"`
