# NOTICE — third-party / vendored code

## desktop-console-core (vendored)

`core/` is vendored from `simulator-v2/apps/desktop-console/core`
(commit referenced in that repo; decisions D120/D121/D126, 2026-12).
Upstream license: `MIT OR Apache-2.0` (see `simulator-v2/Cargo.toml`).

Local changes: crate renamed `desktop-console-core` -> `rsiot-desktop-core`,
CLI `consolectl` -> `rsiotctl`, config env `DESKTOP_CONSOLE_CONFIG` kept as the
primary name (legacy `RSIOT_DESKTOP_CONFIG` accepted during the compatibility
cycle), plus generic extensions (service catalog, profiles, external lifecycle
hooks, declarative host config). rs-iot specific first-run/seed logic lives in
`adapters/rsiot/rsiot-init` instead of this core. Original file headers are kept.

## desktop shell UI (adapted)

`webapp-host/assets/shell/{index.html,app.js,app.css}` is adapted from
`simulator-v2/apps/desktop-console/src-tauri/dist` (same `MIT OR Apache-2.0`
license): single-window layout (top bar + iframe + services drawer), first-run
credentials modal, `web-entry` event-driven iframe switching.

## frontend dist (copied for desktop customization)

`web/admin` (frontend-v2), `web/hmi` (hmi-studio-v2), `web/sim` (simulator-v2
console) are copies of the respective repositories' build output, customized
for the desktop single-origin host (prefix rebase). Refresh them with
`packaging/sync-web.sh` (snapshot 2026-12-29: rs-iot `55eecd2`,
hmi-studio-v2 `30091c6`, simulator-v2 `b22a830`). See each upstream repo for
its license (rs-iot / frontend-v2: MIT; hmi-studio-v2 embeds hmi-core,
LGPL-3.0-only; simulator-v2: MIT OR Apache-2.0).
