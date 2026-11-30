<p align="center"><img src="packaging/icons/256.png" alt="Praline" width="128"></p>

# Praline

A [Cashu](https://cashu.space) wallet for desktop and Android, built with [Freya](https://github.com/marc2332/freya), whose main way to pay is [Cassis](https://github.com/andunieee/cassis) through the [Cassis Order Protocol](https://github.com/cassiscash/cassis_order_protocol) (COP).

- **Mints**: the home screen lists the mints you added with their balances, in the order you drag them into. Tapping one shows its balance, its proofs, its transactions and what you can do there: send a token, redeem one, and deposit and withdraw over Lightning or onchain where the mint supports it (NUT-04/05 in its NUT-06 info).
- **Activity**: every transaction, tagged by type (deposit, withdraw, token sent or received, Cassis sent or received), with its amount, description and mint. Tapping one shows all there is to know of it: its route, the order (COP session) it was paid in, the HTLC proofs it locked that are still pending, and the proofs a received payment claimed.
- **Pay**: scan or paste a `cop://` address or a web address that publishes one, a Lightning invoice or a cashu token. An order is a hypereffect page the merchant streams; when it sends an invoice, the wallet shows its own payment screen for it, and when it offers money (a refund) the wallet makes an invoice for it.
- **Receive**: a `cop://` link, as a QR code, to the wallet's own payment portal, a COP server it runs while it is open. The link either sets the amount, and the payer's wallet gets the invoice as soon as it connects, or leaves the amount to the payer, and the page only asks them for it. Either way the invoice is at the mint you picked. A second way to receive, a gateway invoice for when the wallet is offline, is still to come.
- One recovery phrase covers everything: cdk's seed and the Cassis keys derive from it.

## Install

Grab the file for your system from the [latest release](https://github.com/andunieee/praline/releases/latest), or use the commands below, which all download the latest one.

<details>
<summary>Linux</summary>

**Debian / Ubuntu**, `.deb`:
```
curl -fL "$(curl -s https://api.github.com/repos/andunieee/praline/releases/latest | grep -o 'https://[^"]*\.deb')" -o /tmp/praline.deb && sudo apt install /tmp/praline.deb
```

**Fedora / openSUSE**, `.rpm`:
```
curl -fL "$(curl -s https://api.github.com/repos/andunieee/praline/releases/latest | grep -o 'https://[^"]*\.rpm')" -o /tmp/praline.rpm && sudo dnf install /tmp/praline.rpm
```

**AppImage**, saves it to `~/.local/bin` and runs it:
```
mkdir -p ~/.local/bin && curl -fL "$(curl -s https://api.github.com/repos/andunieee/praline/releases/latest | grep -o 'https://[^"]*\.AppImage')" -o ~/.local/bin/praline.AppImage && chmod +x ~/.local/bin/praline.AppImage && ~/.local/bin/praline.AppImage
```
It needs FUSE (otherwise run it with `--appimage-extract-and-run`).

**Portable** (`.tar.gz`), unpacks it to `~/.local/lib/praline` and puts `praline` in `~/.local/bin`:
```
mkdir -p ~/.local/lib ~/.local/bin && curl -fL "$(curl -s https://api.github.com/repos/andunieee/praline/releases/latest | grep -o 'https://[^"]*linux-x86_64[^"]*\.tar\.gz')" | tar -xz -C ~/.local/lib && ln -sf ~/.local/lib/praline/bin/praline ~/.local/bin/praline
```
</details>

<details>
<summary>Windows</summary>

**Manually**: download the `windows-x64-setup-` `.msi` from the [releases page](https://github.com/andunieee/praline/releases) and run it. It installs for your user (no admin rights) and adds a Start menu entry and an uninstaller.

**One-liner** (PowerShell), does the same: downloads the installer and runs it.
```
$u=(irm https://api.github.com/repos/andunieee/praline/releases/latest).assets.browser_download_url -match 'windows-x64-setup-v'; iwr $u -OutFile $env:TEMP\praline-setup.msi; Start-Process $env:TEMP\praline-setup.msi
```

**No installer** (PowerShell): downloads the `.zip` and unzips it to `%LOCALAPPDATA%\praline`. No Start menu entry.
```
$u=((irm https://api.github.com/repos/andunieee/praline/releases/latest).assets.browser_download_url -match 'windows-x64-v.*\.zip$')[0]; iwr $u -OutFile $env:TEMP\praline.zip; Expand-Archive -Force $env:TEMP\praline.zip $env:LOCALAPPDATA; & $env:LOCALAPPDATA\praline\praline.exe
```

The app is unsigned, so SmartScreen shows "Windows protected your PC": More info → Run anyway.
</details>

<details>
<summary>macOS</summary>

Apple Silicon only, and the app is unsigned.

**Manually**: open the `macos-arm64` `.dmg` and drag Praline to Applications. On first launch right-click it and choose Open, or run `xattr -dr com.apple.quarantine /Applications/Praline.app`.

**One-liner** (Terminal), copies the app out of the `.dmg` into `/Applications` (a download made with `curl` is not quarantined, so it opens straight away):
```
curl -fL "$(curl -s https://api.github.com/repos/andunieee/praline/releases/latest | grep -o 'https://[^"]*\.dmg')" -o /tmp/praline.dmg && hdiutil attach -nobrowse -mountpoint /tmp/praline-dmg /tmp/praline.dmg && ditto /tmp/praline-dmg/Praline.app /Applications/Praline.app; hdiutil detach /tmp/praline-dmg
```
</details>

<details>
<summary>Android</summary>

Android 7+, on a 64-bit ARM phone.

**Zapstore**: install [Zapstore](https://zapstore.dev) and search for Praline. It keeps the app up to date.

**Manually**: download the `.apk`, open it and allow installing from this source.

**With adb**, on a phone connected over `adb`:
```
curl -fL "$(curl -s https://api.github.com/repos/andunieee/praline/releases/latest | grep -o 'https://[^"]*\.apk')" -o /tmp/praline.apk && adb install /tmp/praline.apk
```
</details>

## Layout

```
src/
  engine/        the wallet without a UI
    store.rs       orangedb: Cassis payments, saved order flows, and cdk's WalletDatabase
    mints.rs       cdk wallets: add mint, deposit (mint), withdraw (melt), tokens
    cassis.rs      Cassis node: pay an invoice, answer an invoicerequest
    portal.rs      the COP server the receive links point to
    transactions.rs  the lists
  app.rs         theme, routes, shell with bottom navigation
  screens/       home (mints), mint, proofs, transactions, transaction, deposit, withdraw, token, pay, order, settings
  ui.rs          shared widgets
```

cdk ships no database, only the `WalletDatabase` trait, so `CdkStore` implements it on orangedb: cdk's types are stored as JSON rows, indexed by kind and mint, in `praline.redb` next to the wallet's own tables. The Cassis node keeps its own `cassis/wallet.redb` and `cassis/config.toml`.

A mint's Cassis network (`cashu::<host>`) keeps its own ecash, locked into HTLCs per payment. Paying moves what is needed there from the cdk wallet and brings the rest back afterwards; the balance shown is both together. Only mints served at the root of their host have a Cassis network.

The page of an order is drawn by [`freya-hypereffect`](https://github.com/hypereffect/freya-hypereffect) and the protocol is [`freya-cop`](https://github.com/andunieee/freya-cop).

## Desktop

```sh
cargo run
```

Data lives in `$PRALINE_HOME`, else `$XDG_DATA_HOME/praline`, else `~/.local/share/praline`. Back up `cassis/config.toml`, or write down the recovery phrase in Settings.

The desktop packages are built on their own OS: `just deb`, `just rpm` and `just appimage` on Linux, `just msi` on Windows, `just dmg` on macOS. They put their output in `dist/`.

## Android

Requirements: Android SDK with API 36, NDK r26, `cargo-ndk`, and the `aarch64-linux-android` / `x86_64-linux-android` Rust targets.

```sh
just android   # debug build, installed on every connected adb device
just apk       # release APK in android/app/build/outputs/apk/release
```

Local release builds use the shared key when `~/android-release/signing.properties` exists, or `android/keystore.properties` if that one is preferred. Both `debug` and `release` are signed with it, so a local debug APK can update a release one. Without a keystore the debug key is used. `-PrustAbis=arm64-v8a` keeps the release APK to phones; the default also builds the emulator's ABI.

Android support in Freya is still experimental. Soft keyboard input is limited, which is why amounts use their own keypad.

## Publishing

Pushing a `v*` tag runs [`.github/workflows/release.yml`](.github/workflows/release.yml), which builds every Linux, Windows, macOS and Android package, creates the GitHub release and, when the secrets below are set, publishes the APK to Zapstore ([`zapstore.yaml`](zapstore.yaml)). The tag is the version: `Cargo.toml` has no `version` field, and every package reads the `v*` tag (for example, `v1.2.3` releases version `1.2.3`).

The build checks out the sibling crates that `Cargo.toml` refers to by path (`freya-hypereffect`, `freya-cop`, `hypereffect` and `cassis`) at the revisions pinned in the `env:` block of the workflow. Bump a revision there when the release should pick up a sibling change.

The Android jobs use the same release keystore as local builds. Add these repository secrets:

| Secret | What it is |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | `base64 -w0 ~/android-release/release.jks` |
| `ANDROID_KEYSTORE_PASSWORD` | the keystore password |
| `ANDROID_KEY_ALIAS` | the key alias (`hyperb` for the shared key) |
| `ANDROID_KEY_PASSWORD` | the key password |
| `ZAPSTORE_OWNER_NSEC` | the `nsec` of the Nostr key that owns the Zapstore listing |

`ZAPSTORE_SIGN_WITH` can be used instead of `ZAPSTORE_OWNER_NSEC` with a `bunker://` URL. Without the Android secrets the APK is signed with the runner's debug key (and cannot update a release install), and the Zapstore job is skipped.

## Trying it

Public test mints that pay their own invoices, like `https://testnut.cashudevkit.org`, make deposits instant. For orders, run a merchant from the Cassis repo and scan its `cop:` address (or paste it):

```sh
cassis-wallet enable cashu::testnut.cashudevkit.org
cassis-wallet order-demo
```

## License

MIT OR Apache-2.0.
