#!/bin/bash
set -e

APP_ID=org.blossomos.winapps

if flatpak info --user $APP_ID >/dev/null 2>&1; then
    echo " *** Removing the winapps flatpak *** "
    flatpak uninstall --user -y --noninteractive $APP_ID
else
    echo " *** winapps is not installed, cleaning up leftovers anyway *** "
fi

rm -f ~/.local/share/applications/$APP_ID.desktop

echo " *** Dropping the .exe and .msi associations *** "
for type in \
    application/vnd.microsoft.portable-executable \
    application/x-msdownload \
    application/x-ms-dos-executable \
    application/x-dosexec \
    application/x-msi
do
    if [ "$(xdg-mime query default "$type" 2>/dev/null)" = "$APP_ID.desktop" ]; then
        xdg-mime default "" "$type" 2>/dev/null || true
    fi
done

update-desktop-database ~/.local/share/applications >/dev/null 2>&1 || true
rm -rf ~/.cache/ksycoca6* ~/.cache/icon-cache.kcache

echo
echo "The app library is untouched. To drop it as well:"
echo "  rm -rf ~/.local/share/winapps ~/.var/app/$APP_ID"
echo " *** Done *** "
