#!/usr/bin/env bash
# check-identity.sh <official|dev> <file>...
# Fails unless every binary carries that identity's mark and not the other one's (envkit-core
# identity.rs, written into the daemon's first log line and the window's trace). An official build
# that came out as EnvKit Dev would strand every installed EnvKit (another data folder, app id and
# login item); an unofficial one that came out as EnvKit would take over an installed EnvKit.
set -euo pipefail
want="${1:-}"
case "$want" in
  official) other=dev ;;
  dev) other=official ;;
  *) echo "usage: check-identity.sh official|dev <file>..." >&2; exit 2 ;;
esac
shift
[ $# -gt 0 ] || { echo "check-identity: no file to check" >&2; exit 2; }
bad=0
for f in "$@"; do
  if [ ! -f "$f" ]; then
    echo "IDENTITY CHECK FAILED: $f does not exist" >&2; bad=1
  elif grep -aqF "envkit-identity:$other" "$f"; then
    echo "IDENTITY CHECK FAILED: $f was built with the $other identity, not $want" >&2; bad=1
  elif ! grep -aqF "envkit-identity:$want" "$f"; then
    echo "IDENTITY CHECK FAILED: $f carries no $want identity mark" >&2; bad=1
  else
    echo "$(basename "$f"): $want identity"
  fi
done
exit "$bad"
