#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(dirname -- "$SCRIPT_DIR")"

if [ ! -d "$ROOT/samples" ]; then
	echo "error: samples directory not found: $ROOT/samples" >&2
	exit 2
fi

removed=0
while IFS= read -r -d '' source; do
	dir="$(dirname -- "$source")"
	stem="$(basename -- "$source" .oc)"
	for candidate in "$dir/$stem" "$dir/$stem.exe"; do
		if [ -f "$candidate" ] && [ -x "$candidate" ]; then
			rm -f -- "$candidate"
			echo "removed ${candidate#"$ROOT"/}"
			removed=$((removed + 1))
		fi
	done
done < <(find "$ROOT/samples" -type f -name '*.oc' -print0)

if [ "$removed" -eq 0 ]; then
	echo "no sample binaries found"
else
	echo "removed $removed sample binary file(s)"
fi
