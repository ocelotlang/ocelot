#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(dirname -- "$SCRIPT_DIR")"
PROJECT="$ROOT"
SOURCE="$PROJECT/src/main.oc"
OUT_DIR="$ROOT/generated"
COMPILER="${OCE_BIN:-}"

. "$SCRIPT_DIR/seed.sh"

usage() {
	cat <<'EOF'
usage: bootstrap-src.sh [options]

Builds the self-hosted compiler with a seed compiler, then uses
`-src-target` to write self-contained C source bundles into generated/:
  ocelot_win.c     (windows.x86_64)
  ocelot_darwin.c  (darwin.arm64)
  ocelot_linux.c   (linux.x86_64)

options:
  --compiler PATH  seed compiler to use (default: compile the checked-in
                   generated/ocelot_<platform>.c bundle with the system C compiler)
  --out DIR        output directory (default: generated/)
  -h, --help       show this help

environment:
  OCE_BIN          seed compiler path, same as --compiler
EOF
}

while [ $# -gt 0 ]; do
	case "$1" in
	-h | --help)
		usage
		exit 0
		;;
	--compiler)
		[ $# -ge 2 ] || {
			echo "error: --compiler needs a path" >&2
			exit 2
		}
		COMPILER="$2"
		shift 2
		;;
	--compiler=*)
		COMPILER="${1#*=}"
		shift
		;;
	--out)
		[ $# -ge 2 ] || {
			echo "error: --out needs a directory" >&2
			exit 2
		}
		OUT_DIR="$2"
		shift 2
		;;
	--out=*)
		OUT_DIR="${1#*=}"
		shift
		;;
	*)
		echo "error: unknown argument: $1" >&2
		usage >&2
		exit 2
		;;
	esac
done

if [ ! -f "$SOURCE" ]; then
	echo "error: self-hosted compiler source not found: $SOURCE" >&2
	exit 2
fi
if [ ! -f "$PROJECT/ocelot.toml" ]; then
	echo "error: self-hosted compiler manifest not found: $PROJECT/ocelot.toml" >&2
	exit 2
fi

if [ -n "$COMPILER" ]; then
	case "$COMPILER" in
	/* | [A-Za-z]:[\\/]*) ;;
	*) COMPILER="$PWD/$COMPILER" ;;
	esac
fi
case "$OUT_DIR" in
/* | [A-Za-z]:[\\/]*) ;;
*) OUT_DIR="$PWD/$OUT_DIR" ;;
esac

cd "$PROJECT"

EXE=""
case "$(uname -s 2>/dev/null || echo unknown)" in
MINGW* | MSYS* | CYGWIN*) EXE=".exe" ;;
esac

TMP="$(mktemp -d "${TMPDIR:-/tmp}/ocelot-src-bootstrap.XXXXXX")" || exit 2
trap 'rm -rf "$TMP"' EXIT

if [ -z "$COMPILER" ]; then
	echo "building seed compiler from generated C source"
	COMPILER="$TMP/ocelot-seed$EXE"
	ocelot_build_seed "$COMPILER" "$ROOT"
fi

if [ ! -x "$COMPILER" ]; then
	echo "error: seed compiler not found or not executable: $COMPILER" >&2
	exit 2
fi

SELF="$TMP/ocelot$EXE"
echo "seed compiler: $COMPILER"
echo "building the self-hosted compiler"
"$COMPILER" build -o "$SELF" -profile release -diag short -color never
if [ ! -x "$SELF" ]; then
	echo "error: the seed compiler did not produce a self-hosted compiler" >&2
	exit 1
fi

mkdir -p "$OUT_DIR"

generate() {
	target="$1"
	name="$2"
	out="$OUT_DIR/$name"
	echo "generating $name ($target)"
	"$SELF" build -src-target "$target" -o "$out" -diag short -color never
	if [ ! -s "$out" ]; then
		echo "error: $name was not written" >&2
		exit 1
	fi
	echo "wrote $out"
}

generate windows.x86_64 ocelot_win.c
generate darwin.arm64 ocelot_darwin.c
generate linux.x86_64 ocelot_linux.c

echo
echo "source bundles are up to date in $OUT_DIR"
