#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"

cd "$root"
cargo build --manifest-path "$root/Cargo.toml"
"$root/target/debug/ocelot" build "$here/src/main.oc" -o "$here/ocelot2"

echo "built $here/ocelot2"
echo "the runtime is found beside the repository; override with OCELOT_RUNTIME."
