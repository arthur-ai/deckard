# M0 spikes

Three independent spikes for the desktop app. See `../../../deckard-desktop-app-scope.md` (workspace root) for the plan.

| Spike | Question |
|---|---|
| `gpui-shell/` | Does GPUI hold up for Deckard's screens, tray and notifications, and what does it cost to package? |
| `differential/` | Can CI prove a Rust connector emits what the engine emits, against one fake vendor server? |
| `osquery/` | What does bundling osqueryi and the ai-detection-spec runner cost, and does it work from the app? |

Each is its own Cargo workspace for now, with its findings in `FINDINGS.md`. M1 folds what survives into the real workspace.
