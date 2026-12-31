//! Nginx terminates TLS. One bounded invitation and answer per rendezvous.
//! The only durable record is an installation-key digest and its device number.
mod registry;
use anyhow::{Result, bail, ensure};
use std::{
    collections::HashMap,
    net::{TcpListener, TcpStream, UdpSocket},
    sync::{
        Arc, Mutex,
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket, protocol::WebSocketConfig};

struct Invite {
    offer: Message,
    reply: SyncSender<Message>,
}
type RoomKey = (u32, [u8; 32]);
struct Registration {
    tx: SyncSender<Invite>,
    // Encrypted by the paired endpoint, never indexed by public ID.
    hint: Vec<u8>,
}
#[derive(Default)]
struct Directory {
    registry: Mutex<registry::Registry>,
    online: Mutex<HashMap<RoomKey, Registration>>,
}
type Rooms = Arc<Directory>;
type Socket = WebSocket<TcpStream>;
const WAIT: Duration = Duration::from_secs(6);

fn serve(stream: TcpStream, rooms: Rooms) -> Result<()> {
    stream.set_read_timeout(Some(WAIT))?;
    stream.set_write_timeout(Some(WAIT))?;
    let config = WebSocketConfig::default()
        .max_frame_size(Some(2048))
        .max_message_size(Some(2048))
        .read_buffer_size(4096)
        .write_buffer_size(0);
    let mut ws = tungstenite::accept_with_config(stream, Some(config))
        .map_err(|_| anyhow::anyhow!("invalid upgrade"))?;
    let Message::Binary(mut msg) = ws.read()? else {
        bail!("binary only")
    };
    ensure!(msg.len() >= 33, "invalid request");
    // Legacy private rooms live in namespace zero. Only the holder of
    // the installation key can advertise an invitation under its number.
    let mut namespace = 0;
    let mut hint = Vec::new();
    if msg[0] == b'N' && msg.len() == 33 {
        let number = rooms
            .registry
            .lock()
            .unwrap()
            .number(msg[1..].try_into()?)?;
        ws.send(Message::binary(number.to_be_bytes().to_vec()))?;
        let Message::Binary(header) = ws.read()? else {
            bail!("missing registration")
        };
        ensure!(
            (header.len() == 33 && matches!(header[0], b'E' | b'H'))
                || (header.len() == 82 && header[0] == b'H'),
            "invalid registration"
        );
        if header[0] == b'E' {
            namespace = number;
        }
        hint.extend_from_slice(&header[33..]);
        msg = header.slice(..33);
    } else if msg[0] == b'I' && (68..=512).contains(&msg.len()) {
        namespace = u32::from_be_bytes(msg[33..37].try_into()?);
        ensure!(
            (100_000_000..1_000_000_000).contains(&namespace),
            "invalid number"
        );
    } else {
        ensure!(
            matches!(msg[0], b'H' | b'P' | b'C' | b'Q'),
            "unsupported request"
        );
    }
    let room: RoomKey = (namespace, msg[1..33].try_into()?);
    match msg[0] {
        b'H' | b'E' if msg.len() == 33 => {
            let (tx, rx) = mpsc::sync_channel(1);
            {
                let mut map = rooms.online.lock().unwrap();
                ensure!(!map.contains_key(&room), "already online");
                map.insert(room, Registration { tx, hint });
            }
            let result = host(&mut ws, rx);
            rooms.online.lock().unwrap().remove(&room);
            result?;
        }
        b'Q' if msg.len() == 33 => {
            let reply = rooms
                .online
                .lock()
                .unwrap()
                .get(&room)
                .map(|r| [&[1][..], &r.hint].concat())
                .unwrap_or_else(|| vec![0]);
            ws.send(Message::binary(reply))?;
        }
        b'P' if msg.len() == 33 => {
            let online = rooms.online.lock().unwrap().contains_key(&room);
            ws.send(Message::binary(vec![u8::from(online)]))?;
        }
        b'C' | b'I' if (64..=512).contains(&msg.len()) => {
            let tx = rooms
                .online
                .lock()
                .unwrap()
                .get(&room)
                .map(|r| r.tx.clone());
            let (reply, rx) = mpsc::sync_channel(1);
            let call = Invite {
                offer: Message::Binary(msg.slice(if namespace == 0 { 33 } else { 37 }..)),
                reply,
            };
            let answer = tx
                .and_then(|s| s.try_send(call).ok())
                .and_then(|_| rx.recv_timeout(WAIT).ok());
            ws.send(answer.unwrap_or_else(|| Message::binary(vec![0])))?;
        }
        _ => bail!("unsupported request"),
    }
    let _ = ws.close(None);
    Ok(())
}

fn host(ws: &mut Socket, rx: mpsc::Receiver<Invite>) -> Result<()> {
    ws.send(Message::binary(vec![1]))?;
    let mut last = None::<Instant>;
    loop {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(invite) => {
                if last.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
                    continue;
                }
                last = Some(Instant::now());
                ws.send(invite.offer)?;
                let msg = ws.read()?;
                ensure!(msg.is_binary() && msg.len() <= 2048, "invalid response");
                let _ = invite.reply.try_send(msg);
            }
            Err(RecvTimeoutError::Timeout) => {
                ws.send(Message::Ping(Default::default()))?;
                ensure!(matches!(ws.read()?, Message::Pong(_)), "missing heartbeat");
            }
            Err(_) => break,
        }
    }
    Ok(())
}

// STUN IPv4 Binding only, no TURN, no alternate destinations or attributes.
fn binding(input: &[u8], addr: std::net::SocketAddrV4) -> Option<[u8; 32]> {
    if input.len() != 20 || input[..8] != [0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42] {
        return None;
    }
    let mut reply = [0u8; 32];
    reply[..4].copy_from_slice(&[1, 1, 0, 12]);
    reply[4..20].copy_from_slice(&input[4..]);
    reply[20..26].copy_from_slice(&[0, 32, 0, 8, 0, 1]);
    reply[26..28].copy_from_slice(&(addr.port() ^ 0x2112).to_be_bytes());
    reply[28..].copy_from_slice(&(u32::from(*addr.ip()) ^ 0x2112a442).to_be_bytes());
    Some(reply)
}

fn stun(sock: UdpSocket) {
    let mut buf = [0; 21];
    let mut window = Instant::now();
    let mut sent = 0;
    while let Ok((n, peer)) = sock.recv_from(&mut buf) {
        let std::net::SocketAddr::V4(addr) = peer else {
            continue;
        };
        if window.elapsed() >= Duration::from_secs(1) {
            window = Instant::now();
            sent = 0
        }
        if sent < 64
            && let Some(response) = binding(&buf[..n], addr)
        {
            sent += 1;
            let _ = sock.send_to(&response, addr);
        }
    }
}

fn main() -> Result<()> {
    let tcp = TcpListener::bind("127.0.0.1:17443")?;
    let udp = UdpSocket::bind("0.0.0.0:3478")?;
    thread::spawn(move || stun(udp));
    let rooms = Arc::new(Directory {
        registry: Mutex::new(registry::Registry::open(
            "/var/lib/omnihand-signal/ids.db".into(),
        )?),
        ..Directory::default()
    });
    for stream in tcp.incoming().flatten() {
        if Arc::strong_count(&rooms) > 96 {
            continue;
        }
        let rooms = rooms.clone();
        let _ = thread::Builder::new().spawn(move || {
            let _ = serve(stream, rooms);
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presence_and_one_invitation() -> Result<()> {
        let rooms = Rooms::default();
        let connect = |kind: u8, payload: &[u8]| -> Result<Socket> {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let addr = listener.local_addr()?;
            let state = rooms.clone();
            thread::spawn(move || {
                let _ = serve(listener.accept().unwrap().0, state);
            });
            let tcp = TcpStream::connect(addr)?;
            tcp.set_read_timeout(Some(WAIT))?;
            let (mut client, _) = tungstenite::client("ws://localhost/v1/signal", tcp).unwrap();
            client.send(Message::binary([&[kind][..], &[8; 32], payload].concat()))?;
            Ok(client)
        };
        assert_eq!(connect(b'P', &[])?.read()?, Message::binary(vec![0]));
        let mut host = connect(b'H', &[])?;
        assert_eq!(host.read()?, Message::binary(vec![1]));
        assert_eq!(connect(b'P', &[])?.read()?, Message::binary(vec![1]));
        assert_eq!(connect(b'Q', &[])?.read()?, Message::binary(vec![1]));
        let mut caller = connect(b'C', &[1; 64])?;
        assert_eq!(host.read()?, Message::binary(vec![1; 64]));
        host.send(Message::binary(vec![2; 128]))?;
        assert_eq!(caller.read()?, Message::binary(vec![2; 128]));
        assert!(matches!(caller.read()?, Message::Close(_)));
        Ok(())
    }

    #[test]
    fn binding_only() {
        let mut request = [0; 20];
        request[..8].copy_from_slice(&[0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]);
        let peer = "192.0.2.1:32853".parse().unwrap();
        let r = binding(&request, peer).unwrap();
        assert_eq!(r[26..], [0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43]);
        assert!(binding(&request[..19], peer).is_none());
        request[1] = 3;
        assert!(binding(&request, peer).is_none());
    }
}
