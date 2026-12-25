#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PREFIX="${PREFIX:-/usr/local}"
case "${PREFIX}" in
    /*) ;;
    *) PREFIX="${PWD}/${PREFIX}" ;;
esac
BIN_DIR="${PREFIX}/bin"
IBUS_COMPONENT_DIR="${IBUS_COMPONENT_DIR:-/usr/share/ibus/component}"
APP_DIR="${APP_DIR:-/usr/share/applications}"
ICON_DIR="${ICON_DIR:-${PREFIX}/share/icons/hicolor}"

if ! command -v cargo >/dev/null 2>&1; then
    echo "cargo is required to build mskey-linux" >&2
    exit 1
fi

if ! pkg-config --exists gtk+-3.0; then
    echo "gtk+-3.0 development headers not found (Ubuntu/Debian: sudo apt install libgtk-3-dev)" >&2
    exit 1
fi

cd "${ROOT_DIR}"
cargo build --release -p mskey-linux

TARGET_DIR="${CARGO_TARGET_DIR:-${ROOT_DIR}/target}"
BIN_SRC="${TARGET_DIR}/release/mskey-linux"

as_needed() {
    local dir="$1"
    shift
    while [ ! -e "${dir}" ]; do
        dir="$(dirname "${dir}")"
    done
    if [ "$(id -u)" -eq 0 ] || [ -w "${dir}" ]; then
        "$@"
    else
        sudo "$@"
    fi
}

install_to() {
    as_needed "$(dirname "$3")" install -Dm"$1" "$2" "$3"
}

install_to 755 "${BIN_SRC}" "${BIN_DIR}/mskey-linux"
TMP_XML="$(mktemp)"
TMP_DESKTOP="$(mktemp)"
FCITX_BUILD=""
trap 'rm -f "${TMP_XML}" "${TMP_DESKTOP}"; rm -rf "${FCITX_BUILD}"' EXIT
"${BIN_DIR}/mskey-linux" --print-xml > "${TMP_XML}"
install_to 644 "${TMP_XML}" "${IBUS_COMPONENT_DIR}/mskey.xml"
EXEC_PATH="${BIN_DIR}/mskey-linux"
case "${EXEC_PATH}" in
    *[[:space:]]*) EXEC_PATH="\"${EXEC_PATH}\"" ;;
esac
EXEC_PATH="$(printf '%s' "${EXEC_PATH}" | sed 's/[\\&#]/\\&/g')"
sed "s#/usr/local/bin/mskey-linux#${EXEC_PATH}#g" "${ROOT_DIR}/data/mskey.desktop" > "${TMP_DESKTOP}"
install_to 644 "${TMP_DESKTOP}" "${APP_DIR}/mskey.desktop"
for size in 32 48 64 128 256 512; do
    install_to 644 "${ROOT_DIR}/assets/branding/mskey-${size}.png" "${ICON_DIR}/${size}x${size}/apps/mskey.png"
done
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    as_needed "${ICON_DIR}" gtk-update-icon-cache -q -t -f "${ICON_DIR}" || true
fi

if command -v cmake >/dev/null 2>&1 && pkg-config --exists Fcitx5Core; then
    cargo build --release -p mskey-ffi
    FFI_LIB="${TARGET_DIR}/release/libmskey_ffi.a"
    if [ ! -f "${FFI_LIB}" ] && [ -f "${TARGET_DIR}/release/libmskey_ffi.so" ]; then
        FFI_LIB="${TARGET_DIR}/release/libmskey_ffi.so"
    fi
    if [ -f "${FFI_LIB}" ]; then
        FCITX_BUILD="$(mktemp -d)"
        cmake -S "${ROOT_DIR}/linux/fcitx5" -B "${FCITX_BUILD}" \
            -DCMAKE_BUILD_TYPE=Release \
            -DCMAKE_INSTALL_PREFIX=/usr \
            -DMSKEY_FFI_LIB="${FFI_LIB}"
        cmake --build "${FCITX_BUILD}" -j"$(nproc 2>/dev/null || echo 2)"
        if [ "$(id -u)" -eq 0 ]; then
            cmake --install "${FCITX_BUILD}"
        else
            sudo cmake --install "${FCITX_BUILD}"
        fi
        if command -v fcitx5 >/dev/null 2>&1 && pgrep -x fcitx5 >/dev/null 2>&1; then
            fcitx5 -r -d >/dev/null 2>&1 || true
        fi
        echo "Installed MS Key Fcitx5 addon."
    fi
fi

echo "Installed ${BIN_DIR}/mskey-linux"
echo "Installed ${IBUS_COMPONENT_DIR}/mskey.xml"
echo "Installed ${APP_DIR}/mskey.desktop"

if command -v ibus >/dev/null 2>&1 && pgrep -x ibus-daemon >/dev/null 2>&1; then
    ibus write-cache >/dev/null 2>&1 || true
    ibus restart >/dev/null 2>&1 || true
    echo "Reloaded running IBus daemon."
fi
