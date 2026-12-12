# Smart Dictation: ditado natural em pt-BR

**Objetivo:** o usuário fala naturalmente e recebe o texto que teria digitado: pontuação reconstruída, listas quando há enumeração, parágrafos quando muda o assunto, autocorreções resolvidas e jeito de falar preservado. Comportamento de referência: Smart Formatting e Backtrack do Wispr Flow, otimizado para pt-BR.

**Arquitetura:** regras determinísticas em Rust antes e depois da IA (comandos falados, normalização, validações de fidelidade e formato), com UMA chamada semântica (ChatGPT via SIWC; outros provedores continuam valendo). Toda falha devolve a transcrição original.

## Diagnóstico (2026-12-03)

| Problema | Causa | Onde |
|---|---|---|
| Excesso de pontos finais, frases picadas | O Handy usa Parakeet com `long_form_chunking`: corta o áudio nas pausas e cada pedaço sai com maiúscula e ponto | Reconhecimento (Handy) |
| Nada vira lista ou parágrafo | A instrução do modo `corrigido` diz "Não mude a ordem das ideias. Devolva **um parágrafo** de tamanho parecido com o original" | `crates/toolbox-core/src/rewrite.rs:37-40` |
| Pontuação do ASR aceita como verdade | O prompt base só diz "corrija pontuação"; não avisa que os pontos vêm de pausas e não são confiáveis | `rewrite.rs:188` |
| Correção rasa | O modelo é escolhido sozinho, com preferência por nano, o mais fraco para reestruturar | `crates/toolbox-linux/src/rewrite/chatgpt.rs` |
| Listas viram uma linha no terminal | É de propósito (um Enter colado executa); em apps comuns as quebras passam | `rewrite.rs:338` |

### Task 1: Diagnóstico e plano
Registrar as causas e o plano.

**Files:**
- Create: `docs/superpowers/plans/2026-12-03-smart-dictation.md`

- [x] **Step 1: Diagnóstico do pipeline**
- [x] **Step 2: Commit** `git commit -m "docs: plano do Smart Dictation"`

### Task 2 [ANÁLISE]: Pesquisa das referências
Licenças e técnicas de OpenWispr, OpenWhisper, OpenWhispr, VoiceInk, Voquill, Diction, Sayso, Umless, Tidia, LanguageTool, respunct, punct_restore, bibliotecas de prompts, freeflow e humanizer.

**Files:**
- Create: `docs/research/13a-smart-dictation-refs.md`
- Create: `docs/research/13b-smart-dictation-refs.md`

- [x] **Step 1: Pesquisa (Codex e Codex 2)**
- [x] **Step 2: Commit** `git commit -m "docs: pesquisa de referências do Smart Dictation"`

### Task 3: Corpus pt-BR e avaliador
Corpus de transcrições reais do dia a dia e um avaliador que roda modos e modelos no provedor real, para medir antes e depois.

**Files:**
- Create: `crates/toolbox-core/tests/data/smart-dictation-ptbr.toml`
- Create: `apps/toolboxd/src/eval.rs`
- Modify: `apps/toolboxd/src/main.rs`

- [x] **Step 1: Corpus com checagens automáticas por caso**
- [x] **Step 2: `toolboxd eval-dictation` com relatório**
- [x] **Step 3: Linha de base (modo atual)**
- [x] **Step 4: Commit** `git commit -m "test(ditado): corpus pt-BR e avaliador do Smart Dictation"` (feito junto do commit da Task 4, 3890b22)

### Task 4: Pipeline híbrido e modos
Camada determinística, prompt do modo Natural e novos modos.

**Files:**
- Create: `crates/toolbox-core/src/smart.rs`
- Modify: `crates/toolbox-core/src/rewrite.rs`
- Modify: `crates/toolbox-core/src/dictation.rs`
- Modify: `apps/toolboxd/src/default_config.toml`

- [x] **Step 1: Pré-processamento determinístico**
- [x] **Step 2: Prompt Natural com exemplos pt-BR**
- [x] **Step 3: Modos raw, clean, natural (padrão), profissional, conciso, custom, prompt**
- [x] **Step 4: Validações pós-IA**
- [x] **Step 5: Commit** `git commit -m "feat(ditado): Smart Dictation natural em pt-BR"`

### Task 5: Comparação, modelo e documentação
Rodar o avaliador em todas as variantes, escolher o modelo padrão e documentar os resultados e os limites.

**Files:**
- Create: `docs/research/13-smart-dictation.md`
- Modify: `README.md`

- [x] **Step 1: Comparação e escolha do modelo**
- [x] **Step 2: Commit** `git commit -m "docs: resultados do Smart Dictation"`
