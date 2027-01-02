# Movendo map hosting handover prompt

Continue Movendo Energia 1 and Movendo Connect by preparing a separate map distribution project. Start with Utrecht centre. Keep the cycling computer usable without a phone or internet. The user reports that Connect 0.1.8 works on Android.

## Establish the baseline

Check the current branches, open PRs and merge status before editing. Read each repository's AGENTS.md and README. Use main if it includes these changes, otherwise use these feature branches as references.

- MovendoIndustries/firmware, feature/utrecht-map-cartography, implementation through 2b5d12a. Read docs/offline-maps-v1.md, docs/static-maps.md and docs/offline-maps-verification.md. The earlier maps-cloud-handover.md describes phases 1–5, which have been implemented.
- MovendoIndustries/movendo-connect, feature/offline-map-discovery, e68a56f. Inspect src/maps.rs, src/controller.rs, src/storage.rs and src/maps_tests.rs.

The working Android debug APK was built with MOVENDO_MAP_CATALOG set to this temporary catalogue. The repository has no production default.

https://raw.githubusercontent.com/MovendoIndustries/firmware/refs/heads/feature/utrecht-map-cartography/maps/utrecht-osm/catalog.json

**Keep that firmware branch available until clients migrate.** Check automatic branch deletion before merging. Existing Connect installs persist a catalogue URL and pending transfers retain their exact package URLs and identities. A new compile-time default alone will not migrate those installs. Preserve manually configured sources and unfinished downloads. Keep Source available for manual recovery.

## Prepare the hosting project

Propose a new MovendoIndustries/movendo-maps repository. Confirm authorization and visibility before creating it remotely. If unavailable, prepare the project locally in a separate directory. GitHub Actions and Cloudflare R2 behind a dedicated HTTPS subdomain are proposed choices. Confirm the provider, domain, cost limits and release cadence before provisioning. Do not deploy, change DNS, purchase services, merge PRs, publish rider data or edit the website repository without explicit approval.

1. Reuse firmware/tools/build_maps.py, release_maps.py, test_release.py and utrecht.json. Preserve firmware fixture tests and the v1 contract while establishing ownership of generation tooling. Keep bulk outputs outside Git. Pin inputs and tool versions. Use OSM extracts, never bulk-fetch public tiles.
2. Build the frozen Utrecht pilot first. Expect 359 tiles at zooms 12–17, 7,024,218 bytes and SHA-256 dc30534dbdb2f55459984d3cda3af718cfd49219162bd9ac2689fac68c1ee793. Preserve zoom 16, approved colours, DM Sans labels and offline rendering. Validate every package with a pinned firmware map-receiver --verify and enforce v1 limits.
3. Add manual and scheduled build workflows with local dry runs. Separate validation from publication, serialize releases and restrict credentials to the approved publishing job. Keep secrets out of logs and PR builds. The existing publisher uses a local POSIX filesystem. Implement object storage semantics separately.
4. Publish immutable versioned packages, corresponding ODbL databases, attribution and catalogue snapshots. Verify remote hashes and lengths, then conditionally replace catalog.json last. Support HTTPS byte ranges, identity encoding for maps and catalogue revalidation. Retain prior versions and demonstrate rollback without removing installed maps.
5. Test the staged origin with Connect. Check fresh installs, saved sources, cache fallback, interrupted downloads, corrupt files, low space, replacement confirmation and rollback. Validate migration from the temporary GitHub URL before any cutover. Profile memory, runtime, hosting costs and package size before expanding beyond Utrecht.

## Local acceptance checks

Run in firmware with Rust stable, Python 3.11+ and osmium-tool, using an empty staging directory.

```sh
cargo build --locked --bin map-receiver
python3 -B tools/test_release.py
python3 tools/release_maps.py /tmp/movendo-origin
cargo test --locked
```

Run in movendo-connect. The first test serves staged files over loopback TLS. Follow firmware/docs/offline-maps-verification.md for the full receiver suite.

```sh
MOVENDO_TEST_ORIGIN=/tmp/movendo-origin cargo test --locked --features simulation catalog_to_verified_package_over_local_https
cargo test --locked --features simulation
```

Deliver a reviewable project, reproducible commands, test evidence, rollback instructions, expected costs and a list of decisions requiring approval. Distinguish local simulation from physical device and live hosting results. Keep changes on feature branches and report commit IDs and PR links.
