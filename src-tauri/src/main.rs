#![windows_subsystem = "windows"]

mod accounts;
mod clientsync;
mod gamefiles;
mod java;
mod launch;
mod manifest;
mod server;
mod sync;

use serde::Serialize;
use tauri::{Emitter, Manager};

const DEFAULT_MANIFEST_URL: &str = "https://example.invalid/errnicraft/manifest.json";
const DEFAULT_HOST: &str = "d6.rustix.me";
const DEFAULT_PORT: u16 = 26529;
const DEFAULT_MINECRAFT: &str = "26.1.2";

#[derive(Debug, Clone, Serialize)]
struct AppInfo {
    name: String,
    version: String,
    instance_dir: String,
    minecraft: String,
    server: String,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        name: "ERRNICRAFT Launcher".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        instance_dir: sync::instance_dir().display().to_string(),
        minecraft: DEFAULT_MINECRAFT.to_string(),
        server: format!("{DEFAULT_HOST}:{DEFAULT_PORT}"),
    }
}

#[tauri::command]
async fn ping_server(host: Option<String>, port: Option<u16>) -> server::ServerStatus {
    let host = host.unwrap_or_else(|| DEFAULT_HOST.to_string());
    let port = port.unwrap_or(DEFAULT_PORT);
    server::ping(&host, port).await
}

#[tauri::command]
async fn sync_preview(manifest_url: Option<String>) -> Result<manifest::SyncPlan, String> {
    let url = manifest_url.unwrap_or_else(|| DEFAULT_MANIFEST_URL.to_string());
    let manifest = sync::fetch_manifest(&url).await.map_err(|e| e.to_string())?;
    Ok(sync::build_plan(&manifest, &sync::instance_dir()))
}

async fn do_sync(app: &tauri::AppHandle, url: &str, root: &std::path::PathBuf) -> Result<usize, String> {
    let manifest = sync::fetch_manifest(url).await.map_err(|e| format!("{e:#}"))?;
    let version = manifest.pack_version.clone();
    let minecraft = manifest.minecraft.clone();
    let loader = manifest.fabric_loader.clone();
    let api = manifest.fabric_api.clone();
    let handle = app.clone();
    let result = sync::run_sync(&manifest, root, |done, total, path| {
        let _ = handle.emit(
            "sync-progress",
            serde_json::json!({ "done": done, "total": total, "path": path }),
        );
    })
    .await
    .map_err(|e| format!("{e:#}"))?;
    sync::mark_installed(root, &version, &minecraft, &loader, &api).map_err(|e| e.to_string())?;
    Ok(result)
}

#[tauri::command]
async fn sync_run(app: tauri::AppHandle, manifest_url: Option<String>) -> Result<usize, String> {
    let url = manifest_url.unwrap_or_else(|| DEFAULT_MANIFEST_URL.to_string());
    do_sync(&app, &url, &sync::instance_dir()).await
}

#[tauri::command]
async fn sync_run_to(app: tauri::AppHandle, target_dir: String, manifest_url: Option<String>) -> Result<usize, String> {
    let url = manifest_url.unwrap_or_else(|| DEFAULT_MANIFEST_URL.to_string());
    let root = std::path::PathBuf::from(target_dir.trim());
    if root.as_os_str().is_empty() {
        return Err("Папка не выбрана".to_string());
    }
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    do_sync(&app, &url, &root).await
}

#[derive(serde::Serialize)]
struct InstallState {
    installed: bool,
    pack_version: Option<String>,
    minecraft: Option<String>,
    fabric_loader: Option<String>,
    fabric_api: Option<String>,
}

#[tauri::command]
fn get_install_state() -> InstallState {
    let (installed, pack_version, minecraft, fabric_loader, fabric_api) =
        sync::install_state(&sync::instance_dir());
    InstallState {
        installed,
        pack_version,
        minecraft,
        fabric_loader,
        fabric_api,
    }
}

#[derive(serde::Serialize)]
struct VersionCheck {
    status: String,
    local_pack: Option<String>,
    remote_pack: Option<String>,
    local_mc: Option<String>,
    remote_mc: Option<String>,
    local_loader: Option<String>,
    remote_loader: Option<String>,
}

#[tauri::command]
async fn check_build_versions(manifest_url: Option<String>) -> VersionCheck {
    let (installed, local_pack, local_mc, local_loader, _local_api) =
        sync::install_state(&sync::instance_dir());
    let url = manifest_url.unwrap_or_else(|| DEFAULT_MANIFEST_URL.to_string());
    let manifest = match sync::fetch_manifest(&url).await {
        Ok(m) => m,
        Err(_) => {
            return VersionCheck {
                status: if installed { "manifest_unavailable" } else { "not_installed" }.to_string(),
                local_pack,
                remote_pack: None,
                local_mc,
                remote_mc: None,
                local_loader,
                remote_loader: None,
            }
        }
    };
    let differs = installed
        && (manifest.pack_version != local_pack.clone().unwrap_or_default()
            || manifest.minecraft != local_mc.clone().unwrap_or_default()
            || manifest.fabric_loader != local_loader);
    VersionCheck {
        status: if !installed {
            "not_installed".to_string()
        } else if differs {
            "update".to_string()
        } else {
            "ok".to_string()
        },
        local_pack,
        remote_pack: Some(manifest.pack_version),
        local_mc,
        remote_mc: Some(manifest.minecraft),
        local_loader,
        remote_loader: manifest.fabric_loader,
    }
}

#[tauri::command]
fn list_mods() -> Vec<String> {
    let dir = sync::instance_dir().join("mods");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".jar"))
        .collect();
    names.sort();
    names
}

#[derive(serde::Serialize)]
struct ContentEntry {
    name: String,
    kind: String,
    enabled: bool,
    mod_id: String,
    version: String,
    display_name: String,
    icon_data: Option<String>,
}

fn read_fabric_meta(path: &std::path::Path) -> (String, String, String, Option<String>) {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::io::Read as _;
    let fallback_id = path
        .file_name()
        .map(|n| n.to_string_lossy().trim_end_matches(".jar").trim_end_matches(".disabled").to_string())
        .unwrap_or_default();
    let Ok(file) = std::fs::File::open(path) else {
        return (fallback_id, String::new(), String::new(), None);
    };
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return (fallback_id, String::new(), String::new(), None);
    };
    let parsed: serde_json::Value = {
        let Ok(mut entry) = archive.by_name("fabric.mod.json") else {
            return (fallback_id, String::new(), String::new(), None);
        };
        let mut text = String::new();
        if entry.read_to_string(&mut text).is_err() {
            return (fallback_id, String::new(), String::new(), None);
        }
        match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => return (fallback_id, String::new(), String::new(), None),
        }
    };
    let mod_id = parsed["id"].as_str().unwrap_or(&fallback_id).to_string();
    let version = parsed["version"].as_str().unwrap_or("").to_string();
    let display_name = parsed["name"].as_str().unwrap_or("").to_string();
    let mut icon_data: Option<String> = None;
    if let Some(icon_path) = parsed["icon"].as_str() {
        if let Ok(mut icon_entry) = archive.by_name(icon_path) {
            let mut bytes: Vec<u8> = Vec::new();
            if icon_entry.read_to_end(&mut bytes).is_ok() && bytes.len() <= 512 * 1024 {
                icon_data = Some(STANDARD.encode(&bytes));
            }
        }
    }
    (mod_id, version, display_name, icon_data)
}

fn scan_kind(root: &std::path::Path, folder: &str, kind: &str, exts: &[&str]) -> Vec<ContentEntry> {
    let dir = root.join(folder);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<ContentEntry> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let lower = name.to_lowercase();
        let disabled = lower.ends_with(".disabled");
        let base = if disabled { &name[..name.len() - ".disabled".len()] } else { &name[..] };
        if exts.iter().any(|e| base.to_lowercase().ends_with(e)) {
            let (mod_id, version, display_name, icon_data) = if kind == "mods" {
                read_fabric_meta(&entry.path())
            } else {
                (String::new(), String::new(), String::new(), None)
            };
            out.push(ContentEntry {
                name: base.to_string(),
                kind: kind.to_string(),
                enabled: !disabled,
                mod_id,
                version,
                display_name,
                icon_data,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[tauri::command]
fn list_content() -> Vec<ContentEntry> {
    let root = sync::instance_dir();
    let mut out = scan_kind(&root, "mods", "mods", &[".jar"]);
    out.extend(scan_kind(&root, "resourcepacks", "resourcepacks", &[".zip", ".jar"]));
    out.extend(scan_kind(&root, "shaderpacks", "shaders", &[".zip", ".jar"]));
    out
}

fn safe_file_name(name: &str) -> Result<String, String> {
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err("bad name".to_string());
    }
    Ok(name.to_string())
}

#[tauri::command]
fn set_mod_enabled(name: String, enabled: bool) -> Result<(), String> {
    let name = safe_file_name(&name)?;
    let dir = sync::instance_dir().join("mods");
    let current = dir.join(&name);
    let renamed = if enabled {
        dir.join(name.trim_end_matches(".disabled"))
    } else {
        dir.join(format!("{name}.disabled"))
    };
    if current.exists() {
        std::fs::rename(&current, &renamed).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn delete_mod(name: String) -> Result<(), String> {
    let name = safe_file_name(&name)?;
    let dir = sync::instance_dir().join("mods");
    for candidate in [dir.join(&name), dir.join(format!("{name}.disabled"))] {
        if candidate.exists() {
            std::fs::remove_file(&candidate).map_err(|e| e.to_string())?;
            return Ok(());
        }
    }
    Ok(())
}

#[derive(serde::Serialize)]
struct FolderInfo {
    name: String,
    files: u64,
    modified: String,
}

#[tauri::command]
fn list_folders() -> Vec<FolderInfo> {
    let root = sync::instance_dir();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut folders: Vec<FolderInfo> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let modified = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .map(|t| {
                    let dt: chrono::DateTime<chrono::Utc> = t.into();
                    dt.format("%d.%m.%Y, %H:%M").to_string()
                })
                .unwrap_or_default();
            FolderInfo {
                name: e.file_name().to_string_lossy().to_string(),
                files: 0,
                modified,
            }
        })
        .collect();
    for folder in &mut folders {
        folder.files = sync::count_files(&root.join(&folder.name));
    }
    folders.sort_by(|a, b| a.name.cmp(&b.name));
    folders
}

#[derive(serde::Serialize)]
struct DirEntryView {
    name: String,
    is_dir: bool,
    size: u64,
    modified: String,
    created: String,
    items: u64,
}

#[tauri::command]
fn list_dir(rel: Option<String>) -> Result<Vec<DirEntryView>, String> {
    let root = sync::instance_dir();
    let rel = rel.unwrap_or_default();
    let rel_clean: std::path::PathBuf = rel
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if rel_clean.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err("outside instance".to_string());
    }
    let dir = root.join(&rel_clean);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let root_canon = root.canonicalize().map_err(|e| e.to_string())?;
    let dir_canon = dir.canonicalize().map_err(|e| e.to_string())?;
    if !dir_canon.starts_with(&root_canon) {
        return Err("outside instance".to_string());
    }
    let entries = std::fs::read_dir(&dir).map_err(|e| e.to_string())?;
    let mut out: Vec<DirEntryView> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let metadata = entry.metadata().ok();
        let is_dir = path.is_dir();
        let size = if is_dir {
            0
        } else {
            metadata.as_ref().map(|m| m.len()).unwrap_or(0)
        };
        let modified = metadata
            .as_ref()
            .and_then(|m| m.modified().ok())
            .map(|t| {
                let dt: chrono::DateTime<chrono::Utc> = t.into();
                dt.format("%d.%m.%Y, %H:%M").to_string()
            })
            .unwrap_or_default();
        let created = metadata
            .as_ref()
            .and_then(|m| m.created().ok())
            .map(|t| {
                let dt: chrono::DateTime<chrono::Utc> = t.into();
                dt.format("%d.%m.%Y, %H:%M").to_string()
            })
            .unwrap_or_default();
        let items = if is_dir { sync::count_files(&path) } else { 0 };
        out.push(DirEntryView {
            name: entry.file_name().to_string_lossy().to_string(),
            is_dir,
            size,
            modified,
            created,
            items,
        });
    }
    out.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    });
    Ok(out)
}

fn resolve_inside(rel: &str) -> Result<std::path::PathBuf, String> {
    let root = sync::instance_dir();
    let clean: std::path::PathBuf = rel
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if clean.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err("outside instance".to_string());
    }
    let target = root.join(&clean);
    let root_canon = root.canonicalize().map_err(|e| e.to_string())?;
    let parent = target.parent().unwrap_or(&target).to_path_buf();
    let parent_canon = parent.canonicalize().unwrap_or_else(|_| parent.clone());
    if !parent_canon.starts_with(&root_canon) && !parent_canon.eq(&root_canon) {
        return Err("outside instance".to_string());
    }
    Ok(target)
}

#[tauri::command]
fn create_entry(rel_dir: String, name: String, is_dir: bool) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() || name.contains('/') || name.contains('\\') || name == ".." || name == "." {
        return Err("bad name".to_string());
    }
    let dir = resolve_inside(&rel_dir)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let target = dir.join(name);
    if target.exists() {
        return Err("already exists".to_string());
    }
    if is_dir {
        std::fs::create_dir(&target).map_err(|e| e.to_string())
    } else {
        std::fs::File::create_new(&target).map(|_| ()).map_err(|e| e.to_string())
    }
}

#[tauri::command]
fn delete_entries(paths: Vec<String>) -> Result<(), String> {
    for rel in &paths {
        if rel.trim().is_empty() {
            continue;
        }
        let target = resolve_inside(rel)?;
        if target.is_dir() {
            std::fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
        } else if target.exists() {
            std::fs::remove_file(&target).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[tauri::command]
fn import_files(sources: Vec<String>, rel_dir: String) -> Result<(), String> {
    let dir = resolve_inside(&rel_dir)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for src in &sources {
        let source = std::path::PathBuf::from(src);
        let Some(file_name) = source.file_name() else {
            continue;
        };
        let target = dir.join(file_name);
        std::fs::copy(&source, &target).map_err(|e| e.to_string())?;
    }
    Ok(())
}

static INSTALLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[tauri::command]
fn set_installing_state(value: bool) {
    INSTALLING.store(value, std::sync::atomic::Ordering::SeqCst);
}

#[tauri::command]
fn force_close_app(app: tauri::AppHandle) {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.destroy();
    }
    app.exit(0);
}

#[derive(serde::Serialize)]
struct HardwareInfo {
    ram_mb: u64,
    cores: usize,
}

#[tauri::command]
fn get_hardware_info() -> HardwareInfo {
    HardwareInfo {
        ram_mb: get_total_memory_mb(),
        cores: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
    }
}

#[tauri::command]
fn get_total_memory_mb() -> u64 {
    let mut status: windows_sys::Win32::System::SystemInformation::MEMORYSTATUSEX =
        unsafe { std::mem::zeroed() };
    status.dwLength =
        std::mem::size_of::<windows_sys::Win32::System::SystemInformation::MEMORYSTATUSEX>() as u32;
    let ok = unsafe {
        windows_sys::Win32::System::SystemInformation::GlobalMemoryStatusEx(&mut status)
    };
    if ok != 0 {
        status.ullTotalPhys / (1024 * 1024)
    } else {
        0
    }
}

fn copy_recursive(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_recursive(&path, &target)?;
        } else {
            std::fs::copy(&path, &target).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[tauri::command]
fn move_instance(target: String) -> Result<String, String> {
    let target = std::path::PathBuf::from(target.trim());
    if target.as_os_str().is_empty() {
        return Err("Папка не выбрана".to_string());
    }
    let current = sync::instance_dir();
    if target == current {
        return Ok(target.to_string_lossy().to_string());
    }
    if target.exists() {
        let mut entries = std::fs::read_dir(&target).map_err(|e| e.to_string())?;
        if entries.next().is_some() {
            return Err("Папка не пустая".to_string());
        }
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if current.exists() {
        match std::fs::rename(&current, &target) {
            Ok(()) => {}
            Err(_) => {
                copy_recursive(&current, &target)?;
                std::fs::remove_dir_all(&current).map_err(|e| e.to_string())?;
            }
        }
    } else {
        std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    }
    sync::save_instance_dir(&target).map_err(|e| e.to_string())?;
    Ok(target.to_string_lossy().to_string())
}

const LAUNCHER_REPO: &str = "Errnick-code/errnicraft-launcher";

#[derive(serde::Serialize)]
struct LauncherUpdate {
    available: bool,
    latest: String,
    asset_url: String,
    asset_name: String,
    asset_digest: String,
}

fn asset_digest_of(asset: &serde_json::Value) -> String {
    asset["digest"]
        .as_str()
        .unwrap_or("")
        .trim_start_matches("sha256:")
        .to_string()
}

async fn fetch_launcher_latest() -> Result<LauncherUpdate, String> {
    let client = reqwest::Client::builder()
        .user_agent("ERRNICraftLauncher/0.1.0")
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let value: serde_json::Value = client
        .get(format!("https://api.github.com/repos/{LAUNCHER_REPO}/releases/latest"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let tag = value["tag_name"].as_str().unwrap_or("").trim_start_matches('v').to_string();
    let (asset_url, asset_name, asset_digest) = value["assets"]
        .as_array()
        .and_then(|assets| {
            assets.iter().find(|asset| {
                asset["name"]
                    .as_str()
                    .map(|n| n.to_lowercase().ends_with(".exe"))
                    .unwrap_or(false)
            })
        })
        .map(|asset| {
            (
                asset["browser_download_url"].as_str().unwrap_or("").to_string(),
                asset["name"].as_str().unwrap_or("").to_string(),
                asset_digest_of(asset),
            )
        })
        .unwrap_or_default();
    let current = env!("CARGO_PKG_VERSION");
    Ok(LauncherUpdate {
        available: !tag.is_empty() && tag != current,
        latest: tag,
        asset_url,
        asset_name,
        asset_digest,
    })
}

#[tauri::command]
async fn check_launcher_update() -> Result<LauncherUpdate, String> {
    fetch_launcher_latest().await
}

#[derive(serde::Serialize)]
struct LauncherRelease {
    tag: String,
    published_at: String,
    prerelease: bool,
    body: String,
    asset_url: String,
    asset_name: String,
    asset_digest: String,
    is_current: bool,
}

#[tauri::command]
async fn list_launcher_releases() -> Result<Vec<LauncherRelease>, String> {
    let client = reqwest::Client::builder()
        .user_agent("ERRNICraftLauncher/1.0.0")
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let value: serde_json::Value = client
        .get(format!(
            "https://api.github.com/repos/{LAUNCHER_REPO}/releases?per_page=30"
        ))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let current = env!("CARGO_PKG_VERSION");
    let mut releases = Vec::new();
    if let Some(items) = value.as_array() {
        for item in items {
            let tag = item["tag_name"].as_str().unwrap_or("").to_string();
            if tag.is_empty() {
                continue;
            }
            let (asset_url, asset_name, asset_digest) = item["assets"]
                .as_array()
                .and_then(|assets| {
                    assets.iter().find(|asset| {
                        asset["name"]
                            .as_str()
                            .map(|n| n.to_lowercase().ends_with(".exe"))
                            .unwrap_or(false)
                    })
                })
                .map(|asset| {
                    (
                        asset["browser_download_url"].as_str().unwrap_or("").to_string(),
                        asset["name"].as_str().unwrap_or("").to_string(),
                        asset_digest_of(asset),
                    )
                })
                .unwrap_or_default();
            releases.push(LauncherRelease {
                is_current: tag.trim_start_matches('v') == current,
                tag,
                published_at: item["published_at"].as_str().unwrap_or("").to_string(),
                prerelease: item["prerelease"].as_bool().unwrap_or(false),
                body: item["body"].as_str().unwrap_or("").to_string(),
                asset_url,
                asset_name,
                asset_digest,
            });
        }
    }
    Ok(releases)
}

#[tauri::command]
async fn download_launcher_update(
    app: tauri::AppHandle,
    asset_url: Option<String>,
    asset_name: Option<String>,
    asset_digest: Option<String>,
) -> Result<String, String> {
    use futures::StreamExt;
    use std::io::Write as _;
    use tauri::Emitter;
    let latest = match (asset_url, asset_name) {
        (Some(url), Some(name)) if !url.is_empty() => LauncherUpdate {
            available: true,
            latest: String::new(),
            asset_url: url,
            asset_name: name,
            asset_digest: asset_digest.unwrap_or_default(),
        },
        _ => fetch_launcher_latest().await?,
    };
    if !latest.available || latest.asset_url.is_empty() {
        return Ok(String::new());
    }
    let update_dir = std::env::temp_dir().join("errnicraft-update");
    std::fs::create_dir_all(&update_dir).map_err(|e| e.to_string())?;
    let file_name = if latest.asset_name.is_empty() {
        "errnicraft-launcher.exe".to_string()
    } else {
        latest.asset_name.clone()
    };
    let dest = update_dir.join(&file_name);
    let client = reqwest::Client::builder()
        .user_agent("ERRNICraftLauncher/0.1.0")
        .timeout(std::time::Duration::from_secs(600))
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = client
        .get(&latest.asset_url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    let total = response.content_length().unwrap_or(0);
    let mut file = std::fs::File::create(&dest).map_err(|e| e.to_string())?;
    let mut downloaded: u64 = 0;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| e.to_string())?;
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        downloaded += bytes.len() as u64;
        let _ = app.emit(
            "sync-progress",
            serde_json::json!({
                "done": 0,
                "total": 1,
                "path": file_name,
                "bytes_done": downloaded,
                "bytes_total": total,
                "stage": "launcher",
            }),
        );
    }
    drop(file);
    if !latest.asset_digest.trim().is_empty() {
        use sha2::{Digest, Sha256};
        use std::io::Read as _;
        let mut hasher = Sha256::new();
        let mut downloaded_file = std::fs::File::open(&dest).map_err(|e| e.to_string())?;
        let mut buf = [0u8; 65536];
        loop {
            let n = downloaded_file.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let actual = hex::encode(hasher.finalize());
        if !actual.eq_ignore_ascii_case(latest.asset_digest.trim()) {
            let _ = std::fs::remove_file(&dest);
            return Err("Хэш скачанного обновления не совпал с GitHub — замена отменена".to_string());
        }
    }
    let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let script_path = std::env::temp_dir().join("errnicraft-update.bat");
    let script_body = format!(
        "@echo off\r\nping -n 3 127.0.0.1 >nul\r\n:retry\r\ndel /f \"{current}\" 2>nul\r\nif exist \"{current}\" (ping -n 2 127.0.0.1 >nul & goto retry)\r\nmove /y \"{dest}\" \"{current}\" >nul\r\nrd /s /q \"{update_dir}\"\r\ndel /f \"%~f0\"\r\n",
        current = current_exe.display(),
        dest = dest.display(),
        update_dir = update_dir.display(),
    );
    std::fs::write(&script_path, script_body).map_err(|e| e.to_string())?;
    use std::os::windows::process::CommandExt;
    std::process::Command::new("cmd")
        .args(["/C", &script_path.to_string_lossy().to_string()])
        .creation_flags(0x08000000)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(dest.to_string_lossy().to_string())
}

#[tauri::command]
async fn repair_version(app: tauri::AppHandle) -> Result<(), String> {
    clientsync::repair_command(app).await
}

#[derive(Debug, Clone, Serialize)]
struct LogFileView {
    name: String,
    size: u64,
    modified_unix: u64,
}

#[tauri::command]
fn list_log_files() -> Vec<LogFileView> {
    let logs_dir = sync::instance_dir().join("logs");
    let Ok(entries) = std::fs::read_dir(&logs_dir) else {
        return Vec::new();
    };
    let mut files: Vec<LogFileView> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let lower = name.to_lowercase();
        if !lower.ends_with(".log") && !lower.ends_with(".log.gz") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let modified_unix = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        files.push(LogFileView {
            name,
            size: meta.len(),
            modified_unix,
        });
    }
    files.sort_by(|a, b| b.modified_unix.cmp(&a.modified_unix));
    files
}

#[tauri::command]
fn get_log_tail(lines: Option<usize>, file: Option<String>) -> Vec<String> {
    let safe_name = file
        .as_deref()
        .and_then(|raw| {
            std::path::Path::new(raw)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
        })
        .filter(|name| {
            let lower = name.to_lowercase();
            lower.ends_with(".log") || lower.ends_with(".log.gz")
        })
        .unwrap_or_else(|| "latest.log".to_string());
    let path = sync::instance_dir().join("logs").join(&safe_name);
    let text = if safe_name.to_lowercase().ends_with(".gz") {
        use std::io::Read as _;
        let Ok(file) = std::fs::File::open(&path) else {
            return Vec::new();
        };
        let mut decoder = flate2::read::GzDecoder::new(file);
        let mut buf = String::new();
        if decoder.read_to_string(&mut buf).is_err() {
            return Vec::new();
        }
        buf
    } else {
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Vec::new();
        };
        text
    };
    let limit = lines.unwrap_or(200);
    text.lines()
        .rev()
        .take(limit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|s| s.to_string())
        .collect()
}

static LOG_WATCHER_STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();

#[tauri::command]
fn start_log_watcher(app: tauri::AppHandle) {
    use tauri::Emitter;
    let _ = LOG_WATCHER_STARTED.get_or_init(|| {
        std::thread::spawn(move || {
            let mut signature: Option<(u64, Option<std::time::SystemTime>)> = None;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(700));
                let path = sync::instance_dir().join("logs").join("latest.log");
                let current = std::fs::metadata(&path)
                    .ok()
                    .map(|m| (m.len(), m.modified().ok()));
                if current != signature {
                    let had_value = signature.is_some();
                    signature = current;
                    if had_value {
                        let _ = app.emit("log-changed", ());
                    }
                }
            }
        });
    });
}

#[tauri::command]
fn open_instance_path(rel: Option<String>) -> Result<(), String> {
    let root = sync::instance_dir();
    let target = match rel {
        Some(rel) => {
            let joined = root.join(&rel);
            let root_canon = root.canonicalize().map_err(|e| e.to_string())?;
            let joined_canon = joined.canonicalize().map_err(|e| e.to_string())?;
            if !joined_canon.starts_with(&root_canon) {
                return Err("outside instance".to_string());
            }
            joined_canon
        }
        None => root,
    };
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    std::process::Command::new("explorer")
        .arg(&target)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn launch_preview(nickname: String, ram_mb: Option<u32>) -> launch::LaunchPreview {
    let ram = ram_mb.unwrap_or(4096);
    launch::build_preview(
        &sync::instance_dir(),
        &nickname,
        ram,
        &format!("{DEFAULT_HOST}:{DEFAULT_PORT}"),
        DEFAULT_MINECRAFT,
    )
}

#[tauri::command]
fn list_accounts() -> Vec<accounts::AccountView> {
    accounts::list_accounts()
}

#[tauri::command]
fn add_offline_account(name: String) -> Result<accounts::AccountView, String> {
    accounts::add_offline(&name).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_active_account(id: String) -> Result<accounts::AccountView, String> {
    accounts::set_active(&id).map_err(|e| e.to_string())
}

#[tauri::command]
fn toggle_pin_account(id: String) -> Result<accounts::AccountView, String> {
    accounts::toggle_pin(&id).map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn delete_account(id: String) -> Result<(), String> {
    accounts::delete(&id).map_err(|e| e.to_string())
}

#[tauri::command]
async fn microsoft_login(app: tauri::AppHandle) -> Result<accounts::AccountView, String> {
    accounts::microsoft_login(app).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn clientsync_ping(address: String) -> Result<clientsync::PingView, String> {
    clientsync::ping_command(address).await
}

#[tauri::command]
fn load_exclusions(host: String) -> Vec<String> {
    clientsync::load_exclusions(&host)
}

#[tauri::command]
fn save_exclusions(host: String, keys: Vec<String>) -> Result<(), String> {
    clientsync::save_exclusions(&host, &keys)
}

#[tauri::command]
fn clientsync_cancel_install() {
    clientsync::request_cancel();
}

#[tauri::command]
async fn clientsync_diff(address: String, game_dir: String, clean: bool) -> Result<clientsync::DiffView, String> {
    clientsync::diff_command(address, game_dir, clean).await
}

#[tauri::command]
async fn clientsync_install(
    app: tauri::AppHandle,
    address: String,
    game_dir: String,
    excluded_keys: Vec<String>,
    clean: bool,
) -> Result<(), String> {
    clientsync::install_command(app, address, game_dir, excluded_keys, clean).await
}

#[tauri::command]
async fn launch_game(app: tauri::AppHandle, nickname: String, uuid: String, ram_mb: u32, java_args: Option<String>, server: String) -> Result<u32, String> {
    if java::find_java25(&sync::instance_dir()).is_none() {
        java::ensure_java(app.clone())
            .await
            .map_err(|e| format!("{e:#}"))?;
    }
    let access_token = accounts::mc_token_for_launch(&nickname, &uuid)
        .await
        .map_err(|e| format!("Сессия Microsoft протухла, войдите заново в разделе Аккаунт: {e:#}"))?;
    gamefiles::launch_game(app, nickname, uuid, ram_mb, java_args.unwrap_or_default(), server, access_token)
}

#[tauri::command]
fn stop_game() -> Result<(), String> {
    gamefiles::stop_game()
}

#[tauri::command]
fn find_java() -> Option<String> {
    java::find_java(&sync::instance_dir()).map(|p| p.display().to_string())
}

#[tauri::command]
fn list_java_installations() -> Vec<java::JavaInstallation> {
    java::list_installations()
}

#[tauri::command]
fn select_java(path: Option<String>) -> Result<(), String> {
    java::save_selected_java(path.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
async fn ensure_java_download(app: tauri::AppHandle) -> Result<String, String> {
    java::ensure_java(app).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://modrinth.com/") && !url.starts_with("https://t.me/") {
        return Err("bad url".to_string());
    }
    std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", &url])
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn main() {
    sync::migrate_old_base_dir();
    clientsync::cleanup_cache_on_startup();
    tauri::Builder::default()
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if INSTALLING.load(std::sync::atomic::Ordering::SeqCst) {
                    api.prevent_close();
                    let _ = window.app_handle().emit("close-confirm-requested", ());
                }
            }
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_focus();
            }
        }))
        .invoke_handler(tauri::generate_handler![
            app_info,
            ping_server,
            sync_preview,
            sync_run,
            launch_preview,
            launch_game,
            stop_game,
            find_java,
            list_java_installations,
            select_java,
            ensure_java_download,
            open_url,
            list_accounts,
            add_offline_account,
            set_active_account,
            delete_account,
            toggle_pin_account,
            microsoft_login,
            get_install_state,
            check_build_versions,
            sync_run_to,
            clientsync_ping,
            clientsync_diff,
            repair_version,
            check_launcher_update,
            list_launcher_releases,
            download_launcher_update,
            clientsync_cancel_install,
            load_exclusions,
            save_exclusions,
            clientsync_install,
            list_mods,
            list_content,
            set_mod_enabled,
            delete_mod,
            list_folders,
            list_dir,
            create_entry,
            delete_entries,
            import_files,
            set_installing_state,
            force_close_app,
            get_total_memory_mb,
            get_hardware_info,
            move_instance,
            get_log_tail,
            list_log_files,
            start_log_watcher,
            open_instance_path
        ])
        .run(tauri::generate_context!())
        .expect("failed to run Errnicraft launcher");
}
