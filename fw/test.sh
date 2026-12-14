#!/usr/bin/env bash
set -u

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(dirname -- "$SCRIPT_DIR")"
cd "$ROOT" || {
	echo "error: cannot change directory to $ROOT" >&2
	exit 2
}

. "$SCRIPT_DIR/seed.sh"

EXE=""
case "$(uname -s 2>/dev/null || echo unknown)" in
MINGW* | MSYS* | CYGWIN*) EXE=".exe" ;;
esac

TMP="$(mktemp -d "${TMPDIR:-/tmp}/ocelot-test.XXXXXX")" || exit 2
trap 'rm -rf "$TMP"' EXIT

BIN="${OCE_BIN:-}"
if [ -n "$BIN" ]; then
	case "$BIN" in
	/* | [A-Za-z]:[\\/]*) ;;
	*) BIN="$ROOT/$BIN" ;;
	esac
else
	echo "building self-hosted compiler..."
	SEED="$TMP/ocelot-seed$EXE"
	ocelot_build_seed "$SEED" "$ROOT" || exit 2
	BIN="$TMP/ocelot$EXE"
	(cd "$ROOT" && "$SEED" build -o "$BIN" -profile release -diag short -color never) || exit 2
fi
if [ ! -x "$BIN" ]; then
	echo "error: compiler not found or not executable: $BIN" >&2
	exit 2
fi

RESULTS="$TMP/results"
: >"$RESULTS"

BASELINES=()
while IFS= read -r line; do
	BASELINES+=("$line")
done < <(
	find "$ROOT/samples" -type d -name 'baseline_*' -not -path '*/target/*' 2>/dev/null | sort
)
if [ "${#BASELINES[@]}" -eq 0 ]; then
	echo "error: no baseline_* directories found under $ROOT/examples" >&2
	exit 2
fi

run_with_timeout() {
	if command -v timeout >/dev/null 2>&1; then
		timeout "${TEST_TIMEOUT:-60}" "$@"
	elif command -v perl >/dev/null 2>&1; then
		perl -e 'alarm shift; exec @ARGV' "${TEST_TIMEOUT:-60}" "$@"
	else
		"$@"
	fi
}

echo "ocelot sample tests"
echo "compiler: $BIN"
echo "baselines: ${#BASELINES[@]}"
echo

index=0
for dir in "${BASELINES[@]}"; do
	rel="${dir#"$ROOT"/}"
	FILES=()
	while IFS= read -r line; do
		FILES+=("$line")
	done < <(find "$dir" -maxdepth 1 -type f -name '*.oc' | sort)
	printf '%s (%d sample%s)\n' "$rel" "${#FILES[@]}" "$([ "${#FILES[@]}" -eq 1 ] && echo "" || echo "s")"
	if [ "${#FILES[@]}" -eq 0 ]; then
		echo "  (no samples)"
		echo
		continue
	fi

	for file in "${FILES[@]}"; do
		index=$((index + 1))
		name="$(basename -- "$file")"
		detail="$TMP/$index.log"

		if grep -qE '^[[:space:]]*test([[:space:]]|$)' "$file"; then
			run_with_timeout "$BIN" test "$file" -diag short -color never >"$detail" 2>&1
		else
			run_with_timeout "$BIN" build "$file" -o "$TMP/test-build-$index" -diag short -color never >"$detail" 2>&1
		fi
		status=$?

		expect=success
		case "$name" in
		error_*) expect=error ;;
		esac

		result=fail
		if [ "$expect" = success ]; then
			if [ "$status" -eq 0 ]; then
				result=pass
			fi
		elif [ "$status" -eq 1 ] && grep -Eq 'error\[[A-Za-z0-9]+\]:' "$detail"; then
			result=pass
		fi

		if [ "$result" = pass ]; then
			printf '  [PASS] %s\n' "$name"
		else
			printf '  [FAIL] %s\n' "$name"
		fi
		printf '%s\t%s\t%s\t%s\t%s\t%s\n' \
			"$rel" "$name" "$expect" "$result" "$status" "$detail" >>"$RESULTS"
	done
	echo
done

echo "ocelib stdlib modules"
STDLIB=()
while IFS= read -r line; do
	STDLIB+=("$line")
done < <(find "$ROOT/ocelib" -type f -name 'mod.oc' | sort)
if [ "${#STDLIB[@]}" -eq 0 ]; then
	echo "  (no modules)"
	echo
else
	for file in "${STDLIB[@]}"; do
		index=$((index + 1))
		name="${file#"$ROOT"/}"
		detail="$TMP/stdlib-$index.log"

		run_with_timeout "$BIN" test "$file" -diag short -color never >"$detail" 2>&1
		status=$?

		result=fail
		if [ "$status" -eq 0 ]; then
			result=pass
		fi

		if [ "$result" = pass ]; then
			printf '  [PASS] %s\n' "$name"
		else
			printf '  [FAIL] %s\n' "$name"
		fi
		printf '%s\t%s\t%s\t%s\t%s\t%s\n' \
			"ocelib" "$name" "success" "$result" "$status" "$detail" >>"$RESULTS"
	done
	echo
fi

echo "========================= results ========================="
current=""
while IFS=$'\t' read -r rel name expect result status detail; do
	if [ "$rel" != "$current" ]; then
		[ -n "$current" ] && echo
		printf '%s\n' "$rel"
		current="$rel"
	fi

	if [ "$result" = pass ]; then
		if [ "$expect" = error ]; then
			printf '  PASS %s (expected error)\n' "$name"
		else
			printf '  PASS %s\n' "$name"
		fi
		continue
	fi

	if [ "$expect" = success ]; then
		printf '  FAIL %s (exit %s; expected successful compilation)\n' "$name" "$status"
	elif [ "$status" -eq 0 ]; then
		printf '  FAIL %s (expected a compile error, but it compiled)\n' "$name"
	else
		printf '  FAIL %s (exit %s; expected a compiler diagnostic)\n' "$name" "$status"
	fi

	if [ -s "$detail" ]; then
		sed -n '1,12p' "$detail" | sed 's/^/    /'
		lines="$(wc -l <"$detail")"
		if [ "$lines" -gt 12 ]; then
			printf '    ... (%d more lines)\n' "$((lines - 12))"
		fi
	fi
done <"$RESULTS"

echo
echo "========================= summary ========================="
awk -F '\t' '
{
    if (!($1 in seen)) {
        seen[$1] = 1
        order[++n] = $1
    }
    total[$1]++
    if ($4 == "pass") {
        passed[$1]++
    } else {
        failed[$1]++
    }
}
END {
    tp = 0
    tf = 0
    tt = 0
    for (i = 1; i <= n; i++) {
        b = order[i]
        printf "  %s: %d passed, %d failed, %d total\n", b, passed[b] + 0, failed[b] + 0, total[b]
        tp += passed[b]
        tf += failed[b]
        tt += total[b]
    }
    printf "  %s\n", "--------------------------------------------------------"
    printf "  total: %d passed, %d failed, %d total\n", tp, tf, tt
    exit (tf > 0)
}
' "$RESULTS"
result=$?

if [ "$result" -eq 0 ]; then
	echo "all sample tests passed"
else
	echo "some sample tests failed"
fi
exit "$result"
