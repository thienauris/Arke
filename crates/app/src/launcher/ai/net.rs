//! HTTPS requests over WinHTTP (through `arke_remote::http`, as update checks do): Windows'
//! certificate store and proxy settings, nothing bundled.

use std::sync::atomic::{AtomicBool, Ordering};

use arke_remote::http::{Session, split_url};

/// Why a request did not give a 2xx answer.
pub(super) enum NetError {
    /// Not connected, bad URL, TLS...: the text says why.
    Connect(String),
    /// The server answered with this status and (the start of) this body.
    Status(u32, Vec<u8>),
}

/// Sends `method url` (with `body` when given) and calls `on_chunk` with each piece of a 2xx
/// body. Stops quietly when `cancel` is set.
pub(super) fn send(
    method: &str,
    url: &str,
    headers: &[&str],
    body: Option<&[u8]>,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(&[u8]),
) -> Result<(), NetError> {
    let parts = split_url(url).ok_or_else(|| NetError::Connect(format!("địa chỉ không hợp lệ: {url}")))?;
    let fail = |e: windows::core::Error| NetError::Connect(e.message());
    let session = Session::open("Arke-launcher/1.0 (https://github.com/thienauris/Arke)", None, 15_000).map_err(fail)?;
    let exchange = session.exchange(&parts, method).map_err(fail)?;
    for h in headers {
        exchange.add_header(h).map_err(fail)?;
    }
    let sent = match body {
        Some(b) => exchange.send_bytes(b),
        None => exchange.send_empty(),
    };
    sent.map_err(fail)?;
    exchange.receive().map_err(fail)?;
    let status = exchange.status().map_err(fail)?;
    let mut buf = vec![0u8; 16 * 1024];
    if status / 100 != 2 {
        let mut error_body = Vec::new();
        while error_body.len() < 64 * 1024 {
            match exchange.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => error_body.extend_from_slice(&buf[..n]),
            }
        }
        return Err(NetError::Status(status, error_body));
    }
    while !cancel.load(Ordering::Relaxed) {
        let n = exchange.read(&mut buf).map_err(fail)?;
        if n == 0 {
            break;
        }
        on_chunk(&buf[..n]);
    }
    Ok(())
}

/// Cuts a byte stream into lines (server-sent events arrive in arbitrary pieces).
#[derive(Default)]
pub(super) struct LineSplitter {
    pending: Vec<u8>,
}

impl LineSplitter {
    /// Adds a piece; returns the lines it completed (without `\n` or `\r\n`).
    pub(super) fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.pending.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(end) = self.pending.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            lines.push(line.trim_end_matches(['\n', '\r']).to_owned());
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::LineSplitter;

    #[test]
    fn lines_join_across_pieces_and_keep_utf8() {
        let mut s = LineSplitter::default();
        assert!(s.push(b"data: {\"a\":\"x").is_empty());
        let bytes = "ế\"}\r\ndata: 2\n".as_bytes();
        // split a multi-byte character across two pieces
        let (a, b) = bytes.split_at(1);
        assert!(s.push(a).is_empty());
        assert_eq!(s.push(b), vec!["data: {\"a\":\"xế\"}".to_owned(), "data: 2".to_owned()]);
    }
}
