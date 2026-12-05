#!/usr/bin/env bash
#
# Screenshot the app in a given state, for design iteration — without touching your
# desktop. The app runs inside a private, invisible KWin session (`kwin_wayland
# --virtual`) with its own D-Bus, so the capture can only ever contain the app and it
# never takes focus. Linux with KDE Plasma (kwin_wayland + spectacle) only.
#
# Usage: examples/snapshot.sh <repo> <out.png> ["<CONCEDE_SNAPSHOT tokens>"] [WxH]
#   examples/snapshot.sh scratch/eshop /tmp/arch.png "select=Web" 1100x720
# CONCEDE_SNAPSHOT_WAIT (seconds, default 3) waits for the background map read.
# CONCEDE_SNAPSHOT_LOG=<file> keeps the app's stderr (the key log and "state" lines).

set -euo pipefail

repo="$(realpath "$1")"
out="$(realpath -m "$2")"
tokens="${3:-}"
window="${4:-1100x720}"
log="$(realpath -m "${CONCEDE_SNAPSHOT_LOG:-/dev/null}")"
w="${window%x*}"
h="${window#*x}"

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cargo build -p concede-app --quiet --manifest-path "$repo_root/Cargo.toml"
app="$repo_root/target/debug/concede-app"

socket="concede-snap-$$"
inner="$(mktemp)"
trap 'rm -f "$inner"' EXIT
cat >"$inner" <<INNER
#!/usr/bin/env bash
export WAYLAND_DISPLAY=$socket
CONCEDE_SNAPSHOT="$tokens" CONCEDE_WINDOW="$window" "$app" "$repo" >/dev/null 2>"${log}" &
sleep ${CONCEDE_SNAPSHOT_WAIT:-3}
spectacle -f -b -n -o "$out" >/dev/null 2>&1
kill %1
INNER
chmod +x "$inner"

# The output is a bit larger than the window, for the title bar and shadow.
timeout 60 dbus-run-session -- kwin_wayland --virtual --no-lockscreen \
  --width "$((w + 40))" --height "$((h + 60))" --socket "$socket" \
  --exit-with-session "$inner" >/dev/null 2>&1
echo "$out"
