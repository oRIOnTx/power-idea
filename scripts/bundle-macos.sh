#!/usr/bin/env bash
# Builds a release binary and packages it as "Power IDEA.app" with the app icon.
# Usage: scripts/bundle-macos.sh   (output: target/release/Power IDEA.app)
set -euo pipefail

source "$(dirname "$0")/env.sh"
APP_NAME="Power IDEA"
BUNDLE_ID="dev.power-idea.app"
# VERSION (latest v* tag) and BUILD (commit count), the same values the app shows.
eval "$(scripts/version.sh)"
OUT="target/release/${APP_NAME}.app"
WORK="target/bundle"

cargo build --release -p power-idea

# Icon: rasterize the SVG at every size macOS expects, then pack into .icns.
rm -rf "$WORK" && mkdir -p "$WORK/AppIcon.iconset"
sips -s format png assets/icon.svg --out "$WORK/icon-1024.png" >/dev/null
for size in 16 32 128 256 512; do
  sips -z $size $size "$WORK/icon-1024.png" --out "$WORK/AppIcon.iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z $double $double "$WORK/icon-1024.png" --out "$WORK/AppIcon.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$WORK/AppIcon.iconset" -o "$WORK/AppIcon.icns"

rm -rf "$OUT"
mkdir -p "$OUT/Contents/MacOS" "$OUT/Contents/Resources"
cp target/release/power-idea "$OUT/Contents/MacOS/power-idea"
cp "$WORK/AppIcon.icns" "$OUT/Contents/Resources/AppIcon.icns"
# Text files the app offers to open (Finder "Open With"); "Alternate" keeps other apps' defaults.
EXTENSIONS="$(grep -v '^[[:space:]]*#' crates/app/text-extensions.txt | tr -s '[:space:]' '\n' \
  | sed '/^$/d; s|.*|        <string>&</string>|')"
cat > "$OUT/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>${APP_NAME}</string>
  <key>CFBundleDisplayName</key><string>${APP_NAME}</string>
  <key>CFBundleIdentifier</key><string>${BUNDLE_ID}</string>
  <key>CFBundleExecutable</key><string>power-idea</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${BUILD}</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>Text File</string>
      <key>CFBundleTypeRole</key><string>Editor</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key>
      <array>
        <string>public.plain-text</string>
        <string>public.source-code</string>
        <string>public.script</string>
        <string>public.shell-script</string>
        <string>public.json</string>
        <string>public.xml</string>
        <string>public.yaml</string>
        <string>public.comma-separated-values-text</string>
        <string>net.daringfireball.markdown</string>
      </array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>Source File</string>
      <key>CFBundleTypeRole</key><string>Editor</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>CFBundleTypeExtensions</key>
      <array>
${EXTENSIONS}
      </array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>Project Folder</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key>
      <array><string>public.folder</string></array>
    </dict>
  </array>
  <key>NSDocumentsFolderUsageDescription</key><string>Power IDEA opens and edits projects stored in your Documents folder.</string>
  <key>NSDesktopFolderUsageDescription</key><string>Power IDEA opens and edits projects stored on your Desktop.</string>
  <key>NSDownloadsFolderUsageDescription</key><string>Power IDEA opens and edits projects stored in Downloads.</string>
  <key>NSRemovableVolumesUsageDescription</key><string>Power IDEA opens projects stored on external drives.</string>
  <key>NSNetworkVolumesUsageDescription</key><string>Power IDEA opens projects stored on network drives.</string>
  <key>NSMicrophoneUsageDescription</key><string>Programs run in the Power IDEA terminal, such as Claude Code voice input, use the microphone.</string>
</dict>
</plist>
PLIST

# Sign the whole bundle so macOS remembers privacy permissions (TCC) for it.
# A stable certificate keeps them across rebuilds and updates; ad-hoc ("-") only
# within one build. The local certificate is created on the first build (macOS asks
# for the login password once). Override with CODESIGN_IDENTITY=..., or skip the
# certificate with POWER_IDEA_ADHOC=1.
IDENTITY="${CODESIGN_IDENTITY:-}"
if [[ -z "$IDENTITY" && "${POWER_IDEA_ADHOC:-0}" != 1 ]] \
  && ! security find-certificate -c "Power IDEA Local" >/dev/null 2>&1; then
  echo "Creating the local signing certificate (one time)…"
  "$(dirname "$0")/create-signing-cert.sh" || echo "warning: could not create the certificate; signing ad-hoc" >&2
fi
# Only a valid (trusted) identity: an untrusted one fails codesign.
if [[ -z "$IDENTITY" ]] && security find-identity -v -p codesigning | grep -q '"Power IDEA Local"'; then
  IDENTITY="Power IDEA Local"
fi
IDENTITY="${IDENTITY:--}"
# macOS attributes terminal children's microphone use to this app (NSMicrophoneUsageDescription).
# If hardened runtime (--options runtime) is ever enabled, add the
# com.apple.security.device.audio-input entitlement too, or the microphone stays blocked.
codesign --force --sign "$IDENTITY" --identifier "$BUNDLE_ID" --timestamp=none "$OUT"
codesign --verify --strict "$OUT"
echo "Signed with: $([[ "$IDENTITY" == "-" ]] && echo "ad-hoc (permissions persist per build)" || echo "$IDENTITY")"

echo "Built: $OUT"
