#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR=""
if [ -n "${BASH_SOURCE[0]:-}" ]; then
	SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
fi

REPO="${OCELOT_REPO:-ocelotlang/ocelot}"
BRANCH="${OCELOT_BRANCH:-master}"
PREFIX="${OCELOT_PREFIX:-${PREFIX:-$HOME/.local}}"
BIN_DIR="${OCELOT_BIN_DIR:-}"
SOURCE_FILE="${OCELOT_SOURCE:-}"
OCELIB_SOURCE="${OCELOT_OCELIB:-}"
BIN_NAME="${OCELOT_BIN_NAME:-ocelot}"

usage() {
	cat <<'EOF'
usage: install_canary.sh [options]

Downloads the self-hosted Ocelot compiler's C source from the remote
repository's generated/ directory instead of the latest release, compiles it
with the local C compiler, and installs the binary along with the branch's
ocelib standard library beside it.

options:
  --branch NAME      repository branch (default: master)
  --prefix DIR       install prefix (default: ~/.local)
  --bin-dir DIR      binary directory (default: <prefix>/bin)
  --source FILE      use a local C source bundle instead of downloading
  --ocelib DIR       use a local ocelib directory instead of downloading
  -h, --help         show this help

environment:
  OCELOT_BRANCH      repository branch (default: master)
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
	--branch)
		[ $# -ge 2 ] || {
			echo "error: --branch needs a value" >&2
			exit 2
		}
		BRANCH="$2"
		shift 2
		;;
	--branch=*)
		BRANCH="${1#*=}"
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
		echo "error: unexpected argument: $1" >&2
		usage >&2
		exit 2
		;;
	esac
done

if [ -z "$BRANCH" ]; then
	echo "error: branch must not be empty" >&2
	exit 2
fi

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

TMP="$(mktemp -d "${TMPDIR:-/tmp}/ocelot-canary.XXXXXX")" || exit 2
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

if [ -n "$SOURCE_FILE" ]; then
	if [ ! -f "$SOURCE_FILE" ]; then
		echo "error: source bundle not found: $SOURCE_FILE" >&2
		exit 2
	fi
	SRC="$SOURCE_FILE"
else
	SRC="$TMP/$ASSET"
	download "https://raw.githubusercontent.com/$REPO/$BRANCH/generated/$ASSET" "$SRC"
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
	REPO_ZIP="$TMP/ocelot-branch.zip"
	download "https://github.com/$REPO/archive/refs/heads/$BRANCH.zip" "$REPO_ZIP"
	UNPACK="$TMP/unpack"
	mkdir -p "$UNPACK"
	if command -v unzip >/dev/null 2>&1; then
		unzip -q "$REPO_ZIP" -d "$UNPACK"
	elif command -v python3 >/dev/null 2>&1; then
		python3 -m zipfile -e "$REPO_ZIP" "$UNPACK"
	else
		echo "error: unzip or python3 is required to extract $REPO_ZIP" >&2
		exit 2
	fi
	OCELIB_SRC=""
	for candidate in "$UNPACK"/*/ocelib "$UNPACK"/ocelib; do
		if [ -d "$candidate" ]; then
			OCELIB_SRC="$candidate"
			break
		fi
	done
	if [ -z "$OCELIB_SRC" ]; then
		echo "error: branch archive for $BRANCH does not contain an ocelib directory" >&2
		exit 1
	fi
fi

BUILT="$TMP/$BIN_NAME$EXE"
echo "compiling the canary self-hosted compiler with $CC_BIN"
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
OCELIB_DEST="$BIN_DIR/ocelib"
rm -rf "$OCELIB_DEST"
cp -R "$OCELIB_SRC" "$OCELIB_DEST"
echo "installed ocelot (canary $REPO@$BRANCH) to $DEST"
echo "installed ocelib to $OCELIB_DEST"

case ":$PATH:" in
*":$BIN_DIR:"*) ;;
*) echo "note: add $BIN_DIR to PATH to run ocelot from any shell" ;;
esac
