# Alt+Tab pelo mouse e confirmação por clique no seletor

### Task 1: Trazer janela escolhida por clique

Autorizar a mudança de monitor mesmo quando o seletor do KDE confirma a janela antes da soltura do botão lateral.

**Files:**
- Modify: `apps/toolboxd/src/logic.rs`
- Modify: `apps/toolboxd/src/main.rs`
- Modify: `crates/toolbox-linux/src/keyboard.rs`
- Modify: `crates/toolbox-linux/src/kwin.rs`
- Modify: `crates/toolbox-linux/src/kwin_script.js`
- Modify: `crates/toolbox-linux/Cargo.toml`
- Modify: `Cargo.lock`
- Test: `apps/toolboxd/src/logic.rs`
- Test: `crates/toolbox-linux/src/kwin.rs`

- [x] **Step 1: Localizar a falha no KWin 6.8.3 com duas saídas**  
  O clique na miniatura ativou a janela 579 ms antes de armar o pedido. A soltura simples ativou a janela em 0,5 ms depois de armar o pedido.
- [x] **Step 2: Ver falhar com o seletor real**  
  Confirmar o foco e a saída da janela maximizada depois de clicar na miniatura e soltar o botão.
- [x] **Step 3: Cobrir o gesto inteiro com um só pedido**  
  Armar no início do atalho, consumir uma vez, cancelar em interrupções e preservar o prazo curto de ativação na soltura.
- [x] **Step 4: Verificar a correção e os gates**  
  Repetir com clique, confirmação pelo Alt e sem pedido no KWin virtual. As duas saídas foram testadas em 1024×768 e 1920×1080. As três rodadas dos gates deram `exit=0` com 1686 testes passando por rodada.
- [x] **Step 5: Commit do orquestrador**  
  `git commit -m "fix(kwin): traz a janela escolhida por clique no Alt+Tab"`
