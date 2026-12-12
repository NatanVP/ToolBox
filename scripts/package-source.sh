#!/usr/bin/env bash
# Monta o arquivo de fontes do release: o que está no commit atual (a tag, no workflow) com as
# dependências em vendor/ e a configuração do cargo para compilar sem rede. É com ele que se
# troca um componente LGPL e se recompila (docs/LGPL-recompilar.md).
#
# Uso: scripts/package-source.sh <versão> <pasta de saída>
# Gera <saída>/ToolBox-<versão>-src.tar.gz e acrescenta a soma a <saída>/SHA256SUMS: rode depois
# do package-release.sh, que recria esse arquivo. Precisa de `git`, `cargo` e rede (ou do cache
# do cargo completo).
set -euo pipefail

[[ $# -eq 2 ]] || { sed -n '6,7p' "$0" >&2; exit 2; }
version=$1
out=$2
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+([.+-][0-9A-Za-z.+-]+)?$ ]] \
    || { echo "versão inválida: $version" >&2; exit 2; }

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
name="ToolBox-$version-src"
mkdir -p -- "$out"
out=$(cd -- "$out" && pwd)
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

# Só o que está versionado: nada de target/ nem de arquivo solto da máquina.
git -C "$repo" archive --format=tar --prefix="$name/" HEAD >"$stage/source.tar"
tar -C "$stage" -xf "$stage/source.tar"
(
    cd -- "$stage/$name"
    mkdir -p .cargo
    # O que o `cargo vendor` imprime é a configuração que faz o cargo usar vendor/.
    "${CARGO:-cargo}" vendor --locked --versioned-dirs vendor >>.cargo/config.toml
)

tar -C "$stage" --owner=0 --group=0 --numeric-owner --sort=name -czf "$out/$name.tar.gz" "$name"
(cd -- "$out" && sha256sum -- "$name.tar.gz" >>SHA256SUMS)
echo "$out/$name.tar.gz"
