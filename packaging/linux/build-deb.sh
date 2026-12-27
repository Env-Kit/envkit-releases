#!/usr/bin/env bash
# Builds envkit_<version>_<arch>.deb from already-built release binaries.
# The package of official releases: packaging/build.mjs (EnvKit Dev) makes an AppImage instead. Run after:
#   cargo build --release --workspace --bins   and the window (cargo build --release in desktop,
#   with CARGO_TARGET_DIR set to the target folder of the first, so that all programs lie together)
#   node scripts/third-party-notices.mjs --texts dist/THIRD_PARTY_LICENSES.txt
#   build-deb.sh [target-dir] [deb-arch] [out-dir]
# Defaults: target/release, the architecture of this computer, dist/installers.
#
# Layout: everything in /usr/lib/envkit (envkit-shell starts the envkitd next to
# it; the polkit action names /usr/lib/envkit/envkit-helper), with /usr/bin links:
#   envkit (the CLI, the command the Electron app's launcher is also called), envkit-app (the
#   window), envkit-mcp (the MCP server).
# Made with dpkg-deb rather than the Tauri bundler so no extra tooling is needed.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
T="${1:-$HERE/../../target/release}"
ARCH="${2:-$(dpkg --print-architecture)}"
OUT="${3:-$HERE/../../dist/installers}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$HERE/../../Cargo.toml" | head -1 | tr - '~')"
ICON="$HERE/../../desktop/icons/icon.png"

LICENCES=("$HERE/../../LICENSE" "$HERE/../../dist/THIRD_PARTY_LICENSES.txt")
for f in "${LICENCES[@]}"; do
  [ -s "$f" ] || { echo "missing $f (it goes into the package)" >&2; exit 1; }
done
for b in envkitd envkit envkit-mcp envkit-helper envkit-shell; do
  [ -x "$T/$b" ] || { echo "missing $T/$b (build it first)" >&2; exit 1; }
done
# The package is the official one (name envkit, /usr/lib/envkit): never EnvKit Dev inside it. >&2: the
# callers read this script's stdout.
bash "$HERE/../check-identity.sh" official "$T/envkitd" "$T/envkit-shell" >&2

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
L="$STAGE/usr/lib/envkit"
mkdir -p "$L" "$STAGE/usr/bin" "$STAGE/DEBIAN" "$STAGE/usr/share/applications" \
  "$STAGE/usr/share/polkit-1/actions" "$STAGE/usr/share/icons/hicolor/256x256/apps" "$STAGE/usr/share/doc/envkit"
for b in envkitd envkit envkit-mcp envkit-helper envkit-shell; do
  install -m 0755 "$T/$b" "$L/$b"
  strip --strip-unneeded "$L/$b" 2>/dev/null || true
done
ln -s ../lib/envkit/envkit-shell "$STAGE/usr/bin/envkit-app"
ln -s ../lib/envkit/envkit "$STAGE/usr/bin/envkit"
ln -s ../lib/envkit/envkit-mcp "$STAGE/usr/bin/envkit-mcp"
install -m 0644 "$HERE/net.envkit.helper.policy" "$STAGE/usr/share/polkit-1/actions/"
install -m 0644 "$ICON" "$STAGE/usr/share/icons/hicolor/256x256/apps/envkit.png"
cat >"$STAGE/usr/share/applications/envkit.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=EnvKit
Comment=Local web development stack: nginx, PHP, databases, mail, HTTPS .test sites
Exec=envkit-app
Icon=envkit
Terminal=false
Categories=Development;
StartupWMClass=envkit-shell
EOF
cat >"$STAGE/usr/share/doc/envkit/copyright" <<'EOF'
EnvKit. Licensed under GPL-3.0-only. Copyright EnvKit.
The full text is in LICENSE next to this file, the licences of the work of others in THIRD_PARTY_LICENSES.txt.
EOF
install -m 0644 "${LICENCES[@]}" "$STAGE/usr/share/doc/envkit/"

SIZE="$(du -sk "$STAGE/usr" | cut -f1)"
cat >"$STAGE/DEBIAN/control" <<EOF
Package: envkit
Version: $VERSION
Architecture: $ARCH
Maintainer: EnvKit <info@envkit.net>
Installed-Size: $SIZE
Section: devel
Priority: optional
Depends: libwebkit2gtk-4.1-0, libgtk-3-0, libayatana-appindicator3-1, nginx-light | nginx, php-fpm, redis-server, pkexec | policykit-1, ca-certificates
Recommends: mariadb-server, postgresql, nodejs, npm, libnss3-tools
Description: EnvKit local web development stack
 Runs nginx, PHP-FPM (one or more versions), Redis, MariaDB, PostgreSQL and Mailpit
 under one supervisor and serves project folders as https://<name>.test with a
 local certificate authority. Data lives in ~/.local/share/envkit.
EOF

mkdir -p "$OUT"
DEB="$OUT/envkit_${VERSION}_${ARCH}.deb"
dpkg-deb --root-owner-group -Zxz --build "$STAGE" "$DEB" >/dev/null
echo "$DEB ($(du -h "$DEB" | cut -f1))"
