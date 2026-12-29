#!/bin/sh
# Reflex installer — https://github.com/tafoya004/reflex
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/tafoya004/reflex/main/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/tafoya004/reflex/main/install.sh | sh -s -- --version v0.1.0
#   curl -fsSL https://raw.githubusercontent.com/tafoya004/reflex/main/install.sh | sh -s -- --dir /usr/local/bin
#   curl -fsSL https://raw.githubusercontent.com/tafoya004/reflex/main/install.sh | sh -s -- --from-source
#   curl -fsSL https://raw.githubusercontent.com/tafoya004/reflex/main/install.sh | sh -s -- --uninstall

set -eu

REPO="${REFLEX_REPO:-tafoya004/reflex}"
BIN_NAME="reflex"
VERSION="${REFLEX_VERSION:-latest}"
INSTALL_DIR="${REFLEX_INSTALL_DIR:-}"
FROM_SOURCE=0
UNINSTALL=0

# --- Helpers ---

info() {
    printf '\033[1;34m==>\033[0m %s\n' "$*"
}

ok() {
    printf '\033[1;32m✓\033[0m %s\n' "$*"
}

warn() {
    printf '\033[1;33m!\033[0m %s\n' "$*" >&2
}

die() {
    printf '\033[1;31merror:\033[0m %s\n' "$*" >&2
    exit 1
}

need_cmd() {
    command -v "$1" >/dev/null 2>&1 || die "Required command '$1' not found. Please install it and retry."
}

usage() {
    cat <<EOF
Reflex installer (${REPO})

Usage:
  install.sh [OPTIONS]

Options:
  -v, --version <TAG>   Install a specific release tag (e.g. v0.1.0; default: latest)
  -d, --dir <PATH>      Installation directory (default: ~/.local/bin)
      --from-source     Build and install from source using cargo
      --uninstall       Remove installed reflex binary
  -h, --help            Show this help message

Environment variables:
  REFLEX_VERSION        Release tag to install (default: latest)
  REFLEX_INSTALL_DIR    Override target installation directory
  REFLEX_REPO           Override GitHub repository (default: ${REPO})
EOF
}

# --- Argument Parsing ---

while [ $# -gt 0 ]; do
    case "$1" in
        -v|--version)
            [ $# -ge 2 ] || die "Missing value for $1"
            VERSION="$2"
            shift 2
            ;;
        -d|--dir)
            [ $# -ge 2 ] || die "Missing value for $1"
            INSTALL_DIR="$2"
            shift 2
            ;;
        --from-source)
            FROM_SOURCE=1
            shift
            ;;
        --uninstall)
            UNINSTALL=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "Unknown option: $1 (run with --help for usage)"
            ;;
    esac
done

if [ -z "$INSTALL_DIR" ]; then
    INSTALL_DIR="${HOME}/.local/bin"
fi

if [ "$UNINSTALL" -eq 1 ]; then
    TARGET_BIN="${INSTALL_DIR}/${BIN_NAME}"
    if [ -f "$TARGET_BIN" ]; then
        rm -f "$TARGET_BIN"
        ok "Removed ${TARGET_BIN}"
    else
        warn "Not found: ${TARGET_BIN}"
    fi
    exit 0
fi

# --- Platform Detection ---

detect_target() {
    OS="$(uname -s)"
    ARCH="$(uname -m)"

    case "$OS" in
        Linux)
            case "$ARCH" in
                x86_64|amd64)
                    # Prefer static musl binary on Linux so it works across any glibc/Alpine distro.
                    printf '%s' "x86_64-unknown-linux-musl"
                    ;;
                aarch64|arm64)
                    printf '%s' "aarch64-unknown-linux-gnu"
                    ;;
                *)
                    printf '%s' ""
                    ;;
            esac
            ;;
        Darwin)
            case "$ARCH" in
                x86_64)
                    printf '%s' "x86_64-apple-darwin"
                    ;;
                arm64|aarch64)
                    printf '%s' "aarch64-apple-darwin"
                    ;;
                *)
                    printf '%s' ""
                    ;;
            esac
            ;;
        *)
            printf '%s' ""
            ;;
    esac
}

download() {
    URL="$1"
    DEST="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --retry 3 --retry-delay 1 -o "$DEST" "$URL"
    elif command -v wget >/dev/null 2>&1; then
        wget -qO "$DEST" "$URL"
    else
        die "Neither 'curl' nor 'wget' is available."
    fi
}

verify_checksum() {
    ARCHIVE_FILE="$1"
    ARCHIVE_NAME="$2"
    CHECKSUMS_FILE="$3"

    EXPECTED="$(awk -v name="$ARCHIVE_NAME" '$2 == name || $2 == "*" name { print $1; exit }' "$CHECKSUMS_FILE")"
    if [ -z "$EXPECTED" ]; then
        warn "Checksum entry for ${ARCHIVE_NAME} not found; skipping verification."
        return 0
    fi

    if command -v sha256sum >/dev/null 2>&1; then
        ACTUAL="$(sha256sum "$ARCHIVE_FILE" | awk '{ print $1 }')"
    elif command -v shasum >/dev/null 2>&1; then
        ACTUAL="$(shasum -a 256 "$ARCHIVE_FILE" | awk '{ print $1 }')"
    else
        warn "No sha256sum/shasum tool found; skipping checksum verification."
        return 0
    fi

    if [ "$ACTUAL" != "$EXPECTED" ]; then
        die "Checksum mismatch for ${ARCHIVE_NAME}! Expected ${EXPECTED}, got ${ACTUAL}."
    fi
    ok "Verified SHA256 checksum"
}

install_from_source() {
    need_cmd cargo
    info "Building ${BIN_NAME} from source via cargo..."
    if [ "$VERSION" = "latest" ]; then
        cargo install --git "https://github.com/${REPO}.git" --locked --force
    else
        cargo install --git "https://github.com/${REPO}.git" --tag "$VERSION" --locked --force
    fi
    ok "Installed ${BIN_NAME} via cargo!"
    exit 0
}

if [ "$FROM_SOURCE" -eq 1 ]; then
    install_from_source
fi

# --- Prebuilt Binary Download ---

TARGET="$(detect_target)"
if [ -z "$TARGET" ]; then
    warn "No prebuilt binary available for $(uname -s)/$(uname -m)."
    if command -v cargo >/dev/null 2>&1; then
        warn "Falling back to building from source with cargo..."
        install_from_source
    fi
    die "Unsupported platform $(uname -s)/$(uname -m). Install Rust (https://rustup.rs) and run with --from-source."
fi

need_cmd tar

if [ "$VERSION" = "latest" ]; then
    BASE_URL="https://github.com/${REPO}/releases/latest/download"
else
    case "$VERSION" in
        v*) ;;
        *) VERSION="v${VERSION}" ;;
    esac
    BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
fi

ARCHIVE_NAME="${BIN_NAME}-${TARGET}.tar.gz"
ARCHIVE_URL="${BASE_URL}/${ARCHIVE_NAME}"
CHECKSUMS_URL="${BASE_URL}/checksums.txt"

TMP_DIR="$(mktemp -d 2>/dev/null || mktemp -d -t reflex-install)"
trap 'rm -rf "$TMP_DIR"' EXIT INT TERM

info "Downloading ${BIN_NAME} (${VERSION}) for ${TARGET}..."
if ! download "$ARCHIVE_URL" "${TMP_DIR}/${ARCHIVE_NAME}" 2>/dev/null; then
    warn "Could not download prebuilt release at ${ARCHIVE_URL}."
    if command -v cargo >/dev/null 2>&1; then
        warn "Falling back to building from source with cargo..."
        install_from_source
    fi
    die "Download failed. Check that a GitHub Release exists for '${VERSION}', or install Rust and retry with --from-source."
fi

if download "$CHECKSUMS_URL" "${TMP_DIR}/checksums.txt" 2>/dev/null; then
    verify_checksum "${TMP_DIR}/${ARCHIVE_NAME}" "$ARCHIVE_NAME" "${TMP_DIR}/checksums.txt"
fi

info "Extracting to ${INSTALL_DIR}..."
mkdir -p "$INSTALL_DIR"
tar -xzf "${TMP_DIR}/${ARCHIVE_NAME}" -C "$TMP_DIR"

EXTRACTED_BIN="$(find "$TMP_DIR" -maxdepth 3 -type f -name "$BIN_NAME" | head -n 1)"
[ -n "$EXTRACTED_BIN" ] || die "Binary '${BIN_NAME}' not found inside downloaded archive."

chmod +x "$EXTRACTED_BIN"
mv -f "$EXTRACTED_BIN" "${INSTALL_DIR}/${BIN_NAME}"

ok "Installed ${BIN_NAME} to ${INSTALL_DIR}/${BIN_NAME}"

# Check if INSTALL_DIR is in PATH
case ":${PATH}:" in
    *":${INSTALL_DIR}:"*)
        ;;
    *)
        warn "${INSTALL_DIR} is not currently in your PATH."
        printf '\n  Add this line to your shell profile (~/.bashrc, ~/.zshrc, or ~/.profile):\n\n'
        printf '    export PATH="%s:$PATH"\n\n' "$INSTALL_DIR"
        ;;
esac

if [ -x "${INSTALL_DIR}/${BIN_NAME}" ]; then
    "${INSTALL_DIR}/${BIN_NAME}" --version || true
fi
