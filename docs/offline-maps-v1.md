# Offline maps v1

This contract is shared with Movendo Connect. All integers are non-negative, all hashes are lowercase SHA-256 hex, and byte offsets count the exact downloaded package bytes. The existing service and `MOVENDO/1` greeting remain unchanged; a greeting never authorizes map access.

## Catalog and package

The UTF-8 JSON catalog has `schema: 1`, `attribution: "© OpenStreetMap contributors"`, `license: "ODbL-1.0"`, `source_url`, and `regions`. Each region has `id`, `name`, `parent_id` (null at the root), `bounds` ([west,south,east,north]), and `package` (null for folders). A package has `version` (opaque string), `size` (bytes), `sha256`, and `url` (relative to the catalog or absolute HTTPS). Optional `database_url` points to the corresponding ODbL source/derived extract; do not transfer it to Energia. The hierarchy is Europe → Netherlands → Utrecht → selectable regions. Clients must resolve URLs against the catalog, require HTTPS outside explicit local tests, and verify size and hash before sending.

A `.mvmap` is: 8 bytes ASCII `MVMAP001`, a little-endian u32 manifest length, that many UTF-8 JSON manifest bytes, then concatenated zlib-compressed tile blobs. The manifest has `schema: 1`, `region_id`, `version`, `bounds`, `attribution`, `license`, `source_url`, and `tiles`. Each tile index entry has `z`, `x`, `y`, `offset` (relative to the start of the blob section), `length` (compressed bytes), `raw_length`, and `sha256` (compressed blob). A decompressed tile is JSON `{ "features": [...] }`; features have `kind` (`road`, `cycleway`, `route`, `water`, `waterline`, `park`, `unpaved`, `repair`, `junction`), `points` (tile-local pixel coordinate pairs), and optional `label`. Water/park features are polygons; waterline and roads are polylines; repair/junction features are points. Coordinates may extend outside 0..256 for clipping. Packages include empty tiles inside coverage. v1 limits: manifest ≤4 MiB, ≤100,000 tiles, compressed tile ≤256 KiB, decompressed tile ≤1 MiB, package ≤512 MiB, zoom 0..22. Region IDs and versions use only ASCII letters, digits, hyphens, underscores and dots (1..80 characters; neither `.` nor `..`).

## Bluetooth security

Service: `84a4c380-0a88-47ad-85a5-da02ce0b1c01`.

- Greeting: `...1c02`, existing unpaired write-with-response of ASCII `MOVENDO/1`.
- Control: `...1c03`, authenticated encrypted write-with-response only.
- Data: `...1c04`, authenticated encrypted write-with-response only.
- Status: `...1c05`, authenticated encrypted read (supports ATT long reads).

Use standard OS LE Secure Connections/numeric comparison. Energia shows the six-digit number and requires local confirmation; the phone confirms the same number. Reject/cancel/timeout does not grant access. The server additionally checks BlueZ's paired-device state and its durable local-confirmation record on every map operation. A pairing created by another system agent has no access: remove it in OS Bluetooth settings and pair again through Energia. The record alone grants no access without a paired, authenticated secure link. There is no custom encryption and no writable application pairing token. An adapter without authenticated pairing must fail closed for maps. Production must verify controller Secure Connections support; the desktop prototype alone cannot attest link security. A persistent `device_id` UUID in status identifies the receiver across sessions; Connect must bind unfinished transfers to it and its OS peer identifier.

## Framing and status

Use negotiated ATT MTU, or 23 when unknown. Every characteristic write uses ATT offset zero. Fragment a compact UTF-8 JSON control command into chunks of at most MTU−3 bytes, followed by one LF byte (LF may share the final chunk). Only one command may be in flight. The receiver buffers ≤4096 bytes per peer; a disconnect discards incomplete commands. JSON strings cannot contain literal LF. Send commands and data sequentially with response, then read status. Do not use write-without-response. Status is one compact JSON document, at most 512 bytes, read with the OS's normal long-read support. Poll after commands/chunks, not notifications. Transport-level security or malformed framing can return ATT errors.

Commands:

- `{"op":"status"}`: transfer/free-space overview.
- `{"op":"list","index":0}`: at most one installed map in `installed`; use successive indexes until `installed:null`. Does not alter transfers.
- `{"op":"begin","region_id":"nl-utrecht-west","version":"2026-12-31","size":1234,"sha256":"..."}`: reserve/stage a package, or resume the exact same identity with durable offset. Another package/peer gets `busy`; cancel the old transfer first. Checks real free SD bytes plus safety reserve. Existing maps remain active.
- Data: little-endian u32 absolute offset followed by 1..MTU−7 package bytes. Exact next offset only. A duplicate/out-of-order chunk returns `offset`; reread status and resume at its offset. Acknowledged offsets survive process restart. Reconnect with `begin` of the exact identity to resume.
- `{"op":"commit"}`: require offset==size; verify full SHA-256, parse and validate all tiles, require manifest region/version to match begin, atomically activate the installed package. Activation does not require restart.
- `{"op":"cancel"}`: remove only the current peer's staged transfer. Installed maps remain intact.

Status fields: `schema:1`, `device_id`, `free_bytes`, `state` (`idle`, `receiving`, `installed`, `error`), `offset`, `error` (null or code), and optionally `transfer` (`region_id`, `version`, `size`, `sha256`) or `installed` (`region_id`, `version`, `size`, `sha256`, or null). `status`/`list` clear a previous command error but never erase transfer state. Active transfer state and offset are durable; error state need not survive restart. `installed` means commit succeeded; inspect installed entries to establish what remains on the device.

Error codes: `unauthorized`, `invalid_command`, `invalid_package`, `checksum`, `no_space`, `busy`, `offset`, `incomplete`, `io`. Errors preserve working installed maps; checksum/invalid-package errors preserve staged bytes until cancel. `io` may leave an offset uncertain: reconnect and begin again before sending more bytes. Pairing failures are OS/ATT errors. A physical disconnect does not cancel a transfer. v1 allows one staged transfer on the device; multiple selected regions transfer sequentially.

## Distribution

The builder accepts OSM XML or Geofabrik `.osm.pbf` (via osmium-tool), clips a selected bounding box, emits indexed compressed tiles and the catalog, and records source provenance. Include © OpenStreetMap contributors, https://www.openstreetmap.org/copyright, and ODbL-1.0 with every distribution. Provide the corresponding derived database/source extract alongside hosted packages under ODbL. The small checked-in fixture is synthetic Utrecht-coordinate test data and is explicitly labelled; it is not a navigable OSM map.
