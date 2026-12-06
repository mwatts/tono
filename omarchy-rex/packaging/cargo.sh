#!/usr/bin/env bash
# Run cargo for omarchy-rex. Prefer the rustup cargo over a mise shim that calls itself.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
if [[ -n "${CARGO:-}" ]]; then
  cargo=$CARGO
elif [[ -x "${HOME:-}/.cargo/bin/cargo" ]]; then
  cargo="${HOME}/.cargo/bin/cargo"
else
  cargo=cargo
fi
command=$1
shift
before=()
while [[ $# -gt 0 && $1 != "--" ]]; do
  before+=("$1")
  shift
done
exec "$cargo" "$command" "${before[@]}" --manifest-path "$root/omarchy-rex/Cargo.toml" "$@"
