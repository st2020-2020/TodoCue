//! HTTP/1.1 on the loopback interface: a thread per connection, keep-alive, and event streams.

use crate::host::{Reply, Shared};
use std::{
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{atomic::Ordering, mpsc::RecvTimeoutError, Arc},
    time::Duration,
};
use todocue_core::api::{Request, Response};

const HEAD_LIMIT: usize = 64 * 1024;
/// A little over the largest attachment upload; the API applies its own limits per route.
const BODY_LIMIT: usize = 43 * 1024 * 1024;
const IDLE: Duration = Duration::from_secs(60);
const HEARTBEAT: Duration = Duration::from_secs(15);

pub fn serve(listener: &TcpListener, shared: &Arc<Shared>) {
    for stream in listener.incoming() {
        if shared.stopping.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else {
            // Out of handles, usually: give connections time to close.
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let shared = shared.clone();
        let _ = std::thread::Builder::new()
            .name("todocue-client".into())
            .stack_size(512 * 1024)
            .spawn(move || drop(connection(stream, &shared)));
    }
}

struct Head {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    /// Bytes of the head in the buffer.
    length: usize,
    keep_alive: bool,
}

fn parse(buffer: &[u8]) -> Result<Option<Head>, ()> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut headers);
    let length = match request.parse(buffer).map_err(|_| ())? {
        httparse::Status::Complete(length) => length,
        httparse::Status::Partial => return Ok(None),
    };
    let headers: Vec<(String, String)> = request
        .headers
        .iter()
        .map(|header| (header.name.to_ascii_lowercase(), String::from_utf8_lossy(header.value).trim().to_string()))
        .collect();
    let connection = headers.iter().find(|(name, _)| name == "connection").map(|(_, value)| value.to_ascii_lowercase());
    let keep_alive = match connection.as_deref() {
        Some(value) if value.contains("close") => false,
        Some(value) if value.contains("keep-alive") => true,
        _ => request.version == Some(1),
    };
    Ok(Some(Head {
        method: request.method.unwrap_or_default().into(),
        url: request.path.unwrap_or_default().into(),
        headers,
        length,
        keep_alive,
    }))
}

fn connection(mut stream: TcpStream, shared: &Shared) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(IDLE))?;
    stream.set_write_timeout(Some(IDLE))?;
    let mut buffer = Vec::new();
    loop {
        let head = loop {
            match parse(&buffer) {
                Ok(Some(head)) => break head,
                Ok(None) if buffer.len() < HEAD_LIMIT => {
                    if fill(&mut stream, &mut buffer)? == 0 {
                        return Ok(());
                    }
                }
                _ => return refuse(&mut stream, 400, "Bad request"),
            }
        };
        let find = |name: &str| head.headers.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
        let chunked = find("transfer-encoding").is_some_and(|value| value.eq_ignore_ascii_case("chunked"));
        let length = match find("content-length").map(str::parse::<usize>) {
            // Both at once is how requests get smuggled past a proxy.
            Some(_) if chunked => return refuse(&mut stream, 400, "Bad request"),
            Some(Err(_)) => return refuse(&mut stream, 400, "Bad request"),
            Some(Ok(length)) => length,
            None => 0,
        };
        if length > BODY_LIMIT {
            return refuse(&mut stream, 413, "Request body is too large");
        }
        if find("expect").is_some_and(|value| value.eq_ignore_ascii_case("100-continue")) {
            stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        }
        buffer.drain(..head.length);
        let body = if chunked {
            match read_chunks(&mut stream, &mut buffer)? {
                Some(body) => body,
                None => return refuse(&mut stream, 400, "Bad request"),
            }
        } else {
            buffer.reserve(length.saturating_sub(buffer.len()));
            while buffer.len() < length {
                if fill(&mut stream, &mut buffer)? == 0 {
                    return Ok(());
                }
            }
            buffer.drain(..length).collect()
        };
        let request = Request { method: &head.method, url: &head.url, headers: &head.headers, body: &body };
        match shared.request(&request) {
            Reply::Whole(response) => write_response(&mut stream, &response, head.keep_alive, head.method == "HEAD")?,
            Reply::Stream(greeting, events) => {
                stream.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream; charset=utf-8\r\ncache-control: no-cache, no-transform\r\nconnection: close\r\nx-accel-buffering: no\r\n\r\n",
                )?;
                stream.write_all(greeting.as_bytes())?;
                loop {
                    match events.recv_timeout(HEARTBEAT) {
                        Ok(frame) => stream.write_all(frame.as_bytes())?,
                        // Also how a reader that went away is noticed.
                        Err(RecvTimeoutError::Timeout) => stream.write_all(b": ping\n\n")?,
                        Err(RecvTimeoutError::Disconnected) => return Ok(()),
                    }
                }
            }
        }
        if !head.keep_alive {
            return Ok(());
        }
    }
}

fn fill(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> std::io::Result<usize> {
    let mut chunk = [0; 16 * 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(count) => {
                buffer.extend_from_slice(&chunk[..count]);
                return Ok(count);
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// `None`: malformed, cut short or too large.
fn read_chunks(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> std::io::Result<Option<Vec<u8>>> {
    let mut body = Vec::new();
    loop {
        let (start, size) = loop {
            match httparse::parse_chunk_size(buffer) {
                Ok(httparse::Status::Complete((start, size))) => break (start, size),
                Ok(httparse::Status::Partial) if buffer.len() < HEAD_LIMIT => {
                    if fill(stream, buffer)? == 0 {
                        return Ok(None);
                    }
                }
                _ => return Ok(None),
            }
        };
        if size > (BODY_LIMIT - body.len()) as u64 {
            return Ok(None);
        }
        let end = start + size as usize;
        while buffer.len() < end + 2 {
            if fill(stream, buffer)? == 0 {
                return Ok(None);
            }
        }
        body.extend_from_slice(&buffer[start..end]);
        if &buffer[end..end + 2] != b"\r\n" {
            return Ok(None);
        }
        buffer.drain(..end + 2);
        if size == 0 {
            return Ok(Some(body));
        }
    }
}

fn refuse(stream: &mut TcpStream, status: u16, message: &str) -> std::io::Result<()> {
    let body = format!(r#"{{"error":{{"code":"VALIDATION_ERROR","message":"{message}"}}}}"#);
    let headers = vec![("content-type", "application/json; charset=utf-8".to_string())];
    write_response(stream, &Response { status, headers, body: body.into_bytes() }, false, false)
}

fn write_response(stream: &mut TcpStream, response: &Response, keep_alive: bool, head_only: bool) -> std::io::Result<()> {
    let reason = match response.status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Entity",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    let mut head = format!("HTTP/1.1 {} {reason}\r\n", response.status);
    for (name, value) in &response.headers {
        // A value comes from data at times (an attachment's type): it must not add headers.
        let value: String = value.chars().filter(|c| !c.is_control()).collect();
        head += &format!("{name}: {value}\r\n");
    }
    head += &format!("content-length: {}\r\n", response.body.len());
    head += if keep_alive { "connection: keep-alive\r\n\r\n" } else { "connection: close\r\n\r\n" };
    let mut out = head.into_bytes();
    if !head_only {
        out.extend_from_slice(&response.body);
    }
    stream.write_all(&out)
}
