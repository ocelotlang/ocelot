#!/usr/bin/env bash
set -euo pipefail

REPO="${OCELOT_REPO:-ocelotlang/ocelot}"
VERSION="${OCELOT_VERSION:-}"
PREFIX="${OCELOT_PREFIX:-${PREFIX:-$HOME/.local}}"
BIN_DIR="${OCELOT_BIN_DIR:-}"
SOURCE_FILE="${OCELOT_SOURCE:-}"
BIN_NAME="${OCELOT_BIN_NAME:-ocelot}"

usage() {
	cat <<'EOF'
usage: install.sh [version] [options]

Downloads the self-hosted Ocelot compiler's C source for this platform,
compiles it with the local C compiler, and installs the binary.

options:
  version            release tag, e.g. v0.1.0 (default: latest release)
  --version VER      same as the positional version
  --prefix DIR       install prefix (default: ~/.local)
  --bin-dir DIR      binary directory (default: <prefix>/bin)
  --source FILE      use a local C source bundle instead of downloading
  -h, --help         show this help

environment:
  OCELOT_VERSION     release tag
  OCELOT_PREFIX      install prefix
  OCELOT_BIN_DIR     binary directory
  OCELOT_SOURCE      local C source bundle
  OCELOT_REPO        GitHub repository (default: ocelotlang/ocelot)
  CC                 C compiler to use
EOF
}

while [ $# -gt 0 ]; do
	case "$1" in
	-h | --help)
		usage
		exit 0
		;;
	--version)
		[ $# -ge 2 ] || {
			echo "error: --version needs a value" >&2
			exit 2
		}
		VERSION="$2"
		shift 2
		;;
	--version=*)
		VERSION="${1#*=}"
		shift
		;;
	--prefix)
		[ $# -ge 2 ] || {
			echo "error: --prefix needs a directory" >&2
			exit 2
		}
		PREFIX="$2"
		shift 2
		;;
	--prefix=*)
		PREFIX="${1#*=}"
		shift
		;;
	--bin-dir)
		[ $# -ge 2 ] || {
			echo "error: --bin-dir needs a directory" >&2
			exit 2
		}
		BIN_DIR="$2"
		shift 2
		;;
	--bin-dir=*)
		BIN_DIR="${1#*=}"
		shift
		;;
	--source)
		[ $# -ge 2 ] || {
			echo "error: --source needs a file" >&2
			exit 2
		}
		SOURCE_FILE="$2"
		shift 2
		;;
	--source=*)
		SOURCE_FILE="${1#*=}"
		shift
		;;
	-*)
		echo "error: unknown option: $1" >&2
		usage >&2
		exit 2
		;;
	*)
		VERSION="$1"
		shift
		;;
	esac
done

if [ -z "$BIN_DIR" ]; then
	BIN_DIR="$PREFIX/bin"
fi

EXE=""
LD_FLAGS=()
case "$(uname -s 2>/dev/null || echo unknown)" in
Darwin)
	ASSET="ocelot_darwin.c"
	LD_FLAGS=(-lm)
	;;
Linux)
	ASSET="ocelot_linux.c"
	LD_FLAGS=(-lpthread -lm)
	;;
MINGW* | MSYS* | CYGWIN*)
	ASSET="ocelot_win.c"
	EXE=".exe"
	LD_FLAGS=(-lws2_32 -lm)
	;;
*)
	echo "error: unsupported operating system: $(uname -s 2>/dev/null || echo unknown)" >&2
	exit 2
	;;
esac

CC_BIN="${CC:-}"
if [ -z "$CC_BIN" ]; then
	for candidate in cc clang gcc; do
		if command -v "$candidate" >/dev/null 2>&1; then
			CC_BIN="$candidate"
			break
		fi
	done
fi
if [ -z "$CC_BIN" ]; then
	echo "error: no C compiler found (set CC to a C11 compiler)" >&2
	exit 2
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/ocelot-install.XXXXXX")" || exit 2
trap 'rm -rf "$TMP"' EXIT

if [ -n "$SOURCE_FILE" ]; then
	if [ ! -f "$SOURCE_FILE" ]; then
		echo "error: source bundle not found: $SOURCE_FILE" >&2
		exit 2
	fi
	SRC="$SOURCE_FILE"
else
	if [ -n "$VERSION" ]; then
		case "$VERSION" in
		v*) ;;
		*) VERSION="v$VERSION" ;;
		esac
		URL="https://github.com/$REPO/releases/download/$VERSION/$ASSET"
	else
		URL="https://github.com/$REPO/releases/latest/download/$ASSET"
	fi
	SRC="$TMP/$ASSET"
	echo "downloading $URL"
	if command -v curl >/dev/null 2>&1; then
		curl -fsSL --retry 3 -o "$SRC" "$URL"
	elif command -v wget >/dev/null 2>&1; then
		wget -qO "$SRC" "$URL"
	else
		echo "error: curl or wget is required to download $ASSET" >&2
		exit 2
	fi
fi

BUILT="$TMP/$BIN_NAME$EXE"
echo "compiling the self-hosted compiler with $CC_BIN"
"$CC_BIN" -std=c11 -O2 -w -fno-strict-aliasing -o "$BUILT" "$SRC" "${LD_FLAGS[@]}"
if [ ! -x "$BUILT" ]; then
	echo "error: C compilation did not produce an executable" >&2
	exit 1
fi
"$BUILT" -v

if ! mkdir -p "$BIN_DIR"; then
	echo "error: cannot create install directory: $BIN_DIR" >&2
	exit 1
fi
DEST="$BIN_DIR/$BIN_NAME$EXE"
mv -f "$BUILT" "$DEST"
chmod 755 "$DEST"
echo "installed ocelot to $DEST"

case ":$PATH:" in
*":$BIN_DIR:"*) ;;
*) echo "note: add $BIN_DIR to PATH to run ocelot from any shell" ;;
esac
