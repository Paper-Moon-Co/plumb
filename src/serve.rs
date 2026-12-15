//! A tiny local web server for one graph file. It serves the viewer page built
//! into the binary, the one graph file, and the owner's small file. It binds
//! 127.0.0.1 only, answers GET and HEAD only, and never maps a URL to a path.
//! The one exception is `PUT /owner.json`: the owner's own words (the problem,
//! answers, marks), validated, size limited, checked for origin and a per-run
//! token, and saved only next to the graph file as `<graph-file>.owner.json`.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::owner::{self, Owner};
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
    /// Where the owner's words are saved: fixed at start, never from a request.
    owner_path: PathBuf,
    /// The page the viewer is served as, with this run's token in it.
    page: String,
    token: String,
    write_lock: Mutex<()>,
}

/// A random value, different on every run.
fn random_token() -> String {
    use std::io::Read;
    let mut bytes = [0u8; 24];
    let from_system = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .is_ok();
    if !from_system {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let here = &bytes as *const _ as usize;
        let seed = format!("{now}:{}:{here}", std::process::id());
        return crate::gather::sha256(seed.as_bytes())[..48].to_string();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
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
    let token = random_token();
    Ok(Server {
        listener,
        port,
        graph: Arc::new(Graph {
            path: graph.to_path_buf(),
            current: Mutex::new(loaded),
            owner_path: owner::path_for(graph),
            page: VIEWER.replace("__PLUMB_TOKEN__", &token),
            token,
            write_lock: Mutex::new(()),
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

    /// The file the owner's words are saved to.
    pub fn owner_file(&self) -> &Path {
        &self.graph.owner_path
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
                Ok((mut stream, _)) => {
                    if active.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                        let _ =
                            respond_plain(&mut stream, 503, "Busy", "too many connections", None);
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

/// Read the request head, within one overall time budget. Returns the head and
/// whatever of the body came with it.
fn read_head(stream: &mut TcpStream) -> std::result::Result<(Vec<u8>, Vec<u8>), u16> {
    let start = Instant::now();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(at + 4);
            return Ok((buf, rest));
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
        411 => "411 Length Required",
        413 => "413 Content Too Large",
        415 => "415 Unsupported Media Type",
        431 => "431 Request Header Fields Too Large",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

fn send(
    stream: &mut TcpStream,
    code: u16,
    content_type: &str,
    body: &[u8],
    head_only: bool,
    allow: Option<&str>,
) -> std::io::Result<()> {
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let mut head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: {CSP}\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nCross-Origin-Resource-Policy: same-origin\r\nConnection: close\r\n",
        status_line(code),
        body.len()
    );
    if let Some(allow) = allow {
        head.push_str(&format!("Allow: {allow}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if !head_only {
        stream.write_all(body)?;
    }
    stream.flush()
}

fn respond_plain(
    stream: &mut TcpStream,
    code: u16,
    _word: &str,
    text: &str,
    allow: Option<&str>,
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

/// Read and throw away what the client is still sending, for a little while,
/// so that closing the connection does not cut off the answer.
fn drain(stream: &mut TcpStream, mut left: usize) {
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let start = Instant::now();
    let mut chunk = [0u8; 4096];
    while left > 0 && start.elapsed() < Duration::from_secs(2) {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => left = left.saturating_sub(n),
        }
    }
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

impl Request {
    fn all(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    fn one(&self, name: &str) -> Option<&str> {
        match self.all(name).as_slice() {
            [only] => Some(*only),
            _ => None,
        }
    }
}

/// The owner's file as the viewer reads it: what was saved, or an empty one.
fn read_owner(graph: &Graph) -> Vec<u8> {
    let _guard = graph.write_lock.lock().unwrap_or_else(|e| e.into_inner());
    let saved = std::fs::metadata(&graph.owner_path)
        .ok()
        .filter(|m| m.is_file() && m.len() <= owner::MAX_BODY as u64 * 4)
        .and_then(|_| std::fs::read(&graph.owner_path).ok())
        .and_then(|b| Owner::parse(&b).ok());
    serde_json::to_vec(&saved.unwrap_or_else(Owner::empty)).unwrap_or_default()
}

fn origin_ok(value: &str, port: u16) -> bool {
    let v = value.trim().to_ascii_lowercase();
    v == format!("http://127.0.0.1:{port}") || v == format!("http://localhost:{port}")
}

/// `PUT /owner.json`. Every check is made before the body is read.
fn put_owner(
    stream: &mut TcpStream,
    req: &Request,
    rest: Vec<u8>,
    graph: &Graph,
    port: u16,
) -> std::io::Result<()> {
    let refuse = |stream: &mut TcpStream, code: u16, text: &str, drain_len: usize| {
        let r = respond_plain(stream, code, "", text, None);
        drain(stream, drain_len);
        r
    };
    let origin = req.one("origin");
    if !origin.is_some_and(|o| origin_ok(o, port)) {
        return refuse(stream, 403, "wrong origin", 0);
    }
    if !req
        .one("x-plumb-token")
        .is_some_and(|t| same(t.trim(), &graph.token))
    {
        return refuse(stream, 403, "missing or wrong token", 0);
    }
    let json = req.one("content-type").is_some_and(|t| {
        t.trim()
            .to_ascii_lowercase()
            .starts_with("application/json")
    });
    if !json {
        return refuse(stream, 415, "send application/json", 0);
    }
    if !req.all("transfer-encoding").is_empty() {
        return refuse(stream, 411, "send a Content-Length, not chunks", 0);
    }
    let Some(len) = req
        .one("content-length")
        .and_then(|l| l.trim().parse::<usize>().ok())
    else {
        return refuse(stream, 411, "a single Content-Length is needed", 0);
    };
    if len > owner::MAX_BODY {
        return refuse(stream, 413, "too large", len.min(1 << 20));
    }
    if rest.len() > len {
        return refuse(stream, 400, "more body than Content-Length", 0);
    }
    let mut body = rest;
    let start = Instant::now();
    let mut chunk = [0u8; 4096];
    while body.len() < len {
        let Some(left) = READ_BUDGET
            .checked_sub(start.elapsed())
            .filter(|d| !d.is_zero())
        else {
            return refuse(stream, 408, "too slow", 0);
        };
        stream.set_read_timeout(Some(left))?;
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return refuse(stream, 400, "the body ended early", 0),
            Ok(n) => body.extend_from_slice(&chunk[..n.min(len - body.len())]),
        }
    }
    let saved = match Owner::parse(&body) {
        Ok(o) => o,
        Err(e) => return refuse(stream, 400, &e, 0),
    };
    let bytes = serde_json::to_vec_pretty(&saved).unwrap_or_default();
    let written = {
        let _guard = graph.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        owner::write_private(&graph.owner_path, &bytes)
    };
    match written {
        Ok(()) => send(
            stream,
            200,
            "application/json; charset=utf-8",
            &serde_json::to_vec(&saved).unwrap_or_default(),
            false,
            None,
        ),
        Err(_) => respond_plain(stream, 500, "", "could not save", None),
    }
}

fn handle(mut stream: TcpStream, graph: &Graph, port: u16) -> std::io::Result<()> {
    let stream = &mut stream;
    let (head, rest) = match read_head(stream) {
        Ok(h) => h,
        Err(code) => return respond_plain(stream, code, "", status_line(code), None),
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
        return respond_plain(stream, 400, "", "bad request", None);
    }
    // The path is matched as text and never used to find a file.
    let path = target.split(['?', '#']).next().unwrap_or("");
    let writable = path == "/owner.json";
    let allow = if writable {
        "GET, HEAD, PUT"
    } else {
        "GET, HEAD"
    };
    if method != "GET" && method != "HEAD" && !(method == "PUT" && writable) {
        return respond_plain(stream, 405, "", "only GET and HEAD", Some(allow));
    }
    let mut headers = Vec::new();
    for l in lines {
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    let req = Request {
        method: method.to_string(),
        path: path.to_string(),
        headers,
    };
    let hosts = req.all("host");
    if hosts.len() != 1 || !host_ok(hosts[0], port) {
        return respond_plain(stream, 403, "", "wrong host", None);
    }
    let head_only = req.method == "HEAD";
    match req.path.as_str() {
        "/" => send(
            stream,
            200,
            "text/html; charset=utf-8",
            graph.page.as_bytes(),
            head_only,
            None,
        ),
        "/graph.json" => {
            let bytes = graph.bytes();
            send(
                stream,
                200,
                "application/json; charset=utf-8",
                &bytes,
                head_only,
                None,
            )
        }
        "/owner.json" if req.method == "PUT" => put_owner(stream, &req, rest, graph, port),
        "/owner.json" => send(
            stream,
            200,
            "application/json; charset=utf-8",
            &read_owner(graph),
            head_only,
            None,
        ),
        _ => respond_plain(stream, 404, "", "not found", None),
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
