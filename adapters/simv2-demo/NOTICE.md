# NOTICE — third-party / vendored code

本包由 rsiot-desktop（通用桌面基座）打包。基座自身与随包各产物的来源、许可见下。

## desktop-console-core (vendored)

`core/` is vendored from `simulator-v2/apps/desktop-console/core`. Upstream license:
`MIT OR Apache-2.0` (see `simulator-v2/Cargo.toml`). Local changes: crate renamed
`desktop-console-core` -> `rsiot-desktop-core`, CLI `consolectl` -> `rsiotctl`, plus generic
extensions (service catalog, profiles, external lifecycle hooks, declarative host config).
Original file headers are kept.

## desktop shell UI (adapted)

`shell/{index.html,app.js,app.css}` is adapted from
`simulator-v2/apps/desktop-console/src-tauri/dist` (same `MIT OR Apache-2.0` license):
single-window layout (top bar + iframe + services drawer), `web-entry` event-driven iframe
switching. The window/tray icon `shell/icon.ico` is taken from the same upstream project.

## executables in bin/ (built from upstream sources, unmodified)

- `rsiotctl.exe` / `webapp-host.exe` — rsiot-desktop（本基座）。
- `simulator.exe` — simulator-v2, built with `--no-default-features --features rest,lua,lua-io-serial`.
- `demo-host.exe` — simulator-v2（统一入口 + HMI 演示 API）。

## frontend dist (copied for the desktop host)

`web/hmi` is the build output of hmi-studio-v2 (commit recorded in `buildinfo.txt`),
served by `demo-host`. See the upstream repo for its license (hmi-studio-v2 embeds
hmi-core, LGPL-3.0-only).
