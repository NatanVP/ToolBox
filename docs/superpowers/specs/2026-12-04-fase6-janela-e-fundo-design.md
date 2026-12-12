# Fase 6 — janela de configurações com cara própria, fundo do menu e velocidade

Protótipo aprovado: (protótipo interno) (três telas: Temas, Menu, Animação e geral).

## Por quê

O usuário gostou das animações da Fase 5, mas reclamou de três coisas:

- A janela de configurações parece beta: usa os controles prontos do egui (listas que abrem, caixinhas, botões sem estilo) e não tem um estilo definido.
- O fundo do menu radial é sempre um disco ou um painel cheio. Ele quer poder deixar só uma rosquinha atrás das pílulas, ou só as pílulas, mantendo a animação de fundo (as estrelas do Arcade) sem o fundo preto.
- As animações estão rápidas demais ("frenéticas"). Ele quer ajustar a velocidade, separada da intensidade.

Há também um defeito: não dá para apagar um tema que ele mesmo criou.

## Objetivos

1. **Fundo do menu**, com três modos:
   - **Disco completo:** o de hoje, com disco, ou quadrado sob o painel.
   - **Anel:** só uma faixa em volta do círculo das pílulas; o centro e a borda ficam transparentes.
   - **Só pílulas:** sem fundo nenhum.

   O loop com o menu aberto (estrelas, chuva, radar…) continua igual nos três modos. Em "Só pílulas", ele aparece direto sobre a área de trabalho.

   Cada modo tem **4 versões criativas por tema**, todas no app para a pessoa escolher (pedido do usuário: "cada um tem uma estilização com base no tema… faz os 4, coloca dentro do aplicativo"). São 11 temas × 3 modos × 4 versões = 132 desenhos. A versão A do Disco é o fundo de hoje. Os conceitos estão em "Catálogo de fundos", no fim deste documento. Na página Temas, abaixo de "Fundo do menu", aparecem os 4 cartões de versão do modo escolhido, como os do pacote de animação.
2. **Velocidade da animação**, de 0,25× a 1,5×, separada da intensidade. A velocidade muda o tempo da animação; a intensidade muda o quanto ela se mexe (quanto pula, gira, treme). Vale para abrir, foco, seleção, fechar, loop, pílula de gravação, fusão entre temas e o ciclo de foco dos ícones.
3. **Apagar tema próprio**:
   - uma lixeira no cartão do tema do usuário, na galeria;
   - uma confirmação, que avisa: "Gavetas que usam este tema voltam ao tema geral. Dá para desfazer até salvar.";
   - o tema só é apagado ao salvar.
4. **Janela redesenhada**, com controles próprios do ToolBox no lugar dos do egui:
   - botões segmentados, chaves liga/desliga e cartões com miniatura;
   - busca no topo (Ctrl K);
   - barra lateral com ícones e um marcador do que falta salvar;
   - barra fixa embaixo com "Desfazer" e "Salvar", e o número de alterações pendentes.
5. **Três páginas.** A página "Onde vale cada tema" deixa de existir:
   - **Temas:**
     - galeria em cartões com miniatura e filtros Todos, Escuros, Claros e Meus;
     - prévia sobre uma "área de trabalho" falsa, para o transparente aparecer;
     - fundo do menu, animação de fundo, velocidade, intensidade;
     - pacote A–D em cartões com o nome de cada animação, e "Personalizar por momento".
   - **Menu:**
     - catálogo de ações por categoria, à esquerda, com busca e arrastar;
     - o radial grande no meio, com fatias vazias tracejadas e "N de 8", e a aba Lista;
     - painel de edição à direita;
     - no topo, a troca "Botão da frente / Botão de trás", cada um com o tema dele;
     - o painel escolhe o tema na grade, conforme o item: **Tema desta gaveta** (as subgavetas herdam), **Tema desta pílula** (ação solta) ou **Tema da janela do histórico** (item Clipboard). Também ficam no painel ícone, nome, descrição, destaque do item e "Remover do menu".
   - **Animação e geral:**
     - **Tema desta janela;**
     - velocidade, com uma bolinha de demonstração, e intensidade;
     - loop, "reduzir movimento" do KDE e mostrar descrições;
     - fundo padrão;
     - exportar e importar em cartões.
6. **Visual da janela por tema.**
   - Cada um dos 11 temas tem um visual de janela próprio: paleta, fonte do texto, fonte dos títulos, raio dos cantos, espessura da borda, sombra e estilo do botão principal. O protótipo define esses valores na tela Animação e geral.
   - Há ainda "Seguir menu", que usa o visual do tema geral do menu.
   - A troca vale na hora, sem salvar, como "Esta janela" já faz hoje, e o marcador mostra que falta salvar.

## Fora do escopo

- Novos temas, novas animações ou mudança no desenho das pílulas.
- Mudar a página Temas além do que o protótipo mostra.

## Não pode acontecer

- Uma configuração antiga deixar de abrir, ou mudar de cara sozinha. Sem as chaves novas, tudo fica como hoje: fundo em disco e velocidade 1×.
- Desenhar ou acordar o daemon com o menu fechado (AGENTS.md: sem polling, sem timer).
- O mouse ficar preso: o fechamento continua só visual, e o desfecho e a soltura da entrada continuam imediatos em qualquer velocidade.
- Sobrar algum controle padrão do egui à vista na janela.

## Decisões do usuário

- O fundo tem três modos: disco, anel e só pílulas. A animação de fundo funciona sem o fundo preto.
- A velocidade é ajustável e separada da intensidade.
- O tema de gaveta, de pílula, do histórico e do botão é escolhido no editor do Menu. A página Onde sai.
- Há um visual da janela para cada tema, e o tema da janela é escolhido em Animação e geral.
- O visual do protótipo foi aprovado ("ficou bem legal").

## Decisões minhas (o usuário pode mudar)

- **Chaves de configuração:**
  - a versão escolhida de cada modo fica no tema, em `[backdrop] disco = "A"`, `anel = "B"`, `pilulas = "D"` (padrão A);
  - `menu_backdrop = "disco" | "anel" | "pilulas"` e `motion_speed = 1.0` no topo do config;
  - um tema pode sobrescrever as duas em `[backdrop] mode` e `[motion] speed`;
  - prioridade igual à da intensidade: o valor do tema vence o global.
- **Global e por tema:**
  - na página Animação e geral, "Fundo padrão", velocidade, intensidade e loop são os valores globais;
  - na página Temas, os mesmos controles gravam a sobrescrita daquele tema;
  - "Animação de fundo" é a sobrescrita do loop (`[motion] loop`);
  - um botão "usar o padrão" limpa a sobrescrita.
- **Mudança aceita na intensidade:** até a Fase 5, "Sutil" encurtava e "Exagerado" esticava o tempo. Agora a intensidade muda só o tamanho do movimento, como o usuário aprovou no protótipo. Quem já tinha `sutil` ou `exagerado` passa a ver a duração normal (1×) e ajusta pela velocidade.
- **Velocidade de fábrica:** continua 1×, para não mudar nada sozinho. Nos testes ao vivo o usuário escolhe o valor dele.
- **Velocidade, aplicação e limites:**
  - ela divide as durações e os períodos dos loops;
  - fica entre 0,25 e 1,5;
  - a 0,25× o fechamento continua visual e não atrasa nada;
  - "reduzir movimento" do KDE continua vencendo.
- **Desenho dos fundos:**
  - as versões são desenhos parados: entram no cache do fundo e não custam CPU com o menu aberto; o que se mexe continua sendo o loop;
  - nada de recriar personagens, logos ou telas de jogos ou produtos reais (o Arcade usa moedas e tijolos genéricos);
  - a faixa do anel vai do raio interno das fatias menos 8 px até o raio externo mais 8 px, na cor e textura do fundo do tema;
  - o botão de voltar no centro continua;
  - no tema com painel em vez de disco, o anel vira uma moldura com o mesmo recorte.
- **Cache e fusão:**
  - o cache do fundo parado (layer cache) guarda o anel do mesmo jeito que guarda o disco;
  - a fusão entre temas mistura os fundos considerando o modo de cada um.
- **"Seguir":** o valor `seguir` de `settings.window_theme` passa a seguir o tema geral do menu, e não mais o tema aberto na página Temas. Os valores `comando`, `noturno` e `jellykit` continuam válidos.
- **Busca (Ctrl K):** procura o nome dos ajustes e leva à página e ao bloco certos. Não filtra a página por dentro.
- **Apagar tema:**
  - o arquivo vai para uma pasta de backup ao lado, no mesmo esquema dos backups do config, em vez de ser removido;
  - as referências ao tema (geral, botão, gaveta, item, histórico) voltam para "herdar";
  - se era o tema geral, volta ao ToolBox.
- **Fontes da janela:** usar as que já estão embutidas em `crates/toolbox-radial/fonts` (Inter, Press Start 2P, Nunito, IBM Plex, Jost, Rubik, Rajdhani, DM Sans, JetBrains Mono). Press Start 2P só nos títulos, para a leitura não sofrer.
- **Testes:** a lógica pura (modo de fundo, velocidade efetiva, limpeza de referências ao apagar, paletas da janela com contraste ≥ 4,5:1 no texto) ganha testes unitários. O visual é conferido pelo usuário na tela.

## Fica para quem constrói

- A divisão em tasks, a ordem e quem faz cada uma.
- Como organizar os widgets próprios em egui (um módulo `widgets.rs` é o esperado).
- Os detalhes de layout que o protótipo não fixa, como alturas exatas e ícones da barra lateral, desde que sigam o protótipo.

## Catálogo de fundos (conceitos)

Cada linha: as versões A, B, C e D. "Pílulas" não tem fundo: a criatividade vai em sombra, halo, ligações e enfeites em volta das pílulas. Quem constrói pode ajustar o desenho, desde que a ideia continue reconhecível.

### ToolBox (azul técnico, radar)
- **Disco:** A atual · B grade polar fina (círculos e raios) · C vidro escuro com borda ciano luminosa · D marcas de graduação na borda, como um mostrador.
- **Anel:** A faixa lisa com borda ciano fina · B anel de radar com tracinhos de grau · C trilho de dois anéis finos com as pílulas em cima · D 8 arcos, um por fatia, com vãos.
- **Pílulas:** A sombra suave · B linhas finas do centro a cada pílula (constelação) · C halo ciano curto atrás de cada pílula · D trilho pontilhado no círculo entre as pílulas.

### Jellykit (gelatina rosa)
- **Disco:** A atual · B gelatina com brilho especular no topo · C borda ondulada, como nuvem · D bolinhas pastel (poá).
- **Anel:** A rosquinha com cobertura · B rosquinha com granulado colorido · C anel de bolhas encostadas · D anel recortado em ondas.
- **Pílulas:** A sombra rosa macia · B bolhas pequenas soltas entre as pílulas · C cada pílula sobre uma gota · D estrelinhas e corações minúsculos nos vãos.

### Comando (paleta de comandos)
- **Disco:** A atual · B vidro escuro com borda de 1 px e brilho no topo · C grade de pontos · D números de atalho 1–8 junto às fatias.
- **Anel:** A faixa escura lisa com borda de 1 px · B cada fatia vira uma tecla (keycap) · C guia circular tracejada fina · D anel com os rótulos de atalho.
- **Pílulas:** A pílulas como teclas, com sombra · B selo com o número do atalho · C só uma sombra longa e difusa · D linha-guia circular fina por trás.

### Fósforo (monitor verde)
- **Disco:** A atual (scanlines) · B moldura de tubo CRT com vinheta · C caracteres ASCII apagados ao fundo · D grade de osciloscópio.
- **Anel:** A anel de scanlines · B anel feito de caracteres (`=-=-`) · C onda senoidal fechada em círculo · D colchetes `[ ]` em cada fatia, ligados por uma linha.
- **Pílulas:** A brilho verde de fósforo · B caixas ASCII `+--+` · C prompt `>` antes de cada rótulo · D ligações pontilhadas `....` do centro.

### Bauhaus (geometria e cores primárias)
- **Disco:** A atual · B quadrantes em cores primárias · C círculo com semicírculo e uma barra preta cruzando · D anéis concêntricos alternando cores.
- **Anel:** A anel preto grosso · B 3 arcos vermelho, amarelo e azul · C moldura quadrada com cantos marcados · D formas alternadas (círculo, quadrado, triângulo).
- **Pílulas:** A sombra preta deslocada · B uma forma de cor atrás de cada pílula · C linhas pretas grossas radiais, em composição · D um grande arco atravessando por trás.

### Arcade (8-bit)
- **Disco:** A atual · B borda em degraus de pixel, com estrelas fixas · C chão de tijolos genéricos embaixo · D grade de pixels de tela antiga.
- **Anel:** A anel em degraus de pixel · B anel de moedas · C anel de blocos de tijolo · D pista de pixels tracejada.
- **Pílulas:** A sombra dura de 4 px · B cada pílula como botão de fliperama · C setas de pixel apontando para o centro · D trilha de pontos de pixel entre as pílulas.

### Memphis (anos 80)
- **Disco:** A atual (confete) · B borda em zigue-zague · C listras diagonais · D meio disco com uma forma solta, em composição.
- **Anel:** A anel de cobrinhas (squiggles) · B anel de confete · C anel listrado · D anel de bolinhas pretas.
- **Pílulas:** A sombra preta sólida · B cobrinhas entre as pílulas · C formas soltas espalhadas · D um adesivo de forma atrás de cada pílula.

### Cyberpunk (HUD neon)
- **Disco:** A atual · B HUD com cantoneiras e marcações · C grade hexagonal · D linhas de varredura com dados.
- **Anel:** A anel HUD segmentado, com falhas · B anel de hexágonos · C dois arcos assimétricos com cortes, como uma mira · D trilhas de circuito impresso.
- **Pílulas:** A recorte chanfrado com brilho neon · B colchetes de mira em volta de cada pílula · C trilhas de circuito ligando as pílulas ao centro · D códigos minúsculos junto às pílulas.

### Blocos (peças de montar)
- **Disco:** A atual · B placa redonda com pinos · C disco montado com peças 2×2 · D mosaico de cores.
- **Anel:** A tijolos encaixados · B placas com pinos · C peças alternando cores · D peças redondas 1×1.
- **Pílulas:** A tijolo com pinos em cima · B sombra de bloco em 3D · C pinos soltos entre as pílulas · D cada pílula sobre a própria placa.

### Bege (PC dos anos 90)
- **Disco:** A atual · B janela retrô com barra de título · C bisel cinza em relevo · D pontilhado (dither).
- **Anel:** A anel com bisel em relevo · B anel de janelinhas · C anel pontilhado · D anel de disquetes.
- **Pílulas:** A botões com bisel · B cada pílula como uma janela minúscula com barra · C sombra pontilhada · D cursor de seta em pixel apontando a fatia em foco.

### Noturno (minimalista escuro)
- **Disco:** A atual · B luz radial sutil vinda do topo · C borda roxa luminosa fina · D grade de pontos esparsa.
- **Anel:** A anel fino de 1 px · B anel duplo fino · C anel com brilho roxo difuso · D 8 arcos com vãos.
- **Pílulas:** A sombra difusa · B linha circular finíssima · C halo roxo só na pílula em foco · D pontos minúsculos nos vãos.
