//! Workspaces of the GlazeWM window manager, read from its WebSocket server on this PC.
//!
//! One thread waits on the socket. GlazeWM pushes an event when something changes, and the workspaces are read again.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use pilune_core::data::{WindowId, Workspace};
use pilune_core::msg::{Emit, Event};
use serde_json::Value;

const PORT: u16 = 6123;
const CONNECT: Duration = Duration::from_millis(500);
const HANDSHAKE: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 2_000 });
/// GlazeWM is not running: how long until the next look.
const RETRY: Duration = Duration::from_secs(5);
const MESSAGE_LIMIT: usize = 16 * 1024 * 1024;

const QUERY: &str = "query workspaces";
const SUBSCRIBE: &str = "sub --events focus_changed focused_container_moved monitor_added monitor_updated monitor_removed \
    user_config_changed window_managed window_unmanaged workspace_activated workspace_deactivated workspace_updated";

const TEXT: u8 = 1;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

#[derive(Default)]
struct State {
    stopped: bool,
    /// Shared by the reading thread and [`Glaze::focus`], so frames are never mixed.
    writer: Option<TcpStream>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn send(&self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        let mut st = self.state.lock().unwrap();
        let Some(w) = &mut st.writer else { return Err(io::ErrorKind::NotConnected.into()) };
        w.write_all(&frame(opcode, payload))
    }

    /// Nothing is sent once the source is dropped, so an old answer cannot undo the switch in Settings.
    fn emit(&self, emit: &Emit, list: Option<Vec<Workspace>>) {
        let st = self.state.lock().unwrap();
        if !st.stopped {
            emit(Event::Workspaces(list));
        }
    }
}

pub struct Glaze(Arc<Shared>);

impl Glaze {
    pub fn start(emit: Emit) -> Self {
        Self::on_port(PORT, emit)
    }

    fn on_port(port: u16, emit: Emit) -> Self {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        let spawned = thread::Builder::new().name("glazewm".into()).spawn(move || run(&s, port, &emit));
        drop(spawned);
        Self(shared)
    }

    /// Does nothing when GlazeWM is gone. The next event brings the bar up to date either way.
    pub fn focus(&self, name: &str) {
        let _ = self.0.send(TEXT, format!("command focus --workspace {name}").as_bytes());
    }
}

impl Drop for Glaze {
    fn drop(&mut self) {
        let mut st = self.0.state.lock().unwrap();
        st.stopped = true;
        if let Some(w) = &st.writer {
            // GlazeWM then closes its side, which ends the read and the thread.
            let _ = w.shutdown(Shutdown::Both);
        }
        self.0.wake.notify_all();
    }
}

fn run(s: &Shared, port: u16, emit: &Emit) {
    loop {
        if let Ok(reader) = connect(s, port) {
            let _ = listen(s, reader, emit);
            s.state.lock().unwrap().writer = None;
            s.emit(emit, None);
        }
        let st = s.state.lock().unwrap();
        let (st, _) = s.wake.wait_timeout_while(st, RETRY, |st| !st.stopped).unwrap();
        if st.stopped {
            return;
        }
    }
}

fn connect(s: &Shared, port: u16) -> io::Result<BufReader<TcpStream>> {
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), CONNECT)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(HANDSHAKE))?;
    stream.set_write_timeout(Some(HANDSHAKE))?;
    // The key only has to be 16 bytes in Base64. It guards against caching proxies, and there are none on loopback.
    write!(
        stream,
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: cGlsdW5lLWdsYXpld20hIQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut head = (&mut reader).take(16 * 1024);
    let mut line = String::new();
    head.read_line(&mut line)?;
    if line.split(' ').nth(1) != Some("101") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    while line != "\r\n" {
        line.clear();
        if head.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
    // Windows keeps the timeout per handle, so it has to be cleared on the one that reads.
    reader.get_ref().set_read_timeout(None)?;
    let mut st = s.state.lock().unwrap();
    if st.stopped {
        return Err(io::ErrorKind::Interrupted.into());
    }
    st.writer = Some(stream);
    Ok(reader)
}

fn listen(s: &Shared, mut reader: impl Read, emit: &Emit) -> io::Result<()> {
    s.send(TEXT, SUBSCRIBE.as_bytes())?;
    s.send(TEXT, QUERY.as_bytes())?;
    // A burst of events needs one more read, not one each.
    let (mut asked, mut again) = (true, false);
    let mut last = None;
    loop {
        let text = message(s, &mut reader)?;
        let Ok(v) = serde_json::from_slice::<Value>(&text) else { continue };
        if v["messageType"] == "event_subscription" {
            if asked {
                again = true;
            } else {
                s.send(TEXT, QUERY.as_bytes())?;
                asked = true;
            }
        } else if v["clientMessage"] == QUERY {
            asked = std::mem::take(&mut again);
            if asked {
                s.send(TEXT, QUERY.as_bytes())?;
            }
            let list = workspaces(&v);
            if list.is_some() && list != last {
                last.clone_from(&list);
                s.emit(emit, list);
            }
        }
    }
}

fn workspaces(answer: &Value) -> Option<Vec<Workspace>> {
    let list = answer["data"]["workspaces"].as_array()?;
    Some(
        list.iter()
            .filter_map(|w| {
                let name = w["name"].as_str()?.to_owned();
                let label = w["displayName"].as_str().filter(|s| !s.is_empty()).unwrap_or(&name).to_owned();
                let mut windows = vec![];
                collect(w, &mut windows);
                let flag = |key: &str| w[key].as_bool().unwrap_or(false);
                Some(Workspace { name, label, focused: flag("hasFocus"), shown: flag("isDisplayed"), monitor: None, axis: None, windows })
            })
            .collect(),
    )
}

/// Windows sit in the workspace or in nested split containers.
fn collect(node: &Value, out: &mut Vec<WindowId>) {
    for child in node["children"].as_array().into_iter().flatten() {
        if let Some(id) = child["handle"].as_i64() {
            out.push(id as WindowId);
        }
        collect(child, out);
    }
}

fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    // Clients must mask. Any mask will do on loopback.
    const MASK: [u8; 4] = [0x5a, 0x3c, 0x96, 0xe1];
    let mut out = vec![0x80 | opcode];
    match payload.len() {
        n @ 0..=125 => out.push(0x80 | n as u8),
        n @ 126..=0xffff => {
            out.push(0x80 | 126);
            out.extend((n as u16).to_be_bytes());
        }
        n => {
            out.push(0x80 | 127);
            out.extend((n as u64).to_be_bytes());
        }
    }
    out.extend(MASK);
    out.extend(payload.iter().zip(MASK.iter().cycle()).map(|(b, m)| b ^ m));
    out
}

/// The next whole text message. Answers pings on the way.
fn message(s: &Shared, r: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut whole = vec![];
    loop {
        let mut head = [0u8; 2];
        r.read_exact(&mut head)?;
        let len = match head[1] & 0x7f {
            126 => {
                let mut b = [0u8; 2];
                r.read_exact(&mut b)?;
                u64::from(u16::from_be_bytes(b))
            }
            127 => {
                let mut b = [0u8; 8];
                r.read_exact(&mut b)?;
                u64::from_be_bytes(b)
            }
            n => u64::from(n),
        };
        // A server never masks.
        if head[1] & 0x80 != 0 || len > (MESSAGE_LIMIT - whole.len()) as u64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut part = vec![0; len as usize];
        r.read_exact(&mut part)?;
        match head[0] & 0x0f {
            CLOSE => return Err(io::ErrorKind::ConnectionAborted.into()),
            PING => s.send(PONG, &part)?,
            PONG => {}
            _ => {
                whole.append(&mut part);
                if head[0] & 0x80 != 0 {
                    return Ok(whole);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;

    const WAIT: Duration = Duration::from_secs(5);

    /// What a server sends: no mask.
    fn plain(first: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![first];
        if payload.len() < 126 {
            out.push(payload.len() as u8);
        } else {
            out.push(126);
            out.extend((payload.len() as u16).to_be_bytes());
        }
        out.extend(payload);
        out
    }

    fn read_client(r: &mut impl Read) -> (u8, String) {
        let mut head = [0u8; 2];
        r.read_exact(&mut head).unwrap();
        assert_ne!(head[1] & 0x80, 0, "a client frame must be masked");
        let mut len = usize::from(head[1] & 0x7f);
        if len == 126 {
            let mut b = [0u8; 2];
            r.read_exact(&mut b).unwrap();
            len = usize::from(u16::from_be_bytes(b));
        }
        let mut mask = [0u8; 4];
        r.read_exact(&mut mask).unwrap();
        let mut body = vec![0; len];
        r.read_exact(&mut body).unwrap();
        body.iter_mut().zip(mask.iter().cycle()).for_each(|(b, m)| *b ^= m);
        (head[0] & 0x0f, String::from_utf8(body).unwrap())
    }

    fn accept(listener: &TcpListener) -> BufReader<TcpStream> {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut r = BufReader::new(stream);
        let mut line = String::new();
        while line != "\r\n" {
            line.clear();
            r.read_line(&mut line).unwrap();
        }
        r.get_mut().write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n").unwrap();
        r
    }

    fn answer(focused: &str) -> Vec<u8> {
        let one = |name: &str, children: Value| {
            serde_json::json!({
                "type": "workspace", "name": name, "displayName": null, "children": children,
                "hasFocus": name == focused, "isDisplayed": name == focused,
            })
        };
        let split = serde_json::json!([
            { "type": "window", "handle": 11, "title": "Editor" },
            { "type": "split", "children": [{ "type": "window", "handle": 12 }, { "type": "window", "handle": 13 }] },
        ]);
        let list = [one("1", split), one("2", serde_json::json!([]))];
        serde_json::json!({
            "messageType": "client_response", "clientMessage": QUERY, "success": true, "error": null,
            "data": { "workspaces": list },
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn reads_workspaces_follows_events_switches_and_reports_the_end() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let (tx, rx) = mpsc::channel();
        let glaze = Glaze::on_port(
            listener.local_addr().unwrap().port(),
            Arc::new(move |e| {
                if let Event::Workspaces(list) = e {
                    let _ = tx.send(list);
                }
            }),
        );
        let mut server = accept(&listener);
        assert!(read_client(&mut server).1.starts_with("sub --events "));
        assert_eq!(read_client(&mut server), (TEXT, QUERY.into()));

        // One message in two frames, with a ping between them.
        let full = answer("1");
        let (a, b) = full.split_at(100);
        for part in [plain(TEXT, a), plain(0x80 | PING, b"hi"), plain(0x80, b)] {
            server.get_mut().write_all(&part).unwrap();
        }
        assert_eq!(read_client(&mut server), (PONG, "hi".into()));
        let list = rx.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!(list[0].windows, [11, 12, 13], "windows in nested splits count too");
        assert!(list[0].focused && list[0].shown && list[0].label == "1");
        assert!(!list[1].focused && list[1].windows.is_empty());

        // A quiet spell longer than the handshake limit must not end the connection.
        thread::sleep(HANDSHAKE * 2);
        assert!(rx.try_recv().is_err());

        // Two events in a row: one read now, one more after its answer. The same answer again is not sent on.
        let event = plain(0x80 | TEXT, br#"{"messageType":"event_subscription","data":{"eventType":"focus_changed"}}"#);
        server.get_mut().write_all(&[event.clone(), event].concat()).unwrap();
        for focused in ["2", "2"] {
            assert_eq!(read_client(&mut server), (TEXT, QUERY.into()));
            server.get_mut().write_all(&plain(0x80 | TEXT, &answer(focused))).unwrap();
        }
        assert!(rx.recv_timeout(WAIT).unwrap().unwrap()[1].focused);

        glaze.focus("1");
        assert_eq!(read_client(&mut server), (TEXT, "command focus --workspace 1".into()));

        drop(server);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), None, "GlazeWM closed");
    }

    #[test]
    fn dropping_it_ends_the_connection_and_says_nothing_more() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let (tx, rx) = mpsc::channel();
        let glaze = Glaze::on_port(listener.local_addr().unwrap().port(), Arc::new(move |_| tx.send(()).unwrap()));
        let mut server = accept(&listener);
        read_client(&mut server);
        read_client(&mut server);
        drop(glaze);
        assert_eq!(server.read(&mut [0; 8]).unwrap(), 0, "the server is told right away");
        drop(server);
        // The sender lives in the thread, so this ends only when the thread does.
        assert_eq!(rx.recv_timeout(WAIT), Err(mpsc::RecvTimeoutError::Disconnected));
    }

    #[test]
    fn another_program_on_the_port_is_left_alone() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.write_all(b"HTTP/1.1 404 Not Found\r\n\r\n").unwrap();
        });
        assert!(connect(&Shared::default(), port).is_err());
        server.join().unwrap();
    }

    /// Prints counts only, never titles or names.
    #[test]
    #[ignore = "needs a running GlazeWM"]
    fn live_windows_of_every_workspace_have_an_app_and_an_icon() {
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW};
        let (tx, rx) = mpsc::channel();
        let sink = tx.clone();
        let _glaze = Glaze::start(Arc::new(move |e| drop(sink.send(e))));
        let worker = crate::worker::Worker::start();
        let apps = crate::apps::Apps::start(&worker, Arc::new(move |e| drop(tx.send(e))));
        let (mut list, mut named, mut open) = (vec![], vec![], 0);
        let end = std::time::Instant::now() + Duration::from_secs(4);
        while std::time::Instant::now() < end {
            let mut m = MSG::default();
            // SAFETY: Pumps this thread's own queue, m outlives both calls.
            unsafe {
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
            }
            while let Ok(e) = rx.try_recv() {
                match e {
                    Event::Workspaces(l) => {
                        list = l.expect("GlazeWM is running");
                        apps.name_windows(list.iter().flat_map(|w| w.windows.clone()).collect());
                    }
                    Event::WindowApps(l) => named = l,
                    Event::Apps(l) => open = l.iter().map(|a| a.windows.len()).sum(),
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        let windows: usize = list.iter().map(|w| w.windows.len()).sum();
        let icons = named.iter().filter(|a| a.icon.is_some()).count();
        println!("{} workspaces, {windows} windows, {} named, {icons} with icons, {open} in the app list", list.len(), named.len());
        assert!(windows > 0 && named.len() == windows && icons == windows);
    }
}
