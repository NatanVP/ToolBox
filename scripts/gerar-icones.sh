#!/usr/bin/env bash
# Refaz os ícones do aplicativo (o "Valete cursor") em packaging/linux/icons/hicolor a partir
# dos SVGs de docs/research/icone: o tile (fundo verde-água) vira o SVG escalável e os PNGs de
# 32 px para cima; de 16 a 24 px usa o "solo" (sem o fundo), que fica mais legível no pequeno.
#
# Requisito: rsvg-convert (librsvg). Os PNGs gerados vão para o git; rode de novo só quando os
# SVGs mudarem.
#
# Uso: scripts/gerar-icones.sh
set -euo pipefail

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
src="$repo/docs/research/icone"
out="$repo/packaging/linux/icons/hicolor"

command -v rsvg-convert >/dev/null || { echo "falta o comando: rsvg-convert (librsvg)" >&2; exit 1; }

install -Dm644 "$src/valete-cursor-tile.svg" "$out/scalable/apps/toolbox.svg"
for size in 16 22 24 32 48 64 128 256 512; do
    if ((size <= 24)); then
        svg="$src/valete-cursor-solo.svg"
    else
        svg="$src/valete-cursor-tile.svg"
    fi
    mkdir -p -- "$out/${size}x${size}/apps"
    rsvg-convert --width "$size" --height "$size" --keep-aspect-ratio \
        --output "$out/${size}x${size}/apps/toolbox.png" "$svg"
done
echo "ícones gravados em $out"
