//! A rendezvous point for two outbound connections. Never dials an address.
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{IpAddr, Shutdown, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
const MAX_OPEN: usize = 96;
const MAX_PER_IP: usize = 24;
const WAIT: Duration = Duration::from_secs(45);
const IDLE: Duration = Duration::from_secs(150);
const HANDSHAKE: Duration = Duration::from_secs(5);
type Id = [u8; 9];
#[derive(Default)]
struct State {
    rooms: HashMap<Id, Vec<Channel>>,
    serial: u64,
    limits: HashMap<IpAddr, (usize, u32, Instant)>,
    open: usize,
}
type Shared = Arc<Mutex<State>>;
struct Lease(Shared, IpAddr);
impl Lease {
    fn acquire(state: &Shared, ip: IpAddr) -> Option<Self> {
        let mut g = state.lock().unwrap();
        if g.open >= MAX_OPEN {
            return None;
        }
        if g.limits.len() >= 2048 {
            g.limits
                .retain(|_, v| v.0 > 0 || v.2.elapsed() < Duration::from_secs(10));
            if g.limits.len() >= 2048 && !g.limits.contains_key(&ip) {
                return None;
            }
        }
        let (open, seen, at) = g.limits.entry(ip).or_insert((0, 0, Instant::now()));
        if at.elapsed() >= Duration::from_secs(10) {
            *seen = 0;
            *at = Instant::now();
        }
        if !ip.is_loopback() && (*open >= MAX_PER_IP || *seen >= 60) {
            return None;
        }
        *seen += 1;
        *open += 1;
        g.open += 1;
        Some(Self(state.clone(), ip))
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut g = self.0.lock().unwrap();
        g.limits.get_mut(&self.1).unwrap().0 -= 1;
        g.open -= 1;
    }
}
struct Connection(TcpStream, Lease);
struct Channel {
    group: Option<[u8; 16]>,
    serial: u64,
    waiting: Option<SyncSender<Connection>>,
}
struct Room(Shared, Id, u64);
impl Drop for Room {
    fn drop(&mut self) {
        let mut g = self.0.lock().unwrap();
        if let Some(slots) = g.rooms.get_mut(&self.1) {
            slots.retain(|s| s.serial != self.2);
            if slots.is_empty() {
                g.rooms.remove(&self.1);
            }
        }
    }
}
fn parse(b: &[u8; 19]) -> Option<(bool, Id)> {
    let host = match &b[..9] {
        b"DP1 HOST " => true,
        b"DP1 JOIN " => false,
        _ => return None,
    };
    let id: Id = b[9..18].try_into().ok()?;
    (b[18] == b'\n' && id[0] != b'0' && id.iter().all(u8::is_ascii_digit)).then_some((host, id))
}
fn pump(mut src: &TcpStream, mut dst: &TcpStream, last: &Mutex<Instant>) {
    let mut buf = [0; 32768];
    loop {
        match src.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if dst.write_all(&buf[..n]).is_err() {
                    break;
                }
                *last.lock().unwrap() = Instant::now();
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                if last.lock().unwrap().elapsed() > IDLE {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let _ = src.shutdown(Shutdown::Both);
    let _ = dst.shutdown(Shutdown::Both);
}
const SWITCH: &[u8] =
    b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: desktop-pilot\r\n\r\n";
fn upgrade(s: &mut TcpStream) -> io::Result<bool> {
    let start = Instant::now();
    let mut buf = [0; 4096];
    s.set_read_timeout(Some(HANDSHAKE))?;
    for i in 0..buf.len() {
        if start.elapsed() >= HANDSHAKE {
            return Ok(false);
        }
        s.read_exact(&mut buf[i..=i])?;
        if buf[..=i].ends_with(b"\r\n\r\n") {
            let Ok(header) = std::str::from_utf8(&buf[..=i]) else {
                return Ok(false);
            };
            let mut lines = header.lines();
            if lines.next() != Some("GET /dp1 HTTP/1.1")
                || !lines.any(|line| {
                    line.split_once(':').is_some_and(|(k, v)| {
                        k.eq_ignore_ascii_case("upgrade")
                            && v.trim().eq_ignore_ascii_case("desktop-pilot")
                    })
                })
            {
                break;
            }
            s.write_all(SWITCH)?;
            return Ok(true);
        }
    }
    s.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
    Ok(false)
}
fn serve(mut conn: Connection) -> io::Result<()> {
    conn.0.set_nodelay(true)?;
    conn.0.set_write_timeout(Some(Duration::from_secs(10)))?;
    if !upgrade(&mut conn.0)? {
        return Ok(());
    }
    let mut b = [0; 19];
    let start = Instant::now();
    let mut off = 0;
    while off < b.len() {
        let left = HANDSHAKE.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Ok(());
        }
        conn.0.set_read_timeout(Some(left))?;
        let n = conn.0.read(&mut b[off..])?;
        if n == 0 {
            return Ok(());
        }
        off += n;
        if b[..off].contains(&b'\n') {
            break;
        }
    }
    let group = if &b[..9] == b"DP2 HOST " && b[18] == b' ' {
        let mut rest = [0; 17];
        conn.0.read_exact(&mut rest)?;
        if rest[16] != b'\n' || !rest[..16].iter().all(u8::is_ascii_hexdigit) {
            return conn.0.write_all(b"ERR\n");
        }
        b[2] = b'1';
        b[18] = b'\n';
        Some(rest[..16].try_into().unwrap())
    } else {
        None
    };
    let Some((host, id)) = parse(&b) else {
        return conn.0.write_all(b"ERR\n");
    };
    let state = conn.1.0.clone();
    if !host {
        let tx = state
            .lock()
            .unwrap()
            .rooms
            .get_mut(&id)
            .and_then(|slots| slots.iter_mut().find_map(|s| s.waiting.take()));
        if let Some(tx) = tx {
            if let Err(mut e) = tx.send(conn) {
                return e.0.0.write_all(b"ERR\n");
            }
            return Ok(());
        }
        return conn.0.write_all(b"ERR\n");
    }
    let (tx, rx) = mpsc::sync_channel(1);
    let serial = {
        let mut g = state.lock().unwrap();
        g.serial = g.serial.wrapping_add(1);
        let serial = g.serial;
        let slots = g.rooms.entry(id).or_default();
        if slots.len() >= 4
            || slots
                .first()
                .is_some_and(|s| group.is_none() || s.group != group)
        {
            drop(g);
            return conn.0.write_all(b"ERR\n");
        }
        slots.push(Channel {
            serial,
            group,
            waiting: Some(tx),
        });
        serial
    };
    let _room = Room(state, id, serial);
    conn.0.write_all(b"READY\n")?;
    // Check for a cancelled host without consuming pipelined bytes.
    conn.0.set_nonblocking(true)?;
    let start = Instant::now();
    let partner = loop {
        let remaining = WAIT.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return conn.0.write_all(b"ERR\n");
        }
        if let Ok(join) = rx.recv_timeout(remaining.min(Duration::from_millis(250))) {
            break join;
        }
        match conn.0.peek(&mut [0]) {
            Ok(0) => return Ok(()),
            Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Err(e),
            _ => {}
        }
    };
    conn.0.set_nonblocking(false)?;
    let (mut a, mut b) = (&conn.0, &partner.0);
    for s in [a, b] {
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
    }
    a.write_all(b"OK\n")?;
    b.write_all(b"OK\n")?;
    let last = Mutex::new(Instant::now());
    thread::scope(|scope| -> io::Result<()> {
        thread::Builder::new().spawn_scoped(scope, || pump(a, b, &last))?;
        pump(b, a, &last);
        Ok(())
    })
}
fn accept(socket: TcpStream, state: &Shared) -> io::Result<()> {
    let Some(lease) = Lease::acquire(state, socket.peer_addr()?.ip()) else {
        return Ok(());
    };
    thread::Builder::new().spawn(move || {
        let _ = serve(Connection(socket, lease));
    })?;
    Ok(())
}
fn main() -> io::Result<()> {
    let listener = TcpListener::bind(
        std::env::var("PILOT_BIND").unwrap_or_else(|_| "127.0.0.1:21127".into()),
    )?;
    let state = Shared::default();
    for sock in listener.incoming() {
        if sock.and_then(|s| accept(s, &state)).is_err() {
            thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pairing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let state = Shared::default();
        let request = |line: &[u8], reply: &[u8]| {
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            accept(listener.accept().unwrap().0, &state).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            client
                .write_all(
                    b"GET /dp1 HTTP/1.1\r\nConnection: Upgrade\r\nUpgrade: desktop-pilot\r\n\r\n",
                )
                .unwrap();
            client.write_all(line).unwrap();
            let mut header = vec![0; SWITCH.len()];
            client.read_exact(&mut header).unwrap();
            assert_eq!(header, SWITCH);
            let mut got = vec![0; reply.len()];
            client.read_exact(&mut got).unwrap();
            assert_eq!(got, reply);
            client
        };
        let mut hosts: Vec<_> = (0..4)
            .map(|_| request(b"DP2 HOST 123456780 0011223344556677\n", b"READY\n"))
            .collect();
        request(b"DP2 HOST 123456780 0011223344556677\n", b"ERR\n");
        let mut joins: Vec<_> = (0..4)
            .map(|_| request(b"DP1 JOIN 123456780\n", b"OK\n"))
            .collect();
        for (i, host) in hosts.iter_mut().enumerate() {
            let mut b = [0; 3];
            host.read_exact(&mut b).unwrap();
            assert_eq!(&b, b"OK\n");
            joins[i].write_all(&[i as u8]).unwrap();
            host.read_exact(&mut b[..1]).unwrap();
            assert_eq!(b[0], i as u8);
        }
        drop(joins.pop());
        assert_eq!(hosts.pop().unwrap().read(&mut [0]).unwrap(), 0);
        for _ in 0..100 {
            if state.lock().unwrap().rooms.get(b"123456780").unwrap().len() == 3 {
                break;
            }
            thread::sleep(Duration::from_millis(5))
        }
        request(b"DP2 HOST 123456780 0011223344556688\n", b"ERR\n");
        request(b"DP1 HOST 123456780\n", b"ERR\n");
        let _new = request(b"DP2 HOST 123456780 0011223344556677\n", b"READY\n");
        request(b"DP1 HOST 023456789\n", b"ERR\n");
        request(b"DP1 JOIN 123456789\n", b"ERR\n");
        let mut a = request(b"DP1 HOST 123456789\n", b"READY\n");
        request(b"DP1 HOST 123456789\n", b"ERR\n");
        let mut b = request(b"DP1 JOIN 123456789\n\x16\x03\x01", b"OK\n");
        request(b"DP1 JOIN 123456789\n", b"ERR\n");
        request(b"DP1 HOST 123456789\n", b"ERR\n");
        let mut buf = [0; 6];
        a.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"OK\n\x16\x03\x01");
        a.write_all(b"server").unwrap();
        b.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"server");
        drop(a);
        assert_eq!(b.read(&mut buf).unwrap(), 0);
    }
    #[test]
    fn capacity() {
        let state = Shared::default();
        let take = || Lease::acquire(&state, "192.0.2.1".parse().unwrap());
        let all: Vec<_> = (0..MAX_PER_IP).map(|_| take().unwrap()).collect();
        assert!(take().is_none());
        drop(all);
        assert!(take().is_some())
    }
}
