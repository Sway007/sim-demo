#!/usr/bin/env bash
# Package 轨道猎手 (orbit-game) as a macOS .app bundle and a .dmg disk image.
#
# Usage:  scripts/package-macos.sh [OUT_DIR] [--universal]
#   OUT_DIR      where to put the .app and .dmg (default: ./dist)
#   --universal  build arm64 + x86_64 and merge with lipo (needs: rustup target add x86_64-apple-darwin aarch64-apple-darwin)
#
# Needs macOS (sips, iconutil, codesign, hdiutil all ship with macOS) and rustup/cargo.
# The app is ad-hoc signed: it runs on the Mac that built it. To hand it to other people
# without Gatekeeper warnings it must be signed with a Developer ID and notarized.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/dist"
UNIVERSAL=0
for a in "$@"; do
  case "$a" in
    --universal) UNIVERSAL=1 ;;
    -h|--help) sed -n '2,12p' "$0"; exit 0 ;;
    *) OUT="$a" ;;
  esac
done
[[ "$(uname -s)" == "Darwin" ]] || { echo "package-macos.sh must run on macOS"; exit 1; }
export PATH="$HOME/.cargo/bin:$PATH"

APP_NAME="轨道猎手"
BIN="orbit-game"
BUNDLE_ID="dev.sim-demo.orbit-hunter"
VERSION="$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$ROOT/rust/Cargo.toml" | head -1)"
BUILD="$(git -C "$ROOT" rev-list --count HEAD 2>/dev/null || echo 1)"
APP="$OUT/$APP_NAME.app"
DMG="$OUT/OrbitHunter-$VERSION.dmg"

echo "==> building $BIN $VERSION (build $BUILD)"
cd "$ROOT/rust"
if [[ $UNIVERSAL == 1 ]]; then
  for t in aarch64-apple-darwin x86_64-apple-darwin; do
    MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --release --bin "$BIN" --target "$t"
  done
  TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/rust/target}"
  EXE="$(mktemp -d)/$BIN"
  lipo -create -output "$EXE" "$TARGET_DIR/aarch64-apple-darwin/release/$BIN" "$TARGET_DIR/x86_64-apple-darwin/release/$BIN"
else
  MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --release --bin "$BIN"
  TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/rust/target}"
  EXE="$TARGET_DIR/release/$BIN"
fi

echo "==> assembling $APP"
rm -rf "$APP" && mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$EXE" "$APP/Contents/MacOS/$BIN"

ICON_PNG="$ROOT/rust/assets/icon/icon-1024.png"
ICON_KEY=""
if [[ -f "$ICON_PNG" ]]; then
  SET="$(mktemp -d)/AppIcon.iconset"; mkdir -p "$SET"
  for s in 16 32 128 256 512; do
    sips -z $s $s "$ICON_PNG" --out "$SET/icon_${s}x${s}.png" >/dev/null
    sips -z $((s*2)) $((s*2)) "$ICON_PNG" --out "$SET/icon_${s}x${s}@2x.png" >/dev/null
  done
  iconutil -c icns "$SET" -o "$APP/Contents/Resources/AppIcon.icns"
  ICON_KEY="<key>CFBundleIconFile</key><string>AppIcon</string>"
else
  echo "    (no $ICON_PNG, using the default icon)"
fi

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$APP_NAME</string>
  <key>CFBundleDisplayName</key><string>$APP_NAME</string>
  <key>CFBundleExecutable</key><string>$BIN</string>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$BUILD</string>
  $ICON_KEY
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.action-games</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>Orbit Hunter — N-body space shooter demo</string>
</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist" >/dev/null

echo "==> signing (ad-hoc)"
codesign --force --deep --sign - "$APP"
codesign --verify --strict "$APP"

echo "==> creating $DMG"
STAGE="$(mktemp -d)"
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
rm -f "$DMG"
hdiutil create -volname "$APP_NAME" -srcfolder "$STAGE" -ov -format UDZO "$DMG" >/dev/null
rm -rf "$STAGE"

echo "==> done"
lipo -archs "$APP/Contents/MacOS/$BIN" | sed 's/^/    archs: /'
du -sh "$APP" "$DMG" | sed 's/^/    /'
