#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(dirname -- "$SCRIPT_DIR")"
PROJECT="$ROOT"
GENERATIONS="${OCELOT_BOOTSTRAP_GENERATIONS:-4}"
PROFILE="${OCELOT_BOOTSTRAP_PROFILE:-dev}"
SOURCE="$PROJECT/src/main.oc"
EXE=""
case "$(uname -s 2>/dev/null || echo unknown)" in
	MINGW*|MSYS*|CYGWIN*) EXE=".exe" ;;
esac

. "$SCRIPT_DIR/seed.sh"

cd "$ROOT" || exit 2

if [ ! -f "$SOURCE" ]; then
	echo "error: self-hosted compiler source not found: $SOURCE" >&2
	exit 2
fi
if [ ! -f "$PROJECT/ocelot.toml" ]; then
	echo "error: self-hosted compiler manifest not found: $PROJECT/ocelot.toml" >&2
	exit 2
fi
if ! [[ "$GENERATIONS" =~ ^[1-9][0-9]*$ ]]; then
	echo "error: OCELOT_BOOTSTRAP_GENERATIONS must be a positive integer" >&2
	exit 2
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/ocelot-bootstrap.XXXXXX")" || exit 2
trap 'rm -rf "$TMP"' EXIT

if [ -n "${OCE_BIN:-}" ]; then
	compiler="$OCE_BIN"
	case "$compiler" in
	/* | [A-Za-z]:[\\/]*) ;;
	*) compiler="$PWD/$compiler" ;;
	esac
else
	echo "building seed compiler from generated C source"
	compiler="$TMP/ocelot-seed$EXE"
	ocelot_build_seed "$compiler" "$ROOT"
fi

if [ ! -x "$compiler" ]; then
	echo "error: compiler not found or not executable: $compiler" >&2
	exit 2
fi

echo "ocelot bootstrap"
echo "seed compiler: $compiler"
echo "source: $SOURCE"
echo "generations: $GENERATIONS"
echo "profile: $PROFILE"
echo

gen=1
while [ "$gen" -le "$GENERATIONS" ]; do
	out="$TMP/ocelot-gen$gen$EXE"
	echo "generation $gen: $SOURCE -> $out"
	(cd "$PROJECT" && "$compiler" build -o "$out" -profile "$PROFILE" -diag short -color never)
	if [ ! -x "$out" ]; then
		echo "error: generation $gen did not produce an executable" >&2
		exit 1
	fi
	compiler="$out"
	gen=$((gen + 1))
done

cat >"$TMP/bootstrap-smoke.oc" <<'EOF'
fn main():
    var text = l"bootstrap"
               "ok"
    assert text == "bootstrap\nok"
EOF

echo
echo "checking generation $GENERATIONS"
"$compiler" run "$TMP/bootstrap-smoke.oc"
echo
echo "bootstrap succeeded through generation $GENERATIONS"
echo "final compiler: $compiler"
