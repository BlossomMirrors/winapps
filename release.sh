#!/bin/bash
set -e

NAME=winapps
APP_ID=org.blossomos.winapps
CURRENT_VERSION=$(cat VERSION)

VERSION=${1:-$CURRENT_VERSION}

if [ "$VERSION" != "$CURRENT_VERSION" ]; then
    echo "$VERSION" > VERSION
    echo "Updated VERSION to $VERSION"
fi

SRC_DIR=$(pwd)
BUILD="$SRC_DIR/work/flatpak"
BUNDLE="$SRC_DIR/release/$NAME-$VERSION.flatpak"
mkdir -p "$BUILD" "$SRC_DIR/release"

echo " *** Building $NAME $VERSION *** "
flatpak-builder --user --install-deps-from=flathub --disable-rofiles-fuse --force-clean \
    --state-dir="$BUILD/state" --repo="$BUILD/repo" "$BUILD/build" "$APP_ID.yaml"

echo " *** Packaging *** "
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
    "$BUILD/repo" "$BUNDLE" "$APP_ID"

echo " *** Wrote $BUNDLE *** "
