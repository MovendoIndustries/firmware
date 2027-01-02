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
- Optional window data: `...1c06`, authenticated encrypted writes without response.
- Pairing: `...1c07`, public write with response.
- Finish: `...1c08`, authenticated encrypted Secure Connections read and write with response.

For new pairings, after the greeting, Connect writes the single byte `01` to pairing. Energia displays `MOVENDO:1:` followed by 32 uppercase hexadecimal characters encoding a random UUID v4 in network byte order. The challenge is private to the display, bound to one requesting Bluetooth address and valid for 60 seconds. A new request from that peer replaces the code. A single byte `00` cancels it. Disconnect and expiry also clear it.

Use the **16 raw UUID bytes** as the HMAC-SHA256 key. Each proof is the first 16 bytes of HMAC over the indicated lowercase ASCII label without a terminator. Connect writes the `scan` proof to pairing. This authorizes one BlueZ confirmation for that peer on the serving adapter for another 60 seconds. Connect reads finish to trigger OS bonding if necessary and checks the `device` proof. It then writes the `finish` proof to finish. Only a matching finish on a paired secure link consumes the challenge and persists authorization. Never log the payload. The greeting, public proof and OS bond alone grant no map access.

Connect reads protected status before saving the device. Saved peers skip the QR exchange. Every map operation still requires the BlueZ paired state, authenticated Secure Connections and the durable peer record. The scan replaces manual number comparison. This application exchange is not Bluetooth controller OOB pairing and does not provide independent protection against an active relay. Verify controller capabilities and pairing behavior on hardware before deployment. A persistent `device_id` UUID in status identifies the receiver across sessions; Connect must bind unfinished transfers to it and its OS peer identifier.

## Framing and status

Use negotiated ATT MTU, or 23 when unknown. Every characteristic write uses ATT offset zero. Fragment a compact UTF-8 JSON control command into chunks of at most min(MTU−3, 512) bytes, followed by one LF byte (LF may share the final chunk). Only one command may be in flight. The receiver buffers ≤4096 bytes per peer; a disconnect discards incomplete commands. JSON strings cannot contain literal LF. Use writes with response for all control and ordinary data frames. Read status after each complete command. Status is one compact JSON document, at most 512 bytes, read with the OS's normal long-read support. For ordinary data, read status after each frame unless the successful begin status includes `data_ack: true`. With that capability the receiver acknowledges a data write only after accepting and syncing the frame. It returns an ATT error for rejected frames and retains the application error in status. Connect checks status every eight frames and after the final frame, verifying the device, transfer and exact offset before commit. Stop on any write error or lost response and resume via a new begin. Transport-level security or malformed framing can return ATT errors.

### Optional windowed data

Use this mode only when the protected window characteristic supports writes without response and the successful begin status includes both `data_ack: true` and an integer `window` of at least two. Start at min(window, 16) and send up to min(window, 64) ordinary offset-prefixed frames on `...1c06` in order, respecting local Bluetooth backpressure. Only the following status read acknowledges the window, including a short final window. The receiver buffers at most 64 contiguous frames (32,512 package bytes) in RAM, appends the accepted prefix and calls sync_data once before returning the cumulative offset. Disconnect or restart may discard an unacknowledged suffix. The first rejection survives through the checkpoint. A clean checkpoint under 900 ms grows the sender window by eight. Over 1,400 ms reduces it by one quarter.

Validate the device, transfer identity and cumulative durable offset. If the offset is within the window but short of its end, and the error is absent or `offset`, seek to that durable offset and halve the window. After three gaps, at a window of two, or on an older receiver advertising at most 16 frames, switch to `...1c04` for the rest of the transfer. Abort on any other error, identity mismatch, offset outside the window or lost status response. Resume via a new begin. Never commit before confirming the full size.

### Preferred local Wi-Fi data

A receiver with an automatically detected private Wi-Fi address or an explicit LAN address offers `wifi: true` in a successful begin status. Connect prefers this transport on each installation and uses Bluetooth directly when the flag is absent. Linux firmware defaults to TCP port 47281. The paired phone sends `{"op":"wifi","ticket":"<random UUID v4>"}` over protected BLE. The owner of the current staged package receives an `endpoint` with `address` (IPv4:port) and `sha256` (hex fingerprint of the ephemeral DER certificate) in place of transfer metadata. Never log the ticket. One socket is accepted within ten seconds.

TCP begins with the public DER certificate prefixed by a big-endian u16 length. Connect checks the BLE-provided digest and uses that certificate as its sole trust anchor for TLS 1.3, verifying the IP address. Only inside TLS does it send the 16 raw ticket bytes. Each subsequent big-endian u32 length covers the four-byte little-endian absolute offset and 1–65,536 bytes of payload. A zero length ends the stream. The receiver replies with the next durable offset as a big-endian u32 after each synced block. BLE disconnect or a new control command by the owner revokes the ticket. No LAN command can activate or cancel a package.

Connect reissues begin over BLE after success or failure to confirm the same transfer identity and resume from the durable offset. It completes any remaining bytes over BLE and uses the ordinary BLE commit and inventory checks.

### Commands

- `{"op":"status"}`: transfer/free-space overview.
- `{"op":"list","index":0}`: at most one installed map in `installed`; use successive indexes until `installed:null`. Does not alter transfers.
- `{"op":"begin","region_id":"nl-utrecht-west","version":"2026-12-31","size":1234,"sha256":"..."}`: reserve/stage a package, or resume the exact same identity with durable offset. Another package/peer gets `busy`; cancel the old transfer first. Checks real free SD bytes plus safety reserve. Existing maps remain active.
- Data: little-endian u32 absolute offset followed by 1..min(MTU−7, 508) package bytes. Exact next offset only. A duplicate/out-of-order chunk returns `offset`; reread status and resume at its offset. Acknowledged offsets survive process restart. Reconnect with `begin` of the exact identity to resume.
- `{"op":"commit"}`: require offset==size; verify full SHA-256, parse and validate all tiles, require manifest region/version to match begin, atomically activate the installed package. Activation does not require restart.
- `{"op":"cancel"}`: remove only the current peer's staged transfer. Installed maps remain intact.

Status fields: `schema:1`, `device_id`, `free_bytes`, `state` (`idle`, `receiving`, `installed`, `error`), `offset`, `error` (null or code), and optionally `transfer` (`region_id`, `version`, `size`, `sha256`) or `installed` (`region_id`, `version`, `size`, `sha256`, or null). `status`/`list` clear a previous command error but never erase transfer state. Active transfer state and offset are durable; error state need not survive restart. `installed` means commit succeeded; inspect installed entries to establish what remains on the device.

Error codes: `unauthorized`, `invalid_command`, `invalid_package`, `checksum`, `no_space`, `busy`, `offset`, `incomplete`, `io`. Errors preserve working installed maps; checksum/invalid-package errors preserve staged bytes until cancel. `io` may leave an offset uncertain: reconnect and begin again before sending more bytes. Pairing failures are OS/ATT errors. A physical disconnect does not cancel a transfer. v1 allows one staged transfer on the device; multiple selected regions transfer sequentially.

## Distribution

The builder accepts OSM XML or Geofabrik `.osm.pbf` (via osmium-tool), clips a selected bounding box, emits indexed compressed tiles and the catalog, and records source provenance. Include © OpenStreetMap contributors, https://www.openstreetmap.org/copyright, and ODbL-1.0 with every distribution. Provide the corresponding derived database/source extract alongside hosted packages under ODbL. The small checked-in fixture is synthetic Utrecht-coordinate test data and is explicitly labelled; it is not a navigable OSM map.

### Wi-Fi-only diagnostics

A receiver started with `MOVENDO_WIFI_ONLY=1` advertises `wifi_only: true` in a successful begin status instead of Bluetooth data capabilities. It rejects both ordinary and windowed Bluetooth map frames with `wifi_only`. A missing `wifi` flag while strict means the network path is unavailable. Listener creation failure returns `wifi_listener`. The client also supports a compile-time strict override. If either side requires Wi-Fi, fail on an unavailable endpoint, connection or TLS failure, or an incomplete post-upload checkpoint. Keep the staging journal for a new begin. Neither side logs the ticket. The optional `MOVENDO_WIFI_PORT` overrides the listener port.
