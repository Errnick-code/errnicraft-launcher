use anyhow::{Context, Result};
use futures::StreamExt;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter};

pub static CANCELLED: AtomicBool = AtomicBool::new(false);
static GAME_CHILD: Mutex<Option<Child>> = Mutex::new(None);

pub fn request_cancel() {
    CANCELLED.store(true, Ordering::SeqCst);
}

pub fn is_cancelled() -> bool {
    CANCELLED.load(Ordering::SeqCst)
}

pub fn reset_cancel() {
    CANCELLED.store(false, Ordering::SeqCst);
}

static HTTP_CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();

fn http_client() -> Result<reqwest::Client> {
    if let Some(client) = HTTP_CLIENT.get() {
        return Ok(client.clone());
    }
    let client = reqwest::Client::builder()
        .user_agent("ERRNICraftLauncher/0.1.0")
        .timeout(std::time::Duration::from_secs(60))
        .build()?;
    let _ = HTTP_CLIENT.set(client.clone());
    Ok(client)
}

fn sha1_file(path: &Path) -> String {
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let mut hasher = sha1::Sha1::new();
    let mut buf = [0u8; 65536];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(_) => return String::new(),
        }
    }
    hex::encode(hasher.finalize())
}

fn maven_path(name: &str) -> Option<String> {
    let parts: Vec<&str> = name.split(':').collect();
    if parts.len() < 3 {
        return None;
    }
    let group = parts[0].replace('.', "/");
    let artifact = parts[1];
    let version = parts[2];
    let classifier = if parts.len() > 3 {
        format!("-{}", parts[3])
    } else {
        String::new()
    };
    Some(format!("{group}/{artifact}/{version}/{artifact}-{version}{classifier}.jar"))
}

fn rules_allow(rules: Option<&Value>) -> bool {
    let Some(rules) = rules.and_then(|v| v.as_array()) else {
        return true;
    };
    let mut allowed = false;
    for rule in rules {
        let os_ok = match rule.get("os").and_then(|o| o.get("name")).and_then(|n| n.as_str()) {
            None => true,
            Some(os) => os == "windows",
        };
        if !os_ok {
            continue;
        }
        if rule.get("features").is_some() {
            continue;
        }
        allowed = rule.get("action").and_then(|a| a.as_str()) == Some("allow");
    }
    allowed
}

fn library_artifact_path(lib: &Value) -> Option<String> {
    if let Some(path) = lib
        .get("downloads")
        .and_then(|d| d.get("artifact"))
        .and_then(|a| a.get("path"))
        .and_then(|p| p.as_str())
    {
        return Some(path.to_string());
    }
    lib.get("name").and_then(|n| n.as_str()).and_then(maven_path)
}

fn library_url(lib: &Value, artifact_path: &str) -> String {
    if let Some(url) = lib
        .get("downloads")
        .and_then(|d| d.get("artifact"))
        .and_then(|u| u.get("url"))
        .and_then(|u| u.as_str())
    {
        return url.to_string();
    }
    if let Some(repo) = lib.get("url").and_then(|u| u.as_str()) {
        let base = repo.trim_end_matches('/');
        return format!("{base}/{artifact_path}");
    }
    format!("https://repo.maven.apache.org/maven2/{artifact_path}")
}

fn version_segments(version: &str) -> Vec<i64> {
    version
        .split(['+', '-'])
        .next()
        .unwrap_or("")
        .split('.')
        .map(|part| part.chars().filter(|c| c.is_ascii_digit()).collect::<String>().parse::<i64>().unwrap_or(0))
        .collect()
}

fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let av = version_segments(a);
    let bv = version_segments(b);
    for i in 0..std::cmp::max(av.len(), bv.len()) {
        let x = av.get(i).copied().unwrap_or(0);
        let y = bv.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

pub fn loader_matches(requirement: &str, actual: &str) -> bool {
    let req = requirement.trim();
    if req.is_empty() {
        return true;
    }
    let (op, version) = if let Some(v) = req.strip_prefix(">=") {
        (">=", v.trim())
    } else if let Some(v) = req.strip_prefix("<=") {
        ("<=", v.trim())
    } else if let Some(v) = req.strip_prefix('>') {
        (">", v.trim())
    } else if let Some(v) = req.strip_prefix('<') {
        ("<", v.trim())
    } else if let Some(v) = req.strip_prefix('=') {
        ("=", v.trim())
    } else {
        ("=", req)
    };
    let cmp = compare_versions(actual, version);
    match op {
        ">=" => cmp != std::cmp::Ordering::Less,
        "<=" => cmp != std::cmp::Ordering::Greater,
        ">" => cmp == std::cmp::Ordering::Greater,
        "<" => cmp == std::cmp::Ordering::Less,
        _ => cmp == std::cmp::Ordering::Equal,
    }
}

pub struct Progress {
    app: AppHandle,
    pub done_files: usize,
    pub total_files: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    stage: String,
}

impl Progress {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            done_files: 0,
            total_files: 0,
            bytes_done: 0,
            bytes_total: 0,
            stage: String::new(),
        }
    }

    pub fn add_total(&mut self, files: usize, bytes: u64) {
        self.total_files += files;
        self.bytes_total += bytes;
    }

    pub fn file_done(&mut self, size: u64, path: &str) {
        self.done_files += 1;
        self.bytes_done += size;
        let _ = self.app.emit(
            "sync-progress",
            serde_json::json!({
                "done": self.done_files,
                "total": self.total_files,
                "path": path,
                "bytes_done": self.bytes_done,
                "bytes_total": self.bytes_total,
                "stage": self.stage,
            }),
        );
    }

    pub fn step(&mut self, step: &str) {
        self.stage = step.to_string();
        let _ = self.app.emit("install-step", serde_json::json!({ "step": step }));
    }

    pub fn phase(&mut self, text: &str) {
        self.stage = "prepare".to_string();
        let _ = self.app.emit("install-step", serde_json::json!({ "step": "prepare" }));
        let _ = self.app.emit(
            "sync-progress",
            serde_json::json!({
                "done": self.done_files,
                "total": self.total_files,
                "path": text,
                "bytes_done": self.bytes_done,
                "bytes_total": self.bytes_total,
                "stage": "prepare",
            }),
        );
    }
}

async fn download_one(url: String, dest: PathBuf, sha1: String) -> Result<()> {
    let client = http_client()?;
    let response = client
        .get(&url)
        .send()
        .await
        .context("Нет связи при скачивании")?;
    if !response.status().is_success() {
        anyhow::bail!("{}: HTTP {}", url, response.status());
    }
    let bytes = response.bytes().await?;
    if !sha1.is_empty() {
        let mut hasher = sha1::Sha1::new();
        hasher.update(&bytes);
        let actual = hex::encode(hasher.finalize());
        anyhow::ensure!(actual.eq_ignore_ascii_case(&sha1), "Хэш не совпал: {url}");
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = dest.with_extension("part");
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, &dest)?;
    Ok(())
}

struct FileTask {
    url: String,
    dest: PathBuf,
    sha1: String,
    size: u64,
    label: String,
}

async fn run_tasks(tasks: Vec<FileTask>, progress: &mut Progress) -> Result<()> {
    let mut stream = futures::stream::iter(tasks.into_iter().map(|task| async move {
        let parent_name = task
            .dest
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let file_name = task
            .dest
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let label = if !task.label.is_empty() {
            task.label.clone()
        } else if parent_name.is_empty() {
            file_name.clone()
        } else {
            format!("{parent_name}/{file_name}")
        };
        let size = task.size;
        let mut result = download_one(task.url.clone(), task.dest.clone(), task.sha1.clone()).await;
        let mut attempt = 1;
        while result.is_err() && attempt < 3 {
            attempt += 1;
            tokio::time::sleep(std::time::Duration::from_millis(300 * attempt)).await;
            result = download_one(task.url.clone(), task.dest.clone(), task.sha1.clone()).await;
        }
        (label, size, result)
    }))
    .buffer_unordered(20);
    while let Some((label, size, result)) = stream.next().await {
        if is_cancelled() {
            anyhow::bail!("cancelled");
        }
        result?;
        progress.file_done(size, &label);
    }
    Ok(())
}

fn file_ok(dest: &Path, sha1: &str) -> bool {
    if !dest.is_file() {
        return false;
    }
    if sha1.is_empty() {
        return true;
    }
    sha1_file(dest).eq_ignore_ascii_case(sha1)
}

async fn fetch_json(url: &str) -> Result<Value> {
    let client = http_client()?;
    let mut last_error: Option<anyhow::Error> = None;
    for attempt in 0..3 {
        match client.get(url).send().await {
            Ok(response) => match response.error_for_status() {
                Ok(resp) => match resp.json::<Value>().await {
                    Ok(value) => return Ok(value),
                    Err(e) => last_error = Some(e).map(anyhow::Error::from),
                },
                Err(e) => {
                    last_error = Some(e.into());
                }
            },
            Err(e) => last_error = Some(e.into()),
        }
        if attempt < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(400 * (attempt + 1) as u64)).await;
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("Нет связи")))
}

fn missing_tasks(items: Vec<FileTask>) -> Vec<FileTask> {
    items
        .into_iter()
        .filter(|task| !file_ok(&task.dest, &task.sha1))
        .collect()
}

pub async fn ensure_game_and_loader(
    dir: &Path,
    mc_version: &str,
    loader_requirement: &str,
    progress: &mut Progress,
) -> Result<String> {
    progress.step("game");
    let manifest = fetch_json("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json").await?;
    let version_url = manifest["versions"]
        .as_array()
        .context("Нет списка версий")?
        .iter()
        .find(|v| v["id"].as_str() == Some(mc_version))
        .and_then(|v| v["url"].as_str())
        .context("Версия игры не найдена")?
        .to_string();
    let version_json = fetch_json(&version_url).await?;

    let versions_dir = dir.join("versions").join(mc_version);
    std::fs::create_dir_all(&versions_dir)?;
    std::fs::write(versions_dir.join(format!("{mc_version}.json")), serde_json::to_string_pretty(&version_json)?)?;

    let mut game_tasks: Vec<FileTask> = Vec::new();
    if let Some(client) = version_json["downloads"]["client"].as_object() {
        let url = client["url"].as_str().unwrap_or("").to_string();
        let sha1 = client["sha1"].as_str().unwrap_or("").to_string();
        let size = client["size"].as_u64().unwrap_or(0);
        let dest = dir
            .join("libraries")
            .join("net/minecraft/client")
            .join(mc_version)
            .join(format!("client-{mc_version}.jar"));
        game_tasks.push(FileTask {
            url,
            dest,
            sha1,
            size,
            label: format!("client-{mc_version}.jar"),
        });
    }
    if let Some(libraries) = version_json["libraries"].as_array() {
        for lib in libraries {
            if !rules_allow(lib.get("rules")) {
                continue;
            }
            let Some(rel) = library_artifact_path(lib) else {
                continue;
            };
            let url = library_url(lib, &rel);
            let sha1 = lib["downloads"]["artifact"]["sha1"]
                .as_str()
                .unwrap_or("")
                .to_string();
            let size = lib["downloads"]["artifact"]["size"].as_u64().unwrap_or(0);
            game_tasks.push(FileTask {
                url,
                dest: dir.join("libraries").join(&rel),
                sha1,
                size,
                label: rel.rsplit('/').next().unwrap_or(&rel).to_string(),
            });
        }
    }
    let game_missing = missing_tasks(game_tasks);
    progress.add_total(game_missing.len(), game_missing.iter().map(|t| t.size).sum());
    if !game_missing.is_empty() {
        run_tasks(game_missing, progress).await?;
    }

    if let Some(classifiers) = version_json["libraries"]
        .as_array()
        .map(|libs| {
            libs.iter()
                .filter_map(|lib| lib["downloads"]["classifiers"].as_object().cloned())
                .flatten()
                .collect::<Vec<_>>()
        })
    {
        let natives_dir = versions_dir.join("natives");
        std::fs::create_dir_all(&natives_dir)?;
        for (key, classifier) in classifiers {
            if !key.contains("natives-windows") {
                continue;
            }
            let url = classifier["url"].as_str().unwrap_or("").to_string();
            let sha1 = classifier["sha1"].as_str().unwrap_or("").to_string();
            let dest = dir.join("libraries").join(classifier["path"].as_str().unwrap_or(""));
            let marker = natives_dir.join(format!(".done-{sha1}"));
            if file_ok(&dest, &sha1) && marker.exists() {
                continue;
            }
            let tmp = dir.join("libraries").join(format!("{}.part", classifier["path"].as_str().unwrap_or("native.jar")));
            let archive_source = if file_ok(&dest, &sha1) {
                dest.clone()
            } else {
                download_one(url, tmp.clone(), sha1.clone()).await?;
                tmp.clone()
            };
            let file = std::fs::File::open(&archive_source)?;
            let mut archive = zip::ZipArchive::new(file)?;
            for i in 0..archive.len() {
                let mut entry = archive.by_index(i)?;
                let entry_name = entry.name().to_string();
                if entry_name.starts_with("META-INF") {
                    continue;
                }
                let out = natives_dir.join(&entry_name);
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut out_file = std::fs::File::create(&out)?;
                std::io::copy(&mut entry, &mut out_file)?;
            }
            let _ = std::fs::write(&marker, b"");
            let _ = std::fs::remove_file(&tmp);
        }
    }

    progress.step("assets");
    if let Some(asset_index) = version_json.get("assetIndex") {
        let index_url = asset_index["url"].as_str().unwrap_or("").to_string();
        let index_id = asset_index["id"].as_str().unwrap_or(mc_version).to_string();
        let index_json = fetch_json(&index_url).await?;
        let indexes_dir = dir.join("assets").join("indexes");
        std::fs::create_dir_all(&indexes_dir)?;
        std::fs::write(
            indexes_dir.join(format!("{index_id}.json")),
            serde_json::to_string_pretty(&index_json)?,
        )?;
        let mut asset_tasks: Vec<FileTask> = Vec::new();
        if let Some(objects) = index_json["objects"].as_object() {
            for (name, info) in objects {
                let Some(hash) = info["hash"].as_str() else {
                    continue;
                };
                if hash.len() < 2 {
                    continue;
                }
                let prefix = &hash[..2];
                asset_tasks.push(FileTask {
                    url: format!("https://resources.download.minecraft.net/{prefix}/{hash}"),
                    dest: dir.join("assets/objects").join(prefix).join(hash),
                    sha1: hash.to_string(),
                    size: info["size"].as_u64().unwrap_or(0),
                    label: name.clone(),
                });
            }
        }
        let asset_missing = missing_tasks(asset_tasks);
        progress.add_total(asset_missing.len(), asset_missing.iter().map(|t| t.size).sum());
        if !asset_missing.is_empty() {
            run_tasks(asset_missing, progress).await?;
        }
    }

    progress.step("loader");
    let loader_list = fetch_json(&format!(
        "https://meta.fabricmc.net/v2/versions/loader/{mc_version}"
    ))
    .await?;
    let mut chosen_loader: Option<String> = None;
    if let Some(entries) = loader_list.as_array() {
        for entry in entries {
            let Some(v) = entry
                .get("version")
                .and_then(|v| v.as_str())
                .or_else(|| entry["loader"]["version"].as_str()) else {
                continue;
            };
            if entry.get("stable").and_then(|s| s.as_bool()) == Some(false) && chosen_loader.is_some() {
                continue;
            }
            if loader_matches(loader_requirement, v) {
                chosen_loader = Some(v.to_string());
                break;
            }
        }
        if chosen_loader.is_none() {
            for entry in entries {
                let Some(v) = entry
                .get("version")
                .and_then(|v| v.as_str())
                .or_else(|| entry["loader"]["version"].as_str()) else {
                    continue;
                };
                if loader_matches(loader_requirement, v) {
                    chosen_loader = Some(v.to_string());
                    break;
                }
            }
        }
    }
    let loader_version = chosen_loader.context("Fabric Loader не найден")?;
    let profile = fetch_json(&format!(
        "https://meta.fabricmc.net/v2/versions/loader/{mc_version}/{loader_version}/profile/json"
    ))
    .await?;
    let loader_file = versions_dir.join(format!("fabric-loader-{loader_version}.json"));
    std::fs::write(&loader_file, serde_json::to_string_pretty(&profile)?)?;

    let mut loader_tasks: Vec<FileTask> = Vec::new();
    if let Some(libraries) = profile["libraries"].as_array() {
        for lib in libraries {
            if !rules_allow(lib.get("rules")) {
                continue;
            }
            let Some(rel) = library_artifact_path(lib) else {
                continue;
            };
            loader_tasks.push(FileTask {
                label: rel.rsplit('/').next().unwrap_or(&rel).to_string(),
                url: library_url(lib, &rel),
                dest: dir.join("libraries").join(&rel),
                sha1: lib["downloads"]["artifact"]["sha1"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
                size: lib["downloads"]["artifact"]["size"].as_u64().unwrap_or(0),
            });
        }
    }
    let loader_missing = missing_tasks(loader_tasks);
    progress.add_total(loader_missing.len(), loader_missing.iter().map(|t| t.size).sum());
    if !loader_missing.is_empty() {
        run_tasks(loader_missing, progress).await?;
    }
    Ok(loader_version)
}

fn game_arguments(profile: &Value, vars: &HashMap<String, String>) -> Vec<String> {
    let Some(args) = profile["arguments"]["game"].as_array() else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for arg in args {
        match arg {
            Value::String(s) => out.push(replace_vars(s, vars)),
            Value::Object(_) => {
                if !rules_allow(arg.get("rules")) {
                    continue;
                }
                if let Some(values) = arg["value"].as_array() {
                    for value in values {
                        if let Some(s) = value.as_str() {
                            out.push(replace_vars(s, vars));
                        }
                    }
                } else if let Some(s) = arg["value"].as_str() {
                    out.push(replace_vars(s, vars));
                }
            }
            _ => {}
        }
    }
    out
}

fn replace_vars(value: &str, vars: &HashMap<String, String>) -> String {
    let mut result = value.to_string();
    for (key, replacement) in vars {
        result = result.replace(&format!("${{{key}}}"), replacement);
    }
    result
}

pub fn launch_game(
    app: AppHandle,
    nickname: String,
    uuid: String,
    ram_mb: u32,
    java_args: String,
    server: String,
    access_token: String,
) -> Result<u32, String> {
    let dir = crate::sync::instance_dir();
    let (installed, _pack, mc_opt, loader_opt, _api) = crate::sync::install_state(&dir);
    let mc = mc_opt.ok_or("Сборка не установлена")?;
    let loader = loader_opt.ok_or("Сборка не установлена")?;
    if !installed {
        return Err("Сборка не установлена".to_string());
    }
    if !(3..=16).contains(&nickname.len()) {
        return Err("Некорректный ник".to_string());
    }

    let version_path = dir.join("versions").join(&mc).join(format!("{mc}.json"));
    let loader_path = dir
        .join("versions")
        .join(&mc)
        .join(format!("fabric-loader-{loader}.json"));
    let version_json: Value = serde_json::from_str(
        &std::fs::read_to_string(&version_path).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let loader_json: Value = serde_json::from_str(
        &std::fs::read_to_string(&loader_path).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    let mut classpath: Vec<String> = Vec::new();
    let mut collect_libs = |libs: &Value, classpath: &mut Vec<String>| {
        if let Some(arr) = libs.as_array() {
            for lib in arr {
                if !rules_allow(lib.get("rules")) {
                    continue;
                }
                if let Some(rel) = library_artifact_path(lib) {
                    classpath.push(dir.join("libraries").join(&rel).to_string_lossy().to_string());
                }
            }
        }
    };
    collect_libs(&version_json["libraries"], &mut classpath);
    collect_libs(&loader_json["libraries"], &mut classpath);
    classpath.push(
        dir.join("libraries/net/minecraft/client")
            .join(&mc)
            .join(format!("client-{mc}.jar"))
            .to_string_lossy()
            .to_string(),
    );

    let natives_dir = dir.join("versions").join(&mc).join("natives");
    let undashed = uuid.replace('-', "");
    let mut vars: HashMap<String, String> = HashMap::new();
    vars.insert("auth_player_name".into(), nickname.clone());
    vars.insert("version_name".into(), mc.clone());
    vars.insert("game_directory".into(), dir.to_string_lossy().to_string());
    vars.insert("assets_root".into(), dir.join("assets").to_string_lossy().to_string());
    vars.insert(
        "assets_index_name".into(),
        version_json["assetIndex"]["id"].as_str().unwrap_or(&mc).to_string(),
    );
    vars.insert("auth_uuid".into(), undashed.clone());
    vars.insert("auth_access_token".into(), access_token);
    vars.insert("clientid".into(), "00000000402b5328".to_string());
    vars.insert("auth_xuid".into(), "0".to_string());
    vars.insert("user_type".into(), "legacy".to_string());
    vars.insert("version_type".into(), version_json["type"].as_str().unwrap_or("release").to_string());
    vars.insert("natives_directory".into(), natives_dir.to_string_lossy().to_string());
    vars.insert("classpath".into(), classpath.join(";"));
    vars.insert("library_directory".into(), dir.join("libraries").to_string_lossy().to_string());
    vars.insert("launcher_name".into(), "ERRNICraftLauncher".to_string());
    vars.insert("launcher_version".into(), "0.1.0".to_string());

    let main_class = loader_json["mainClass"]
        .as_str()
        .unwrap_or("net.fabricmc.loader.impl.launch.knot.KnotClient")
        .to_string();

    let java = crate::java::find_java25(&dir)
        .ok_or("Java 25 не найдена — скачайте её в Настройки → Java 25")?;
    let logs_dir = dir.join("logs");
    std::fs::create_dir_all(&logs_dir).map_err(|e| e.to_string())?;
    let log_path = logs_dir.join("latest.log");
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| e.to_string())?;
    let log_clone = log_file.try_clone().map_err(|e| e.to_string())?;

    let mut game_args = game_arguments(&version_json, &vars);
    game_args.extend(game_arguments(&loader_json, &vars));
    use std::os::windows::process::CommandExt;
    let mut command = std::process::Command::new(&java);
    command.creation_flags(0x08000000);
    command
        .current_dir(&dir)
        .arg(format!("-Djava.library.path={}", natives_dir.display()))
        .arg(format!("-Xmx{ram_mb}M"))
        .arg("-Xms512M")
        .args(java_args.split_whitespace())
        .arg("-cp")
        .arg(classpath.join(";"))
        .arg(&main_class)
        .args(&game_args)
        .arg("--quickPlayMultiplayer")
        .arg(&server)
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_clone));
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let pid = child.id();
    {
        let mut slot = GAME_CHILD.lock().map_err(|e| e.to_string())?;
        *slot = Some(child);
        let _ = &mut slot;
    }
    let app_clone = app.clone();
    std::thread::spawn(move || loop {
        let exited = {
            let mut slot = match GAME_CHILD.lock() {
                Ok(g) => g,
                Err(_) => break,
            };
            match slot.as_mut() {
                Some(child) => match child.try_wait() {
                    Ok(Some(_)) => {
                        *slot = None;
                        true
                    }
                    Ok(None) => false,
                    Err(_) => {
                        *slot = None;
                        true
                    }
                },
                None => true,
            }
        };
        if exited {
            let _ = app_clone.emit("game-exit", serde_json::json!({}));
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    });
    Ok(pid)
}

pub fn stop_game() -> Result<(), String> {
    let mut slot = GAME_CHILD.lock().map_err(|e| e.to_string())?;
    if let Some(mut child) = slot.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    Ok(())
}

pub fn sha256_of_file(path: &Path) -> String {
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(_) => return String::new(),
        }
    }
    hex::encode(hasher.finalize())
}
