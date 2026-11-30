#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Builds OpnTerm's Linux packages from a release binary:
#   deb  (Debian, Ubuntu)   needs dpkg-deb
#   rpm  (Fedora)           needs rpmbuild
#   arch (Arch Linux)       needs makepkg (run as a normal user)
#   tar  (the files under /usr, for the AUR opnterm-bin package)
#
# Usage: packaging/linux/build-packages.sh <version> <binary> <out-dir> <format>...
# Example: packaging/linux/build-packages.sh 0.2.2 target/release/opnterm-mac dist deb rpm
set -euo pipefail

VERSION="$1"
BIN="$2"
OUT="$3"
shift 3
FORMATS=("$@")

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
ARCH_DEB=amd64
ARCH_RPM=x86_64
SUMMARY="Terminal and SSH, Telnet and SFTP connection manager"
URL="https://github.com/Stevy2191/OpnTerm"

case "$VERSION" in
  *[!0-9A-Za-z.+~-]* | "") echo "bad version: $VERSION" >&2; exit 1 ;;
esac
test -x "$BIN" || { echo "no binary at $BIN" >&2; exit 1; }
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# The files every package installs, laid out under /usr.
STAGE="$WORK/stage"
install -Dm755 "$BIN" "$STAGE/usr/bin/opnterm"
install -Dm644 "$HERE/opnterm.desktop" "$STAGE/usr/share/applications/opnterm.desktop"
install -Dm644 "$HERE/io.github.stevy2191.OpnTerm.metainfo.xml" \
  "$STAGE/usr/share/metainfo/io.github.stevy2191.OpnTerm.metainfo.xml"
for s in 32 48 64 128 256 512; do
  install -Dm644 "$HERE/icons/opnterm-$s.png" \
    "$STAGE/usr/share/icons/hicolor/${s}x${s}/apps/opnterm.png"
done
install -Dm644 "$ROOT/LICENSE" "$STAGE/usr/share/licenses/opnterm/LICENSE"
install -Dm644 "$ROOT/NOTICE" "$STAGE/usr/share/doc/opnterm/NOTICE"
for f in "$ROOT"/apps/opnterm-mac/assets/fonts/*-LICENSE.txt; do
  install -Dm644 "$f" "$STAGE/usr/share/doc/opnterm/fonts/$(basename "$f")"
done

build_deb() {
  local d="$WORK/deb"
  cp -a "$STAGE" "$d"
  mkdir -p "$d/DEBIAN"
  # Debian keeps licenses in /usr/share/doc/<package>/copyright.
  mkdir -p "$d/usr/share/doc/opnterm"
  mv "$d/usr/share/licenses/opnterm/LICENSE" "$d/usr/share/doc/opnterm/copyright"
  rm -rf "$d/usr/share/licenses"
  local size
  size="$(du -sk "$d/usr" | cut -f1)"
  # libxcb and libxkbcommon are linked; Vulkan and Wayland are loaded at
  # run time, so they are listed by hand.
  cat > "$d/DEBIAN/control" <<EOF
Package: opnterm
Version: $VERSION
Architecture: $ARCH_DEB
Maintainer: OpnTerm contributors <noreply@github.com>
Installed-Size: $size
Depends: libc6 (>= 2.35), libgcc-s1, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libvulkan1, libwayland-client0
Recommends: mesa-vulkan-drivers
Section: net
Priority: optional
Homepage: $URL
Description: $SUMMARY
 A fast, native terminal with an organised host sidebar, credentials in an
 encrypted vault, tabs and split panes, SFTP files, output highlighting,
 snippets, tmux sessions and skins.
EOF
  dpkg-deb --root-owner-group --build "$d" "$OUT/opnterm_${VERSION}_${ARCH_DEB}.deb"
}

build_rpm() {
  local top="$WORK/rpm"
  mkdir -p "$top"/{BUILD,RPMS,SOURCES,SPECS,SRPMS,BUILDROOT}
  # RPM versions cannot contain '-'; a pre-release becomes "0.3.0~beta1".
  local v="${VERSION//-/\~}"
  cat > "$top/SPECS/opnterm.spec" <<EOF
Name:           opnterm
Version:        $v
Release:        1
Summary:        $SUMMARY
License:        GPL-3.0-or-later
URL:            $URL
# rpm finds the linked libraries itself; Vulkan and Wayland are loaded at
# run time.
Requires:       vulkan-loader
Requires:       libwayland-client
Recommends:     mesa-vulkan-drivers

%description
A fast, native terminal with an organised host sidebar, credentials in an
encrypted vault, tabs and split panes, SFTP files, output highlighting,
snippets, tmux sessions and skins.

%install
cp -a "$STAGE"/. %{buildroot}/

%files
%license /usr/share/licenses/opnterm/LICENSE
/usr/bin/opnterm
/usr/share/applications/opnterm.desktop
/usr/share/metainfo/io.github.stevy2191.OpnTerm.metainfo.xml
/usr/share/icons/hicolor/*/apps/opnterm.png
/usr/share/doc/opnterm
EOF
  # The binary is already stripped and optimised; no debuginfo package.
  rpmbuild -bb \
    --define "_topdir $top" \
    --define "debug_package %{nil}" \
    --define "__strip /bin/true" \
    "$top/SPECS/opnterm.spec"
  cp "$top/RPMS/$ARCH_RPM/"opnterm-*.rpm "$OUT/opnterm-${VERSION}-1.${ARCH_RPM}.rpm"
}

build_arch() {
  local d="$WORK/arch"
  mkdir -p "$d"
  tar -C "$STAGE" -cf "$d/opnterm-stage.tar" .
  # pkgver may not contain '-'.
  local v="${VERSION//-/_}"
  cat > "$d/PKGBUILD" <<EOF
pkgname=opnterm
pkgver=$v
pkgrel=1
pkgdesc="$SUMMARY"
arch=('x86_64')
url="$URL"
license=('GPL-3.0-or-later')
depends=('glibc' 'gcc-libs' 'libxcb' 'libxkbcommon' 'libxkbcommon-x11' 'vulkan-icd-loader' 'wayland')
optdepends=('vulkan-driver: GPU drawing (for example vulkan-radeon, vulkan-intel or nvidia-utils)')
options=('!strip' '!debug')
source=('opnterm-stage.tar')
noextract=('opnterm-stage.tar')
sha256sums=('SKIP')

package() {
  tar -C "\$pkgdir" -xf "\$srcdir/opnterm-stage.tar"
}
EOF
  (cd "$d" && PKGDEST="$OUT" makepkg --nodeps --noconfirm --force)
}

build_tar() {
  tar -C "$STAGE" --owner=0 --group=0 --numeric-owner -czf \
    "$OUT/opnterm-${VERSION}-x86_64-linux.tar.gz" usr
}

for f in "${FORMATS[@]}"; do
  case "$f" in
    deb) build_deb ;;
    tar) build_tar ;;
    rpm) build_rpm ;;
    arch) build_arch ;;
    *) echo "unknown format: $f" >&2; exit 1 ;;
  esac
done
ls -la "$OUT"
