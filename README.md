<p align="center"><img src="packaging/icons/256.png" alt="Praline" width="128"></p>

# Praline

A [Cashu](https://cashu.space) wallet for desktop and Android that honors the differences between mints and prioritizes cashless payments, direct use of Cashu proofs, and mint management.

## Install

Download the package for your platform from the [latest release](https://github.com/andunieee/praline/releases/latest), or use one of the commands below.

<details>
<summary>Linux</summary>

**Debian / Ubuntu** (`.deb`):
```
curl -fL "$(curl -s https://api.github.com/repos/andunieee/praline/releases/latest | grep -o 'https://[^"]*\.deb')" -o /tmp/praline.deb && sudo apt install /tmp/praline.deb
```

**Fedora / openSUSE** (`.rpm`):
```
curl -fL "$(curl -s https://api.github.com/repos/andunieee/praline/releases/latest | grep -o 'https://[^"]*\.rpm')" -o /tmp/praline.rpm && sudo dnf install /tmp/praline.rpm
```

**AppImage**:
```
mkdir -p ~/.local/bin && curl -fL "$(curl -s https://api.github.com/repos/andunieee/praline/releases/latest | grep -o 'https://[^"]*\.AppImage')" -o ~/.local/bin/praline.AppImage && chmod +x ~/.local/bin/praline.AppImage && ~/.local/bin/praline.AppImage
```
Requires FUSE (or run with `--appimage-extract-and-run`).

**Portable** (`.tar.gz`):
```
mkdir -p ~/.local/lib ~/.local/bin && curl -fL "$(curl -s https://api.github.com/repos/andunieee/praline/releases/latest | grep -o 'https://[^"]*linux-x86_64[^"]*\.tar\.gz')" | tar -xz -C ~/.local/lib && ln -sf ~/.local/lib/praline/bin/praline ~/.local/bin/praline
```
</details>

<details>
<summary>Windows</summary>

**Installer**: download the `windows-x64-setup-` `.msi` from the [releases page](https://github.com/andunieee/praline/releases) and run it, or use PowerShell:
```
$u=(irm https://api.github.com/repos/andunieee/praline/releases/latest).assets.browser_download_url -match 'windows-x64-setup-v'; iwr $u -OutFile $env:TEMP\praline-setup.msi; Start-Process $env:TEMP\praline-setup.msi
```

**Portable** (`.zip`):
```
$u=((irm https://api.github.com/repos/andunieee/praline/releases/latest).assets.browser_download_url -match 'windows-x64-v.*\.zip$')[0]; iwr $u -OutFile $env:TEMP\praline.zip; Expand-Archive -Force $env:TEMP\praline.zip $env:LOCALAPPDATA; & $env:LOCALAPPDATA\praline\praline.exe
```

The binary is unsigned. If SmartScreen prompts, click More info → Run anyway.
</details>

<details>
<summary>macOS</summary>

Apple Silicon only (unsigned).

**DMG**: open the `macos-arm64` `.dmg` and drag Praline to Applications. On first launch, right-click and choose Open, or run `xattr -dr com.apple.quarantine /Applications/Praline.app`.

**Terminal**:
```
curl -fL "$(curl -s https://api.github.com/repos/andunieee/praline/releases/latest | grep -o 'https://[^"]*\.dmg')" -o /tmp/praline.dmg && hdiutil attach -nobrowse -mountpoint /tmp/praline-dmg /tmp/praline.dmg && ditto /tmp/praline-dmg/Praline.app /Applications/Praline.app; hdiutil detach /tmp/praline-dmg
```
</details>

<details>
<summary>Android</summary>

Android 7+ (64-bit ARM).

**Zapstore**: install [Zapstore](https://zapstore.dev) and search for Praline.

**APK**: download the `.apk` from the [releases page](https://github.com/andunieee/praline/releases) and open it, or install over `adb`:
```
curl -fL "$(curl -s https://api.github.com/repos/andunieee/praline/releases/latest | grep -o 'https://[^"]*\.apk')" -o /tmp/praline.apk && adb install /tmp/praline.apk
```
</details>

## Development

### Desktop

```sh
cargo run                        # Praline Test, for test money
cargo run --features real-money  # Praline, for real sats
```

Data is stored in `$PRALINE_HOME`, `$XDG_DATA_HOME/praline`, or `~/.local/share/praline` (`praline-test` for test money).

Desktop packages are built on their target OS and output to `dist/`: `just deb`, `just rpm`, and `just appimage` on Linux, `just msi` on Windows, and `just dmg` on macOS.

### Android

Requires Android SDK (API 36), NDK r26, `cargo-ndk`, and the `aarch64-linux-android` / `x86_64-linux-android` Rust targets.

```sh
just android   # debug build, installed on connected adb devices
just apk       # release APK in android/app/build/outputs/apk/release
```

Both build Praline Test, for test money; pass `-PrealMoney` for Praline, for real sats. The packages for the desktop are for real sats.

Local builds sign with `~/android-release/signing.properties` or `android/keystore.properties` when present, falling back to the debug key. Pass `-PrustAbis=arm64-v8a` to build only for arm64 devices.

## Publishing

Pushing a `v*` tag triggers [`.github/workflows/release.yml`](.github/workflows/release.yml), which builds all packages, creates the GitHub release, and publishes the APK to Zapstore ([`zapstore.yaml`](zapstore.yaml)).

Configure these repository secrets for Android signing and Zapstore publishing:

| Secret | Description |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | `base64 -w0 ~/android-release/release.jks` |
| `ANDROID_KEYSTORE_PASSWORD` | Keystore password |
| `ANDROID_KEY_ALIAS` | Key alias |
| `ANDROID_KEY_PASSWORD` | Key password |
| `ZAPSTORE_OWNER_NSEC` | `nsec` (or `ZAPSTORE_SIGN_WITH` with a `bunker://` URL) for the Zapstore listing |

## License

MIT OR Apache-2.0.
