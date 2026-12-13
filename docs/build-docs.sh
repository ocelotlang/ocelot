#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(dirname -- "$SCRIPT_DIR")"
SRC="${1:-$SCRIPT_DIR/guide.md}"
OUT="${2:-$SCRIPT_DIR/site}"

if ! command -v pandoc >/dev/null 2>&1; then
    echo "error: pandoc is required to build the documentation" >&2
    exit 2
fi

if [ ! -f "$SRC" ]; then
    echo "error: documentation source not found: $SRC" >&2
    exit 2
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/ocelot-docs.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

mkdir -p "$OUT"
rm -f "$OUT"/*.html "$OUT/style.css"

awk -v dir="$TMP" '
BEGIN { n = 0; fence = 0 }
/^[[:space:]]*```/ {
    fence = !fence
    if (n > 0) print >> file
    next
}
!fence && /^# / {
    n++
    file = sprintf("%s/%03d.md", dir, n)
    title = substr($0, 3)
    print title > (dir "/titles.txt")
    print $0 > file
    next
}
n > 0 { print >> file }
' "$SRC"

if [ ! -s "$TMP/titles.txt" ]; then
    echo "error: no top-level headings found in $SRC" >&2
    exit 2
fi

mapfile -t TITLES <"$TMP/titles.txt"

html_escape() {
    local text="$1"
    text="${text//&/&amp;}"
    text="${text//</&lt;}"
    text="${text//>/&gt;}"
    text="${text//\"/&quot;}"
    printf '%s' "$text"
}

slugify() {
    printf '%s' "$1" \
        | tr '[:upper:]' '[:lower:]' \
        | sed -E 's/[^a-z0-9]+/-/g; s/^-+//; s/-+$//'
}

PAGES=()
SLUGS=()
for i in "${!TITLES[@]}"; do
    slug="$(slugify "${TITLES[$i]}")"
    if [ -z "$slug" ]; then
        slug="section-$((i + 1))"
    fi
    SLUGS+=("$slug")
    PAGES+=("$(printf '%02d-%s.html' "$((i + 1))" "$slug")")
done

nav_for() {
    local current="$1"
    local i
    for i in "${!TITLES[@]}"; do
        if [ "$i" -eq "$current" ]; then
            printf '<a class="active" href="%s">%s</a>\n' \
                "${PAGES[$i]}" "$(html_escape "${TITLES[$i]}")"
        else
            printf '<a href="%s">%s</a>\n' \
                "${PAGES[$i]}" "$(html_escape "${TITLES[$i]}")"
        fi
    done
}

write_head() {
    local title="$1"
    cat <<EOF
<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>$(html_escape "$title") — Ocelot</title>
<link rel="stylesheet" href="style.css">
</head>
<body>
<div class="layout">
<aside class="sidebar">
<a class="brand" href="index.html">Ocelot</a>
<nav>
$(nav_for "$2")
</nav>
</aside>
<main>
EOF
}

write_tail() {
    cat <<EOF
</main>
</div>
</body>
</html>
EOF
}

for i in "${!TITLES[@]}"; do
    section="$TMP/$(printf '%03d.md' "$((i + 1))")"
    page="$OUT/${PAGES[$i]}"
    write_head "${TITLES[$i]}" "$i" >"$page"
    pandoc "$section" \
        --from=gfm \
        --to=html5 \
        --no-highlight \
        --wrap=none \
        >>"$page"
    write_tail >>"$page"
done

{
    write_head "Documentation" -1
    cat <<EOF
<h1>Ocelot documentation</h1>
<p>A practical guide to the language, its module system, and the first standard library.</p>
<ul class="toc">
EOF
    for i in "${!TITLES[@]}"; do
        printf '<li><a href="%s">%s</a></li>\n' \
            "${PAGES[$i]}" "$(html_escape "${TITLES[$i]}")"
    done
    cat <<EOF
</ul>
<p class="source-note">Source: <code>docs/guide.md</code>. Generated with <code>docs/build-docs.sh</code>.</p>
EOF
    write_tail
} >"$OUT/index.html"

cat >"$OUT/style.css" <<'EOF'
:root {
    color-scheme: light;
    --bg: #f7f6f2;
    --panel: #efeee8;
    --text: #1f2320;
    --muted: #62675f;
    --line: #d8d7cf;
    --accent: #245b48;
    --accent-soft: #dce8e1;
    --code-bg: #202522;
    --code-text: #e8eee9;
}

* {
    box-sizing: border-box;
}

html {
    background: var(--bg);
}

body {
    margin: 0;
    color: var(--text);
    background: var(--bg);
    font-family: ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
    font-size: 16px;
    line-height: 1.65;
    text-rendering: optimizeLegibility;
}

a {
    color: var(--accent);
    text-decoration-thickness: 1px;
    text-underline-offset: 2px;
}

a:hover {
    color: #14382b;
}

.layout {
    display: grid;
    grid-template-columns: 14rem minmax(0, 48rem);
    gap: 3.5rem;
    max-width: 70rem;
    margin: 0 auto;
    padding: 2.5rem 1.5rem 5rem;
}

.sidebar {
    position: sticky;
    top: 2.5rem;
    align-self: start;
}

.brand {
    display: inline-block;
    margin-bottom: 1.35rem;
    color: var(--text);
    font-size: 1.15rem;
    font-weight: 700;
    letter-spacing: -0.02em;
    text-decoration: none;
}

nav {
    display: flex;
    flex-direction: column;
    gap: 0.15rem;
    padding-left: 0.8rem;
    border-left: 1px solid var(--line);
}

nav a {
    padding: 0.22rem 0;
    color: var(--muted);
    font-size: 0.91rem;
    text-decoration: none;
}

nav a:hover {
    color: var(--text);
}

nav a.active {
    color: var(--accent);
    font-weight: 650;
}

main {
    min-width: 0;
}

main h1 {
    margin: 0 0 1.5rem;
    font-size: clamp(2.1rem, 5vw, 2.8rem);
    line-height: 1.08;
    letter-spacing: -0.035em;
}

main h2 {
    margin: 2.4rem 0 0.7rem;
    padding-bottom: 0.3rem;
    border-bottom: 1px solid var(--line);
    font-size: 1.35rem;
    line-height: 1.25;
    letter-spacing: -0.015em;
}

main h3 {
    margin: 1.8rem 0 0.5rem;
    font-size: 1.08rem;
}

p,
ul,
ol {
    margin: 0.8rem 0;
}

li {
    margin: 0.25rem 0;
}

blockquote {
    margin: 1.2rem 0;
    padding: 0.2rem 1rem;
    border-left: 3px solid var(--accent);
    color: var(--muted);
}

code {
    padding: 0.1em 0.28em;
    border-radius: 3px;
    background: var(--accent-soft);
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace;
    font-size: 0.9em;
}

pre {
    margin: 1.15rem 0;
    padding: 1rem 1.15rem;
    overflow-x: auto;
    border-radius: 6px;
    background: var(--code-bg);
    color: var(--code-text);
    line-height: 1.48;
}

pre code {
    padding: 0;
    border-radius: 0;
    background: transparent;
    color: inherit;
    font-size: 0.87rem;
}

table {
    width: 100%;
    margin: 1.3rem 0;
    border-collapse: collapse;
    font-size: 0.94rem;
}

th,
td {
    padding: 0.45rem 0.6rem;
    border-bottom: 1px solid var(--line);
    text-align: left;
    vertical-align: top;
}

th {
    font-weight: 650;
}

hr {
    margin: 2rem 0;
    border: 0;
    border-top: 1px solid var(--line);
}

.toc {
    padding-left: 1.2rem;
}

.source-note {
    margin-top: 2.5rem;
    color: var(--muted);
    font-size: 0.9rem;
}

@media (max-width: 760px) {
    .layout {
        display: block;
        padding: 1.4rem 1.1rem 3rem;
    }

    .sidebar {
        position: static;
        margin-bottom: 2rem;
    }

    nav {
        flex-direction: row;
        flex-wrap: wrap;
        gap: 0.2rem 1rem;
        padding-left: 0;
        border-left: 0;
    }
}
EOF

echo "wrote ${#TITLES[@]} sections to $OUT"
