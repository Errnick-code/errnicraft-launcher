use crate::manifest::{Manifest, ManifestFile, SyncPlan};
use anyhow::{Context, Result};
use sha1::{Digest, Sha1};
use std::path::PathBuf;
use std::io::Read;

pub fn base_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        PathBuf::from(appdata).join("errnicraft")
    } else if let Ok(home) = std::env::var("USERPROFILE") {
        PathBuf::from(home).join("errnicraft")
    } else {
        PathBuf::from("errnicraft")
    }
}

pub fn settings_path() -> PathBuf {
    base_dir().join("settings.json")
}

pub fn instance_dir() -> PathBuf {
    if let Ok(text) = std::fs::read_to_string(settings_path()) {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(dir) = parsed["instance_dir"].as_str() {
                let trimmed = dir.trim();
                if !trimmed.is_empty() {
                    return PathBuf::from(trimmed);
                }
            }
        }
    }
    base_dir().join("instance")
}

pub fn save_instance_dir(path: &PathBuf) -> Result<()> {
    std::fs::create_dir_all(base_dir())?;
    let mut settings: serde_json::Value = std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    settings["instance_dir"] = serde_json::Value::String(path.to_string_lossy().to_string());
    std::fs::write(settings_path(), serde_json::to_string_pretty(&settings)?)?;
    Ok(())
}

pub fn migrate_old_base_dir() {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let old = PathBuf::from(&appdata).join("ERRNICraft");
        let new = PathBuf::from(&appdata).join("errnicraft");
        if old.exists() && !new.exists() {
            let _ = std::fs::rename(&old, &new);
        }
    }
}

pub fn file_sha1(path: &PathBuf) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha1::new();
    let mut buf = [0u8; 65536];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(_) => return None,
        }
    }
    Some(hex::encode(hasher.finalize()))
}

pub async fn fetch_manifest(url: &str) -> Result<Manifest> {
    let client = reqwest::Client::builder()
        .user_agent("ERRNICraftLauncher/0.1.0")
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    client
        .get(url)
        .send()
        .await
        .with_context(|| format!("fetch failed: {url}"))?
        .error_for_status()?
        .json::<Manifest>()
        .await
        .context("manifest parse failed")
}

pub fn build_plan(manifest: &Manifest, root: &PathBuf) -> SyncPlan {
    let mut todo: Vec<ManifestFile> = Vec::new();
    let mut bytes: u64 = 0;
    for file in &manifest.files {
        if file.path.starts_with("saves/") || file.path.starts_with("saves\\") {
            continue;
        }
        if file.path.split(['/', '\\']).any(|part| part == "..") {
            continue;
        }
        let local = root.join(&file.path);
        let fresh = !file.overwrite
            && local.exists()
            && file_sha1(&local).map(|h| h == file.sha1).unwrap_or(false);
        if !fresh {
            bytes += file.size;
            todo.push(file.clone());
        }
    }
    SyncPlan {
        pack_version: manifest.pack_version.clone(),
        total_files: manifest.files.len(),
        to_download: todo,
        total_bytes: bytes,
    }
}

pub async fn download_file(client: &reqwest::Client, file: &ManifestFile, root: &PathBuf) -> Result<()> {
    let target = root.join(&file.path);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = client
        .get(&file.url)
        .send()
        .await
        .with_context(|| format!("download failed: {}", file.url))?
        .error_for_status()?
        .bytes()
        .await?;
    let mut hasher = Sha1::new();
    hasher.update(&bytes);
    let got = hex::encode(hasher.finalize());
    anyhow::ensure!(got == file.sha1, "sha1 mismatch for {}", file.path);
    let tmp = target.with_extension("part");
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, &target)?;
    Ok(())
}

pub fn state_path(root: &PathBuf) -> PathBuf {
    root.join(".errnicraft-state.json")
}

pub fn install_state(root: &PathBuf) -> (bool, Option<String>, Option<String>, Option<String>, Option<String>) {
    let path = state_path(root);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return (false, None, None, None, None);
    };
    let parsed: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return (false, None, None, None, None),
    };
    let has_jars = std::fs::read_dir(root.join("mods"))
        .map(|entries| {
            entries
                .flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(".jar"))
        })
        .unwrap_or(false);
    (
        has_jars,
        parsed["pack_version"].as_str().map(|s| s.to_string()),
        parsed["minecraft"].as_str().map(|s| s.to_string()),
        parsed["fabric_loader"].as_str().map(|s| s.to_string()),
        parsed["fabric_api"].as_str().map(|s| s.to_string()),
    )
}

pub fn mark_installed(
    root: &PathBuf,
    pack_version: &str,
    minecraft: &str,
    fabric_loader: &Option<String>,
    fabric_api: &Option<String>,
) -> Result<()> {
    std::fs::create_dir_all(root)?;
    let body = serde_json::json!({
        "pack_version": pack_version,
        "minecraft": minecraft,
        "fabric_loader": fabric_loader,
        "fabric_api": fabric_api
    });
    std::fs::write(state_path(root), serde_json::to_string_pretty(&body)?)?;
    Ok(())
}

pub fn count_files(dir: &PathBuf) -> u64 {
    let mut count: u64 = 0;
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return 0,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            count += count_files(&path);
        } else {
            count += 1;
        }
        if count > 100000 {
            break;
        }
    }
    count
}

pub async fn run_sync(manifest: &Manifest, root: &PathBuf, mut on_file: impl FnMut(usize, usize, &str)) -> Result<usize> {
    let plan = build_plan(manifest, root);
    let total = plan.to_download.len();
    let client = reqwest::Client::builder()
        .user_agent("ERRNICraftLauncher/0.1.0")
        .build()?;
    for (i, file) in plan.to_download.iter().enumerate() {
        download_file(&client, file, root).await?;
        on_file(i + 1, total, &file.path);
    }
    Ok(total)
}
