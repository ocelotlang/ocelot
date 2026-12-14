#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(dirname -- "$SCRIPT_DIR")"
PROJECT="$ROOT"
SOURCE="$PROJECT/src/main.oc"
GENERATIONS="${OCELOT_SELF_GENERATIONS:-4}"
PROFILE="${OCELOT_SELF_PROFILE:-release}"
EXE=""
case "$(uname -s 2>/dev/null || echo unknown)" in
MINGW* | MSYS* | CYGWIN*) EXE=".exe" ;;
esac

. "$SCRIPT_DIR/seed.sh"

if ! [[ "$GENERATIONS" =~ ^[1-9][0-9]*$ ]]; then
	echo "error: OCELOT_SELF_GENERATIONS must be a positive integer" >&2
	exit 2
fi
if [ ! -f "$SOURCE" ]; then
	echo "error: self-hosted compiler source not found: $SOURCE" >&2
	exit 2
fi
if [ ! -f "$PROJECT/ocelot.toml" ]; then
	echo "error: self-hosted compiler manifest not found: $PROJECT/ocelot.toml" >&2
	exit 2
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/ocelot-self-test.XXXXXX")" || exit 2
trap 'rm -rf "$TMP"' EXIT

if [ -n "${OCE_BIN:-}" ]; then
	SEED="$OCE_BIN"
	case "$SEED" in
	/* | [A-Za-z]:[\\/]*) ;;
	*) SEED="$PWD/$SEED" ;;
	esac
else
	echo "building seed compiler from generated C source"
	SEED="$TMP/ocelot-seed$EXE"
	ocelot_build_seed "$SEED" "$ROOT"
fi

if [ ! -x "$SEED" ]; then
	echo "error: seed compiler not found or not executable: $SEED" >&2
	exit 2
fi

echo "self-hosted compiler test"
echo "seed compiler: $SEED"
echo "generations: $GENERATIONS"
echo "profile: $PROFILE"
echo

COMPILER="$TMP/ocelot-gen1$EXE"
echo "generation 1: $SOURCE -> $COMPILER"
(cd "$PROJECT" && "$SEED" build -o "$COMPILER" -profile "$PROFILE" -diag short -color never)
if [ ! -x "$COMPILER" ]; then
	echo "error: generation 1 did not produce an executable" >&2
	exit 1
fi

gen=2
while [ "$gen" -le "$GENERATIONS" ]; do
	out="$TMP/ocelot-gen$gen$EXE"
	echo "generation $gen: $SOURCE -> $out"
	(cd "$PROJECT" && "$COMPILER" build -o "$out" -profile "$PROFILE" -diag short -color never)
	if [ ! -x "$out" ]; then
		echo "error: generation $gen did not produce an executable" >&2
		exit 1
	fi
	COMPILER="$out"
	gen=$((gen + 1))
done

echo
echo "bootstrap succeeded through generation $GENERATIONS"
echo "testing samples with generation $GENERATIONS"
echo

OCE_BIN="$COMPILER" "$SCRIPT_DIR/test.sh"
