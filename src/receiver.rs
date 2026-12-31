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

pub struct Receiver {
    root: PathBuf,
    device_id: String,
    staged: Option<Staged>,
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

    pub fn status(&self) -> Value {
        let mut s = json!({"schema":1,"device_id":self.device_id,
            "free_bytes":fs2::available_space(&self.root).unwrap_or(0),
            "state": if self.error.is_some() {"error"} else if self.staged.is_some() {"receiving"} else {self.state},
            "offset":self.offset(),"error":self.error});
        if let Some(entry) = &self.listed {
            s["installed"] = entry.clone();
        } else if let Some(staged) = &self.staged {
            s["transfer"] = json!(staged.identity);
        }
        s
    }

    pub fn disconnect(&mut self, peer: &str) {
        self.fragments.remove(peer);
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
                fs::remove_file(self.root.join("staged.json")).map_err(|_| "io")?;
                File::open(&self.root)
                    .and_then(|f| f.sync_all())
                    .map_err(|_| "io")?;
                Ok(())
            }
            _ => Err("invalid_command"),
        }
    }

    pub fn data(&mut self, peer: &str, authorized: bool, bytes: &[u8]) {
        self.listed = None;
        self.error = self.write_data(peer, authorized, bytes).err();
    }

    fn write_data(
        &mut self,
        peer: &str,
        authorized: bool,
        bytes: &[u8],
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
        if offset != self.offset() {
            return Err("offset");
        }
        if offset + (bytes.len() - 4) as u64 > s.identity.size {
            return Err("offset");
        }
        if fs2::available_space(&self.root).map_err(|_| "io")? < (bytes.len() - 4) as u64 + RESERVE
        {
            return Err("no_space");
        }
        let mut f = OpenOptions::new()
            .append(true)
            .open(self.root.join("staged.part"))
            .map_err(|_| "io")?;
        f.write_all(&bytes[4..])
            .and_then(|()| f.sync_data())
            .map_err(|_| "io")
    }
}
