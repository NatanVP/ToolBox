# Fase 3: central de ferramentas

**Objetivo:** a rodinha vira um hub de ferramentas locais, inspirado no catálogo do Jellykit (`docs/research/06-ferramentas-referencias.md`; licença não identificada, então só inspiração, sem copiar código). As ferramentas agem direto no que o usuário selecionou (texto, arquivos no Dolphin, região da tela). Tudo roda na máquina; a IA só entra onde for pedida, pelo login ChatGPT já existente.

**Arquitetura:** cada ferramenta é uma `Action` do `toolbox-core`. As transformações são funções puras no core, testadas. A execução (ler a seleção, colar o resultado, portal de captura, arquivos) fica no `toolbox-linux` e no worker do daemon, sem bloquear o laço de input. O resultado aparece onde estava a seleção, ou em arquivo novo, nunca sobrescrevendo o original. Um aviso na bandeja diz o que foi feito. Os menus padrão são integrados pelo orquestrador no fim (Task 6), para os agentes não disputarem o mesmo arquivo.

**Divisão (paralela, uma worktree por agente):**

| Task | Agente | Worktree/branch |
|---|---|---|
| 1 | Claude | `ToolBox-wt/sel` · `f3/selecao-ia` |
| 2 | Claude 2 | `ToolBox-wt/txt` · `f3/texto-dev` |
| 3 | Codex | `ToolBox-wt/cap` · `f3/captura` |
| 4 | Codex 2 | `ToolBox-wt/arq` · `f3/arquivos` |
| 5 | Orquestrador | `main` |
| 6 | Orquestrador | `main` |

Revisão cruzada: o Codex revisa as Tasks 1 e 2; o Claude 2 revisa a 3; o Claude revisa a 4.

### Task 1: Seleção e IA no texto selecionado
Ler o texto selecionado e substituí-lo pelo resultado; ações de IA (corrigir, traduzir pt↔en, resumir, formal, informal, mais curto) sobre o motor do Smart Dictation.

**Files:**
- Create: `crates/toolbox-linux/src/selection.rs`
- Create: `apps/toolboxd/src/text_tools.rs`
- Modify: `crates/toolbox-core/src/action.rs`
- Modify: `crates/toolbox-core/src/rewrite.rs`
- Test: `crates/toolbox-core/src/rewrite.rs`

- [x] **Step 1: Leitura da seleção (primária do Wayland, com Ctrl+C de reserva) e substituição (clipboard + Ctrl+V, restaurando o clipboard anterior)**
- [x] **Step 2: Ações de IA no texto selecionado, com validações de fidelidade e fallback**
- [x] **Step 3: Commit** `git commit -m "feat(ferramentas): IA no texto selecionado"`

### Task 2: Ferramentas de texto e desenvolvimento sem IA
Transformações puras no core: maiúsculas/minúsculas/título, camelCase/snake_case/kebab-case, ordenar e deduplicar linhas, contar palavras e caracteres, formatar e minificar JSON, YAML↔JSON, Base64, URL encode/decode, hashes (SHA-256, SHA-1, MD5), UUID v4, timestamp↔data, gerador de senha e QR de texto/URL (imagem PNG).

**Files:**
- Create: `crates/toolbox-core/src/transform.rs`
- Modify: `crates/toolbox-core/src/action.rs`
- Test: `crates/toolbox-core/src/transform.rs`

- [x] **Step 1: Transformações puras com testes**
- [x] **Step 2: Ação `transform` integrada à seleção da Task 1**
- [x] **Step 3: Commit** `git commit -m "feat(ferramentas): texto e desenvolvimento sem IA"`

### Task 3: Captura de tela, OCR e conta-gotas
Captura de região e de tela pelo portal `org.freedesktop.portal.Screenshot`, sem permissões especiais. Conta-gotas por `PickColor` (HEX/RGB/HSL no clipboard). OCR de um recorte copia o texto. Backend do OCR: Tesseract se já estiver instalado; senão, visão pelo ChatGPT com consentimento explícito. Nada é instalado sem autorização do usuário.

**Files:**
- Create: `crates/toolbox-linux/src/capture.rs`
- Create: `crates/toolbox-linux/src/ocr.rs`
- Create: `crates/toolbox-linux/src/isolated.rs`
- Modify: `crates/toolbox-linux/src/file_tools.rs`
- Modify: `crates/toolbox-core/src/action.rs`
- Modify: `crates/toolbox-linux/src/lib.rs`
- Modify: `crates/toolbox-linux/Cargo.toml`
- Modify: `crates/toolbox-linux/src/rewrite/chatgpt.rs`
- Modify: `crates/toolbox-linux/src/rewrite/chatgpt/tests.rs`
- Modify: `apps/toolboxd/src/main.rs`
- Modify: `apps/toolboxd/src/worker.rs`
- Create: `apps/toolboxd/tests/capture_tools.rs`
- Create: `docs/research/14b-captura-validacao.md`
- Test: `crates/toolbox-linux/src/capture.rs`
- Test: `crates/toolbox-linux/src/ocr.rs`
- Test: `crates/toolbox-linux/src/isolated.rs`
- Test: `crates/toolbox-linux/src/rewrite/chatgpt/tests.rs`
- Test: `apps/toolboxd/tests/capture_tools.rs`

- [x] **Step 1: Captura e conta-gotas pelo portal**
- [x] **Step 2: OCR com backend escolhido pelo que existe**
- [x] **Step 3: Commit** `git commit -m "feat(ferramentas): captura, OCR e conta-gotas"`

### Task 4: Arquivos: imagens e PDF
Agem sobre os arquivos copiados (Ctrl+C no Dolphin gera `text/uri-list`). Imagens: converter (PNG/JPEG/WebP), comprimir, redimensionar, remover EXIF/GPS. PDF: juntar, dividir, girar. A saída é sempre um arquivo novo ao lado do original.

**Files:**
- Create: `crates/toolbox-core/src/files.rs`
- Create: `crates/toolbox-linux/src/file_tools.rs`
- Modify: `crates/toolbox-core/src/action.rs`
- Modify: `crates/toolbox-core/src/lib.rs`
- Modify: `crates/toolbox-linux/src/lib.rs`
- Modify: `crates/toolbox-linux/src/clipboard.rs`
- Modify: `crates/toolbox-linux/Cargo.toml`
- Modify: `Cargo.lock`
- Modify: `apps/toolboxd/src/main.rs`
- Modify: `apps/toolboxd/src/worker.rs`
- Modify: `apps/toolboxd/src/clip_ui.rs`
- Create: `apps/toolboxd/tests/file_tools.rs`
- Test: `crates/toolbox-core/src/files.rs`
- Test: `crates/toolbox-core/src/action.rs`
- Test: `crates/toolbox-linux/src/file_tools.rs`
- Test: `crates/toolbox-linux/src/clipboard.rs`
- Test: `apps/toolboxd/tests/file_tools.rs`

- [x] **Step 1: Leitura dos arquivos copiados e planejamento da saída (puro, testado)**
- [x] **Step 2: Imagens**
- [x] **Step 3: PDF**
- [x] **Step 4: Commit** `git commit -m "feat(ferramentas): imagens e PDF a partir do Dolphin"`

### Task 5 [ANÁLISE]: Memória do daemon
O pico de 152 MB visto em 2026-12-03 contra a meta de 50–100 MB: medir em repouso e em uso (menu, clipboard, ditado com ChatGPT), achar a causa e corrigir.

**Files:**
- Modify: `docs/research/10-fase1-validacao.md`

- [x] **Step 1: Medição e causa**
- [x] **Step 2: Commit** `git commit -m "perf(daemon): memória em repouso e em uso"`

### Task 6: Integração dos menus e documentação
Submenus "Texto com IA", "Ferramentas de texto", "Captura" e "Arquivos" no menu padrão e no config do usuário (com backup); README e roteiro de validação da Fase 3.

**Files:**
- Modify: `crates/toolbox-core/src/config.rs`
- Modify: `apps/toolboxd/src/default_config.toml`
- Modify: `README.md`
- Create: `docs/research/14-fase3-validacao.md`

- [x] **Step 1: Menus e config do usuário**
- [x] **Step 2: Commit** `git commit -m "feat(menu): central de ferramentas da Fase 3"`
