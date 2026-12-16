#!/bin/env bash
set -e

SRC_DIR=$(pwd)
APP_ID=org.blossomos.winapps

if [ "$1" = "remove" ]; then
    echo "Use ./uninstall.sh to remove Arc WinApps"
    exit 1
fi

# build in a toolbox so the build tools never touch the system image
TOOLBOX=winapps-build
FEDORA=$(. /etc/os-release && echo "$VERSION_ID")

if ! toolbox list --containers | grep -qw "$TOOLBOX"; then
    echo " *** Creating the $TOOLBOX toolbox on Fedora $FEDORA *** "
    toolbox create -y -r "$FEDORA" "$TOOLBOX"
fi

echo " *** Installing build dependencies in the toolbox *** "
toolbox run -c "$TOOLBOX" true
podman exec -u root "$TOOLBOX" dnf install -y flatpak-builder

flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo

echo " *** Building *** "
# the shared home puts distrobox shims like ld in the path so keep only the toolbox system tools
toolbox run -c "$TOOLBOX" env PATH=/usr/local/bin:/usr/bin bash -c 'cd "$1" && ./release.sh' _ "$SRC_DIR"

BUNDLE="$SRC_DIR/release/winapps-$(cat VERSION).flatpak"
if [ ! -f "$BUNDLE" ]; then
    echo "no bundle produced by release.sh, see build output above for the error"
    exit 1
fi

echo " *** Installing $(basename "$BUNDLE") *** "
flatpak install --user -y --noninteractive --reinstall "$BUNDLE"

echo " *** Installing the 32-bit libraries and graphics drivers Windows programs need *** "
flatpak install --user -y --noninteractive --or-update flathub \
    org.freedesktop.Platform.Compat.i386//25.08 \
    org.freedesktop.Platform.GL32.default//25.08
for driver in $(flatpak --gl-drivers); do
    case "$driver" in
        nvidia-*) flatpak install --user -y --noninteractive --or-update flathub "org.freedesktop.Platform.GL32.$driver//1.4" ;;
    esac
done

if [ -f ~/.local/share/applications/$APP_ID.desktop ]; then
    echo " *** Removing stale user copy of the desktop entry *** "
    rm -f ~/.local/share/applications/$APP_ID.desktop
fi

echo " *** Refreshing desktop and icon caches *** "
update-desktop-database ~/.local/share/applications >/dev/null 2>&1 || true
rm -rf ~/.cache/ksycoca6* ~/.cache/icon-cache.kcache

echo " *** Registering Arc WinApps as the handler for .exe and .msi *** "
for type in \
    application/vnd.microsoft.portable-executable \
    application/x-msdownload \
    application/x-ms-dos-executable \
    application/x-dosexec \
    application/x-msi
do
    xdg-mime default $APP_ID.desktop "$type"
    printf '  %-52s -> %s\n' "$type" "$(xdg-mime query default "$type")"
done

echo " *** Done *** "
