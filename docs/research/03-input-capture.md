# 03 — Captura global dos botões laterais no Linux/Wayland

Data da consulta: 02/12/2026. Fase 0: pesquisa estática e inspeção local somente de leitura. Nenhum grab, dispositivo virtual, serviço, regra ou script KWin foi ativado. Nenhum commit foi criado.

## Resumo executivo

**Recomendação: inspirar-se no Input Remapper e implementar um adaptador Linux pequeno em Rust; não copiar seu código GPL para um núcleo com licença ainda indefinida.** O caminho que permite suprimir voltar/avançar em um gesto longo é evdev + grab do nó inteiro + reemissão via uinput. Movimento, roda e demais botões devem ser encaminhados imediatamente, enquanto apenas os dois laterais aguardam decisão. Isso introduz passagem pelo processo para todo o nó, mas não deve impor o limiar de hold ao movimento. Ausência de atraso perceptível precisa de medição futura.

**Há uma incompatibilidade no requisito literal:** não se pode entregar o pressionamento original imediatamente e depois suprimi-lo quando o usuário continuar segurando. Um clique curto pode ser emitido assim que soltar, sem esperar o limiar completo; o atraso do press será a duração do clique, e não necessariamente o limiar. A ação original é preservada como par press/release, mas sua temporização muda.

Nesta máquina, o mouse principal é um `/dev/input/eventN`; o usuário não tem acesso de leitura a ele, embora já tenha ACL de escrita em `/dev/uinput`. Portanto, o bloqueio atual é acesso à captura. O grupo `input` seria excessivo; preferir autorização futura limitada ao mouse escolhido. Os portais KDE estão anunciados, mas não equivalem a interceptação seletiva permanente de botões.

## Fontes e licença exata

Clone permitido: `research/repos/input-remapper`, `git clone --depth 50`. HEAD verificado: `e38b3a3113a66fd792b81dd72bcb93d937c0994d` (20/11/2026). Os caminhos abaixo são relativos a esse checkout.

- `pyproject.toml:8`: **GPL-3.0-or-later**, não apenas uma inferência baseada no nome LICENSE; `LICENSE:1` contém GPL v3. Distribuição de derivações exige respeitar copyleft e disponibilização do código correspondente; revisar dependências separadamente.
- `inputremapper/injection/injector.py:317–334`: `_grab_device` usa `device.grab()` e explica que, sem grab, os eventos originais também chegam ao servidor gráfico.
- `inputremapper/injection/injector.py:341` em diante: copia capacidades para um dispositivo virtual; não simplesmente injeta teclas arbitrárias numa API de janela.
- `inputremapper/injection/event_reader.py:160–180`: encaminha eventos não tratados ao uinput, evita repetição EV_KEY de valor 2; listeners/macros executam antes dos handlers.
- `inputremapper/injection/injector.py:515`: liberação explícita com `ungrab()`.
- `inputremapper/injection/global_uinputs.py:61`: gerenciamento dos dispositivos uinput; `readme/macros.md:46,175,393`: wait, hold e if_single exemplificam temporização e condições. Não foi validada uma macro pronta que satisfaça todo o requisito ToolBox.
- `inputremapper/gui/reader_service.py:161`: verifica permissões de leitura e menciona grupo input. `data/input-remapper.policy:8`: execução privilegiada do programa; não importar essa arquitetura integralmente por conveniência.
- Commit `273c774` de 14/11/2026, PR #1352: macro while_eq. Commit `e38b3a3`, PR #1396: tratamento de indisponibilidade do barramento. Nenhum desses commits demonstra latência garantida.

**Duplicação:** sem grab, reemitir eventos já entregues ao compositor gera duas fontes; com grab, reemitir exatamente uma vez os não consumidos evita esse caso. Identificar e excluir os próprios dispositivos virtuais da descoberta impede recaptura e loops. Múltiplas interfaces físicas do mesmo mouse não devem ser capturadas indiscriminadamente.

## Comparação das quatro estratégias

Seja `T` o limiar de hold, `d` a duração entre press/release, e `ε` a soma de leitura, escalonamento, escrita e despacho. Exemplo **hipotético**, não medido: T = 300 ms, clique curto d = 80 ms. A 144 Hz, um quadro dura 6,94 ms; isso não determina o polling USB nem a latência evdev.

| Estratégia | Clique curto | Gesto longo | Movimento e riscos | Decisão |
|---|---|---|---|---|
| (i) Grab total do nó + uinput | Press/release em d + ε; press atrasado cerca de 80 ms no exemplo. Release perto do instante original. | Consome press/release e dispara no T. | Todo evento atravessa o processo; nenhum sleep(T) no loop. Hang pode imobilizar mouse. | Viável como base. |
| (ii) Grab por botão | EVIOCGRAB não recebe código de botão. | Não disponível nessa API. | Filtrar eventos na leitura não filtra o que outros leitores recebem. | Descartar. |
| (iii) Observar sem grab | Evento original passa normalmente. | Também passa: pode navegar antes do T, durante o gesto ou no release, conforme o app. | Sem pipeline de reemissão para movimento, mas o gesto tem efeito colateral. | Só modo opcional com semântica explicitamente diferente. |
| (iv) Adiar só laterais e encaminhar resto por virtual | Mesmo custo dos laterais de (i). | Mesmo consumo de (i). | Se laterais e movimento vêm no mesmo nó, o físico inteiro continua sob grab. Separar em dois virtuais não cria bypass físico. | Política recomendada dentro de (i), segundo virtual apenas se necessário. |

Em (iii), para uma aplicação que sempre trata voltar no press, cada hold causa **um voltar indevido por gesto**, não uma porcentagem medida: com T=300 ms ele pode ocorrer cerca de 300 ms antes do menu. Se o app trata no release, pode ocorrer depois da abertura ou atingir outra superfície focada. Injetar avançar para “desfazer” voltar não restaura formulários, estado JavaScript ou efeitos externos. Mitigações: desativar esses botões no aplicativo, restringir a aplicações sem associação, usar modificador ou botão diferente. Todas mudam requisito ou exigem configuração específica; não prometer cancelamento universal.

(iv) só deixa movimento físico realmente direto quando o hardware o expõe em outro nó que não precisa de grab. Nesta máquina os bits de movimento e mouse estão juntos em `eventN` do mouse; não há evidência de um nó só para BTN_SIDE/BTN_EXTRA. Dois virtuais podem ajudar organização, mas complicam ordenação entre fontes e identificação pelo compositor. Começar com um virtual que espelha o mouse e encaminha o resto sem espera.

## Estratégia Rust proposta — ainda sem código de produto

Núcleo portável: máquina de estados por botão e relógio monotônico; adaptadores Linux para evdev/uinput e KDE. `evdev` 0.13.2 documenta `Device::grab`, `ungrab`, `fetch_events`, `into_event_stream` e tipos uinput. A integração assíncrona é condicionada à feature Tokio; selecionar versão/features e verificar a licença do pacote exato antes da implementação. Tokio é opção para timers/IPC, não condição para captura: thread dedicada + polling também é possível.

Fluxo recomendado:

1. Descobrir por identificação estável e capacidades; não fixar `eventN` do mouse, que muda em reconexão. Confirmar códigos reais em teste autorizado futuro.
2. Abrir físico e criar/configurar virtual antes do grab; confirmar que compositor reconheceu o virtual. Se falhar, deixar físico livre.
3. No press lateral: registrar instante/estado e armar timer, sem encaminhar esse press. Demais eventos seguem imediatamente, preservando frames SYN_REPORT, roda de alta resolução e ordenação dentro do dispositivo.
4. No release antes de T: emitir press + SYN_REPORT + release + SYN_REPORT do botão original. Não assumir que todo aplicativo aceita um par extremamente curto; testar navegadores/jogos e ajustar política se necessário.
5. Em T ainda pressionado: marcar LongConsumed e enviar pedido assíncrono para menu ou Handy. No release, fechar/confirmar menu conforme UX ou enviar segundo toggle do Handy. Não bloquear o encaminhamento enquanto um processo externo inicia.
6. Tratar dois laterais simultâneos, hotplug, suspensão, SYN_DROPPED e botões pressionados durante inicialização. Nunca repetir ação longa em EV_KEY value=2. Em erro, liberar grab e destruir virtual ordenadamente.

**Ditado:** com requisito “curto = avançar”, a primeira chamada Handy só pode acontecer ao atingir T, não no press físico. O trecho inicial de fala antes desse instante pode ser perdido. Fazer uma chamada no press e cancelar no clique curto violaria a ausência de efeito do clique curto e ainda capturaria áudio indevido. Ver relatório 04.

## Fail-safe e latência

O kernel libera o grab quando o cliente evdev fecha; um processo que morreu e teve seus descritores fechados não mantém o grab eternamente. Evidência: `drivers/input/evdev.c`, funções `evdev_grab`, `evdev_ungrab` e caminho de fechamento. **Processo vivo travado** ou descritor herdado ainda aberto é o risco mais sério. Não transferir o fd para subprocessos; usar CLOEXEC. Supervisão independente deve matar/reiniciar trabalhador sem heartbeat e permitir desistir do grab; o loop precisa continuar encaminhando se GUI/Handy falhar. Reservar teclado físico não capturado para recuperação e testar falha com mouse reserva.

Uinput removido ou erro de escrita: abandonar grab imediatamente; manter estado dos botões virtuais, enviar releases possíveis antes da remoção. A recuperação não devolve automaticamente eventos que foram consumidos durante o período de falha. Repress inicial após hotplug exige tratamento; não prometer continuidade perfeita de um clique que estava pressionado.

Issue [#1172](https://github.com/sezanzeb/input-remapper/issues/1172) relata congelamento do mouse por segundos; é relato de risco, não benchmark nem demonstração de causa no ToolBox. Não há medição local de ε. Futuro teste deve medir distribuição p50/p95/p99 de encaminhamento e comparar físico/virtual, inclusive sob carga de CPU/GPU, 144 Hz e mudança de monitores; verificar aceleração, scroll, jogos e reconexão.

## Permissões mínimas e portais

| Opção | Impacto | Avaliação |
|---|---|---|
| Grupo input | Leitura ampla de dispositivos, inclusive teclado e informação sensível; sessão costuma precisar ser renovada. | Evitar como padrão. Não aplicado. |
| Regra udev específica + ACL de sessão/identidade restrita | Pode liberar só interfaces necessárias do mouse identificado; a regra deve resistir a renumeração e não abrir teclado composto por acidente. | Preferência para futura autorização. Não escrita nem ativada. |
| Helper com privilégios mínimos e IPC autenticado | Pode abrir só dispositivo permitido e limitar pedidos da GUI; maior superfície de manutenção. | Considerar se distribuição exigir. Sem GUI root. |
| RemoteDesktop + libei/EIS | Permite emulação autorizada pelo compositor; depende de sessão/capacidades e consentimento. | Não substitui, sozinho, supressão do evento físico. |
| InputCapture + libei/EIS | Captura coordenada pelo compositor em sessão ativada, tipicamente por barreira externa de tela. | Não é API genérica de grab permanente de BTN_SIDE. |

EIS é a ponta servidor do compositor; libei fornece cliente/transportes de entrada emulada/capturada. Ter a biblioteca ou portal instalado não concede acesso. A especificação InputCapture descreve Enable como habilitar captura futura, e não ativá-la imediatamente; não foi demonstrado nela o acionamento arbitrário por botão lateral onde quer que o cursor esteja. Não contornar consentimento. Remover necessidade de grupo input via portal só é opção se a semântica necessária for realmente suportada e testada.

## Janela focada, fullscreen e posição do cursor no KDE

A API de scripts do KWin documenta `workspace.activeWindow`, `Window.fullScreen`, `workspace.cursorPos` e `cursorPosChanged`. **Proposta**, não ativada: pequeno script KDE publica contexto mínimo para serviço local via D-Bus; evitar títulos de janelas quando identidade da aplicação basta. Revalidar contexto antes de abrir menu para não roubar foco em fullscreen ou inserir texto em outra janela.

A introspecção local de `org.kde.KWin /KWin` mostrou `getWindowInfo(s)`, `queryWindowInfo()` e `activeOutputName()`, mas não uma propriedade genérica activeWindow/cursorPos nessa interface. `queryWindowInfo` não foi chamado: não presumir consulta silenciosa da janela focada, pois pode envolver seleção interativa. Script continua proposta que exigiria instalação/ativação autorizada posteriormente.

Cliente Wayland comum recebe coordenadas relativas à sua superfície; integrar deltas evdev não fornece posição global correta diante de aceleração, warp e várias telas. Usar ponte KWin para coordenadas globais lógicas e geometria dos outputs; converter escala fracionária e posições por monitor na camada visual. A existência de cursorPos no compositor não comprova que o toolkit escolhido consegue posicionar uma janela comum ali: layer-shell/integração KDE e foco do overlay ainda precisam de prova específica. Fallback explícito: centro do output ativo.

## Inspeção real desta máquina

Comandos de leitura executados: `id`, `ls -l /dev/input/by-id /dev/uinput`, `getfacl -cp` dos nós indicados, leitura de capacidades sysfs, `test -r/-w`, `pacman -Q`, `command -v` e introspecção D-Bus. Saídas relevantes:

```text
uid=<uid>(usuario) gid=<gid>(usuario)
grupos: usuario e grupos de sessão comuns (sem o grupo input)
kwin 6.8.3-3.1
plasma-workspace 6.8.3-1.1
xdg-desktop-portal-kde 6.8.3-1.1
/dev/uinput: crw-rw----+ root root 10,223
ACL /dev/uinput: o usuário da sessão tem rw (uaccess); grupo e outros sem acesso
ACL dos nós do mouse: só dono e grupo (sem entrada para o usuário da sessão)
test -r /dev/input/eventN: exit 1 (não legível)
test -w /dev/uinput: exit 0 (gravável)
command -v cargo rustc: nenhum caminho encontrado
```

Os links em `/dev/input/by-id` do mouse USB com botões laterais conferem com o contexto: a interface de mouse (`event-mouse`), uma interface de teclado do próprio mouse (`if01-event-kbd`) e uma terceira interface (`event-if02`), cada uma com seu `/dev/input/eventN`, além de `mouseN` e três nós `hidrawN`. Outros periféricos USB (áudio, microfone, teclado e controle) também apareceram; não foram abertos para captura.

```text
eventN (mouse) nome: <nome do mouse>; key: ffff0000 0 0 0 0; rel: 1943
eventN (if01-kbd) nome: <nome do mouse>; key: 1000000000007 ff9f207ac14057ff febeffdfffefffff fffffffffffffffe; rel: 0
eventN (if02) nome: <nome do mouse>; key: 0; rel: 0
```

No layout de bitmap desta máquina, `eventN` do mouse anuncia faixa de botões de mouse que inclui BTN_SIDE/BTN_EXTRA (bits 275/276); isso **não prova qual botão físico produz cada código**. Não foi pedido ao usuário que apertasse botões e nenhum evento foi lido. O arquivo `/usr/share/xdg-desktop-portal/portals/kde.portal` anuncia InputCapture e RemoteDesktop; não foi iniciada sessão para validar funcionamento.

## Pendências e recomendação final

**Inspirar:** padrões de grab, forwarding, hotplug e macros do Input Remapper. **Não forkar por padrão:** seria carregar daemon Python, GUI e GPL para uma necessidade pequena em Rust. Reusar como ferramenta externa só se uma prova futura mostrar que macros/IPC satisfazem as duas ações sem fragilizar o fail-safe.

Aprovações futuras necessárias, apenas documentadas: acesso persistente e restrito ao nó do mouse; eventual instalação/ativação de ponte KWin; testes reais com grab/uinput. Decisões de produto pendentes: T e comportamento em fullscreen; aceitar atraso de d no press curto; ditado longo em toggle ou enquanto segurado; política em perda de contexto.

## Referências

- [Input Remapper no commit auditado](https://github.com/sezanzeb/input-remapper/tree/e38b3a3113a66fd792b81dd72bcb93d937c0994d), caminhos e linhas acima.
- [Kernel: uinput](https://docs.kernel.org/input/uinput.html).
- [Kernel: evdev.c](https://github.com/torvalds/linux/blob/master/drivers/input/evdev.c), consultado em 02/12/2026; master é móvel.
- [evdev Rust 0.13.2: Device](https://docs.rs/evdev/0.13.2/evdev/struct.Device.html).
- [libei/EIS](https://libinput.pages.freedesktop.org/libei/).
- [Portal InputCapture](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.InputCapture.html) e [RemoteDesktop](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html).
- [KWin scripting API](https://develop.kde.org/docs/plasma/kwin/api/).
- [Input Remapper issue #1172](https://github.com/sezanzeb/input-remapper/issues/1172).
