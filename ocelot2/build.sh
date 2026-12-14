#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"

cargo build --manifest-path "$root/Cargo.toml"
cd "$here"
"$root/target/debug/ocelot" build src/main.oc -o "$here/ocelot2"

echo "built $here/ocelot2"
echo "the C runtime is embedded in the binary."
