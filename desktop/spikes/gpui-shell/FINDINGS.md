# M0 spike 1: GPUI shell

**Recommendation:** go with GPUI through gpui-kit, on four conditions:

1. Pin exact versions, and budget an upgrade day for every bump.
2. Test on a VM or a machine with no GPU early in M1.
3. Switch to headless mode on Linux while the window is closed.
4. Run a Mac pass covering the tray, notifications and the minimum OS version.

Nothing on macOS was tested.

## What was built

`src/main.rs` is about 750 lines. There is also `scripts/live-check.sh` and 4 screenshots in `screenshots/`.

- A window marked "GPUI SPIKE · fake data", holding:
  - a sortable, virtualized 200-row agents table (`DataTable` plus `perform_sort`);
  - an Add source form (`Input`, `Select`, `Button`) with validation, submitted with Enter.
- A tray icon (`ksni` 0.3.8, a D-Bus StatusNotifierItem on its own thread) with Open, Scan now and Quit.
- OS notifications through GPUI's own `cx.show_system_notification`. GPUI already uses `notify-rust` internally, so the spike doesn't add it.
- Close to tray, using `QuitMode::Explicit`. App state lives in a `Global`.
- Single instance, through a Unix socket in `$XDG_RUNTIME_DIR`.
- The tray, socket and notification threads send commands down one `smol` channel to a GPUI foreground task.

## Pinned versions

- `gpui-kit =0.12.0` from crates.io (longbridge/gpui-kit @ `7fa360ad951364126c9d76b4842e2765b054c19f`). It pins `gpui-pre =0.3.15`, a snapshot of zed@a36d485.
- `ksni =0.3.8`.
- Rust 1.100.1, set in `rust-toolchain.toml`, because `gpui-pre-macros` needs `str::trim_prefix`.

Zed's own `gpui` crate on crates.io has stayed at 0.2.2 since October 2025. `gpui-pre`, `gpui-component` and `gpui-kit` are all published by one maintainer (huacnlee, Longbridge), not by Zed.

## Measurements

| | Value |
|---|---|
| Clean debug build | 76 s (522 crates) |
| Clean release build (thin LTO) | 137 s |
| Incremental build, one-file change | debug 3 s, release 43 s |
| `target/` after debug, release and test builds | 11 GB |
| Stripped release binary | 42.6 MB (10.7 MB with `xz -9`) |
| Launch to first window | 200–260 ms |
| Reopen from tray, or second launch | 31–140 ms |
| RSS / PSS, window open | 177 MB / 104 MB |
| RSS / PSS, window closed | Unchanged: closing the window frees nothing |
| RSS / PSS, window closed, headless (`DECKARD_SPIKE_HEADLESS_IDLE=1`) | 134 MB / 77 MB; switching back takes under 1 ms |

Memory was measured on NVIDIA, whose driver libraries account for much of it. Expect different numbers on Mesa or Intel.

## What worked

**`cargo test`: 2 of 2 pass.** Both use GPUI's headless test windows, with hit-tested clicks and typing:
- Clicking the sort icon sorts all 200 rows.
- Switching tabs, clicking Save, typing into both fields and pressing Enter runs every validation step, and the form clears after a save.

**Live Hyprland run (`scripts/live-check.sh`):**
- Typing into the real window with `wtype` shows the validation error.
- The tray's Open, Scan now and Quit all work. They were triggered through the same D-Bus calls a tray host makes.
- Scan now updates the table (200 to 203 rows), shows an in-app toast, and sends an OS notification. The `Notify` call showed up on the bus, and the popup is in a screenshot.
- Closing the window really removes it in GPUI, and the process stays up.
- Notifications still go out with no window open.
- A second launch exits 0 and reopens or focuses the window, leaving one process.
- Quit exits and removes the socket.

## Blockers and risks

1. **No GPU means no window.** With the Vulkan driver hidden, GPUI reports "No GPU adapter found that can configure the display surface". A software Vulkan driver (lavapipe) isn't installed here, so that fallback is untested. VMs need checking in M1.
2. **Memory in the background is about 177 MB RSS.** On Linux, switching to headless mode when the window closes brings it down to 134 MB. Adopt that.
3. **API drift.** gpui-kit's own docs were already wrong about `Notification::new`. Pin exact versions.

## Not tested

- Clicking a real notification. Nothing in this setup can click one.
- Whether Wayland actually raises the window on a second launch. The socket handoff doesn't pass `XDG_ACTIVATION_TOKEN` yet.
- GNOME, which shows no tray icon without an extension.
- Two first launches at the same moment, which can race. Production needs a lock file.
- A screen reader. AccessKit's Linux backend is compiled in, but the app joins the accessibility bus only while a screen reader is running, and none was. Test with Orca.

## Linux packaging requirements

- **Linked:** libxcb, libxkbcommon and libxkbcommon-x11, libXau, libXdmcp, libxcb-xkb.
- **Loaded at runtime:** libvulkan plus a driver, libwayland-client, libEGL, libdbus.
- **Provided by the desktop:** a notification daemon, and a StatusNotifierItem host for the tray.

## macOS (all untested)

- **Minimum macOS version:** gpui-kit's install guide lists macOS 15+ for the build machine, but its own packaging example sets `LSMinimumSystemVersion` 11.0. Measure the real minimum on an older Mac.
- **Tray:** `ksni` is Linux-only. macOS needs an `NSStatusItem` created on the main thread, for example with `tray-icon`, draining its events into the same channel. `set_activation_policy(Accessory)` would hide the Dock icon.
- **Notifications:** posts are dropped unless the app runs as a bundled `.app`, so `cargo run` can't test them.
- **Closing:** GPUI's macOS default already keeps the app alive after its last window closes.
- **Memory:** the headless trick is Linux-only.
