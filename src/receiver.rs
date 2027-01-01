//! One SD-backed staged transfer. BLE security is enforced by BlueZ before calls
//! reach here; `authorized` also lets the host harness test the fail-closed gate.
use crate::package::{self, MAX_PACKAGE, Package};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

const MAX_WINDOW: usize = 64;

#[derive(Default)]
struct Batch {
    base: u64,
    frames: usize,
    bytes: Vec<u8>,
}

const RESERVE: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub region_id: String,
    pub version: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Serialize, Deserialize)]
struct Staged {
    peer: String,
    identity: Identity,
}

#[derive(Default)]
struct TransferLog {
    started: Option<std::time::Instant>,
    wifi: u64,
    ble: u64,
}

impl TransferLog {
    fn record(&mut self, wifi: bool, bytes: usize, end: u64, total: u64) {
        let count = if wifi { &mut self.wifi } else { &mut self.ble };
        if *count == 0 {
            eprintln!(
                "[maps] First durable {} payload at offset {}",
                if wifi { "Wi-Fi" } else { "Bluetooth" },
                end - bytes as u64
            );
        }
        *count += bytes as u64;
        if end == total {
            self.summary("payload complete");
        }
    }

    fn summary(&self, event: &str) {
        if let Some(started) = self.started {
            let seconds = started.elapsed().as_secs_f64().max(0.000001);
            eprintln!(
                "[maps] {event}: Wi-Fi={} B, Bluetooth={} B, elapsed={seconds:.3}s, {:.1} KiB/s since begin",
                self.wifi,
                self.ble,
                (self.wifi + self.ble) as f64 / 1024.0 / seconds
            );
        }
    }
}

pub struct Receiver {
    pub(crate) wifi_only: bool,
    log: TransferLog,
    root: PathBuf,
    device_id: String,
    staged: Option<Staged>,
    batch: Batch,
    retry_offset: bool,
    pub(crate) wifi: Option<crate::wifi::Endpoint>,
    wifi_offer: Option<Value>,
    wifi_ticket: Option<uuid::Uuid>,
    fragments: HashMap<String, Vec<u8>>,
    error: Option<&'static str>,
    state: &'static str,
    listed: Option<Value>,
    _lock: File,
}

fn atomic(root: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    let tmp = root.join(format!("{name}.tmp"));
    let mut f = File::create(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(tmp, root.join(name))?;
    File::open(root)?.sync_all()
}

impl Receiver {
    pub fn open(root: &Path) -> io::Result<Self> {
        fs::create_dir_all(root.join("installed"))?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join("receiver.lock"))?;
        fs2::FileExt::try_lock_exclusive(&lock)?;
        let id_path = root.join("device-id");
        let device_id = match fs::read_to_string(&id_path) {
            Ok(id) if uuid::Uuid::parse_str(&id).is_ok() => id,
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid device identity",
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let id = uuid::Uuid::new_v4().to_string();
                atomic(root, "device-id", id.as_bytes())?;
                id
            }
            Err(e) => return Err(e),
        };
        let staged = match fs::read(root.join("staged.json")) {
            Ok(bytes) => {
                let s: Staged = serde_json::from_slice(&bytes)?;
                if !Self::valid_identity(&s.identity) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid staged identity",
                    ));
                }
                if root.join("staged.part").is_file() {
                    Some(s)
                } else {
                    // A crash after atomic activation can leave only the journal.
                    fs::remove_file(root.join("staged.json"))?;
                    None
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok(Self {
            root: root.into(),
            device_id,
            staged,
            wifi_only: false,
            log: TransferLog::default(),
            batch: Batch::default(),
            retry_offset: false,
            wifi: None,
            wifi_offer: None,
            wifi_ticket: None,
            fragments: HashMap::new(),
            error: None,
            state: "idle",
            listed: None,
            _lock: lock,
        })
    }

    fn valid_identity(i: &Identity) -> bool {
        package::safe_id(&i.region_id)
            && package::safe_id(&i.version)
            && (12..=MAX_PACKAGE).contains(&i.size)
            && package::valid_hash(&i.sha256)
    }

    fn offset(&self) -> u64 {
        if self.staged.is_none() {
            return 0;
        }
        fs::metadata(self.root.join("staged.part")).map_or(0, |m| m.len())
    }

    pub fn status(&mut self) -> Value {
        self.flush_batch();
        self.retry_offset = self.error == Some("offset");
        let mut s = json!({"schema":1,"device_id":self.device_id,
            "free_bytes":fs2::available_space(&self.root).unwrap_or(0),
            "state": if self.error.is_some() {"error"} else if self.staged.is_some() {"receiving"} else {self.state},
            "offset":self.offset(),"error":self.error});
        if let Some(offer) = &self.wifi_offer {
            s["endpoint"] = offer.clone();
        } else if let Some(entry) = &self.listed {
            s["installed"] = entry.clone();
        } else if let Some(staged) = &self.staged {
            s["transfer"] = json!(staged.identity);
            if self.error.is_none() {
                if self.wifi_only {
                    s["wifi_only"] = json!(true);
                } else {
                    s["data_ack"] = json!(true);
                    s["window"] = json!(MAX_WINDOW);
                }
                if self.wifi_available() {
                    s["wifi"] = json!(true);
                }
                // Keep the existing long-read limit even for maximum-length IDs.
                if s.to_string().len() > 512 {
                    s.as_object_mut().unwrap().remove("wifi");
                    if s.to_string().len() > 512 {
                        s.as_object_mut().unwrap().remove("window");
                    }
                }
            }
        }
        s
    }

    pub fn disconnect(&mut self, peer: &str) {
        self.fragments.remove(peer);
        if self.staged.as_ref().is_some_and(|s| s.peer == peer) {
            self.log.summary("disconnected before commit");
            self.log = TransferLog::default();
            self.batch = Batch::default();
            self.revoke_wifi();
        }
    }

    fn wifi_available(&self) -> bool {
        self.wifi
            .as_ref()
            .is_some_and(crate::wifi::Endpoint::available)
    }

    pub(crate) fn accepts_ticket(&self, ticket: uuid::Uuid) -> bool {
        self.wifi_ticket == Some(ticket)
    }

    fn revoke_wifi(&mut self) {
        self.wifi_ticket = None;
        self.wifi_offer = None;
    }

    pub(crate) fn wifi_frame(&mut self, peer: &str, ticket: uuid::Uuid, frame: &[u8]) -> bool {
        if !self.accepts_ticket(ticket) {
            return false;
        }
        match self.write_data(peer, true, frame) {
            Ok(()) => {
                self.record_frame(true, frame);
                true
            }
            Err(error) => {
                eprintln!("[maps] Wi-Fi block rejected: {error}");
                self.error = Some(error);
                false
            }
        }
    }

    fn record_frame(&mut self, wifi: bool, frame: &[u8]) {
        let bytes = frame.len() - 4;
        let end = u32::from_le_bytes(frame[..4].try_into().unwrap()) as u64 + bytes as u64;
        self.log.record(
            wifi,
            bytes,
            end,
            self.staged.as_ref().unwrap().identity.size,
        );
    }

    fn reject_ble(&mut self) -> bool {
        if !self.wifi_only {
            return false;
        }
        if self.error != Some("wifi_only") {
            eprintln!("[maps] Rejected Bluetooth payload in Wi-Fi-only mode");
        }
        self.error = Some("wifi_only");
        true
    }

    pub fn control(&mut self, peer: &str, authorized: bool, bytes: &[u8]) {
        if !authorized {
            self.error = Some("unauthorized");
            return;
        }
        if !self.fragments.contains_key(peer) && self.fragments.len() >= 8 {
            self.error = Some("busy");
            return;
        }
        let fragment = self.fragments.entry(peer.into()).or_default();
        if fragment.len() + bytes.len() > 4096 {
            self.fragments.remove(peer);
            self.error = Some("invalid_command");
            return;
        }
        fragment.extend_from_slice(bytes);
        if !bytes.contains(&b'\n') {
            return;
        }
        let command = self.fragments.remove(peer).unwrap();
        if self.staged.as_ref().is_some_and(|s| s.peer == peer) {
            self.revoke_wifi();
            self.batch = Batch::default(); // Unacknowledged bytes are retransmitted on resume.
            self.retry_offset = false;
        }
        self.error = None;
        self.listed = None;
        if command.last() != Some(&b'\n') || command[..command.len() - 1].contains(&b'\n') {
            self.error = Some("invalid_command");
            return;
        }
        self.error = self.command(peer, &command).err();
    }

    fn command(&mut self, peer: &str, bytes: &[u8]) -> Result<(), &'static str> {
        let c: Value = serde_json::from_slice(bytes).map_err(|_| "invalid_command")?;
        match c["op"].as_str().ok_or("invalid_command")? {
            "wifi" => {
                if !self.staged.as_ref().is_some_and(|s| s.peer == peer) {
                    return Err("busy");
                }
                let ticket = c["ticket"]
                    .as_str()
                    .and_then(|v| uuid::Uuid::parse_str(v).ok())
                    .ok_or("invalid_command")?;
                let endpoint = self.wifi.as_ref().ok_or("invalid_command")?;
                eprintln!("[maps] Wi-Fi endpoint requested over authenticated Bluetooth");
                self.wifi_offer = Some(endpoint.offer(peer.to_owned(), ticket).map_err(|e| {
                    eprintln!("[maps] Wi-Fi listener unavailable: {e}");
                    "wifi_listener"
                })?);
                self.wifi_ticket = Some(ticket);
                Ok(())
            }
            "status" => Ok(()),
            "list" => {
                let i = c["index"].as_u64().ok_or("invalid_command")?;
                let maps = package::installed(&self.root);
                self.listed = Some(
                    if let Some(p) = usize::try_from(i).ok().and_then(|i| maps.get(i)) {
                        json!(Identity {
                            region_id: p.manifest.region_id.clone(),
                            version: p.manifest.version.clone(),
                            size: fs::metadata(&p.path).map_err(|_| "io")?.len(),
                            sha256: package::file_hash(&p.path).map_err(|_| "io")?
                        })
                    } else {
                        Value::Null
                    },
                );
                Ok(())
            }
            "begin" => {
                if let Some(endpoint) = &mut self.wifi {
                    endpoint.refresh();
                }
                let identity: Identity =
                    serde_json::from_value(c).map_err(|_| "invalid_command")?;
                if !Self::valid_identity(&identity) {
                    return Err("invalid_command");
                }
                if let Some(s) = &self.staged {
                    return if s.peer == peer
                        && s.identity == identity
                        && self.offset() <= identity.size
                    {
                        self.log.started.get_or_insert_with(std::time::Instant::now);
                        eprintln!(
                            "[maps] Resume/checkpoint {} at {}/{} B",
                            identity.region_id,
                            self.offset(),
                            identity.size
                        );
                        Ok(())
                    } else {
                        Err("busy")
                    };
                }
                if fs2::available_space(&self.root).map_err(|_| "io")? < identity.size + RESERVE {
                    return Err("no_space");
                }
                // Reset any orphan bytes before publishing a new identity. A crash
                // must never resume old bytes under a newly written journal.
                let staged = Staged {
                    peer: peer.into(),
                    identity,
                };
                File::create(self.root.join("staged.part"))
                    .and_then(|f| f.sync_all())
                    .map_err(|_| "io")?;
                atomic(
                    &self.root,
                    "staged.json",
                    &serde_json::to_vec(&staged).map_err(|_| "io")?,
                )
                .map_err(|_| "io")?;
                eprintln!(
                    "[maps] Begin {} ({} B), Wi-Fi offered={}, Wi-Fi only={}",
                    staged.identity.region_id,
                    staged.identity.size,
                    self.wifi_available(),
                    self.wifi_only
                );
                self.log = TransferLog {
                    started: Some(std::time::Instant::now()),
                    ..Default::default()
                };
                self.staged = Some(staged);
                Ok(())
            }
            "cancel" => {
                if self.staged.as_ref().is_some_and(|s| s.peer != peer) {
                    return Err("busy");
                }
                // Remove journal first: interrupted cancel may leave an ignored part, never a live transfer.
                for name in ["staged.json", "staged.part"] {
                    match fs::remove_file(self.root.join(name)) {
                        Ok(()) => (),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                        Err(_) => return Err("io"),
                    }
                }
                File::open(&self.root)
                    .and_then(|f| f.sync_all())
                    .map_err(|_| "io")?;
                self.staged = None;
                self.state = "idle";
                Ok(())
            }
            "commit" => {
                let s = self.staged.as_ref().ok_or("incomplete")?;
                if s.peer != peer {
                    return Err("busy");
                }
                if self.offset() != s.identity.size {
                    return Err("incomplete");
                }
                let path = self.root.join("staged.part");
                if package::file_hash(&path).map_err(|_| "io")? != s.identity.sha256 {
                    return Err("checksum");
                }
                let p = Package::open(&path).map_err(|_| "invalid_package")?;
                if p.manifest.region_id != s.identity.region_id
                    || p.manifest.version != s.identity.version
                {
                    return Err("invalid_package");
                }
                p.validate().map_err(|_| "invalid_package")?;
                fs::rename(
                    path,
                    self.root
                        .join("installed")
                        .join(format!("{}.mvmap", s.identity.region_id)),
                )
                .map_err(|_| "io")?;
                File::open(self.root.join("installed"))
                    .and_then(|f| f.sync_all())
                    .map_err(|_| "io")?;
                self.staged = None;
                self.state = "installed";
                self.log.summary("verified and installed");
                self.log = TransferLog::default();
                fs::remove_file(self.root.join("staged.json")).map_err(|_| "io")?;
                File::open(&self.root)
                    .and_then(|f| f.sync_all())
                    .map_err(|_| "io")?;
                Ok(())
            }
            _ => Err("invalid_command"),
        }
    }

    /// One bounded RAM batch per cumulative ACK. A crash before status only
    /// loses unacknowledged frames. Keep the first frame error until status.
    pub fn window_data(&mut self, peer: &str, authorized: bool, bytes: &[u8]) {
        if self.reject_ble() {
            return;
        }
        if self.error.is_some() && !self.retry_offset {
            return;
        }
        self.retry_offset = false;
        self.listed = None;
        self.error = self.queue_frame(peer, authorized, bytes).err();
    }

    fn queue_frame(
        &mut self,
        peer: &str,
        authorized: bool,
        bytes: &[u8],
    ) -> Result<(), &'static str> {
        if bytes.len() > 512 || self.batch.frames >= MAX_WINDOW {
            return Err("invalid_command");
        }
        if self.batch.frames == 0 {
            self.batch.base = self.offset();
        }
        let offset = self.batch.base + self.batch.bytes.len() as u64;
        self.validate_frame(peer, authorized, bytes, offset)?;
        self.revoke_wifi();
        self.batch.bytes.extend_from_slice(&bytes[4..]);
        self.batch.frames += 1;
        Ok(())
    }

    fn flush_batch(&mut self) {
        if self.batch.frames == 0 {
            return;
        }
        if let Err(e) = self.append(self.batch.base, &self.batch.bytes) {
            self.error = Some(e);
        } else {
            let n = self.batch.bytes.len();
            self.log.record(
                false,
                n,
                self.batch.base + n as u64,
                self.staged.as_ref().unwrap().identity.size,
            );
        }
        self.batch.bytes.clear();
        self.batch.frames = 0;
    }

    pub fn data(&mut self, peer: &str, authorized: bool, bytes: &[u8]) -> bool {
        if self.reject_ble() {
            return false;
        }
        self.listed = None;
        if authorized && self.staged.as_ref().is_some_and(|s| s.peer == peer) {
            self.revoke_wifi();
            self.batch = Batch::default();
        }
        self.retry_offset = false;
        self.error = self.write_data(peer, authorized, bytes).err();
        if self.error.is_none() {
            self.record_frame(false, bytes);
        }
        self.error.is_none()
    }

    fn validate_frame(
        &self,
        peer: &str,
        authorized: bool,
        bytes: &[u8],
        expected: u64,
    ) -> Result<(), &'static str> {
        if !authorized {
            return Err("unauthorized");
        }
        if bytes.len() < 5 {
            return Err("invalid_command");
        }
        let s = self.staged.as_ref().ok_or("incomplete")?;
        if s.peer != peer {
            return Err("busy");
        }
        let offset = u64::from(u32::from_le_bytes(bytes[..4].try_into().unwrap()));
        if offset != expected || offset + (bytes.len() - 4) as u64 > s.identity.size {
            return Err("offset");
        }
        Ok(())
    }

    fn write_data(&self, peer: &str, authorized: bool, bytes: &[u8]) -> Result<(), &'static str> {
        let offset = self.offset();
        self.validate_frame(peer, authorized, bytes, offset)?;
        self.append(offset, &bytes[4..])
    }

    fn append(&self, offset: u64, bytes: &[u8]) -> Result<(), &'static str> {
        if fs2::available_space(&self.root).map_err(|_| "io")? < bytes.len() as u64 + RESERVE {
            return Err("no_space");
        }
        let mut f = OpenOptions::new()
            .append(true)
            .open(self.root.join("staged.part"))
            .map_err(|_| "io")?;
        if f.metadata().map_err(|_| "io")?.len() != offset {
            return Err("offset");
        }
        if f.write_all(bytes).and_then(|()| f.sync_data()).is_err() {
            let _ = f.set_len(offset).and_then(|()| f.sync_data());
            return Err("io");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_only_rejects_both_ble_payload_paths_but_allows_control() {
        let root = tempfile::tempdir().unwrap();
        let mut r = Receiver::open(root.path()).unwrap();
        r.wifi_only = true;
        let begin = json!({"op":"begin","region_id":"test","version":"1","size":20,"sha256":"0".repeat(64)});
        r.control("test", true, format!("{begin}\n").as_bytes());
        let status = r.status();
        assert_eq!(status["wifi_only"], true);
        assert!(status["window"].is_null());
        let frame = [0, 0, 0, 0, 42];
        assert!(!r.data("test", true, &frame));
        assert_eq!(r.status()["error"], "wifi_only");
        r.control("test", true, b"{\"op\":\"status\"}\n");
        r.window_data("test", true, &frame);
        assert_eq!(r.status()["error"], "wifi_only");
        assert_eq!(r.offset(), 0);
        r.control("test", true, b"{\"op\":\"cancel\"}\n");
        assert!(r.status()["error"].is_null());
        assert!(!root.path().join("staged.part").exists());
    }
}
