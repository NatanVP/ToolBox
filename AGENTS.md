# AGENTS.md — regras para agentes de IA no ToolBox

O ToolBox é uma central de produtividade desktop em Rust, acionada pelos botões laterais do mouse: clique curto faz a ação original, pressionamento longo abre o menu radial ou o ditado (Handy). Primeira plataforma: KDE Plasma 6 Wayland. Núcleo portável para Windows e macOS no futuro.

Antes de mexer em qualquer coisa, leia `docs/research/00-decisoes.md`. As decisões D1–D11 valem até que um novo documento as substitua com evidência.

## Estrutura

| Caminho | Papel | Pode depender de SO? |
|---|---|---|
| `crates/toolbox-core` | Config, menu, ações, eventos, máquina de gestos | **Não** |
| `crates/toolbox-radial` | Geometria, seleção por direção e desenho (tiny-skia) do menu | **Não** |
| `crates/toolbox-linux` | evdev/uinput, overlay layer-shell, ponte KWin, execução de ações | Sim (Linux) |
| `apps/toolboxd` | Daemon: liga tudo, IPC local, logs | Sim |
| `research/spikes/*` | Spikes da Fase 0: referência, **não** código de produto | — |
| `research/repos/` | Clones de referência (ignorados pelo git) | — |
| `docs/research/` | Relatórios e decisões | — |
| `docs/superpowers/plans/` | Planos de implementação | — |

Não crie crates novos sem necessidade comprovada. Código específico de plataforma fica atrás de tipos do `toolbox-core`.

## Gates obrigatórios (rodar antes de dizer "pronto")

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

- Sem a saída real desses comandos, a tarefa não está pronta.
- Não silencie lints (`#[allow]`) nem desative testes para passar. Um `#[allow]` precisa de comentário com o motivo.
- Avisos `unused workspace dependency` são aceitáveis só enquanto o crate que vai usar a dependência ainda não foi implementado.

## Regras de código

- **Desempenho:** nada de polling, timers periódicos ou renderização com o menu fechado. Use `poll(2)` com timeout só enquanto houver prazo pendente. Sem Tokio, salvo decisão registrada.
- **Dependências:** cada nova dependência precisa de uma linha no `Cargo.toml` dizendo por que existe. Prefira `default-features = false`. Proibido: Electron, webview, GPL/AGPL ou licenças não comerciais.
- **Erros:** nada de `unwrap()`/`expect()` fora de testes, exceto invariantes óbvias e comentadas. Erros de integração viram `DaemonEvent::IntegrationError` e log, sem derrubar o daemon.
- **Logs:** `tracing`, com campos estruturados. Nunca registre teclas, conteúdo do clipboard, títulos de janela ou texto ditado.
- **Unsafe:** só em `toolbox-linux`, em funções pequenas, com comentário `// SAFETY:`.
- **Testes:** lógica pura (gestos, geometria, config) com testes unitários. Integração com hardware ou compositor tem modo de autoteste ou é documentada com o comando manual.
- **Idioma:** comentários e documentação em português com acentos corretos; identificadores em inglês.

## Segurança do usuário (inegociável)

- O mouse do usuário nunca pode ficar preso. Todo grab de evdev solta em SIGINT, SIGTERM, panic e travamento do laço (watchdog). Testes ao vivo rodam com duração máxima.
- Não registre teclado. O ToolBox nunca abre dispositivos de teclado para leitura.
- Nada roda como root. Não altere udev, grupos, configuração do KDE ou do sistema sem autorização explícita do usuário.
- A IPC local é um socket Unix em `$XDG_RUNTIME_DIR` com permissão 0600. Nada escuta em rede.
- Ações `launch` executam sem shell (`Command` com argv). Nunca interpole texto do usuário num shell.
- Nunca imprima arquivos de configuração ou credencial inteiros (`*.json` de `~/.config`, `~/.local/state`, `.env`, `auth*`, `*credentials*`). Use `jq 'paths'`, `stat` ou `grep -c`. Se um segredo aparecer, pare e avise.

## Licenças e reuso

- ToolBox: **MIT OR Apache-2.0**.
- Pode adaptar código MIT (CursorPie, Kando, Handy, PowerToys) **com atribuição** no topo do arquivo: projeto, URL, commit e licença.
- **Não copie** código do Input Remapper (GPL-3.0) nem do DevKit do Sign in with ChatGPT (licença não comercial). Inspirar-se no comportamento é permitido.

## Git

- Uma tarefa do plano é igual a um commit, com a mensagem exata que o plano indica.
- Só o orquestrador faz commit. Trabalhadores entregam a árvore com os gates verdes e um resumo.
- Não faça commit de `target/`, `research/repos/`, logs grandes ou segredos.
