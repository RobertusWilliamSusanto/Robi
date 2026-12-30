use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
    WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_RETRY_AFTER, WINHTTP_QUERY_STATUS_CODE,
};

use super::guards::WinHttpHandle;
use super::wide_null;

pub const MAX_RESPONSE_BYTES: usize = 512 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct HttpTimeouts {
    pub resolve_ms: i32,
    pub connect_ms: i32,
    pub send_ms: i32,
    pub receive_ms: i32,
}

impl HttpTimeouts {
    pub const CURRENCY: Self = Self {
        resolve_ms: 4_000,
        connect_ms: 5_000,
        send_ms: 5_000,
        receive_ms: 8_000,
    };
    pub const AI: Self = Self {
        resolve_ms: 4_000,
        connect_ms: 5_000,
        send_ms: 5_000,
        receive_ms: 15_000,
    };
    pub const UPDATE: Self = Self {
        resolve_ms: 4_000,
        connect_ms: 5_000,
        send_ms: 5_000,
        receive_ms: 5_000,
    };
    pub const LYRICS: Self = Self {
        resolve_ms: 4_000,
        connect_ms: 5_000,
        send_ms: 5_000,
        receive_ms: 6_000,
    };
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUrl {
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
    pub secure: bool,
}

#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
    pub retry_after_secs: Option<u64>,
}

pub fn parse_http_url(url: &str) -> Result<ParsedUrl, String> {
    let trimmed = url.trim();
    let (secure, rest, default_port) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r, 443u16)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r, 80u16)
    } else {
        return Err("Unsupported URL scheme.".to_string());
    };

    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].to_string()),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() {
        return Err("URL host is empty.".to_string());
    }

    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let parsed_port = p
            .parse::<u16>()
            .map_err(|_| "Invalid URL port.".to_string())?;
        (h.to_string(), parsed_port)
    } else {
        (authority.to_string(), default_port)
    };
    if host.is_empty() {
        return Err("URL host is empty.".to_string());
    }

    Ok(ParsedUrl {
        host,
        port,
        path_and_query,
        secure,
    })
}

pub fn http_request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeouts: HttpTimeouts,
    cancel: &AtomicBool,
) -> Result<HttpResponse, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("Request cancelled.".to_string());
    }
    let parsed = parse_http_url(url)?;

    let agent = wide_null(concat!("Robi/", env!("CARGO_PKG_VERSION")));
    // SAFETY: Prefers automatic Windows proxy detection; falls back to default proxy if unsupported.
    let raw_session = unsafe {
        WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            None,
            None,
            0,
        )
    };
    let raw_session = if raw_session.is_null() {
        // SAFETY: Fallback WinHttpOpen using default proxy configuration.
        unsafe {
            WinHttpOpen(
                PCWSTR(agent.as_ptr()),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                None,
                None,
                0,
            )
        }
    } else {
        raw_session
    };
    let session = WinHttpHandle::new(raw_session)
        .ok_or_else(|| "Unable to open HTTP session.".to_string())?;

    // SAFETY: Applies strict connect/send/receive timeouts on our session handle.
    unsafe {
        WinHttpSetTimeouts(
            session.raw(),
            timeouts.resolve_ms,
            timeouts.connect_ms,
            timeouts.send_ms,
            timeouts.receive_ms,
        )
    }
    .map_err(|_| "Unable to configure HTTP timeouts.".to_string())?;

    let host_w = wide_null(&parsed.host);
    // SAFETY: Connects to parsed host/port; wrapped in WinHttpHandle.
    let connect = WinHttpHandle::new(unsafe {
        WinHttpConnect(session.raw(), PCWSTR(host_w.as_ptr()), parsed.port, 0)
    })
    .ok_or_else(|| "Connection failed.".to_string())?;

    let method_w = wide_null(method);
    let path_w = wide_null(&parsed.path_and_query);
    let flags = if parsed.secure {
        WINHTTP_FLAG_SECURE
    } else {
        WINHTTP_OPEN_REQUEST_FLAGS(0)
    };
    // SAFETY: Opens request handle against connect handle; wrapped in WinHttpHandle.
    let request = WinHttpHandle::new(unsafe {
        WinHttpOpenRequest(
            connect.raw(),
            PCWSTR(method_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            None,
            None,
            std::ptr::null(),
            flags,
        )
    })
    .ok_or_else(|| "Unable to open HTTP request.".to_string())?;

    for &(k, v) in headers {
        let mut line = format!("{k}: {v}");
        let mut line_w: Vec<u16> = line.encode_utf16().collect();
        super::dpapi::volatile_zeroize_string(&mut line);
        // SAFETY: Valid UTF-16 header slice attached to live request handle.
        let add_res = unsafe {
            WinHttpAddRequestHeaders(
                request.raw(),
                &line_w,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
        };
        // Clear UTF-16 header copy unconditionally before checking the WinHTTP result.
        super::dpapi::volatile_zeroize_u16(&mut line_w);
        add_res.map_err(|_| "Unable to attach HTTP header.".to_string())?;
    }

    if cancel.load(Ordering::Acquire) {
        return Err("Request cancelled.".to_string());
    }

    let (opt_ptr, opt_len) = match body {
        Some(b) if !b.is_empty() => (Some(b.as_ptr().cast()), b.len() as u32),
        _ => (None, 0),
    };
    // SAFETY: body slice lives across synchronous WinHttpSendRequest.
    unsafe { WinHttpSendRequest(request.raw(), None, opt_ptr, opt_len, opt_len, 0) }
        .map_err(|_| "Network unreachable.".to_string())?;

    // SAFETY: Awaits HTTP response headers within configured receive timeout.
    unsafe { WinHttpReceiveResponse(request.raw(), std::ptr::null_mut()) }
        .map_err(|_| "Request timed out.".to_string())?;

    let status = query_status_code(request.raw()).unwrap_or(0);
    let retry_after_secs = if status == 429 {
        query_retry_after(request.raw())
    } else {
        None
    };

    let mut out = Vec::new();
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err("Request cancelled.".to_string());
        }
        let mut avail = 0u32;
        // SAFETY: Queries available response bytes into stack u32.
        if unsafe { WinHttpQueryDataAvailable(request.raw(), &mut avail) }.is_err() {
            return Err("Error reading response.".to_string());
        }
        if avail == 0 {
            break;
        }
        let to_read = (avail as usize).min(16 * 1024);
        if out.len() + to_read > MAX_RESPONSE_BYTES {
            return Err("Response exceeded 512 KB limit.".to_string());
        }
        let mut chunk = vec![0u8; to_read];
        let mut read = 0u32;
        // SAFETY: chunk has exact capacity matching to_read.
        if unsafe {
            WinHttpReadData(
                request.raw(),
                chunk.as_mut_ptr().cast(),
                to_read as u32,
                &mut read,
            )
        }
        .is_err()
        {
            return Err("Error reading response.".to_string());
        }
        if read == 0 {
            break;
        }
        out.extend_from_slice(&chunk[..read as usize]);
    }

    Ok(HttpResponse {
        status,
        body: out,
        retry_after_secs,
    })
}

fn query_status_code(req: *mut std::ffi::c_void) -> Option<u16> {
    let mut code = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let mut idx = 0u32;
    // SAFETY: Queries numeric HTTP status code into stack u32.
    unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            None,
            Some((&mut code as *mut u32).cast()),
            &mut len,
            &mut idx,
        )
    }
    .ok()?;
    Some(code as u16)
}

fn query_retry_after(req: *mut std::ffi::c_void) -> Option<u64> {
    let mut buf = [0u16; 32];
    let mut len = std::mem::size_of_val(&buf) as u32;
    let mut idx = 0u32;
    // SAFETY: Queries optional Retry-After header string into fixed UTF-16 buffer.
    unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_RETRY_AFTER,
            None,
            Some(buf.as_mut_ptr().cast()),
            &mut len,
            &mut idx,
        )
    }
    .ok()?;
    let count = (len as usize / 2).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..count]);
    text.trim().trim_end_matches('\0').parse::<u64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_and_localhost_http_urls() {
        let f =
            parse_http_url("https://api.frankfurter.dev/v2/rates?base=USD&quotes=IDR,EUR").unwrap();
        assert!(f.secure);
        assert_eq!(f.host, "api.frankfurter.dev");
        assert_eq!(f.port, 443);
        assert_eq!(f.path_and_query, "/v2/rates?base=USD&quotes=IDR,EUR");

        let o = parse_http_url("http://localhost:11434/v1/chat/completions").unwrap();
        assert!(!o.secure);
        assert_eq!(o.host, "localhost");
        assert_eq!(o.port, 11434);
        assert_eq!(o.path_and_query, "/v1/chat/completions");

        assert!(parse_http_url("ftp://example.com").is_err());
    }
}
