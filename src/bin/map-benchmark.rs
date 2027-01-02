//! Repeatable desktop cold-viewport measurement; no Bluetooth/hardware claims.
use movendo_firmware::{
    maps::{MapBackend, OfflineMap},
    navigation::{Fix, visible},
};
use std::{path::PathBuf, time::Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 5 {
        return Err("usage: map-benchmark SD_DIRECTORY LATITUDE LONGITUDE ZOOM".into());
    }
    let fix = Fix::parse(&format!("{} {} 0", args[2], args[3])).ok_or("invalid coordinates")?;
    let z: u8 = args[4].parse()?;
    if z > 22 {
        return Err("invalid zoom".into());
    }
    let root = PathBuf::from(&args[1]);
    let map = OfflineMap::with_store(root.clone(), root);
    let mut samples = Vec::new();
    let mut count = 0;
    for _ in 0..100 {
        let start = Instant::now();
        // The real viewport retains at most these nine rendered tiles. Drop them
        // each iteration to measure full vector decoding/rasterization, not cache hits.
        let positions = visible(map.project(fix, z), z);
        let images: Vec<_> = positions
            .iter()
            .filter_map(|p| map.tile(p.key).map(|t| (p.key, t)))
            .collect();
        std::hint::black_box(movendo_firmware::labels::render(
            &positions,
            &images,
            fix.scale(z).0,
        ));
        count = images.len();
        samples.push(start.elapsed().as_secs_f64() * 1000.);
        std::hint::black_box(images);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "{}",
        serde_json::json!({"host_only":true,"build":if cfg!(debug_assertions){"debug"}else{"release"},"samples":100,"visible_tiles":count,"retained_tile_bytes":count*256*256*4,"median_ms":samples[50],"p95_ms":samples[95]})
    );
    if count == 0 {
        return Err("no map coverage".into());
    }
    Ok(())
}
