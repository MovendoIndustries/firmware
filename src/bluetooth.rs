//! Linux peripheral for the Energia 1 demo. A successful ATT write response
//! acknowledges the greeting. No pairing or access to ride data is required.
use bluer::{
    Address, DeviceEvent, DeviceProperty, Session, Uuid,
    adv::Advertisement,
    gatt::local::{
        Application, Characteristic, CharacteristicWrite, CharacteristicWriteMethod, ReqError,
        Service,
    },
};
use futures::{FutureExt, StreamExt};
use tokio::sync::mpsc;

const SERVICE: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c01);
const HELLO: Uuid = Uuid::from_u128(0x84a4c380_0a88_47ad_85a5_da02ce0b1c02);

fn validate(offset: u16, bytes: &[u8]) -> Result<(), ReqError> {
    if offset != 0 {
        return Err(ReqError::InvalidOffset);
    }
    if bytes != b"MOVENDO/1" {
        return Err(ReqError::NotSupported);
    }
    Ok(())
}

fn application(peers: mpsc::Sender<Address>) -> Application {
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
    Application {
        services: vec![Service {
            uuid: SERVICE,
            primary: true,
            characteristics: vec![Characteristic {
                uuid: HELLO,
                write: Some(write),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    }
}

async fn serve(ui: slint::Weak<crate::AppWindow>) -> bluer::Result<()> {
    let session = Session::new().await?;
    let adapter = session.default_adapter().await?;
    let (tx, mut rx) = mpsc::channel(8);
    let _service = adapter.serve_gatt_application(application(tx)).await?;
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
                    if let Ok(mut events) = device.events().await {
                        if device.is_connected().await.unwrap_or(false) {
                            while let Some(event) = events.next().await {
                                if matches!(event, DeviceEvent::PropertyChanged(DeviceProperty::Connected(false))) {
                                    break;
                                }
                            }
                        }
                    }
                    let _ = closed.send(address).await;
                });
            }
            Some(address) = disconnects.recv() => { connected.remove(&address); }
        }
        let active = !connected.is_empty();
        let _ = ui.upgrade_in_event_loop(move |ui| ui.set_companion_connected(active));
    }
}

pub fn start(ui: slint::Weak<crate::AppWindow>) {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        if let Err(err) = runtime.block_on(serve(ui)) {
            eprintln!("Bluetooth unavailable: {err}. Check BlueZ and adapter power.");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_complete_v1_greeting_is_acknowledged() {
        assert!(validate(0, b"MOVENDO/1").is_ok());
        assert!(validate(1, b"MOVENDO/1").is_err());
        assert!(validate(0, b"MOVENDO/2").is_err());
        assert!(validate(0, b"").is_err());
    }
}
