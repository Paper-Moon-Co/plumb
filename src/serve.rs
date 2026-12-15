//! A tiny local web server for one graph file. It serves exactly two things:
//! the viewer page built into the binary, and the one graph file. It binds
//! 127.0.0.1 only, answers GET and HEAD only, and never maps a URL to a path.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::Result;

pub const VIEWER: &str = include_str!("viewer.html");
pub const DEFAULT_PORT: u16 = 8765;
const MAX_GRAPH: u64 = 128 * 1024 * 1024;
const MAX_HEAD: usize = 8 * 1024;
const MAX_CONNECTIONS: usize = 32;
const READ_BUDGET: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const CSP: &str = "default-src 'self'; img-src 'self' data:; script-src 'unsafe-inline'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

#[derive(Clone)]
struct Loaded {
    bytes: Arc<Vec<u8>>,
    mtime: Option<SystemTime>,
    len: u64,
}

struct Graph {
    path: PathBuf,
    current: Mutex<Loaded>,
}

fn load(path: &Path) -> Result<Loaded> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    if meta.len() > MAX_GRAPH {
        return Err(format!("{} is too large", path.display()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let v: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("{} is not valid JSON: {e}", path.display()))?;
    if !v.is_object() {
        return Err(format!("{} is not a graph file", path.display()));
    }
    Ok(Loaded {
        len: bytes.len() as u64,
        bytes: Arc::new(bytes),
        mtime: meta.modified().ok(),
    })
}

impl Graph {
    /// The file's bytes, read again if its time or size changed. A file that
    /// no longer parses (for example half written) keeps the last good copy.
    fn bytes(&self) -> Arc<Vec<u8>> {
        let mut cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(meta) = std::fs::metadata(&self.path) {
            if meta.modified().ok() != cur.mtime || meta.len() != cur.len {
                match load(&self.path) {
                    Ok(l) => *cur = l,
                    Err(_) => {
                        cur.mtime = meta.modified().ok();
                        cur.len = meta.len();
                    }
                }
            }
        }
        cur.bytes.clone()
    }
}

pub struct Server {
    listener: TcpListener,
    graph: Arc<Graph>,
    port: u16,
}

/// Bind 127.0.0.1 and read the graph file once. `port` 0 lets the system pick.
pub fn bind(graph: &Path, port: u16) -> Result<Server> {
    let loaded = load(graph)?;
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
        .map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    Ok(Server {
        listener,
        port,
        graph: Arc::new(Graph {
            path: graph.to_path_buf(),
            current: Mutex::new(loaded),
        }),
    })
}

/// Without `--port`: the usual port if it is free, else any free one.
pub fn bind_default(graph: &Path) -> Result<Server> {
    bind(graph, DEFAULT_PORT).or_else(|_| bind(graph, 0))
}

impl Server {
    pub fn addr(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.port))
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    /// Serve until `stop` is set. Connections still open then finish on their
    /// own, bounded by the timeouts.
    pub fn run(self, stop: &AtomicBool) -> Result<()> {
        self.listener
            .set_nonblocking(true)
            .map_err(|e| e.to_string())?;
        let active = Arc::new(AtomicUsize::new(0));
        while !stop.load(Ordering::SeqCst) {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if active.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                        let _ = respond_plain(stream, 503, "Busy", "too many connections", false);
                        continue;
                    }
                    active.fetch_add(1, Ordering::SeqCst);
                    let graph = self.graph.clone();
                    let active = active.clone();
                    let port = self.port;
                    std::thread::spawn(move || {
                        let _ = handle(stream, &graph, port);
                        active.fetch_sub(1, Ordering::SeqCst);
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        Ok(())
    }
}

/// Read the request head, within one overall time budget.
fn read_head(stream: &mut TcpStream) -> std::result::Result<Vec<u8>, u16> {
    let start = Instant::now();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            return Ok(buf);
        }
        if buf.len() > MAX_HEAD {
            return Err(431);
        }
        let left = READ_BUDGET
            .checked_sub(start.elapsed())
            .filter(|d| !d.is_zero())
            .ok_or(408u16)?;
        stream.set_read_timeout(Some(left)).map_err(|_| 500u16)?;
        match stream.read(&mut chunk) {
            Ok(0) => return Err(400),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return Err(408),
        }
    }
}

fn host_ok(value: &str, port: u16) -> bool {
    let v = value.trim().to_ascii_lowercase();
    let (host, p) = match v.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (v.as_str(), None),
    };
    if !(host == "localhost" || host == "127.0.0.1") {
        return false;
    }
    match p {
        None => port == 80,
        Some(p) => p.parse::<u16>().is_ok_and(|n| n == port),
    }
}

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        408 => "408 Request Timeout",
        431 => "431 Request Header Fields Too Large",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

fn send(
    mut stream: TcpStream,
    code: u16,
    content_type: &str,
    body: &[u8],
    head_only: bool,
    allow: bool,
) -> std::io::Result<()> {
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let mut head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: {CSP}\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nCross-Origin-Resource-Policy: same-origin\r\nConnection: close\r\n",
        status_line(code),
        body.len()
    );
    if allow {
        head.push_str("Allow: GET, HEAD\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if !head_only {
        stream.write_all(body)?;
    }
    stream.flush()
}

fn respond_plain(
    stream: TcpStream,
    code: u16,
    _word: &str,
    text: &str,
    allow: bool,
) -> std::io::Result<()> {
    send(
        stream,
        code,
        "text/plain; charset=utf-8",
        text.as_bytes(),
        false,
        allow,
    )
}

fn handle(mut stream: TcpStream, graph: &Graph, port: u16) -> std::io::Result<()> {
    let head = match read_head(&mut stream) {
        Ok(h) => h,
        Err(code) => return respond_plain(stream, code, "", status_line(code), false),
    };
    let text = String::from_utf8_lossy(&head);
    let mut lines = text.split("\r\n");
    let request = lines.next().unwrap_or("");
    let mut words = request.split(' ');
    let (method, target, version) = (
        words.next().unwrap_or(""),
        words.next().unwrap_or(""),
        words.next().unwrap_or(""),
    );
    if method.is_empty()
        || target.is_empty()
        || !version.starts_with("HTTP/1.")
        || words.next().is_some()
    {
        return respond_plain(stream, 400, "", "bad request", false);
    }
    if method != "GET" && method != "HEAD" {
        return respond_plain(stream, 405, "", "only GET and HEAD", true);
    }
    let mut hosts = Vec::new();
    for l in lines {
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            if k.trim().eq_ignore_ascii_case("host") {
                hosts.push(v.to_string());
            }
        }
    }
    if hosts.len() != 1 || !host_ok(&hosts[0], port) {
        return respond_plain(stream, 403, "", "wrong host", false);
    }
    let head_only = method == "HEAD";
    // The path is matched as text and never used to find a file.
    let path = target.split(['?', '#']).next().unwrap_or("");
    match path {
        "/" => send(
            stream,
            200,
            "text/html; charset=utf-8",
            VIEWER.as_bytes(),
            head_only,
            false,
        ),
        "/graph.json" => {
            let bytes = graph.bytes();
            send(
                stream,
                200,
                "application/json; charset=utf-8",
                &bytes,
                head_only,
                false,
            )
        }
        _ => respond_plain(stream, 404, "", "not found", false),
    }
}

/// Set by the interrupt handler.
pub static INTERRUPTED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
pub fn install_interrupt_handler() {
    extern "C" fn on_signal(_: i32) {
        INTERRUPTED.store(true, Ordering::SeqCst);
    }
    extern "C" {
        fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    }
    // SIGINT = 2, SIGTERM = 15 on every unix plumb runs on.
    // SAFETY: the handler only stores to an atomic.
    unsafe {
        signal(2, on_signal);
        signal(15, on_signal);
    }
}

#[cfg(not(unix))]
pub fn install_interrupt_handler() {}
