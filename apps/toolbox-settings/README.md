# Configurações do ToolBox

Processo separado, aberto pelo Launcher pelo item **Configurações** em **Apps**
ou pela bandeja. A raiz do radial continua compacta. Sem janela, o processo termina;
não há timer periódico. Eframe 0.38 usa glow/EGL, força Wayland e habilita AccessKit
(AT-SPI). A interface usa a Inter Latin-1 OFL já incluída no repositório.

Um lock em `$XDG_RUNTIME_DIR/toolbox-settings.lock` impede duas janelas simultâneas.
Uma segunda chamada termina sem abrir outra janela. O lock não é removido para
evitar corridas entre inodes. A bandeja passa seu caminho por `--config`.

## Persistência e privacidade

- A galeria carrega os temas embutidos pela API pública do radial e até 64 temas
  válidos do diretório `themes` ao lado do config, limitado a 64 KiB por arquivo.
  Links simbólicos e arquivos especiais são recusados; arquivos inválidos geram
  um aviso sem impedir a escolha de outros temas.
- Duplicar grava `base = "..."` e somente os tokens alterados. Nomes reservados,
  herança circular, cores e demais tokens passam pelo `ThemeCatalog` do núcleo.
  A cópia exige um nome novo; nunca substitui um tema existente.
- `toml_edit` preserva os comentários fora do menu substituído e o comentário do
  campo `theme`. Comentários internos do menu podem se perder ao reconstruir a
  árvore. A edição inclui submenus, arraste dentro de cada nível e botões
  Subir/Descer como alternativa acessível.
- O formulário de cada ação usa os tipos e a validação do núcleo. Entradas
  incompletas permanecem no formulário e bloqueiam o salvamento.
- Antes da escrita, o config inteiro passa por `Config::from_toml_str`.
  A persistência usa lock de escrita, detecção de edição externa, backup exclusivo
  `config.toml.bak-<nanos>`, temporário no mesmo diretório, `sync_all`, rename e
  sync do diretório. Arquivos criados têm permissão 0600. Ficam os 10 backups
  mais recentes; nomes fora do formato `<arquivo>.bak-<dígitos>` nunca são apagados.
  Se o `config.toml` for link simbólico (dotfiles), a gravação vai para o alvo e o
  link continua no lugar.
- Após salvar, a janela envia `reload\n` à IPC existente; exige socket 0600 e
  limita a espera a 2 s. A resposta `ok` confirma enfileiramento, não o resultado
  assíncrono da recarga. Se o daemon estiver ausente, a janela informa que o
  arquivo foi salvo, mas a recarga não foi confirmada.
- Nenhum conteúdo do config, clipboard, teclas ou ditado é registrado.

## Integração com a Task 3

A única adaptação necessária após integrar `f4/render` fica em `preview_image`,
em `src/main.rs`. Ela recebe o `Theme` e usa somente a API pública
`toolbox_radial::layout/render`. Nesta branch, essa API ainda não recebe tema:
a prévia mostra a geometria real sem tingimento artificial. A interface declara
essa limitação. Após a integração, passar o tema ao renderer nessa função e
retirar os dois avisos de prévia geométrica. O pixmap usa escala física e é
enviado ao egui como RGBA pré-multiplicado; só é refeito por mudança de estado.

## Verificação

Os testes de persistência, privacidade, herança, validação e IPC usam somente
arquivos e sockets temporários; não abrem janela nem falam com o daemon real.

Verificação manual, com configuração descartável e sem instalar nada:

```bash
systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 env CARGO_BUILD_JOBS=1 cargo build -p toolbox-settings
# Use uma pasta temporária própria, sem substituir a configuração pessoal.
systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 timeout 60s target/debug/toolbox-settings --config /tmp/toolbox-settings-manual/config.toml
```

Conferir: galeria e cópia, seletores de cor, formas/anel/fonte/animação,
arraste e botões, submenus e todos os formulários de ação, arquivo de backup,
edição externa recusada e segunda chamada sem janela duplicada.
Testes de IME/acentos e leitor de tela precisam da interação do usuário;
Orca não foi instalado. Os scripts de instalação foram preparados para incluir
o binário separado, mas não foram executados nesta tarefa.

Resultado dos gates nesta worktree (2026-12-03), todos sob
`systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0`:

- `cargo fmt --all --check`: exit 0.
- `CARGO_BUILD_JOBS=1 cargo clippy --workspace --all-targets -- -D warnings`:
  exit 0, `Finished dev profile` em 3,99 s.
- `CARGO_BUILD_JOBS=1 cargo test --workspace`, três vezes sobre a árvore final:
  **644 passed; 0 failed; 15 ignored** em cada execução (os ignorados já existentes
  requerem integração externa). Compilação: 16,93 s / 0,20 s / 0,16 s.
- `bash -n scripts/install-user.sh scripts/uninstall-user.sh` e
  `git diff --check`: exit 0.
