use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

const API: &str = "https://generativelanguage.googleapis.com";
const SEG: u64 = 1200; // seconds per audio part
const DEFAULT_MODEL: &str = "gemini-3.8-flash";

const TRANSCRIBE_PROMPT: &str = r#"You are an expert transcriber for business meetings.
The speech may be Moroccan Darija (Arabic dialect), French, English, Amazigh words, or a MIX of them within the same sentence.
Rules:
- Transcribe EXACTLY what is said, in the language it was said. Never translate while transcribing.
- Write Darija in Arabic script, and keep French/English words in Latin script (code-switching), e.g. "خاصنا نصيفطو le devis للعميل before Friday".
- Label speakers (Speaker 1, Speaker 2, or names if they are said) and add [mm:ss] timestamps at each speaker turn.
- Include numbers, dates, names, amounts and deadlines precisely. Mark unclear words as [inaudible] instead of guessing.
Output only the transcript."#;

// ---------- settings ----------
#[derive(Serialize, Deserialize, Default, Clone)]
struct Settings {
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    model: String,
}

fn settings_path(app: &AppHandle) -> PathBuf {
    app.path().app_config_dir().unwrap_or_else(|_| PathBuf::from(".")).join("settings.json")
}
fn load_settings(app: &AppHandle) -> Settings {
    let mut s: Settings = std::fs::read_to_string(settings_path(app))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if s.model.trim().is_empty() {
        s.model = DEFAULT_MODEL.into();
    }
    s
}

#[tauri::command]
fn get_settings(app: AppHandle) -> Settings {
    load_settings(&app)
}
#[tauri::command]
fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    let p = settings_path(&app);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(p, serde_json::to_string_pretty(&settings).unwrap()).map_err(|e| e.to_string())
}
#[tauri::command]
fn file_info(path: String) -> Result<Value, String> {
    let m = std::fs::metadata(&path).map_err(|e| e.to_string())?;
    let name = Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    Ok(json!({ "name": name, "size": m.len() }))
}
// ---------- history ----------
fn meetings_dir(app: &AppHandle) -> PathBuf {
    app.path().app_data_dir().unwrap_or_else(|_| PathBuf::from(".")).join("meetings")
}
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_digit())
}
#[tauri::command]
fn list_meetings(app: AppHandle) -> Vec<Value> {
    let mut v: Vec<Value> = std::fs::read_dir(meetings_dir(&app))
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                .filter_map(|s| serde_json::from_str::<Value>(&s).ok())
                .map(|m| json!({
                    "id": m["id"], "created": m["created"], "file_name": m["file_name"],
                    "title": m["analysis"]["title"],
                    "tasks": m["analysis"]["action_items"].as_array().map(|a| a.len()).unwrap_or(0)
                }))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b["created"].as_u64().cmp(&a["created"].as_u64()));
    v
}
#[tauri::command]
fn load_meeting(app: AppHandle, id: String) -> Result<Value, String> {
    if !valid_id(&id) { return Err("Bad id".into()); }
    let s = std::fs::read_to_string(meetings_dir(&app).join(format!("{id}.json"))).map_err(|e| e.to_string())?;
    serde_json::from_str(&s).map_err(|e| e.to_string())
}
#[tauri::command]
fn delete_meeting(app: AppHandle, id: String) -> Result<(), String> {
    if !valid_id(&id) { return Err("Bad id".into()); }
    std::fs::remove_file(meetings_dir(&app).join(format!("{id}.json"))).map_err(|e| e.to_string())
}
fn save_meeting(app: &AppHandle, input: &str, transcript: &str, analysis: &Value) -> Result<u64, String> {
    let dir = meetings_dir(app);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let id = now_ms();
    let file_name = Path::new(input).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let rec = json!({ "id": id, "created": id, "file_name": file_name, "transcript": transcript, "analysis": analysis });
    std::fs::write(dir.join(format!("{id}.json")), serde_json::to_string(&rec).unwrap()).map_err(|e| e.to_string())?;
    Ok(id)
}

#[tauri::command]
fn save_text(path: String, content: String) -> Result<(), String> {
    std::fs::write(path, content).map_err(|e| e.to_string())
}

// ---------- job context ----------
fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}
fn hms(n: u64) -> String {
    format!("{:02}:{:02}:{:02}", n / 3600, (n % 3600) / 60, n % 60)
}

struct Ctx {
    app: AppHandle,
    key: String,
    model: String,
    client: reqwest::Client,
    progress: Mutex<f64>,
}
impl Ctx {
    fn log(&self, level: &str, msg: impl Into<String>) {
        let _ = self.app.emit("job", json!({ "kind": "log", "t": now_ms(), "level": level, "msg": msg.into() }));
    }
    fn set(&self, status: &str, p: f64) {
        let mut g = self.progress.lock().unwrap();
        if p > *g {
            *g = p;
        }
        let _ = self.app.emit("job", json!({ "kind": "status", "status": status, "progress": *g }));
    }
}

async fn check(r: reqwest::Response) -> Result<reqwest::Response, String> {
    if r.status().is_success() {
        return Ok(r);
    }
    let code = r.status();
    let body = r.text().await.unwrap_or_default();
    let msg = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(String::from))
        .unwrap_or(body);
    Err(format!("Gemini API error {}: {}", code.as_u16(), msg.chars().take(300).collect::<String>()))
}

// ---------- ffmpeg ----------
fn ffmpeg_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("ffmpeg.exe");
            if p.exists() {
                return p;
            }
        }
    }
    PathBuf::from("ffmpeg")
}

fn parse_hms_after(s: &str, marker: &str) -> Option<u64> {
    let i = s.rfind(marker)? + marker.len();
    let t: String = s[i..].chars().take(8).collect();
    let mut it = t.split(':').map(|x| x.parse::<u64>());
    Some(it.next()?.ok()? * 3600 + it.next()?.ok()? * 60 + it.next()?.ok()?)
}

async fn extract_audio(ctx: &Ctx, input: &str, out_dir: &Path) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let mut cmd = Command::new(ffmpeg_path());
    cmd.args(["-y", "-i", input, "-vn", "-ac", "1", "-ar", "16000", "-b:a", "48k", "-f", "segment", "-segment_time"])
        .arg(SEG.to_string())
        .args(["-reset_timestamps", "1"])
        .arg(out_dir.join("part%03d.mp3"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // no console window
    let mut child = cmd.spawn().map_err(|e| format!("Cannot start ffmpeg: {e}"))?;
    let mut stderr = child.stderr.take().unwrap();
    let (mut dur, mut last_pct, mut tail) = (0u64, -100i64, String::new());
    let mut buf = [0u8; 4096];
    loop {
        let n = stderr.read(&mut buf).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        let t = String::from_utf8_lossy(&buf[..n]).to_string();
        tail.push_str(&t);
        if tail.len() > 3000 {
            tail = tail[tail.len() - 3000..].to_string();
        }
        if dur == 0 {
            if let Some(d) = parse_hms_after(&t, "Duration: ") {
                dur = d;
                ctx.log("info", format!("Recording length: {}", hms(d)));
            }
        }
        if dur > 0 {
            if let Some(cur) = parse_hms_after(&t, "time=") {
                let pct = ((cur * 100) / dur).min(100) as i64;
                if pct >= last_pct + 20 {
                    last_pct = pct;
                    ctx.log("info", format!("Converting to audio… {pct}%"));
                }
                ctx.set("Extracting audio…", 2.0 + 10.0 * (pct as f64 / 100.0));
            }
        }
    }
    let status = child.wait().await.map_err(|e| e.to_string())?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(out_dir)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "mp3").unwrap_or(false))
        .collect();
    files.sort();
    if status.success() && !files.is_empty() {
        Ok(files)
    } else {
        let last: Vec<&str> = tail.lines().rev().take(3).collect();
        Err(format!("Audio conversion failed (no audio track?): {}", last.join(" | ")))
    }
}

// ---------- gemini ----------
async fn upload_file(ctx: &Ctx, path: &Path) -> Result<Value, String> {
    let bytes = tokio::fs::read(path).await.map_err(|e| e.to_string())?;
    let start = ctx
        .client
        .post(format!("{API}/upload/v1beta/files"))
        .header("x-goog-api-key", &ctx.key)
        .header("X-Goog-Upload-Protocol", "resumable")
        .header("X-Goog-Upload-Command", "start")
        .header("X-Goog-Upload-Header-Content-Length", bytes.len())
        .header("X-Goog-Upload-Header-Content-Type", "audio/mpeg")
        .json(&json!({ "file": { "display_name": "meeting-part" } }))
        .send()
        .await
        .map_err(|e| format!("Network error: {e}"))?;
    let start = check(start).await?;
    let url = start
        .headers()
        .get("x-goog-upload-url")
        .and_then(|v| v.to_str().ok())
        .ok_or("Gemini gave no upload URL")?
        .to_string();
    let done = ctx
        .client
        .post(url)
        .header("X-Goog-Upload-Offset", "0")
        .header("X-Goog-Upload-Command", "upload, finalize")
        .body(bytes)
        .send()
        .await
        .map_err(|e| format!("Network error: {e}"))?;
    let v: Value = check(done).await?.json().await.map_err(|e| e.to_string())?;
    Ok(v["file"].clone())
}

async fn wait_active(ctx: &Ctx, mut file: Value) -> Result<Value, String> {
    loop {
        match file["state"].as_str().unwrap_or("ACTIVE") {
            "ACTIVE" => return Ok(file),
            "FAILED" => return Err("Gemini could not process the audio".into()),
            _ => {}
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let name = file["name"].as_str().unwrap_or_default().to_string();
        let r = ctx.client.get(format!("{API}/v1beta/{name}")).header("x-goog-api-key", &ctx.key).send().await.map_err(|e| e.to_string())?;
        file = check(r).await?.json().await.map_err(|e| e.to_string())?;
    }
}

async fn transcribe_part(ctx: &Ctx, path: &Path, idx: usize, total: usize) -> Result<String, String> {
    let file = upload_file(ctx, path).await?;
    let name = file["name"].as_str().unwrap_or_default().to_string();
    let res = transcribe_inner(ctx, file, idx, total).await;
    let _ = ctx.client.delete(format!("{API}/v1beta/{name}")).header("x-goog-api-key", &ctx.key).send().await;
    res
}

async fn transcribe_inner(ctx: &Ctx, file: Value, idx: usize, total: usize) -> Result<String, String> {
    let file = wait_active(ctx, file).await?;
    let offset = idx as u64 * SEG;
    let first = hms(offset);
    let first = first.strip_prefix("00:").unwrap_or(&first).to_string();
    let prompt = format!(
        "{TRANSCRIBE_PROMPT}\n\nThis audio is part {} of {} of a longer meeting. It starts at {} of the meeting: your [mm:ss] timestamps must be the meeting time (so the first timestamp is about [{}]), not restarting from zero. Do not add intros or notes about the part.",
        idx + 1, total, hms(offset), first
    );
    let body = json!({
        "contents": [{ "parts": [
            { "file_data": { "mime_type": file["mimeType"], "file_uri": file["uri"] } },
            { "text": prompt }
        ]}],
        "generationConfig": { "temperature": 0, "maxOutputTokens": 60000 }
    });
    let resp = ctx
        .client
        .post(format!("{API}/v1beta/models/{}:streamGenerateContent?alt=sse", ctx.model))
        .header("x-goog-api-key", &ctx.key)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Network error: {e}"))?;
    let resp = check(resp).await?;
    let mut stream = resp.bytes_stream();
    let (mut buf, mut text, mut finish, mut block) = (Vec::<u8>::new(), String::new(), String::new(), String::new());
    let mut last_report = 0usize;
    while let Some(chunk) = stream.next().await {
        buf.extend_from_slice(&chunk.map_err(|e| format!("Stream interrupted: {e}"))?);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line = String::from_utf8_lossy(&buf[..pos]).trim().to_string();
            buf.drain(..=pos);
            let Some(data) = line.strip_prefix("data:") else { continue };
            let Ok(v) = serde_json::from_str::<Value>(data.trim()) else { continue };
            if let Some(m) = v["error"]["message"].as_str() {
                return Err(format!("Gemini: {m}"));
            }
            if let Some(parts) = v["candidates"][0]["content"]["parts"].as_array() {
                for p in parts {
                    if let Some(t) = p["text"].as_str() {
                        text.push_str(t);
                    }
                }
            }
            if let Some(f) = v["candidates"][0]["finishReason"].as_str() {
                finish = f.to_string();
            }
            if let Some(b) = v["promptFeedback"]["blockReason"].as_str() {
                block = b.to_string();
            }
        }
        if text.len() > last_report + 4000 {
            last_report = text.len();
            let frac = (text.len() as f64 / 14000.0).min(0.95);
            ctx.set(&format!("Listening & transcribing (part {}/{})…", idx + 1, total), 12.0 + 73.0 * ((idx as f64 + frac) / total as f64));
        }
    }
    if text.trim().is_empty() {
        return Err(format!(
            "Empty result (finishReason={}{})",
            if finish.is_empty() { "none" } else { &finish },
            if block.is_empty() { String::new() } else { format!(", blocked={block}") }
        ));
    }
    if !finish.is_empty() && finish != "STOP" {
        ctx.log("warn", format!("Part {} ended with finishReason={finish}", idx + 1));
    }
    Ok(text)
}

fn analysis_schema() -> Value {
    let strs = json!({ "type": "ARRAY", "items": { "type": "STRING" } });
    json!({
        "type": "OBJECT",
        "properties": {
            "title": { "type": "STRING" },
            "languages_detected": strs,
            "overview": { "type": "STRING" },
            "key_points": strs,
            "decisions": strs,
            "action_items": { "type": "ARRAY", "items": { "type": "OBJECT",
                "properties": {
                    "task": { "type": "STRING" }, "owner": { "type": "STRING" }, "deadline": { "type": "STRING" },
                    "priority": { "type": "STRING" }, "timestamp": { "type": "STRING" }
                }, "required": ["task"] } },
            "open_questions": strs
        },
        "required": ["title", "overview", "key_points", "decisions", "action_items", "open_questions"]
    })
}

async fn summarize(ctx: &Ctx, transcript: &str, lang: &str) -> Result<Value, String> {
    let rule = if lang == "same" {
        "Write in the main language of the meeting (for Darija, write in clear Arabic or French, your choice, but keep technical terms as spoken).".to_string()
    } else {
        format!("Write everything in {lang}.")
    };
    let prompt = format!(
        "Below is the transcript of a meeting. Produce a detailed, accurate analysis. {rule}\nDo not invent anything not in the transcript. Be exhaustive on key points: every topic discussed, with the specific details (numbers, names, dates).\nFor action items, extract every task someone must do, with owner and deadline when stated (otherwise \"unspecified\").\n\nTRANSCRIPT:\n{transcript}"
    );
    let body = json!({
        "contents": [{ "parts": [{ "text": prompt }] }],
        "generationConfig": { "temperature": 0.2, "responseMimeType": "application/json", "responseSchema": analysis_schema() }
    });
    let r = ctx
        .client
        .post(format!("{API}/v1beta/models/{}:generateContent", ctx.model))
        .header("x-goog-api-key", &ctx.key)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Network error: {e}"))?;
    let v: Value = check(r).await?.json().await.map_err(|e| e.to_string())?;
    let t = v["candidates"][0]["content"]["parts"][0]["text"].as_str().ok_or("Summary came back empty")?;
    serde_json::from_str(t).map_err(|e| format!("Could not read summary JSON: {e}"))
}

async fn retry<T, F, Fut>(ctx: &Ctx, label: &str, mut f: F) -> Result<T, String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let delays = [8u64, 20, 45, 90, 150];
    let mut attempt = 0;
    loop {
        match f().await {
            Ok(v) => return Ok(v),
            Err(e) => {
                let fatal = ["error 400", "error 401", "error 403", "error 404"].iter().any(|k| e.contains(k));
                if fatal || attempt >= delays.len() {
                    return Err(e);
                }
                let d = delays[attempt];
                attempt += 1;
                let short: String = e.chars().take(110).collect();
                ctx.log("warn", format!("{label} failed ({short}). Retrying in {d}s (attempt {}/{})…", attempt + 1, delays.len() + 1));
                tokio::time::sleep(std::time::Duration::from_secs(d)).await;
            }
        }
    }
}

async fn pipeline(ctx: &Ctx, input: &str, lang: &str, work: &Path) -> Result<(String, Value), String> {
    let size = std::fs::metadata(input).map(|m| m.len()).unwrap_or(0);
    ctx.log("info", format!("Opened {} ({:.1} MB). Model: {}", input, size as f64 / 1048576.0, ctx.model));
    ctx.set("Extracting audio…", 2.0);
    let parts = extract_audio(ctx, input, work).await?;
    let mp3: u64 = parts.iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum();
    ctx.log("info", format!("Audio ready: {:.1} MB in {} part(s) of up to {} min", mp3 as f64 / 1048576.0, parts.len(), SEG / 60));

    let mut texts = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        ctx.log("info", format!("Transcribing part {}/{}…", i + 1, parts.len()));
        ctx.set(&format!("Listening & transcribing (part {}/{})…", i + 1, parts.len()), 12.0 + 73.0 * (i as f64 / parts.len() as f64));
        let t = retry(ctx, &format!("Part {}", i + 1), || transcribe_part(ctx, p, i, parts.len()))
            .await
            .map_err(|e| format!("Part {}: {e}", i + 1))?;
        ctx.log("ok", format!("Part {}/{} done ({} characters)", i + 1, parts.len(), t.chars().count()));
        texts.push(t.trim().to_string());
    }
    let transcript = texts.join("\n\n");
    ctx.log("info", format!("Transcript complete ({} characters)", transcript.chars().count()));
    ctx.set("Writing summary & tasks…", 88.0);
    ctx.log("info", "Generating summary and action items");
    let analysis = retry(ctx, "Summary", || summarize(ctx, &transcript, lang)).await?;
    let n = analysis["action_items"].as_array().map(|a| a.len()).unwrap_or(0);
    ctx.log("ok", format!("Found {n} action items. Done"));
    Ok((transcript, analysis))
}

#[tauri::command]
async fn analyze(app: AppHandle, path: String, lang: String) -> Result<(), String> {
    let s = load_settings(&app);
    if s.api_key.trim().is_empty() {
        return Err("Add your Gemini API key in Settings first.".into());
    }
    tauri::async_runtime::spawn(async move {
        let ctx = Ctx {
            app: app.clone(),
            key: s.api_key.trim().to_string(),
            model: s.model.trim().to_string(),
            client: reqwest::Client::builder().timeout(std::time::Duration::from_secs(1800)).build().unwrap(),
            progress: Mutex::new(0.0),
        };
        let work = std::env::temp_dir().join(format!("meeting-ai-{}", now_ms()));
        let res = pipeline(&ctx, &path, &lang, &work).await;
        let _ = std::fs::remove_dir_all(&work);
        match res {
            Ok((transcript, analysis)) => {
                if let Err(e) = save_meeting(&app, &path, &transcript, &analysis) {
                    let _ = app.emit("job", json!({ "kind": "log", "t": now_ms(), "level": "warn", "msg": format!("Could not save to history: {e}") }));
                } else {
                    let _ = app.emit("job", json!({ "kind": "log", "t": now_ms(), "level": "ok", "msg": "Saved to history" }));
                }
                let _ = app.emit("job", json!({ "kind": "done", "transcript": transcript, "analysis": analysis }));
            }
            Err(e) => {
                let _ = app.emit("job", json!({ "kind": "error", "msg": e }));
            }
        }
    });
    Ok(())
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![get_settings, save_settings, file_info, save_text, analyze, list_meetings, load_meeting, delete_meeting])
        .run(tauri::generate_context!())
        .expect("error while running Meeting AI");
}
