# Fase 5 — movimento por tema, tema por gaveta, ícones e configurações novas

Cada tema ganha quatro versões de animação (A–D), com seis momentos cada: abrir, foco, seleção, fechar, loop com o menu aberto e pílula. Uma gaveta pode ter tema próprio, e a troca entre temas é uma fusão. Os ícones passam a ser desenhados pelo ToolBox, com o tratamento de cada tema e uma animação de foco. A janela de configurações é refeita no visual da Paleta de comandos.

A especificação visual aprovada está em `docs/research/fase5-canvas/`: leia o README antes de qualquer task. O canvas é (protótipo interno).

Regras da fase:
- Gates sob `systemd-run --user --scope -p MemoryMax=2G -p MemorySwapMax=0`, com `CARGO_BUILD_JOBS=1` se faltar memória.
- Só se desenha com o menu, uma pílula ou uma janela visível. O loop e as animações de foco usam frame callbacks enquanto o menu está aberto e param no quadro em que ele fecha.
- O primeiro quadro não pode piorar mais que 2 ms no p50 em nenhum tema. O loop mede a CPU com o menu aberto e registra o resultado.
- "Reduzir movimento" do KDE (`AnimationDurationFactor = 0` em `kdeglobals`, só leitura) e a intensidade "Sem" desligam tudo.
- O mouse nunca fica preso: a animação de fechar é só visual, e a entrada é solta na hora.

### Task 1: Movimento por momento no modelo de tema
Em `toolbox-core`, o tema descreve as quatro versões, cada uma com seis momentos, e quais momentos estão escolhidos. A validação proíbe misturar versões de temas diferentes.

**Files:**
- Modify: `crates/toolbox-core/src/theme.rs`
- Modify: `crates/toolbox-core/src/config.rs`
- Test: `crates/toolbox-core/src/theme.rs`

- [x] **Step 1: Testes que falham**
  - O tema lê quatro versões (`[[motion.variant]]`, com nome e os seis momentos).
  - `motion.pack = "c"` escolhe tudo de uma vez.
  - `motion.open = "a"` e os outros momentos trocam um a um, só entre as versões do próprio tema.
  - Um tema do usuário com `base` herda as versões da origem e não pode trazer versões de outro tema.
- [x] **Step 2: Tipos**
  - Enums de abrir, fechar, foco, seleção, loop e pílula, com todos os movimentos de `anim.py` (`OPEN`, `CLOSE`, `FOCUS`, `SELECT`, `PILLIN`, `L`), mais o estilo das barras da pílula.
  - Cada momento leva parâmetros: duração, atraso entre itens, curva e "onda" na seleção.
- [x] **Step 3: Intensidade e loop no `config.toml`**
  - Intensidade global: `sem`, `sutil`, `medio` (padrão) ou `exagerado`, com a sobrescrita por tema.
  - `motion_loop = true`.
  - Escalas de duração: 0, 0,55, 1 e 1,7.
- [x] **Step 4: Gates e commit**
  `git commit -m "feat(tema): quatro versões de animação por tema, com seis momentos cada"`

### Task 2: Onde vale cada tema
O `config.toml` passa a aceitar tema por gaveta, destaque por item, tema por botão do mouse e tema da janela do histórico. A ordem de quem vence é gaveta, depois botão, depois o tema geral; o destaque do item muda só ele, por cima do tema em que está.

**Files:**
- Modify: `crates/toolbox-core/src/menu.rs`
- Modify: `crates/toolbox-core/src/config.rs`
- Test: `crates/toolbox-core/src/menu.rs`

- [x] **Step 1: Testes que falham**
  - Uma gaveta com `theme` vale para as subgavetas dela.
  - Uma subgaveta com tema próprio vence a gaveta de cima.
  - O botão vence o tema geral.
  - A gaveta vence o botão.
  - `highlight` (cor, forma, ícone) muda só o item.
- [x] **Step 2: Campos e função de resolução**
  - `theme` na gaveta.
  - `highlight = { color, shape }` no item.
  - `[buttons.*] theme`.
  - `clipboard.theme` e `settings.window_theme` (padrão `comando`).
  - Uma função pura `effective_theme(path, button)`.
- [x] **Step 3: Gavetas sem limite de profundidade**
  - Testes de gaveta dentro de gaveta em 5 níveis.
  - O limite de 8 itens vale para cada nível.
- [x] **Step 4: Gates e commit**
  `git commit -m "feat(menu): tema por gaveta, por botão e por janela, e destaque por item"`

### Task 3: Linha do tempo de animação no desenho
O `toolbox-radial` ganha uma linha do tempo por momento e implementa todas as aberturas e fechamentos de `anim.py`. O fechamento passa a ser animado.

**Files:**
- Modify: `crates/toolbox-radial/src/skin.rs`
- Modify: `crates/toolbox-radial/src/lib.rs`
- Modify: `crates/toolbox-linux/src/overlay.rs`

- [x] **Step 1: Quadros-chave**
  - Estrutura de quadros-chave com transformações por alvo: menu, anel, item em volta do centro, item no lugar e centro.
  - Opacidade, desfoque aproximado, recorte (íris, varredura, cortina) e brilho.
  - Curvas: bezier e `steps`.
- [x] **Step 2: Movimentos de abrir e fechar**
  - Todos os movimentos de abrir e fechar de `anim.py`.
  - Teste de pixel por movimento, no meio e no fim.
- [x] **Step 3: Fechar animado no overlay**
  - Ao soltar o botão, a ação roda e a entrada é solta na hora. A superfície continua só até a animação de fechar acabar.
- [x] **Step 4: Medir o primeiro quadro e o p50/p99 em todos os temas**
- [x] **Step 5: Gates e commit**
  `git commit -m "feat(tema): aberturas e fechamentos animados de cada versão"`

### Task 4: Foco, seleção, loop e pílula animados
O item em foco, a seleção, o loop com o menu aberto e a entrada da pílula seguem a versão escolhida.

**Files:**
- Modify: `crates/toolbox-radial/src/skin.rs`
- Modify: `crates/toolbox-linux/src/overlay.rs`

- [x] **Step 1: Movimentos**
  - Todos os de foco, seleção (com a onda opcional) e loop.
  - Todas as entradas da pílula e os estilos de barras de `anim.py`.
- [x] **Step 2: Frame callbacks**
  - Só enquanto algo anima.
  - O loop para no quadro em que o menu fecha.
  - Sem loop e com a intensidade "Sem", nenhum quadro extra.
- [x] **Step 3: "Reduzir movimento"**
  - Ler `AnimationDurationFactor` do `kdeglobals` a cada recarga.
  - Testar com um arquivo de exemplo.
- [x] **Step 4: Medir a CPU com o menu aberto, parado, por 10 s em cada tema e registrar no plano**
- [x] **Step 5: Gates e commit**
  `git commit -m "feat(tema): foco, seleção, loop e pílula animados por versão"`

### Task 5: As 44 versões nos temas prontos
Os 11 TOMLs recebem as quatro versões cada, traduzidas de `anim.py`, com o pacote de fábrica escolhido pelo usuário.

**Files:**
- Modify: `crates/toolbox-radial/themes/*.toml`
- Modify: `crates/toolbox-core/src/theme.rs`
- Test: `crates/toolbox-radial/src/lib.rs`

- [x] **Step 1: Traduzir `V` de `anim.py` para `[[motion.variant]]` em cada tema, incluindo o "toolbox" padrão**
- [x] **Step 2: Pacotes de fábrica**
  - ToolBox d; Jellykit c; Comando d; Fósforo d.
  - Bauhaus a; Arcade d; Memphis d; Cyberpunk a.
  - Blocos b; Bege a; Noturno b.
- [x] **Step 3: Testes**
  - Todo tema tem as quatro versões válidas.
  - O pacote de fábrica bate com a tabela.
  - O tema padrão continua idêntico no quadro parado.
- [x] **Step 4: Gates e commit**
  `git commit -m "feat(tema): as 44 versões de animação nos temas prontos"`

### Task 6: Fusão ao entrar numa gaveta com outro tema
Ao entrar numa gaveta com tema diferente, as cores se fundem e as formas antigas se dissolvem enquanto as novas aparecem, em ~300 ms. Ao voltar, acontece o mesmo ao contrário. Pílulas abertas dali usam o tema da gaveta.

**Files:**
- Modify: `crates/toolbox-linux/src/overlay.rs`
- Modify: `crates/toolbox-radial/src/lib.rs`
- Modify: `apps/toolboxd/src/main.rs`

- [x] **Step 1: Teste de pixel da mistura no meio da fusão (cor intermediária do fundo, os dois conjuntos de itens com meia opacidade)**
- [x] **Step 2: Tema efetivo**
  - O overlay resolve o tema efetivo (Task 2) a cada mudança de nível.
  - A fusão segue os tempos de `fusion_board` em `boards2.py`.
- [x] **Step 3: Pílula e destaque**
  - A pílula do ditado e as outras usam o tema da gaveta em que a ação foi escolhida.
  - O botão usa o tema dele.
  - O destaque por item é desenhado.
- [x] **Step 4: Gates e commit**
  `git commit -m "feat(menu): fusão de temas ao entrar e sair de uma gaveta"`

### Task 7: Ícones próprios com o tratamento de cada tema
O ToolBox passa a desenhar os ícones das ações a partir das definições aprovadas em `icons.py`, com o tratamento de cada tema. Apps continuam com o ícone do sistema.

**Files:**
- Create: `crates/toolbox-radial/src/glyphs.rs`
- Modify: `crates/toolbox-radial/src/lib.rs`
- Modify: `crates/toolbox-core/src/theme.rs`
- Modify: `crates/toolbox-linux/src/icons.rs`

- [x] **Step 1: As definições de `icons.py` em Rust (linha, polilinha, retângulo, círculo, arco, polígono e caminho, em grade 24, com partes nomeadas)**
- [x] **Step 2: Tratamentos de `boards2.py`**
  - Traço com espessura e ponta.
  - Duotone.
  - Pixel em grade (16, 14 ou 20).
  - Sombra dura.
  - Brilho.
  - Separação cromática.
  - Volume.
  - Ladrilho de fundo.
  - Tudo escolhido pelo tema em `[icons]`.
- [x] **Step 3: Refazer "Texto com IA" à mão em pixel para Fósforo, Arcade e Bege (16 e 20 px)**
  - Mostrar ao orquestrador um PNG de cada antes do commit.
- [x] **Step 4: Fallback**
  - Uma ação sem desenho próprio usa o nome de ícone do sistema, como hoje.
  - Ícone de app sempre vem do sistema.
- [x] **Step 5: Testes de pixel por tratamento e gates**
  `git commit -m "feat(icones): ícones próprios das ações, com o estilo de cada tema"`

### Task 8: Ícones animados no foco
Ao ganhar foco, o ícone faz um ciclo curto da sua ação: a lixeira abre, o microfone pulsa, o relógio gira. Nos temas em pixel, o ciclo anda em passos.

**Files:**
- Modify: `crates/toolbox-radial/src/glyphs.rs`
- Modify: `crates/toolbox-radial/src/skin.rs`

- [x] **Step 1: Os ciclos de `ICON_CSS` por parte, com a duração escalada pela intensidade e uma vez por foco**
- [x] **Step 2: Teste de pixel no meio do ciclo de três ações**
- [x] **Step 3: Gates e commit**
  `git commit -m "feat(icones): ícone faz um ciclo curto ao ganhar foco"`

### Task 9: Configurações — visual novo e página de temas
A janela é refeita no visual da Paleta de comandos, que pode ser trocado. A página de temas segue `configuracoes.dc.html`.

**Files:**
- Modify: `apps/toolbox-settings/src/main.rs`
- Create: `apps/toolbox-settings/src/theme_page.rs`
- Create: `apps/toolbox-settings/src/preview.rs`
- Modify: `apps/toolboxd/src/ipc.rs`

- [x] **Step 1: Visual da janela**
  - Barra lateral com busca e as seções Temas, Menu, Onde vale cada tema e Animação e geral.
  - Visual da janela vindo de `settings.window_theme`.
- [x] **Step 2: Galeria dos 11 temas e dos temas do usuário, com miniatura**
- [x] **Step 3: Prévia grande animada**
  - Desenhada pelo `toolbox-radial` de verdade, a cada quadro, só com a janela visível.
  - Botões "Repetir abertura", "Ver seleção" e "Ver fechamento".
- [x] **Step 4: Modos de edição**
  - Simples: cor principal, fundo, forma, fonte, o pacote A–D, os seis momentos (só as versões do tema) e a intensidade do tema.
  - Avançado: todos os tokens, agrupados.
- [x] **Step 5: "Testar na tela"**
  - Novo comando da IPC: abre o menu real com o tema em edição por 5 s, sem executar ações.
  - Testes da IPC.
- [x] **Step 6: Gates e commit**
  `git commit -m "feat(config): janela nova e página de temas com prévia animada"`

### Task 10: Configurações — editor do menu
O editor do menu é refeito como no protótipo: abas Radial e Lista, catálogo de ações por categoria com busca, gavetas aninhadas, inspetor, desfazer e salvar.

**Files:**
- Create: `apps/toolbox-settings/src/menu_page.rs`
- Modify: `apps/toolbox-settings/src/main.rs`
- Modify: `apps/toolbox-settings/src/storage.rs`

- [x] **Step 1: Navegação e abas**
  - Caminho no topo ("Menu principal › Editar › …"), sem limite de profundidade.
  - Contador "X de 8 vagas".
  - Aba Radial: vagas clicáveis, vagas livres, o centro com "voltar".
  - Aba Lista: cartões com subir, descer e arrastar.
- [x] **Step 2: Catálogo**
  - Categorias Texto, Captura, Ditado, IA, Apps e atalhos, Sistema e Gavetas.
  - Cada ação mostra ícone, frase e exemplo, e tem "Adicionar".
  - O botão fica desligado quando o nível está cheio.
- [x] **Step 3: Inspetor**
  - Nome, ícone (seletor com busca em português), descrição, "o que faz".
  - Tema da gaveta ("Herdar (X)" ou um tema), destaque do item, "Abrir gaveta".
  - "Tirar do menu", com confirmação se for gaveta com itens.
- [x] **Step 4: Desfazer, refazer e salvar**
  - Pilha de desfazer e refazer.
  - Rodapé com o número de alterações.
  - "Salvar" grava de forma atômica e validada, com backup, e recarrega o daemon.
- [x] **Step 5: Testes da lógica e gates**
  - Testes de adicionar, mover, aninhar, desfazer e refazer, sem interface.
  `git commit -m "feat(config): editor do menu com catálogo, gavetas aninhadas e desfazer"`

### Task 11: Configurações — onde vale cada tema, animação e geral, exportar
As duas últimas páginas do protótipo, mais exportar e importar a configuração inteira.

**Files:**
- Create: `apps/toolbox-settings/src/where_page.rs`
- Modify: `apps/toolbox-settings/src/main.rs`
- Modify: `apps/toolbox-settings/src/storage.rs`

- [x] **Step 1: Onde vale cada tema**
  - Tema geral, cada botão, histórico e a própria janela.
  - Lista das gavetas com o tema efetivo de cada uma ("herdado" quando for).
- [x] **Step 2: Animação e geral**
  - Intensidade global.
  - Chaves: loop com o menu aberto, respeitar "reduzir movimento" e mostrar descrições.
- [x] **Step 3: Exportar e importar**
  - Exportar gera um `.toml` com a configuração e os temas do usuário.
  - Importar valida antes, faz backup e recusa arquivo inválido com a mensagem do erro.
  - Testes de ida e volta.
- [x] **Step 4: Gates e commit**
  `git commit -m "feat(config): onde vale cada tema, intensidade, exportar e importar"`
