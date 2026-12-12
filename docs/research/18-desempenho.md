# 18 — Orçamento de desempenho do serviço parado

Medição inicial em 08/12/2026 (leva 3, Task 13), para comparar levas. Limites em
`apps/toolboxd/src/perf.rs` (`BUDGET`) e `apps/toolboxd/tests/perf_budget.rs` (`LIMITS`).

## Como medir

```bash
toolboxd doctor            # linha "desempenho": 10 s no serviço em execução, mouse parado
cargo test -p toolboxd --test perf_budget idle -- --nocapture   # daemon reduzido de teste
```

Despertares = trocas de contexto voluntárias por thread (`/proc/<pid>/task/<tid>/status`).
Memória do limite = residente + swap (o serviço parado tem páginas mandadas para o swap).
Se a thread `toolbox-input` passar de 1 despertar/s, o mouse andou: a captura e o vigia saem
da conta e a linha diz isso. Ponto cego: polling na própria `toolbox-input` passaria por mouse em
movimento, e o teste não cria essa thread; só a taxa escrita na linha, com o mouse parado, o mostra.
Thread que nasce e morre dentro da janela só aparece na CPU.
O `doctor --json` não mede, para não atrasar a página "Primeiros passos" em 10 s.

## Serviço instalado parado

| Medida | Valor | Limite |
|---|---|---|
| Residente + swap | 7,1 + 4,2 MiB | 20 MiB |
| Despertares/s, mouse parado | 2,0 (`blocking-1`) | 10 |
| CPU | 0,0% | 1% |
| Threads | 21 | — |

Cinco medidas seguidas, com load 7–8, deram os mesmos números. Referência anterior do mesmo dia:
9,7 MiB residentes, 25 threads, ~0,3% de CPU, `toolbox-input-w` ~5/s (vigia, só acorda com a
captura ocupada, isto é, com o mouse mexendo) e `blocking-1` ~2/s. A origem do `blocking-1` não
foi investigada.

## Daemon de teste (debug, sem captura, overlay e clipboard)

50 execuções (5 em paralelo, load até 14,5): 50 passaram; 34,4–35,1 MiB residentes (quase tudo
página do executável de debug; anônima ~3,4 MiB), 1,9–2,2 despertares/s, 0,0% de CPU.
Com um timer de 5 Hz inserido de propósito: 7,0/s, reprovado apontando a thread.

Limites do teste: anônima + swap ≤ 12 MiB, ≤ 6 despertares/s, ≤ 1% de CPU. Um timer abaixo de
4 Hz passa no teste; o `doctor` e a comparação com esta tabela são a segunda rede.

## Abrir o seletor de janelas com miniaturas

Não foi remedido aqui (exige compositor). Valores já medidos em KWin isolado, em
[miniaturas de janela](2026-12-08-miniaturas-de-janela.md): página de 8 janelas completa em
194–293 ms a 1920×1080 e 144–197 ms a 800×600; página de 2 janelas em 54–86 ms; nenhum nó ou
thread do PipeWire sobra. Cada miniatura guardada ocupa até 330×206×4 ≈ 266 KiB × escala²
(página de 8: ≈ 2,1 MiB a 1×, ≈ 8,3 MiB a 2×).

Para medir no KWin real (manual), com o serviço em execução:

```bash
p=$(systemctl --user show toolboxd -p MainPID --value)
echo 5 > /proc/$p/clear_refs                      # zera o pico de memória (VmHWM)
grep -E 'VmRSS|VmHWM' /proc/$p/status; awk '{print "ticks", $14+$15}' /proc/$p/stat
# abra o seletor de janelas, espere as miniaturas, feche
grep -E 'VmRSS|VmHWM' /proc/$p/status; awk '{print "ticks", $14+$15}' /proc/$p/stat
```

Cada tick vale 10 ms de CPU. O tempo da página sai no log com `RUST_LOG=debug`
(`página de miniaturas pronta`, campo `page_ms`).
