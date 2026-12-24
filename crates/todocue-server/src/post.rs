//! One small JSON request to somebody else's server. On Windows through WinHTTP, which brings the
//! system's certificates and proxy settings and adds nothing to the program's size.

/// The status and the first few kilobytes of the reply. Redirects are not followed.
#[cfg(not(windows))]
pub fn json(_url: &str, _body: &str) -> Result<(u16, String), String> {
    Err("not supported on this system".into())
}

#[cfg(windows)]
pub fn json(url: &str, body: &str) -> Result<(u16, String), String> {
    use std::{ffi::c_void, ptr::null};
    use windows_sys::Win32::Networking::WinHttp::*;

    const REPLY_LIMIT: usize = 4096;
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

    let (scheme, rest) = url.split_once("://").ok_or("bad address")?;
    let (server, path) = rest.find('/').map_or((rest, "/"), |at| rest.split_at(at));
    let secure = scheme == "https";
    let (host, port) = match server.split_once(':') {
        Some((host, port)) => (host, port.parse().map_err(|_| "bad address")?),
        None => (server, if secure { 443 } else { 80 }),
    };
    let headers = wide("Content-Type: application/json; charset=utf-8");
    let length = u32::try_from(body.len()).map_err(|_| "too long")?;
    // Plain http only ever goes to the local network, where a proxy would be in the way.
    let access = if secure { WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY } else { WINHTTP_ACCESS_TYPE_NO_PROXY };
    // SAFETY: every string is NUL-terminated and outlives its call, every buffer is as long as it is
    // said to be, and handles are closed in reverse order when they go out of scope.
    unsafe {
        let session = open(WinHttpOpen(wide("TodoCue").as_ptr(), access, null(), null(), 0), "no connection")?;
        done(WinHttpSetTimeouts(session.0, 5_000, 5_000, 10_000, 10_000), "no connection")?;
        let connection = open(WinHttpConnect(session.0, wide(host).as_ptr(), port, 0), "no connection")?;
        let flags = if secure { WINHTTP_FLAG_SECURE } else { 0 };
        let (verb, object) = (wide("POST"), wide(path));
        let request = open(WinHttpOpenRequest(connection.0, verb.as_ptr(), object.as_ptr(), null(), null(), null(), flags), "no connection")?;
        let features: u32 = WINHTTP_DISABLE_REDIRECTS;
        done(WinHttpSetOption(request.0, WINHTTP_OPTION_DISABLE_FEATURE, (&raw const features).cast(), 4), "no connection")?;
        done(WinHttpSendRequest(request.0, headers.as_ptr(), u32::MAX, body.as_ptr().cast(), length, length, 0), "no answer")?;
        done(WinHttpReceiveResponse(request.0, std::ptr::null_mut()), "no answer")?;
        let (mut status, mut size) = (0u32, 4u32);
        let query = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        done(WinHttpQueryHeaders(request.0, query, null(), (&raw mut status).cast(), &mut size, std::ptr::null_mut()), "no answer")?;
        let mut reply = Vec::new();
        while reply.len() < REPLY_LIMIT {
            let (mut chunk, mut read) = ([0u8; 1024], 0u32);
            done(WinHttpReadData(request.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read), "no answer")?;
            if read == 0 {
                break;
            }
            reply.extend_from_slice(&chunk[..read as usize]);
        }
        Ok((status as u16, String::from_utf8_lossy(&reply).into_owned()))
    }
}
