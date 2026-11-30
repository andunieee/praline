#!/usr/bin/env bash
# Build the release app as dist/Praline.app, and dist/praline-<version>.dmg with it (and a link to /Applications to
# drag it to). On macOS, with the Xcode command line tools. Usage: packaging/macos/dmg.sh
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
# macOS versions need a major of at least 1
IFS=. read -r major minor patch <<<"$version"
bundle_version="$(( major < 1 ? 1 : major )).$minor.$patch"
cargo build --release --locked --bin praline
target=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import sys,json; print(json.load(sys.stdin)["target_directory"])')

app=dist/Praline.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$target/release/praline" "$app/Contents/MacOS/praline"
cp packaging/macos/praline.icns "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Praline</string>
    <key>CFBundleDisplayName</key><string>Praline</string>
    <key>CFBundleIdentifier</key><string>dev.praline.wallet</string>
    <key>CFBundleExecutable</key><string>praline</string>
    <key>CFBundleIconFile</key><string>praline.icns</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>$bundle_version</string>
    <key>CFBundleShortVersionString</key><string>$bundle_version</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.finance</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSLocalNetworkUsageDescription</key><string>To reach mints, Cassis servers and peers on this network.</string>
</dict>
</plist>
PLIST

# hdiutil's -srcfolder auto-sizing intermittently under-sizes the temporary image on CI and fails
# with "No space left on device", so make an explicitly sized read-write image, fill it, and
# compress that.
staging=$(mktemp -d)
mkdir -p "$staging/mnt"
cleanup() {
    hdiutil detach "$staging/mnt" -quiet 2>/dev/null || true
    rm -rf "$staging"
}
trap cleanup EXIT
hdiutil create -quiet -size 512m -fs HFS+ -volname Praline "$staging/praline.dmg"
hdiutil attach -quiet -nobrowse -readwrite -mountpoint "$staging/mnt" "$staging/praline.dmg"
cp -a "$app" "$staging/mnt/"
ln -s /Applications "$staging/mnt/Applications"
hdiutil detach -quiet "$staging/mnt"
mkdir -p dist
rm -f "dist/praline-$version.dmg"
hdiutil convert -quiet "$staging/praline.dmg" -format UDZO -o "dist/praline-$version.dmg"
