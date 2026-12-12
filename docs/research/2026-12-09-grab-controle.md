# Grab no controle, Steam Input e o botão preso

Data: 2026-12-09. Análise do Step 1 da Task 2 (leva 5). **Conclusão no fim.**
**Medido** = obtido nesta máquina (kernel 7.3.6, controle virtual pelo uinput); **inferência** = vem da documentação ou do código dos projetos citados e não foi medido aqui.

## 1. O que o `EVIOCGRAB` num controle bloqueia

O grab é por **nó evdev** (`/dev/input/eventN`): enquanto um descritor o tem, o kernel entrega os eventos só a ele e a mais ninguém. O `O_RDONLY` basta (medido: o grab do ToolBox leu o nó só para leitura). Quem lê o **mesmo nó evdev** fica sem eventos:

- outros programas que leem `/dev/input/eventN` direto (`evtest`, `libinput` de ferramentas, o `joydev` não, ver abaixo);
- o **SDL** no caminho evdev (`SDL_JOYSTICK_LINUX`): jogos nativos e Proton que caem nesse caminho;
- o **Steam Input**, quando ele lê o nó (o físico, ver §3);
- o **joydev** (`/dev/input/jsN`) não é um cliente do nó: é outro handler do mesmo `input_dev`. O grab é do `input_handle` do evdev, então, pelo desenho do kernel (`input_pass_values`: com `dev->grab` ativo só esse handle recebe), o `joydev` **também** para de receber. **Inferência** (não medi o `js0`), mas é o mesmo mecanismo que a medição confirmou para outro leitor evdev.

## 2. O que o grab **não** bloqueia

O grab só vale para o subsistema `input`. Quem lê o dispositivo por outro caminho segue recebendo tudo:

- **hidraw** (`/dev/hidrawN`): o SDL com o driver **HIDAPI** (PlayStation, Switch Pro, Xbox por HID, o GameSir pelo receptor quando o SDL o reconhece) lê o HID bruto e ignora o evdev. **Inferência** (SDL: `SDL_HINT_JOYSTICK_HIDAPI`, ligado por padrão para PS4/PS5/Switch/Xbox One; documentado em `docs/README-hints.md` do SDL).
- **Proton/Wine**: o `winebus` prefere hidraw e SDL; com um controle HIDAPI, o jogo não passa pelo evdev. **Inferência.**
- **Steam Input com o controle físico**: o Steam lê pelo hidraw/libusb, não pelo evdev. **Inferência.**

Consequência: o grab é uma **melhoria parcial por natureza**. Ele pausa o controle nos jogos e camadas que leem o evdev, e **não** pausa os que leem pelo HID. Não existe como o ToolBox bloquear o hidraw sem root ou sem mexer em udev, e as regras do projeto proíbem as duas coisas. O interruptor `block_game` e a documentação têm de dizer isso.

## 3. O caso do Steam

- Com o Steam Input ligado, o Steam pega o físico (`EVIOCGRAB` dele, ou o lê só por hidraw) e cria um **Xbox 360 virtual** por uinput. O jogo só enxerga o virtual, e é o virtual que o ToolBox lê.
- Grab no **virtual**: funciona (o virtual não tem dono de grab). O jogo, que lê o virtual por evdev/SDL, para de receber. É o caso em que o grab mais ajuda.
- Grab no **físico** já preso pelo Steam: `EBUSY`. O ToolBox registra só o fato e segue sem o grab naquele nó (regra da tarefa). Como o jogo não lê o físico, não faz diferença.
- Por isso o grab vale para **todos os controles que o ToolBox tem abertos**, não só o do dono do gesto: o dono costuma ser o físico (que dá `EBUSY`) e o que importa é o virtual. Um segundo controle físico de outra pessoa também pausa, e isso é aceito: é a mesma tela, o mesmo jogo.

## 4. O risco do botão preso

Ao abrir o menu o gatilho **já** está apertado e o jogo viu o aperto, porque o menu só abre depois de segurar o gatilho por ~250 ms. Daí em diante o ToolBox faz o grab: tudo o que acontece no controle some para o jogo, **inclusive a soltura** do gatilho e a volta do analógico ao centro. O kernel não manda nada ao soltar o grab.

**Medido** (controle virtual, dois leitores no mesmo nó, kernel 7.3.6):

| Passo | O que o "jogo" (segundo leitor) viu |
|---|---|
| `SELECT` apertado e `ABS_X = 5000` antes do grab | os dois eventos |
| grab ativo; `SELECT` solto, `ABS_X = 0`, `A` apertado e solto | **nada** (o ToolBox recebeu tudo) |
| grab solto | **nada** |

Resultado: o jogo fica com `SELECT` apertado para sempre e o analógico em 5000, até o jogador apertar e soltar de novo. É o botão preso, e é real.

## 5. Solução: escrever no próprio nó depois de soltar o grab

O `write` num descritor de evdev aberto para escrita injeta eventos (`evdev_write` → `input_inject_event`) para **todos os leitores** do nó, se não houver grab de outro. A permissão **já existe**: `70-uaccess.rules` do sistema dá ACL de leitura e escrita ao usuário logado em todo `ID_INPUT_JOYSTICK` (medido: o nó do controle virtual saiu com `user:usuario:rw-`; nenhum udev precisou mudar).

Mas o kernel filtra o que é injetado (`input_get_disposition`): ele guarda o estado **real** do dispositivo, que continua sendo atualizado durante o grab, e **ignora** um evento que não muda esse estado. Medido:

| Injeção depois de soltar o grab | O jogo recebeu |
|---|---|
| só a soltura (`SELECT = 0`) e `ABS_X = 0` (o estado real) | **nada** (ignorados: não mudam o estado) |
| aperto e soltura do `SELECT` no mesmo quadro; `ABS_X = 1000` e depois `ABS_X = 0` | `SELECT 1`, `SELECT 0`, `ABS_X 1000`, `ABS_X 0` |
| depois, um evento real (`ABS_X = 7000`) | o evento real normal (o estado do kernel continuou certo) |

Regra adotada (`pad_grab_resync`), que compara o que o jogo viu com o que o controle é agora:

1. **Antes do grab**, anotar o que o jogo vê: as teclas apertadas (`EVIOCGKEY`) e o valor de cada eixo (`EVIOCGABS`).
2. **Depois de soltar o grab**, ler o estado real da mesma forma.
3. **Tecla** apertada antes e solta agora: injetar `1` e `0` (o aperto é repetido, mas o jogo já o tinha como apertado: ele só vê a soltura de verdade). Tecla apertada só durante o grab e ainda segurada: **não injetar** (o `A` que confirmou o menu não pode virar um aperto no jogo; a soltura real chega depois e é inofensiva).
4. **Eixo** que mudou: injetar o valor que o jogo **já tem** (`seen`) e, no mesmo quadro (`SYN_REPORT` só no fim), o valor real. O jogo vê **uma** mudança, de `seen` para o real, sem extremo e sem pico. O kernel aplica o `fuzz` do eixo ao evento injetado (`input_defuzz_abs_event`), então: diferença até `fuzz` não se corrige (imperceptível); acima de `2 * fuzz` o `seen` serve de porta e o valor final sai exato; só entre `fuzz` e `2 * fuzz` (faixa estreita, onde o kernel suavizaria o valor) a porta é o extremo mais distante do real.
5. O ToolBox lê o próprio nó e receberia esse eco (um `SELECT` apertado começaria o gesto de novo). O eco é reconhecido e descartado na ordem em que foi escrito (`pad_grab_echo`).

Custos e limites:

- O jogo recebe, no instante da soltura, um aperto duplicado de uma tecla que ele já tinha apertada, seguido da soltura. Para o jogo o aperto repete um estado que ele já tem (apertado), então ele vê só a **soltura**: é como um View/Select segurado durante o menu, não um segundo clique. Um jogo que conta "bordas de aperto" pode registrar um a mais **do botão do gatilho do ToolBox**, no fechamento. **Decisão do orquestrador: aceito**, sem modo novo; o texto do interruptor avisa. O kernel não deixa evitar: ele filtra uma soltura que não muda o estado dele.
- Com o menu aberto o jogo fica sem o controle até fechar. Com `stay_open` ou atalhos o gesto segue ativo depois de soltar o gatilho, então o grab dura até `A`, o analógico direito, um atalho ou `B`, ou os 120 s do `MAX_OPEN` (menu esquecido aberto = jogo sem controle por até 2 min). Também está no texto do interruptor.
- Se o nó não abrir para escrita (sem ACL, kernel ou driver que recuse), o ToolBox registra só o fato e segue: o grab já foi solto, o botão pode ficar preso até o jogador apertar e soltar. Melhor isso do que o controle preso.
- Mouse e teclado nunca passam por aqui: o nó é reaberto para escrita por `/proc/self/fd/<fd>` (o mesmo dispositivo do descritor já aberto, mesmo com dois controles iguais) e só recebe a injeção se a mesma regra de capacidades (`looks_like_pad`) do grab o aprova.

## 6. Soltura garantida

O grab só existe com o menu do controle aberto (`PadGesture::is_active`). Todos os caminhos de fechar passam por uma única função, `Loop::pad_grab_sync`, chamada ao fim de cada volta do laço: a máquina do gesto volta a `Idle` por item, cancelamento, `B`, `Abort`, prazo de segurança (`MAX_OPEN`), desconexão e `menu_closed`, e o sync solta o grab. Redes de segurança, nesta ordem, para nunca depender de um só caminho:

1. o `Drop` do laço da thread solta (e devolve o estado) em fim normal, **panic** (unwind: o perfil release usa `panic = "unwind"`) e SIGINT/SIGTERM (o `toolboxd` encerra pelo `drop(gamepad)`);
2. o **watchdog** do controle: uma thread só acorda enquanto há grab e, se o laço ficar ocupado por mais de 250 ms ou o grab passar de `MAX_OPEN` mais uma folga, solta à força (sem injetar: a thread travada é quem tem o estado);
3. o kernel solta o grab ao fechar o descritor em SIGKILL e `abort`.

Detalhes da soltura: se o `EVIOCGRAB(0)` falhar, o erro vai ao log e o nó é reaberto (fechar o descritor antigo solta o grab). Um gesto tenta agarrar **uma vez** (todos recusando, como o `EBUSY` do Steam, não repete o `ioctl` a cada volta), e depois de o watchdog soltar o grab não é refeito até o menu fechar. Se a escrita da injeção falhar, o eco esperado é descartado.

## 7. Conclusão

Há solução limpa e **sem pedir nada ao orquestrador**: grab ao abrir, soltura por um único ponto central com três redes, e o estado real devolvido pela injeção no próprio nó, com a permissão que o sistema já dá. O que não tem solução é o jogo que lê pelo hidraw: o grab não o alcança, e isso fica escrito no interruptor das configurações e aqui.
