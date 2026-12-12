# Seletor radial e retentativa de troca de monitor

### Task 1: Recuperar a saída da janela maximizada

Integrar o pedido do gesto com a ativação do seletor radial e recuperar uma janela recém-ativada que volte à saída antiga.

**Files:**
- Modify: `crates/toolbox-linux/src/kwin.rs`
- Modify: `crates/toolbox-linux/src/kwin_script.js`
- Test: `crates/toolbox-linux/src/kwin.rs`

- [x] **Step 1: Resolver a integração e compilar**  
  Manter o estado do gesto e as consultas autenticadas da Task 12 na mesma ponte.
- [x] **Step 2: Reproduzir o retorno no KWin virtual**  
  Exercitar a ativação radial de uma janela maximizada e provocar a volta à saída anterior durante a confirmação.
- [x] **Step 3: Reutilizar a retentativa com o alvo da seleção**  
  Armar antes da ativação, consumir somente para a janela escolhida e manter a mudança direta para uma janela já ativa.
- [x] **Step 4: Verificar os testes e gates**  
  O teste isolado passou com duas saídas de 1024×768 e de 1920×1080. As três rodadas dos gates deram `exit=0`, com 1707 testes passando por rodada.
- [x] **Step 5: Commit do orquestrador**  
  `git commit -m "fix(kwin): refaz a troca de monitor na seleção radial"` (entrou no mesmo commit da correção do clique no Alt+Tab)
