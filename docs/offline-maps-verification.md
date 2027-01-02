# Offline maps verification

The firmware prototype builds and draws local cycling maps, activates validated transfers without restarting, and reopens two installed regions without a phone. These results come from Linux host tests and native Slint rendering, not Energia hardware or physical-phone Bluetooth tests.

## Utrecht cartography pilot, 2027-01-01

The current centre package has 359 tiles across zooms 12–17, with a wider overview at 12–14. The largest decoded tile is 503,067 bytes. See the README for the offline rebuild and screenshot commands. The following measurements describe the earlier build archived under `maps/utrecht-osm/legacy`. They predate viewport labels and should not be used to estimate current performance.

## Packages reproduce from frozen input

Measured on 2026-12-31 in the Linux x86-64 development orb. The real data came from Geofabrik's Utrecht extract, replication timestamp 2026-12-30T21:21:26Z. The original PBF SHA-256 was `623763da80de4c1979e7d6622090c83b7c2f225caaca1b7ccb6ddbdecc30e8aa`.

| Package | Bounds [west, south, east, north] | Bytes | Tiles at zooms 14–16 |
| --- | --- | ---: | ---: |
| Utrecht centre | [5.105, 52.08, 5.145, 52.1] | 1,544,677 | 82 |
| Utrecht province test rectangle | [4.79, 51.95, 5.65, 52.3] | 196,428,659 | 21,937 |
| Synthetic Utrecht West | [5.105, 52.08, 5.125, 52.1] | 11,633 | 44 |
| Synthetic Utrecht East | [5.125, 52.08, 5.145, 52.1] | 12,629 | 51 |

Package SHA-256 values:

- Centre: `0a5bde042868cef31541b07482944c484c412b7350876d39d29293fae2d2490f`
- Province: `8a352d68f5e9e3456948cb30229b774d597d4bb0500dd925a599fc5d71266f6c`
- West: `eda69d9e68a9e36d038b164a2733d472b9a3cef29b9f033db46838a24cf09f86`
- East: `fc06be6e525dfe3d65d6cde0ec219a02565832ee3c36b5fb581d9c0adf511524`

The centre package and its filtered corresponding source PBF are checked in under `maps/utrecht-osm`. Converting that PBF directly to XML and running the README rebuild command produced an exact byte match. The fixture test independently regenerates both synthetic packages and checks catalog sizes and hashes. All packages passed the receiver's full package/tile validation.

The province build completed in 3 min 21.99 s with peak RSS 4,081,052 KiB, including osmium extraction subprocesses. It used the same builder with `--region-id nl-utrecht-province --name 'Utrecht province' --version 2026-12-31 --bounds 4.79,51.95,5.65,52.3`. The 196 MB output and corresponding 34 MB filtered source are development outputs, not checked-in or hosted releases. This rectangle includes the province pilot area; it does not clip to an administrative boundary. Generation runs outside the device and phone.

## Transfer failures preserve installed maps

`cargo test --locked` passed 13 tests. The receiver tests exercise the public control/data/status interface with MTU-23-sized frames. They cover unauthorized access, peer/package binding, duplicate offsets, incomplete commit, restart/resume, two installations, paginated installed status, checksum failure, malformed compressed content, manifest identity mismatch, cancellation, incomplete-control disconnect, and real low-space filesystem rejection. The renderer test activates packages at a stationary fix, crosses the region boundary, drops application state, then renders both regions again from persistent storage without Bluetooth. Existing PNG ride/zoom and greeting tests still pass.

Connect separately ran its actual downloader/transfer implementation against the firmware `map-receiver` process, using the exact shared fixtures and final receiver source. Its final run passed eight tests, including:

- A lost acknowledgment at byte 3,072, receiver process restart and resume at exactly byte 3,072.
- Wrong device identity rejection before staging, unauthorized access rejection and wrong-peer `busy` rejection.
- Both byte-identical maps installed, already-installed retry, corrupt replacement rejected, and maps preserved after cancellation/restart.
- A dedicated 512 KiB tmpfs reporting `no_space` while preserving an installed West map and creating no staged transfer.
- HTTPS interrupted download/Range resume, offline cache, ignored Range response, corruption rejection, stalled-network pause, saved-device filtering and device-bound queued resume.

That combined run used the Connect checkout's command:

```sh
MOVENDO_RECEIVER=/absolute/path/to/firmware/target/debug/map-receiver \
MOVENDO_LOW_SPACE_ROOT=/absolute/path/to/dedicated-low-space-tmpfs \
cargo test --locked --features simulation --manifest-path movendo-connect/Cargo.toml -- --include-ignored --nocapture
```

The host transport injects authorization for tests. It does not test the radio, ATT stack, controller or OS pairing. The real BlueZ server requests secure authenticated encrypted characteristics and checks both paired state and a durable local confirmation record. A public greeting alone never grants map access. Slint keyboard tests and a native real-pointer preview exercised confirm/reject callbacks; the preview's fixed pairing-code property deliberately keeps its modal visible, so its recording does not demonstrate pairing completion or dismissal.

## Province redraws stay bounded on this host

Release `map-benchmark` runs 100 full uncached viewport decodes/rasterizations at zoom 15. The OS filesystem cache remains warm. It excludes GUI composition, Bluetooth, physical SD latency and device power use. `/usr/bin/time -v` measures the benchmark process separately from the GUI.

| Province viewport | Coordinates [latitude, longitude] | Median | p95 | Peak RSS | Retained RGBA images |
| --- | --- | ---: | ---: | ---: | ---: |
| Dense Utrecht | [52.09, 5.12] | 54.16 ms | 74.79 ms | 10,456 KiB | 1,572,864 bytes (6 tiles) |
| Rural area | [52.05, 5.35] | 26.31 ms | 34.78 ms | 10,396 KiB | 1,572,864 bytes (6 tiles) |

The viewport cache permits at most nine RGBA tiles, 2,359,296 bytes. Package indexes, Slint, decompressed geometry and other allocations are additional memory. Full province validation took 5.67 s with peak RSS 9,904 KiB in the standalone receiver verifier. Validation is synchronous, so physical-device latency still needs measurement.

```sh
cargo build --release --bins
/usr/bin/time -v target/release/map-receiver --verify PACKAGE.mvmap
/usr/bin/time -v target/release/map-benchmark SD_DIRECTORY 52.09 5.12 15
/usr/bin/time -v target/release/map-benchmark SD_DIRECTORY 52.05 5.35 15
```

Native Slint captures were inspected for the real centre map, original PNG demo, pairing modal, and synthetic west/boundary/east views. The latter show route continuity and numbered junctions without missing-coverage warnings. `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`, and `slint-viewer --check .` passed.

The vector renderer applies Movendo's supplied day palette to land, water and greenspace, with white outlines around cycling and unpaved lines for contrast. The benchmark above includes those outlines. Native screenshot checks found exact palette matches in 59,479 land pixels, 1,999 water pixels and 2,300 greenspace pixels.

The supplied navy navigation SVG is byte-identical to the provided asset. Its heading correction is applied within the loaded SVG because Slint 1.19's software renderer ignores item-rotation transforms. The ride test checks rendered arrow directions at all four cardinal headings; native GPS-driven captures additionally cover 45°. All six native Utrecht/demo captures at zooms 14–16 have identical 180-pixel navy arrow masks, with no zoom-level badge; scale, attribution, controls and zoom state are preserved.

Native Utrecht and PNG demo views were checked at zooms 14, 15 and 16 after removing the entire zoom badge. At zoom 15, before/after pixel comparisons differ only within the former badge bounds in both maps. The small Utrecht-centre package lacks visible tiles `14/8424/5406` and `14/8425/5406` at the test fix, so its zoom-14 view retains the partial-coverage warning. The same viewport has complete tile coverage at zooms 15 and 16; this UI change does not alter map coverage or zoom behavior.

The original renderer had no place-name layers, so the supplied DM Sans place-label settings introduced no new layers or fonts. No Mapbox runtime dependency is used.

## Hardware and hosting remain release gates

There was no Bluetooth adapter in the orb. Physical Android/iPhone numeric comparison, reject/cancel/timeout, bonded reconnect, Secure Connections enforcement, ATT long reads, negotiated MTU, throughput, radio interruptions, SD power-loss durability, MCU memory and display latency remain unverified. Standard OS pairing is used; no custom cryptography is introduced.

Do not choose a province-wide Bluetooth download on these timings alone. The package is 196.43 MB and the protocol uses durable response writes; measure real throughput and battery cost before choosing production region sizes. Production HTTPS hosting, bandwidth and refresh policy are not configured. The builder includes OSM attribution, ODbL notices and corresponding downloadable source databases; publish those sources with distributed packages.

This remains a desktop standard-library/BlueZ implementation. It does not supply MCU Bluetooth or SD drivers, route calculation, cycling access-rule interpretation, multipolygon holes or a complete cartographic basemap. The synthetic fixture is not navigable road data.

## Discovery, distribution and camera verification

The protected inventory extension is covered by the terminal-page, authorization error and expiry checks in `src/bluetooth.rs`. Connect simulation covers a sparse GPX crossing, adjacent and overlapping bounds, a simulated missing tile, older inventory formats, stale location and a catalogue rollback. Contact with a production endpoint is unnecessary.

The static origin was built locally with Python 3, osmium-tool 1.18 and the pinned filtered PBF. Two independent builds reproduced the pilot's 7,024,218 bytes and SHA-256 `dc30534dbdb2f55459984d3cda3af718cfd49219162bd9ac2689fac68c1ee793`. Receiver validation ran before activation. The catalogue snapshot is `651fab1da4fbb92a97b76d34a2ba8652d8404477cf2c6125b8aa3464217a8b91`. The Connect loopback TLS test fetched the staged catalogue and verified the package. Synthetic release tests exercise re-publication, rollback, a corrupt database and an unexpected source hash.

For interoperation, run the following in the sibling Connect checkout after building map-receiver. Use a disposable filesystem reporting less than 1 MiB free for the low-storage test. In Cloud the host had no such mount, so a process-local statvfs shim reported 512 KiB only under the test directory. This exercises the receiver's reserve check without testing physical exhaustion.

```sh
MOVENDO_RECEIVER="$PWD/../firmware/target/debug/map-receiver" \
MOVENDO_LOW_SPACE_ROOT=/path/to/small-volume \
MOVENDO_UTRECHT_DIR="$PWD/../firmware/maps/utrecht-osm" \
MOVENDO_TEST_ORIGIN=/tmp/movendo-origin \
cargo test --locked --features simulation -- --include-ignored --test-threads=1
```

The Utrecht render test exports heading.rgb, fast.rgb and turn.rgb in addition to the six default frames. Tests check tile boundaries across bearings, heading wrap, stationary motion, loss of GPS, speed and turn hysteresis, manual zoom and opaque rotated coverage. On the Linux software renderer the six reference frames matched outside the system-font compass, scale and attribution areas. DM Sans map names and the base cartography stayed unchanged. Desktop rendering times include debug CPU rasterization and are unsuitable for sizing the device. Measure frame times, memory, SD access and battery life with the target panel and actual ride data.
