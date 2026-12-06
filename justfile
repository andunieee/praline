# Run the desktop app for test money (Praline Test).
desktop:
    cargo run

# Run the desktop app for real sats (Praline).
desktop-real:
    cargo run --features real-money

# Signed release APK in android/app/build/outputs/apk/release (uses ~/android-release/signing.properties when present).
# It is Praline Test, for test money; `just apk -PrealMoney` builds Praline, for real sats.
apk *gradle_args:
    #!/usr/bin/env bash
    set -euo pipefail

    export ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-/opt/android-sdk}}"
    export ANDROID_SDK_ROOT="$ANDROID_HOME"
    export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/26.3.11579264}"

    ./android/gradlew -p android assembleRelease {{gradle_args}}

# Build the Android app and install it on every connected adb device.
# It is Praline Test, for test money; `just android -PrealMoney` builds Praline, for real sats.
android *gradle_args:
    #!/usr/bin/env bash
    set -euo pipefail

    export ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-/opt/android-sdk}}"
    export ANDROID_SDK_ROOT="$ANDROID_HOME"
    export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/26.3.11579264}"

    rustup target add aarch64-linux-android x86_64-linux-android

    ./android/gradlew -p android assembleDebug {{gradle_args}}

    apk="android/app/build/outputs/apk/debug/app-debug.apk"
    if [[ ! -f "$apk" ]]; then
        echo "APK not found: $apk" >&2
        exit 1
    fi

    mapfile -t devices < <(adb devices | awk 'NR > 1 && $2 == "device" { print $1 }')
    if (( ${#devices[@]} == 0 )); then
        echo "No connected adb devices." >&2
        exit 1
    fi

    failed=0
    for serial in "${devices[@]}"; do
        echo "Installing on $serial"
        if ! adb -s "$serial" install -r "$apk"; then
            failed=1
        fi
    done
    exit "$failed"

# --- Packages (each on its own OS; see the README) ---

# portable app folder in dist/stage/portable/praline (Linux; also the root the .deb and .rpm install)
portable:
    packaging/linux/stage.sh

# .deb in dist/
deb: portable
    packaging/linux/deb.sh

# .rpm in dist/
rpm: portable
    packaging/linux/rpm.sh

# .AppImage in dist/
appimage: portable
    packaging/linux/appimage.sh

# .msi and the portable folder dist\praline (Windows, needs WiX 3)
msi:
    powershell -NoProfile -File packaging/windows/msi.ps1

# .dmg in dist/ (macOS)
dmg:
    packaging/macos/dmg.sh
