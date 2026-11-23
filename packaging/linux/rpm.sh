#!/usr/bin/env bash
# Build dist/praline-<version>-1.x86_64.rpm from dist/stage/root (run packaging/linux/stage.sh first).
# Needs rpmbuild. Usage: packaging/linux/rpm.sh
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
top=$(mktemp -d)
root=$(realpath dist/stage/root)
cat > "$top/praline.spec" <<SPEC
Name: praline
Version: $version
Release: 1
Summary: A Cashu wallet for desktop and Android
License: MIT OR Apache-2.0
URL: https://github.com/andunieee/praline
Requires: libxkbcommon
Requires: (openssl-libs or libopenssl3)
%define _build_id_links none
%define __strip /bin/true
%description
Praline is a Cashu wallet drawn with Freya. It keeps mints, proofs and transactions, sends and
receives cashu tokens, deposits and withdraws over Lightning or onchain, and pays Cassis orders
through the Cassis Order Protocol.
%install
cp -a $root/. %{buildroot}/
%files
/opt/praline
/usr/bin/praline
/usr/share/applications/dev.praline.wallet.desktop
/usr/share/metainfo/dev.praline.wallet.metainfo.xml
/usr/share/icons/hicolor/*/apps/dev.praline.wallet.png
SPEC
rpmbuild --define "_topdir $top" -bb "$top/praline.spec"
mkdir -p dist
cp "$top"/RPMS/x86_64/*.rpm dist/
