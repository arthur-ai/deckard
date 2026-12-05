# M0 spike 3: bundled osquery

**Verdict:** bundling `osqueryi` and the ai-detection-spec runner works on Linux.

- Linux packages grow by about 20–23 MB compressed (about 87 MB installed); a macOS DMG by about 12 MB.
- A scan takes about 7 s and peaks at about 70 MiB.
- The output folder is exactly what the engine's `local` source reads.

Still open: macOS signing, notarization and privacy prompts (not testable here), and a legal review of osquery's statically linked libraries.

Environment: Arch Linux (Omarchy), x86_64, normal user, no sudo.

## Sizes

osquery 5.24.1 (released 2026-10-29), checked against the SHA-256 digests GitHub publishes for each asset (`download/SHA256SUMS`). `osqueryi` is the `osqueryd` binary run under another name: it switches to shell mode based on the name it's invoked as.

| Platform | As shipped | Stripped | zstd -19 | xz -9e | Notes |
|---|---|---|---|---|---|
| Linux x86_64 | 292.5 MB (tarball, debug info) | **86.5 MB** (the `.deb`'s binary) | 22.5 MB | 20.4 MB | Only glibc is linked dynamically (needs GLIBC_2.12 or newer); everything else is static |
| Linux aarch64 | 295.1 MB | **80.5 MB** | 20.8 MB | 17.4 MB | |
| macOS universal | **44.6 MB** (already stripped) | arm64 21.3 MB / x86_64 23.3 MB | 13.4 MB | 11.5 MB | Minimum macOS 11.0 (arm64) and 10.15 (x86_64) |
| Windows x86_64 | **27.5 MB** `osqueryi.exe` | | | | The `.msi` is 20.8 MB |
| Spec runner v0.19.0 | 1.1 MB | | | | |
| `scanner` binary | 0.77 MB | | | | |

The Linux binary is about twice the macOS one because it statically links aws-sdk-cpp, rocksdb, librpm, libdpkg, augeas and more. In return, one binary runs on any glibc distro.

## Scan measurements

The scanner ran from a staged package layout (`stage/bin/scanner` plus `stage/lib/deckard/{osquery,ai-detection-spec}`) and found its files relative to its own executable.

- **Three runs:** 7.2 s, 7.0 s and 6.7 s.
- **Peak memory:** 70–71 MiB for the processes it starts (getrusage `RUSAGE_CHILDREN`).
- **Rows:** 835 each time, with every branch reporting `ok`:
  `ok … rows=835 browser=ok containers=ok desktop-linux=ok filesystem-linux=ok jetbrains=ok native-messaging-linux=ok packages=ok packages-linux=ok ports=ok running=ok runtime-linux=ok systemd=ok vscode=ok`
- **Agents:** Claude Code, Claude in Chrome 1.0.110, Codex CLI, Grok Build, Hermes Agent, Pi.

| Runner mode | Time | Notes |
|---|---|---|
| base | 1.1 s | Every query runs as one statement, so one missing table empties the whole result. It produced only 1 status row. |
| **`--write F --status S`** | **6.1 s** | One process per branch, each with its own time limit and its own status row, plus the status line. Includes containers. |
| `--deep` | 2.8 s | Base mode plus a live container scan |
| `--names` / `--names --cache F` | 1.4 s / 0.55 s | Matches agents on the device using `signatures.sql` |

**Recommendation: use `--write` + `--status`.** It's the same call the collector's driver makes, and it's the only mode with per-branch status, which is what blind-spot reporting needs. `--names` is fine as a debugging readout, but M1 should match agents with the `classify` crate against the catalog, the way the engine does.

**Coverage as a normal user:** every branch reported `ok`. Docker was readable because this user is in the `docker` group. That equals what `scan-local.sh` covers today. It's less than the fleet collector, which runs as root and can read other users' private dotfolders; that only matters on shared machines.

## Mapping to the engine's `local` source

| File | Contents | Written by |
|---|---|---|
| `inventory.json` | JSON array of `{kind, id, ver, loc, extra, perms}` rows | The runner, unchanged |
| `machine.json` | `{device_id, hostname, platform, os_version}`. The device ID comes from `/etc/machine-id` or the macOS IOPlatformUUID, never the hostname, the same way `scan-local.sh` does it | `scanner` |
| `status.txt` | The runner's status line | The runner, unchanged |

**Checked against the engine:** the `arthurplatform/deckard:0.2.3` image (engine 2.1.1161, spec v0.19.0) was pointed at this folder with a `csv` destination.

- It logged `835 row(s)`, with `devices_read=1` and `devices_unreadable=0`.
- It wrote 6 agents (`<device-id>:claude-code`, `:claude-in-chrome`, `:codex-cli`, `:grok`, `:hermes`, `:pi`), the same set `--names` found.

So M1's `classify` crate can be tested against the engine directly: feed both the same folder and compare their events. No fake vendor server is needed.

## Problems the scanner guards against

1. **Silent fallback to a system osquery.** The runner's `osqueryi_path()` tries `$OSQI`, then `/usr/local/bin`, osquery's macOS install path, `/usr/bin` and `PATH`. `scanner` checks the bundled binary itself and fails as an install error instead.
2. **Naming.** The binary must be named `osqueryi`, because osquery picks its mode from the name it's run under.
3. **Timeouts.** The runner bounds only its container branch, and osquery has no per-query timeout. `scanner` runs the runner in its own process group and kills the whole group (SIGTERM, then SIGKILL). The test confirms no child or grandchild survives, and `--timeout 2` against the real runner left nothing behind.
4. **Keeping the last good scan.** Output goes to a staging folder and is renamed into place only after the runner exits 0 and both the inventory and the status line parse.
5. **Malformed output** is rejected with a reason.
6. **Housekeeping.**
   - `TMPDIR` points into the staging folder, so nothing is left in `/tmp`.
   - `--write` also prints the payload to stdout; `scanner` discards it.
   - The runner needs `/bin/bash`, and it supports macOS's bash 3.2.
   - `~/.osquery` was not touched.

`cargo test` passes 8 tests: status parsing, a missing binary, a failed run that keeps the last good scan, malformed output, and a timeout that kills every child process.

## Licensing

- **osquery's own license:** `Apache-2.0 OR GPL-2.0-only`. There's no NOTICE file. The spike ships `LICENSE` and `LICENSE-Apache-2.0` next to the binary.
- **Statically linked libraries (osquery 5.24.1, `libraries/cmake/source/`):** augeas, aws-sdk-cpp, boost, bzip2, dbus, ebpfpub, gflags, glog, krabsetw, libarchive, libaudit, libcap, libcryptsetup, libdevmapper, libdpkg, libgcrypt, libgpg-error, libiptables, libmagic, librdkafka, librpm, libudev, linenoise-ng, lz4, lzma, popt, rapidjson, rocksdb, sleuthkit, sqlite, thrift, util-linux, yaml-cpp, yara, zlib, zstd.
  - **Probably LGPL:** augeas, libgcrypt, libdevmapper and libaudit. The `.deb` ships augeas's LGPL-2.1 `COPYING`.
  - **Probably GPL-2.0:** libdpkg and iptables. If so, choosing Apache-2.0 may not cover the combined Linux binary.
  - These licenses haven't been confirmed one by one, and osquery ships no third-party notices file.
- **Needs legal review:** which notices to include, whether pointing to osquery's tagged source satisfies the source-offer obligations, and how the macOS and Windows builds differ. Most of the Linux-only libraries aren't in the macOS build.

## macOS checklist (untested)

What the files show:

- The binary is signed `Developer ID Application: OSQUERY A Series of LF Projects, LLC (3522FA9PXF)`.
- Its `embedded.provisionprofile` grants `endpoint-security.client` and `system-extension.install`.
- The bundle ID is `io.osquery.agent`.
- The darwin queries don't use the EndpointSecurity tables, so Deckard doesn't need that entitlement.

To check on a Mac:

1. **Placement:** put the binary at `Deckard.app/Contents/Helpers/osqueryi`, or nest `osquery.app` whole and point a symlink at it. Update `Bundle::locate` to match.
2. **Option A, keep osquery's signature:** nest `osquery.app` untouched. Does notarization accept code signed by another team? Do `spctl -a -vv` and `codesign --verify --deep --strict` pass?
3. **Option B, re-sign with our Developer ID:** hardened runtime, dropping the restricted ES entitlement. Does it launch, and does a full scan come back all `ok`?
4. **Hardened runtime exceptions:** none should be needed, since the binary is statically linked. Confirm.
5. **Privacy prompts:** run a scan from the signed app, launched from Finder, without Full Disk Access.
   - Do any prompts appear?
   - Compare its status line and row count with a run from Terminal that has Full Disk Access.
   - Paths to watch: `~/Library/Application Support/*/NativeMessagingHosts`, the `/Users/%/.%/` glob, `apps` and `plist` reads of running apps, and `launchd`.
   - Also check macOS 14+'s "data from other apps" prompt.
6. **Attribution:** which app does macOS charge the file reads to, Deckard.app, bash or osquery? That decides which app the user has to grant access to, if any.
7. **Shell and sandboxing:** confirm the runner works under `/bin/bash` 3.2 from inside the app. The app must not be sandboxed, because App Sandbox would break the scan.
8. **Gatekeeper:** confirm the quarantine flag on a downloaded DMG doesn't block the nested helper.
9. **Measure on a real Mac:** scan time, memory, and rows compared with `scan-local.sh`.

## Files

| Path | What it is |
|---|---|
| `fetch-osquery.sh` | Downloads the 5.24.1 `.deb`, verifies its pinned SHA-256, and installs the stripped binary and license files |
| `stage.sh` | Builds the scanner and lays out `stage/` like an installed Linux package |
| `bundle/ai-detection-spec/` | The spec runner, unmodified, checksums verified |
| `bundle/osquery/` | osquery's license files. The binary itself is gitignored. |
| `crates/scanner/` | `scanner [--out DIR] [--timeout SECS] [--resources DIR]` |
| `download/` | Gitignored release assets and `SHA256SUMS` |
