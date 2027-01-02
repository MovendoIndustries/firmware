//! Linux peripheral. The legacy greeting stays public; maps require an
//! authenticated Secure Connections link and QR authorization.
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
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

const SERVICE: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c01);
const HELLO: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c02);
const CONTROL: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c03);
const DATA: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c04);
const STATUS: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c05);

const WINDOW_DATA: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c06);

const PAIR: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c07);
const FINISH: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c08);

// Truncate to fit a single ATT write even at the minimum MTU.
fn pairing_tag(secret: Uuid, label: &[u8]) -> [u8; 16] {
    use ring::hmac;
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    hmac::sign(&key, label).as_ref()[..16].try_into().unwrap()
}

#[derive(PartialEq)]
enum Stage {
    Scanning,
    Scanned,
    Bonding,
    Verified,
}

struct Challenge {
    peer: Address,
    secret: Uuid,
    expires: Instant,
    stage: Stage,
}

type Pending = Arc<Mutex<Option<Challenge>>>;

impl Challenge {
    fn new(peer: Address) -> Self {
        Self {
            peer,
            secret: Uuid::new_v4(),
            expires: Instant::now() + Duration::from_secs(60),
            stage: Stage::Scanning,
        }
    }

    fn accepts(&self, peer: Address) -> bool {
        self.peer == peer && Instant::now() < self.expires
    }

    fn scan(&mut self, peer: Address, proof: &[u8]) -> bool {
        if !self.accepts(peer)
            || self.stage != Stage::Scanning
            || proof != pairing_tag(self.secret, b"scan")
        {
            return false;
        }
        self.stage = Stage::Scanned;
        self.expires = Instant::now() + Duration::from_secs(60);
        true
    }

    fn confirm(&mut self, peer: Address) -> bool {
        if !self.accepts(peer) || self.stage != Stage::Scanned {
            return false;
        }
        self.stage = Stage::Bonding;
        true
    }

    fn device_proof(&mut self, peer: Address) -> Result<Vec<u8>, ReqError> {
        // A previously bonded phone may skip the agent callback.
        if !self.accepts(peer) || self.stage == Stage::Scanning {
            return Err(ReqError::NotAuthorized);
        }
        self.stage = Stage::Verified;
        Ok(pairing_tag(self.secret, b"device").to_vec())
    }

    fn finish(&self, peer: Address, bytes: &[u8]) -> bool {
        self.accepts(peer)
            && self.stage == Stage::Verified
            && bytes == pairing_tag(self.secret, b"finish")
    }
}

pub(super) fn qr_image(secret: Uuid) -> slint::Image {
    let payload = format!("MOVENDO:1:{:X}", secret.simple());
    let code = qrcode::QrCode::new(payload).expect("fixed QR payload fits");
    let width = code.width();
    // Four modules of white quiet zone on each side, integer pixel scale.
    let scale = 222 / (width + 8);
    let side = (width + 8) * scale;
    let mut buffer = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(side as u32, side as u32);
    for (i, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
        let x = i % side / scale;
        let y = i / side / scale;
        let dark = (4..width + 4).contains(&x)
            && (4..width + 4).contains(&y)
            && code[(x - 4, y - 4)] == qrcode::Color::Dark;
        *pixel = if dark { [0, 0, 0] } else { [255, 255, 255] }.into();
    }
    slint::Image::from_rgb8(buffer)
}

fn dismiss(ui: &slint::Weak<crate::AppWindow>) {
    let _ = ui.upgrade_in_event_loop(|ui| ui.set_pairing_qr(Default::default()));
}

fn pairing_characteristics(
    ui: slint::Weak<crate::AppWindow>,
    pending: Pending,
    peers: mpsc::Sender<Address>,
    session: Session,
    root: PathBuf,
) -> [Characteristic; 2] {
    let slot = pending.clone();
    let pair = Characteristic {
        uuid: PAIR,
        write: Some(CharacteristicWrite {
            write: true,
            method: CharacteristicWriteMethod::Fun(Box::new(move |bytes, req| {
                let ui = ui.clone();
                let slot = slot.clone();
                let peers = peers.clone();
                async move {
                    validate_write(
                        req.op_type,
                        req.offset,
                        req.prepare_authorize,
                        req.mtu,
                        bytes.len(),
                    )?;
                    let peer = req.device_address;
                    let mut current = slot.lock().unwrap();
                    if bytes == [1] {
                        if current.as_ref().is_some_and(|c| !c.accepts(peer)) {
                            return Err(ReqError::NotAuthorized);
                        }
                        peers.try_send(peer).map_err(|_| ReqError::Failed)?;
                        let challenge = Challenge::new(peer);
                        let secret = challenge.secret;
                        ui.upgrade_in_event_loop(move |ui| ui.set_pairing_qr(qr_image(secret)))
                            .map_err(|_| ReqError::Failed)?;
                        *current = Some(challenge);
                    } else if bytes == [0] && current.as_ref().is_some_and(|c| c.peer == peer) {
                        *current = None;
                        dismiss(&ui);
                    } else if current.as_mut().is_some_and(|c| c.scan(peer, &bytes)) {
                        dismiss(&ui);
                    } else {
                        return Err(ReqError::NotAuthorized);
                    }
                    Ok(())
                }
                .boxed()
            })),
            ..Default::default()
        }),
        ..Default::default()
    };
    let slot = pending.clone();
    let finish = Characteristic {
        uuid: FINISH,
        read: Some(CharacteristicRead {
            read: true,
            encrypt_read: true,
            encrypt_authenticated_read: true,
            secure_read: true,
            fun: Box::new(move |req| {
                let slot = slot.clone();
                async move {
                    if req.offset != 0 {
                        return Err(ReqError::InvalidOffset);
                    }
                    slot.lock()
                        .unwrap()
                        .as_mut()
                        .ok_or(ReqError::NotAuthorized)?
                        .device_proof(req.device_address)
                }
                .boxed()
            }),
            ..Default::default()
        }),
        write: Some(CharacteristicWrite {
            write: true,
            encrypt_write: true,
            encrypt_authenticated_write: true,
            secure_write: true,
            method: CharacteristicWriteMethod::Fun(Box::new(move |bytes, req| {
                let session = session.clone();
                let root = root.clone();
                let pending = pending.clone();
                async move {
                    validate_write(
                        req.op_type,
                        req.offset,
                        req.prepare_authorize,
                        req.mtu,
                        bytes.len(),
                    )?;
                    let peer = req.device_address;
                    if !bonded(&session, &req.adapter_name, peer).await {
                        return Err(ReqError::NotAuthorized);
                    }
                    let mut current = pending.lock().unwrap();
                    if !current.as_ref().is_some_and(|c| c.finish(peer, &bytes)) {
                        return Err(ReqError::NotAuthorized);
                    }
                    *current = None;
                    remember_peer(&root, peer).map_err(|_| ReqError::Failed)
                }
                .boxed()
            })),
            ..Default::default()
        }),
        ..Default::default()
    };
    [pair, finish]
}

fn remember_peer(root: &std::path::Path, address: Address) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(root)?;
    let path = root.join("confirmed-peers");
    if path.exists() {
        let peers = std::fs::read_to_string(&path)?;
        if peers.lines().any(|line| line == address.to_string()) {
            return Ok(());
        }
        if peers.len() + 18 > 65536 {
            return Err(std::io::Error::other("confirmed peer limit reached"));
        }
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{address}")?;
    file.sync_all()?;
    std::fs::File::open(root)?.sync_all()
}

fn agent(adapter: String, pending: Pending) -> bluer::agent::Agent {
    bluer::agent::Agent {
        request_default: true,
        request_confirmation: Some(Box::new(move |request| {
            let allowed = request.adapter == adapter
                && pending
                    .lock()
                    .unwrap()
                    .as_mut()
                    .is_some_and(|c| c.confirm(request.device));
            async move {
                allowed
                    .then_some(())
                    .ok_or(bluer::agent::ReqError::Rejected)
            }
            .boxed()
        })),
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
    bonded(session, adapter, address).await
}

async fn bonded(session: &Session, adapter: &str, address: Address) -> bool {
    let Ok(adapter) = session.adapter(adapter) else {
        return false;
    };
    let Ok(device) = adapter.device(address) else {
        return false;
    };
    device.is_paired().await.unwrap_or(false)
}

fn validate_write(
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
                        validate_write(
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
                            let bytes = serde_json::to_vec(&receiver.lock().unwrap().status())
                                .map_err(|_| ReqError::Failed)?;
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

async fn serve(ui: slint::Weak<crate::AppWindow>, root: PathBuf) -> bluer::Result<()> {
    let pending: Pending = Arc::new(Mutex::new(None));
    let session = Session::new().await?;
    let adapter = session.default_adapter().await?;
    let (tx, mut rx) = mpsc::channel(128);
    let agent_handle = match session
        .register_agent(agent(adapter.name().to_owned(), pending.clone()))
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
    let mut extra = if agent_handle.is_some() {
        receiver
            .as_ref()
            .map(|r| map_characteristics(session.clone(), r.clone(), tx.clone(), root.clone()))
            .unwrap_or_default()
    } else {
        vec![]
    };
    if !extra.is_empty() {
        extra.extend(pairing_characteristics(
            ui.clone(),
            pending.clone(),
            tx.clone(),
            session.clone(),
            root,
        ));
    }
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
    let mut timer = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = timer.tick() => {
                let mut slot = pending.lock().unwrap();
                if slot.as_ref().is_some_and(|c| Instant::now() >= c.expires) {
                    *slot = None;
                    dismiss(&ui);
                }
                continue;
            }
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
                let mut slot = pending.lock().unwrap();
                if slot.as_ref().is_some_and(|c| c.peer == address) {
                    *slot = None;
                    dismiss(&ui);
                }
                connected.remove(&address);
                if let Some(r)=&receiver {r.lock().unwrap().disconnect(&address.to_string());}
            }
        }
        let active = !connected.is_empty();
        let _ = ui.upgrade_in_event_loop(move |ui| ui.set_companion_connected(active));
    }
}

pub fn start(ui: slint::Weak<crate::AppWindow>, root: PathBuf) {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        if let Err(err) = runtime.block_on(serve(ui.clone(), root)) {
            dismiss(&ui);
            eprintln!("Bluetooth unavailable: {err}. Check BlueZ and adapter power.");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn qr_wire_vectors() {
        let secret = Uuid::from_u128(0x00112233445546778899aabbccddeeff);
        for (label, expected) in [
            ("scan", 0xe58a55969a4ce444c3aca45a2c5f3a77_u128),
            ("device", 0xa808f06e3a169599abeb2d2e4853bc4b),
            ("finish", 0xd6dd312c99114fd0440fa3459d1e6bb8),
        ] {
            assert_eq!(
                pairing_tag(secret, label.as_bytes()),
                expected.to_be_bytes()
            );
        }
    }

    #[test]
    fn qr_requires_the_same_peer_and_one_scan_before_agent_confirmation() {
        let peer = Address([1; 6]);
        let other = Address([2; 6]);
        let mut c = Challenge::new(peer);
        let secret = c.secret;
        let proof = &pairing_tag(secret, b"scan");
        let finish = &pairing_tag(secret, b"finish");
        assert!(c.device_proof(peer).is_err());
        assert!(!c.confirm(peer));
        assert!(!c.finish(peer, finish));
        assert!(!c.scan(peer, b"123456"));
        assert!(!c.scan(peer, &[0; 16]));
        assert!(!c.scan(other, proof));
        assert!(c.scan(peer, proof));
        assert!(!c.scan(peer, proof));
        assert!(!c.confirm(other));
        assert!(c.confirm(peer));
        assert!(!c.confirm(peer));
        assert!(!c.finish(peer, finish));
        assert!(c.device_proof(other).is_err());
        assert_eq!(
            c.device_proof(peer).unwrap(),
            pairing_tag(secret, b"device")
        );
        assert!(!c.finish(other, finish));
        assert!(!c.finish(peer, proof));
        assert!(c.finish(peer, finish));
        assert!(!Challenge::new(peer).scan(peer, proof));
    }

    #[test]
    fn expiry_applies_before_scan_and_during_bonding() {
        let peer = Address([1; 6]);
        let mut c = Challenge::new(peer);
        let digest = pairing_tag(c.secret, b"scan");
        c.expires = Instant::now();
        assert!(!c.scan(peer, &digest));
        c.expires += Duration::from_secs(60);
        assert!(c.scan(peer, &digest));
        c.expires = Instant::now();
        assert!(!c.confirm(peer));
        assert!(c.device_proof(peer).is_err());
        assert!(!c.finish(peer, &pairing_tag(c.secret, b"finish")));
    }

    #[test]
    fn pairing_again_does_not_duplicate_authorization() {
        let root = tempfile::tempdir().unwrap();
        let peer = Address([1; 6]);
        remember_peer(root.path(), peer).unwrap();
        remember_peer(root.path(), peer).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.path().join("confirmed-peers")).unwrap(),
            format!("{peer}\n")
        );
    }

    #[test]
    fn map_write_accepts_bluez_missing_type_and_checks_framing() {
        use bluer::gatt::WriteOp;
        assert!(validate_write(WriteOp::default(), 0, false, 517, 16).is_ok());
        assert!(validate_write(WriteOp::Request, 0, false, 517, 512).is_ok());
        assert!(validate_write(WriteOp::Request, 0, false, 517, 513).is_err());
        assert!(validate_write(WriteOp::Request, 0, false, 23, 20).is_ok());
        assert!(validate_write(WriteOp::default(), 0, false, 23, 21).is_err());
        assert!(validate_write(WriteOp::default(), 1, false, 23, 20).is_err());
        assert!(validate_write(WriteOp::default(), 0, true, 23, 20).is_err());
        assert!(validate_write(WriteOp::Reliable, 0, false, 23, 20).is_err());
    }

    #[test]
    fn only_a_complete_v1_greeting_is_acknowledged() {
        assert!(validate(0, b"MOVENDO/1").is_ok());
        assert!(validate(1, b"MOVENDO/1").is_err());
        assert!(validate(0, b"MOVENDO/2").is_err());
        assert!(validate(0, b"").is_err());
    }
}
