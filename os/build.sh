#!/bin/bash
# Build the USB image. Run as root on Arch Linux, or in an Arch container:
#   docker run --rm --privileged -v "$PWD:/src" archlinux:latest /src/os/build.sh
# The image ends up in os/out/.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
repo=$(dirname "$here")
work=${WORK_DIR:-/tmp/vrcu-build}
out=${OUT_DIR:-$here/out}
profile=$work/profile
root=$profile/airootfs

pacman -Syu --noconfirm --needed archiso

rm -rf "$work"
mkdir -p "$work" "$out"
cp -a "$here/profile" "$profile"
install -d "$root/usr/local/bin" "$root/usr/lib/vrcu/vrcu_start"
install -m 644 "$here"/app/vrcu_start/*.py "$root/usr/lib/vrcu/vrcu_start/"
install -m 755 "$here"/bin/* "$root/usr/local/bin/"

pacman -S --noconfirm --needed rust pkgconf libinput systemd-libs gcc
for part in client shared/switchbot; do
    CARGO_TARGET_DIR="$work/target" CARGO_PROFILE_RELEASE_STRIP=symbols cargo build \
        --release --locked --manifest-path "$repo/$part/Cargo.toml"
done
install -m 755 "$work/target/release/vrcu-client" "$work/target/release/vrcu-power" \
    "$root/usr/local/bin/"

mkarchiso -v -w "$work/iso" -o "$out" "$profile"
