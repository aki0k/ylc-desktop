#!/usr/bin/env bash
# Packages YLC.app and its .dmg for macOS with a valid ad-hoc signature on the whole bundle.
#
# The Rust linker only signs the executable. Inside a bundle that also carries Resources/ (the
# ONNX model and runtime), that leaves the bundle signature invalid, and Gatekeeper reports a
# downloaded copy as "damaged". Signing the bundle ad-hoc turns that into the usual
# "unidentified developer" prompt, which users can accept with right-click -> Open.
#
# Usage: ./tools/package-macos.sh   (after `bun run build` in web/ and `cargo build -p ylc --release`)

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${REPO_ROOT}"

OUT_DIR="target/packager"
APP="${OUT_DIR}/YLC.app"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' apps/ylc/Packager.toml)"
ARCH="$(uname -m)"
[[ "${ARCH}" == "arm64" ]] && ARCH="aarch64"
DMG="${OUT_DIR}/YLC_${VERSION}_${ARCH}.dmg"

cargo packager --release --config apps/ylc/Packager.toml --formats app

# No hardened runtime: with an ad-hoc identity, library validation would block the bundled
# ONNX Runtime dylib from loading.
codesign --force --deep --sign - "${APP}"
codesign --verify --deep --strict --verbose=2 "${APP}"

stage="$(mktemp -d)"
trap 'rm -rf "${stage}"' EXIT
ditto "${APP}" "${stage}/YLC.app"
ln -s /Applications "${stage}/Applications"
rm -f "${DMG}"
hdiutil create -quiet -volname "YLC" -srcfolder "${stage}" -fs HFS+ -format UDZO -ov "${DMG}"
hdiutil verify -quiet "${DMG}"

# Check the copy users actually get: the app inside the .dmg must carry a valid bundle signature.
mnt="${stage}/mnt"
mkdir -p "${mnt}"
hdiutil attach -quiet -readonly -nobrowse -mountpoint "${mnt}" "${DMG}"
codesign --verify --deep --strict "${mnt}/YLC.app" && echo "[package-macos] signature inside .dmg: valid"
hdiutil detach -quiet "${mnt}"

echo "[package-macos] ${APP}"
echo "[package-macos] ${DMG}"
