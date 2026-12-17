#!/usr/bin/env bash
set -euo pipefail

BIN_PATH="${1:-target/release/pdfport-gui}"
OUT_DIR="${2:-dist}"
DMG_NAME="${3:-PdfPort-macos-arm64.dmg}"

APP_DIR="$OUT_DIR/PdfPort.app"
STAGE_DIR="$OUT_DIR/dmg-stage"

rm -rf "$APP_DIR" "$STAGE_DIR" "$OUT_DIR/$DMG_NAME"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN_PATH" "$APP_DIR/Contents/MacOS/PdfPort"
chmod +x "$APP_DIR/Contents/MacOS/PdfPort"
cp crates/pdfport-gui/macos/Info.plist "$APP_DIR/Contents/Info.plist"
cp crates/pdfport-gui/macos/AppIcon.icns "$APP_DIR/Contents/Resources/AppIcon.icns"

# Ad-hoc sign so macOS Apple Silicon executes cleanly without linker signature errors
codesign --force --deep --sign - "$APP_DIR"

mkdir -p "$STAGE_DIR"
cp -R "$APP_DIR" "$STAGE_DIR/"
ln -s /Applications "$STAGE_DIR/Applications"

hdiutil create -volname "PdfPort" -srcfolder "$STAGE_DIR" -ov -format UDZO "$OUT_DIR/$DMG_NAME"
rm -rf "$STAGE_DIR"

echo "Built $APP_DIR and $OUT_DIR/$DMG_NAME"
