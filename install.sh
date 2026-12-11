#!/bin/sh
# Install rmonitor (`rmonitor`, `rmon` and `rmoni`) from source with Cargo.
#
#   curl -fsSL https://raw.githubusercontent.com/0TKA3/rmonitor/master/install.sh | sh
#
# Environment overrides:
#   RMONITOR_REPO  git URL to install from (default: the GitHub repository)
#   RMONITOR_REF   branch, tag or commit to install (default: the default branch)
#   RMONITOR_ROOT  Cargo install root; binaries go to "$RMONITOR_ROOT/bin"
#                  (default: $CARGO_HOME, or ~/.cargo)
set -eu

REPO="${RMONITOR_REPO:-https://github.com/0TKA3/rmonitor}"
REF="${RMONITOR_REF:-}"
ROOT="${RMONITOR_ROOT:-${CARGO_HOME:-$HOME/.cargo}}"

say() {
    printf '==> %s\n' "$1"
}

die() {
    printf 'error: %s\n' "$1" >&2
    exit 1
}

command -v curl >/dev/null 2>&1 || die "curl is required"

if ! command -v cargo >/dev/null 2>&1; then
    say "Rust toolchain not found, installing it with rustup"
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    # shellcheck source=/dev/null
    . "${CARGO_HOME:-$HOME/.cargo}/env"
fi

say "Building rmonitor from $REPO${REF:+ ($REF)}"
if [ -n "$REF" ]; then
    cargo install --locked --git "$REPO" --rev "$REF" --root "$ROOT"
else
    cargo install --locked --git "$REPO" --root "$ROOT"
fi

BIN="$ROOT/bin"
say "Installed to $BIN: rmonitor, rmon, rmoni"
"$BIN/rmonitor" --version

case ":$PATH:" in
    *":$BIN:"*) ;;
    *) say "Add $BIN to your PATH, e.g.: export PATH=\"$BIN:\$PATH\"" ;;
esac
