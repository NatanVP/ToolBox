# Trocar o componente LGPL e recompilar o ToolBox

O ToolBox usa interfaces geradas a partir dos protocolos Plasma Wayland *screencast* e *blur*,
cobertos pela LGPL-2.1-or-later. Os testes e exemplos também usam *fake-input*. Os créditos e a
licença estão em `licenses/THIRD-PARTY.md` e na pasta de `wayland-protocols-plasma` em
`licenses/crates/`, no pacote dos binários. O arquivo de fontes de cada versão inclui os
protocolos e o necessário para modificá-los e recompilar os executáveis. É permitida a
modificação para uso próprio e a engenharia reversa para depurar essas modificações.

O código próprio do ToolBox continua sob MIT OR Apache-2.0.

## 1. Pegue as fontes da versão

Na página do release, baixe `ToolBox-<versão>-src.tar.gz` e `SHA256SUMS`:

```bash
v=0.1.0
awk -v archive="ToolBox-$v-src.tar.gz" '$2 == archive && NF == 2' SHA256SUMS | sha256sum --check --strict &&
    tar -xzf "ToolBox-$v-src.tar.gz" &&
    cd "ToolBox-$v-src"
```

Precisa do Rust 1.95+ e das bibliotecas de compilação listadas no `README.md`. As crates vêm em `vendor/`, e `.cargo/config.toml` faz o cargo usá-las:
nada é baixado.

## 2. Copie a crate e aponte o projeto para a cópia

```bash
mkdir -p modificado
cp -R vendor/wayland-protocols-plasma-0.3.12 modificado/wayland-protocols-plasma
sed -i 's/^exclude = \["research"\]/exclude = ["research", "modificado"]/' Cargo.toml
cat >>Cargo.toml <<'PATCH'

[patch.crates-io]
wayland-protocols-plasma = { path = "modificado/wayland-protocols-plasma" }
PATCH
```

## 3. Modifique e regenere

Os protocolos estão em
`modificado/wayland-protocols-plasma/plasma-wayland-protocols/src/protocols/`:
`zkde-screencast-unstable-v1.xml`, `blur.xml` e `fake-input.xml`. O código de cliente é gerado a
partir deles durante a compilação, pelo `wayland-scanner`. Depois de editar um XML numa árvore já
compilada, force a geração de novo:

```bash
cargo clean --release -p wayland-protocols-plasma
```

## 4. Recompile os três executáveis

Sem `--locked`: a troca da crate atualiza o `Cargo.lock` local.

```bash
cargo build --release --offline -p toolboxd -p toolbox-settings
ls target/release/toolboxd target/release/toolbox-settings target/release/toolbox-studio
```

Para usar, copie os três para `~/.local/bin/` (depois de instalar o ToolBox) e rode
`systemctl --user restart toolboxd`.
