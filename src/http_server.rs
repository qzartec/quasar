#![cfg_attr(not(test), allow(dead_code))]

use anyhow::{bail, Context, Result};
use cap_std::{ambient_authority, fs::Dir};
use std::{
    fmt::Write as _,
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub struct Server {
    pub address: SocketAddr,
    stop: Arc<AtomicBool>,
    worker: JoinHandle<()>,
    failure: Arc<Mutex<Option<io::Error>>>,
    
}

impl Server {
    pub fn start(address: SocketAddr, root: &Path, lifetime: Duration) -> Result<Self> {
        Self::start_authorized(address, root, lifetime, None)
    }

    pub(crate) fn start_authorized(
        address: SocketAddr,
        root: &Path,
        lifetime: Duration,
        permit: Option<crate::server_exposure::Permit>,
    ) -> Result<Self> {
        if !crate::enterprise_policy::current().allow_local_servers {
            bail!(crate::server_text::Text("msg.596ebff47c93b467"));
        }
        crate::server_exposure::require("HTTP", address.into(), permit)?;
        let root = Arc::new(
            Dir::open_ambient_dir(root, ambient_authority())
                .context(crate::server_text::Text("msg.849124100cb9cbf9"))?,
        );
        let listener =
            TcpListener::bind(address).context(crate::server_text::Text("msg.92c425e326aaf23d"))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let failure = Arc::new(Mutex::new(None));
        let worker_failure = failure.clone();
        
        
        let worker = thread::Builder::new()
            .name("codebase-http".into())
            .spawn(move || {
                let deadline = Instant::now() + lifetime;
                let mut clients: Vec<JoinHandle<()>> = Vec::new();
                let mut accept_errors = 0usize;
                while !signal.load(Ordering::Relaxed) && Instant::now() < deadline {
                    clients.retain(|client| !client.is_finished());
                    let accepted = listener.accept();
                    
                    if accepted.is_ok() { accept_errors = 0; }
                    match accepted {
                        Ok((socket, _)) if clients.len() < 12 => {
                            let root = root.clone();
                            let signal = signal.clone();
                            if let Ok(client) = thread::Builder::new()
                                .name("codebase-http-client".into())
                                .spawn(move || {
                                    let _ = serve(socket, &root, &signal);
                                })
                            {
                                clients.push(client);
                            }
                        }
                        Ok((mut socket, _)) => {
                            let _ = socket.set_write_timeout(Some(Duration::from_millis(100)));
                            let _ = socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(25))
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(error) if matches!(error.kind(), io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset | io::ErrorKind::TimedOut) && accept_errors < 7 => {
                            accept_errors += 1;
                            thread::sleep(Duration::from_millis(25));
                        }
                        Err(error) => {
                            *worker_failure
                                .lock()
                                .unwrap_or_else(|poison| poison.into_inner()) = Some(error);
                            break;
                        },
                    }
                }
                signal.store(true, Ordering::Relaxed);
                drop(listener);
                for client in clients {
                    let _ = client.join();
                }
            })?;
        Ok(Self {
            address,
            stop,
            worker,
            failure,
            
        })
    }

    
    pub fn take_error(&self) -> Option<io::Error> {
        self.failure
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
    }

    pub fn finished(&self) -> bool {
        self.worker.is_finished()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

const TRANSFER_TIMEOUT: Duration = Duration::from_secs(900);
const WRITE_STALL_TIMEOUT: Duration = Duration::from_secs(15);

fn write_body_limited(
    socket: &mut impl Write,
    reader: &mut impl Read,
    stop: &AtomicBool,
    transfer_deadline: Instant,
) -> io::Result<()> {
    write_body_limited_with_stall(
        socket,
        reader,
        stop,
        transfer_deadline,
        WRITE_STALL_TIMEOUT,
    )
}

fn write_body_limited_with_stall(
    socket: &mut impl Write,
    reader: &mut impl Read,
    stop: &AtomicBool,
    transfer_deadline: Instant,
    stall_timeout: Duration,
) -> io::Result<()> {
    let mut block = [0u8; 64 * 1024];
    while !stop.load(Ordering::Relaxed) {
        if Instant::now() >= transfer_deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "HTTP body transfer deadline exceeded",
            ));
        }
        let count = reader.read(&mut block)?;
        if count == 0 {
            break;
        }
        let mut written = 0;
        let mut last_progress = Instant::now();
        while written < count {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            if Instant::now() >= transfer_deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "HTTP body transfer deadline exceeded",
                ));
            }
            match socket.write(&block[written..count]) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "failed to write HTTP response body",
                    ));
                }
                Ok(n) => {
                    written += n;
                    last_progress = Instant::now();
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    if last_progress.elapsed() >= stall_timeout {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "HTTP body write stalled without progress",
                        ));
                    }
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

fn serve(mut socket: TcpStream, root: &Dir, stop: &AtomicBool) -> Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut bytes = Vec::new();
    let mut buffer = [0; 2048];
    let (head, target) = loop {
        if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
            return Ok(());
        }
        let count = match socket.read(&mut buffer) {
            Ok(count) => count,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        if count == 0 {
            return Ok(());
        }
        bytes.extend_from_slice(&buffer[..count]);
        if bytes.len() > 16 * 1024 {
            return error(&mut socket, "431 Request Header Fields Too Large", false);
        }
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut request = httparse::Request::new(&mut headers);
        match request.parse(&bytes) {
            Ok(httparse::Status::Partial) => continue,
            Err(_) => return error(&mut socket, "400 Bad Request", false),
            Ok(httparse::Status::Complete(_)) => match (request.method, request.path) {
                (Some("GET"), Some(path)) => break (false, path.to_owned()),
                (Some("HEAD"), Some(path)) => break (true, path.to_owned()),
                _ => return error(&mut socket, "405 Method Not Allowed", false),
            },
        }
    };
    let (path, url) = match decode_target(&target) {
        Ok(path) => path,
        Err(_) => return error(&mut socket, "400 Bad Request", head),
    };
    let metadata = match root.symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(_) => return error(&mut socket, "404 Not Found", head),
    };
    if metadata.is_dir() {
        let body = match directory_page(root, &path, &url) {
            Ok(body) => body,
            Err(_) => return error(&mut socket, "403 Forbidden", head),
        };
        headers(
            &mut socket,
            "200 OK",
            "text/html; charset=utf-8",
            body.len() as u64,
        )?;
        if !head {
            socket.write_all(body.as_bytes())?;
        }
    } else if metadata.is_file() {
        let mut options = cap_std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let mut file = match root.open_with(&path, &options) {
            Ok(file) => file,
            Err(_) => return error(&mut socket, "403 Forbidden", head),
        };
        let info = file.metadata()?;
        if !info.is_file() {
            return error(&mut socket, "403 Forbidden", head);
        }
        headers(
            &mut socket,
            "200 OK",
            "application/octet-stream",
            info.len(),
        )?;
        if !head {
            let mut body = Read::take(&mut file, info.len());
            let transfer_deadline = Instant::now() + TRANSFER_TIMEOUT;
            write_body_limited(&mut socket, &mut body, stop, transfer_deadline)?;
        }
    } else {
        return error(&mut socket, "403 Forbidden", head);
    }
    Ok(())
}

fn decode_target(target: &str) -> Result<(PathBuf, String)> {
    let path = target.split_once('?').map_or(target, |(path, _)| path);
    let path = path
        .strip_prefix('/')
        .context(crate::i18n::text("msg.3da196fa114381ff"))?;
    let mut relative = PathBuf::from(".");
    let mut url = String::from("/");
    for segment in path.split('/').filter(|segment| !segment.is_empty()) {
        let mut bytes = segment.as_bytes().iter().copied();
        let mut decoded = Vec::new();
        while let Some(byte) = bytes.next() {
            let byte = if byte == b'%' {
                let high = char::from(
                    bytes
                        .next()
                        .context(crate::i18n::text("msg.0bef8d57dd1732db"))?,
                )
                .to_digit(16)
                .context(crate::i18n::text("msg.bf0e9359b58d675a"))?;
                let low = char::from(
                    bytes
                        .next()
                        .context(crate::i18n::text("msg.0bef8d57dd1732db"))?,
                )
                .to_digit(16)
                .context(crate::i18n::text("msg.bf0e9359b58d675a"))?;
                ((high << 4) | low) as u8
            } else {
                byte
            };
            decoded.push(byte);
        }
        let name = std::str::from_utf8(&decoded)?;
        relative = crate::files::local_child(&relative, name)?;
        url.push_str(&encode_segment(name));
        url.push('/');
    }
    Ok((relative, url))
}

const MAX_DIRECTORY_ENTRIES: usize = 5000;

fn directory_page(root: &Dir, path: &Path, url: &str) -> Result<String> {
    directory_page_with_limit(root, path, url, MAX_DIRECTORY_ENTRIES)
}

fn directory_page_with_limit(
    root: &Dir,
    path: &Path,
    url: &str,
    limit: usize,
) -> Result<String> {
    let mut entries = Vec::new();
    let mut truncated = false;
    for entry in root.read_dir(path)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let file_type = entry.file_type()?;
        if (!file_type.is_file() && !file_type.is_dir())
            || crate::files::local_child(Path::new("."), &name).is_err()
        {
            continue;
        }
        if entries.len() >= limit {
            truncated = true;
            break;
        }
        entries.push((name, file_type.is_dir()));
    }
    entries.sort_by(|(a, a_dir), (b, b_dir)| b_dir.cmp(a_dir).then_with(|| a.cmp(b)));
    let title = escape_html(crate::i18n::text("msg.60d56ba190ed251c"));
    let mut html = format!("<!doctype html><html lang=\"{}\"><meta charset=\"utf-8\"><title>{title}</title><h1>{title}</h1><ul>", crate::i18n::language().code());
    if url != "/" {
        let parent = url
            .trim_end_matches('/')
            .rsplit_once('/')
            .map(|(parent, _)| parent)
            .unwrap_or("");
        write!(
            html,
            "<li><a href=\"{parent}/\">{}</a></li>",
            escape_html(crate::i18n::text("msg.1478970270d1cf47"))
        )?;
    }
    for (name, directory) in entries {
        let segment = encode_segment(&name);
        let suffix = if directory { "/" } else { "" };
        write!(
            html,
            "<li><a href=\"{url}{segment}{suffix}\">{}{suffix}</a></li>",
            escape_html(&name)
        )?;
    }
    html.push_str("</ul>");
    if truncated {
        write!(
            html,
            "<p>{}</p>",
            escape_html(crate::i18n::text("msg.23e590dd00f4637e"))
        )?;
    }
    html.push_str("</html>");
    Ok(html)
}

fn encode_segment(name: &str) -> String {
    let mut encoded = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn escape_html(name: &str) -> String {
    name.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn headers(
    socket: &mut TcpStream,
    status: &str,
    content: &str,
    length: u64,
) -> std::io::Result<()> {
    write!(socket, "HTTP/1.1 {status}\r\nContent-Type: {content}\r\nContent-Length: {length}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nAllow: GET, HEAD\r\n\r\n")
}

fn error(socket: &mut TcpStream, status: &str, head: bool) -> Result<()> {
    headers(
        socket,
        status,
        "text/plain; charset=utf-8",
        status.len() as u64,
    )?;
    if !head {
        socket.write_all(status.as_bytes())?;
    }
    Ok(())
}


