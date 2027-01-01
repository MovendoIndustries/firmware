//! Host-only transport simulator. Each stdin line is {peer,authorized,control:string}
//! or {peer,authorized,data:[u8,...]} or {peer,disconnect:true}; stdout is status.
//! `authorized` is injected test input, NOT an alternative BLE authorization path.
use movendo_firmware::{
    package::{self, Package},
    receiver::Receiver,
};
use serde_json::Value;
use std::{
    io::{self, BufRead, Write},
    path::Path,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::args()
        .nth(1)
        .ok_or("usage: map-receiver SD_DIRECTORY")?;
    if root == "--verify" {
        let path = std::env::args()
            .nth(2)
            .ok_or("usage: map-receiver --verify PACKAGE.mvmap")?;
        let p = Package::open(Path::new(&path))?;
        p.validate()?;
        println!(
            "{}",
            serde_json::json!({"schema":1,"region_id":p.manifest.region_id,"version":p.manifest.version,
            "tiles":p.manifest.tiles.len(),"size":std::fs::metadata(&path)?.len(),"sha256":package::file_hash(Path::new(&path))?})
        );
        return Ok(());
    }
    let shared = std::sync::Arc::new(std::sync::Mutex::new(Receiver::open(Path::new(&root))?));
    movendo_firmware::wifi::configure(&shared, false);
    for line in io::stdin().lock().lines() {
        let mut receiver = shared.lock().unwrap();
        let v: Value = serde_json::from_str(&line?)?;
        let peer = v["peer"].as_str().ok_or("missing peer")?;
        let authorized = v["authorized"].as_bool().unwrap_or(false);
        if v["disconnect"] == true {
            receiver.disconnect(peer);
        } else if let Some(c) = v["control"].as_str() {
            receiver.control(peer, authorized, c.as_bytes());
        } else if let Some(data) = v["data"].as_array() {
            let data: Vec<u8> = data
                .iter()
                .map(|x| {
                    x.as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or("invalid byte")
                })
                .collect::<Result<_, _>>()?;
            if v["window"] == true {
                receiver.window_data(peer, authorized, &data);
            } else {
                receiver.data(peer, authorized, &data);
            }
        } else if v["status"] != true {
            return Err("expected control, data, status or disconnect".into());
        }
        if v["defer"] == true && v["window"] == true {
            println!("null");
        } else {
            println!("{}", receiver.status());
        }
        io::stdout().flush()?;
    }
    Ok(())
}
