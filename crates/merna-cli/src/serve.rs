use merna_core::{export, ExportOptions, ExportReport, Progress, VERSION};
use serde_json::{json, Value as Json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct Job {
    id: u64,
    state: String,
    opts: ExportOptions,
    progress: Progress,
    report: Option<ExportReport>,
    error: Option<String>,
    cancel: merna_core::CancelToken,
}

type Jobs = Arc<Mutex<Vec<Job>>>;

fn job_json(j: &Job) -> Json {
    json!({
        "id": j.id,
        "state": j.state,
        "scene": j.opts.maps.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
        "maps": j.opts.maps,
        "out": j.opts.out,
        "progress": j.progress,
        "report": j.report,
        "error": j.error,
    })
}

pub fn serve(addr: &str) -> Result<(), String> {
    let listener = TcpListener::bind(addr).map_err(|e| format!("cannot bind {addr}: {e}"))?;
    let local = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| addr.to_string());
    eprintln!("merna {VERSION} API listening on http://{local}");
    eprintln!("  GET  /health   POST /export   GET /status[?id=N]   POST /cancel?id=N");

    let jobs: Jobs = Arc::new(Mutex::new(Vec::new()));
    let next_id = Arc::new(Mutex::new(1u64));

    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                eprintln!("accept error: {e}");
                continue;
            }
        };
        let jobs = jobs.clone();
        let next_id = next_id.clone();
        std::thread::spawn(move || {
            if let Err(e) = handle_conn(stream, jobs, next_id) {
                eprintln!("connection error: {e}");
            }
        });
    }
    Ok(())
}

fn handle_conn(mut stream: TcpStream, jobs: Jobs, next_id: Arc<Mutex<u64>>) -> Result<(), String> {
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut line = String::new();
    if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 2 {
        return respond(&mut stream, 400, &json!({"error": "bad request line"}));
    }
    let method = parts[0].to_uppercase();
    let target = parts[1].to_string();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target.as_str(), ""),
    };
    let mut content_len = 0usize;
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body).map_err(|e| e.to_string())?;
    }

    match (method.as_str(), path) {
        ("GET", "/health") => respond(
            &mut stream,
            200,
            &json!({
                "ok": true,
                "service": "merna",
                "version": VERSION,
                "endpoints": ["GET /health", "POST /export", "GET /status", "POST /cancel"],
            }),
        ),
        ("POST", "/export") => {
            let opts: ExportOptions = match serde_json::from_slice(&body) {
                Ok(o) => o,
                Err(e) => {
                    return respond(
                        &mut stream,
                        400,
                        &json!({"error": format!("invalid JSON options: {e}")}),
                    )
                }
            };
            if !opts.maps.is_dir() {
                return respond(
                    &mut stream,
                    400,
                    &json!({"error": format!("maps directory not found: {}", opts.maps.display())}),
                );
            }
            let id = {
                let mut n = next_id.lock().map_err(|e| e.to_string())?;
                let id = *n;
                *n += 1;
                id
            };
            let cancel = merna_core::CancelToken::new();
            let job = Job {
                id,
                state: "running".into(),
                opts: opts.clone(),
                progress: Progress {
                    phase: "queued",
                    ..Default::default()
                },
                report: None,
                error: None,
                cancel: cancel.clone(),
            };
            jobs.lock().map_err(|e| e.to_string())?.push(job);

            let jobs2 = jobs.clone();
            std::thread::spawn(move || {
                let jobs_cb = jobs2.clone();
                let cb = move |p: &Progress| {
                    if let Ok(mut list) = jobs_cb.lock() {
                        if let Some(j) = list.iter_mut().find(|j| j.id == id) {
                            j.progress = p.clone();
                        }
                    }
                };
                let res = export(&opts, Some(&cb), Some(&cancel));
                if let Ok(mut list) = jobs2.lock() {
                    if let Some(j) = list.iter_mut().find(|j| j.id == id) {
                        match res {
                            Ok(rep) => {
                                j.state = "done".into();
                                j.report = Some(rep);
                            }
                            Err(e) => {
                                let msg = e.to_string();
                                j.state = if msg == "cancelled" {
                                    "cancelled".into()
                                } else {
                                    "error".into()
                                };
                                j.error = Some(msg);
                            }
                        }
                    }
                }
            });

            respond(
                &mut stream,
                202,
                &json!({"id": id, "state": "running", "status_url": format!("/status?id={id}")}),
            )
        }
        ("GET", "/status") => {
            let id = query_param(query, "id").and_then(|s| s.parse::<u64>().ok());
            let list = jobs.lock().map_err(|e| e.to_string())?;
            match id {
                Some(id) => match list.iter().find(|j| j.id == id) {
                    Some(j) => respond(&mut stream, 200, &job_json(j)),
                    None => respond(&mut stream, 404, &json!({"error": format!("no job {id}")})),
                },
                None => {
                    let arr: Vec<Json> = list.iter().map(job_json).collect();
                    respond(&mut stream, 200, &json!({"jobs": arr}))
                }
            }
        }
        ("POST", "/cancel") => {
            let id = query_param(query, "id").and_then(|s| s.parse::<u64>().ok());
            let mut list = jobs.lock().map_err(|e| e.to_string())?;
            let Some(id) = id else {
                return respond(&mut stream, 400, &json!({"error": "missing ?id=N"}));
            };
            match list.iter_mut().find(|j| j.id == id) {
                Some(j) => {
                    j.cancel.cancel();
                    respond(
                        &mut stream,
                        200,
                        &json!({"id": id, "state": j.state, "cancel_requested": true}),
                    )
                }
                None => respond(&mut stream, 404, &json!({"error": format!("no job {id}")})),
            }
        }
        _ => respond(&mut stream, 404, &json!({"error": "not found"})),
    }
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for kv in query.split('&') {
        if let Some((k, v)) = kv.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
}

fn respond(stream: &mut TcpStream, status: u16, body: &Json) -> Result<(), String> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "OK",
    };
    let text = serde_json::to_string_pretty(body).unwrap_or_else(|_| "{}".into());
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
        text.len()
    );
    stream
        .write_all(head.as_bytes())
        .map_err(|e| e.to_string())?;
    stream
        .write_all(text.as_bytes())
        .map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    Ok(())
}
