use anyhow::{Context, Result};
use futures::StreamExt;
use serde::Serialize;
use std::io::Write;
use std::path::PathBuf;
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize)]
pub struct JavaInstallation {
    pub path: String,
    pub label: String,
    pub version: String,
}

fn settings_json() -> serde_json::Value {
    std::fs::read_to_string(crate::sync::settings_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

fn write_settings(value: &serde_json::Value) -> Result<()> {
    std::fs::create_dir_all(crate::sync::base_dir())?;
    std::fs::write(
        crate::sync::settings_path(),
        serde_json::to_string_pretty(value)?,
    )?;
    Ok(())
}

pub fn selected_java_path() -> Option<PathBuf> {
    let settings = settings_json();
    let raw = settings["java_path"].as_str()?;
    let path = PathBuf::from(raw);
    if path.exists() {
        Some(path)
    } else {
        None
    }
}

pub fn save_selected_java(path: Option<&str>) -> Result<()> {
    let mut settings = settings_json();
    match path {
        Some(value) => {
            settings["java_path"] = serde_json::Value::String(value.to_string());
        }
        None => {
            if let Some(obj) = settings.as_object_mut() {
                obj.remove("java_path");
            }
        }
    }
    write_settings(&settings)
}

fn candidate_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let runtime = crate::sync::instance_dir().join("runtime");
    dirs.push(runtime.join("jdk-25"));
    dirs.push(runtime.join("jre-25"));
    if let Ok(home) = std::env::var("JAVA_HOME") {
        dirs.push(PathBuf::from(home));
    }
    for base in [
        r"C:\Program Files\Java",
        r"C:\Program Files\Eclipse Adoptium",
        r"C:\Program Files\Microsoft",
        r"C:\Program Files\Amazon Corretto",
        r"C:\Program Files\Zulu",
        r"C:\Program Files (x86)\Java",
    ] {
        let root = PathBuf::from(base);
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                if entry.path().is_dir() {
                    dirs.push(entry.path());
                }
            }
        }
    }
    dirs
}

fn java_version_label(exe: &PathBuf) -> String {
    let java_exe = exe.with_file_name("java.exe");
    let target = if java_exe.exists() { &java_exe } else { exe };
    use std::os::windows::process::CommandExt;
    let output = std::process::Command::new(target)
        .arg("-version")
        .creation_flags(0x08000000)
        .output();
    match output {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stderr).to_string();
            let first = text.lines().next().unwrap_or("").trim().to_string();
            if first.is_empty() {
                "Java".to_string()
            } else {
                first
            }
        }
        Err(_) => "Java".to_string(),
    }
}

pub fn list_installations() -> Vec<JavaInstallation> {
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<JavaInstallation> = Vec::new();
    for dir in candidate_dirs() {
        let exe_w = dir.join("bin").join("javaw.exe");
        let exe_c = dir.join("bin").join("java.exe");
        let exe = if exe_w.exists() {
            exe_w
        } else if exe_c.exists() {
            exe_c
        } else {
            continue;
        };
        let key = exe.to_string_lossy().to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(JavaInstallation {
            path: exe.to_string_lossy().to_string(),
            label: java_version_label(&exe),
            version: exe_file_version(&exe),
        });
    }
    out
}

fn exe_file_version(exe: &PathBuf) -> String {
    let label = java_version_label(exe);
    label
        .split('"')
        .nth(1)
        .map(|s| s.to_string())
        .unwrap_or_default()
}

pub fn is_java25(exe: &PathBuf) -> bool {
    exe_file_version(exe)
        .split('.')
        .next()
        .map(|major| major == "25")
        .unwrap_or(false)
}

pub fn find_java25(instance: &PathBuf) -> Option<PathBuf> {
    if let Some(selected) = selected_java_path() {
        if is_java25(&selected) {
            return Some(selected);
        }
    }
    let _ = instance;
    for dir in candidate_dirs() {
        for name in ["javaw.exe", "java.exe"] {
            let exe = dir.join("bin").join(name);
            if exe.exists() && is_java25(&exe) {
                return Some(exe);
            }
        }
    }
    None
}

pub fn find_java(instance: &PathBuf) -> Option<PathBuf> {
    if let Some(selected) = selected_java_path() {
        return Some(selected);
    }
    let _ = instance;
    for dir in candidate_dirs() {
        let exe_w = dir.join("bin").join("javaw.exe");
        if exe_w.exists() {
            return Some(exe_w);
        }
        let exe_c = dir.join("bin").join("java.exe");
        if exe_c.exists() {
            return Some(exe_c);
        }
    }
    None
}

pub const TEMURIN_URL: &str =
    "https://api.adoptium.net/v3/binary/latest/25/ga/windows/x64/jre/hotspot/normal/eclipse";

pub async fn ensure_java(app: AppHandle) -> Result<String> {
    let instance = crate::sync::instance_dir();
    let ready = instance.join("runtime").join("jdk-25").join("bin").join("javaw.exe");
    if ready.exists() {
        return Ok(ready.to_string_lossy().to_string());
    }
    if let Some(found) = find_java25(&instance) {
        return Ok(found.to_string_lossy().to_string());
    }

    let runtime_dir = instance.join("runtime");
    std::fs::create_dir_all(&runtime_dir)?;
    let zip_path = runtime_dir.join("jre25.zip");
    let client = reqwest::Client::builder()
        .user_agent("ERRNICraftLauncher/0.1.0")
        .timeout(std::time::Duration::from_secs(600))
        .build()?;
    let response = client
        .get(TEMURIN_URL)
        .send()
        .await
        .context("Нет связи при скачивании Java")?
        .error_for_status()
        .context("Источник Java недоступен")?;
    let total = response.content_length().unwrap_or(0);
    let mut stream = response.bytes_stream();
    let mut file = std::fs::File::create(&zip_path)?;
    let mut downloaded: u64 = 0;
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.context("Ошибка загрузки Java")?;
        file.write_all(&bytes)?;
        downloaded += bytes.len() as u64;
        let _ = app.emit(
            "sync-progress",
            serde_json::json!({
                "done": 0,
                "total": 1,
                "path": "Java 25",
                "bytes_done": downloaded,
                "bytes_total": total,
            }),
        );
    }
    drop(file);

    let extract_dir = runtime_dir.join("jdk-25-extract");
    if extract_dir.exists() {
        std::fs::remove_dir_all(&extract_dir)?;
    }
    std::fs::create_dir_all(&extract_dir)?;
    {
        let file = std::fs::File::open(&zip_path)?;
        let mut archive = zip::ZipArchive::new(file)?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            let name = entry.name().to_string();
            let out = extract_dir.join(&name);
            if entry.is_dir() {
                std::fs::create_dir_all(&out)?;
            } else {
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut out_file = std::fs::File::create(&out)?;
                std::io::copy(&mut entry, &mut out_file)?;
            }
        }
    }
    let _ = std::fs::remove_file(&zip_path);

    let inner = std::fs::read_dir(&extract_dir)?
        .flatten()
        .find(|e| e.path().is_dir())
        .map(|e| e.path())
        .context("Архив Java повреждён")?;
    let dest = runtime_dir.join("jdk-25");
    if dest.exists() {
        std::fs::remove_dir_all(&dest)?;
    }
    std::fs::rename(&inner, &dest)?;
    let _ = std::fs::remove_dir_all(&extract_dir);

    let exe = dest.join("bin").join("javaw.exe");
    anyhow::ensure!(exe.exists(), "Java не установилась");
    save_selected_java(Some(&exe.to_string_lossy()))?;
    Ok(exe.to_string_lossy().to_string())
}
