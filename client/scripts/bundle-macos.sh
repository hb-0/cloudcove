#!/usr/bin/env bash
set -euo pipefail

# Build and package CloudCove into a native macOS .app bundle (no Terminal window on double-click).
# Usage:
#   ./scripts/bundle-macos.sh            # release .app bundle (default)
#   ./scripts/bundle-macos.sh --dmg      # also package a drag-to-Applications .dmg image
#   ./scripts/bundle-macos.sh --debug    # fast debug build

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
CLIENT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
PROFILE="release"
MAKE_DMG=0
for arg in "$@"; do
  case "$arg" in
    --debug) PROFILE="debug" ;;
    --dmg) MAKE_DMG=1 ;;
    *) echo "Unknown option: $arg" >&2; exit 1 ;;
  esac
done

cd "$CLIENT_DIR"
if [[ "$PROFILE" == "release" ]]; then
  cargo build --release
else
  cargo build
fi

BIN="$CLIENT_DIR/target/$PROFILE/cloudcove"
OUT_DIR="$CLIENT_DIR/dist"
APP_DIR="$OUT_DIR/CloudCove.app"

rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN" "$APP_DIR/Contents/MacOS/cloudcove"
chmod +x "$APP_DIR/Contents/MacOS/cloudcove"
if [[ -f "$CLIENT_DIR/assets/AppIcon.icns" ]]; then
  cp "$CLIENT_DIR/assets/AppIcon.icns" "$APP_DIR/Contents/Resources/AppIcon.icns"
fi
for lic in LICENSE-MIT LICENSE-APACHE; do
  if [[ -f "$CLIENT_DIR/../$lic" ]]; then
    cp "$CLIENT_DIR/../$lic" "$APP_DIR/Contents/Resources/$lic"
  fi
done

cat > "$APP_DIR/Contents/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>CloudCove</string>
  <key>CFBundleDisplayName</key>
  <string>CloudCove</string>
  <key>CFBundleIdentifier</key>
  <string>io.github.hb-0.cloudcove</string>
  <key>CFBundleVersion</key>
  <string>0.1.0</string>
  <key>CFBundleShortVersionString</key>
  <string>0.1.0</string>
  <key>CFBundleExecutable</key>
  <string>cloudcove</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key>
  <true/>
</dict>
</plist>
EOF

# Ad-hoc sign so Apple Silicon macOS launches the bundle smoothly from Finder.
codesign --force --deep --sign - "$APP_DIR"

echo "打包完成: $APP_DIR"

if [[ "$MAKE_DMG" -eq 1 ]]; then
  ARCH="$(uname -m)"
  DMG_STAGE="$OUT_DIR/.dmg-stage"
  DMG_OUT="$OUT_DIR/CloudCove-macos-${ARCH}.dmg"
  rm -rf "$DMG_STAGE" "$DMG_OUT"
  mkdir -p "$DMG_STAGE"
  cp -R "$APP_DIR" "$DMG_STAGE/CloudCove.app"
  ln -s /Applications "$DMG_STAGE/Applications"
  hdiutil create -volname "CloudCove" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_OUT"
  rm -rf "$DMG_STAGE"
  echo "DMG 打包完成: $DMG_OUT"
fi
