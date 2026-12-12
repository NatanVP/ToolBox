# ToolBox

> **In English:** ToolBox turns the side buttons of your mouse (back/forward) into a productivity
> hub for **KDE Plasma 6 on Wayland**. A short click still goes back/forward; holding *back* opens
> a radial menu under the cursor (apps, shortcuts, clipboard history, text, image and PDF tools),
> and holding *forward* records a dictation (via [Handy](https://github.com/cjpais/Handy), local
> speech-to-text) that can be rewritten by AI with your ChatGPT account. Written in Rust, no
> Electron, no polling, nothing runs as root. The interface and the documentation are in
> Brazilian Portuguese for now. Requirements: KDE Plasma 6.3+ (Wayland), systemd, a mouse with
> side buttons. Download the prebuilt release (no compiling) or build with Rust 1.95+. See
> [Instalação](#instalação) below.

Central de produtividade para os **botões laterais do mouse** (voltar e avançar), em Rust, sem
Electron e sem polling. Por padrão:

- **clique curto:** o botão faz o que sempre fez (voltar/avançar no navegador, no Dolphin…);
- **voltar longo:** abre um **menu radial** sob o cursor;
- **avançar longo:** **ditado** enquanto o botão estiver pressionado (pelo
  [Handy](https://github.com/cjpais/Handy)), reescrito por IA, se você quiser, com a sua conta do
  ChatGPT: o modo **natural** entrega o texto que você teria digitado (pontuação, listas,
  parágrafos, autocorreções), sem mudar o seu jeito de falar.

Também traz um **histórico de clipboard** com busca e favoritos, **ferramentas** para o texto
selecionado (com e sem IA), captura de tela, conta-gotas, OCR, imagens e PDF, o **Estúdio**
(ferramentas de texto, dev e dados numa janela), **perfis por aplicativo**, menu pelo **controle
(gamepad)**, **temas** para o menu e busca pelo **KRunner**. Se você pedir, desliga os gestos
sozinho em tela cheia e em jogos.

## Requisitos

O ToolBox é feito para **um** ambiente. Fora dele, não instale: o menu radial não abre.

| O quê | Por quê |
|---|---|
| **KDE Plasma 6.3 ou mais novo, sessão Wayland** | o menu usa o layer-shell do KWin, o script do KWin (perfis por app, tela cheia) e o clipboard pelo `ext-data-control` (Plasma 6.3+) |
| **systemd** (de usuário e logind) | o daemon é uma unidade `systemctl --user`; as ferramentas rodam em serviços transitórios |
| **Mouse com botões laterais** (voltar e avançar) | são os gatilhos. Um controle (gamepad) também abre o menu |
| **Linux de 64 bits** | o acesso ao evdev/uinput assume 64 bits |
| **Rust 1.95 ou mais novo** e um compilador C | só para [compilar do código](#compilar-do-código); o [release](#instalar-pelo-release-recomendado) já vem compilado. O Rust das distros costuma ser antigo; use o [rustup](https://rustup.rs) |
| Cabeçalhos do **PipeWire** e do **libxkbcommon**, **libclang**, `pkg-config`, `jq` | compilação (miniaturas de janela, teclado da janela do clipboard) |
| [Handy](https://github.com/cjpais/Handy) 0.10.2+ (opcional) | ditado: grava e transcreve **na sua máquina** |
| Spectacle e Tesseract (opcionais) | captura de tela e OCR local |
| Conta do ChatGPT (opcional) | reescrita do ditado e "Texto com IA" (veja [IA](#ia-opcional)) |

**Não funciona** em GNOME, X11 ou distros sem systemd. Se o daemon subir num desses ambientes, ele
**não captura o mouse** (os botões continuam normais) e o `toolboxd doctor` explica o porquê.

Nada do ToolBox roda como root nem altera configurações do KDE.

## Pacotes por distro

Só para **compilar do código**. Quem instala pelo release não precisa do Rust nem dos cabeçalhos:
o `install-release.sh` confere e oferece os pacotes de execução.

Primeiro o Rust, em qualquer distro (pelo [rustup](https://rustup.rs)):

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # ou o pacote rustup da distro
rustup default stable
rustc --version                                                  # precisa ser 1.95 ou mais novo
```

Depois as dependências de compilação (e, opcionais, as de captura e OCR). Os nomes podem mudar
entre versões da distro.

**Arch, CachyOS, Manjaro**

```bash
sudo pacman -S --needed base-devel rustup clang pkgconf pipewire libxkbcommon jq
sudo pacman -S --needed spectacle tesseract tesseract-data-por tesseract-data-eng   # opcional
```

**Debian, Ubuntu, Kubuntu, KDE neon** (precisa de uma versão com Plasma 6.3+)

```bash
sudo apt install build-essential clang libclang-dev pkg-config libpipewire-0.3-dev libxkbcommon-dev jq curl
sudo apt install kde-spectacle tesseract-ocr tesseract-ocr-por tesseract-ocr-eng       # opcional
```

**Fedora (KDE Plasma Desktop)**

```bash
sudo dnf install gcc clang clang-devel pkgconf-pkg-config pipewire-devel libxkbcommon-devel jq
sudo dnf install spectacle tesseract tesseract-langpack-por                            # opcional
```

Em outras distros, procure os pacotes equivalentes. O instalador confere o que falta e diz o nome
da peça.

## Instalação

Há dois caminhos: o **release** pronto (recomendado, não compila nada) ou **compilar do código**.
Os dois instalam só para o seu usuário, sem root.

### Instalar pelo release (recomendado)

Para KDE Plasma 6.3+ em Wayland, x86_64. Troque `0.1.0` pela versão do
[release mais recente](https://github.com/NatanVP/ToolBox/releases/latest).

**1. Baixe o pacote e a soma de verificação** numa pasta nova e só sua, onde ninguém mais
consiga trocar arquivos entre a conferência e a instalação. Guarde-a: o desinstalador fica nela.

```bash
v=0.1.0
cd "$(mktemp -d "$HOME/toolbox-release.XXXXXX")"
curl -LO https://github.com/NatanVP/ToolBox/releases/download/v$v/ToolBox-$v-linux-x86_64.tar.gz
curl -LO https://github.com/NatanVP/ToolBox/releases/download/v$v/SHA256SUMS
```

**2. Confira e extraia**

```bash
archive="ToolBox-$v-linux-x86_64.tar.gz"
awk -v archive="$archive" '$2 == archive && NF == 2' SHA256SUMS | sha256sum --check --strict &&
    tar -xzf "$archive" &&
    cd "ToolBox-$v-linux-x86_64"
```

**3. Se a verificação e a extração passaram, rode o instalador** (como o seu usuário, sem `sudo`)

```bash
./install-release.sh             # pergunta antes de cada passo com sudo
./install-release.sh --yes       # não pergunta nada
./install-release.sh --no-deps   # não confere nem instala pacotes da distro
```

O `install-release.sh`:

1. confere a sessão (pede confirmação fora do KDE Plasma Wayland) e recusa rodar como root;
2. detecta a distro pelo `/etc/os-release` (Arch, CachyOS e Manjaro com `pacman`; Debian e
   Ubuntu com `apt`; Fedora com `dnf`), lista os pacotes de execução que faltam (PipeWire e o
   servidor Pulse dele,
   libxkbcommon, xdg-utils, Spectacle, Tesseract com português e inglês, KWallet) e **pergunta**
   antes de instalá-los com sudo;
3. copia os binários prontos para `~/.local/bin/`, cria as entradas do menu de aplicativos, o
   plugin do KRunner, a configuração comentada e a unidade `systemd --user` (como no passo 2 de
   [Compilar do código](#compilar-do-código));
4. mostra os comandos da regra udev e **pergunta** antes de instalá-la com sudo;
5. inicia o serviço e lembra os próximos passos: **saia da sessão e entre de novo** e abra
   **ToolBox — Configurações**, que na primeira vez abre em **Primeiros passos**.

Depois, siga do passo 5 de [Compilar do código](#compilar-do-código) em diante (Handy, ChatGPT,
`doctor`).

**Atualizar:** baixe o release novo, confira, extraia e rode o `./install-release.sh` dele. A
configuração é mantida e o serviço reinicia com os binários novos.

**Remover** com `./uninstall-release.sh`. A configuração fica e `--purge` a apaga. A regra udev é
compartilhada entre os usuários da máquina. Para removê-la, use `--remove-udev` e confirme quando
o script pedir. Os pacotes da distro ficam instalados.

### Compilar do código

Tudo sem root, exceto o passo 3 (a regra udev), que é decisão sua.

**1. Baixe o código**

```bash
git clone https://github.com/NatanVP/ToolBox.git
cd ToolBox
```

**2. Rode o instalador**

```bash
scripts/install-user.sh            # compila, instala e inicia
scripts/install-user.sh --no-start # instala e habilita; inicia só no próximo login
```

O instalador:

1. confere a sessão (pede confirmação fora do KDE Plasma Wayland; `--yes` pula a pergunta), a
   versão do Rust (1.95+) e as dependências de compilação;
2. compila em release o daemon (`toolboxd`) e as janelas (`toolbox-settings`, `toolbox-studio`);
   leva alguns minutos na primeira vez;
3. copia os três binários para `~/.local/bin/`;
4. cria as entradas do menu de aplicativos (ToolBox, ToolBox — Configurações, ToolBox — Estúdio)
   em `~/.local/share/applications/` e o plugin do KRunner em
   `~/.local/share/krunner/dbusplugins/`;
5. roda `toolboxd init-config`, que cria `~/.config/toolbox/config.toml` comentado (nunca
   sobrescreve);
6. instala e habilita a unidade `~/.config/systemd/user/toolboxd.service`. Se havia uma cópia sua
   diferente, ela é guardada como `toolboxd.service.bak-AAAAMMDD-HHMMSS`. Para customizar, use
   `systemctl --user edit toolboxd.service`;
7. inicia o serviço, se houver sessão gráfica, e imprime os próximos passos.

Rodar de novo atualiza os binários e reinicia o serviço.

**3. Libere o mouse para a sua sessão (uma vez, com sudo)**

O ToolBox lê o mouse pelo evdev e devolve o clique curto por um mouse virtual (`/dev/uinput`).
A regra udev dá acesso a esses dispositivos **só ao usuário logado na sessão ativa** (`uaccess`).
Os teclados físicos ficam de fora. Mas o acesso ao `/dev/uinput` vale para qualquer programa
desse usuário na sessão: eles também passam a poder criar teclados e mouses virtuais e enviar
teclas e cliques. A desinstalação padrão mantém a regra; remova-a com
`./uninstall-release.sh --remove-udev` (ou apague o arquivo e recarregue o udev).

```bash
sudo install -Dm644 packaging/linux/70-toolbox.rules /etc/udev/rules.d/70-toolbox.rules
sudo udevadm control --reload && sudo udevadm trigger
```

**4. Saia da sessão e entre de novo.** A permissão vale a partir do próximo login.

**5. Instale o Handy (para o ditado)**

Baixe o Handy 0.10.2 ou mais novo em <https://github.com/cjpais/Handy/releases> (`.deb`, `.rpm`,
AppImage; no Arch, o AUR tem `handy-bin`). O ToolBox procura o comando `handy` no `PATH`, em
`~/.local/bin`, `/usr/local/bin` e `/usr/bin`. Se o seu estiver em outro lugar (uma AppImage, por
exemplo), indique o caminho completo:

```toml
# ~/.config/toolbox/config.toml
[handy]
binary = "/caminho/para/Handy.AppImage"
```

O Handy em **Flatpak** não serve: o hook do ToolBox não chega à pasta isolada dele. Nas
configurações do Handy, escolha o modelo de transcrição e o método de colagem que funciona no seu
KDE Wayland.

**6. Ligue o ToolBox ao Handy**

```bash
~/.local/bin/toolboxd handy-hook install
```

**7. (Opcional) Entre com o ChatGPT**, para a reescrita do ditado e o "Texto com IA":

```bash
~/.local/bin/toolboxd chatgpt login
```

**8. Confira tudo**

```bash
~/.local/bin/toolboxd doctor
```

Cada linha sai como `[OK]`, `[AVISO]` ou `[FALHA]`, com uma dica de correção. Estado do serviço:
`systemctl --user status toolboxd`; log: `journalctl --user -u toolboxd -f`.

## Primeiros passos

- **Configurações** (`toolbox-settings`, no menu de aplicativos como "ToolBox — Configurações").
  A página **Primeiros passos** é uma lista de verificação: cada pendência tem um botão que a
  resolve (instalar a regra udev com `pkexec`, depois de mostrar os comandos; ligar o ditado ao
  Handy; iniciar o serviço; entrar no ChatGPT) ou o comando de instalação da sua distribuição para
  copiar. Para abrir direto nela: `toolbox-settings --page primeiros` (as outras páginas: `temas`,
  `menu`, `frases`, `geral`, `estudio`). As outras: **Temas**, **Menu**
  (itens, submenus, o que cada botão faz, abas Mouse e Controle), **Frases** (textos prontos),
  **Geral** (Texto com IA, exportar e importar) e **Estúdio**. Há busca de ajustes no topo. O
  que se salva ali vai para o `config.toml`, e o daemon recarrega sozinho.
- **Menu radial:** segure **voltar**, arraste na direção do item e solte. Ou segure e solte sem
  mover: o menu fica aberto e você clica no item. Clique direito cancela.
- **Estúdio** (`toolbox-studio`, "ToolBox — Estúdio"): uma janela com ferramentas de texto, dev e
  dados (formatar JSON, converter caixa, codificar, gerar…), encadeáveis em receitas. Abre pelo
  menu de aplicativos, pelo KRunner ou por um item do menu radial com a ação `studio` (que leva o
  texto selecionado).
- **Controle (gamepad):** segure o botão-gatilho (por padrão View/Back/Select) para abrir o menu
  radial; o analógico ou o D-pad aponta, soltar ativa, `A` confirma e `B` volta. O gatilho, o
  seletor de janelas e o modo mouse ficam em Configurações → Menu → Controle. Os controles usam a
  regra `uaccess` padrão do systemd para joysticks; não precisam da regra do ToolBox.
- **Seletor de janelas (Alt+Tab radial ou Miniaturas):** com ele aberto, o **botão direito** sobre
  um cartão ou item de janela (ou `X` no controle, com a janela em foco) fecha a janela, como o X
  da barra de título (ela pode perguntar se quer salvar). O seletor continua aberto com a lista
  nova e fecha sozinho quando não sobra janela. No controle, `A` escolhe e `B` sai sem escolher.
  Se o `X` for o gatilho do menu ou o botão do seletor, quem fecha é o `Y`; se os dois estiverem
  ocupados, só o botão direito do mouse fecha. A dica na tela mostra o botão em vigor.
- **Temas:** em Configurações → Temas, com prévia ao vivo do menu e das animações. Temas seus
  ficam em `~/.config/toolbox/themes/*.toml`. O modo escuro segue o esquema do sistema.
- **KRunner** (Alt+Espaço): digite o nome de um item do menu ou de uma ferramenta do Estúdio. Se
  o KRunner já estava aberto na instalação, reinicie-o: `kquitapp6 krunner`.
- **Bandeja:** o ícone do ToolBox mostra o estado (ativo, pausado, desligado nesta janela) e os
  avisos. Menu: Pausar/Retomar, Abrir menu radial, Ditado, Área de transferência, Recarregar e
  Editar configuração, Sair.

Os itens padrão "Terminal" e "Dolphin" usam o `konsole` e o `dolphin` do KDE.

## IA (opcional)

Sem IA, o ToolBox funciona: o ditado cola o texto do Handy como veio, e as ferramentas de texto,
de imagem e de PDF rodam na máquina. A IA entra em três lugares: a reescrita do ditado, o "Texto
com IA" e, só com consentimento por ação, o OCR na nuvem.

- **ChatGPT (padrão):** `toolboxd chatgpt login` explica o que é enviado, pede um "sim" e abre o
  login da OpenAI no navegador. O login registra um aplicativo chamado "ToolBox" na sua conta; o
  registro e o aceite ficam na carteira de senhas da sessão (KWallet, pelo Secret Service), nunca
  em arquivo. A conta precisa permitir o uso por aplicativos de terceiros; se não permitir, o
  `doctor` avisa e o texto original é colado. `toolboxd chatgpt logout` apaga tudo.
- **Chave de API** (`kind = "openai_compatible"`: OpenAI, OpenRouter, Groq…), com
  `consent = true` e a chave num `secrets.toml` 0600 (veja [Ditado](#ditado)).
- **Local** (`kind = "local"`): um Ollama em `127.0.0.1:11434`, sem nada sair do computador.

O áudio nunca sai da máquina: quem transcreve é o Handy, localmente.

## Desinstalação

```bash
scripts/uninstall-user.sh          # para o serviço; remove unidade, binários, atalhos, KRunner e o hook do Handy
scripts/uninstall-user.sh --purge  # idem, e apaga ~/.config/toolbox (config, temas e secrets.toml)
                                   # e ~/.local/share/toolbox (histórico de clipboard salvo)
```

Se instalou pelo release, use o `./uninstall-release.sh` da pasta do pacote. Para remover também a
regra udev compartilhada, use `./uninstall-release.sh --remove-udev` e confirme quando o script pedir.

Sem `--purge`, a configuração e o histórico salvo ficam, prontos para uma reinstalação. O que o
script **não** remove, por ser seu:

- o login do ChatGPT na carteira: rode `~/.local/bin/toolboxd chatgpt logout` **antes** de
  desinstalar;
- a regra udev:
  `sudo rm /etc/udev/rules.d/70-toolbox.rules && sudo udevadm control --reload && sudo udevadm trigger`;
- o próprio Handy e o histórico dele (`~/.local/share/com.pais.handy/`).

## Backup e reinstalação

Toda a configuração fica em `~/.config/toolbox/`:

| Arquivo | O que é |
|---|---|
| `config.toml` | menu, botões, perfis, ditado, clipboard, controle, Estúdio |
| `themes/*.toml` | temas criados por você |
| `secrets.toml` | chaves de API de provedores (só se você criou; permissão 0600) |

Para levar tudo a outro computador ou guardar antes de formatar:

1. **Exportar:** Configurações → Geral → **Exportar e importar** → Exportar. Gera um único
   `.toml` com a configuração inteira e os seus temas. Chaves e login **não** vão junto.
2. Reinstale o ToolBox (pelo [release](#instalar-pelo-release-recomendado) ou pelos passos 1 a 6
   de [Compilar do código](#compilar-do-código)).
3. **Importar:** Configurações → Geral → Exportar e importar → Importar. O arquivo é validado
   antes de substituir qualquer coisa.
4. Refaça o `toolboxd chatgpt login` e recrie o `secrets.toml`, se usava.

Copiar a pasta `~/.config/toolbox/` inteira também funciona.

## Solução de problemas

Comece sempre por `~/.local/bin/toolboxd doctor`.

- **"mouse … sem permissão" ou "/dev/uinput não gravável":** falta a regra udev (passo 3) ou
  sair e entrar na sessão (passo 4).
- **O menu não abre e o mouse funciona normal:** a sessão não é KDE Plasma Wayland. O log
  (`journalctl --user -u toolboxd`) diz "mouse NÃO capturado" com o motivo, e o `doctor` marca
  o compositor ou o layer-shell como `[FALHA]`.
- **O mouse errado foi detectado, ou há vários mouses:** escolha o mouse em `[input]` com
  `device = "/dev/input/by-id/…-event-mouse"` (veja `ls /dev/input/by-id/`).
- **O ditado não começa:** o `doctor` diz se achou o Handy. Indique o caminho completo em
  `handy.binary` se ele não estiver no `PATH`. A primeira gravação pode demorar enquanto o Handy
  sobe.
- **O ditado grava mas não cola:** ajuste o método de colagem nas configurações do Handy e
  confira `toolboxd handy-hook status`.
- **A IA não reescreve:** carteira (KWallet) trancada ou login ausente; o texto original é colado
  e a bandeja mostra o motivo. Rode `toolboxd chatgpt login` de novo.
- **Sem histórico de clipboard:** precisa do Plasma 6.3 ou mais novo.
- **O serviço não inicia:** `systemctl --user status toolboxd`. A unidade depende do
  `graphical-session.target`, que o Plasma 6 ativa.
- **A compilação falha:** confira `rustc --version` (1.95+) e as dependências da sua distro acima.

## Configuração

```bash
toolboxd init-config   # grava ~/.config/toolbox/config.toml comentado; nunca sobrescreve
```

O arquivo fica em `$XDG_CONFIG_HOME/toolbox/config.toml` (normalmente `~/.config/toolbox/config.toml`).
Todas as seções são opcionais; o que faltar usa o padrão. O daemon **recarrega sozinho** quando o
arquivo muda (também `toolboxd ctl reload` ou "Recarregar configuração" na bandeja). Uma versão
inválida é recusada: a anterior continua valendo e a bandeja avisa até chegar uma válida.

O arquivo gerado documenta cada opção. Exemplo curto:

```toml
[input]
long_press_ms = 250          # 120 a 1500
disable_in_fullscreen = false  # true = gestos desligados em tela cheia
excluded_apps = ["org.kde.krita"]
# game_apps = ["steam_app_*", "gamescope*"]   # opcional: gestos desligados nesses jogos

[buttons]
back = { type = "radial_menu" }
forward = { type = "dictation" }   # modo = dictation.default_mode
# outros papéis: { type = "dictation", mode = "profissional" } | { type = "disabled" }

[[menu.items]]
label = "Terminal"
icon = "utilities-terminal"
action = { type = "launch", command = ["konsole"] }
```

Ações de menu: `launch` (argv, sem shell), `open_url`, `open_path` (caminho absoluto),
`keys` (`combo = "ctrl+shift+t"`), `dictation` (com `mode`), `dictation_cancel`,
`clipboard_history`, `studio` e outras (lista completa no `config.toml` gerado). Submenus com
`[[menu.items.items]]`.

## Gestos

| Botão | Curto (< `long_press_ms`) | Longo (padrão) |
|---|---|---|
| Voltar | voltar (ação original) | menu radial |
| Avançar | avançar (ação original) | ditado enquanto segura, no `dictation.default_mode` |

Durante um ditado começado pelo menu, pela bandeja ou por `toolboxd ctl dictate` (modo
alternância, sem botão segurado), o clique curto em voltar **ou** avançar conclui o ditado e
**não** chega ao app (a página não volta). Segurar voltar ou avançar nessa hora também conclui, sem
abrir o menu. Fora dessa gravação, os botões funcionam como na tabela; o ditado de segurar
avançar não muda. A retenção cai com a parada, o cancelamento ou um erro do Handy e, por
segurança, sozinha depois de 15 min.

O clique curto chega ao app com um atraso igual ao tempo em que o botão ficou pressionado (o
ToolBox precisa esperar para saber se é curto ou longo). Os outros botões e o movimento passam na hora.

## Menu radial

- **Arrastar e soltar:** segure voltar, arraste na direção do item e solte.
- **Centro + clique:** segure voltar e solte sem mover; o menu fica aberto e você clica no item.
  Itens com subitens abrem o submenu.
- **Cancelar:** clique direito (ou clique fora do anel no modo clique). Esc não fecha: o menu
  nunca rouba o foco do teclado do app.
- Abre no monitor do cursor. `toolboxd ctl menu` e a bandeja abrem no modo clique.

## Ferramentas

O menu padrão traz oito itens: Ditado, Copiar, Colar, Área de transferência, **Texto com IA**,
**Ferramentas de texto**, **Imagens** e **Apps** (Terminal e Dolphin). A lista completa das
ações e dos parâmetros está nos comentários do `config.toml` (`toolboxd init-config`).

- **Texto com IA** (`text_ai`): selecione um texto e escolha corrigir, traduzir (pt↔en),
  resumir, mais formal, mais informal ou mais curto. O ToolBox lê a seleção (a primária do
  Wayland; se ela estiver vazia, um Ctrl+C, nunca em terminal nem em app desconhecido), manda à
  IA e cola o resultado no lugar, restaurando o seu clipboard. Usa a mesma conta e as mesmas
  regras de consentimento do ditado.
- **Ferramentas de texto** (`transform`, sem IA e sem rede): caixa (MAIÚSCULAS, camelCase,
  snake_case…), linhas (ordenar, remover repetidas, contar), JSON e YAML (formatar, minificar,
  converter), codificar (Base64, URL, SHA-256, SHA-1, MD5), datas (Unix ↔ data, no fuso local)
  e gerar (UUID, senha, QR code, que vai para o clipboard como imagem). Seleções de até 1 MiB.
- **Imagens**: capturar região ou tela, conta-gotas (HEX no clipboard; `rgb` e `hsl` pela
  config) e copiar o texto de um recorte (OCR).
  - A captura abre o **Spectacle** (`spectacle --region --new-instance`, ou `--current`, só o
    monitor onde está o mouse): a mesma seleção do Meta+Shift+S, com anotação e gravação, mesmo
    com outra janela do Spectacle aberta. Vale a configuração que você já tem nele (copiar,
    salvar), e o `directory` da ação é ignorado. Sem o Spectacle, cai no portal do KDE e salva na
    sua pasta de imagens (`XDG_PICTURES_DIR`: `~/Imagens`, `~/Pictures`…) ou no `directory`.
    OCR e conta-gotas usam sempre o portal.
  - O OCR usa o **Tesseract** local e precisa dos idiomas `por` e/ou `eng` (pacotes em
    [Pacotes por distro](#pacotes-por-distro)). Sem Tesseract, o recorte só vai ao ChatGPT se a
    ação tiver `cloud_consent = true`, e nunca com `consent = false` no provedor `chatgpt`.
  - **Editar imagem copiada** e **PDF copiado**: copie os arquivos no Dolphin (Ctrl+C) e escolha
    converter (PNG/JPEG/WebP), comprimir, reduzir à metade, remover metadados (EXIF/GPS), ou
    juntar, dividir e girar PDFs. A saída é sempre um arquivo novo ao lado do original.
  - Imagens **fixadas na tela** podem ser salvas como PNG em `<pasta de imagens>/ToolBox/`.

Captura, OCR e arquivos rodam num processo auxiliar fora do sandbox do daemon
(`systemd-run --user`, com 1 GB de memória, 60 s, sem rede e sem novos privilégios).

## Linha de comando

```text
toolboxd                      roda o daemon (normalmente pelo systemd)
toolboxd init-config          grava o config.toml comentado (não sobrescreve)
toolboxd doctor               diagnóstico só de leitura; sai com erro se algo essencial falha
toolboxd handy-hook install|status|uninstall   hook de ditado do Handy (opt-in)
toolboxd chatgpt login [--reset]|status|logout conta do ChatGPT para a IA
toolboxd eval-dictation [--modes a,b] [--models x,y] [--repeat n] [--cases filtro]
                              avalia o ditado com o corpus pt-BR (relatório em docs/research/eval/)
toolboxd eval-dictation --list-models          modelos da conta ChatGPT

toolboxd ctl pause | resume | toggle     pausa/retoma os gestos
toolboxd ctl menu                         abre o menu radial (modo clique)
toolboxd ctl reload                       recarrega o config.toml
toolboxd ctl quit                         encerra o daemon (solta o mouse)
toolboxd ctl dictate [modo]               começa um ditado (sem modo: default_mode)
toolboxd ctl dictate-stop                 para o ditado começado pelo ctl
toolboxd ctl dictate-toggle               começa ou para
toolboxd ctl dictate-cancel               cancela gravação ou reescrita (nada é colado)
toolboxd ctl clip                         abre a janela do histórico de clipboard
toolboxd ctl clip-clear                   apaga o histórico (memória e disco, favoritos inclusive)
```

O `ctl` fala com o daemon por `$XDG_RUNTIME_DIR/toolbox.sock` (permissão 0600; nada escuta em
rede). `ctl clip` funciona mesmo com os gestos pausados.

### `toolboxd doctor`

Só lê; não grava nada. Confere binário, `config.toml`, mouse com botões laterais, `/dev/uinput`,
regra udev, daemon e serviço systemd, KWin no D-Bus, protocolos Wayland (layer-shell e
data-control), Handy (onde está e se está rodando; a versão só onde há `pacman`), o hook, os
provedores de IA e as permissões do `secrets.toml`. Testa só os provedores que algum modo usa (um
declarado sem uso não é contatado) e um remoto só com `consent = true`. Nunca mostra a chave nem a
URL inteira. Cada linha sai como `[OK]`, `[AVISO]` ou `[FALHA]`, com dica.

## Ditado

Segure avançar, fale, solte: o Handy grava e transcreve na máquina, o ToolBox reescreve no modo
escolhido (`natural` por padrão) e o Handy cola o resultado.

Pelo menu radial, **Ditado** oferece duas escolhas: **Com IA** (modo padrão, `natural`) e
**Sem IA** (`raw`: o texto do Handy colado como veio, sem reescrita e sem nada sair do
computador). Escolher uma começa a gravar; um clique curto em voltar ou avançar conclui (o clique
não chega ao app). Cancelar sem colar: bandeja ou `toolboxd ctl dictate-cancel`.

### Smart Dictation (modo natural)

Fale como fala; o texto sai como você teria digitado, pronto para WhatsApp, Discord, e-mail ou
documento:

- os pontos que o reconhecimento põe em cada pausa somem e a frase é pontuada pelo sentido
  ("Cara. Eu tava pensando. Que talvez…" vira "Cara, eu tava pensando que talvez…");
- enumeração ("três coisas: primeiro ponto…, segundo ponto…") vira lista numerada, com
  dois-pontos antes; poucos itens curtos ficam na frase;
- mudança de assunto vira parágrafo;
- autocorreções faladas são resolvidas ("dois litros, não, pera, três litros" vira "três
  litros"; também "quer dizer", "na verdade", "corrigindo", "digo", "esquece essa parte");
- o seu jeito de falar fica (mano, cara, tá, pra, a gente); só saem vícios sem função;
- datas, horas, dinheiro, porcentagens, telefones, e-mails e URLs saem formatados;
- "nova linha" e "novo parágrafo", ditos entre pausas, viram quebras (até sem IA disponível);
- nada de travessão, negrito, títulos inventados ou "Claro! Aqui está".

A IA nunca responde nem executa o que você ditou: uma pergunta continua pergunta. Se a resposta
perder uma negação, um número, um nome ou um e-mail do que você disse, ou vier como resposta de
assistente, ela é descartada e o texto original é colado.

Medição: `toolboxd eval-dictation` roda um corpus sintético de 61 casos pt-BR pelo mesmo
pipeline do ditado, na sua conta, e grava o relatório em `docs/research/eval/` (até 200
chamadas por execução; `--list-models` lista os modelos da conta).

### Entrar com a conta do ChatGPT

```bash
toolboxd chatgpt login          # explica o envio, pede [s/N] e abre o login da OpenAI
toolboxd doctor                 # o item "provedor chatgpt" deve sair [OK]
```

O texto ditado vai para a OpenAI pela sua conta. Por isso o `login` explica isso no terminal e
só segue com um "sim" explícito; o aceite fica na carteira de senhas (KWallet), junto do
registro, nunca em arquivo, e o `toolboxd chatgpt logout` o apaga. Sem aceite, nada sai do
computador e o texto original é colado. O modelo que o `toolboxd` cria traz a seção do
provedor com os modos de IA apontando para `chatgpt`, mas **não** declara o aceite por
você: `consent = true` no `config.toml` é a alternativa ao aceite do login, e `consent = false`
revoga mesmo com ele. Se a OpenAI invalidar o registro do ToolBox (por exemplo, depois de
desconectá-lo nas configurações do ChatGPT), `toolboxd chatgpt login --reset` registra de novo
neste computador. O `login` comum recusa uma conta diferente da já conectada; o `--reset` é o
jeito de **trocar de conta**: ele aceita a conta com que você entrar no navegador e substitui a
anterior. A sessão antiga só é sobrescrita na carteira, sem revogação; para revogá-la, rode
`toolboxd chatgpt logout` antes do `--reset`.

```toml
[dictation]
default_provider = "chatgpt"
default_mode = "natural"            # botão de ditado sem `mode`, ctl dictate e bandeja
glossary = ["KDE", "Wayland"]       # grafia aprovada de nomes e siglas

[dictation.providers.chatgpt]
kind = "chatgpt"
# consent = true                    # opcional: o aceite do `chatgpt login` já basta

[[dictation.modes]]                 # modo seu (custom): precisa de `instruction`
id = "custom"
label = "Meu estilo"
instruction = "Escreva como mensagem de WhatsApp curta, sem emojis."
```

**Nada do que você fala se perde.** Se a IA falhar (sem login, sem rede, prazo de 20 s,
resposta suspeita), o texto original é colado assim mesmo e a bandeja mostra o motivo; sem
login, o aviso diz `faça login: toolboxd chatgpt login`; sem o aceite do envio, ele diz como dar
o aceite (rodar o login de novo e confirmar, ou `consent = true`).

Configs com `default_provider = "local"` (ou um modo com `provider = "local"`) continuam
válidas: `local` segue embutido como provedor legado (Ollama em `127.0.0.1:11434`), só não é
mais o padrão.

### Hook do Handy

O Handy 0.10.2 executa `~/.local/share/com.pais.handy/hooks/transcription` depois de cada
ditado e cola o que ele devolver. O ToolBox instala esse hook como link simbólico para o
`toolboxd`:

```bash
toolboxd handy-hook install     # cria o link (exige a pasta do Handy; nunca sobrescreve um hook seu)
toolboxd handy-hook status      # instalado / não instalado / aponta para outro binário / hook seu
toolboxd handy-hook uninstall   # remove só o link do ToolBox
```

Rode com o binário instalado (`~/.local/bin/toolboxd`), não com o de `target/`. Se o daemon
estiver parado, o hook devolve o texto original. Enquanto uma reescrita roda, um novo ditado é
recusado com aviso. O `uninstall-user.sh` remove o hook sozinho.

Modos prontos:

| Modo | O que faz |
|---|---|
| `natural` (padrão) | o texto que você teria digitado (acima) |
| `clean` | conservador: pontuação, maiúsculas e vícios, sem listas nem parágrafos novos |
| `profissional` | registro de trabalho, sem gírias e sem rebuscar |
| `conciso` | o mesmo texto mais curto, sem perder fatos, números, nomes nem negações |
| `programacao` | preserva comandos, caminhos e símbolos ditos |
| `topicos` | tudo em lista |
| `prompt` | transforma o pedido ditado num prompt claro para outra IA (não o responde) |
| `raw` | sem IA: o texto do Handy como veio |
| seu (`custom`) | `[[dictation.modes]]` com `instruction` própria |

Ids antigos continuam valendo: `corrigido` é o `natural`; `plain` e `normal` são o `raw`. Em
terminais (`terminal_apps`), quebras de linha viram espaço, para um Enter colado não executar
nada. Escolha o modo pelo botão, por perfil, pelo submenu "Ditado" do menu ("Com IA" ou "Sem
IA"; o `config.toml` gerado mostra como trocar "Com IA" por um submenu com os modos) ou por
`toolboxd ctl dictate <modo>`. `"post_process"` (o pós-processamento do próprio Handy) continua
aceito, mas não é mais sugerido.

**Alternativa avançada: chave de API** (`kind = "openai_compatible"`: OpenAI, OpenRouter, Groq…) exige
`consent = true`, porque o texto ditado sai do computador, e `https` (http só em loopback). A
chave **nunca** vai no `config.toml`: lá fica só o nome dela, e o valor fica em
`~/.config/toolbox/secrets.toml`, que precisa ser seu e ter permissão 0600 (senão é recusado):

```toml
# config.toml
[dictation.providers.nuvem]
kind = "openai_compatible"
base_url = "https://api.openai.com/v1"
model = "<modelo>"
secret = "nuvem_api"
consent = true

[[dictation.modes]]
id = "profissional"
provider = "nuvem"
```

```bash
install -m600 /dev/null ~/.config/toolbox/secrets.toml
$EDITOR ~/.config/toolbox/secrets.toml     # uma linha: nuvem_api = "<sua chave>"
```

`scripts/uninstall-user.sh --purge` apaga esse arquivo junto com a configuração.

## Histórico de clipboard

Guarda o que você copia (Ctrl+C), texto e imagens, pelo protocolo `ext-data-control` do KWin
(Plasma 6.3+).

- **Abrir:** item "Área de transferência" do menu radial ou da bandeja, ou `toolboxd ctl clip`.
- **Na janela:** digite para filtrar (sem diferenciar maiúsculas e acentos); setas e Enter colam;
  **Shift+Enter cola sem formatação**; F marca favorito; Esc, clique fora, botão direito ou
  Alt+Tab fecham. Clique numa linha cola; na estrela, favorita. Em terminais cola com Ctrl+Shift+V.
- **Só em memória por padrão:** some quando o daemon encerra. Com `persist = true`, vai para
  `~/.local/share/toolbox/clipboard/` (pasta 0700, arquivos 0600); imagens acima de 1 MiB nunca
  vão para o disco. Voltar para `persist = false` apaga a cópia em disco.
- **Nunca entram:** cópias marcadas como senha pelo gerenciador (dica do KDE), cópias feitas em
  `exclude_apps`, textos com cara de chave/token (`ignore_secret_patterns`), o texto que o ditado
  cola e a seleção do mouse (PRIMARY).
- **Limpar tudo**, favoritos inclusive: `toolboxd ctl clip-clear`.

```toml
[clipboard]
enabled = true
persist = false
max_entries = 200
max_total_mib = 64
max_favorites_mib = 32
ttl_days = 30                 # 0 = nunca expira; favoritos não expiram
ignore_secret_patterns = true
exclude_apps = ["org.keepassxc.KeePassXC", "keepassxc", "*bitwarden*", "1password"]
```

## Perfis por aplicativo e jogos

O `app_id` da janela ativa vem do KWin (é a "classe da janela"). Para descobrir o de um app:
botão direito na barra de título → Mais ações → Configurar regras especiais da janela →
"Detectar propriedades da janela"; ou rode o daemon com `RUST_LOG=toolboxd=debug` e veja a linha
`janela ativa`. O primeiro perfil que casar vence; padrões aceitam `*` e `?` e ignoram maiúsculas.

```toml
[input]
excluded_apps = ["org.kde.krita"]          # gestos desligados: os botões fazem só o original
game_apps = ["steam_app_*", "gamescope*"]  # opcional; vazia por padrão

[[profiles]]
name = "terminal"
apps = ["org.kde.konsole"]
buttons = { forward = { type = "dictation", mode = "programacao" } }

[[profiles]]
name = "desenho"
apps = ["org.inkscape.Inkscape"]
disabled = true
```

Um perfil também pode ter um `menu` próprio. Os gestos valem em tela cheia e em jogos: o menu
abre por cima. Com `disable_in_fullscreen`, `game_apps`, `excluded_apps` ou um perfil
`disabled`, eles se desligam e a bandeja mostra "Desligado nesta janela".

## Privacidade e segurança

- **Como funciona a captura:** o ToolBox pega o mouse com botões laterais com `EVIOCGRAB` e
  repassa os eventos por um mouse virtual (`/dev/uinput`); só os botões laterais são
  interpretados. Fora do KDE Plasma Wayland, ele não captura o mouse.
- **Nunca registrado em log:** teclas, conteúdo do clipboard, títulos de janela, texto ditado,
  respostas da IA e chaves. O log guarda só tamanhos, tempos, modos e desfechos.
- O ToolBox **não lê teclados**: só o mouse com botões laterais (e, se ligado, o controle).
- O mouse nunca fica preso: o grab é solto em SIGINT, SIGTERM, panic e quando o processo morre.
- Nada escuta em rede: os sockets ficam em `$XDG_RUNTIME_DIR` com permissão 0600.
- Ações `launch` executam sem shell.
- As ferramentas de texto, imagem e PDF rodam na máquina. A **Texto com IA** manda a seleção
  para o mesmo provedor do ditado; o **OCR** só manda pixels com `cloud_consent = true` na ação.
- O texto ditado vai para a OpenAI (conta do ChatGPT) só depois do seu "sim" no
  `toolboxd chatgpt login` (ou de `consent = true` no `config.toml`); outro provedor remoto, só
  com `consent = true` explícito. O áudio fica na máquina (o Handy transcreve local).
- O daemon lê a carteira sem diálogo, sem ativar o serviço e com prazo de 2 s por chamada: uma
  carteira trancada ou travada só faz o texto original ser colado.
- O **Handy** tem o próprio histórico: guarda as últimas gravações (WAV) e os textos em
  `~/.local/share/com.pais.handy/` (`history.db`). Isso é do Handy, não do ToolBox; ajuste nas
  configurações dele.

## Para desenvolvedores

Leia `AGENTS.md` e `docs/research/00-decisoes.md`. Gates:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Licença

MIT OR Apache-2.0, à sua escolha (`LICENSE-MIT`, `LICENSE-APACHE`). As fontes embutidas são
OFL, com as licenças em `crates/toolbox-radial/fonts/*/OFL.txt`. O pacote do release leva, na
pasta `licenses/`, essas licenças e o `THIRD-PARTY.md` com o código adaptado e as dependências
ligadas nos binários.

O ToolBox usa interfaces geradas a partir dos protocolos Plasma Wayland screencast e blur,
cobertos pela LGPL-2.1-or-later; os testes e exemplos também usam fake-input. Cada release publica
o `ToolBox-<versão>-src.tar.gz`, com as fontes e as dependências. Veja
[como trocar esses protocolos e recompilar](docs/LGPL-recompilar.md) (no pacote dos binários,
`licenses/LGPL-recompilar.md`). É permitida a modificação
para uso próprio e a engenharia reversa para depurar essas modificações.
