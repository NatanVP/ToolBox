# Estúdio do ToolBox — Leva 1 (Texto, Dev e Dados)

Data: 2026-12-04. Decisões do usuário no grill do artefato (protótipo interno) (37 respostas) e nas 4 perguntas finais no chat. Resumo confirmado por ele ("fechou, mete bala").

## Intenção

Uma mega ferramenta de edição, inspirada no catálogo do jellykit.site, para usar no dia a dia sem abrir navegador. A pessoa seleciona um texto, segura o botão do mouse, escolhe a pílula e o texto aparece numa janela. Ali ela troca de ferramenta à vontade, e o resultado vai acumulando. Quando termina, copia.

A Leva 1 cobre as ferramentas que recebem e devolvem texto (Texto, Dev e Dados, 47 ao todo), a janela, a página de configurações e a pílula no menu radial. Imagens, PDF, Design e Arquivos vêm nas Levas 2 a 4, com a mesma janela. Por isso o modelo de categoria, conjunto e receita já nasce sabendo que elas existem.

## Objetivos

- Abrir pelo menu com o texto selecionado já na Entrada, em menos de 300 ms depois de soltar o botão (só como meta; medir).
- Encadear ferramentas sem perder o original e sem precisar copiar e colar entre elas.
- Fazer cada uma das 47 ferramentas pelo menos tão bem quanto a equivalente do jellykit, nas opções que importam no dia a dia.
- Deixar a pessoa montar as próprias pílulas: categoria, conjunto misturado ou receita.

## Fora do escopo (não-objetivos)

- Ferramentas de imagem, PDF, design e arquivos (Levas 2 a 4).
- IA dentro do Estúdio. A IA no texto continua sendo a pílula que já existe.
- "Colar no lugar": o resultado sai só por Copiar (decisão do usuário).
- Histórico de textos em disco.

## Anti-objetivos (é falha mesmo se "funcionar")

- O texto selecionado ou o resultado aparecendo em log, em arquivo ou em argv (`/proc/*/cmdline`).
- Copiar o JavaScript, os textos ou os ícones do jellykit. Ele não tem licença; só o comportamento pode servir de referência.
- Webview, Electron ou navegador embutido.
- O daemon gastando CPU ou memória com o Estúdio fechado.
- Widgets crus do egui à vista (`ComboBox`, `checkbox`, `ui.button` sem estilo). Usar os de `widgets.rs` da Fase 6.

## Decisões do usuário

### Programa e janela
- Programa próprio, `toolbox-studio`. Ele **não** é uma aba do toolbox-settings.
- Abre como janela normal, sempre centralizada, com o tamanho da última vez. Dá para mover, usar Alt+Tab e arrastar coisas para dentro dela. Esc fecha.
- Da esquerda para a direita:
  - **Entrada**: o original, que nunca muda sozinho, mas pode ser editado à mão;
  - **Resultado**: acumula os passos e aceita digitação;
  - **painel de opções** da ferramenta atual;
  - **coluna de quadradinhos**, só com ícones e o nome na dica, e os botões de categoria no topo.
- Cada ferramenta nova trabalha em cima do Resultado. Mexer nas opções da ferramenta atual refaz só ela.
- O que a pessoa digita no Resultado vira o passo "Edição manual", e o que vier depois trabalha em cima dele.
- Acima do Resultado ficam etiquetas clicáveis com os passos ("Limpar › Ordenar › camelCase"). Clicar volta àquele ponto e o X remove o passo. Também há Desfazer (Ctrl+Z), Recomeçar e o botão "Ver diferenças", que pinta no Resultado o que mudou em relação à Entrada.
- Na barra de baixo: `12 → 8 linhas · 340 → 290 caracteres`.
- As opções valem na hora. Acima de 1 MiB de entrada (configurável), aparece o botão Aplicar.
- Botões "Copiar" e "Copiar e fechar". Sem seleção, a janela abre vazia. Nada vai para o disco.
- Ferramentas que geram texto (UUID, senha, Lorem ipsum, .gitignore) têm "Gerar", que põe o resultado na direita, e "Gerar de novo", que troca.
- Ferramentas que comparam usam, por padrão, Entrada × Resultado, com a opção "colar outro texto".
- Se o conteúdo parecer JSON, CSV, JWT etc., aparece uma sugestão discreta acima do Resultado ("Parece JSON → Formatar"). Ela não se aplica sozinha.
- Ferramenta que abre de início: a que a pílula define; se a pílula não define, a última usada.

### Ferramentas
- Ferramentas parecidas viram uma só, com opções. Uma **variante** (por exemplo "Caixa → camelCase") pode ser favoritada e virar quadradinho próprio.
- Uma ferramenta pode aparecer em duas categorias (Caixa em Texto e Dev; JSON em Dev e Dados).
- Favoritas ficam no topo da coluna e numa aba Favoritas. Ctrl+K busca por nome ou apelido, sem diferenciar acento e maiúscula.
- A ordem dentro da categoria vem de fábrica, e a pessoa arrasta para mudar.
- Receita: uma sequência de passos salva com nome. Uma receita pode virar pílula.

### Menu radial
- Uma pílula do Estúdio abre uma **categoria**, um **conjunto** (lista de ferramentas que mistura categorias) ou uma **receita**. Ela pode fixar a ferramenta inicial.
- A pílula é montada no inspetor da página Menu do toolbox-settings, como o tema da pílula na Fase 6.
- Aberta por um conjunto, a janela mostra o conjunto numa aba própria, já selecionada, e as categorias continuam acessíveis.
- Pílula de receita: abre a janela com a receita já aplicada.

### Página "Estúdio" no toolbox-settings
- Ferramentas: ligar e desligar, favoritas, ordem (arrastar) e variantes favoritas.
- Opções de fábrica de cada ferramenta.
- Receitas e conjuntos: criar, renomear, editar e apagar.
- Comportamento: sugestões ligadas ou não, limite do Aplicar, mostrar "Copiar e fechar" e o tema da janela do Estúdio (padrão: o mesmo "Tema desta janela" do toolbox-settings).

### Catálogo da Leva 1 (escolha do usuário)
- **Texto (21):** Limpar texto, Caixa, Ordenar linhas, Localizar e substituir, Extrair, Contar e analisar, Comparar textos, Remover acentos, Prefixo e sufixo por linha, Juntar e quebrar linhas, Numerar linhas, Slug de URL, Lorem ipsum, Ocultar dados sensíveis, Caracteres invisíveis, Remover tags HTML, Markdown ⇄ HTML, Sumário de Markdown, Texto estilizado, Formatar Markdown, Palavras e frases repetidas.
- **Dev (17):** Codificar e decodificar, Hash, JSON, YAML ⇄ JSON, Formatar XML, Formatar SQL, Formatar HTML e CSS, Testador de regex, Decodificar JWT, UUID e Nano ID, Timestamp ⇄ data, Senha e texto aleatório, Base numérica, Analisar e limpar URL, Cron explicado, JSON → TypeScript, Gerador de .gitignore.
- **Dados (9):** Tabela CSV, Limpar CSV, CSV ⇄ JSON, Trocar delimitador, Validar CSV, Estatística, JSON em árvore, Comparar JSON, Lista → IN do SQL.

## Restrições

- Regras do `AGENTS.md`, inteiras. As que mais pesam aqui:
  - nada de polling nem timer com a janela fechada;
  - nenhum texto em log;
  - sem `unwrap` fora de teste;
  - cada dependência nova com uma linha de motivo, licença permissiva e `default-features = false`;
  - comentários em português.
- Limite de entrada: o mesmo `transform::MAX_INPUT` (1 MiB) para a seleção vinda do menu. Texto colado na janela pode passar disso, e aí entra o botão Aplicar. Saída limitada a `transform::MAX_OUTPUT`.
- Ferramentas são funções puras no `toolbox-core`. Clipboard, janela e processos ficam fora delas.
- O texto vai do daemon para a janela pelo **stdin** do processo, nunca por argv nem por arquivo.
- O que a janela copia passa ao daemon pela IPC local (socket 0600 que já existe). Assim o clipboard continua valendo depois que a janela fecha (no Wayland, a cópia morre com quem a ofereceu). Sem daemon, a janela copia sozinha e avisa que "Copiar e fechar" perderia o texto.

## Como funciona (decidido por mim, o arquiteto)

- **Motor:** módulo `toolbox_core::studio`.
  - Cada ferramenta é um `ToolSpec` estático (id, categoria, nome, ícone, palavras-chave, formato, opções, variantes, função).
  - A `Chain` guarda o original e os passos e recalcula a partir do passo que mudou.
  - `detect::suggest` faz as sugestões.
  - `StudioConfig` vive em `~/.config/toolbox/studio.toml`.
  - O estado da janela (tamanho e última ferramenta, nunca texto) vive em `~/.local/state/toolbox/studio.toml`.
- **Ação:** `Action::Studio { open, tool }`, com `open` = `last | category | set | recipe`. O daemon lê a seleção como as outras ferramentas de texto (sem colar de volta) e inicia `toolbox-studio --stdin --open … --tool …`.
- **App:** o pacote `toolbox-settings` vira biblioteca mais dois binários (`toolbox-settings` e `toolbox-studio`). Assim os dois compartilham `widgets.rs`, `window_style.rs` e o cliente da IPC sem criar um crate novo.
- **Formatos de ferramenta:**
  - `Transform`: texto vira texto;
  - `Generate`: sem entrada;
  - `Compare`: dois textos.
- **Saídas:**
  - `Text`: muda o Resultado;
  - `Info`: um relatório no painel, sem mudar o Resultado;
  - `Diff`: mostrada no lugar do Resultado enquanto a ferramenta está ativa;
  - `Table`: a Tabela CSV;
  - `Tree`: o JSON em árvore.
- **Referência do jellykit:** antes das ferramentas, um levantamento (Task 1) abre cada uma das 47 páginas num navegador com JavaScript (`agent-browser`). Ele anota modos, opções, padrões e casos de borda em `docs/research/estudio/jellykit-leva1.md`. As tasks das ferramentas seguem esse documento. Nenhum código do site é copiado.

## Deixado para quem constrói

- Os ícones de cada ferramenta: glifos curtos desenhados no tema, sem emoji e sem copiar os do site.
- O texto exato das descrições e dicas, em português.
- Algoritmos internos: diff, formatação de SQL e HTML, explicação de cron.

## Riscos

- **Tamanho do binário do daemon**, com dependências novas no núcleo. O LTO remove o que o daemon não usa; medir antes e depois na Task 10.
- **Licença dos modelos de .gitignore:** escrever os nossos ou usar o github/gitignore (CC0-1.0, com atribuição).
- **Clipboard sem daemon:** fica coberto pelo aviso descrito acima.
