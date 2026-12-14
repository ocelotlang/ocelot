#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR=""
if [ -n "${BASH_SOURCE[0]:-}" ]; then
	SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
fi

REPO="${OCELOT_REPO:-ocelotlang/ocelot}"
VERSION="${OCELOT_VERSION:-}"
PREFIX="${OCELOT_PREFIX:-${PREFIX:-$HOME/.local}}"
BIN_DIR="${OCELOT_BIN_DIR:-}"
SOURCE_FILE="${OCELOT_SOURCE:-}"
OCELIB_SOURCE="${OCELOT_OCELIB:-}"
BIN_NAME="${OCELOT_BIN_NAME:-ocelot}"

usage() {
	cat <<'EOF'
usage: install.sh [version] [options]

Downloads the self-hosted Ocelot compiler's C source for this platform,
compiles it with the local C compiler, and installs the binary along with
the ocelib standard library beside it.

options:
  version            release tag, e.g. v0.1.0 (default: latest release)
  --version VER      same as the positional version
  --prefix DIR       install prefix (default: ~/.local)
  --bin-dir DIR      binary directory (default: <prefix>/bin)
  --source FILE      use a local C source bundle instead of downloading
  --ocelib DIR       use a local ocelib directory instead of downloading
  -h, --help         show this help

environment:
  OCELOT_VERSION     release tag
  OCELOT_PREFIX      install prefix
  OCELOT_BIN_DIR     binary directory
  OCELOT_SOURCE      local C source bundle
  OCELOT_OCELIB      local ocelib directory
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
	--ocelib)
		[ $# -ge 2 ] || {
			echo "error: --ocelib needs a directory" >&2
			exit 2
		}
		OCELIB_SOURCE="$2"
		shift 2
		;;
	--ocelib=*)
		OCELIB_SOURCE="${1#*=}"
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
ARCHIVE=""
LD_FLAGS=()
case "$(uname -s 2>/dev/null || echo unknown)" in
Darwin)
	ASSET="ocelot_darwin.c"
	LD_FLAGS=(-lm)
	case "$(uname -m 2>/dev/null || echo unknown)" in
	arm64 | aarch64) ARCHIVE="ocelot-darwin-arm64.zip" ;;
	esac
	;;
Linux)
	ASSET="ocelot_linux.c"
	LD_FLAGS=(-lpthread -lm)
	case "$(uname -m 2>/dev/null || echo unknown)" in
	x86_64 | amd64) ARCHIVE="ocelot-linux-x86_64.zip" ;;
	esac
	;;
MINGW* | MSYS* | CYGWIN*)
	ASSET="ocelot_win.c"
	EXE=".exe"
	LD_FLAGS=(-lws2_32 -lm)
	case "$(uname -m 2>/dev/null || echo unknown)" in
	x86_64 | amd64) ARCHIVE="ocelot-windows-x86_64.zip" ;;
	esac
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

download() {
	url="$1"
	dest="$2"
	echo "downloading $url"
	if command -v curl >/dev/null 2>&1; then
		curl -fsSL --retry 3 -o "$dest" "$url"
	elif command -v wget >/dev/null 2>&1; then
		wget -qO "$dest" "$url"
	else
		echo "error: curl or wget is required to download $url" >&2
		exit 2
	fi
}

if [ -n "$VERSION" ]; then
	case "$VERSION" in
	v*) ;;
	*) VERSION="v$VERSION" ;;
	esac
	BASE_URL="https://github.com/$REPO/releases/download/$VERSION"
else
	BASE_URL="https://github.com/$REPO/releases/latest/download"
fi

if [ -n "$SOURCE_FILE" ]; then
	if [ ! -f "$SOURCE_FILE" ]; then
		echo "error: source bundle not found: $SOURCE_FILE" >&2
		exit 2
	fi
	SRC="$SOURCE_FILE"
else
	SRC="$TMP/$ASSET"
	download "$BASE_URL/$ASSET" "$SRC"
fi

if [ -n "$OCELIB_SOURCE" ]; then
	if [ ! -d "$OCELIB_SOURCE" ]; then
		echo "error: ocelib directory not found: $OCELIB_SOURCE" >&2
		exit 2
	fi
	OCELIB_SRC="$OCELIB_SOURCE"
elif [ -n "$SOURCE_FILE" ]; then
	if [ -n "$SCRIPT_DIR" ] && [ -d "$SCRIPT_DIR/../ocelib" ]; then
		OCELIB_SRC="$SCRIPT_DIR/../ocelib"
	elif [ -d "$PWD/ocelib" ]; then
		OCELIB_SRC="$PWD/ocelib"
	else
		echo "error: local ocelib not found; pass --ocelib DIR or set OCELOT_OCELIB" >&2
		exit 2
	fi
else
	if [ -z "$ARCHIVE" ]; then
		echo "error: no prebuilt release zip for this platform; pass --ocelib DIR or set OCELOT_OCELIB" >&2
		exit 2
	fi
	ARCHIVE_PATH="$TMP/$ARCHIVE"
	download "$BASE_URL/$ARCHIVE" "$ARCHIVE_PATH"
	UNPACK="$TMP/unpack"
	mkdir -p "$UNPACK"
	if command -v unzip >/dev/null 2>&1; then
		unzip -q "$ARCHIVE_PATH" -d "$UNPACK"
	elif command -v python3 >/dev/null 2>&1; then
		python3 -m zipfile -e "$ARCHIVE_PATH" "$UNPACK"
	else
		echo "error: unzip or python3 is required to extract $ARCHIVE" >&2
		exit 2
	fi
	OCELIB_SRC="$UNPACK/ocelib"
	if [ ! -d "$OCELIB_SRC" ]; then
		echo "error: $ARCHIVE does not contain an ocelib directory" >&2
		exit 1
	fi
fi

BUILT="$TMP/$BIN_NAME$EXE"
echo "compiling the self-hosted compiler with $CC_BIN"
"$CC_BIN" -std=c11 -O0 -w -fno-strict-aliasing -o "$BUILT" "$SRC" "${LD_FLAGS[@]}"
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
OCELIB_DEST="$BIN_DIR/ocelib"
rm -rf "$OCELIB_DEST"
cp -R "$OCELIB_SRC" "$OCELIB_DEST"
echo "installed ocelot to $DEST"
echo "installed ocelib to $OCELIB_DEST"

case ":$PATH:" in
*":$BIN_DIR:"*) ;;
*) echo "note: add $BIN_DIR to PATH to run ocelot from any shell" ;;
esac
