#!/usr/bin/env bash
# Render the Ocelot specification (or a generated reference) to a static HTML
# page with a sidebar table of contents and the subdued Ocelot theme.
#
#   ./build-spec.sh                       # docs/OCELOT_SPECIFICATION.adoc
#   ./build-spec.sh path/to/file.adoc     # an explicit source
#   ./build-spec.sh ref                   # run `ocelot ref`, then render it
#   ./build-spec.sh source.adoc out-dir   # explicit source and output
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(dirname -- "$SCRIPT_DIR")"

if ! command -v asciidoctor >/dev/null 2>&1; then
	echo "error: asciidoctor is required to build the specification" >&2
	exit 2
fi

if [ "${1:-}" = "ref" ]; then
	shift
	OCE=""
	for candidate in "$ROOT/target/debug/ocelot" "$ROOT/target/release/ocelot" "$(command -v ocelot || true)"; do
		if [ -n "$candidate" ] && [ -x "$candidate" ]; then
			OCE="$candidate"
			break
		fi
	done
	if [ -z "$OCE" ]; then
		echo "error: no ocelot binary found; build one with \`cargo build\`" >&2
		exit 2
	fi
	(cd "$PWD" && "$OCE" ref)
	SRC="$PWD/OCELOT_LANGUAGE_REFERENCE.adoc"
	OUT="${1:-$PWD/spec-site}"
else
	SRC="${1:-$SCRIPT_DIR/OCELOT_SPECIFICATION.adoc}"
	OUT="${2:-$SCRIPT_DIR/spec-site}"
fi

if [ ! -f "$SRC" ]; then
	echo "error: specification source not found: $SRC" >&2
	exit 2
fi

mkdir -p "$OUT"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/ocelot-spec.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

cp "$SRC" "$TMP/spec.adoc"
if [ -f "$SCRIPT_DIR/docinfo-footer.html" ]; then
	cp "$SCRIPT_DIR/docinfo-footer.html" "$TMP/docinfo-footer.html"
fi

asciidoctor \
	--backend=html5 \
	--attribute=linkcss \
	--attribute=stylesheet=ocelot.css \
	--attribute=toc=left \
	--attribute=toc-title=Ocelot \
	--attribute=sectanchors \
	--attribute=sectlinks \
	--attribute=idprefix= \
	--attribute=idseparator=- \
	--attribute=docinfo=shared \
	--attribute=reproducible \
	--out-file="$TMP/spec.html" \
	"$TMP/spec.adoc"

cp "$TMP/spec.html" "$OUT/index.html"
cp "$SCRIPT_DIR/ocelot-theme.css" "$OUT/ocelot.css"

echo "wrote $OUT/index.html"
