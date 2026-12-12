#!/usr/bin/env bash
# Monta o pacote do release a partir de binários já compilados: usado pelo workflow
# .github/workflows/release.yml e pelos testes do instalador (com binários falsos).
#
# Uso: scripts/package-release.sh <versão> <pasta dos binários> <pasta de saída>
# Gera <saída>/ToolBox-<versão>-linux-x86_64.tar.gz e <saída>/SHA256SUMS.
# Precisa de `cargo` e `jq`: as licenças das crates saem do `cargo metadata` do Cargo.lock.
set -euo pipefail

[[ $# -eq 3 ]] || { sed -n '5,6p' "$0" >&2; exit 2; }
version=$1
bins=$2
out=$3
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+([.+-][0-9A-Za-z.+-]+)?$ ]] \
    || { echo "versão inválida: $version" >&2; exit 2; }

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
name="ToolBox-$version-linux-x86_64"
mkdir -p -- "$out"
out=$(cd -- "$out" && pwd)
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
root="$stage/$name"

mkdir -p -- "$root/bin" "$root/packaging/linux"
for bin in toolboxd toolbox-settings toolbox-studio; do
    install -m755 "$bins/$bin" "$root/bin/$bin"
done
# Inclui a árvore hicolor junto com as unidades, regras e entradas.
cp -R -- "$repo/packaging/linux/." "$root/packaging/linux/"
install -m755 "$repo/scripts/install-release.sh" "$repo/scripts/uninstall-release.sh" "$root/"
install -m644 "$repo/scripts/install-common.sh" "$repo/README.md" \
    "$repo/LICENSE-MIT" "$repo/LICENSE-APACHE" "$root/"

# Licenças do que vai embutido nos binários: as fontes (OFL exige o texto em cada cópia) e as
# crates ligadas neles.
licenses="$root/licenses"
for font in "$repo"/crates/toolbox-radial/fonts/*/OFL.txt; do
    family=${font%/OFL.txt}
    install -Dm644 -- "$font" "$licenses/fonts/${family##*/}/OFL.txt"
done

cat >"$licenses/MIT.txt" <<'MIT'
MIT License

Copyright (c) os autores indicados em THIRD-PARTY.md e no aviso de cada dependência.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
MIT

cat >"$licenses/THIRD-PARTY.md" <<'INDEX'
# Componentes de terceiros nos binários do ToolBox

O ToolBox é MIT OR Apache-2.0 (`../LICENSE-MIT`, `../LICENSE-APACHE`). Os binários também levam
o material abaixo, cada um sob a sua própria licença.

## Fontes (SIL Open Font License 1.1)

Um `OFL.txt` por família em `fonts/`, com o aviso de autoria. Inclui a Fira Sans (subconjunto
renomeado ToolBox Labels), da Mozilla Foundation e outros.

## Código adaptado

- CursorPie (https://github.com/sebastvnd/cursorpie, commit
  e68b6e4bcded4786bcce7201044ca7dfc5b050a3), MIT, Copyright (c) 2026 Sebastvnd. Texto em
  `MIT.txt`.
- Exemplo `simple_layer` do Smithay client-toolkit 0.19.2, MIT, Copyright (c) 2018 Victor
  Berger. Texto em `MIT.txt`.

## Biblioteca padrão do Rust

MIT OR Apache-2.0, Copyright (c) The Rust Project Contributors.

## Crates

Os avisos de cada uma ficam em `crates/<pasta>/`, no mesmo caminho que têm dentro da crate. Os
que a crate publicada não traz foram copiados do repositório de origem (veja o `ORIGEM.txt`).

## Protocolos do Plasma (LGPL-2.1-or-later)

O ToolBox usa interfaces geradas a partir dos protocolos Plasma Wayland screencast e blur,
cobertos pela LGPL-2.1-or-later. Os testes e exemplos também usam fake-input. A licença está em
`crates/`, na pasta de `wayland-protocols-plasma`
(`plasma-wayland-protocols/LICENSES/LGPL-2.1-or-later.txt`).

- `protocols/zkde-screencast-unstable-v1.xml`: Copyright (C) 2020-2021 Aleix Pol Gonzalez.
- `protocols/blur.xml`: Copyright (C) 2015 Martin Gräßlin; Copyright (C) 2015 Marco Martin.
  Chega aos binários pelo `winit`.
- `protocols/fake-input.xml`: Copyright (C) 2015 Martin Gräßlin.

O arquivo de fontes desta versão (`-src.tar.gz`, na mesma página do release) inclui os protocolos
e as instruções para modificá-los e recompilar os executáveis: `LGPL-recompilar.md`. É permitida
a modificação para uso próprio e a engenharia reversa para depurar essas modificações.

| Pasta | Licença | Autores | Repositório |
|---|---|---|---|
INDEX

# Em arquivo, para uma falha do cargo parar o empacotamento.
"${CARGO:-cargo}" metadata --manifest-path "$repo/Cargo.toml" --format-version 1 --locked \
    --filter-platform x86_64-unknown-linux-gnu >"$stage/metadata.json"
jq -r '.packages | map(select(.source != null)) | sort_by(.name, .version)[]
    | [.name + " " + .version, .name + "-" + .version,
       (.license // "ver o arquivo da pasta"), (.authors | join(", ")), (.repository // ""),
       (.manifest_path | sub("/Cargo[.]toml$"; ""))]
    | map(gsub("[|\n\u001f]"; " ")) | join("\u001f")' "$stage/metadata.json" >"$stage/crates.list"
while IFS=$'\x1f' read -r label folder license authors repository source; do
    target="$licenses/crates/$folder"
    mkdir -p -- "$target"
    # Em qualquer subpasta e com o caminho interno: há aviso de código embutido fora da raiz.
    (cd -- "$source" && find . -xtype f ! -name '*.rs' \( -iname '*licen[cs]*' \
        -o -iname '*copying*' -o -iname '*copyright*' -o -iname '*notice*' \
        -o -iname '*patent*' -o -iname 'authors*' -o -ipath '*/licenses/*' \) -print0) >"$stage/notices"
    while IFS= read -r -d '' file; do
        install -Dm644 -- "$source/$file" "$target/${file#./}"
    done <"$stage/notices"
    # Os originais que a crate publicada não traz ficam no repositório, por nome e versão.
    if [[ -d $repo/packaging/third-party/$folder ]]; then
        cp -R -- "$repo/packaging/third-party/$folder/." "$target/"
    fi
    # Procedência, autoria e avisos não são a licença: exige um texto de licença não vazio,
    # na raiz da crate ou em licenses/.
    if [[ -z $(cd -- "$target" && find . -type f -size +0 \
        ! -iname 'ORIGEM*' ! -iname 'AUTHORS*' ! -iname 'NOTICE*' \
        \( -ipath './licenses/*' -o ! -path './*/*' \( -iname 'licen[cs]e*' -o -iname 'copying*' \
            -o -iname 'unlicense*' -o -iname '*-licen[cs]e' \) \) -print -quit) ]]; then
        echo "$label não publica o texto da licença: guarde o original em packaging/third-party/$folder/" >&2
        exit 1
    fi
    printf '| `%s` | %s | %s | %s |\n' "$folder" "$license" "$authors" "$repository" \
        >>"$licenses/THIRD-PARTY.md"
done <"$stage/crates.list"

# Os protocolos LGPL de onde sai parte do código gerado, e como recompilar com eles trocados.
plasma=$(jq -r '.packages[] | select(.name == "wayland-protocols-plasma")
    | .manifest_path | sub("/Cargo[.]toml$"; "")' "$stage/metadata.json")
for protocol in zkde-screencast-unstable-v1 blur fake-input; do
    install -Dm644 -- "$plasma/plasma-wayland-protocols/src/protocols/$protocol.xml" \
        "$licenses/protocols/$protocol.xml"
done
install -m644 -- "$repo/docs/LGPL-recompilar.md" "$licenses/"
chmod -R u=rwX,go=rX -- "$licenses"

# Dono e ordem fixos no tar.
tar -C "$stage" --owner=0 --group=0 --numeric-owner --sort=name -czf "$out/$name.tar.gz" "$name"
(cd -- "$out" && sha256sum -- "$name.tar.gz" >SHA256SUMS)
echo "$out/$name.tar.gz"
