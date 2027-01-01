//! Preferred one-transfer TLS upload. Only the authenticated BLE control
//! channel can issue a ticket, select a package, resume, or activate a map.
use crate::{package, receiver::Receiver};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

pub struct Endpoint {
    ip: Option<Ipv4Addr>,
    automatic: bool,
    port: u16,
    receiver: Weak<Mutex<Receiver>>,
    busy: Arc<AtomicBool>,
}

#[cfg(target_os = "linux")]
fn wireless_address() -> Option<Ipv4Addr> {
    use nix::{ifaddrs::getifaddrs, net::if_::InterfaceFlags};
    getifaddrs()
        .ok()?
        .filter_map(|interface| {
            let flags = InterfaceFlags::IFF_UP | InterfaceFlags::IFF_RUNNING;
            if !interface.flags.contains(flags) {
                return None;
            }
            let ip = interface.address?.as_sockaddr_in()?.ip();
            let sys = std::path::Path::new("/sys/class/net").join(interface.interface_name);
            (ip.is_private() && (sys.join("phy80211").exists() || sys.join("wireless").is_dir()))
                .then_some(ip)
        })
        .min()
}

#[cfg(not(target_os = "linux"))]
fn wireless_address() -> Option<Ipv4Addr> {
    None
}

/// The stdin simulator must never advertise a real LAN address by default.
pub fn configure(receiver: &Arc<Mutex<Receiver>>, detect_wifi: bool) {
    let strict = std::env::var("MOVENDO_WIFI_ONLY").as_deref() == Ok("1");
    receiver.lock().unwrap().wifi_only = strict;
    eprintln!(
        "[maps] Bluetooth payloads {}",
        if strict {
            "disabled (Wi-Fi only)"
        } else {
            "allowed"
        }
    );
    let value = std::env::var("MOVENDO_WIFI_ADDR")
        .unwrap_or_else(|_| if detect_wifi { "auto" } else { "off" }.into());
    let automatic = value == "auto" && detect_wifi;
    let ip = match value.as_str() {
        "off" => {
            eprintln!("[maps] Wi-Fi disabled");
            return;
        }
        "auto" if automatic => wireless_address(),
        _ => match value.parse::<Ipv4Addr>() {
            Ok(ip) if ip.is_private() || ip.is_loopback() => Some(ip),
            _ => {
                eprintln!("[maps] Invalid MOVENDO_WIFI_ADDR, Wi-Fi disabled");
                return;
            }
        },
    };
    let Ok(port) = std::env::var("MOVENDO_WIFI_PORT")
        .unwrap_or_else(|_| if detect_wifi { "47281" } else { "0" }.into())
        .parse::<u16>()
    else {
        eprintln!("[maps] Wi-Fi disabled: invalid MOVENDO_WIFI_PORT");
        return;
    };
    eprintln!("[maps] Wi-Fi preferred, address={ip:?}, port={port}, automatic={automatic}");
    receiver.lock().unwrap().wifi = Some(Endpoint {
        port,
        ip,
        automatic,
        receiver: Arc::downgrade(receiver),
        busy: Arc::new(AtomicBool::new(false)),
    });
}

impl Endpoint {
    pub(crate) fn refresh(&mut self) {
        if self.automatic {
            self.ip = wireless_address();
        }
    }

    pub(crate) fn available(&self) -> bool {
        self.ip.is_some()
    }

    pub fn offer(&self, peer: String, ticket: Uuid) -> io::Result<Value> {
        if self.busy.load(Ordering::Acquire) {
            return Err(io::Error::other("Wi-Fi busy"));
        }
        let ip = self.ip.ok_or(io::ErrorKind::AddrNotAvailable)?;
        let cert =
            rcgen::generate_simple_self_signed(vec![ip.to_string()]).map_err(io::Error::other)?;
        let der = cert.cert.der().clone();
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
        // Use the same explicit TLS provider as the Android client.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(io::Error::other)?
            .with_no_client_auth()
            .with_single_cert(vec![der.clone()], key.into())
            .map_err(io::Error::other)?;
        let listener = TcpListener::bind((ip, self.port))?;
        listener.set_nonblocking(true)?;
        eprintln!(
            "[maps] Wi-Fi listening on {} for 10s",
            listener.local_addr()?
        );
        let offer =
            json!({"address":listener.local_addr()?.to_string(),"sha256":package::hash(&der)});
        let receiver = self.receiver.clone();
        let busy = self.busy.clone();
        busy.store(true, Ordering::Release);
        std::thread::Builder::new()
            .name("map-tls".into())
            .spawn(move || {
                let start = Instant::now();
                loop {
                    // A BLE retry, cancellation or disconnect revokes this listener.
                    if !receiver
                        .upgrade()
                        .is_some_and(|r| r.lock().unwrap().accepts_ticket(ticket))
                    {
                        eprintln!("[maps] Wi-Fi offer revoked");
                        break;
                    }
                    if start.elapsed() >= Duration::from_secs(10) {
                        eprintln!("[maps] Wi-Fi timeout: no incoming TCP connection");
                        break;
                    }
                    match listener.accept() {
                        Ok((socket, _)) => {
                            drop(listener);
                            eprintln!(
                                "[maps] Wi-Fi TCP accepted after {:.3}s",
                                start.elapsed().as_secs_f64()
                            );
                            if let Err(e) = upload(socket, config, &der, receiver, &peer, ticket) {
                                eprintln!("[maps] Wi-Fi session ended: {e}");
                            }
                            break;
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(20))
                        }
                        Err(e) => {
                            eprintln!("[maps] Wi-Fi accept failed: {e}");
                            break;
                        }
                    }
                }
                busy.store(false, Ordering::Release);
            })
            .inspect_err(|_| self.busy.store(false, Ordering::Release))?;
        Ok(offer)
    }
}

fn upload(
    mut socket: TcpStream,
    config: rustls::ServerConfig,
    cert: &[u8],
    receiver: Weak<Mutex<Receiver>>,
    peer: &str,
    ticket: Uuid,
) -> io::Result<()> {
    let timeout = Some(Duration::from_secs(5));
    socket.set_read_timeout(timeout)?;
    socket.set_write_timeout(timeout)?;
    socket.set_nodelay(true)?;
    // Public certificate only. Connect verifies its BLE-provided digest before TLS.
    socket.write_all(&(cert.len() as u16).to_be_bytes())?;
    socket.write_all(cert)?;
    let conn = rustls::ServerConnection::new(Arc::new(config)).map_err(io::Error::other)?;
    let mut tls = rustls::StreamOwned::new(conn, socket);
    let mut auth = [0; 16];
    tls.read_exact(&mut auth).map_err(|e| {
        io::Error::other(format!("TLS handshake or authorization read failed: {e}"))
    })?;
    if auth != *ticket.as_bytes() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    eprintln!("[maps] Wi-Fi TLS and transfer ticket verified");
    let mut frame = vec![0; 65540];
    loop {
        let mut size = [0; 4];
        tls.read_exact(&mut size)?;
        let n = u32::from_be_bytes(size) as usize;
        if n == 0 {
            return Ok(());
        }
        if !(5..=frame.len()).contains(&n) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        tls.read_exact(&mut frame[..n])?;
        let receiver = receiver.upgrade().ok_or(io::ErrorKind::NotConnected)?;
        if !receiver
            .lock()
            .unwrap()
            .wifi_frame(peer, ticket, &frame[..n])
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let end = u32::from_le_bytes(frame[..4].try_into().unwrap()) + n as u32 - 4;
        tls.write_all(&end.to_be_bytes())?;
        tls.flush()?;
    }
}
