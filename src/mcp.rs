// stdio reader stays responsive to cancellation while one worker owns the window.
use crate::vision::Session;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

fn send(id: &Value, result: Value) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{}", json!({"jsonrpc":"2.0","id":id,"result":result}));
}
fn error(id: &Value, code: i32, msg: &str) {
    let mut out = io::stdout().lock();
    let _ = writeln!(
        out,
        "{}",
        json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}})
    );
}
struct Job {
    id: Value,
    name: String,
    args: Value,
    cancel: Arc<AtomicBool>,
}
type Active = Arc<Mutex<Option<(Value, Arc<AtomicBool>)>>>;
pub fn bw_enabled() -> bool {
    #[cfg(target_os = "linux")]
    if crate::vision::office::workspace() {
        return false;
    }
    std::env::args().skip(2).any(|arg| arg == "--bw")
}
fn tools() -> Value {
    let mut list: Value = serde_json::from_str(include_str!("tools.json")).unwrap();
    let region = json!({"type":"object","additionalProperties":false,"required":["x","y","width","height"],
        "properties":{"x":{"type":"integer","minimum":0},"y":{"type":"integer","minimum":0},
                      "width":{"type":"integer","minimum":1},"height":{"type":"integer","minimum":1}}});
    let watch = json!({"type":"object","additionalProperties":false,"required":["region"],
        "description":"Wait for at least min_pixels (default 1) changed in this rectangle. On observe requires after_frame.",
        "properties":{"region":region,"min_pixels":{"type":"integer","minimum":1}}});
    let ocr = json!({"type":"object","additionalProperties":false,"required":["region"],
        "description":"Read a single line (max 1024x128) locally with Tesseract. An equals mismatch stops the remaining clicks.",
        "properties":{"region":region,"equals":{"type":"string","minLength":1,"maxLength":512},
                      "language":{"type":"string","enum":["eng","chi_sim","chi_sim+eng"]}}});
    let observe = &mut list[0]["inputSchema"]["properties"];
    observe["fps"] = json!({"type":"integer","enum":[0,30,60],"description":"Start or change continuous capture. 0 stops it. Omit to keep current setting."});
    observe["watch"] = watch.clone();
    observe["ocr"] = ocr.clone();
    observe["crop"] = region.clone();
    let act = &mut list[1]["inputSchema"]["properties"];
    act["crop"] = region.clone();
    let click = &mut act["clicks"]["items"]["properties"];
    click["guard"] = region;
    click["guard"]["description"]="Opt in to checking this area plus a 33x33 patch at the click instead of the entire window. Use only for known layouts.".into();
    click["watch"] = watch;
    click["ocr"] = ocr;
    for tool in list.as_array_mut().unwrap() {
        tool["inputSchema"]["properties"]["crop"]["description"]="Return only this PNG area. All coordinates remain window-relative. See image_region for origin.".into();
    }
    if bw_enabled() {
        list.as_array_mut().unwrap().push(json!({"name":"bw_run","description":"Send cropped demo frames to BW via SSH. Click Confirm and Reset or compute both totals and save the isolated sample in Calc mode.","inputSchema":{"type":"object","additionalProperties":false,"properties":{"model":{"type":"string","enum":["qwen3-vl-8b","coder390"],"default":"qwen3-vl-8b"},"pipeline":{"type":"boolean","default":true,"description":"Overlap inference with local verification of the preceding click."},"timeout_ms":{"type":"integer","minimum":100,"maximum":30000,"default":15000}}},"annotations":{"readOnlyHint":false,"openWorldHint":true}}));
    }
    #[cfg(target_os = "linux")]
    if crate::vision::office::workspace() {
        list[0]["description"] = "Observe the selected isolated office window.".into();
        list[1]["description"] =
            "Click the selected isolated office window using the latest frame_id.".into();
        let p = &mut list[1]["inputSchema"]["properties"]["clicks"]["items"]["properties"];
        p["x"]["maximum"] = 1919.into();
        p["y"]["maximum"] = 1079.into();
        list.as_array_mut().unwrap().push(json!({"name":"office_input","description":"Use the latest frame_id to focus Calc or Writer, type plain text, replace all Writer text, select a Calc cell (A1 to Z99), fill and commit the selected Calc cell, or press a permitted key in the private Xvfb workspace. Returns a fresh screenshot.","inputSchema":{"type":"object","additionalProperties":false,"required":["kind","value","frame_id"],"properties":{"kind":{"enum":["focus","key","type","replace","fill","select"],"type":"string"},"value":{"type":"string","maxLength":120},"frame_id":{"type":"integer"}}}}));
        if crate::vision::office::web() {
            list[0]["description"] = "Observe the isolated browser window.".into();
            list[1]["description"] =
                "Click in the isolated browser with the latest frame_id.".into();
            list[2]["description"] =
                "Type plain text or press a permitted key in the isolated browser.".into();
            list[2]["inputSchema"]["properties"]["kind"]["enum"] = json!(["type", "key"]);
        }
        return list;
    }
    #[cfg(target_os = "linux")]
    if crate::vision::calc_window().is_some() {
        list[0]["description"] =
            "Read the private LibreOffice Calc order sheet. Returns PNG and frame_id.".into();
        list[1]["description"]="Click the isolated Calc window using the latest frame_id. Each click must change the image. Use stable_ms=120 and inspect the result.".into();
        let p = &mut list[1]["inputSchema"]["properties"]["clicks"]["items"]["properties"];
        p["x"]["maximum"] = 1919.into();
        p["y"]["maximum"] = 1079.into();
        return list;
    }
    list
}
fn work(rx: mpsc::Receiver<Job>, active: Active) {
    let mut session = None;
    for j in rx {
        let mut steps = vec![];
        let start = std::time::Instant::now();
        let r = (|| {
            if session.is_none() {
                session = Some(Session::new()?)
            }
            session
                .as_mut()
                .unwrap()
                .call(&j.name, j.args, &j.cancel, &mut steps)
        })();
        let mut busy = active.lock().unwrap();
        if !j.cancel.load(Ordering::Relaxed) {
            let response = r.unwrap_or_else(|error| {
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.;
                let meta = json!({"error":error,"steps":steps,"elapsed_ms":elapsed_ms});
                json!({"isError":true,"content":[{"type":"text","text":meta.to_string()}]})
            });
            send(&j.id, response);
        }
        *busy = None;
    }
}
pub fn serve() -> io::Result<()> {
    let active: Active = Arc::default();
    let (tx, rx) = mpsc::sync_channel(1);
    let state = active.clone();
    let worker = thread::spawn(move || work(rx, state));
    let mut input = io::stdin().lock();
    let mut initialized = false;
    let mut ready = false;
    loop {
        let mut line = Vec::new();
        if input.by_ref().take(65537).read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if line.len() > 65536 {
            if line.last() != Some(&b'\n') {
                input.skip_until(b'\n')?;
            }
            error(&Value::Null, -32600, "request too large");
            continue;
        }
        let Ok(req) = serde_json::from_slice::<Value>(&line) else {
            error(&Value::Null, -32700, "parse error");
            continue;
        };
        let id = &req["id"];
        let params = &req["params"];
        let method = req["method"].as_str().unwrap_or("");
        if req["jsonrpc"] != "2.0" || method.is_empty() {
            error(id, -32600, "invalid request");
            continue;
        }
        if req.get("id").is_none() {
            match method {
                "notifications/initialized" if initialized => ready = true,
                "notifications/cancelled" => {
                    if let Some((key, flag)) = &*active.lock().unwrap()
                        && key == &params["requestId"]
                    {
                        flag.store(true, Ordering::Relaxed)
                    }
                }
                _ => {}
            }
            continue;
        }
        match method {
            "initialize" if !initialized => {
                let version = params["protocolVersion"]
                    .as_str()
                    .filter(|v| {
                        matches!(
                            *v,
                            "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25"
                        )
                    })
                    .unwrap_or("2025-11-25");
                initialized = true;
                send(
                    id,
                    json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"desktop-pilot","version":env!("CARGO_PKG_VERSION")}}),
                )
            }
            "ping" => send(id, json!({})),
            _ if !ready => error(id, -32002, "not initialized"),
            "tools/list" => send(id, json!({"tools":tools()})),
            "tools/call" => {
                let Some(name) = params["name"].as_str().filter(|v| {
                    #[cfg(target_os = "linux")]
                    if *v == "office_input" {
                        return crate::vision::office::workspace();
                    }
                    matches!(*v, "observe" | "act") || (*v == "bw_run" && bw_enabled())
                }) else {
                    error(id, -32602, "unknown tool");
                    continue;
                };
                let mut busy = active.lock().unwrap();
                if busy.is_some() {
                    error(id, -32000, "busy");
                    continue;
                }
                let cancel = Arc::new(AtomicBool::new(false));
                *busy = Some((id.clone(), cancel.clone()));
                if tx
                    .send(Job {
                        id: id.clone(),
                        name: name.to_owned(),
                        args: params.get("arguments").cloned().unwrap_or(json!({})),
                        cancel,
                    })
                    .is_err()
                {
                    break;
                }
            }
            _ => error(id, -32601, "method not found"),
        }
    }
    if let Some((_, flag)) = &*active.lock().unwrap() {
        flag.store(true, Ordering::Relaxed)
    }
    drop(tx);
    worker
        .join()
        .map_err(|_| io::Error::other("worker stopped"))
}
