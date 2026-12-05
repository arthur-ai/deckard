#!/usr/bin/env bash
# Drive the spike on a live Hyprland (Wayland) session and record what happens.
#
#   scripts/live-check.sh [binary]      (default: target/release/deckard-gpui-spike)
#
# Real input only where this machine allows it: the keyboard through wtype (Wayland has no
# tool here that clicks), the tray through the same D-Bus calls a tray host makes, the window
# close through the compositor. Prints one line per step; screenshots go to screenshots/.
# Leaves nothing running.
set -uo pipefail
cd "$(dirname "$0")/.."

bin="${1:-target/release/deckard-gpui-spike}"
out=screenshots
log="$(mktemp)"; notes="$(mktemp)"
export HYPRLAND_INSTANCE_SIGNATURE="${HYPRLAND_INSTANCE_SIGNATURE:-$(ls "/run/user/$(id -u)/hypr/" | head -1)}"
mkdir -p "$out"

say() { printf '%-34s %s\n' "$1" "${2:-}"; }
window() { # "x,y wxh" of the spike's window, or nothing
  hyprctl clients -j | python3 -c '
import sys, json
for c in json.load(sys.stdin):
    if c["class"] == "deckard-gpui-spike":
        x, y = c["at"]; w, h = c["size"]; print("%d,%d %dx%d" % (x, y, w, h))'
}
wait_window() { for _ in $(seq 50); do [ -n "$(window)" ] && return 0; sleep 0.1; done; return 1; }
# Close only the spike's own window, by address. This Hyprland takes Lua dispatchers.
close_window() {
  local a; a=$(hyprctl clients -j | python3 -c '
import sys, json
print(next((c["address"] for c in json.load(sys.stdin) if c["class"] == "deckard-gpui-spike"), ""))')
  [ -n "$a" ] && hyprctl dispatch "hl.dsp.window.close({window = \"address:$a\"})" > /dev/null
}
wait_no_window() { for _ in $(seq 50); do [ -z "$(window)" ] && return 0; sleep 0.1; done; return 1; }
rss() { awk '/VmRSS/{printf "%.0f MB", $2/1024}' "/proc/$pid/status"; }
svc() { busctl --user list | awk -v p="$pid" '$1 ~ "StatusNotifierItem-"p"-" {print $1}'; }
menu() { busctl --user -- call "$(svc)" /MenuBar com.canonical.dbusmenu Event isvu "$1" clicked s "" 0; }

# Every Notify call on the session bus, to see the OS notification arrive.
dbus-monitor --session "interface='org.freedesktop.Notifications',member='Notify'" > "$notes" 2>/dev/null &
mon=$!
trap 'kill $mon 2>/dev/null; [ -n "${pid:-}" ] && kill "$pid" 2>/dev/null; rm -f "$log" "$notes"' EXIT

start=$(date +%s%N)
DECKARD_SPIKE_TAB=sources "$bin" > "$log" 2>&1 &
pid=$!
wait_window && say "window up" "$(( ($(date +%s%N) - start) / 1000000 )) ms after exec"
sleep 2
say "rss, window open, idle" "$(rss)"
[ -n "$(svc)" ] && say "tray registered" "$(svc)"

# Keyboard into the focused name field: type, Enter submits, the region rule fails.
wtype "aws-prod"; wtype -k Return; sleep 0.5
grim -g "$(window)" "$out/02-form-validation.png" && say "form screenshot" "$out/02-form-validation.png"

# Tray: Scan now. 3 agents arrive after 1.5 s, with an in-app toast and an OS notification.
menu 2; sleep 2.2
grim -g "$(window)" "$out/03-after-scan.png" && say "scan screenshot" "$out/03-after-scan.png"
grep -q "Deckard spike: 3 new agents" "$notes" && say "OS notification" "Notify call seen on the bus" \
  || say "OS notification" "NOT seen"

# Close the window: the process and the tray stay.
close_window
wait_no_window && say "window closed" "process alive: $(kill -0 "$pid" 2>/dev/null && echo yes || echo no)"
sleep 3
say "rss, window closed, idle" "$(rss)"

# Background scan with no window: the notification still goes out.
before=$(grep -c "3 new agents" "$notes")
menu 2; sleep 2.2
after=$(grep -c "3 new agents" "$notes")
[ "$after" -gt "$before" ] && say "notify with no window" "yes" || say "notify with no window" "NO"

# Second instance: hands off and exits; the first reopens its window.
t=$(date +%s%N)
"$bin" >> "$log" 2>&1; rc=$?
wait_window && say "second instance" "exit $rc, window back in $(( ($(date +%s%N) - t) / 1000000 )) ms"
say "instances running" "$(pgrep -xc deckard-gpui-sp)"

# Window open again: a second instance only focuses it.
"$bin" >> "$log" 2>&1
say "focus while open" "$(grep -c 'activated existing window' "$log") activation(s) logged"

# Close, then the tray's Open.
close_window; wait_no_window
menu 1; wait_window && say "tray Open" "window back"
grim -g "$(window)" "$out/04-reopened.png"

# Tray Quit.
menu 4
for _ in $(seq 50); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
kill -0 "$pid" 2>/dev/null && say "tray Quit" "STILL RUNNING" || { say "tray Quit" "exited"; pid=; }
[ -e "${XDG_RUNTIME_DIR:-/tmp}/deckard-gpui-spike.sock" ] && say "socket" "left behind" || say "socket" "removed"

echo; echo "app log:"; sed 's/^/  /' "$log"
