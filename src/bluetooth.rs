//! Linux peripheral. The legacy greeting stays public; maps require an
//! authenticated Secure Connections link and local numeric confirmation.
use bluer::{
    Address, DeviceEvent, DeviceProperty, Session, Uuid,
    adv::Advertisement,
    gatt::local::{
        Application, Characteristic, CharacteristicRead, CharacteristicWrite,
        CharacteristicWriteMethod, ReqError, Service,
    },
};
use futures::{FutureExt, StreamExt};
use movendo_firmware::receiver::Receiver;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

const SERVICE: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c01);
const HELLO: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c02);
const CONTROL: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c03);
const DATA: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c04);
const STATUS: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c05);

const WINDOW_DATA: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c06);

type Pending = Arc<Mutex<Option<(u64, oneshot::Sender<bool>)>>>;

struct PairPrompt {
    ui: slint::Weak<crate::AppWindow>,
    pending: Pending,
    generation: Arc<AtomicU64>,
    id: u64,
}
impl Drop for PairPrompt {
    fn drop(&mut self) {
        if self
            .pending
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(id, _)| *id == self.id)
        {
            self.pending.lock().unwrap().take();
        }
        let generation = self.generation.clone();
        let id = self.id;
        let _ = self.ui.upgrade_in_event_loop(move |ui| {
            if generation.load(Ordering::SeqCst) == id {
                ui.set_pairing_code("".into());
            }
        });
    }
}

fn remember_peer(root: &std::path::Path, address: Address) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(root)?;
    let path = root.join("confirmed-peers");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 65536) {
        return Err(std::io::Error::other("confirmed peer limit reached"));
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{address}")?;
    file.sync_all()?;
    std::fs::File::open(root)?.sync_all()
}

fn agent(
    ui: slint::Weak<crate::AppWindow>,
    pending: Pending,
    root: PathBuf,
) -> bluer::agent::Agent {
    let generation = Arc::new(AtomicU64::new(0));
    bluer::agent::Agent {
        request_default: true,
        request_confirmation: Some(Box::new(move |request| {
            let ui = ui.clone();
            let pending = pending.clone();
            let generation = generation.clone();
            let root = root.clone();
            async move {
                let address = request.device;
                let (tx, rx) = oneshot::channel();
                let id = {
                    let mut slot = pending.lock().unwrap();
                    if slot.is_some() {
                        return Err(bluer::agent::ReqError::Rejected);
                    }
                    let id = generation.fetch_add(1, Ordering::SeqCst) + 1;
                    *slot = Some((id, tx));
                    id
                };
                let _prompt = PairPrompt {
                    ui: ui.clone(),
                    pending,
                    generation,
                    id,
                };
                ui.upgrade_in_event_loop(move |ui| {
                    ui.set_pairing_code(format!("{:06}", request.passkey).into());
                    ui.set_pairing_peer(request.device.to_string().into());
                })
                .map_err(|_| bluer::agent::ReqError::Rejected)?;
                match tokio::time::timeout(Duration::from_secs(60), rx).await {
                    Ok(Ok(true)) => {
                        remember_peer(&root, address).map_err(|_| bluer::agent::ReqError::Rejected)
                    }
                    _ => Err(bluer::agent::ReqError::Rejected),
                }
            }
            .boxed()
        })),
        // All other pairing methods, including Just Works, are rejected.
        ..Default::default()
    }
}

async fn paired(
    session: &Session,
    adapter: &str,
    address: Address,
    root: &std::path::Path,
) -> bool {
    // Pairings established by another system agent do not authorize map access.
    let Ok(confirmed) = std::fs::read_to_string(root.join("confirmed-peers")) else {
        return false;
    };
    if confirmed.len() > 65536 || !confirmed.lines().any(|line| line == address.to_string()) {
        return false;
    }
    let Ok(adapter) = session.adapter(adapter) else {
        return false;
    };
    let Ok(device) = adapter.device(address) else {
        return false;
    };
    device.is_paired().await.unwrap_or(false)
}

fn validate_map_write(
    op: bluer::gatt::WriteOp,
    offset: u16,
    prepare: bool,
    mtu: u16,
    len: usize,
) -> Result<(), ReqError> {
    if offset != 0 {
        return Err(ReqError::InvalidOffset);
    }
    // BlueZ 5.88 omits "type" from server WriteValue options. bluer 0.17
    // defaults that to Command even for requests. The characteristic
    // selects the mode. Reject identifiable reliable/prepare writes here.
    if op == bluer::gatt::WriteOp::Reliable
        || prepare
        || len > usize::from(mtu.saturating_sub(3).min(512))
    {
        return Err(ReqError::NotSupported);
    }
    Ok(())
}

fn map_characteristics(
    session: Session,
    receiver: Arc<Mutex<Receiver>>,
    peers: mpsc::Sender<Address>,
    root: PathBuf,
) -> Vec<Characteristic> {
    let mut chars = Vec::new();
    // Keep a status read behind preceding commands even when BlueZ pairing
    // queries complete asynchronously. This also serializes offset checks.
    let ordered = Arc::new(tokio::sync::Mutex::new(()));
    for uuid in [CONTROL, DATA, WINDOW_DATA] {
        let ordered = ordered.clone();
        let session = session.clone();
        let receiver = receiver.clone();
        let peers = peers.clone();
        let root = root.clone();
        chars.push(Characteristic {
            uuid,
            write: Some(CharacteristicWrite {
                write: uuid != WINDOW_DATA,
                write_without_response: uuid == WINDOW_DATA,
                encrypt_write: true,
                encrypt_authenticated_write: true,
                secure_write: true,
                method: CharacteristicWriteMethod::Fun(Box::new(move |bytes, request| {
                    let ordered = ordered.clone();
                    let session = session.clone();
                    let receiver = receiver.clone();
                    let peers = peers.clone();
                    let root = root.clone();
                    async move {
                        validate_map_write(
                            request.op_type,
                            request.offset,
                            request.prepare_authorize,
                            request.mtu,
                            bytes.len(),
                        )?;
                        let _guard = ordered.lock().await;
                        if !paired(
                            &session,
                            &request.adapter_name,
                            request.device_address,
                            &root,
                        )
                        .await
                        {
                            return Err(ReqError::NotAuthorized);
                        }
                        peers
                            .try_send(request.device_address)
                            .map_err(|_| ReqError::Failed)?;
                        let mut r = receiver.lock().unwrap();
                        let peer = request.device_address.to_string();
                        if uuid == CONTROL {
                            r.control(&peer, true, &bytes);
                        } else if uuid == WINDOW_DATA {
                            r.window_data(&peer, true, &bytes);
                        } else if !r.data(&peer, true, &bytes) {
                            return Err(ReqError::Failed);
                        }
                        Ok(())
                    }
                    .boxed()
                })),
                ..Default::default()
            }),
            ..Default::default()
        });
    }
    // Snapshot at offset zero keeps an ATT long read internally consistent.
    let snapshots = Arc::new(Mutex::new(HashMap::<Address, Vec<u8>>::new()));
    // Append the optional characteristic after the original handles.
    chars.insert(
        2,
        Characteristic {
            uuid: STATUS,
            read: Some(CharacteristicRead {
                read: true,
                encrypt_read: true,
                encrypt_authenticated_read: true,
                secure_read: true,
                fun: Box::new(move |request| {
                    let session = session.clone();
                    let receiver = receiver.clone();
                    let ordered = ordered.clone();
                    let snapshots = snapshots.clone();
                    let peers = peers.clone();
                    let root = root.clone();
                    async move {
                        let _guard = ordered.lock().await;
                        if !paired(
                            &session,
                            &request.adapter_name,
                            request.device_address,
                            &root,
                        )
                        .await
                        {
                            return Err(ReqError::NotAuthorized);
                        }
                        peers
                            .try_send(request.device_address)
                            .map_err(|_| ReqError::Failed)?;
                        let mut snapshots = snapshots.lock().unwrap();
                        if request.offset == 0 {
                            if snapshots.len() >= 8
                                && !snapshots.contains_key(&request.device_address)
                            {
                                snapshots.clear();
                            }
                            let mut status = receiver.lock().unwrap().status();
                            GAP.lock().unwrap().annotate(&mut status);
                            let bytes =
                                serde_json::to_vec(&status).map_err(|_| ReqError::Failed)?;
                            if bytes.len() > 512 {
                                return Err(ReqError::Failed);
                            }
                            snapshots.insert(request.device_address, bytes);
                        }
                        let bytes = snapshots
                            .get(&request.device_address)
                            .ok_or(ReqError::InvalidOffset)?;
                        let tail = bytes
                            .get(request.offset as usize..)
                            .ok_or(ReqError::InvalidOffset)?;
                        Ok(
                            tail[..tail.len().min(usize::from(request.mtu.saturating_sub(1)))]
                                .to_vec(),
                        )
                    }
                    .boxed()
                }),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    chars
}

fn validate(offset: u16, bytes: &[u8]) -> Result<(), ReqError> {
    if offset != 0 {
        return Err(ReqError::InvalidOffset);
    }
    if bytes != b"MOVENDO/1" {
        return Err(ReqError::NotSupported);
    }
    Ok(())
}

fn application(peers: mpsc::Sender<Address>, extra: Vec<Characteristic>) -> Application {
    let write = CharacteristicWrite {
        write: true,
        method: CharacteristicWriteMethod::Fun(Box::new(move |bytes, request| {
            let peers = peers.clone();
            async move {
                validate(request.offset, &bytes)?;
                peers
                    .try_send(request.device_address)
                    .map_err(|_| ReqError::Failed)
            }
            .boxed()
        })),
        ..Default::default()
    };
    let mut characteristics = vec![Characteristic {
        uuid: HELLO,
        write: Some(write),
        ..Default::default()
    }];
    characteristics.extend(extra);
    Application {
        services: vec![Service {
            uuid: SERVICE,
            primary: true,
            characteristics,
            ..Default::default()
        }],
        ..Default::default()
    }
}

async fn serve(
    ui: slint::Weak<crate::AppWindow>,
    root: PathBuf,
    pending: Pending,
) -> bluer::Result<()> {
    let session = Session::new().await?;
    let adapter = session.default_adapter().await?;
    let (tx, mut rx) = mpsc::channel(128);
    let agent_handle = match session
        .register_agent(agent(ui.clone(), pending, root.clone()))
        .await
    {
        Ok(a) => Some(a),
        Err(e) => {
            eprintln!("Map pairing unavailable: {e}");
            None
        }
    };
    let receiver = match Receiver::open(&root) {
        Ok(r) => Some(Arc::new(Mutex::new(r))),
        Err(e) => {
            eprintln!("Map storage unavailable: {e}");
            None
        }
    };
    if agent_handle.is_some()
        && let Some(r) = &receiver
    {
        movendo_firmware::wifi::configure(r, true);
    }
    let extra = if agent_handle.is_some() {
        receiver
            .as_ref()
            .map(|r| map_characteristics(session.clone(), r.clone(), tx.clone(), root.clone()))
            .unwrap_or_default()
    } else {
        vec![]
    };
    let _service = adapter
        .serve_gatt_application(application(tx, extra))
        .await?;
    let _advertisement = adapter
        .advertise(Advertisement {
            service_uuids: [SERVICE].into(),
            discoverable: Some(true),
            local_name: Some("Movendo Energia 1".into()),
            ..Default::default()
        })
        .await?;
    eprintln!("Movendo Energia 1 advertising on {}", adapter.name());
    let mut connected = std::collections::HashSet::new();
    let (closed, mut disconnects) = mpsc::channel(8);
    loop {
        tokio::select! {
            Some(address) = rx.recv() => {
                if !connected.insert(address) { continue; }
                let device = adapter.device(address)?;
                let closed = closed.clone();
                tokio::spawn(async move {
                    // Subscribe before checking state to catch an immediate disconnect.
                    if let Ok(mut events) = device.events().await
                        && device.is_connected().await.unwrap_or(false) {
                            while let Some(event) = events.next().await {
                                if matches!(event, DeviceEvent::PropertyChanged(DeviceProperty::Connected(false))) {
                                    break;
                                }
                            }
                        }
                    let _ = closed.send(address).await;
                });
            }
            Some(address) = disconnects.recv() => {
                connected.remove(&address);
                if let Some(r)=&receiver {r.lock().unwrap().disconnect(&address.to_string());}
            }
        }
        let active = !connected.is_empty();
        let _ = ui.upgrade_in_event_loop(move |ui| ui.set_companion_connected(active));
    }
}

pub fn start(ui: slint::Weak<crate::AppWindow>, root: PathBuf) {
    let pending: Pending = Arc::new(Mutex::new(None));
    let callback = pending.clone();
    if let Some(window) = ui.upgrade() {
        window.on_confirm_pairing(move |accepted| {
            if let Some((_, reply)) = callback.lock().unwrap().take() {
                let _ = reply.send(accepted);
            }
        });
    }
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        if let Err(err) = runtime.block_on(serve(ui, root, pending)) {
            eprintln!("Bluetooth unavailable: {err}. Check BlueZ and adapter power.");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn map_write_accepts_bluez_missing_type_and_checks_framing() {
        use bluer::gatt::WriteOp;
        assert!(validate_map_write(WriteOp::default(), 0, false, 517, 16).is_ok());
        assert!(validate_map_write(WriteOp::Request, 0, false, 517, 512).is_ok());
        assert!(validate_map_write(WriteOp::Request, 0, false, 517, 513).is_err());
        assert!(validate_map_write(WriteOp::Request, 0, false, 23, 20).is_ok());
        assert!(validate_map_write(WriteOp::default(), 0, false, 23, 21).is_err());
        assert!(validate_map_write(WriteOp::default(), 1, false, 23, 20).is_err());
        assert!(validate_map_write(WriteOp::default(), 0, true, 23, 20).is_err());
        assert!(validate_map_write(WriteOp::Reliable, 0, false, 23, 20).is_err());
    }

    #[test]
    fn only_a_complete_v1_greeting_is_acknowledged() {
        assert!(validate(0, b"MOVENDO/1").is_ok());
        assert!(validate(1, b"MOVENDO/1").is_err());
        assert!(validate(0, b"MOVENDO/2").is_err());
        assert!(validate(0, b"").is_err());
    }
}

// Keep only one rounded coverage gap in volatile memory. Never add it to
// public characteristics or to the receiver journal.
#[derive(Default)]
struct Gap(Option<(std::time::Instant, [i32; 2])>);
static GAP: Mutex<Gap> = Mutex::new(Gap(None));

pub fn missing(fix: movendo_firmware::navigation::Fix) {
    GAP.lock().unwrap().0 = Some((
        std::time::Instant::now(),
        [
            (fix.lon * 100.).round() as i32,
            (fix.lat * 100.).round() as i32,
        ],
    ));
}

impl Gap {
    fn annotate(&self, status: &mut serde_json::Value) {
        if status.get("installed").is_some_and(|v| v.is_null())
            && status["error"].is_null()
            && let Some((at, cell)) = self.0
            && at.elapsed().as_secs() < 86400
        {
            status["gap_e2"] = serde_json::json!(cell);
        }
    }
}

#[test]
fn gap_only_on_terminal_inventory_page() {
    use serde_json::json;
    let mut gap = Gap(Some((std::time::Instant::now(), [512, 5209])));
    for mut status in [
        json!({}),
        json!({"installed":{}}),
        json!({"installed":null,"error":"unauthorized"}),
    ] {
        gap.annotate(&mut status);
        assert!(status.get("gap_e2").is_none());
    }
    let mut s = json!({"installed":null});
    gap.annotate(&mut s);
    assert_eq!(s["gap_e2"], json!([512, 5209]));
    gap.0.as_mut().unwrap().0 -= std::time::Duration::from_secs(86401);
    let mut s = json!({"installed":null});
    gap.annotate(&mut s);
    assert!(s.get("gap_e2").is_none());
}
