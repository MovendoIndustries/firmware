# Static Utrecht origin

Run from the firmware checkout on Linux with Python 3.11+, osmium-tool (tested with 1.18), Rust stable and the locked receiver. Keep a single writer and a dedicated origin directory on the same filesystem as its parent.

```sh
cargo build --locked --bin map-receiver
python3 -B tools/test_release.py
python3 tools/release_maps.py /tmp/movendo-origin
# Restore any archived catalog-<hash>.json, checking the referenced files again
python3 tools/release_maps.py /tmp/movendo-origin --rollback <hash>
```

The [complete input list](../tools/utrecht.json) is authoritative. Duplicate the entry for more Utrecht regions, use a unique ID, pin the local extract path relative to the configuration file and record its SHA-256. For a fresh regional Geofabrik PBF, archive it first, set filtered to false, change the version and run with `--config /path/to/regions.json`. Use a new version for every change in input, parameters or builder. Retain the source, config, tool versions and Git revision. The builder currently assigns the Utrecht hierarchy. Profile peak RSS, tile sizes and time before widening coverage. Do not fetch public raster tiles.

For unattended runs, install a timer as the build user. Example cron entry for a local staging origin, with a prebuilt receiver and an independently refreshed, reviewed input list:

```
15 3 * * 1 cd /srv/firmware && python3 tools/release_maps.py /srv/maps-stage --config /srv/inputs/regions.json
```

An unchanged list reproduces the release. A failed build never switches the active catalogue. An interrupted publish may leave unreferenced immutable files. Keep them pending review. Retain old versions for queued clients. Rollback restores discovery and does not force changes on devices.

Serve the destination as a dedicated static HTTPS origin with a publicly trusted certificate, byte ranges, content lengths, identity encoding for packages and no directory listing. Cache versioned maps, matching ODbL databases and catalogue snapshots as immutable. Revalidate catalog.json on every request. Serve NOTICE.txt with © OpenStreetMap contributors, https://www.openstreetmap.org/copyright and ODbL-1.0. Database size and SHA-256 are additive catalogue fields. For object storage upload immutable files with create-only writes, verify remote lengths and digests, then atomically replace catalog.json last using a conditional write. Never sync with deletion. The included publisher targets a mounted POSIX origin, with no cloud credentials or remote uploader.

Build Connect with `MOVENDO_MAP_CATALOG=https://HOST/catalog.json` or enter that URL under Source. For local testing, stage as above and use the Connect TLS tests with their private test root. Never disable certificate checks in the app. Before launch choose hosting, budget, domain, TLS, restricted writer identity, retention, update cadence, monitoring and attribution review. No scheduler or infrastructure is enabled here.
