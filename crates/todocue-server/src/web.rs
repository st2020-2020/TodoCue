//! One request to somebody else's server. On Windows through WinHTTP, which brings the system's
//! certificates and proxy settings and adds nothing to the program's size.

pub struct Request<'r> {
    pub method: &'r str,
    /// `https://host[:port]/path`; anything outside ASCII is escaped here.
    pub url: &'r str,
    /// `Name: value`, one to a line.
    pub headers: String,
    pub body: &'r [u8],
    /// Of the reply: the rest is not read.
    pub limit: usize,
    /// For each step of the answer.
    pub timeout_ms: i32,
}

/// A small JSON message: the status and the first few kilobytes of the reply.
pub fn json(url: &str, body: &str) -> Result<(u16, String), String> {
    let headers = "Content-Type: application/json; charset=utf-8".into();
    let (status, reply) = send(&Request { method: "POST", url, headers, body: body.as_bytes(), limit: 4096, timeout_ms: 10_000 })?;
    Ok((status, String::from_utf8_lossy(&reply).into_owned()))
}

/// The status and the reply. Redirects are not followed.
#[cfg(not(windows))]
pub fn send(_request: &Request) -> Result<(u16, Vec<u8>), String> {
    Err("not supported on this system".into())
}

#[cfg(windows)]
pub fn send(request: &Request) -> Result<(u16, Vec<u8>), String> {
    use std::{ffi::c_void, ptr::null};
    use windows_sys::Win32::Networking::WinHttp::*;

    struct Handle(*mut c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: only ever holds a handle WinHTTP gave us, closed once.
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let failed = |what: &str| format!("{what} ({})", std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
    let open = |handle: *mut c_void, what: &str| if handle.is_null() { Err(failed(what)) } else { Ok(Handle(handle)) };
    let done = |ok: i32, what: &str| if ok == 0 { Err(failed(what)) } else { Ok(()) };

    let (scheme, rest) = request.url.split_once("://").ok_or("bad address")?;
    let (server, path) = rest.find('/').map_or((rest, "/"), |at| rest.split_at(at));
    let path: String = path.bytes().map(|b| if b.is_ascii_graphic() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let secure = scheme == "https";
    let (host, port) = match server.split_once(':') {
        Some((host, port)) => (host, port.parse().map_err(|_| "bad address")?),
        None => (server, if secure { 443 } else { 80 }),
    };
    let headers = wide(&request.headers.replace('\n', "\r\n"));
    let length = u32::try_from(request.body.len()).map_err(|_| "too long")?;
    // Plain http only ever goes to the local network, where a proxy would be in the way.
    let access = if secure { WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY } else { WINHTTP_ACCESS_TYPE_NO_PROXY };
    // SAFETY: every string is NUL-terminated and outlives its call, every buffer is as long as it is
    // said to be, and handles are closed in reverse order when they go out of scope.
    unsafe {
        let session = open(WinHttpOpen(wide("TodoCue").as_ptr(), access, null(), null(), 0), "no connection")?;
        done(WinHttpSetTimeouts(session.0, 5_000, 5_000, request.timeout_ms, request.timeout_ms), "no connection")?;
        let connection = open(WinHttpConnect(session.0, wide(host).as_ptr(), port, 0), "no connection")?;
        let flags = if secure { WINHTTP_FLAG_SECURE } else { 0 };
        let (verb, object) = (wide(request.method), wide(&path));
        let call = open(WinHttpOpenRequest(connection.0, verb.as_ptr(), object.as_ptr(), null(), null(), null(), flags), "no connection")?;
        let features: u32 = WINHTTP_DISABLE_REDIRECTS;
        done(WinHttpSetOption(call.0, WINHTTP_OPTION_DISABLE_FEATURE, (&raw const features).cast(), 4), "no connection")?;
        done(WinHttpSendRequest(call.0, headers.as_ptr(), u32::MAX, request.body.as_ptr().cast(), length, length, 0), "no answer")?;
        done(WinHttpReceiveResponse(call.0, std::ptr::null_mut()), "no answer")?;
        let (mut status, mut size) = (0u32, 4u32);
        let query = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        done(WinHttpQueryHeaders(call.0, query, null(), (&raw mut status).cast(), &mut size, std::ptr::null_mut()), "no answer")?;
        let mut reply = Vec::new();
        let mut chunk = vec![0u8; request.limit.min(64 * 1024)];
        while reply.len() < request.limit {
            let mut read = 0u32;
            done(WinHttpReadData(call.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read), "no answer")?;
            if read == 0 {
                break;
            }
            reply.extend_from_slice(&chunk[..read as usize]);
        }
        reply.truncate(request.limit);
        Ok((status as u16, reply))
    }
}
