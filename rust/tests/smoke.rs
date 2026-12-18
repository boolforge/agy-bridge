//! The smoke test of the daemon: the routes, the native MCP and the 503 of a
//! dead CDP.  It runs the daemon exactly as it runs on the phone.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const PORT: u16 = 18787;
const CDP_PORT: u16 = 19999;

fn http(method: &str, path: &str, body: Option<&str>, token: Option<&str>) -> (u16, String) {
    let addr = format!("127.0.0.1:{}", PORT);
    let mut stream = TcpStream::connect(&addr).expect("the daemon does not answer");
    stream.set_read_timeout(Some(Duration::from_secs(20))).ok();
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
        method, path, addr
    );
    if let Some(t) = token {
        head.push_str(&format!("Authorization: Bearer {}\r\n", t));
    }
    if let Some(b) = body {
        head.push_str("Content-Type: application/json\r\n");
        head.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).expect("the request failed");
    if let Some(b) = body {
        stream.write_all(b.as_bytes()).expect("the body failed");
    }
    let mut text = String::new();
    let _ = stream.read_to_string(&mut text);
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

fn mcp(path: &str, message: &str, token: &str) -> String {
    let (code, body) = http("POST", path, Some(message), Some(token));
    assert_eq!(code, 200, "the route {} answered {}", path, code);
    body
}

#[test]
fn smoke() {
    let home = std::env::temp_dir().join(format!("agy-smoke-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&home);
    let state = home.join("state");
    let bin = env!("CARGO_BIN_EXE_agy-bridged");

    let mut child: Child = Command::new(bin)
        .env("AGY_BRIDGE_PORT", PORT.to_string())
        .env("THORIUM_CDP_PORT", CDP_PORT.to_string())
        .env("AGY_BRIDGE_STATE", state.to_string_lossy().to_string())
        .env("HOME", home.to_string_lossy().to_string())
        .env("PREFIX", home.join("usr").to_string_lossy().to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the daemon did not start");

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut health = String::new();
    while Instant::now() < deadline {
        if let Ok((200, body)) = std::panic::catch_unwind(|| http("GET", "/health", None, None)) {
            health = body;
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(health.contains("agy-bridged"), "the health does not answer: {}", health);
    assert!(health.contains("\"cdp_socket\""), "the health has no cdp_socket");
    assert!(health.contains("\"cdp_ok\""), "the health has no cdp_ok");
    println!("health: {}", health);

    let token = std::fs::read_to_string(state.join("token")).expect("no token");
    let token = token.trim().to_string();

    let (code, info) = http("GET", "/info", None, Some(&token));
    assert_eq!(code, 200);
    assert!(info.contains("\"cdp\""), "the info has no cdp");
    println!("info: {}", info);

    // the CDP of a browser that is not there: the diagnostic
    let (code, body) = http("GET", "/cdp/json/version", None, Some(&token));
    assert_eq!(code, 503, "the CDP answered {} instead of 503", code);
    assert!(body.contains("Thorium CDP unavailable"), "no diagnostic: {}", body);
    assert!(body.contains("\"socket\""), "no socket flag: {}", body);
    println!("cdp: HTTP {} {}", code, body);

    // the MCP of the device
    let tools = mcp("/mcp/device", r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#, &token);
    assert!(tools.contains("shell_exec"), "the device MCP has no shell_exec");
    println!("the device MCP answers");

    // the NATIVE MCP of the browser (no node, no python)
    for (path, marker) in [
        ("/mcp/thorium-devtools", "list_pages"),
        ("/mcp/thorium-superpowers", "thorium_tab_stats"),
    ] {
        let init = mcp(
            path,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            &token,
        );
        assert!(init.contains("protocolVersion"), "the initialize of {} failed", path);
        let tools = mcp(path, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#, &token);
        assert!(
            tools.contains(marker),
            "the native MCP {} has no {}",
            path,
            marker
        );
        println!("the native MCP {} answers ({} is there)", path, marker);
    }

    let _ = child.kill();
    let _ = std::fs::remove_dir_all(&home);
    println!("SMOKE_OK");
}
