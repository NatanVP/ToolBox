# Estúdio como sobreposição: design

## Por quê

Na tela, o Estúdio da Leva 1 abre como uma janela comum, com barra de título, e fica ao lado das outras janelas. O usuário quer que ele se comporte como o menu radial:
- fica por cima de tudo;
- escurece o resto da tela para dar foco;
- deixa a ferramenta centralizada;
- tem um visual próprio, não de formulário.

A direção escolhida é a proposta **11 · Fluxo em órbita** do canvas (protótipo interno) (mistura de "Fluxo em cartões" com "Órbita"). Os cartões ficam retos: inclinados seriam estranhos no uso diário.

## Objetivos

- **Fundo.** Abrir sobre a tela inteira, sem moldura, com o fundo escurecido. O desktop continua visível por trás, bem mais escuro.
- **Cartões no centro, retos.** São três:
  - Entrada, à esquerda;
  - os passos aplicados no meio (o fluxo);
  - Resultado, à direita.
- **Anel em volta.** Um anel de ferramentas em volta dos cartões, numa elipse.
  - Clicar num círculo do anel aplica a ferramenta como próximo passo.
  - Na escolha 1 do usuário, o anel mostra as **favoritas e as ferramentas da categoria escolhida**, e a **roda do mouse gira o anel** para ver as que não couberam.
- **Barras.**
  - Em cima, uma pílula com "Estúdio", as categorias e a busca (Ctrl+K).
  - Embaixo, uma pílula com Desfazer, Ver diferenças, Copiar e fechar, e Copiar.
- **Fechar.** Esc, clique no fundo escuro fora dos cartões e do anel, ou "Copiar e fechar".
- **Manter tudo o que a Leva 1 já faz:**
  - cadeia de passos, edição manual, opções por passo;
  - receitas, conjuntos e sugestão;
  - texto grande, segundo texto e vistas (diferença, tabela, árvore);
  - studio.toml e testes.

## Não objetivos

- Desfoque real do fundo (blur). Fica para depois: exige o protocolo de blur do KDE, e escurecer bastante já dá o foco.
- Fundo em cinza a partir de captura de tela.
- Recorte no lugar da seleção: o Wayland não diz onde a seleção está.
- Cartões inclinados ou soltos para arrastar.
- Mudar a página Estúdio das configurações (a ordem, as favoritas e as receitas continuam lá).

## Antiobjetivos

Mesmo que funcione, é fracasso se:
- prender o mouse ou o teclado, ou se não fechar com Esc;
- gastar CPU parado (repintar sem entrada ou sem animação em curso);
- abrir mais devagar que hoje de forma perceptível;
- esconder alguma função da Leva 1 que hoje está a um clique.

## Restrições

- As regras do `AGENTS.md`: sem polling, sem `unwrap` fora de testes, logs sem texto do usuário, e cada dependência nova justificada.
- egui/eframe 0.38, que já estão no pacote `toolbox-settings`.

## Como (decidido)

**Técnica: a janela atual vira tela cheia transparente (decisão minha).**
- O `toolbox-studio` continua sendo eframe.
- O viewport abre com `fullscreen`, `transparent` e `decorations(false)`. O egui pinta o véu escuro, o anel e os cartões.
- O KWin põe janela em tela cheia acima dos painéis, então a barra de tarefas fica coberta enquanto o Estúdio está aberto.
- **Por que não layer-shell como o menu:** exigiria rodar o egui numa surface layer-shell (EGL e glow à mão, dependências novas). Isso é trabalho grande para o mesmo efeito visível.
- **Se a tela cheia transparente falhar no KWin** (fundo preto, ou não cobrir o painel), a Task 1 para o plano. O caminho layer-shell vira um plano próprio.

**Véu.** Preto com alfa 0,68 sobre a tela inteira. O canvas usa `brightness(.32)`, o que dá algo próximo.

**Abertura.** O véu e os cartões aparecem em 140 ms: os cartões crescem de 0,96 para 1, com repintura só durante a animação. Se o tema pedir movimento reduzido (`MotionSettings`), a abertura é instantânea.

**Geometria.** A base é 1440×900, como no canvas. Tudo é posto em relação ao centro da tela, com um fator de escala `s = clamp(min(w/1440, h/900), 0.75, 1.5)`, aplicado como zoom do egui.

Na base:
- Entrada: 290×424, a −468 px do centro;
- coluna de passos: 320 de largura, centrada;
- Resultado: 290×424, a +178 px;
- topo dos cartões a −214 px do centro vertical;
- pílula de cima a −300 px;
- pílula de baixo a +240 px;
- anel numa elipse de raios 640×390, com uma linha tracejada fraca.

**Anel.**
- **Capacidade:** 14 círculos de 52 px. O primeiro fica no topo (−90°) e os demais seguem no sentido horário.
- **Lista:** as favoritas na ordem delas, e depois `cfg.ordered(categoria)` sem repetir. Com um conjunto aberto pela pílula, a lista é a do conjunto.
- **Roda do mouse:** com mais de 14 itens, um degrau da roda desloca a janela visível em 1, de forma circular. Um contador "4/19" fica ao lado da pílula de cima. Com 14 ou menos, a roda não faz nada.
- **Cor:** cada círculo usa a cor da sua categoria. Favoritas `#FCD34D`, Texto `#93C5FD`, Dev `#C4B5FD`, Dados `#5EEAD4`. As outras categorias usam a cor de destaque do tema.
- **Ferramenta ativa:** ganha a cor de destaque com brilho. Uma curva tracejada liga o círculo ao cartão do passo que ele gerou.
- **Interação:**
  - passar o mouse mostra nome e descrição;
  - clicar aplica a ferramenta, como o quadradinho faz hoje;
  - arrastar um círculo sobre outro troca a ordem, como na coluna atual. Isso já é testado e se mantém.

**Categorias na pílula de cima.** Os botões são Favoritas, Texto, Dev e Dados (as da Leva 1) e o conjunto aberto, quando houver. Eles trocam a aba (`Tab`) que alimenta o anel.

**Coluna de passos.**
- Cada passo aplicado é um cartão com número, nome e ×.
- O passo selecionado mostra as opções dele dentro do próprio cartão. Isso substitui o painel de opções da direita.
- O último espaço é tracejado: "Clique numa ferramenta do anel para encaixar o passo N".
- Com muitos passos, a coluna rola por dentro.

**Entrada.**
- Mostra o texto editável, a sugestão e o "outro texto" quando a ferramenta pede.
- O texto grande mantém o aviso e o botão "Mostrar o texto".

**Resultado.**
- Mostra o texto e as vistas (diferença, tabela, árvore), com borda na cor de destaque.
- Os números da antiga barra de baixo (caracteres e linhas) vão para o rodapé do cartão.

**Avisos.** Um aviso (`notice`) aparece como uma pílula pequena acima da pílula de baixo.

**Busca (Ctrl+K).** É o mesmo popup de hoje, centrado sobre o véu.

**Tamanho da janela.** O tamanho da janela deixa de ser lembrado, porque a tela cheia não tem tamanho próprio. `StudioState.width/height` continuam no arquivo, por compatibilidade, e são ignorados.

**Visual dos cartões.** Seguem a paleta da janela (`window_style`), como hoje.

## O que fica para quem implementa

- A forma exata da curva tracejada, a sombra e o brilho.
- A organização interna dos módulos novos (`overlay.rs` e `ring.rs` dentro de `studio/`).
- Os detalhes de foco do teclado entre os cartões.
