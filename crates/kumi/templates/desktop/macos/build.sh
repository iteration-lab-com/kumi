#!/usr/bin/env bash
# Written once by `kumi desktop macos`; yours from here on.
# Compiles the native macOS .app bundle using swiftc (no Xcode GUI required).
# Usage: ./build.sh [--arch arm64|x86_64|universal] [--server <path>] [--debug] [--sign <identity>]
set -euo pipefail
cd "$(dirname "$0")"

TARGET="{{TARGET}}"
APP="build/${TARGET}.app"
SERVER_BIN=""
DEBUG=0
ARCH="$(uname -m)"
SIGN_ID="${CODESIGN_IDENTITY:-}"
MIN_MACOS="13.0"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --server) SERVER_BIN="$2"; shift 2 ;;
        --arch) ARCH="$2"; shift 2 ;;
        --sign) SIGN_ID="$2"; shift 2 ;;
        --debug) DEBUG=1; shift ;;
        *) shift ;;
    esac
done

mkdir -p "${APP}/Contents/MacOS" "${APP}/Contents/Resources"
cp Info.plist "${APP}/Contents/Info.plist"
if [[ -f "Resources/AppIcon.icns" ]]; then
    cp "Resources/AppIcon.icns" "${APP}/Contents/Resources/AppIcon.icns"
fi

if [[ -n "${SERVER_BIN}" && -f "${SERVER_BIN}" ]]; then
    cp "${SERVER_BIN}" "${APP}/Contents/Resources/kumi-server"
    chmod +x "${APP}/Contents/Resources/kumi-server"
fi

SWIFT_FLAGS=("-O")
if [[ "${DEBUG}" == "1" ]]; then
    SWIFT_FLAGS=("-Onone" "-g")
else
    # Drop stale debug symbols from prior dev builds so release bundles stay clean and signable.
    rm -rf "${APP}/Contents/MacOS/${TARGET}.dSYM"
fi

SOURCES=(
    Generated/Config.swift
    Generated/Routes.swift
    Generated/Client.swift
    Generated/Bridge.swift
    Generated/Shell.swift
    Menus.swift
    App.swift
)

compile_slice() {
    local slice_arch="$1"
    local out_bin="$2"
    swiftc "${SWIFT_FLAGS[@]}" \
        -target "${slice_arch}-apple-macos${MIN_MACOS}" \
        -framework Cocoa \
        -framework WebKit \
        -framework UserNotifications \
        -framework Security \
        "${SOURCES[@]}" \
        -o "${out_bin}"
}

OUT_BIN="${APP}/Contents/MacOS/${TARGET}"
case "${ARCH}" in
    arm64|x86_64)
        compile_slice "${ARCH}" "${OUT_BIN}"
        ;;
    universal)
        TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/kumi-macos-XXXXXX")"
        trap 'rm -rf "${TMP_DIR}"' EXIT
        compile_slice arm64 "${TMP_DIR}/${TARGET}-arm64"
        compile_slice x86_64 "${TMP_DIR}/${TARGET}-x86_64"
        lipo -create "${TMP_DIR}/${TARGET}-arm64" "${TMP_DIR}/${TARGET}-x86_64" -output "${OUT_BIN}"
        ;;
    *)
        echo "unsupported --arch '${ARCH}' (expected arm64, x86_64, or universal)" >&2
        exit 2
        ;;
esac

if [[ -n "${SIGN_ID}" ]]; then
    codesign --force --deep --options runtime --sign "${SIGN_ID}" "${APP}"
fi

echo "Built ${APP} (${ARCH})"
