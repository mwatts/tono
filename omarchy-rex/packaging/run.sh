#!/usr/bin/env bash
# Open omarchy-rex on the Rex server already running for this user.
# REX_SERVER wins. Otherwise the socket is $XDG_RUNTIME_DIR/rex/server.sock.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
runtime=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
socket=${REX_SERVER:-unix://${runtime}/rex/server.sock}
exec "$here/cargo.sh" run --offline --bin omarchy-rex -- --server "$socket"
