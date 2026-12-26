//! Local preview: drafts included, rebuilds and reloads on save. Never used in production.
use crate::build::build;
use crate::util::{decode, extension};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

const RELOAD: &str =
    "<script>new EventSource(\"/__reload\").onmessage=()=>location.reload()</script>";
type Version = Arc<(Mutex<u64>, Condvar)>;

fn mime(path: &Path) -> &'static str {
    match extension(&path.to_string_lossy()).as_str() {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "xml" => "text/xml; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "txt" | "md" => "text/plain; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "ogv" => "video/ogg",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

/// When and how big every source file is; changes whenever one of them does.
fn snapshot(root: &Path) -> Vec<(PathBuf, SystemTime, u64)> {
    fn go(path: PathBuf, out: &mut Vec<(PathBuf, SystemTime, u64)>) {
        let Ok(m) = std::fs::symlink_metadata(&path) else {
            return;
        };
        if m.is_dir() {
            for e in std::fs::read_dir(&path).into_iter().flatten().flatten() {
                go(e.path(), out);
            }
        } else {
            out.push((
                path,
                m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                m.len(),
            ));
        }
    }
    let mut out = Vec::new();
    for d in ["content", "layout", "config", "site.cfg"] {
        go(root.join(d), &mut out);
    }
    out.sort();
    out
}

pub fn serve(root: &Path, port: u16) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| {
        format!(
            "cannot use port {port} ({e}); try: unclank serve {}",
            port.wrapping_add(1)
        )
    })?;
    println!("http://localhost:{port}/  (drafts shown, Ctrl-C to stop)");
    let version = Version::default();
    let (watched, bump) = (root.to_path_buf(), version.clone());
    std::thread::spawn(move || {
        let mut last = None;
        loop {
            let now = snapshot(&watched);
            if last.as_ref() != Some(&now) {
                let start = Instant::now();
                match build(&watched, true, ".preview") {
                    Ok(r) => {
                        for w in &r.warnings {
                            println!("warning: {w}");
                        }
                        println!(
                            "built {} pages in {} ms",
                            r.pages,
                            start.elapsed().as_millis()
                        );
                        *bump.0.lock().unwrap() += 1;
                        bump.1.notify_all();
                    }
                    Err(e) => eprintln!("\nNot rebuilt:\n{}\n", e.join("\n")),
                }
                last = Some(now);
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    });
    let out = root.join(".preview");
    for stream in listener.incoming().flatten() {
        let (out, version) = (out.clone(), version.clone());
        std::thread::spawn(move || {
            let _ = answer(stream, &out, port, &version);
        });
    }
    Ok(())
}

fn send(
    s: &mut TcpStream,
    status: &str,
    extra: &str,
    kind: &str,
    body: &[u8],
) -> std::io::Result<()> {
    write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n{extra}\r\n",
        body.len()
    )?;
    s.write_all(body)
}

fn answer(mut s: TcpStream, out: &Path, port: u16, version: &Version) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(s.try_clone()?.take(64 * 1024));
    let mut first = String::new();
    reader.read_line(&mut first)?;
    let (mut range, mut host) = (None, String::new());
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            match k.to_ascii_lowercase().as_str() {
                "range" => range = v.trim().strip_prefix("bytes=").map(String::from),
                "host" => host = v.trim().into(),
                _ => {}
            }
        }
    }
    const TEXT: &str = "text/plain; charset=utf-8";
    // Other names could be a web page trying to read your drafts.
    if ![format!("localhost:{port}"), format!("127.0.0.1:{port}")].contains(&host) {
        return send(&mut s, "403 Forbidden", "", TEXT, b"Forbidden");
    }
    let mut words = first.split_whitespace();
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or("/"));
    if method != "GET" && method != "HEAD" {
        return send(
            &mut s,
            "405 Method Not Allowed",
            "",
            TEXT,
            b"Method not allowed",
        );
    }
    let raw = target.split(['?', '#']).next().unwrap_or("/");
    if raw == "/__reload" {
        write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\n\r\n\n"
        )?;
        let mut seen = version.0.lock().unwrap();
        let start = *seen;
        while *seen == start {
            seen = version
                .1
                .wait_timeout(seen, Duration::from_secs(15))
                .unwrap()
                .0;
            if *seen == start {
                s.write_all(b":\n\n")?;
            } // notices closed tabs
        }
        return s.write_all(b"data: reload\n\n");
    }
    let path = PathBuf::from(decode(raw).trim_start_matches('/'));
    if path
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return send(&mut s, "403 Forbidden", "", TEXT, b"Forbidden");
    }
    let mut file = out.join(path);
    if file.is_dir() {
        if !raw.ends_with('/') {
            return send(
                &mut s,
                "302 Found",
                &format!("Location: /{}/\r\n", raw.trim_start_matches('/')),
                TEXT,
                b"",
            );
        }
        file.push("index.html");
    }
    let mut status = "200 OK";
    if !file.is_file() {
        file = out.join("404.html");
        status = "404 Not Found";
        if !file.is_file() {
            return send(&mut s, status, "", TEXT, b"Not found");
        }
    }
    let kind = mime(&file);
    if kind.starts_with("text/html") {
        let mut body = std::fs::read(&file)?;
        body.extend_from_slice(RELOAD.as_bytes());
        return send(&mut s, status, "", kind, &body);
    }
    // Safari will not play video without range requests.
    let mut f = std::fs::File::open(&file)?;
    let size = f.metadata()?.len();
    let (mut start, mut end) = (0, size.saturating_sub(1));
    let mut extra = "Accept-Ranges: bytes\r\n".to_string();
    if let Some((a, b)) = range.as_deref().and_then(|r| r.split_once('-')) {
        match (a.parse::<u64>(), b.parse::<u64>()) {
            (Ok(a), b) => {
                start = a;
                if let Ok(b) = b {
                    end = end.min(b);
                }
            }
            (_, Ok(b)) => start = size.saturating_sub(b),
            _ => {}
        }
        if start > end || start >= size {
            return send(
                &mut s,
                "416 Range Not Satisfiable",
                &format!("Content-Range: bytes */{size}\r\n"),
                TEXT,
                b"",
            );
        }
        status = "206 Partial Content";
        extra = format!("{extra}Content-Range: bytes {start}-{end}/{size}\r\n");
    }
    let length = if size == 0 { 0 } else { end - start + 1 };
    write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\nCache-Control: no-store\r\nConnection: close\r\n{extra}\r\n"
    )?;
    if method == "HEAD" {
        return Ok(());
    }
    f.seek(SeekFrom::Start(start))?;
    std::io::copy(&mut f.take(length), &mut s).map(|_| ())
}
