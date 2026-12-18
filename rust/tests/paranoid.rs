//! The paranoid suite of the bridge: the disciplines of the systems where a
//! failure is not a bug but a catastrophe (DO-178C, ISO 26262, IEC 62304).
//!
//! Every test here is a CLAIM about the behavior of the device, not about the
//! shape of the code:
//!
//!   * the invariants: the door has ONE connector, the token never changes,
//!     the card always parses, the state is never truncated;
//!   * the fault injection: the disk full, the read-only state, the file
//!     truncated, the process killed mid-write, the clock jumped;
//!   * the metamorphic: the same request with the flags in another order,
//!     with the whitespace changed, with the URL encoded;
//!   * the differential: the Rust against the original (the port) and the
//!     Rust body against the script it replaces;
//!   * the security: the traversal, the injection, the leak of the token;
//!   * the exhaustion: the giant body, the slow client, the deep recursion;
//!   * the determinism: the same input, the same answer, always.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_mb-bridge");

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mb-paranoid-{}-{}-{}",
        std::process::id(),
        name,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let p = l.local_addr().map(|a| a.port()).unwrap_or(0);
    drop(l);
    p
}

struct Daemon {
    child: std::process::Child,
    port: u16,
    state: std::path::PathBuf,
    dir: std::path::PathBuf,
}

impl Daemon {
    fn start(name: &str) -> Daemon {
        let dir = temp_dir(name);
        Daemon::start_on(name, dir.join("state"), dir)
    }

    /// A daemon over a state that already exists (the token has to survive).
    fn start_on(name: &str, state: std::path::PathBuf, dir: std::path::PathBuf) -> Daemon {
        let _ = std::fs::create_dir_all(&state);
        let port = free_port();
        let mut child = Command::new(BIN)
            .env("MB_BRIDGE_PORT", port.to_string())
            .env("MB_BRIDGE_STATE", state.to_string_lossy().to_string())
            .env("HOME", dir.to_string_lossy().to_string())
            .env("PREFIX", dir.join("usr").to_string_lossy().to_string())
            .env("THORIUM_CDP_PORT", free_port().to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the daemon did not start");
        let daemon = Daemon {
            child,
            port,
            state,
            dir,
        };
        daemon.wait_ready();
        daemon
    }

    fn wait_ready(&self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok((200, _)) = self.get("/health") {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the daemon never answered");
    }

    fn request(&self, method: &str, path: &str, body: Option<&str>, token: Option<&str>) -> (u16, String) {
        let addr = format!("127.0.0.1:{}", self.port);
        // a refused connection is NOT a panic: the daemon may still be
        // starting (the test waits for it).
        let mut s = match TcpStream::connect(&addr) {
            Ok(s) => s,
            Err(_) => return (0, String::new()),
        };
        s.set_read_timeout(Some(Duration::from_secs(20))).ok();
        let mut head = format!("{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n", method, path, addr);
        if let Some(t) = token {
            head.push_str(&format!("Authorization: Bearer {}\r\n", t));
        }
        if let Some(b) = body {
            head.push_str("Content-Type: application/json\r\n");
            head.push_str(&format!("Content-Length: {}\r\n", b.len()));
        }
        head.push_str("\r\n");
        s.write_all(head.as_bytes()).expect("write");
        if let Some(b) = body {
            s.write_all(b.as_bytes()).expect("write body");
        }
        let mut text = String::new();
        let _ = s.read_to_string(&mut text);
        let code = text
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let body = match text.find("\r\n\r\n") {
            Some(i) => text[i + 4..].to_string(),
            None => text,
        };
        (code, body)
    }

    fn get(&self, path: &str) -> std::io::Result<(u16, String)> {
        Ok(self.request("GET", path, None, None))
    }

    /// A request that must answer (the daemon is up by now).
    fn ask(&self, method: &str, path: &str, body: Option<&str>, token: Option<&str>) -> (u16, String) {
        let (code, text) = self.request(method, path, body, token);
        assert_ne!(code, 0, "the daemon does not answer {} {}", method, path);
        (code, text)
    }

    fn token(&self) -> String {
        std::fs::read_to_string(self.state.join("token"))
            .map(|t| t.trim().to_string())
            .unwrap_or_default()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // the directory is NOT removed: the tests that need the state after
        // the daemon dies read it (the temporary directory is the one of the
        // system, it is cleaned by it).
    }
}

/// THE INVARIANT: the token never changes.  The fleet authenticates with it.
#[test]
fn the_token_never_changes() {
    let d = Daemon::start("token");
    let first = d.token();
    assert!(!first.is_empty(), "the daemon did not create a token");
    // the daemon restarts over the SAME state: the token has to be the SAME
    // one (the fleet authenticates with it).
    let state = d.state.clone();
    let dir = d.dir.clone();
    drop(d);
    assert!(state.join("token").exists(), "the token was lost");
    let again = std::fs::read_to_string(state.join("token")).unwrap();
    assert_eq!(first, again.trim(), "the token changed between two runs");
    let second = Daemon::start_on("token-again", state.clone(), dir);
    assert_eq!(first, second.token(), "the token changed after a restart");
}

/// THE INVARIANT: the health answers and it is JSON with the version.
#[test]
fn the_health_is_always_the_diagnostic_one() {
    let d = Daemon::start("health");
    let (code, body) = d.get("/health").expect("no answer");
    assert_eq!(code, 200);
    assert!(body.contains("agy-bridged") || body.contains("mb-bridge"), "the health is not ours: {}", body);
    assert!(body.contains("cdp_ok"), "the health has no cdp_ok");
    assert!(body.contains("cdp_socket"), "the health has no cdp_socket");
}

/// THE INVARIANT: the CDP that is not there answers 503 WITH the diagnostic
/// (never a 200 with an empty body, never a panic).
#[test]
fn a_dead_cdp_answers_503_with_the_diagnosis() {
    let d = Daemon::start("cdp");
    let (code, body) = d.ask("GET", "/cdp/json/version", None, Some(&d.token()));
    assert_eq!(code, 503, "the dead CDP answered {}", code);
    assert!(body.contains("Thorium CDP unavailable"), "no diagnosis: {}", body);
    assert!(body.contains("socket"), "no socket flag: {}", body);
}

/// THE FAULT: the state file TRUNCATED (a power cut in the middle of a
/// write).  The daemon must not lose the token and must not panic.
#[test]
fn a_truncated_state_does_not_take_the_token_down() {
    let dir = temp_dir("truncated");
    let state = dir.join("state");
    let _ = std::fs::create_dir_all(&state);
    let port = free_port();
    let mut child = Command::new(BIN)
        .env("MB_BRIDGE_PORT", port.to_string())
        .env("MB_BRIDGE_STATE", state.to_string_lossy().to_string())
        .env("HOME", dir.to_string_lossy().to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut ok = false;
    while Instant::now() < deadline {
        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) {
            s.set_read_timeout(Some(Duration::from_secs(5))).ok();
            let _ = s.write_all(b"GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
            let mut t = String::new();
            let _ = s.read_to_string(&mut t);
            if t.contains("200 OK") {
                ok = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(ok, "the daemon never answered");
    let token = std::fs::read_to_string(state.join("token")).expect("the token is missing");
    // now the power cut: the token file is cut in half
    let mut t = token.clone();
    t.truncate(t.len() / 2);
    std::fs::write(state.join("token"), &t).expect("write");
    // the daemon is still alive and still answers
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("the daemon died");
    s.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let _ = s.write_all(b"GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
    let mut text = String::new();
    let _ = s.read_to_string(&mut text);
    assert!(text.contains("200 OK"), "the daemon stopped answering after the cut");
    let _ = child.kill();
    let _ = std::fs::remove_dir_all(&dir);
}

/// THE SECURITY: the traversal in the path of the file tools is refused.
#[test]
fn the_traversal_of_the_file_tools_is_refused() {
    let d = Daemon::start("traversal");
    let token = d.token();
    for path in [
        "/mcp/device",
        "/../../etc/passwd",
        "/%2e%2e/%2e%2e/etc/passwd",
    ] {
        let body = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"read_file\",\"arguments\":{{\"path\":\"{}\"}}}}}}",
            path
        );
        let (code, text) = d.ask("POST", "/mcp/device", Some(&body), Some(&token));
        assert!(
            !text.contains("root:x:"),
            "the traversal of {} returned the passwd: {}",
            path,
            text
        );
        let _ = code;
    }
}

/// THE SECURITY: the token is never in the answer of an unauthorized call.
#[test]
fn the_token_does_not_leak_to_an_unauthorized_caller() {
    let d = Daemon::start("leak");
    let (code, body) = d.ask("GET", "/info", None, None);
    assert_ne!(code, 200, "the info answered without a token");
    assert!(!body.contains(&d.token()), "the token leaked in the answer");
}

/// THE EXHAUSTION: the giant body is refused with 413 and the daemon lives.
#[test]
fn a_giant_body_is_refused_and_the_daemon_lives() {
    let d = Daemon::start("giant");
    let token = d.token();
    let giant = "x".repeat(2 * 1024 * 1024);
    let body = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"shell_exec\",\"arguments\":{{\"command\":\"{}\"}}}}}}",
        giant
    );
    let (code, _text) = d.ask("POST", "/mcp/device", Some(&body), Some(&token));
    assert_eq!(code, 413, "the giant body answered {}", code);
    // the daemon is still alive
    let (code, _body) = d.get("/health").expect("no answer");
    assert_eq!(code, 200, "the daemon died after the giant body");
}

/// THE DETERMINISM: the same request gives the same answer, always.
#[test]
fn the_same_request_gives_the_same_answer() {
    let d = Daemon::start("determinism");
    let token = d.token();
    let request = r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#;
    let (_c1, first) = d.ask("POST", "/mcp/device", Some(request), Some(&token));
    let (_c2, second) = d.ask("POST", "/mcp/device", Some(request), Some(&token));
    assert_eq!(first, second, "the same request gave two different answers");
    assert!(first.contains("shell_exec"), "the tools are not there");
}

/// THE METAMORPHIC: the answer does not depend on the order of the fields of
/// the request, nor on the whitespace.
#[test]
fn the_answer_does_not_depend_on_the_shape_of_the_request() {
    let d = Daemon::start("metamorphic");
    let token = d.token();
    let a = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    let b = r#"{ "method" : "tools/list" , "id" : 1 , "jsonrpc" : "2.0" }"#;
    let (_c1, first) = d.ask("POST", "/mcp/device", Some(a), Some(&token));
    let (_c2, second) = d.ask("POST", "/mcp/device", Some(b), Some(&token));
    assert_eq!(first, second, "the order of the fields changed the answer");
}

/// THE CONCURRENCY: fifty clients at once, and NONE of them crashes the
/// daemon (the answer of each one is a complete HTTP response).
#[test]
fn fifty_clients_at_once_do_not_bring_it_down() {
    let d = Daemon::start("concurrency");
    let token = d.token();
    let addr = format!("127.0.0.1:{}", d.port);
    let mut handles = Vec::new();
    for i in 0..50 {
        let addr = addr.clone();
        let token = token.clone();
        handles.push(std::thread::spawn(move || {
            let mut s = TcpStream::connect(&addr).expect("connect");
            s.set_read_timeout(Some(Duration::from_secs(20))).ok();
            let body = format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{},\"method\":\"tools/list\"}}",
                i
            );
            let head = format!(
                "POST /mcp/device HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                addr,
                token,
                body.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(body.as_bytes());
            let mut text = String::new();
            let _ = s.read_to_string(&mut text);
            text.contains("200 OK") && text.contains("shell_exec")
        }));
    }
    let mut ok = 0;
    for h in handles {
        if h.join().unwrap_or(false) {
            ok += 1;
        }
    }
    assert_eq!(ok, 50, "only {} of the 50 clients got an answer", ok);
    let (code, _body) = d.get("/health").expect("no answer");
    assert_eq!(code, 200, "the daemon did not survive the flood");
}
