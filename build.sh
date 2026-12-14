#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
. "$here/fw/seed.sh"

EXE=""
case "$(uname -s 2>/dev/null || echo unknown)" in
MINGW* | MSYS* | CYGWIN*) EXE=".exe" ;;
esac

TMP="$(mktemp -d "${TMPDIR:-/tmp}/ocelot-build.XXXXXX")" || exit 2
trap 'rm -rf "$TMP"' EXIT

if [ -n "${OCE_BIN:-}" ]; then
	SEED="$OCE_BIN"
	case "$SEED" in
	/* | [A-Za-z]:[\\/]*) ;;
	*) SEED="$here/$SEED" ;;
	esac
else
	SEED="$TMP/ocelot-seed$EXE"
	ocelot_build_seed "$SEED" "$here"
fi

if [ ! -x "$SEED" ]; then
	echo "error: seed compiler not found or not executable: $SEED" >&2
	exit 2
fi

(cd "$here" && "$SEED" build -o "$here/ocelot$EXE" -profile release -diag short -color never)

echo "built $here/ocelot$EXE"
echo "the C runtime is embedded in the binary."
