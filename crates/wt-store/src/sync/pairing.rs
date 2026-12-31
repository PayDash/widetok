//! Short-lived LAN invitations. Discovery announces an address only. SPAKE2
//! authenticates the typed code before the existing vault invitation is shared.
use super::{SyncConfig, SyncRole, connect_code, local_hub_urls, random_bytes};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const PORT: u16 = 47820;
const DISCOVER: &[u8] = b"Widetok LAN pair v1";
const LIFETIME: Duration = Duration::from_secs(300);
const TIMEOUT: Duration = Duration::from_secs(2);
const MAX_ATTEMPTS: usize = 5;
const MAX_PACKET: usize = 4096;
const BAD_CODE: &str = "Check the eight digits or request a new code on the other computer.";
const NO_HOST: &str = "No pairing computer found. Keep the code visible on the other computer, connect both to the same network and allow Widetok through the local firewall.";

pub fn short_code(input: &str) -> Option<String> {
    let code: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    (code.len() == 8 && code.bytes().all(|b| b.is_ascii_digit())).then_some(code)
}

/// An invitation exists only while the host is actively pairing.
pub struct Invitation {
    pub code: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<bool>>,
}

impl Drop for Invitation {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Invitation {
    pub fn result(&mut self) -> Option<bool> {
        if !self.thread.as_ref()?.is_finished() {
            return None;
        }
        Some(self.thread.take()?.join().unwrap_or(false))
    }

    pub fn start(cfg: &SyncConfig) -> Result<Self, String> {
        if cfg.role != SyncRole::Host {
            return Err("Open pairing on the computer hosting this vault.".into());
        }
        if local_hub_urls(cfg.port).is_empty() {
            return Err("Connect to Wi-Fi or Ethernet and choose Pair a computer again.".into());
        }
        let secret = connect_code(cfg)?;
        let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT))
            .map_err(|e| format!("Could not open local pairing on UDP port {PORT}: {e}"))?;
        Self::listen(udp, secret)
    }

    fn listen(udp: UdpSocket, secret: String) -> Result<Self, String> {
        let tcp = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(|e| e.to_string())?;
        let port = tcp.local_addr().map_err(|e| e.to_string())?.port();
        udp.set_nonblocking(true).map_err(|e| e.to_string())?;
        tcp.set_nonblocking(true).map_err(|e| e.to_string())?;
        let random = u64::from_le_bytes(random_bytes(8)?.try_into().unwrap());
        let code = format!("{:08}", random % 100_000_000);
        let password = code.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let thread = thread::Builder::new()
            .name("widetok-pair".into())
            .spawn(move || {
                let expiry = Instant::now() + LIFETIME;
                let mut attempts = 0;
                let mut packet = [0; 64];
                while !cancelled.load(Ordering::Acquire)
                    && Instant::now() < expiry
                    && attempts < MAX_ATTEMPTS
                {
                    if let Ok((len, addr)) = udp.recv_from(&mut packet)
                        && local(addr)
                        && &packet[..len] == DISCOVER
                    {
                        let _ = udp.send_to(&port.to_be_bytes(), addr);
                    }
                    if let Ok((mut stream, addr)) = tcp.accept()
                        && local(addr)
                    {
                        attempts += 1;
                        if serve(&mut stream, &password, &secret, &cancelled, expiry).is_ok() {
                            return true;
                        }
                    }
                    thread::sleep(Duration::from_millis(30));
                }
                false
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            code,
            stop,
            thread: Some(thread),
        })
    }
}

fn local(addr: SocketAddr) -> bool {
    matches!(addr, SocketAddr::V4(v4) if v4.ip().is_private() || v4.ip().is_link_local() || v4.ip().is_loopback())
}

pub(super) fn join(code: &str) -> Result<String, String> {
    let mut targets = vec![SocketAddrV4::new(Ipv4Addr::BROADCAST, PORT)];
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for iface in interfaces {
            if let if_addrs::IfAddr::V4(v4) = iface.addr
                && (v4.ip.is_private() || v4.ip.is_link_local())
                && let Some(ip) = v4.broadcast
            {
                targets.push(SocketAddrV4::new(ip, PORT));
            }
        }
    }
    discover(code, &targets)
}

fn discover(code: &str, targets: &[SocketAddrV4]) -> Result<String, String> {
    let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(|e| e.to_string())?;
    udp.set_broadcast(true).map_err(|e| e.to_string())?;
    udp.set_read_timeout(Some(Duration::from_millis(400)))
        .map_err(|e| e.to_string())?;
    let mut tried = Vec::new();
    let mut response = [0; 3];
    for _ in 0..3 {
        for target in targets {
            let _ = udp.send_to(DISCOVER, target);
        }
        let deadline = Instant::now() + Duration::from_millis(400);
        while Instant::now() < deadline {
            let Ok((len, mut addr)) = udp.recv_from(&mut response) else {
                break;
            };
            if len != 2 || !local(addr) {
                continue;
            }
            addr.set_port(u16::from_be_bytes([response[0], response[1]]));
            if addr.port() == 0 || tried.contains(&addr) {
                continue;
            }
            tried.push(addr);
            if let Ok(mut stream) = TcpStream::connect_timeout(&addr, TIMEOUT)
                && let Ok(secret) = receive(&mut stream, code)
            {
                return Ok(secret);
            }
            if tried.len() >= MAX_ATTEMPTS {
                return Err(BAD_CODE.into());
            }
        }
    }
    Err(if tried.is_empty() { NO_HOST } else { BAD_CODE }.into())
}

fn write_packet(stream: &mut TcpStream, data: &[u8]) -> io::Result<()> {
    if data.len() > MAX_PACKET {
        return Err(io::ErrorKind::InvalidData.into());
    }
    stream.write_all(&(data.len() as u16).to_be_bytes())?;
    stream.write_all(data)
}

fn read_packet(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut header = [0; 2];
    stream.read_exact(&mut header)?;
    let size = u16::from_be_bytes(header) as usize;
    if size > MAX_PACKET {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; size];
    stream.read_exact(&mut data)?;
    Ok(data)
}

fn exchange(stream: &mut TcpStream, code: &str, host: bool) -> io::Result<XChaCha20Poly1305> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let password = Password::new(code.as_bytes());
    let a = Identity::new(b"Widetok LAN host v1");
    let b = Identity::new(b"Widetok LAN client v1");
    let (session, message) = if host {
        Spake2::<Ed25519Group>::start_a(&password, &a, &b)
    } else {
        Spake2::<Ed25519Group>::start_b(&password, &a, &b)
    };
    write_packet(stream, &message)?;
    let key = session
        .finish(&read_packet(stream)?)
        .map_err(|_| io::ErrorKind::InvalidData)?;
    XChaCha20Poly1305::new_from_slice(&key).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn send_encrypted(
    stream: &mut TcpStream,
    cipher: &XChaCha20Poly1305,
    aad: &[u8],
    msg: &[u8],
) -> io::Result<()> {
    let mut packet = random_bytes(24).map_err(io::Error::other)?;
    let encrypted = cipher
        .encrypt(XNonce::from_slice(&packet), Payload { msg, aad })
        .map_err(|_| io::ErrorKind::InvalidData)?;
    packet.extend_from_slice(&encrypted);
    write_packet(stream, &packet)
}

fn read_encrypted(
    stream: &mut TcpStream,
    cipher: &XChaCha20Poly1305,
    aad: &[u8],
) -> io::Result<Vec<u8>> {
    let packet = read_packet(stream)?;
    let (nonce, msg) = packet
        .split_at_checked(24)
        .ok_or(io::ErrorKind::InvalidData)?;
    cipher
        .decrypt(XNonce::from_slice(nonce), Payload { msg, aad })
        .map_err(|_| io::ErrorKind::PermissionDenied.into())
}

fn serve(
    stream: &mut TcpStream,
    code: &str,
    secret: &str,
    stop: &AtomicBool,
    expiry: Instant,
) -> io::Result<()> {
    let cipher = exchange(stream, code, true)?;
    if read_encrypted(stream, &cipher, b"client")? != b"join"
        || stop.load(Ordering::Acquire)
        || Instant::now() >= expiry
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    send_encrypted(stream, &cipher, b"host", secret.as_bytes())
}

fn receive(stream: &mut TcpStream, code: &str) -> io::Result<String> {
    let cipher = exchange(stream, code, false)?;
    send_encrypted(stream, &cipher, b"client", b"join")?;
    String::from_utf8(read_encrypted(stream, &cipher, b"host")?)
        .map_err(|_| io::ErrorKind::InvalidData.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invitation_accepts_one_correct_code_over_local_sockets() {
        let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let SocketAddr::V4(target) = udp.local_addr().unwrap() else {
            unreachable!()
        };
        let invitation = Invitation::listen(udp, "test vault".into()).unwrap();
        let wrong = if invitation.code == "00000000" {
            "11111111"
        } else {
            "00000000"
        };
        assert!(discover(wrong, &[target]).is_err());
        assert_eq!(discover(&invitation.code, &[target]).unwrap(), "test vault");
        assert!(discover(&invitation.code, &[target]).is_err());
    }

    #[test]
    fn code_keeps_leading_zeroes_and_accepts_grouped_digits() {
        assert_eq!(short_code("0123 4567").as_deref(), Some("01234567"));
        assert_eq!(short_code("0123-4567").as_deref(), Some("01234567"));
        assert_eq!(short_code("WTV2"), None);
    }
}
