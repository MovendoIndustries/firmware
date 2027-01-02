# Movendo Energia 1

A 320 × 480 desktop prototype of the cycling computer's north-up map. The navy Movendo NavArrow tracks the simulated rider. Its size stays constant while the map zooms. The map has no zoom-level badge; the metric scale remains visible.

The interface uses [DM Serif Display](assets/DMSerifDisplay-OFL.txt) for headings and [DM Sans](assets/DMSans-OFL.txt) for body text and controls. The four static DM Sans weights (400, 600, 700 and 800) come from `assets/DMSans.ttf` at optical size 14.

![Demo map with north indicator, centered navy NavArrow and metric scale](docs/map.png)

It also draws offline cycling vectors built from OpenStreetMap. The real Utrecht-centre pilot is separate from the fictional PNG demo and the small synthetic transfer fixtures. The vector map uses warm land `#FFEBD7`, water `#93BBF3` and greenspace `#93F3EF`. Light outlines keep cycling routes and unpaved markings readable. The PNG demo retains its original map colors.

The supplied arrow SVG is used unchanged, with its existing heading correction and fixed 48 × 46.5 display size. The viewport lays out street names across tile boundaries using [DM Sans](assets/DMSans-OFL.txt) for streets and [Liberation Sans](assets/Liberation-LICENSE.txt) for places. Names follow straight sections of the street and yield to the rider, other labels and map controls. One-way arrows use mapped bicycle overrides where available. They are display hints, not routing advice.

![Utrecht at zooms 12 through 17, at the same GPS fix](docs/utrecht-zooms.png)

Zooms 12–13 show regional roads, places and signed bicycle routes. Zoom 14 adds neighbourhoods, cycleways and connecting roads. Zoom 15 introduces residential streets, pedestrian streets, more street names, repair points, numbered junctions and surface markings. Zooms 16–17 show finer paths, service roads and direction arrows. The catalogue bounds cover the detailed centre. Zooms 12–14 extend farther out to fill the display.

## Run

Use a current stable Rust toolchain on Linux. From the repository root, run `cargo run`. The first build needs access to crates.io. The map uses only local files.

| Action | Desktop input | Slint callback |
| --- | --- | --- |
| Zoom in | +, = or ↑ | `zoom-in` |
| Zoom out | − (minus key) or ↓ | `zoom-out` |

The included **fictional** map is for testing only. It spans zoom levels 14–16 around 0° N, 0° E. The map starts at the available level closest to 16. Zoom buttons skip unavailable levels and stop at either end.

## Connect a phone

On Linux install BlueZ, pkg-config and the libdbus development headers. Power on a Bluetooth adapter that supports LE peripheral mode before launching the firmware. Look for `Movendo Energia 1 advertising` in the terminal. If registration fails, the map remains usable. Check the adapter and restart the firmware.

Open Movendo Connect on a separate phone. A blue Bluetooth icon appears beside the compass once a companion has sent a valid greeting. It clears when the last connected companion disconnects. The icon acknowledges only the greeting.

The advertised GATT service is `84a4c380-0a88-47ad-85a5-da02ce0b1c01`. Its write characteristic `84a4c380-0a88-47ad-85a5-da02ce0b1c02` still accepts ASCII `MOVENDO/1` at offset zero without pairing. The successful write response acknowledges only the greeting.

Map control, data and status use separate characteristics ending in `1c03`, `1c04` and `1c05`. The optional `1c06` characteristic accepts up to 64 data frames per cumulative status check and syncs the batch before reporting the durable offset. Older Connect versions continue using `1c04`. BlueZ requires authenticated encryption and Secure Connections. Compare the six-digit code with the phone and choose **Confirm** on Energia (Y on the desktop), or **Reject** (N/Escape). The prompt times out after 60 seconds. Only a locally confirmed, paired peer can access maps; a system pairing created outside Energia must be removed and paired again. If pairing-agent registration or SD storage fails, the public greeting and offline map remain available while map writes stay disabled.

![Local numeric pairing confirmation](docs/pairing.png)

The [shared v1 contract](docs/offline-maps-v1.md) defines catalog fields, MTU-safe framing, status, errors and resume. `MOVENDO_STORAGE_DIR` selects the persistent SD directory (default `maps/device`, ignored by Git). Keep the device identity, confirmation records, staged bytes and installed packages together. Do not copy that directory between physical devices. BlueZ keeps bond keys in its own system store.

## Simulate a ride

The default fix is 0° N, 0° E with a northward heading. For live changes, point the mock provider at a text file containing latitude, longitude and clockwise heading in degrees.

```sh
printf '0 0 90\n' > /tmp/energia-gps
MOVENDO_GPS_FILE=/tmp/energia-gps cargo run
```

In another terminal, run `printf '0.0002 0.0003 180\n' > /tmp/energia-gps`. Within a second the arrow should point south and the map should move underneath it. A missing or invalid fix hides the marker until a valid fix arrives.

### Optional ride camera

Modes start off and last for this session. Use the lowercase keys in the map window. Buttons on future hardware can invoke the same camera callback.

| Key | Effect |
| --- | --- |
| h | Toggle heading-up. The fixed north indicator points towards north. |
| l | Toggle look-ahead. The rider moves opposite the direction of travel, up to 88 pixels vertically or 64 horizontally. |
| a | Toggle speed zoom. Move from 16 to 15 at 30 km/h and return below 25 km/h. |
| i | Toggle intersection zoom and street priority. Enter zoom 17 within 80 m, leave beyond 110 m or when the turn clears. |
| + or − | Override automatic zoom. Press r to resume, or toggle a zoom mode. |

The closest available zoom is used. Below 3 km/h the camera centres and holds direction, filtering GPS drift under five metres. Heading changes under three degrees are suppressed. Loss of GPS clears the marker and map. The original three-number GPS input still works. For simulated speed and upcoming manoeuvres, use the Utrecht setup below with this extra environment variable:

```sh
export MOVENDO_MOTION_FILE="$PWD/maps/utrecht-osm/approach.json"
```

This optional JSON file is polled alongside GPS. Test with `{"speed_kmh":35}` for open-road riding, or `{"speed_kmh":21,"turn_m":55,"street":"Oudegracht"}` for the supplied turn. Clear the turn after passing it. Missing data disables turn guidance and speed zoom falls back to 16. The values come from the simulator. No route calculation, automatic intersection detection, live GPS or speed sensor integration is implied.

Heading-up reprojects the raster and lays out DM Sans street names and upright place labels on the transformed geometry. The next street gets first choice of space. The rotated footprint can span up to four tile columns and rows, plus a 320 × 480 RGBA output buffer and temporary image conversions. Profile memory and frame times on hardware before enabling these modes by default.

![Utrecht heading-up at 16, fast at 15 and approaching Oudegracht at 17](docs/riding.png)

## Load maps from an SD card

Copy a trusted Web Mercator XYZ tile directory to the card. Use 256 × 256 PNGs at `<root>/<zoom>/<x>/<y>.png`, with zoom levels 0–22 and Y increasing southward. For example, copy the contents of `maps/demo` (including `DEMO.txt` to retain the DEMO label) to `/media/sd/energia` and run

```sh
MOVENDO_MAP_DIR=/media/sd/energia cargo run
```

With a real map, set `MOVENDO_GPS_FILE` to a fix inside its coverage too. PNG directory changes require restarting. Missing coverage leaves the uncovered area gray and displays a warning.

Vector transfers stage on the same SD filesystem, sync acknowledged bytes, verify the complete package and all compressed tiles, then atomically replace only that region's installed file. A bad package, cancellation or low storage leaves installed maps intact. The renderer discovers activation within a second, even with a stationary GPS fix. It merges tiles across installed regions and reopens them without a phone after restarting.

For a trusted, local preview of the included real OSM pilot, first validate it, then copy it into a disposable SD directory:

```sh
cargo run --bin map-receiver -- --verify maps/utrecht-osm/nl-utrecht-centre-2027-01-01.mvmap
mkdir -p .amp/in/orb-backup/preview-sd/installed
cp maps/utrecht-osm/*.mvmap .amp/in/orb-backup/preview-sd/installed/nl-utrecht-centre.mvmap
printf '52.09 5.12 90\n' > .amp/in/orb-backup/preview-gps
MOVENDO_STORAGE_DIR=.amp/in/orb-backup/preview-sd MOVENDO_GPS_FILE=.amp/in/orb-backup/preview-gps cargo run
```

Manual copying is a development workflow for trusted packages, not an unvalidated import API. Connect uses the receiver instead.

## Build cycling packages offline

Install Python 3 and `osmium-tool`. The builder accepts OSM XML or a Geofabrik PBF, filters cycling-relevant objects, indexes zlib-compressed tiles, writes the flat hierarchical catalog, and includes a corresponding ODbL database download. No tile service or phone-side generation is involved.

The checked-in Utrecht pilot uses [Geofabrik's Utrecht extract](https://download.geofabrik.de/europe/netherlands/utrecht.html), replication timestamp 2026-12-31T21:24:20Z. Its filtered source is included, so this command reproduces the package without network access:

```sh
mkdir -p .amp/in/orb-backup
python3 tools/build_maps.py maps/utrecht-osm/nl-utrecht-centre-2027-01-01.source.osm.pbf .amp/in/orb-backup/rebuild \
  --filtered --region-id nl-utrecht-centre --name 'Utrecht centre' --version 2027-01-01 \
  --bounds 5.105,52.08,5.145,52.1 --overview-bounds 5.059,52.035,5.181,52.145 \
  --source-url https://download.geofabrik.de/europe/netherlands/utrecht-latest.osm.pbf
```

Use the original Geofabrik PBF directly to build another area, and repeat with different region IDs/bounds into the same output directory to extend its catalog. Use `--filtered` only with a previously filtered PBF. The default zoom range is 12–17. Use `--zooms` to select levels or `--legacy` to reproduce the original 14–16 fixtures. The earlier real pilot is archived in `maps/utrecht-osm/legacy`. Install one version per region. Keep a version's input extract immutable. Packages are deterministic for the same source, parameters and builder; tests compare the exact shared fixture bytes. The renderer prioritizes cycleways (red), signed bicycle routes (green), numbered junctions, water, parks, repair points and mapped unpaved surfaces (brown dashes). This is map display only. It does not calculate routes, interpret access restrictions for navigation, assemble multipolygon holes or draw a complete cartographic basemap.

Include **© OpenStreetMap contributors**, https://www.openstreetmap.org/copyright and **ODbL-1.0** with distributions. Publish the corresponding `database_url` file alongside every map package under ODbL. Production HTTPS hosting and refresh policy are not configured. `maps/utrecht-test` is synthetic geometry for transfer/cross-region tests, not real road data.

## Firmware boundaries

- `MapImport` provides the optional PNG directory. `Receiver` stages one peer/package-bound transfer and activates a validated vector package.
- `MapBackend` isolates projection, PNG reading and vector rasterization. The default viewport retains at most nine 256 × 256 RGBA images (2.25 MiB), evicts offscreen images and invalidates them when installed files change. Slint and the in-memory package indexes add memory beyond that bound. Tile parsing/decompression has explicit v1 limits. File reads and validation are synchronous.
- `Gps` supplies fixes. Device buttons can invoke the same callbacks as the keyboard.

The desktop build uses the Rust standard library and BlueZ, not MCU Bluetooth/SD drivers. Physical Android/iPhone numeric comparison, Secure Connections enforcement, long reads, MTU negotiation, throughput, radio interruption, power-loss durability, MCU memory, SD latency and power consumption still need hardware tests. See [verification and measurements](docs/offline-maps-verification.md); desktop results cannot establish Energia hardware performance.

## Verify

Run `cargo test` for navigation, exact builder fixtures, durable receiver/error cases, live activation, offline restart, cross-region rendering and pairing-key callbacks. `cargo clippy --all-targets -- -D warnings` and `slint-viewer --check .` check Rust and UI diagnostics. `.agents/setup` installs the orb's build prerequisites.

`cargo run --bin map-receiver -- SD_DIRECTORY` is an explicit host transport simulation: each stdin JSON line supplies `peer`, simulated `authorized`, and `control` (a fragment string), `data` (framed byte array) or `disconnect:true`; stdout returns the actual receiver status. This lets Connect test its real frames against the same implementation. The injected authorization flag is never exposed over Bluetooth.

To capture all six native 320 × 480 frames, run `MOVENDO_VECTOR_PREVIEW=/tmp cargo test --bin movendo-firmware utrecht_zoom_levels`. Convert each RGB file with ImageMagick, for example `magick -size 320x480 -depth 8 rgb:/tmp/16.rgb utrecht.png`.

Measure vector redraws with `cargo run --release --bin map-benchmark -- SD_DIRECTORY 52.09 5.12 16`. It reports 100 full-viewport decoding/rasterization samples, excluding cache hits, GUI, Bluetooth and physical storage effects. Use `/usr/bin/time -v` to measure that process's peak RSS separately.

To regenerate the PNG demo and synthetic headless previews with ImageMagick installed, run

```sh
mkdir -p .amp/in/orb-backup/previews
MOVENDO_PREVIEW=.amp/in/orb-backup/energia.rgb MOVENDO_VECTOR_PREVIEW=.amp/in/orb-backup/previews cargo test
magick -size 320x480 -depth 8 rgb:.amp/in/orb-backup/energia.rgb docs/map.png
```

## Wi-Fi preferred with Bluetooth fallback

Run `cargo run` with Bluetooth enabled. On Linux, Energia looks for an active wireless interface with a private IPv4 address at each map installation. When both devices can reach each other, Connect uses Wi-Fi for map bytes. Keep Bluetooth connected for authorization, checkpoints and activation. The receiver opens TCP port 47281 on the selected address only after a paired phone requests an upload. If no suitable address exists Connect uses Bluetooth directly. If Wi-Fi fails partway through, Connect resumes over Bluetooth at the confirmed offset.

Use `MOVENDO_WIFI_ADDR=off` for Bluetooth-only testing or specify a private LAN IPv4 address to override detection. Set `MOVENDO_WIFI_PORT` to change the port, using 0 for a dynamic port. The stdin simulator defaults to Wi-Fi off and supports an explicit address for isolated tests.

Use a region that is not already installed. A verified installed package of the same identity is skipped. The [wire contract](docs/offline-maps-v1.md) describes the TLS exchange, adaptive windows and recovery.

### Wi-Fi-only diagnostic run

Use an empty map store or a new map identity to avoid the installed-map shortcut. Replace the example address with the computer’s private LAN IPv4 address.

```sh
MOVENDO_WIFI_ONLY=1 MOVENDO_WIFI_ADDR=192.168.1.25 MOVENDO_WIFI_PORT=47281 cargo run
```

This still needs a Bluetooth connection. Both Bluetooth map data paths reject payloads, even from an older client. Pairing, control, status and activation continue over Bluetooth. The receiver opens the configured TCP port only when the phone requests a transfer. The default firmware port is 47281. Omit MOVENDO_WIFI_ONLY and use a normal Connect build to restore automatic fallback.

Firmware prints [maps] events to stderr for negotiation, listener creation, TCP acceptance, TLS and ticket verification, failures and traffic counts by transport. Elapsed time starts at begin, includes setup and ends at the logged event. The installed summary also includes package checks. The summary after a reconnect covers only bytes sent since resume.

See [static distribution and rollback](docs/static-maps.md) for the automated Utrecht release workflow.
