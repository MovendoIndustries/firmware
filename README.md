# Movendo Energia 1

A 320 × 480 desktop prototype of the cycling computer's north-up map. The blue NavArrow tracks the simulated rider. Its size stays constant while the map zooms.

![Connected demo map with Bluetooth icon, north indicator, centered NavArrow and metric scale](docs/map.png)

## Run

Use a current stable Rust toolchain on Linux. From the repository root, run `cargo run`. The first build needs access to crates.io. The map uses only local files.

| Action | Desktop input | Slint callback |
| --- | --- | --- |
| Zoom in | +, = or ↑ | `zoom-in` |
| Zoom out | − (minus key) or ↓ | `zoom-out` |

The included **fictional** map is for testing only. It spans zoom levels 14–16 around 0° N, 0° E. The map starts at the available level closest to 15. Zoom buttons skip unavailable levels and stop at either end.

## Connect a phone

On Linux install BlueZ, pkg-config and the libdbus development headers. Power on a Bluetooth adapter that supports LE peripheral mode before launching the firmware. Look for `Movendo Energia 1 advertising` in the terminal. If registration fails, the map remains usable. Check the adapter and restart the firmware.

Open Movendo Connect on a separate phone. A blue Bluetooth icon appears beside the compass once a companion has sent a valid greeting. It clears when the last connected companion disconnects. The screenshot above simulates this state.

The advertised GATT service is `84a4c380-0a88-47ad-85a5-da02ce0b1c01`. Its write characteristic `84a4c380-0a88-47ad-85a5-da02ce0b1c02` accepts ASCII `MOVENDO/1` at offset zero. The successful write response acknowledges the greeting. This demo accepts nearby clients without pairing and exposes no map or ride data.

## Simulate a ride

The default fix is 0° N, 0° E with a northward heading. For live changes, point the mock provider at a text file containing latitude, longitude and clockwise heading in degrees.

```sh
printf '0 0 90\n' > /tmp/energia-gps
MOVENDO_GPS_FILE=/tmp/energia-gps cargo run
```

In another terminal, run `printf '0.0002 0.0003 180\n' > /tmp/energia-gps`. Within a second the arrow should point south and the map should move underneath it. A missing or invalid fix hides the marker until a valid fix arrives.

## Load maps from an SD card

Copy a trusted Web Mercator XYZ tile directory to the card. Use 256 × 256 PNGs at `<root>/<zoom>/<x>/<y>.png`, with zoom levels 0–22 and Y increasing southward. For example, copy the contents of `maps/demo` (including `DEMO.txt` to retain the DEMO label) to `/media/sd/energia` and run

```sh
MOVENDO_MAP_DIR=/media/sd/energia cargo run
```

With a real map, set `MOVENDO_GPS_FILE` to a fix inside its coverage too. Restart after replacing a package. Missing coverage leaves the uncovered area gray and displays a warning.

## Firmware boundaries

- `MapImport` provides a ready directory. The prototype opens locally copied maps. A future Bluetooth receiver can stage and validate a package before returning its directory.
- `MapBackend` isolates the slint-mapping projection and file tile reader. The viewport requests at most nine tiles per refresh. Slint may retain additional decoded images. File reads are synchronous.
- `Gps` supplies fixes. Device buttons can invoke the same callbacks as the keyboard.

The desktop build uses the Rust standard library and a window backend. MCU memory use, SD latency and power consumption still need hardware tests. Bluetooth map transfer, physical drivers and companion-app rerouting are outside this prototype.

## Verify

Run `cargo test` for the navigation and headless UI tests. To regenerate the preview with ImageMagick installed, run

```sh
MOVENDO_PREVIEW=/tmp/energia.rgb cargo test offline_ride
magick -size 320x480 -depth 8 rgb:/tmp/energia.rgb docs/map.png
```
