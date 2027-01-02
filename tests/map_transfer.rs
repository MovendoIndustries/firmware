use movendo_firmware::{
    package::{self, Package},
    receiver::Receiver,
};
use serde_json::{Value, json};
use std::path::Path;

fn fixture(which: &str) -> Vec<u8> {
    std::fs::read(format!(
        "maps/utrecht-test/nl-utrecht-{which}-fixture-1.mvmap"
    ))
    .unwrap()
}
fn command(r: &mut Receiver, peer: &str, value: Value) -> Value {
    let bytes = format!("{value}\n");
    for part in bytes.as_bytes().chunks(20) {
        r.control(peer, true, part);
    }
    r.status()
}
fn begin(r: &mut Receiver, peer: &str, which: &str, data: &[u8]) -> Value {
    command(
        r,
        peer,
        json!({"op":"begin","region_id":format!("nl-utrecht-{which}"),"version":"fixture-1","size":data.len(),"sha256":package::hash(data)}),
    )
}
fn send(r: &mut Receiver, peer: &str, data: &[u8], offset: usize) {
    for (i, part) in data[offset..].chunks(16).enumerate() {
        let mut frame = ((offset + i * 16) as u32).to_le_bytes().to_vec();
        frame.extend(part);
        assert!(r.data(peer, true, &frame));
        assert!(r.status()["error"].is_null(), "{}", r.status());
    }
}

#[test]
fn restart_resume_peer_binding_activation_and_two_regions() {
    let sd = tempfile::tempdir().unwrap();
    let west = fixture("west");
    let east = fixture("east");
    let mut r = Receiver::open(sd.path()).unwrap();
    let id = r.status()["device_id"].clone();
    r.control("phone-a", false, b"{\"op\":\"cancel\"}\n");
    assert_eq!(r.status()["error"], "unauthorized");
    let started = begin(&mut r, "phone-a", "west", &west);
    assert_eq!(started["offset"], 0);
    assert_eq!(started["data_ack"], true);
    assert_eq!(started["window"], 64);
    send(&mut r, "phone-a", &west[..128], 0);
    assert_eq!(begin(&mut r, "phone-b", "west", &west)["error"], "busy");
    assert_eq!(begin(&mut r, "phone-a", "east", &east)["error"], "busy");
    assert!(!r.data("phone-a", true, &[0, 0, 0, 0, 1]));
    assert_eq!(r.status()["error"], "offset");
    assert_eq!(
        command(&mut r, "phone-a", json!({"op":"commit"}))["error"],
        "incomplete"
    );
    drop(r);
    let mut r = Receiver::open(sd.path()).unwrap();
    assert_eq!(r.status()["device_id"], id);
    assert_eq!(begin(&mut r, "phone-a", "west", &west)["offset"], 128);
    send(&mut r, "phone-a", &west, 128);
    assert_eq!(
        command(&mut r, "phone-a", json!({"op":"commit"}))["state"],
        "installed"
    );
    begin(&mut r, "phone-a", "east", &east);
    send(&mut r, "phone-a", &east, 0);
    assert_eq!(
        command(&mut r, "phone-a", json!({"op":"commit"}))["state"],
        "installed"
    );
    drop(r);
    // Fresh process state needs no Bluetooth/phone to reopen both full packages.
    let mut r = Receiver::open(sd.path()).unwrap();
    assert_eq!(package::installed(sd.path()).len(), 2);
    for i in 0..2 {
        let status = command(&mut r, "phone-a", json!({"op":"list","index":i}));
        assert_eq!(status["installed"]["version"], "fixture-1");
        assert!(status.to_string().len() <= 512);
    }
    assert!(command(&mut r, "phone-a", json!({"op":"list","index":2}))["installed"].is_null());
    for p in package::installed(sd.path()) {
        p.validate().unwrap();
    }
}

#[test]
fn bad_packages_and_cancel_keep_the_working_map() {
    let sd = tempfile::tempdir().unwrap();
    let original = fixture("west");
    let mut r = Receiver::open(sd.path()).unwrap();
    begin(&mut r, "a", "west", &original);
    send(&mut r, "a", &original, 0);
    command(&mut r, "a", json!({"op":"commit"}));
    let active = sd.path().join("installed/nl-utrecht-west.mvmap");
    let mut bad = original.clone();
    *bad.last_mut().unwrap() ^= 1;
    begin(&mut r, "a", "west", &original);
    send(&mut r, "a", &bad, 0);
    assert_eq!(
        command(&mut r, "a", json!({"op":"commit"}))["error"],
        "checksum"
    );
    assert_eq!(std::fs::read(&active).unwrap(), original);
    assert_eq!(
        command(&mut r, "b", json!({"op":"cancel"}))["error"],
        "busy"
    );
    command(&mut r, "a", json!({"op":"cancel"}));
    begin(&mut r, "a", "west", &bad);
    send(&mut r, "a", &bad, 0);
    assert_eq!(
        command(&mut r, "a", json!({"op":"commit"}))["error"],
        "invalid_package"
    );
    assert_eq!(std::fs::read(&active).unwrap(), original);
    command(&mut r, "a", json!({"op":"cancel"}));
    // Same bytes with another claimed region cannot activate under that identity.
    begin(&mut r, "a", "east", &original);
    send(&mut r, "a", &original, 0);
    assert_eq!(
        command(&mut r, "a", json!({"op":"commit"}))["error"],
        "invalid_package"
    );
    command(&mut r, "a", json!({"op":"cancel"}));
    assert!(Package::open(&active).is_ok());
    assert!(Package::open(Path::new("Cargo.toml")).is_err());
    r.control("a", true, &vec![b'a'; 4097]);
    assert_eq!(r.status()["error"], "invalid_command");
    r.control("a", true, b"{\"op\":");
    r.disconnect("a");
    assert!(command(&mut r, "a", json!({"op":"status"}))["error"].is_null());
}

#[cfg(target_os = "linux")]
#[test]
fn real_low_space_filesystem_rejects_before_staging() {
    // /dev/shm is a bounded disposable tmpfs, not a mock of statvfs.
    if !Path::new("/dev/shm").is_dir()
        || fs2::available_space("/dev/shm").unwrap() >= package::MAX_PACKAGE
    {
        return;
    }
    let sd = tempfile::tempdir_in("/dev/shm").unwrap();
    let mut r = Receiver::open(sd.path()).unwrap();
    let s = command(
        &mut r,
        "a",
        json!({"op":"begin","region_id":"nl-utrecht-west","version":"fixture-1","size":package::MAX_PACKAGE,"sha256":"a".repeat(64)}),
    );
    assert_eq!(s["error"], "no_space");
    assert!(!sd.path().join("staged.part").exists());
}

#[test]
fn builder_reproduces_the_shared_package_bytes_and_catalog_checksums() {
    let output = tempfile::tempdir().unwrap();
    for (side, bounds) in [
        ("west", "5.105,52.08,5.125,52.1"),
        ("east", "5.125,52.08,5.145,52.1"),
    ] {
        let status = std::process::Command::new("python3")
            .args([
                "tools/build_maps.py",
                "--legacy",
                "maps/utrecht-test/source.osm",
                output.path().to_str().unwrap(),
                "--region-id",
                &format!("nl-utrecht-{side}"),
                "--name",
                side,
                "--version",
                "fixture-1",
                "--bounds",
                bounds,
                "--source-url",
                "https://www.openstreetmap.org/copyright",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        let generated = std::fs::read(
            output
                .path()
                .join(format!("nl-utrecht-{side}-fixture-1.mvmap")),
        )
        .unwrap();
        assert_eq!(generated, fixture(side));
    }
    let catalog: Value =
        serde_json::from_slice(&std::fs::read(output.path().join("catalog.json")).unwrap())
            .unwrap();
    assert_eq!(
        catalog["regions"][2]["bounds"],
        json!([5.105, 52.08, 5.145, 52.1])
    );
    for region in catalog["regions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| !r["package"].is_null())
    {
        let p = &region["package"];
        let bytes = std::fs::read(output.path().join(p["url"].as_str().unwrap())).unwrap();
        assert_eq!(p["size"], bytes.len());
        assert_eq!(p["sha256"], package::hash(&bytes));
    }
}

#[test]
fn window_preserves_first_failure_and_resumes_at_durable_offset() {
    let sd = tempfile::tempdir().unwrap();
    let mut r = Receiver::open(sd.path()).unwrap();
    let west = fixture("west");
    begin(&mut r, "a", "west", &west);
    r.window_data("a", true, &[0, 0, 0, 0, west[0]]);
    r.window_data("a", true, &[1, 0]);
    r.window_data("a", true, &[2, 0, 0, 0, west[2]]);
    assert_eq!(r.status()["error"], "invalid_command");
    assert_eq!(r.status()["offset"], 1);
    drop(r);
    let mut r = Receiver::open(sd.path()).unwrap();
    assert_eq!(begin(&mut r, "a", "west", &west)["offset"], 1);
    assert!(r.data("a", true, &[1, 0, 0, 0, west[1]]));
    assert_eq!(r.status()["offset"], 2);
}

#[test]
fn sync_only_at_checkpoint_and_discard_unacknowledged_tail() {
    let sd = tempfile::tempdir().unwrap();
    let mut r = Receiver::open(sd.path()).unwrap();
    let west = fixture("west");
    let path = sd.path().join("staged.part");
    begin(&mut r, "a", "west", &west);
    let frame = |i: usize| {
        let mut v = (i as u32).to_le_bytes().to_vec();
        v.extend_from_slice(&west[i..i + 16]);
        v
    };
    for i in 0..64 {
        r.window_data("a", true, &frame(i * 16));
    }
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
    assert_eq!(r.status()["offset"], 1024);
    assert_eq!(std::fs::read(&path).unwrap(), west[..1024]);
    r.window_data("a", true, &frame(1040));
    assert_eq!(r.status()["error"], "offset");
    r.window_data("a", true, &frame(1024));
    assert_eq!(r.status()["offset"], 1040);
    r.window_data("a", true, &frame(1040));
    r.disconnect("a");
    assert_eq!(r.status()["offset"], 1040);
    r.window_data("a", true, &frame(1040));
    drop(r);
    let mut r = Receiver::open(sd.path()).unwrap();
    assert_eq!(begin(&mut r, "a", "west", &west)["offset"], 1040);
    assert_eq!(std::fs::read(&path).unwrap(), west[..1040]);
}
