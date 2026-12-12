# Task 15 — Miniaturas de janela no KWin

**Decisão para a Task 16.** O anel P2 é viável no KWin 6.8.3 para clientes nativos. Abra o radial com ícone grande e título, substitua cada ícone pelo primeiro quadro válido assim que chegar e encerre os streams da página. A captura de oito janelas entregou a primeira miniatura em 65–91 ms por abertura e completou a página em 98–114 ms. É uma espera perceptível diante dos 19–23 ms já medidos para apresentar o radial. Oito streams contínuos funcionaram, com cerca de 18% de um núcleo somando cliente, KWin, PipeWire e WirePlumber. Se o P2 precisar de movimento contínuo, valide primeiro um único stream para a janela apontada, ativo apenas enquanto o radial estiver aberto. [Latência do overlay da Fase 0](08-spike-overlay.md)

## Protocolo e permissão

O spike passou `String(w.internalId)` obtido por script do KWin, a mesma origem do ID usado pela Task 12, a `stream_window(uuid, hidden)` do `zkde_screencast_unstable_v1`. O KWin encontrou a janela pelo UUID e criou um nó PipeWire. O cliente se conectou pelo serial do objeto, informado pelo protocolo v6. Cada janela tinha uma cor identificadora própria e uma faixa que mudava de cor a cada pintura. O teste verificou a cor do alvo e, nas capturas contínuas, que os quadros posteriores mudaram de verdade. [XML do protocolo](https://github.com/KDE/plasma-wayland-protocols/blob/18afc45c092857e998c890afce1e7e71f808d819/src/protocols/zkde-screencast-unstable-v1.xml) · [Implementação de streamWindow no KWin 6.8.3](https://github.com/KDE/kwin/blob/v6.8.3/src/plugins/screencast/screencastmanager.cpp#L53-L72)

O mesmo executável capturou a mesma janela **sem declaração** (36,13 ms) e **com declaração** (46,43 ms), após criar um `.desktop` temporário com `Exec` apontando para o executável e rodar `kbuildsycoca6 --noincremental`. As duas capturas ocorreram sem diálogo, em um D-Bus privado sem ativação de serviços do portal. No KWin 6.8.3, o filtro entrega esse global ao cliente nativo e o oculta para clientes classificados como sandbox. O Spectacle 6.8.3 ainda declara `X-KDE-Wayland-Interfaces=org_kde_plasma_window_management,zkde_screencast_unstable_v1`. No KWin 6.7.0, o código consulta a declaração para liberar a interface. Essa versão foi verificada por leitura do código. Se precisar atendê-la, valide a declaração para o executável que de fato abre a conexão Wayland. O próprio XML avisa que se trata de um protocolo interno e sujeito a mudanças incompatíveis. [Filtro 6.8.3](https://github.com/KDE/kwin/blob/v6.8.3/src/wayland_server.cpp#L130-L165) · [Filtro 6.7.0](https://github.com/KDE/kwin/blob/v6.7.0/src/wayland_server.cpp#L124-L200) · [Declaração do Spectacle](https://github.com/KDE/spectacle/blob/v6.8.3/desktop/org.kde.spectacle.desktop.cmake)

## Resultados medidos

Ryzen 5 5500, Radeon RX 6600 com OpenGL radeonsi, KWin 6.8.3 virtual com duas saídas de 1920×1080 a escala 1 e dois espaços de trabalho. PipeWire 1.6.12, WirePlumber 0.5.19, GStreamer 1.28.9 e Qt 6.12.1. O cronômetro começa antes do primeiro pedido Wayland e termina depois de validar e reduzir o quadro para a caixa da miniatura. Inclui criação do nó e negociação do PipeWire. A abertura do radial e a apresentação na tela ficaram fora da medição.

| Cenário | Primeiro quadro válido | Quadros válidos e distintos |
|---|---:|---:|
| Janela normal, sem declaração | 36,13 ms | 1 |
| Mesma janela com declaração | 46,43 ms | 1 |
| Janela minimizada, 1 s | 29,43 ms | 16 |
| Janela no outro espaço de trabalho, 1 s | 34,19 ms | 16 |
| Janela na segunda saída, 1 s | 23,18 ms | 17 |
| Oito janelas, um quadro por janela, 5 aberturas | 64,82 / 91,12 / 113,65 ms (mín. / p50 / máx., 40 quadros) | 8 por abertura |
| Oito janelas, streams contínuos, 3 rodadas de 5 s | 68,98 / 89,73 / 117,03 ms (mín. / p50 / máx., 24 primeiros quadros) | 77–78 por janela e rodada |

O script do KWin conferiu os estados especiais antes e depois dos três streams. Em cada rodada de quadro único, o cliente copiou e reduziu uma imagem por janela, desmontou o consumidor e enviou `close` no Wayland. O `pw-dump` privado confirmou a retirada dos oito nós da página. O caminho sempre cria um stream curto para obter o quadro. O KWin rende a própria superfície da janela, mantendo-a apta à renderização fora da tela durante a captura, o que explica a atualização nos casos minimizado e fora do espaço ativo para a fixture. [WindowScreenCastSource no KWin](https://github.com/KDE/kwin/blob/v6.8.3/src/plugins/screencast/windowscreencastsource.cpp)

### CPU e memória

- **Oito contínuas.** O cliente usou 7,1–7,3% de um núcleo. KWin usou 9,38–9,77%, PipeWire 0,39–0,59% e WirePlumber 0,98%. A soma por rodada foi de 18,0–18,3% de um núcleo. A referência sem streams, com as mesmas oito janelas animadas, foi de 1,79% no KWin e 0,00% nos outros dois processos. As três rodadas mediram cerca de 15,5 quadros/s por janela.
- **Oito quadros únicos.** Cada abertura consumiu 97–102 ms de CPU no cliente, incluindo inicialização do GStreamer, e 101–117 ms de tempo de captura até fechar os streams. A primeira miniatura de cada abertura chegou em 64,82–90,65 ms. A última chegou em 98,45–113,65 ms.
- **Memória por quadro.** O buffer BGRA mapeado de 960×576 tinha 2.211.840 bytes (2,11 MiB). A caixa de 400×225 em BGRA reservou 360.000 bytes (351,56 KiB) por miniatura, ou 2,75 MiB por página de oito. O pico de RSS do cliente foi de 18,3–20,3 MiB com uma janela, 26,1–33,8 MiB com oito quadros únicos e 31,0–36,6 MiB com oito streams contínuos. Nas rodadas contínuas, o pico de RSS subiu cerca de 57 MiB no KWin e 22–24 MiB no PipeWire em relação ao início de cada rodada.

CPU do cliente vem de `getrusage` sobre o processo. Para os serviços, a amostra usa ticks de `/proc/<pid>/stat` antes e depois de cada rodada. O RSS dos serviços é amostrado de `/proc/<pid>/status` a cada ≈100 ms e pode omitir picos curtos. RSS inclui bibliotecas e páginas compartilhadas e pode contabilizar o mesmo buffer em processos diferentes. O uso de VRAM e o custo de janelas com dimensões, escala ou frequência de atualização maiores ficaram fora da medição.

## Comportamento proposto para a Task 16

1. Desenhar o anel e permitir seleção desde o primeiro quadro do overlay. Abrir streams só para os IDs das oito janelas da página visível e atualizar os cartões à medida que as imagens chegarem.
2. Encerrar o stream ao obter o quadro, ao trocar de página, ao fechar o radial ou ao expirar um prazo curto. Descartar as imagens ao fechar o radial. Manter ícone grande e título quando o global estiver indisponível, a janela sumir ou vier sem quadro.
3. Tratar o protocolo como integração específica do KWin. O crate `wayland-protocols-plasma` 0.3.12, já presente em `toolbox-linux`, expõe `stream_window` pela versão 4 do XML. O serial medido neste spike exige a versão 6. Para usar o serial no produto, verifique primeiro a disponibilidade de um binding Rust atualizado.
4. O portal ScreenCast pode compartilhar janelas se o backend oferecer esse tipo de fonte. `Start()` normalmente pede seleção e consentimento, e tokens de restauração retomam fontes autorizadas que ainda estejam disponíveis. Serve para uma ação de compartilhamento explícita. Para o radial, a alternativa imediata em um ambiente sem o protocolo é ícone grande com título. [Portal ScreenCast](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html#selectsources)

## Reprodução e limites

```bash
python3 -u research/spikes/janela-miniatura/run.py
```

A execução de referência saiu com código 0 e imprimiu:

```text
states minimized=true other_desktop=true other_output=true
summary case=oito-uma-vez n=40 min_ms=64.82 p50_ms=91.12 max_ms=113.65
summary case=oito-continuas n=24 min_ms=68.98 p50_ms=89.73 max_ms=117.03
renderer=AMD Radeon RX 6600 (radeonsi, navi23, ACO, DRM 3.64, 7.3.6-3-cachyos)
verify: declaração, quadros por UUID, estados e oito janelas conferidos
```

A prova rodou como usuário comum e capturou apenas as janelas sintéticas do KWin virtual. Nenhuma imagem foi escrita ou registrada e o `.desktop` instalado e o serviço ToolBox ficaram intactos. O spike usa C, Python e bindings gerados a partir do XML LGPL-2.1-or-later em diretório temporário. Nenhum código de implementação do KWin ou do Spectacle foi incorporado. Sessão real, monitores com escalas diferentes, Flatpak/Snap, XWayland e aplicativos que suspendem a própria pintura ficaram fora do teste. [Código e dependências do spike](../../research/spikes/janela-miniatura/README.md)

Na primeira tentativa, o barramento privado ainda permitia ativação automática de portais e o WirePlumber recebeu uma recusa do BlueZ ao tentar registrar um perfil. A tentativa terminou antes de abrir qualquer stream. O runner final usa um D-Bus privado sem ativação, bloqueia o acesso ao barramento de sistema e usa apenas o perfil de política do WirePlumber.

## Task 16 — Integração Rust no seletor P2

O seletor mantém a preferência por botão em `window_switcher`. O valor existente `radial` abre **Apps e janelas** e é a escolha inicial ao selecionar **Radial do ToolBox**. O valor `radial_thumbnails` abre **Miniaturas** e percorre a lista de janelas por ordem de uso, sem agrupamento por aplicativo. As duas opções usam a mesma ação de foco, com a mesma preferência de trazer a janela para o monitor do mouse.

**PipeWire.** O crate `pipewire` 0.10.1 tem licença MIT, exige Rust 1.80 e expõe o descritor do laço, os eventos de streams e os buffers SPA mapeados. O overlay escuta esse fd no `poll(2)` que já usa para Wayland e comandos. O build para Linux precisa de `libpipewire-0.3` e dos cabeçalhos de desenvolvimento localizáveis por `pkg-config`, além de `libclang` para o bindgen (verificados em `scripts/install-user.sh` e documentados em `README.md`). O seletor negocia vídeo RGB/BGR de quatro bytes por pixel em memória acessível à CPU. O primeiro quadro utilizável é reduzido por média por área (box filter) para caber no tamanho físico do cartão apontado (`330×206` × escala da tela, desenhado com `FilterQuality::Bilinear` para preservar legibilidade de texto) e encerra tanto o consumidor PipeWire quanto o produtor Wayland. Uma página tem seu próprio cliente e prazo de 350 ms. Troca de página, cancelamento, seleção e fechamento desfazem a captura pendente. [pipewire-rs](https://gitlab.freedesktop.org/pipewire/pipewire-rs)

**Protocolo.** O crate `wayland-protocols-plasma` 0.3.12 (MIT) passou de `dev-dependencies` para dependência de produto em `toolbox-linux`; o XML upstream do `zkde_screencast_unstable_v1` usado para gerar os bindings tem licença `LGPL-2.1-or-later` (não GPL; decisão aceita). O binding atual suporta a versão 4: o KWin 6.8.3 entrega `created(node)`, enquanto a versão 6 entrega também `serial` diretamente e deprecia o ID. Para aproveitar o binding já disponível sem manter uma cópia local do XML, o produto cruza o ID de `created` com o `object.serial` do registro PipeWire e conecta pelo serial. Se o ID observado desaparecer dentro da página, o lote descarta futuras reutilizações dele. O consumidor desativa substituição, reconexão e mudança de destino. Como no protocolo v4, a associação inicial continua dependendo de observar o nó correspondente no registro; só uma futura versão do binding com o evento `serial` da v6 eliminaria de vez essa resolução intermediária. [XML v6](https://github.com/KDE/plasma-wayland-protocols/blob/18afc45c092857e998c890afce1e7e71f808d819/src/protocols/zkde-screencast-unstable-v1.xml) · [Propriedades do PipeWire](https://pipewire.pages.freedesktop.org/pipewire/page_man_pipewire-props_7.html#sec_session_manager_properties)

O laço de Wayland também passou a aceitar `WouldBlock` na leitura após o `poll`. Uma execução isolada recebeu esse retorno enquanto o KWin entregava os eventos da captura e encerrou o overlay. O backend do Wayland documenta `WouldBlock` quando ainda não há evento inteiro disponível. O laço volta à espera mantendo a sessão.

**Barreira de sincronização na troca de página.** Em testes isolados a 1920×1080, trocar de página enquanto os streams da página anterior ainda estavam abertos fazia o PipeWire reciclar imediatamente os mesmos IDs de nó que o KWin acabara de desmontar. Sem uma barreira, o registro do novo cliente via o nó antigo seguido de `global_remove` e envenenava o ID reciclado antes do novo nó aparecer. O produto agora espera um `wl_display.sync` quando houve `close` de streams anteriores e faz um `core.sync(0)` no PipeWire (ambos assíncronos no `poll(2)`, sem bloquear) antes de emitir os novos `stream_window`. Nós pré-existentes antes de `core.done` são ignorados e apenas IDs criados e removidos dentro da própria página deixam de ser reaproveitados. Essa barreira reduz fortemente a janela de colisão na reciclagem de IDs sob v4, mas não a elimina de forma absoluta contra criações concorrentes de outros clientes — o que só o `serial` nativo da v6 resolveria por completo.

### Medições do produto no KWin isolado

Autoteste `overlay::thumbnail_live::live_thumbnails_isolated` em build de debug (`cargo test -p toolbox-linux --lib --no-run`) via `python3 -u research/spikes/janela-miniatura/run.py --product <binário> <L> <A>`, com dez janelas sintéticas (8 na página 1, 2 na página 2, janela 8 na segunda saída):

| Resolução | Abertura 1–3 (`page_ms`, 8 janelas, box filter) | Página 2 (`page_ms`, 2 janelas) | Nós PipeWire após quadro / após fechar | Threads (`/proc/self/task` antes → depois, `pw-*`) | Troca pendente (WirePlumber parado) | Prazo de 350 ms |
|---|---:|---:|---|---|---|---|
| `1920×1080` | 293,01 / 207,36 / 194,09 ms | 85,96 ms | 0 / 0 | 7 → 7 (`pw-* = 0`) | pág. 1 = 16 nós → pág. 2 = 4 nós disjuntos → fechar = 0 | 16 nós → 0 após prazo |
| `800×600` | 197,48 / 144,41 / 148,39 ms | 54,18 ms | 0 / 0 | 7 → 7 (`pw-* = 0`) | pág. 1 = 16 nós → pág. 2 = 4 nós disjuntos → fechar = 0 | 16 nós → 0 após prazo |

Nas duas resoluções, o autoteste conferiu por `org.kde.KWin.ScreenShot2` em memória (nenhuma imagem em disco ou log) que: (1) o anel aparece imediatamente com cartão de reserva antes das miniaturas chegarem; (2) cada um dos oito cartões exibe a cor da janela correta; (3) a roda troca para a segunda página com as janelas 8 e 9; (4) apontar cresce o cartão com a cor de foco; (5) escolher foca a janela 8 e a traz da segunda saída para o monitor do cursor; (6) soltar no centro e pressionar Esc pela própria surface cancelam; e (7) zero nós e zero threads do PipeWire (`/proc/self/task`) restam abertos após o primeiro quadro, após expirar o prazo ou após fechar o radial.
