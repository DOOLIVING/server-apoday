use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const DATA_FILE: &str = "data.json";
const DEFAULT_PORT: u16 = 8080;

struct AppState {
    data: Mutex<Value>,
    data_file: PathBuf,
}

fn initial_data() -> Value {
    json!({ "users": [], "scores": [] })
}

fn load_data(path: &PathBuf) -> Value {
    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(mut v) => {
                if !v.is_object() {
                    return initial_data();
                }
                if !v.get("users").is_some() {
                    v["users"] = json!([]);
                }
                if !v.get("scores").is_some() {
                    v["scores"] = json!([]);
                }
                v
            }
            Err(_) => initial_data(),
        },
        Err(_) => initial_data(),
    }
}

fn save_data(state: &AppState) -> bool {
    let json_text = serde_json::to_string_pretty(&*state.data.lock().unwrap()).unwrap();
    let tmp = state.data_file.with_extension("json.tmp");
    match fs::write(&tmp, json_text) {
        Ok(_) => fs::rename(&tmp, &state.data_file).is_ok(),
        Err(_) => false,
    }
}

fn clean_username(raw: &str) -> String {
    raw.trim().chars().take(16).collect()
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn top_scores(data: &Value, limit: usize) -> Vec<Value> {
    let limit = limit.max(1).min(1000);
    let mut scores: Vec<Value> = data
        .get("scores")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();

    scores.sort_by(|a, b| {
        let sa = a.get("score").and_then(|v| v.as_i64()).unwrap_or(0);
        let sb = b.get("score").and_then(|v| v.as_i64()).unwrap_or(0);
        sb.cmp(&sa)
    });

    scores
        .iter()
        .take(limit)
        .map(|s| {
            json!({
                "username": s.get("username").and_then(|v| v.as_str()).unwrap_or(""),
                "score": s.get("score").and_then(|v| v.as_i64()).unwrap_or(0),
            })
        })
        .collect()
}

fn personal_best(data: &Value, username: &str) -> i64 {
    let key = username.to_lowercase();
    data.get("scores")
        .and_then(|s| s.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|s| {
                    s.get("username")
                        .and_then(|v| v.as_str())
                        .map(|n| n.to_lowercase() == key)
                        .unwrap_or(false)
                })
                .and_then(|s| s.get("score").and_then(|v| v.as_i64()))
        })
        .unwrap_or(0)
}

fn place_of(data: &Value, username: &str) -> i64 {
    let key = username.to_lowercase();
    let mut scores: Vec<Value> = data
        .get("scores")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();
    scores.sort_by(|a, b| {
        let sa = a.get("score").and_then(|v| v.as_i64()).unwrap_or(0);
        let sb = b.get("score").and_then(|v| v.as_i64()).unwrap_or(0);
        sb.cmp(&sa)
    });
    for (i, s) in scores.iter().enumerate() {
        if s.get("username")
            .and_then(|v| v.as_str())
            .map(|n| n.to_lowercase() == key)
            .unwrap_or(false)
        {
            return (i + 1) as i64;
        }
    }
    -1
}

fn action_register(state: &AppState, body: &Value) -> (bool, Value) {
    let username = clean_username(body.get("username").and_then(|v| v.as_str()).unwrap_or(""));
    let password = body.get("password").and_then(|v| v.as_str()).unwrap_or("");
    if username.is_empty() {
        return (false, json!({"error": "Username is required"}));
    }
    if password.len() < 4 || password.len() > 64 {
        return (false, json!({"error": "Password must be 4-64 characters"}));
    }

    let ok = {
        let mut data = state.data.lock().unwrap();
        let key = username.to_lowercase();
        let exists = data
            .get("users")
            .and_then(|u| u.as_array())
            .map(|arr| {
                arr.iter().any(|u| {
                    u.get("username")
                        .and_then(|v| v.as_str())
                        .map(|n| n.to_lowercase() == key)
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
        if exists {
            return (false, json!({"error": "This nickname is already taken"}));
        }
        if let Some(users) = data.get_mut("users").and_then(|u| u.as_array_mut()) {
            users.push(json!({
                "username": username,
                "created_at": now_unix(),
            }));
        }
        true
    };

    if ok {
        save_data(state);
    }
    (true, json!({"username": username, "message": "Registration successful"}))
}

fn action_login(_state: &AppState, body: &Value) -> (bool, Value) {
    let username = clean_username(body.get("username").and_then(|v| v.as_str()).unwrap_or(""));
    let password = body.get("password").and_then(|v| v.as_str()).unwrap_or("");
    if username.is_empty() || password.is_empty() {
        return (false, json!({"error": "Username and password are required"}));
    }
    (true, json!({"username": username, "message": "Login successful"}))
}

fn action_submit_score(state: &AppState, body: &Value) -> (bool, Value) {
    let username = clean_username(body.get("username").and_then(|v| v.as_str()).unwrap_or(""));
    let score = body
        .get("score")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0);
    if username.is_empty() {
        return (false, json!({"error": "Username is required"}));
    }

    {
        let mut data = state.data.lock().unwrap();
        let key = username.to_lowercase();
        let mut updated = false;
        if let Some(scores) = data.get_mut("scores").and_then(|s| s.as_array_mut()) {
            for s in scores.iter_mut() {
                if s.get("username")
                    .and_then(|v| v.as_str())
                    .map(|n| n.to_lowercase() == key)
                    .unwrap_or(false)
                {
                    let cur = s.get("score").and_then(|v| v.as_i64()).unwrap_or(0);
                    if score > cur {
                        s["score"] = json!(score);
                        s["updated_at"] = json!(now_unix());
                    }
                    updated = true;
                    break;
                }
            }
            if !updated {
                scores.push(json!({
                    "username": username,
                    "score": score,
                    "updated_at": now_unix(),
                }));
            }
        }
    }

    save_data(state);

    let best = personal_best(&*state.data.lock().unwrap(), &username);
    (true, json!({
        "username": username,
        "personal_best": best,
        "submitted_score": score,
        "leaderboard": top_scores(&state.data.lock().unwrap(), 5),
    }))
}

fn action_leaderboard(state: &AppState, body: &Value) -> (bool, Value) {
    let limit = body.get("limit").and_then(|v| v.as_i64()).unwrap_or(20) as usize;
    let data = state.data.lock().unwrap();
    (true, json!({"leaderboard": top_scores(&data, limit)}))
}

fn action_me(state: &AppState, body: &Value) -> (bool, Value) {
    let username = clean_username(body.get("username").and_then(|v| v.as_str()).unwrap_or(""));
    if username.is_empty() {
        return (false, json!({"error": "Username is required"}));
    }
    let data = state.data.lock().unwrap();
    let best = personal_best(&data, &username);
    let place = place_of(&data, &username);
    let lb = top_scores(&data, 5);
    (
        true,
        json!({
            "username": username,
            "personal_best": best,
            "place": place,
            "leaderboard": lb,
        }),
    )
}

struct Request {
    method: String,
    body: String,
}

fn read_request(stream: &mut TcpStream) -> std::io::Result<Request> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    let method = parts.get(0).unwrap_or(&"").to_string();

    let mut content_length: usize = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if line.trim_end().is_empty() {
            break;
        }
        let lower = line.to_lowercase();
        if let Some(idx) = lower.find(':') {
            let name = lower[..idx].trim().to_string();
            let val = line[idx + 1..].trim().to_string();
            if name == "content-length" {
                content_length = val.parse().unwrap_or(0);
            }
        }
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body)?;
    }
    let body_str = String::from_utf8_lossy(&body).to_string();

    Ok(Request { method, body: body_str })
}

fn send_response(stream: &mut TcpStream, status_line: &str, body: &str) -> std::io::Result<()> {
    let response = format!(
        "HTTP/1.1 {}\r\nContent-Type: application/json; charset=utf-8\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: POST, GET, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status_line,
        body.len(),
        body
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()
}

fn handle_client(mut stream: TcpStream, state: Arc<AppState>) {
    let req = match read_request(&mut stream) {
        Ok(r) => r,
        Err(_) => {
            let _ = send_response(&mut stream, "400 Bad Request", "{}");
            return;
        }
    };

    if req.method == "OPTIONS" {
        let _ = send_response(&mut stream, "204 No Content", "");
        return;
    }

    let body: Value = serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
    let action = body
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let (ok, payload) = match action.as_str() {
        "register" => action_register(&state, &body),
        "login" => action_login(&state, &body),
        "submit_score" => action_submit_score(&state, &body),
        "leaderboard" => action_leaderboard(&state, &body),
        "me" => action_me(&state, &body),
        _ => (false, json!({"error": "Unknown action"})),
    };

    let out = if ok {
        json!({ "ok": true, "data": payload }).to_string()
    } else {
        json!({ "ok": false, "error": payload.get("error").cloned().unwrap_or(json!("Unknown error")) })
            .to_string()
    };
    let _ = send_response(&mut stream, "200 OK", &out);
}

fn main() {
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_PORT);

    let data_file = PathBuf::from(DATA_FILE);
    let state = Arc::new(AppState {
        data: Mutex::new(load_data(&data_file)),
        data_file: data_file.clone(),
    });

    let addr = format!("0.0.0.0:{}", port);
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Failed to bind on {}: {}", addr, e);
            std::process::exit(1);
        }
    };

    println!("SeeDay leaderboard server listening on port {}", port);
    println!("Data file: {}", data_file.display());
    println!("No client IPs are logged or stored.");

    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let state = Arc::clone(&state);
                std::thread::spawn(move || handle_client(stream, state));
            }
            Err(_) => continue,
        }
    }
}