# Spike de miniatura de janela no KWin

Da raiz do ToolBox, numa máquina Linux com aceleração OpenGL:

```bash
python3 -u research/spikes/janela-miniatura/run.py
```

Requer KWin Wayland, D-Bus, PipeWire, WirePlumber, Qt 6 Wayland, PySide6, KService
(`kbuildsycoca6`), `curl`, compilador C, `pkg-config`, `wayland-scanner` e
GStreamer com `pipewiresrc`, `videoconvert` e os headers de app e vídeo. O
runner baixa o XML LGPL-2.1-or-later do protocolo de uma revisão fixa do KDE e
gera os bindings em um diretório temporário.

O KWin virtual tem duas saídas e dois espaços de trabalho. Wayland, D-Bus e
PipeWire usam soquetes privados. O teste limita sua duração a 90 s e cria a
declaração `.desktop` apenas no diretório XDG temporário. O cliente recebe os
UUIDs de oito janelas sintéticas e verifica cores conhecidas. As miniaturas
ficam em memória. A saída contém tempos, contagens, RSS e a confirmação da
remoção dos nós PipeWire.

Para verificar a saída de uma execução anterior:

```bash
python3 research/spikes/janela-miniatura/verify.py < saida-do-spike.txt
```

Os números, as limitações e a decisão estão no
[relatório da Task 15](../../../docs/research/2026-12-08-miniaturas-de-janela.md).
