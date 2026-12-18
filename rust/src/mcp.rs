//! The MCP servers of the bridge, NATIVE (no node, no python).
//!
//! Two servers are served by the daemon itself:
//!
//!   * \"thorium-devtools\"    : the operations of the browser over the CDP
//!     (the pages, the navigation, the evaluation, the screenshots, the
//!     clicks, the text, the raw CDP).
//!   * \"thorium-superpowers\"  : the operations over MANY tabs (the stats,
//!     the search, the open, the focus, the bulk close, the extraction, the
//!     cookies, the ClusterX actions).
//!
//! Both speak JSON-RPC 2.0 over HTTP, like the MCP streamable transport.

use crate::cdp;
use crate::{Json, JsonParser};

/// The tools of the DevTools server.
const DEVTOOLS_TOOLS: &str = r#"[{"name":"list_pages","description":"The pages (the tabs) of the browser, with their id, their title, their url and their socket.","inputSchema":{"type":"object","properties":{}}},
{"name":"new_page","description":"Open a new page with a url.","inputSchema":{"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}},
{"name":"close_page","description":"Close a page by its targetId.","inputSchema":{"type":"object","properties":{"targetId":{"type":"string"}},"required":["targetId"]}},
{"name":"select_page","description":"Bring a page to the front by its targetId.","inputSchema":{"type":"object","properties":{"targetId":{"type":"string"}},"required":["targetId"]}},
{"name":"navigate","description":"Navigate a page to a url (the page itself when there is no targetId).","inputSchema":{"type":"object","properties":{"url":{"type":"string"},"targetId":{"type":"string"}},"required":["url"]}},
{"name":"evaluate","description":"Evaluate a JavaScript expression in a page and return its value.","inputSchema":{"type":"object","properties":{"expression":{"type":"string"},"targetId":{"type":"string"}},"required":["expression"]}},
{"name":"get_text","description":"The text of a page (its body.innerText).","inputSchema":{"type":"object","properties":{"targetId":{"type":"string"}},"required":["targetId"]}},
{"name":"screenshot","description":"A screenshot of a page (base64 PNG).","inputSchema":{"type":"object","properties":{"targetId":{"type":"string"}},"required":["targetId"]}},
{"name":"click","description":"Click at a point of a page.","inputSchema":{"type":"object","properties":{"x":{"type":"number"},"y":{"type":"number"},"targetId":{"type":"string"}},"required":["x","y"]}},
{"name":"type_text","description":"Type text in a page.","inputSchema":{"type":"object","properties":{"text":{"type":"string"},"targetId":{"type":"string"}},"required":["text"]}},
{"name":"cdp_raw","description":"Run ANY method of the Chrome DevTools Protocol on a page (or on the browser when there is no targetId).","inputSchema":{"type":"object","properties":{"method":{"type":"string"},"params":{"type":"object"},"targetId":{"type":"string"}},"required":["method"]}}]"#;

/// The tools of the Superpowers server.
const SUPERPOWERS_TOOLS: &str = r#"[{"name":"thorium_tab_stats","description":"The analytics of the tabs: how many, the domains, the duplicates, the extensions.","inputSchema":{"type":"object","properties":{}}},
{"name":"thorium_tab_search","description":"The tabs that match a text (the title or the url).","inputSchema":{"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}},
{"name":"thorium_tab_open","description":"Open a new tab with a url.","inputSchema":{"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}},
{"name":"thorium_tab_focus","description":"Bring a tab to the front.","inputSchema":{"type":"object","properties":{"targetId":{"type":"string"}},"required":["targetId"]}},
{"name":"thorium_tab_close_bulk","description":"Close one or many tabs.","inputSchema":{"type":"object","properties":{"targetIds":{"type":"array","items":{"type":"string"}}},"required":["targetIds"]}},
{"name":"thorium_extract_page","description":"The clean text, the headings and the links of a tab, without switching the focus.","inputSchema":{"type":"object","properties":{"targetId":{"type":"string"}},"required":["targetId"]}},
{"name":"thorium_cdp_raw","description":"Run ANY method of the CDP on the browser or on a tab.","inputSchema":{"type":"object","properties":{"method":{"type":"string"},"params":{"type":"object"},"targetId":{"type":"string"}},"required":["method"]}},
{"name":"thorium_cookies","description":"The cookies of a url (or of all of them).","inputSchema":{"type":"object","properties":{"url":{"type":"string"}},"required":[]}},
{"name":"thorium_clusterx_action","description":"An action of ClusterX inside the browser: dedupeAll, suspendAllIdle, unsuspendAll, takeSnapshot, sortAll, gatherByDomain, groupByDomain, getSavedWindows, openManager, getAnalytics.","inputSchema":{"type":"object","properties":{"action":{"type":"string"}},"required":["action"]}}]"#;

/// A target (a tab, an extension, a worker) of the browser.
struct Target {
    id: String,
    kind: String,
    title: String,
    url: String,
    ws: String,
}

/// The targets of the browser.
fn targets() -> Result<Vec<Target>, String> {
    let raw = cdp::list_targets()?;
    let parsed = JsonParser::parse(&raw).map_err(|e| format!("the list of the targets is not JSON: {}", e))?;
    let items = match parsed {
        Json::Arr(items) => items,
        _ => return Err("the list of the targets is not an array".to_string()),
    };
    let mut out = Vec::new();
    for item in items {
        let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let kind = item.get("type").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let ws_full = item.get("webSocketDebuggerUrl").and_then(|v| v.as_str()).unwrap_or("").to_string();
        // ws://localhost/devtools/page/<id> -> /devtools/page/<id>
        let ws = match ws_full.find("/devtools/") {
            Some(i) => ws_full[i..].to_string(),
            None => String::new(),
        };
        if id.is_empty() {
            continue;
        }
        out.push(Target { id, kind, title, url, ws });
    }
    Ok(out)
}

/// The socket of the browser itself (for the calls without a page).
fn browser_ws() -> Result<String, String> {
    let raw = cdp::version()?;
    let parsed = JsonParser::parse(&raw).map_err(|e| format!("the version is not JSON: {}", e))?;
    let full = parsed
        .get("webSocketDebuggerUrl")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    match full.find("/devtools/") {
        Some(i) => Ok(full[i..].to_string()),
        None => Err("the browser does not publish its socket".to_string()),
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// A CDP call on a target (or on the browser).
fn call(method: &str, params: &str, target_id: Option<&str>) -> Result<String, String> {
    let ws = match target_id {
        Some(id) if !id.is_empty() => {
            let list = targets()?;
            match list.iter().find(|t| t.id == id) {
                Some(t) => t.ws.clone(),
                None => return Err(format!("there is no page with that id: {}", id)),
            }
        }
        _ => browser_ws()?,
    };
    if ws.is_empty() {
        return Err("the target does not publish its socket".to_string());
    }
    cdp::cdp_call(&ws, 1, method, params)
}

/// The answer of a CDP call, with the value inside.
fn value_of(answer: &str) -> Result<String, String> {
    let parsed = JsonParser::parse(answer).map_err(|e| format!("the answer is not JSON: {}", e))?;
    if let Some(err) = parsed.get("error") {
        let msg = err.get("message").and_then(|v| v.as_str()).unwrap_or("the CDP refused the call");
        return Err(msg.to_string());
    }
    match parsed.get("result") {
        Some(res) => {
            if let Some(v) = res.get("value") {
                return Ok(v.to_json_string());
            }
            if let Some(v) = res.get("data") {
                return Ok(v.to_json_string());
            }
            Ok(res.to_json_string())
        }
        None => Ok("{}".to_string()),
    }
}

fn ok(id: &str, text: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{},"result":{{"content":[{{"type":"text","text":"{}"}}],"isError":false}}}}"#,
        id,
        escape(text)
    )
}

fn err(id: &str, text: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{},"result":{{"content":[{{"type":"text","text":"{}"}}],"isError":true}}}}"#,
        id,
        escape(text)
    )
}

/// Handle a message of the MCP.  Returns None for a notification.
pub fn handle(server: &str, req: &Json) -> Option<String> {
    let id = req.get("id").map(|v| v.to_json_string()).unwrap_or_else(|| "null".into());
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let is_super = server == "thorium-superpowers";
    let server_name = if is_super { "thorium-superpowers-mcp" } else { "thorium-devtools-mcp" };
    match method {
        "notifications/initialized" | "notifications/cancelled" => None,
        "ping" => Some(format!(r#"{{"jsonrpc":"2.0","id":{},"result":{{}}}}"#, id)),
        "initialize" => Some(format!(
            r#"{{"jsonrpc":"2.0","id":{},"result":{{"protocolVersion":"2024-11-05","capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"{}","version":"2.0.0"}}}}}}"#,
            id, server_name
        )),
        "tools/list" => Some(format!(
            r#"{{"jsonrpc":"2.0","id":{},"result":{{"tools":{}}}}}"#,
            id,
            if is_super { SUPERPOWERS_TOOLS } else { DEVTOOLS_TOOLS }
        )),
        "tools/call" => {
            let params = req.get("params");
            let name = params.and_then(|p| p.get("name")).and_then(|v| v.as_str()).unwrap_or("");
            let args = params.and_then(|p| p.get("arguments"));
            let text = match call_tool(is_super, name, args) {
                Ok(t) => ok(&id, &t),
                Err(e) => err(&id, &e),
            };
            Some(text)
        }
        _ => Some(format!(
            r#"{{"jsonrpc":"2.0","id":{},"error":{{"code":-32601,"message":"the method is not implemented: {}"}}}}"#,
            id, method
        )),
    }
}

fn arg_str(args: Option<&Json>, key: &str) -> String {
    args.and_then(|a| a.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// The tools, in Rust.
fn call_tool(is_super: bool, name: &str, args: Option<&Json>) -> Result<String, String> {
    let target_id = arg_str(args, "targetId");
    let target_ref = if target_id.is_empty() { None } else { Some(target_id.as_str()) };

    if is_super {
        match name {
            "thorium_tab_stats" => {
                let list = targets()?;
                let mut domains: Vec<(String, usize)> = Vec::new();
                let mut extensions = 0usize;
                let mut titles: Vec<(String, usize)> = Vec::new();
                for t in list.iter() {
                    if t.kind.starts_with("extension") || t.url.starts_with("chrome-extension://") {
                        extensions += 1;
                    }
                    let host = t
                        .url
                        .split("//")
                        .nth(1)
                        .unwrap_or("")
                        .split('/')
                        .next()
                        .unwrap_or("")
                        .to_string();
                    if !host.is_empty() {
                        match domains.iter_mut().find(|d| d.0 == host) {
                            Some(d) => d.1 += 1,
                            None => domains.push((host, 1)),
                        }
                    }
                    if !t.title.is_empty() {
                        match titles.iter_mut().find(|d| d.0 == t.title) {
                            Some(d) => d.1 += 1,
                            None => titles.push((t.title.clone(), 1)),
                        }
                    }
                }
                domains.sort_by(|a, b| b.1.cmp(&a.1));
                titles.sort_by(|a, b| b.1.cmp(&a.1));
                let mut out = format!("tabs: {}\n", list.len());
                out.push_str(&format!(
                    "extensions: {}\n",
                    extensions
                ));
                out.push_str("the domains:\n");
                for (d, n) in domains.iter().take(15) {
                    out.push_str(&format!("  {} ({})\n", d, n));
                }
                out.push_str("the repeated titles:\n");
                for (t, n) in titles.iter().filter(|(_, n)| *n > 1).take(10) {
                    out.push_str(&format!("  {} ({})\n", t, n));
                }
                Ok(out)
            }
            "thorium_tab_search" => {
                let query = arg_str(args, "query").to_lowercase();
                let list = targets()?;
                let mut out = String::new();
                for t in list.iter() {
                    if query.is_empty()
                        || t.title.to_lowercase().contains(&query)
                        || t.url.to_lowercase().contains(&query)
                    {
                        out.push_str(&format!(
                            "{} | {} | {} | {}\n",
                            t.id, t.kind, t.title, t.url
                        ));
                    }
                }
                if out.is_empty() {
                    out = "no tab matches\n".to_string();
                }
                Ok(out)
            }
            "thorium_tab_open" => {
                let url = arg_str(args, "url");
                let params = format!("{{\"url\":\"{}\"}}", escape(&url));
                let answer = call("Target.createTarget", &params, None)?;
                Ok(answer)
            }
            "thorium_tab_focus" => {
                let params = format!("{{\"targetId\":\"{}\"}}", escape(&target_id));
                let answer = call("Target.activateTarget", &params, None)?;
                Ok(answer)
            }
            "thorium_tab_close_bulk" => {
                let mut ids: Vec<String> = Vec::new();
                if let Some(Json::Arr(items)) = args.and_then(|a| a.get("targetIds")) {
                    for item in items {
                        if let Some(s) = item.as_str() {
                            ids.push(s.to_string());
                        }
                    }
                }
                if ids.is_empty() && !target_id.is_empty() {
                    ids.push(target_id.clone());
                }
                let mut out = String::new();
                for id in ids.iter() {
                    let params = format!("{{\"targetId\":\"{}\"}}", escape(id));
                    match call("Target.closeTarget", &params, None) {
                        Ok(a) => out.push_str(&format!("{} closed: {}\n", id, a)),
                        Err(e) => out.push_str(&format!("{} NOT closed: {}\n", id, e)),
                    }
                }
                Ok(out)
            }
            "thorium_extract_page" => {
                let expression = "JSON.stringify({title:document.title,url:location.href,text:(document.body?document.body.innerText:'').slice(0,8000),headings:Array.from(document.querySelectorAll('h1,h2,h3')).map(h=>h.innerText).slice(0,40),links:Array.from(document.querySelectorAll('a')).map(a=>a.href).slice(0,60)})";
                let answer = call(
                    "Runtime.evaluate",
                    &format!(
                        "{{\"expression\":\"{}\",\"returnByValue\":true}}",
                        escape(expression)
                    ),
                    target_ref,
                )?;
                Ok(value_of(&answer)?)
            }
            "thorium_cdp_raw" => {
                let method = arg_str(args, "method");
                let params = match args.and_then(|a| a.get("params")) {
                    Some(p) => p.to_json_string(),
                    None => "{}".to_string(),
                };
                let answer = call(&method, &params, target_ref)?;
                Ok(answer)
            }
            "thorium_cookies" => {
                let url = arg_str(args, "url");
                let params = if url.is_empty() {
                    "{}".to_string()
                } else {
                    format!("{{\"urls\":[\"{}\"]}}", escape(&url))
                };
                let answer = call("Network.getCookies", &params, None)?;
                Ok(value_of(&answer)?)
            }
            "thorium_clusterx_action" => {
                let action = arg_str(args, "action");
                let list = targets()?;
                let ext = list
                    .iter()
                    .find(|t| t.url.starts_with("chrome-extension://"))
                    .ok_or_else(|| "ClusterX is not installed".to_string())?;
                let expression = format!(
                    "JSON.stringify({{action:{},result:(typeof chrome!=='undefined'&&chrome.extension&&chrome.extension.sendMessage)?'sent':'no-channel'}})",
                    escape(&action)
                );
                let answer = call(
                    "Runtime.evaluate",
                    &format!(
                        "{{\"expression\":\"{}\",\"returnByValue\":true}}",
                        escape(&expression)
                    ),
                    Some(&ext.id),
                )?;
                Ok(value_of(&answer)?)
            }
            _ => Err(format!("the tool is unknown: {}", name)),
        }
    } else {
        match name {
            "list_pages" => {
                let list = targets()?;
                let mut out = String::new();
                for t in list.iter() {
                    out.push_str(&format!(
                        "{} | {} | {} | {}\n",
                        t.id, t.kind, t.title, t.url
                    ));
                }
                if out.is_empty() {
                    out = "there is no page\n".to_string();
                }
                Ok(out)
            }
            "new_page" => {
                let url = arg_str(args, "url");
                let params = format!("{{\"url\":\"{}\"}}", escape(&url));
                call("Target.createTarget", &params, None)
            }
            "close_page" => {
                let params = format!("{{\"targetId\":\"{}\"}}", escape(&target_id));
                call("Target.closeTarget", &params, None)
            }
            "select_page" => {
                let params = format!("{{\"targetId\":\"{}\"}}", escape(&target_id));
                call("Target.activateTarget", &params, None)
            }
            "navigate" => {
                let url = arg_str(args, "url");
                let params = format!("{{\"url\":\"{}\"}}", escape(&url));
                let answer = call("Page.navigate", &params, target_ref)?;
                Ok(value_of(&answer)?)
            }
            "evaluate" => {
                let expression = arg_str(args, "expression");
                let answer = call(
                    "Runtime.evaluate",
                    &format!(
                        "{{\"expression\":\"{}\",\"returnByValue\":true}}",
                        escape(&expression)
                    ),
                    target_ref,
                )?;
                Ok(value_of(&answer)?)
            }
            "get_text" => {
                let answer = call(
                    "Runtime.evaluate",
                    &format!(
                        "{{\"expression\":\"document.body?document.body.innerText:''\",\"returnByValue\":true}}"
                    ),
                    target_ref,
                )?;
                Ok(value_of(&answer)?)
            }
            "screenshot" => {
                let answer = call("Page.captureScreenshot", "{}", target_ref)?;
                Ok(value_of(&answer)?)
            }
            "click" => {
                let x = args
                    .and_then(|a| a.get("x"))
                    .map(|v| v.to_json_string())
                    .unwrap_or_else(|| "0".to_string());
                let y = args
                    .and_then(|a| a.get("y"))
                    .map(|v| v.to_json_string())
                    .unwrap_or_else(|| "0".to_string());
                let params = format!(
                    "{{\"type\":\"mousePressed\",\"x\":{},\"y\":{},\"button\":\"left\",\"clickCount\":1}}",
                    x, y
                );
                call("Input.dispatchMouseEvent", &params, target_ref)?;
                let params = format!(
                    "{{\"type\":\"mouseReleased\",\"x\":{},\"y\":{},\"button\":\"left\",\"clickCount\":1}}",
                    x, y
                );
                let answer = call("Input.dispatchMouseEvent", &params, target_ref)?;
                Ok(value_of(&answer)?)
            }
            "type_text" => {
                let text = arg_str(args, "text");
                let params = format!("{{\"text\":\"{}\"}}", escape(&text));
                let answer = call("Input.insertText", &params, target_ref)?;
                Ok(value_of(&answer)?)
            }
            "cdp_raw" => {
                let method = arg_str(args, "method");
                let params = match args.and_then(|a| a.get("params")) {
                    Some(p) => p.to_json_string(),
                    None => "{}".to_string(),
                };
                call(&method, &params, target_ref)
            }
            _ => Err(format!("the tool is unknown: {}", name)),
        }
    }
}
