#!/usr/bin/env bash
# Gera os subconjuntos Latin-1 das fontes dos temas prontos a partir do google/fonts.
#
# Uso: crates/toolbox-radial/fonts/subset.sh <diretório de download vazio>
# Requer curl e fonttools (pyftsubset, fonttools varLib.instancer). Não instala nada.
#
# Cada fonte variável vira uma instância estática no peso que o tema usa (o fontdue desenha
# só a instância padrão), sem hinting (o fontdue não usa), com os mesmos caracteres do
# subconjunto do Fira Sans: U+0020–007E, U+00A0–00FF e a reticência U+2026.
# Fontes com Reserved Font Name na OFL (Plex, Titan, Press Start 2P) são versões modificadas
# e por isso saem com outro nome interno (`ToolBox …`), como manda a licença.
set -euo pipefail

COMMIT=ea38d571f5afd617cab890d5e86377c75ced3e99
UNICODES="U+0020-007E,U+00A0-00FF,U+2026"
OUT="$(cd "$(dirname "$0")" && pwd)"
DL="${1:?informe um diretório de download vazio}"
mkdir -p "$DL"

# diretório | pasta no google/fonts | arquivo de origem | eixos da instância | novo nome (RFN)
FACES=(
  "dm-sans|dmsans|DMSans[opsz,wght].ttf|wght=500 opsz=14|"
  "dm-mono|dmmono|DMMono-Medium.ttf||"
  "inter|inter|Inter[opsz,wght].ttf|wght=500 opsz=14|"
  "jetbrains-mono|jetbrainsmono|JetBrainsMono[wght].ttf|wght=500|"
  "ibm-plex-mono|ibmplexmono|IBMPlexMono-Regular.ttf||ToolBox Terminal"
  "ibm-plex-sans|ibmplexsans|IBMPlexSans[wdth,wght].ttf|wght=600 wdth=100|ToolBox Console"
  "jost|jost|Jost[wght].ttf|wght=700|"
  "press-start-2p|pressstart2p|PressStart2P-Regular.ttf||ToolBox Arcade"
  "rubik|rubik|Rubik[wght].ttf|wght=800|"
  "rajdhani|rajdhani|Rajdhani-Bold.ttf||"
  "nunito|nunito|Nunito[wght].ttf|wght=800|"
  "titan-one|titanone|TitanOne-Regular.ttf||ToolBox Blocks"
  "vt323|vt323|VT323-Regular.ttf||"
  # Sem eixos: fica variável, para a janela de configurações usar vários pesos.
  "sora|sora|Sora[wght].ttf||"
)

url() { printf 'https://raw.githubusercontent.com/google/fonts/%s/ofl/%s/%s' "$COMMIT" "$1" "$(python3 -I -c 'import sys,urllib.parse;print(urllib.parse.quote(sys.argv[1]))' "$2")"; }

for face in "${FACES[@]}"; do
  IFS='|' read -r dir repo file axes rename <<<"$face"
  mkdir -p "$DL/$dir" "$OUT/$dir"
  curl -sfL -o "$DL/$dir/$file" "$(url "$repo" "$file")"
  curl -sfL -o "$OUT/$dir/OFL.txt" "$(url "$repo" OFL.txt)"
  src="$DL/$dir/$file"
  if [[ -n "$axes" ]]; then
    # shellcheck disable=SC2086 # os eixos são argumentos separados de propósito.
    fonttools varLib.instancer --static --update-name-table -q -o "$DL/$dir/static.ttf" "$src" $axes
    src="$DL/$dir/static.ttf"
  fi
  base="${file%%[*}"; base="${base%.ttf}"
  # Com RFN, nem o arquivo leva o nome reservado.
  [[ -n "$rename" ]] && base="${rename// /}"
  dest="$OUT/$dir/$base-latin1.ttf"
  pyftsubset "$src" --unicodes="$UNICODES" --no-hinting --desubroutinize \
    --name-IDs='*' --name-languages='*' --output-file="$dest"
  if [[ -n "$rename" ]]; then
    python3 -I - "$dest" "$rename" <<'PY'
import sys
from fontTools.ttLib import TTFont
path, family = sys.argv[1], sys.argv[2]
font = TTFont(path)
names = font["name"]
style = names.getDebugName(2) or "Regular"
for record in list(names.names):
    if record.nameID in (1, 3, 4, 6, 16, 17, 21, 22):
        names.removeNames(nameID=record.nameID)
names.setName(family, 1, 3, 1, 0x409)
names.setName(style, 2, 3, 1, 0x409)
names.setName(f"{family} {style}", 4, 3, 1, 0x409)
names.setName(f"{family}-{style}".replace(" ", ""), 6, 3, 1, 0x409)
names.setName(f"{family}-{style}; ToolBox subset".replace(" ", ""), 3, 3, 1, 0x409)
font.save(path)
PY
  fi
  printf '%-16s %7d bytes\n' "$dir" "$(stat -c %s "$dest")"
done
