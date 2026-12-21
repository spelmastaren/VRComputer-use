#!/bin/bash
# Run screens.py in an invisible Sway. Usage: screens.sh <folder> [--placeholder]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
folder=$(realpath -m "$1"); shift
mkdir -p "$folder"
export XDG_RUNTIME_DIR; XDG_RUNTIME_DIR=$(mktemp -d)
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman GSK_RENDERER=cairo
config=$XDG_RUNTIME_DIR/config
sed -e '/^exec /d' "$here/../profile/airootfs/etc/sway/config" >"$config"
cat >>"$config" <<END
output HEADLESS-1 resolution ${RESOLUTION:-1920x1080}
exec '${PYTHON:-python3} $here/screens.py $folder $* >$folder/log.txt 2>&1; swaymsg exit'
END
# Sway refuses to start as root in some versions; tests there use a container.
timeout 60 sway -c "$config"
test "$(find "$folder" -name '*.png' | wc -l)" -ge 16
