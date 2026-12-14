#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(dirname -- "$SCRIPT_DIR")"
BENCH_DIR="$ROOT/benches"

if ! command -v hyperfine >/dev/null 2>&1; then
	echo "error: hyperfine is required" >&2
	exit 2
fi
if ! command -v goose >/dev/null 2>&1; then
	echo "error: the goose compiler is required" >&2
	exit 2
fi

OCE="${OCE_BIN:-$ROOT/ocelot}"
if [ ! -x "$OCE" ]; then
	echo "building ocelot compiler..."
	(cd "$ROOT" && ./build.sh)
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/ocelot-bench.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

names=()
for src in "$BENCH_DIR"/*.oc; do
	[ -f "$src" ] || continue
	name="$(basename -- "$src" .oc)"
	gsrc="$BENCH_DIR/$name.goose"
	[ -f "$gsrc" ] || continue
	names+=("$name")

	printf 'building %s...\n' "$name"
	"$OCE" build "$src" -o:"$TMP/$name-ocelot" -opt:3 -cc:gcc -diag:short -color:never >/dev/null
	goose build "$gsrc" -o "$TMP/$name-goose" >/dev/null 2>&1

	oc_out="$("$TMP/$name-ocelot")"
	go_out="$("$TMP/$name-goose")"
	if [ "$oc_out" != "$go_out" ]; then
		printf 'error: output mismatch for %s\n  ocelot: %s\n  goose:  %s\n' \
			"$name" "$oc_out" "$go_out" >&2
		exit 1
	fi
done

vbin=""
if command -v v >/dev/null 2>&1 && [ -f "$BENCH_DIR/primes.v" ]; then
	printf 'building primes.v with v...\n'
	if v -prod "$BENCH_DIR/primes.v" -o "$TMP/primes-vlang" >/dev/null 2>&1; then
		vbin="$TMP/primes-vlang"
	fi
fi

if [ "${#names[@]}" -eq 0 ]; then
	echo "error: no benchmarks found in $BENCH_DIR" >&2
	exit 2
fi

runs="${BENCH_RUNS:-20}"
warmup="${BENCH_WARMUP:-3}"

for name in "${names[@]}"; do
	echo
	echo "=== $name ==="
	args=(
		-n "$name ocelot" "$TMP/$name-ocelot"
		-n "$name goose" "$TMP/$name-goose"
	)
	if [ "$name" = "primes" ] && [ -n "$vbin" ]; then
		args+=(-n "primes vlang" "$vbin")
	fi
	hyperfine --warmup "$warmup" --runs "$runs" --shell=none \
		--export-json "$TMP/$name.json" "${args[@]}"
done

echo
echo "=== summary ==="
python3 - "$TMP" "${names[@]}" <<'PY'
import json
import os
import sys

tmp = sys.argv[1]
names = sys.argv[2:]
print(f"{'benchmark':<14} {'ocelot ms':>10} {'goose ms':>10} {'ocelot/goose':>13}  result")
print("-" * 64)
for name in names:
    with open(os.path.join(tmp, name + ".json"), "r", encoding="utf-8") as handle:
        results = {entry["command"]: entry["mean"] for entry in json.load(handle)["results"]}
    oc = results[name + " ocelot"]
    go = results[name + " goose"]
    ratio = go / oc if oc > 0 else 0.0
    verdict = "faster" if oc < go else "slower"
    print(f"{name:<14} {oc * 1000:>10.3f} {go * 1000:>10.3f} {ratio:>12.2f}x  {verdict}")
    if name == "primes" and "primes vlang" in results:
        vl = results["primes vlang"]
        vratio = vl / oc if oc > 0 else 0.0
        vverdict = "faster" if oc < vl else "slower"
        print(f"{'  vs vlang':<14} {oc * 1000:>10.3f} {vl * 1000:>10.3f} {vratio:>12.2f}x  {vverdict}")
PY
