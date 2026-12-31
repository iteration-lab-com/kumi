#!/usr/bin/env bash
# Written once by `kumi desktop linux`; yours from here on.
# Compiles the native Linux WebKitGTK desktop shell and packages a portable AppDir.
set -euo pipefail
cd "$(dirname "$0")"

TARGET="{{CRATE}}"
DISPLAY="{{DISPLAY}}"
APP_ID="{{BUNDLE}}"
SERVER_BIN=""
PROFILE="release"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --server) SERVER_BIN="$2"; shift 2 ;;
        --debug) PROFILE="debug"; shift ;;
        *) shift ;;
    esac
done

if [[ "${PROFILE}" == "release" ]]; then
    cargo build --release
else
    cargo build
fi

TARGET_DIR="${CARGO_TARGET_DIR:-target}"
APPDIR="build/${TARGET}.AppDir"
mkdir -p "${APPDIR}/usr/bin"
cp "${TARGET_DIR}/${PROFILE}/${TARGET}" "${APPDIR}/usr/bin/${TARGET}"
chmod +x "${APPDIR}/usr/bin/${TARGET}"
cat > "${APPDIR}/AppRun" <<'APPRUN'
#!/usr/bin/env sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "${HERE}/usr/bin/{{CRATE}}" "$@"
APPRUN
chmod +x "${APPDIR}/AppRun"

if [[ -n "${SERVER_BIN}" && -f "${SERVER_BIN}" ]]; then
    cp "${SERVER_BIN}" "${APPDIR}/usr/bin/kumi-server"
    chmod +x "${APPDIR}/usr/bin/kumi-server"
fi

if [[ -f "icons/256x256.png" ]]; then
    mkdir -p "${APPDIR}/usr/share/icons/hicolor/256x256/apps"
    cp "icons/256x256.png" "${APPDIR}/usr/share/icons/hicolor/256x256/apps/${APP_ID}.png"
    cp "icons/256x256.png" "${APPDIR}/${APP_ID}.png"
fi
if [[ -f "icons/512x512.png" ]]; then
    mkdir -p "${APPDIR}/usr/share/icons/hicolor/512x512/apps"
    cp "icons/512x512.png" "${APPDIR}/usr/share/icons/hicolor/512x512/apps/${APP_ID}.png"
fi

cat > "${APPDIR}/${APP_ID}.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=${DISPLAY}
Exec=${TARGET} %u
Terminal=false
Categories=Utility;
{{ICON_LINE}}{{SCHEME_MIME}}EOF

echo "Built ${APPDIR}"
