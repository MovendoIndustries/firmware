# Movendo maps • Cloud handover

## Starting point

Use the saved Codex Cloud environment named `website`. It mounts three separate Git repositories. The work spans two of them.

- **firmware** — start from `origin/feature/utrecht-map-cartography` (based on `a3cf508`). Check for `src/labels.rs` and [the six reference renders](utrecht-zooms.png). The environment may initially check out main.
- **movendo-connect** — branch from current main. The verified baseline was `7a8a734` (Connect 0.1.7). Look for `src/controller.rs`, `src/maps.rs`, `src/map_wifi.rs` and `src/maps_tests.rs`. Local development used a checkout called movendo-connect-feature. In Cloud use the mounted movendo-connect repository.
- **website** — no website edits are needed for the planned static package pipeline.

Read each repository's AGENTS.md and README before editing. Check Git status and preserve existing changes. Work on feature branches and keep commits separate by repository and phase. Record the branch names and commit IDs at the end. Avoid production deployment, paid resources, publishing rider data, or changing DNS without explicit approval.

## Completed phases 1 and 2

The user approved the Utrecht map design. Keep the offline vector renderer, existing PNG demo, fixed-size navy rider arrow, scale, north indicator, OSM attribution and cycling colours. The Hammerhead reference informed road hierarchy and label layout only. Preserve these choices:

- Land `#FFEBD7`, water `#93BBF3`, greenspace `#93F3EF`. White roads with subtle outlines. Red cycleways and green signed routes.
- Zoom 16 by default, nearest available level otherwise. The real pilot spans 12–17. At 14 the renderer hides residential, living and pedestrian streets. Restore them at 15. Detailed paths and direction arrows appear at 16–17.
- DM Sans Regular at 13 px for street names, Liberation Sans for places. Viewport labels follow streets, use halos and avoid collisions. Label count varies with available space.
- Compare at latitude 52.09, longitude 5.12, heading 90°. The native Slint display is 320 × 480. See [default view](utrecht.png) and the [README](../README.md) for reproduction. Existing tests passed locally on Linux (21 tests). Hardware performance remains unverified.

The generator in `tools/build_maps.py` consumes OSM XML or Geofabrik extracts. The bundled filtered Utrecht PBF and 359-tile package are in `maps/utrecht-osm`. Install only the current package, keeping the legacy copy separate. The overview extends beyond the catalogue's detailed bounds. Synthetic east/west fixtures in `maps/utrecht-test` exercise transfers and region boundaries. Preserve their exact bytes using the legacy builder mode.

Read [the shared v1 contract](offline-maps-v1.md) before changing any messages. Keep existing clients and packages working. Connect downloads and verifies packages. Energia stores them locally. Paired Bluetooth handles control and activation, with Wi-Fi preferred for payload and Bluetooth fallback/resume. Map rendering must keep working without the phone or internet.

## Phase 3 • Map discovery in Connect

1. Add location-based recommendations to Maps. Ask for foreground location only when needed. Match locally against downloadable catalogue entries using west, south, east, north order. Prioritise containing regions, then nearby regions by distance to their bounds. Exclude folders, deduplicate results and distinguish installed, update available and missing. Preserve browsing and manual selection on denial, stale fixes or no coverage.
2. Recommend missing regions along planned GPX routes. Inspect existing route support first. Check segments crossing a region even when neither endpoint lies inside. Avoid claiming full coverage from a bounding box alone. Keep coordinates and routes local.
3. Surface recent missing coverage on reconnect. Check existing status capabilities. If a protocol extension is needed, document it in both repositories and test compatibility with older peers. Minimise stored location information and restrict it to the paired user. Keep downloads user-controlled.
4. Test adjacent and overlapping bounds, edge cases, sparse GPX tracks, permission denial, installed versions and offline behaviour. Provide simulated inputs for Cloud testing.

## Phase 4 • Package distribution and updates

Build a repeatable, configurable pipeline for scheduled and manual generation from regional extracts. Start with Utrecht. Validate every package with map-receiver, verify sizes and hashes, preserve attribution and distribute the corresponding ODbL database. Use immutable versioned artifacts, upload the catalogue last and retain a rollback path. Avoid bulk downloading public OSM tiles. Respect the v1 size limits. Profile larger builds before widening coverage.

Use static HTTPS hosting with a configurable destination. Connect already supports the compile-time MOVENDO_MAP_CATALOG setting. Keep manual URL entry available for development. Add refresh, version comparison and user-confirmed updates. Test interrupted downloads, corrupt files, low storage, retry and rollback. Demonstrate publication using a local staging directory or test server. Document credentials and hosting decisions still required for production. No provider, production URL or refresh interval has been selected.

## Phase 5 • Dynamic riding in firmware

Implement selectable north-up and heading-up, optional look-ahead positioning, speed-based auto zoom with hysteresis and manual override, intersection zoom and contextual labels near upcoming turns. Preserve the current default view when dynamic modes are off. Keep labels upright, controls fixed and the rider visible. Test heading wrap, stationary or missing fixes, GPS jitter, tile boundaries and rotated viewport coverage.

Start with `src/navigation.rs`, `src/main.rs`, `src/maps.rs`, `src/labels.rs` and `ui/app-window.slint`. The current mock fix provides latitude, longitude and heading. Preserve that input format. The software renderer previously ignored Slint rotation transforms. Verify actual pixels. There is no full routing engine. Support supplied route or manoeuvre data with deterministic fixtures and graceful fallback when absent. Clearly distinguish simulated navigation from live integration.

## Verification and delivery

- Run locked Rust tests in each changed repository and the cross-repository receiver tests documented in [verification notes](offline-maps-verification.md). Use one build job on memory-constrained hosts. Check formatting and inspect Slint renders. Follow project instructions for screenshots.
- Reproduce the Utrecht views with `MOVENDO_VECTOR_PREVIEW=/tmp cargo test --locked -j1 --bin movendo-firmware utrecht_zoom_levels`. Convert raw frames as documented in the README. Compare all six levels and show new riding modes. Exercise both colour and label preservation.
- Use desktop simulation for unavailable hardware. Report physical Bluetooth, Wi-Fi, GPS, Android/iOS permissions, device memory and battery checks separately. Record any missing credentials or platform SDKs and continue independent work.
- Deliver a phase-by-phase summary, test results, screenshots, setup instructions and outstanding production decisions. Keep changes reviewable and do not merge to main automatically.
