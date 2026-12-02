#!/bin/sh
# Run onedrive-explorer under the macOS sandbox profile:
#   - no file writes except the app-data dir
#   - no outbound network
# Usage: scripts/run-sandboxed.sh <scan|serve|stats> [args...]
# Env:   OE_ROOT      (default ~/Library/CloudStorage/OneDrive-Personal)
#        OE_DATA_DIR  (default ~/Library/Application Support/onedrive-explorer)
#        OE_BIN       (run this binary as is; default: target/release/onedrive-explorer,
#                     rebuilt first so it always matches the source)
set -eu

here=$(cd "$(dirname "$0")/.." && pwd -P)
root=${OE_ROOT:-"$HOME/Library/CloudStorage/OneDrive-Personal"}
data=${OE_DATA_DIR:-"$HOME/Library/Application Support/onedrive-explorer"}
bin=${OE_BIN:-"$here/target/release/onedrive-explorer"}

if [ -z "${OE_BIN:-}" ]; then
  (cd "$here" && cargo build --release -p onedrive-explorer)
fi

# Create the data dir (outside the sandbox) and resolve real paths: the sandbox matches
# resolved paths (e.g. /var -> /private/var).
mkdir -p "$data/tmp"
root_real=$(cd "$root" && pwd -P)
data_real=$(cd "$data" && pwd -P)

case "$data_real/" in
  "$root_real"/*) echo "refusing: data dir is inside the indexed root" >&2; exit 2 ;;
esac

# SQLite and anything else using TMPDIR must stay inside the data dir.
export TMPDIR="$data_real/tmp"
export SQLITE_TMPDIR="$data_real/tmp"

exec sandbox-exec \
  -D ROOT="$root_real" \
  -D DATA_DIR="$data_real" \
  -f "$here/sandbox/onedrive-explorer.sb" \
  "$bin" --root "$root_real" --data-dir "$data_real" "$@"
