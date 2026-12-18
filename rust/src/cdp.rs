//! The CDP client of the daemon: HTTP and WebSocket to the browser, with NO
//! dependencies (no python, no node, no library).
//!
//! The daemon talks to the browser of Thorium directly, so the CDP of the
//! bridge does not depend on the directory of the app.  The port is the one
//! that the flags file turns on (the file that Chromium reads on Android).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// The TCP port of the DevTools of the browser.  The abstract socket of
/// Android (@chrome_devtools_remote) cannot be reached from Rust without
/// the linux-only API of the standard library, so the browser is reached by
/// its TCP port, which the flags file turns on (it is written in
/// /data/local/tmp/chrome-command-line, the file that Chromium reads on
/// Android).
pub fn tcp_port() -> u16 {
    std::env::var("THORIUM_CDP_TCP_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(9333)
}

/// Connect to the browser (None when it is not there).
pub fn connect() -> Option<TcpStream> {
    TcpStream::connect(("127.0.0.1", tcp_port())).ok()
}

/// True when the browser is serving its DevTools.
pub fn socket_present() -> bool {
    if connect().is_some() {
        return true;
    }
    // the abstract socket is still a good sign (it exists even when the TCP
    // port was not opened)
    std::fs::read_to_string("/proc/net/unix")
        .map(|s| s.contains("chrome_devtools_remote"))
        .unwrap_or(false)
}

// --------------------------------------------------------------------- SHA-1
/// SHA-1, written here because the crate has NO dependencies.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for i in 0..5 {
        out[i * 4..i * 4 + 4].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

/// base64, written here because the crate has NO dependencies.
fn base64(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn random_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut buf);
    }
    buf
}

// ----------------------------------------------------------------- WebSocket
/// A WebSocket client (the RFC 6455 handshake and the frames), without any
/// dependency: the handshake needs SHA-1 and base64, both written here.
pub struct Ws {
    stream: TcpStream,
}

/// The handshake and the connection to a target of the browser.
impl Ws {
    pub fn open(path: &str) -> Result<Ws, String> {
        let mut stream = connect().ok_or_else(|| "the browser does not serve the DevTools socket".to_string())?;
        let key = base64(&random_bytes(16));
        let host = format!("127.0.0.1:{}", tcp_port());
        let request = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\n\r\n",
            path, host, key
        );
        stream
            .write_all(request.as_bytes())
            .map_err(|e| format!("the handshake could not be written: {}", e))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .ok();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            let n = stream.read(&mut byte).map_err(|e| format!("the handshake failed: {}", e))?;
            if n == 0 {
                return Err("the browser closed the socket".to_string());
            }
            head.push(byte[0]);
            if head.len() > 16384 {
                return Err("the handshake is too long".to_string());
            }
        }
        let text = String::from_utf8_lossy(&head).to_string();
        if !text.starts_with("HTTP/1.1 101") {
            return Err(format!("the handshake was refused: {}", text.lines().next().unwrap_or("")));
        }
        // the accept key proves that the peer is a WebSocket
        let accept = base64(&sha1(
            format!("{}258EAFA5-E914-47DA-95CA-C5AB0DC85B11", key).as_bytes(),
        ));
        let ok = text
            .to_ascii_lowercase()
            .contains(&format!("sec-websocket-accept: {}", accept.to_ascii_lowercase()));
        if !ok {
            return Err("the accept key does not match".to_string());
        }
        stream.set_read_timeout(Some(Duration::from_secs(30))).ok();
        Ok(Ws { stream })
    }

    /// Send a text frame (the client masks it, as the RFC says).
    pub fn send_text(&mut self, text: &str) -> Result<(), String> {
        let payload = text.as_bytes();
        let mut frame: Vec<u8> = Vec::with_capacity(payload.len() + 14);
        frame.push(0x81); // FIN + text
        let mask = random_bytes(4);
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | len as u8);
        } else if len <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        self.stream
            .write_all(&frame)
            .map_err(|e| format!("the frame could not be written: {}", e))
    }

    /// Read one frame.  Returns (opcode, payload).
    fn read_frame(&mut self) -> Result<(u8, Vec<u8>), String> {
        let mut head = [0u8; 2];
        self.read_exact(&mut head)?;
        let opcode = head[0] & 0x0f;
        let masked = head[1] & 0x80 != 0;
        let mut len = (head[1] & 0x7f) as usize;
        if len == 126 {
            let mut ext = [0u8; 2];
            self.read_exact(&mut ext)?;
            len = u16::from_be_bytes(ext) as usize;
        } else if len == 127 {
            let mut ext = [0u8; 8];
            self.read_exact(&mut ext)?;
            len = u64::from_be_bytes(ext) as usize;
        }
        let mut mask = [0u8; 4];
        if masked {
            self.read_exact(&mut mask)?;
        }
        if len > 32 * 1024 * 1024 {
            return Err("the frame is too big".to_string());
        }
        let mut payload = vec![0u8; len];
        self.read_exact(&mut payload)?;
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        Ok((opcode, payload))
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), String> {
        let mut filled = 0;
        while filled < buf.len() {
            let n = self
                .stream
                .read(&mut buf[filled..])
                .map_err(|e| format!("the read failed: {}", e))?;
            if n == 0 {
                return Err("the browser closed the socket".to_string());
            }
            filled += n;
        }
        Ok(())
    }

    /// Read the frames until one answers the id, and return its text.
    pub fn read_answer(&mut self, id: u64) -> Result<String, String> {
        let needle = format!("\"id\":{}", id);
        for _ in 0..512 {
            let (opcode, payload) = self.read_frame()?;
            match opcode {
                0x8 => return Err("the browser closed the WebSocket".to_string()),
                0x9 => continue,
                0xA => continue,
                _ => {}
            }
            let text = String::from_utf8_lossy(&payload).to_string();
            if text.contains(&needle) {
                return Ok(text);
            }
        }
        Err("the browser did not answer".to_string())
    }
}

// ---------------------------------------------------------------- HTTP + CDP
/// An HTTP GET over the socket of the browser (the DevTools HTTP API).
pub fn http_get(path: &str, timeout: Duration) -> Result<String, String> {
    let mut stream = connect().ok_or_else(|| "the browser does not serve the DevTools socket".to_string())?;
    stream.set_read_timeout(Some(timeout)).ok();
    stream.set_write_timeout(Some(timeout)).ok();
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: chrome_devtools_remote\r\nUser-Agent: agy-bridged\r\nConnection: close\r\n\r\n",
        path
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("the request could not be written: {}", e))?;
    let mut text = String::new();
    stream
        .read_to_string(&mut text)
        .map_err(|e| format!("the answer could not be read: {}", e))?;
    match text.find("\r\n\r\n") {
        Some(i) => Ok(text[i + 4..].to_string()),
        None => Err("the answer has no body".to_string()),
    }
}

/// A CDP call over the WebSocket of a target.  Returns the answer.
pub fn cdp_call(ws_path: &str, id: u64, method: &str, params_json: &str) -> Result<String, String> {
    let mut ws = Ws::open(ws_path)?;
    let request = format!(
        "{{\"id\":{},\"method\":\"{}\",\"params\":{}}}",
        id, method, params_json
    );
    ws.send_text(&request)?;
    ws.read_answer(id)
}

/// The list of the targets of the browser (the tabs).
pub fn list_targets() -> Result<String, String> {
    http_get("/json/list", Duration::from_secs(10))
}

/// The version of the browser.
pub fn version() -> Result<String, String> {
    http_get("/json/version", Duration::from_secs(10))
}
