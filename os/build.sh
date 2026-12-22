#!/bin/bash
# Build the USB image. Run as root on Arch Linux, or in an Arch container:
#   docker run --rm --privileged -v "$PWD:/src" archlinux:latest /src/os/build.sh
# The image ends up in os/out/.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
repo=$(dirname "$here")
# Where client/ and shared/ are, when they are not in this checkout.
client=${CLIENT_SOURCE:-$repo}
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

# The client and the SwitchBot command are built from the repository. Until
# they exist, stand-ins are used and the startup screens say so.
if [[ -f $client/client/Cargo.toml && -f $client/shared/switchbot/Cargo.toml ]]; then
    pacman -S --noconfirm --needed rust pkgconf libinput systemd-libs gcc
    for part in client shared/switchbot; do
        CARGO_TARGET_DIR="$work/target" CARGO_PROFILE_RELEASE_STRIP=symbols cargo build --release --locked \
            --manifest-path "$client/$part/Cargo.toml"
    done
    install -m 755 "$work/target/release/vrcu-client" "$work/target/release/vrcu-power" \
        "$root/usr/local/bin/"
else
    install -m 755 "$here"/placeholder/* "$root/usr/local/bin/"
    touch "$root/usr/lib/vrcu/PLACEHOLDER"
fi

mkarchiso -v -w "$work/iso" -o "$out" "$profile"
