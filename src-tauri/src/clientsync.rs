use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub use crate::gamefiles::{is_cancelled, request_cancel, reset_cancel};

pub fn cleanup_cache_on_startup() {
    let cache = crate::sync::instance_dir().join("clientsync").join("cache");
    if cache.exists() {
        let _ = std::fs::remove_dir_all(&cache);
    }
}

const MAGIC: i32 = 0x43535943;
const VERSION: i32 = 1;
const OP_PING: u8 = 1;
const OP_GET_INDEX: u8 = 2;
const OP_GET_MANIFEST: u8 = 3;
const OP_GET_BATCH: u8 = 4;
const OP_GET_CHUNK: u8 = 5;
const STATUS_OK: u8 = 0;
const DEFAULT_PORT: u16 = 25566;
const MAX_INDEX_NAMES: i32 = 10_000;
const MAX_MANIFEST_BYTES: i32 = 16 * 1024 * 1024;
const MAX_BATCH_FILE_BYTES: i64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct PingView {
    pub ok: bool,
    pub mc_version: String,
    pub loader: String,
    pub loader_version: String,
    pub pack_version: String,
    pub host: String,
    pub port: u16,
    pub chunk_mb: u64,
    pub max_concurrent_tasks: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiffEntryView {
    pub key: String,
    pub label: String,
    pub folder: String,
    pub category: String,
    pub typ: String,
    pub size: u64,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiffView {
    pub entries: Vec<DiffEntryView>,
    pub required_bytes: u64,
    pub free_bytes: u64,
}

#[derive(Debug, Clone)]
struct ManifestMod {
    mod_id: String,
    #[allow(dead_code)]
    version: String,
    hash: String,
    path: String,
    file_name: String,
    #[allow(dead_code)]
    size: u64,
    folder: String,
}

#[derive(Debug, Clone)]
struct ManifestFile {
    path: String,
    hash: String,
    #[allow(dead_code)]
    size: u64,
    folder: String,
}

#[derive(Debug, Clone)]
struct ManifestRemoved {
    category: String,
    key: String,
}

#[derive(Debug, Clone, Default)]
struct SyncManifestData {
    mods: Vec<ManifestMod>,
    files: Vec<ManifestFile>,
    removed: Vec<ManifestRemoved>,
}

fn read_name(packet: &[u8], mut pos: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut jumped = false;
    let mut next = pos;
    loop {
        if pos >= packet.len() {
            return None;
        }
        let len = packet[pos] as usize;
        if len == 0 {
            if !jumped {
                next = pos + 1;
            }
            break;
        }
        if len & 0xC0 == 0xC0 {
            if pos + 1 >= packet.len() {
                return None;
            }
            let offset = ((len & 0x3F) << 8) | packet[pos + 1] as usize;
            if !jumped {
                next = pos + 2;
            }
            pos = offset;
            jumped = true;
            continue;
        }
        if len & 0xC0 != 0 {
            return None;
        }
        pos += 1;
        if pos + len > packet.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&packet[pos..pos + len]).to_string());
        pos += len;
    }
    Some((labels.join("."), next))
}

fn srv_query(name: &str) -> Option<(String, u16)> {
    use std::net::UdpSocket;
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    socket.connect("8.8.8.8:53").ok()?;
    let id: u16 = (rand::random::<u16>()) | 1;
    let mut query: Vec<u8> = Vec::new();
    query.extend_from_slice(&id.to_be_bytes());
    query.extend_from_slice(&0x0100u16.to_be_bytes());
    query.extend_from_slice(&1u16.to_be_bytes());
    query.extend_from_slice(&0u16.to_be_bytes());
    query.extend_from_slice(&0u16.to_be_bytes());
    query.extend_from_slice(&0u16.to_be_bytes());
    for label in name.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        query.push(label.len() as u8);
        query.extend_from_slice(label.as_bytes());
    }
    query.push(0);
    query.extend_from_slice(&33u16.to_be_bytes());
    query.extend_from_slice(&1u16.to_be_bytes());
    socket.send(&query).ok()?;
    let mut buf = [0u8; 2048];
    let received = socket.recv(&mut buf).ok()?;
    let packet = &buf[..received];
    if packet.len() < 12 {
        return None;
    }
    let qd = u16::from_be_bytes([packet[4], packet[5]]) as usize;
    let an = u16::from_be_bytes([packet[6], packet[7]]) as usize;
    let mut pos = 12usize;
    for _ in 0..qd {
        let (_, next) = read_name(packet, pos)?;
        pos = next + 4;
        if pos > packet.len() {
            return None;
        }
    }
    let mut best: Option<(u16, u16, u16, String)> = None;
    for _ in 0..an {
        let (_, next) = read_name(packet, pos)?;
        pos = next;
        if pos + 10 > packet.len() {
            return None;
        }
        let rtype = u16::from_be_bytes([packet[pos], packet[pos + 1]]);
        let rdlen = u16::from_be_bytes([packet[pos + 8], packet[pos + 9]]) as usize;
        let rdata = pos + 10;
        if rtype == 33 && rdata + 6 <= packet.len() {
            let priority = u16::from_be_bytes([packet[rdata], packet[rdata + 1]]);
            let weight = u16::from_be_bytes([packet[rdata + 2], packet[rdata + 3]]);
            let port = u16::from_be_bytes([packet[rdata + 4], packet[rdata + 5]]);
            if let Some((target, _)) = read_name(packet, rdata + 6) {
                let candidate = (priority, weight.wrapping_neg(), port, target.trim_end_matches('.').to_string());
                let better = match &best {
                    None => true,
                    Some(current) => (candidate.0, candidate.1) < (current.0, current.1),
                };
                if better {
                    best = Some(candidate);
                }
            }
        }
        pos = rdata + rdlen;
        if pos > packet.len() {
            return None;
        }
    }
    best.map(|(_, _, port, host)| (host, port))
}

pub fn resolve_address(input: &str) -> (String, u16) {
    let input = input.trim();
    if let Some(idx) = input.rfind(':') {
        if let Ok(port) = input[idx + 1..].parse::<u16>() {
            return (input[..idx].to_string(), port);
        }
        return (input.to_string(), DEFAULT_PORT);
    }
    if let Some(found) = srv_query(&format!("_clientsync._tcp.{input}")) {
        return found;
    }
    if let Some(found) = srv_query(&format!("_minecraft._tcp.{input}")) {
        return found;
    }
    (input.to_string(), DEFAULT_PORT)
}

struct Client {
    stream: TcpStream,
}

impl Client {
    async fn connect(host: &str, port: u16) -> Result<Self> {
        let mut last_error: Option<anyhow::Error> = None;
        let mut stream = None;
        for attempt in 0..3 {
            match tokio::time::timeout(
                Duration::from_secs(5),
                TcpStream::connect((host, port)),
            )
            .await
            {
                Ok(Ok(s)) => {
                    stream = Some(s);
                    break;
                }
                Ok(Err(e)) => {
                    last_error = Some(e.into());
                }
                Err(_) => {
                    last_error = Some(anyhow::anyhow!("Сервер не отвечает (таймаут)"));
                }
            }
            if attempt < 2 {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
        let stream = stream.ok_or_else(|| last_error.unwrap_or_else(|| anyhow::anyhow!("Не удалось подключиться к серверу")))?;
        let _ = stream.set_nodelay(true);
        Ok(Self { stream })
    }

    async fn write_header(&mut self, op: u8) -> Result<()> {
        let mut buf: Vec<u8> = Vec::new();
        buf.extend_from_slice(&MAGIC.to_be_bytes());
        buf.extend_from_slice(&VERSION.to_be_bytes());
        buf.push(op);
        self.stream.write_all(&buf).await?;
        Ok(())
    }

    async fn write_string(&mut self, s: &str) -> Result<()> {
        let bytes = s.as_bytes();
        anyhow::ensure!(bytes.len() <= 1024 * 1024, "Строка слишком длинная");
        self.stream.write_all(&(bytes.len() as i32).to_be_bytes()).await?;
        self.stream.write_all(bytes).await?;
        Ok(())
    }

    async fn read_exact_buf(&mut self, len: usize) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; len];
        let mut filled = 0usize;
        let started = tokio::time::Instant::now();
        while filled < len {
            if started.elapsed() > Duration::from_secs(600) {
                anyhow::bail!("Таймаут чтения от сервера: загрузка одного файла заняла слишком долго");
            }
            let n = tokio::time::timeout(Duration::from_secs(30), self.stream.read(&mut buf[filled..]))
                .await
                .context("Таймаут чтения от сервера")??;
            anyhow::ensure!(n > 0, "Обрыв соединения с сервером");
            filled += n;
        }
        Ok(buf)
    }

    async fn read_i32(&mut self) -> Result<i32> {
        let buf = self.read_exact_buf(4).await?;
        Ok(i32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]))
    }

    async fn read_i64(&mut self) -> Result<i64> {
        let buf = self.read_exact_buf(8).await?;
        Ok(i64::from_be_bytes([buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7]]))
    }

    async fn read_byte(&mut self) -> Result<u8> {
        let buf = self.read_exact_buf(1).await?;
        Ok(buf[0])
    }

    async fn read_string(&mut self) -> Result<String> {
        let len = self.read_i32().await?;
        anyhow::ensure!((0..=1024 * 1024).contains(&len), "Некорректная строка от сервера");
        let buf = self.read_exact_buf(len as usize).await?;
        Ok(String::from_utf8_lossy(&buf).to_string())
    }

    async fn ping_info(&mut self) -> Result<PingView> {
        self.write_header(OP_PING).await?;
        self.stream.flush().await?;
        let host_port = String::new();
        let _ = host_port;
        let status = self.read_byte().await?;
        let empty = |host: String, port: u16| PingView {
            ok: false,
            mc_version: String::new(),
            loader: String::new(),
            loader_version: String::new(),
            pack_version: String::new(),
            host,
            port,
            chunk_mb: 0,
            max_concurrent_tasks: 0,
        };
        if status != STATUS_OK {
            return Ok(empty(String::new(), 0));
        }
        let modu = self.read_string().await?;
        if modu != "clientsync" {
            return Ok(empty(String::new(), 0));
        }
        let mc_version = self.read_string().await?;
        let max_concurrent = self.read_i32().await?.max(0) as u64;
        let chunk_mb = self.read_i32().await? as u64;
        let mut loader = String::new();
        let mut loader_version = String::new();
        let mut pack_version = String::new();
        for slot in [&mut loader, &mut loader_version, &mut pack_version] {
            match tokio::time::timeout(Duration::from_millis(1000), self.read_string()).await {
                Ok(Ok(value)) => *slot = value,
                _ => break,
            }
        }
        Ok(PingView {
            ok: true,
            mc_version,
            loader,
            loader_version,
            pack_version,
            host: String::new(),
            port: 0,
            chunk_mb,
            max_concurrent_tasks: max_concurrent,
        })
    }

    async fn get_index(&mut self) -> Result<Vec<String>> {
        self.write_header(OP_GET_INDEX).await?;
        self.stream.flush().await?;
        let status = self.read_byte().await?;
        anyhow::ensure!(status == STATUS_OK, "Индекс недоступен");
        let count = self.read_i32().await?;
        anyhow::ensure!((0..=MAX_INDEX_NAMES).contains(&count), "Индекс вне диапазона");
        let mut names = Vec::new();
        for _ in 0..count {
            names.push(self.read_string().await?);
        }
        Ok(names)
    }

    async fn get_manifest(&mut self, name: &str) -> Result<Vec<u8>> {
        self.write_header(OP_GET_MANIFEST).await?;
        self.write_string(name).await?;
        self.stream.flush().await?;
        let status = self.read_byte().await?;
        anyhow::ensure!(status == STATUS_OK, "Манифест не найден: {name}");
        let len = self.read_i32().await?;
        anyhow::ensure!((0..=MAX_MANIFEST_BYTES).contains(&len), "Манифест вне диапазона");
        self.read_exact_buf(len as usize).await
    }

    async fn get_batch(&mut self, rels: &[String]) -> Result<Vec<(String, u8, Vec<u8>)>> {
        self.write_header(OP_GET_BATCH).await?;
        self.stream.write_all(&(rels.len() as i32).to_be_bytes()).await?;
        for rel in rels {
            self.write_string(rel).await?;
        }
        self.stream.flush().await?;
        let status = self.read_byte().await?;
        anyhow::ensure!(status == STATUS_OK, "Пакет недоступен");
        let count = self.read_i32().await?;
        anyhow::ensure!((0..=100_000).contains(&count), "Пакет вне диапазона");
        let mut out = Vec::new();
        for _ in 0..count {
            let file_status = self.read_byte().await?;
            let rel = self.read_string().await?;
            let len = self.read_i64().await?;
            let mut data = Vec::new();
            if file_status == STATUS_OK {
                anyhow::ensure!((0..=MAX_BATCH_FILE_BYTES).contains(&len), "Файл вне диапазона");
                data = self.read_exact_buf(len as usize).await?;
            }
            out.push((rel, file_status, data));
        }
        Ok(out)
    }

    async fn get_chunk_to_file(&mut self, rel: &str, offset: u64, length: u64, file: &mut std::fs::File) -> Result<()> {
        self.write_header(OP_GET_CHUNK).await?;
        self.write_string(rel).await?;
        self.stream.write_all(&offset.to_be_bytes()).await?;
        self.stream.write_all(&length.to_be_bytes()).await?;
        self.stream.flush().await?;
        let status = self.read_byte().await?;
        anyhow::ensure!(status == STATUS_OK, "Чанк недоступен: {rel}");
        let len = self.read_i64().await?;
        anyhow::ensure!(len >= 0, "Чанк вне диапазона");
        let mut remaining = len as u64;
        let mut buf = vec![0u8; 64 * 1024];
        while remaining > 0 {
            let want = std::cmp::min(buf.len() as u64, remaining) as usize;
            let read = tokio::time::timeout(Duration::from_secs(120), self.stream.read(&mut buf[..want]))
                .await
                .context("Таймаут чтения от сервера")??;
            anyhow::ensure!(read > 0, "Обрыв соединения: {rel}");
            file.write_all(&buf[..read])?;
            remaining -= read as u64;
        }
        Ok(())
    }
}

struct Msgpack<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Msgpack<'a> {
    fn byte(&mut self) -> Result<u8> {
        anyhow::ensure!(self.pos < self.bytes.len(), "msgpack: конец данных");
        let b = self.bytes[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        anyhow::ensure!(self.pos + n <= self.bytes.len(), "msgpack: конец данных");
        let slice = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn u8v(&mut self) -> Result<u8> {
        Ok(self.byte()?)
    }

    fn u16v(&mut self) -> Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32v(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64v(&mut self) -> Result<u64> {
        let b = self.take(8)?;
        Ok(u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    fn value(&mut self) -> Result<serde_json::Value> {
        let head = self.byte()?;
        match head {
            0x00..=0x7f => Ok(serde_json::Value::Number(head.into())),
            0xe0..=0xff => Ok(serde_json::Value::Number((head as i8 as i64).into())),
            0x80..=0x8f => self.map((head & 0x0f) as usize),
            0x90..=0x9f => self.array((head & 0x0f) as usize),
            0xa0..=0xbf => self.str_value((head & 0x1f) as usize),
            0xc0 => Ok(serde_json::Value::Null),
            0xc2 => Ok(serde_json::Value::Bool(false)),
            0xc3 => Ok(serde_json::Value::Bool(true)),
            0xc4 => {
                let len = self.u8v()? as usize;
                let data = self.take(len)?;
                Ok(serde_json::Value::String(String::from_utf8_lossy(data).to_string()))
            }
            0xc5 => {
                let len = self.u16v()? as usize;
                let data = self.take(len)?;
                Ok(serde_json::Value::String(String::from_utf8_lossy(data).to_string()))
            }
            0xc6 => {
                let len = self.u32v()? as usize;
                let data = self.take(len)?;
                Ok(serde_json::Value::String(String::from_utf8_lossy(data).to_string()))
            }
            0xca => {
                let b = self.take(4)?;
                let f = f32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64;
                Ok(serde_json::Number::from_f64(f).map(serde_json::Value::Number).unwrap_or(serde_json::Value::Null))
            }
            0xcb => {
                let b = self.take(8)?;
                let f = f64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
                Ok(serde_json::Number::from_f64(f).map(serde_json::Value::Number).unwrap_or(serde_json::Value::Null))
            }
            0xcc => Ok(serde_json::Value::Number(self.u8v()?.into())),
            0xcd => Ok(serde_json::Value::Number(self.u16v()?.into())),
            0xce => Ok(serde_json::Value::Number(self.u32v()?.into())),
            0xcf => Ok(serde_json::Value::Number(self.u64v()?.into())),
            0xd0 => Ok(serde_json::Value::Number((self.u8v()? as i8 as i64).into())),
            0xd1 => {
                let v = self.u16v()?;
                Ok(serde_json::Value::Number((v as i16 as i64).into()))
            }
            0xd2 => {
                let v = self.u32v()?;
                Ok(serde_json::Value::Number((v as i32 as i64).into()))
            }
            0xd3 => {
                let v = self.u64v()?;
                Ok(serde_json::Value::Number((v as i64).into()))
            }
            0xd4 | 0xd5 | 0xd6 | 0xd7 | 0xd8 => {
                let len = match head {
                    0xd4 => 1,
                    0xd5 => 2,
                    0xd6 => 4,
                    0xd7 => 8,
                    _ => 16,
                };
                let _kind = self.u8v()?;
                self.take(len)?;
                Ok(serde_json::Value::Null)
            }
            0xd9 => {
                let len = self.u8v()? as usize;
                self.str_value(len)
            }
            0xda => {
                let len = self.u16v()? as usize;
                self.str_value(len)
            }
            0xdb => {
                let len = self.u32v()? as usize;
                self.str_value(len)
            }
            0xdc => {
                let len = self.u16v()? as usize;
                self.array(len)
            }
            0xdd => {
                let len = self.u32v()? as usize;
                self.array(len)
            }
            0xde => {
                let len = self.u16v()? as usize;
                self.map(len)
            }
            0xdf => {
                let len = self.u32v()? as usize;
                self.map(len)
            }
            0xc7 => {
                let len = self.u8v()? as usize;
                let _kind = self.u8v()?;
                self.take(len)?;
                Ok(serde_json::Value::Null)
            }
            0xc8 => {
                let len = self.u16v()? as usize;
                let _kind = self.u8v()?;
                self.take(len)?;
                Ok(serde_json::Value::Null)
            }
            0xc9 => {
                let len = self.u32v()? as usize;
                let _kind = self.u8v()?;
                self.take(len)?;
                Ok(serde_json::Value::Null)
            }
            _ => anyhow::bail!("msgpack: неизвестный маркер {head:#x}"),
        }
    }

    fn str_value(&mut self, len: usize) -> Result<serde_json::Value> {
        let data = self.take(len)?;
        Ok(serde_json::Value::String(String::from_utf8_lossy(data).to_string()))
    }

    fn array(&mut self, len: usize) -> Result<serde_json::Value> {
        let mut out = Vec::new();
        for _ in 0..len {
            out.push(self.value()?);
        }
        Ok(serde_json::Value::Array(out))
    }

    fn map(&mut self, len: usize) -> Result<serde_json::Value> {
        let mut out = serde_json::Map::new();
        for _ in 0..len {
            let key = self.value()?;
            let value = self.value()?;
            if let serde_json::Value::String(k) = key {
                out.insert(k, value);
            }
        }
        Ok(serde_json::Value::Object(out))
    }
}

fn jstr(obj: &serde_json::Value, key: &str) -> String {
    obj.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

fn jnum(obj: &serde_json::Value, key: &str) -> u64 {
    obj.get(key).and_then(|v| v.as_u64()).unwrap_or(0)
}

fn parse_manifest(bytes: &[u8]) -> Result<SyncManifestData> {
    let root: serde_json::Value = match bytes.iter().find(|b| **b > b' ') {
        Some(b'{') => serde_json::from_slice(bytes).context("Манифест не разобран")?,
        _ => {
            let mut decoder = Msgpack { bytes, pos: 0 };
            decoder.value().context("Манифест не разобран")?
        }
    };
    let mut data = SyncManifestData::default();
    if let Some(removed) = root.get("removed").and_then(|v| v.as_array()) {
        for entry in removed {
            data.removed.push(ManifestRemoved {
                category: jstr(entry, "category"),
                key: jstr(entry, "key"),
            });
        }
        return Ok(data);
    }
    let folder = jstr(&root, "folder");
    if let Some(mods) = root.get("mods").and_then(|v| v.as_array()) {
        for entry in mods {
            let mod_id = jstr(entry, "mod_id");
            let mut file_name = jstr(entry, "file_name");
            if file_name.is_empty() {
                file_name = format!("{mod_id}.jar");
            }
            data.mods.push(ManifestMod {
                mod_id,
                version: jstr(entry, "version"),
                hash: jstr(entry, "hash"),
                path: jstr(entry, "path"),
                file_name,
                size: jnum(entry, "size"),
                folder: folder.clone(),
            });
        }
    }
    if let Some(files) = root.get("files").and_then(|v| v.as_array()) {
        for entry in files {
            data.files.push(ManifestFile {
                path: jstr(entry, "path"),
                hash: jstr(entry, "hash"),
                size: jnum(entry, "size"),
                folder: folder.clone(),
            });
        }
    }
    Ok(data)
}

fn sha256_file(path: &Path) -> String {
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

struct LocalMod {
    mod_id: String,
    hash: String,
    #[allow(dead_code)]
    file_name: String,
    path: PathBuf,
}

struct LocalIndexData {
    mods_by_id: HashMap<String, Vec<LocalMod>>,
    #[allow(dead_code)]
    all_mods: Vec<LocalMod>,
    files: HashMap<String, (String, PathBuf)>,
    all_files: HashMap<String, (String, PathBuf)>,
}

fn extract_id_lenient(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut search_from = 0usize;
    while search_from < text.len() {
        let Some(rel) = text[search_from..].find("\"id\"") else {
            return None;
        };
        let mut i = search_from + rel + 4;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b':' {
            search_from += rel + 4;
            continue;
        }
        i += 1;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'"' {
            search_from += rel + 4;
            continue;
        }
        i += 1;
        let mut out = String::new();
        while i < bytes.len() {
            match bytes[i] {
                b'"' => return if out.is_empty() { None } else { Some(out) },
                b'\\' => {
                    if i + 1 < bytes.len() {
                        out.push(bytes[i + 1] as char);
                        i += 2;
                    } else {
                        break;
                    }
                }
                b if b < 0x80 => {
                    out.push(b as char);
                    i += 1;
                }
                _ => {
                    let ch = text[i..].chars().next()?;
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
        }
        return None;
    }
    None
}

fn read_mod_meta(path: &Path) -> String {
    let fallback = path
        .file_name()
        .map(|n| n.to_string_lossy().trim_end_matches(".jar").to_string())
        .unwrap_or_default();
    let Ok(file) = std::fs::File::open(path) else {
        return fallback;
    };
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return fallback;
    };
    let Ok(mut entry) = archive.by_name("fabric.mod.json") else {
        return fallback;
    };
    let mut text = String::new();
    if entry.read_to_string(&mut text).is_err() {
        return fallback;
    }
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(parsed) => parsed["id"].as_str().unwrap_or(&fallback).to_string(),
        Err(_) => extract_id_lenient(&text).unwrap_or(fallback),
    }
}

fn collect_recursive(out: &mut Vec<(String, PathBuf)>, folder: &str, root: &Path, current: &Path) {
    let Ok(entries) = std::fs::read_dir(current) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_recursive(out, folder, root, &path);
        } else if path.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                let key = format!("{folder}/{}", rel.to_string_lossy().replace('\\', "/"));
                out.push((key, path));
            }
        }
    }
}

fn sha256_many(paths: &[PathBuf]) -> Vec<String> {
    if paths.len() <= 8 {
        return paths.iter().map(|p| sha256_file(p)).collect();
    }
    let workers = 8usize;
    let chunk_size = (paths.len() + workers - 1) / workers;
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in paths.chunks(chunk_size) {
            let owned: Vec<PathBuf> = chunk.to_vec();
            handles.push(scope.spawn(move || {
                owned.iter().map(|p| sha256_file(p)).collect::<Vec<String>>()
            }));
        }
        let mut results = Vec::with_capacity(paths.len());
        for handle in handles {
            match handle.join() {
                Ok(mut part) => results.append(&mut part),
                Err(_) => results.extend(std::iter::repeat_with(String::new).take(chunk_size)),
            }
        }
        results
    })
}

fn load_local_index(game_dir: &Path, manifest: &SyncManifestData) -> LocalIndexData {
    let mut mods_by_id: HashMap<String, Vec<LocalMod>> = HashMap::new();
    let mut all_mods: Vec<LocalMod> = Vec::new();
    let mods_dir = game_dir.join("mods");
    if let Ok(entries) = std::fs::read_dir(&mods_dir) {
        let mut mod_paths: Vec<(String, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let file_name = entry.file_name().to_string_lossy().to_string();
            if !file_name.ends_with(".jar") {
                continue;
            }
            mod_paths.push((file_name, path));
        }
        let owned_paths: Vec<PathBuf> = mod_paths.iter().map(|(_, p)| p.clone()).collect();
        let hashes = sha256_many(&owned_paths);
        for ((file_name, path), hash) in mod_paths.into_iter().zip(hashes) {
            let local = LocalMod {
                mod_id: read_mod_meta(&path),
                hash,
                file_name: file_name.clone(),
                path: path.clone(),
            };
            all_mods.push(LocalMod {
                mod_id: local.mod_id.clone(),
                hash: local.hash.clone(),
                file_name: local.file_name.clone(),
                path: local.path.clone(),
            });
            mods_by_id.entry(local.mod_id.clone()).or_default().push(local);
        }
    }

    let mut folders: Vec<String> = Vec::new();
    for file in &manifest.files {
        if let Some(slash) = file.path.find('/') {
            let folder = file.path[..slash].to_string();
            if !folders.contains(&folder) {
                folders.push(folder);
            }
        }
    }
    for removed in &manifest.removed {
        if removed.category == "FILE" {
            if let Some(slash) = removed.key.find('/') {
                let folder = removed.key[..slash].to_string();
                if !folders.contains(&folder) {
                    folders.push(folder);
                }
            }
        }
    }

    let mut to_hash: Vec<(String, PathBuf)> = Vec::new();
    for folder in &folders {
        if folder == "mods" || folder.is_empty() {
            continue;
        }
        let dir = game_dir.join(folder);
        if dir.is_dir() {
            collect_recursive(&mut to_hash, folder, &dir, &dir);
        }
    }
    let mut collect_root = |name: &str, out: &mut Vec<(String, PathBuf)>| {
        if name.contains('/') {
            return;
        }
        let path = game_dir.join(name);
        if path.is_file() {
            out.push((name.to_string(), path));
        }
    };
    for file in &manifest.files {
        collect_root(&file.path.clone(), &mut to_hash);
    }
    for removed in &manifest.removed {
        if removed.category == "FILE" {
            collect_root(&removed.key.clone(), &mut to_hash);
        }
    }

    let mut files: HashMap<String, (String, PathBuf)> = HashMap::new();
    let owned_paths: Vec<PathBuf> = to_hash.iter().map(|(_, p)| p.clone()).collect();
    let hashes = sha256_many(&owned_paths);
    for ((key, path), hash) in to_hash.into_iter().zip(hashes) {
        files.insert(key, (hash, path));
    }

    let all_files = files.clone();
    LocalIndexData {
        mods_by_id,
        all_mods,
        files,
        all_files,
    }
}

#[derive(Debug, Clone)]
struct DiffEntryInternal {
    key: String,
    label: String,
    folder: String,
    category: String,
    typ: String,
    remote_path: String,
    file_name: String,
    size: u64,
    local_path: Option<PathBuf>,
}

fn display_folder(folder: &str, fallback: &str) -> String {
    if folder.is_empty() {
        fallback.to_string()
    } else {
        folder.to_string()
    }
}

fn calculate_diff(manifest: &SyncManifestData, index: &LocalIndexData, clean: bool) -> Vec<DiffEntryInternal> {
    let mut diff: Vec<DiffEntryInternal> = Vec::new();
    for server_mod in &manifest.mods {
        let variants = index.mods_by_id.get(&server_mod.mod_id).cloned().unwrap_or_default();
        let matching = variants.iter().find(|l| l.hash.eq_ignore_ascii_case(&server_mod.hash));
        if matching.is_none() {
            diff.push(DiffEntryInternal {
                key: server_mod.mod_id.clone(),
                label: server_mod.file_name.clone(),
                folder: display_folder(&server_mod.folder, "mods"),
                category: "mod".to_string(),
                typ: if variants.is_empty() { "missing".to_string() } else { "repair".to_string() },
                remote_path: server_mod.path.clone(),
                file_name: server_mod.file_name.clone(),
                size: server_mod.size,
                local_path: None,
            });
        }
        for local in &variants {
            if matching.map(|m| m.path.as_path()) == Some(local.path.as_path()) {
                continue;
            }
            diff.push(DiffEntryInternal {
                key: server_mod.mod_id.clone(),
                label: local.file_name.clone(),
                folder: display_folder(&server_mod.folder, "mods"),
                category: "mod".to_string(),
                typ: "stale".to_string(),
                remote_path: String::new(),
                file_name: local.file_name.clone(),
                size: 0,
                local_path: Some(local.path.clone()),
            });
        }
    }
    for server_file in &manifest.files {
        let local = index.files.get(&server_file.path);
        let typ = match local {
            None => Some("missing"),
            Some((hash, _)) if !hash.eq_ignore_ascii_case(&server_file.hash) => Some("repair"),
            _ => None,
        };
        if let Some(typ) = typ {
            let folder = server_file
                .path
                .split('/')
                .next()
                .unwrap_or("")
                .to_string();
            diff.push(DiffEntryInternal {
                key: server_file.path.clone(),
                label: server_file.path.rsplit('/').next().unwrap_or(&server_file.path).to_string(),
                folder: if folder.is_empty() { "files".to_string() } else { folder },
                category: "file".to_string(),
                typ: typ.to_string(),
                remote_path: server_file.path.clone(),
                file_name: String::new(),
                size: server_file.size,
                local_path: None,
            });
        }
    }

    let server_mod_ids: HashSet<String> = manifest.mods.iter().map(|m| m.mod_id.clone()).collect();
    let server_file_paths: HashSet<String> = manifest.files.iter().map(|f| f.path.clone()).collect();
    for removed in &manifest.removed {
        if removed.category == "MOD" {
            if server_mod_ids.contains(&removed.key) {
                continue;
            }
            if let Some(locals) = index.mods_by_id.get(&removed.key) {
                for local in locals {
                    diff.push(DiffEntryInternal {
                        key: removed.key.clone(),
                        label: local.file_name.clone(),
                        folder: "mods".to_string(),
                        category: "mod".to_string(),
                        typ: "stale".to_string(),
                        remote_path: String::new(),
                        file_name: local.file_name.clone(),
                        size: 0,
                        local_path: Some(local.path.clone()),
                    });
                }
            }
        } else if removed.category == "FILE" {
            if server_file_paths.contains(&removed.key) {
                continue;
            }
            if let Some((_, path)) = index.files.get(&removed.key) {
                diff.push(DiffEntryInternal {
                    key: removed.key.clone(),
                    label: removed.key.rsplit('/').next().unwrap_or(&removed.key).to_string(),
                    folder: removed.key.split('/').next().unwrap_or("files").to_string(),
                    category: "file".to_string(),
                    typ: "stale".to_string(),
                    remote_path: String::new(),
                    file_name: String::new(),
                    size: 0,
                    local_path: Some(path.clone()),
                });
            }
        }
    }

    if clean {
        let mut seen: HashSet<String> = diff
            .iter()
            .filter(|d| d.typ == "stale")
            .map(|d| format!("{}:{}", d.category, d.key))
            .collect();
        for (index_pos, local) in index.all_mods.iter().enumerate() {
            let _ = index_pos;
            if server_mod_ids.contains(&local.mod_id) {
                continue;
            }
            let seen_key = format!("mod:{}", local.mod_id);
            if !seen.insert(seen_key) {
                continue;
            }
            diff.push(DiffEntryInternal {
                key: local.mod_id.clone(),
                label: local.file_name.clone(),
                folder: "mods".to_string(),
                category: "mod".to_string(),
                typ: "stale".to_string(),
                remote_path: String::new(),
                file_name: local.file_name.clone(),
                size: 0,
                local_path: Some(local.path.clone()),
            });
        }
        for (path_key, (_, local_path)) in &index.all_files {
            if server_file_paths.contains(path_key) {
                continue;
            }
            let seen_key = format!("file:{path_key}");
            if !seen.insert(seen_key) {
                continue;
            }
            diff.push(DiffEntryInternal {
                key: path_key.clone(),
                label: path_key.rsplit('/').next().unwrap_or(path_key).to_string(),
                folder: path_key.split('/').next().unwrap_or("files").to_string(),
                category: "file".to_string(),
                typ: "stale".to_string(),
                remote_path: String::new(),
                file_name: String::new(),
                size: 0,
                local_path: Some(local_path.clone()),
            });
        }
    }
    diff
}

impl Clone for LocalMod {
    fn clone(&self) -> Self {
        Self {
            mod_id: self.mod_id.clone(),
            hash: self.hash.clone(),
            file_name: self.file_name.clone(),
            path: self.path.clone(),
        }
    }
}

async fn fetch_manifest_once(address: &str) -> Result<(SyncManifestData, PingView)> {
    let (host, port) = resolve_address(address);
    let mut client = Client::connect(&host, port).await?;
    let mut ping = client.ping_info().await?;
    ping.host = host.clone();
    ping.port = port;
    anyhow::ensure!(ping.ok, "Это не сервер ClientSync");
    let names = client.get_index().await?;
    let mut merged = SyncManifestData::default();
    for name in &names {
        if is_cancelled() {
            anyhow::bail!("cancelled");
        }
        let bytes = client.get_manifest(name).await?;
        let parsed = parse_manifest(&bytes)?;
        if !parsed.removed.is_empty() && parsed.mods.is_empty() && parsed.files.is_empty() {
            merged.removed.extend(parsed.removed);
        } else {
            merged.mods.extend(parsed.mods);
            merged.files.extend(parsed.files);
            merged.removed.extend(parsed.removed);
        }
    }
    Ok((merged, ping))
}

static MANIFEST_CACHE: std::sync::Mutex<Option<(std::time::Instant, String, SyncManifestData, PingView)>> =
    std::sync::Mutex::new(None);
const MANIFEST_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

async fn fetch_manifest_with_retry(address: &str) -> Result<(SyncManifestData, PingView)> {
    let mut attempt = 0;
    loop {
        match fetch_manifest_once(address).await {
            Ok(value) => return Ok(value),
            Err(e) => {
                if is_cancelled() || attempt >= 1 {
                    return Err(e);
                }
                attempt += 1;
                tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            }
        }
    }
}

async fn fetch_manifest(address: &str) -> Result<(SyncManifestData, PingView)> {
    if let Ok(guard) = MANIFEST_CACHE.lock() {
        if let Some((at, key, manifest, ping)) = guard.as_ref() {
            if key == address && at.elapsed() < MANIFEST_CACHE_TTL {
                return Ok((manifest.clone(), ping.clone()));
            }
        }
    }
    let (manifest, ping) = fetch_manifest_with_retry(address).await?;
    if let Ok(mut guard) = MANIFEST_CACHE.lock() {
        *guard = Some((
            std::time::Instant::now(),
            address.to_string(),
            manifest.clone(),
            ping.clone(),
        ));
    }
    Ok((manifest, ping))
}

async fn fetch_manifest_for_install(address: &str) -> Result<(SyncManifestData, PingView)> {
    let (manifest, ping) = fetch_manifest_with_retry(address).await?;
    if let Ok(mut guard) = MANIFEST_CACHE.lock() {
        *guard = Some((
            std::time::Instant::now(),
            address.to_string(),
            manifest.clone(),
            ping.clone(),
        ));
    }
    Ok((manifest, ping))
}

fn exclusions_path() -> PathBuf {
    crate::sync::instance_dir().join("clientsync").join("exclusions.json")
}

pub fn load_exclusions(host: &str) -> Vec<String> {
    let path = exclusions_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let parsed: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    parsed
        .get(host)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

pub fn save_exclusions(host: &str, keys: &[String]) -> Result<(), String> {
    let path = exclusions_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut root: serde_json::Map<String, serde_json::Value> = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default(),
        Err(_) => serde_json::Map::new(),
    };
    root.insert(
        host.to_string(),
        serde_json::Value::Array(keys.iter().map(|k| serde_json::Value::String(k.clone())).collect()),
    );
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(root)).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())
}

pub async fn ping_command(address: String) -> Result<PingView, String> {
    let (host, port) = resolve_address(&address);
    let mut client = Client::connect(&host, port).await.map_err(|e| format!("{e:#}"))?;
    let mut ping = client.ping_info().await.map_err(|e| format!("{e:#}"))?;
    ping.host = host;
    ping.port = port;
    if !ping.ok {
        return Err("Это не сервер ClientSync".to_string());
    }
    Ok(ping)
}

fn free_space_bytes(path: &Path) -> u64 {
    use std::os::windows::ffi::OsStrExt;
    let mut probe: &Path = path;
    loop {
        if probe.exists() {
            break;
        }
        match probe.parent() {
            Some(parent) => probe = parent,
            None => return 0,
        }
    }
    let wide: Vec<u16> = probe.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free_avail: u64 = 0;
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_avail,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok != 0 {
        free_avail
    } else {
        0
    }
}

pub async fn diff_command(address: String, game_dir: String, clean: bool) -> Result<DiffView, String> {
    let dir = PathBuf::from(game_dir.trim());
    let (manifest, _ping) = fetch_manifest(&address).await.map_err(|e| format!("{e:#}"))?;
    let index = load_local_index(&dir, &manifest);
    let diff = calculate_diff(&manifest, &index, clean);
    let required: u64 = diff.iter().filter(|d| d.typ != "stale").map(|d| d.size).sum();
    Ok(DiffView {
        entries: diff
            .iter()
            .map(|d| {
                let path = if d.category == "mod" {
                    format!("mods/{}", d.label)
                } else if let Some(local) = &d.local_path {
                    local
                        .strip_prefix(&dir)
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_else(|_| d.key.clone())
                } else {
                    d.key.clone()
                };
                DiffEntryView {
                    key: d.key.clone(),
                    label: d.label.clone(),
                    folder: d.folder.clone(),
                    category: d.category.clone(),
                    typ: d.typ.clone(),
                    size: d.size,
                    path,
                }
            })
            .collect(),
        required_bytes: required,
        free_bytes: free_space_bytes(&dir),
    })
}

fn sanitize(key: &str) -> String {
    key.replace('/', "_").replace('\\', "_")
}

fn cache_path(cache_dir: &Path, entry: &DiffEntryInternal) -> PathBuf {
    let file_part = if entry.file_name.is_empty() {
        format!("{}", entry.key.bytes().fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32)))
    } else {
        entry.file_name.clone()
    };
    let name = format!("{}_{}.part", sanitize(&entry.key), sanitize(&file_part)).replace("..", "_");
    cache_dir.join(name)
}

fn expected_hash(manifest: &SyncManifestData, entry: &DiffEntryInternal) -> String {
    if entry.category == "mod" {
        manifest
            .mods
            .iter()
            .find(|m| m.path == entry.remote_path)
            .map(|m| m.hash.clone())
            .unwrap_or_default()
    } else {
        manifest
            .files
            .iter()
            .find(|f| f.path == entry.key)
            .map(|f| f.hash.clone())
            .unwrap_or_default()
    }
}

fn destination(game_dir: &Path, entry: &DiffEntryInternal) -> PathBuf {
    if entry.category == "mod" {
        game_dir.join("mods").join(&entry.file_name)
    } else {
        game_dir.join(&entry.key)
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn inside(base: &Path, target: &Path) -> bool {
    let base_norm = normalize_lexical(base).to_string_lossy().to_lowercase();
    let target_norm = normalize_lexical(target).to_string_lossy().to_lowercase();
    target_norm.starts_with(&base_norm)
}

pub async fn install_command(
    app: AppHandle,
    address: String,
    game_dir: String,
    excluded_keys: Vec<String>,
    clean: bool,
) -> Result<(), String> {
    let run = install_inner(app, address, game_dir, excluded_keys, clean).await;
    run.map_err(|e| format!("{e:#}"))
}

pub async fn repair_command(app: AppHandle) -> Result<(), String> {
    let dir = crate::sync::instance_dir();
    for sub in ["versions", "libraries", "assets"] {
        let target = dir.join(sub);
        if target.exists() {
            std::fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
        }
    }
    let _ = std::fs::remove_file(crate::sync::state_path(&dir));
    install_inner(app, "modpack.errnicraft.ru".to_string(), dir.to_string_lossy().to_string(), Vec::new(), false)
        .await
        .map_err(|e| format!("{e:#}"))
}

async fn install_inner(
    app: AppHandle,
    address: String,
    game_dir: String,
    excluded_keys: Vec<String>,
    clean: bool,
) -> Result<()> {
    reset_cancel();
    let dir = PathBuf::from(game_dir.trim());
    anyhow::ensure!(!dir.as_os_str().is_empty(), "Папка не выбрана");
    std::fs::create_dir_all(&dir)?;
    let mut progress = crate::gamefiles::Progress::new(app.clone());
    progress.phase("Подключение к серверу…");
    let (manifest, ping) = fetch_manifest_for_install(&address).await?;
    progress.phase("Проверка локальных файлов…");
    let index = load_local_index(&dir, &manifest);
    let excluded: HashSet<String> = excluded_keys.into_iter().collect();
    let diff: Vec<DiffEntryInternal> = calculate_diff(&manifest, &index, clean)
        .into_iter()
        .filter(|d| !excluded.contains(&d.key))
        .collect();
    let free = free_space_bytes(&dir);
    if free > 0 && free < 10 * 1024 * 1024 * 1024 {
        anyhow::bail!("Свободно только {:.1} ГБ, нужно минимум 10 ГБ", free as f64 / 1073741824.0);
    }

    let downloads: Vec<&DiffEntryInternal> = diff.iter().filter(|d| d.typ != "stale").collect();
    let stales: Vec<&DiffEntryInternal> = diff.iter().filter(|d| d.typ == "stale").collect();
    let total_bytes: u64 = downloads.iter().map(|d| d.size).sum();
    let chunk_bytes: u64 = if ping.chunk_mb > 0 {
        ping.chunk_mb * 1024 * 1024
    } else {
        10 * 1024 * 1024
    };

    let cache_dir = dir.join("clientsync").join("cache");
    std::fs::create_dir_all(&cache_dir)?;

    progress.add_total(downloads.len(), total_bytes);
    progress.phase(&format!("Скачивание сборки: {} файлов", downloads.len()));
    let resolved_loader = match crate::gamefiles::ensure_game_and_loader(
        &dir,
        &ping.mc_version,
        &ping.loader_version,
        &mut progress,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&cache_dir);
            return Err(e);
        }
    };
    progress.step("mods");

    for stale in &stales {
        progress.file_done(0, &stale.key);
    }

    let (host, port) = resolve_address(&address);
    {
        use futures::StreamExt as _;
        use std::sync::atomic::{AtomicUsize, Ordering};

        fn emit_shared(
            app: &AppHandle,
            done_files: &AtomicUsize,
            bytes_done: &std::sync::atomic::AtomicU64,
            total_files: usize,
            total_bytes: u64,
            path: &str,
        ) {
            let _ = app.emit(
                "sync-progress",
                serde_json::json!({
                    "done": done_files.load(Ordering::SeqCst),
                    "total": total_files,
                    "path": path,
                    "bytes_done": bytes_done.load(Ordering::SeqCst),
                    "bytes_total": total_bytes,
                    "stage": "mods",
                }),
            );
        }

        let worker_count = if ping.max_concurrent_tasks == 0 {
            8usize
        } else {
            (ping.max_concurrent_tasks as usize).clamp(1, 12)
        };
        let worker_count = worker_count.min(downloads.len().max(1));
        let shared: std::sync::Arc<Vec<DiffEntryInternal>> =
            std::sync::Arc::new(downloads.iter().map(|e| (*e).clone()).collect());
        let counter = std::sync::Arc::new(AtomicUsize::new(0));
        let done_files = std::sync::Arc::new(AtomicUsize::new(progress.done_files));
        let bytes_done = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(progress.bytes_done));
        let fail_slot: std::sync::Arc<std::sync::Mutex<Option<String>>> =
            std::sync::Arc::new(std::sync::Mutex::new(None));

        let total_files = progress.total_files;
        let total_bytes = progress.bytes_total;
        let mut stream = futures::stream::iter(0..worker_count)
            .map(|_| {
                let shared = shared.clone();
                let counter = counter.clone();
                let done_files = done_files.clone();
                let bytes_done = bytes_done.clone();
                let fail_slot = fail_slot.clone();
                let fail_slot_front = fail_slot.clone();
                let host = host.clone();
                let app = app.clone();
                let cache_dir = cache_dir.clone();
                async move {
                    let mut client: Option<Client> = None;
                    loop {
                        if let Ok(slot) = fail_slot.lock() {
                            if slot.is_some() {
                                return Ok::<(), String>(());
                            }
                        }
                        if is_cancelled() {
                            return Err("cancelled".to_string());
                        }
                        let start_index = counter.fetch_add(4, Ordering::SeqCst);
                        if start_index >= shared.len() {
                            return Ok::<(), String>(());
                        }
                        let end_index = std::cmp::min(start_index + 4, shared.len());
                        let group: Vec<DiffEntryInternal> = shared[start_index..end_index].to_vec();

                        if client.is_none() {
                            match Client::connect(&host, port).await {
                                Ok(c) => client = Some(c),
                                Err(e) => {
                                    if let Ok(mut slot) = fail_slot_front.lock() {
                                        if slot.is_none() {
                                            *slot = Some(e.to_string());
                                        }
                                    }
                                    return Ok::<(), String>(());
                                }
                            }
                        }

                        let small: Vec<&DiffEntryInternal> =
                            group.iter().filter(|e| e.size <= chunk_bytes).collect();
                        if !small.is_empty() {
                            let rels: Vec<String> = small.iter().map(|e| e.remote_path.clone()).collect();
                            let mut attempts = 0;
                            let results = loop {
                                let attempt_result = client.as_mut().unwrap().get_batch(&rels).await;
                                match attempt_result {
                                    Ok(r) => break r,
                                    Err(e) => {
                                        if is_cancelled() {
                                            return Err("cancelled".to_string());
                                        }
                                        if attempts >= 1 {
                                            if let Ok(mut slot) = fail_slot_front.lock() {
                                                if slot.is_none() {
                                                    *slot = Some(e.to_string());
                                                }
                                            }
                                            return Ok::<(), String>(());
                                        }
                                        attempts += 1;
                                        match Client::connect(&host, port).await {
                                            Ok(c) => client = Some(c),
                                            Err(ce) => {
                                                if let Ok(mut slot) = fail_slot_front.lock() {
                                                    if slot.is_none() {
                                                        *slot = Some(ce.to_string());
                                                    }
                                                }
                                                return Ok::<(), String>(());
                                            }
                                        }
                                    }
                                }
                            };
                            for (rel, status, data) in &results {
                                if *status != STATUS_OK {
                                    if let Ok(mut slot) = fail_slot_front.lock() {
                                        if slot.is_none() {
                                            *slot = Some(format!("Файл недоступен: {rel}"));
                                        }
                                    }
                                    return Ok::<(), String>(());
                                }
                                let write_entry = small
                                    .iter()
                                    .find(|e| &e.remote_path == rel)
                                    .map(|e| *e)
                                    .unwrap_or(&group[0]);
                                let target = cache_path(&cache_dir, write_entry);
                                if let Err(e) = std::fs::write(&target, data) {
                                    if let Ok(mut slot) = fail_slot_front.lock() {
                                        if slot.is_none() {
                                            *slot = Some(e.to_string());
                                        }
                                    }
                                    return Ok::<(), String>(());
                                }
                                let n = done_files.fetch_add(1, Ordering::SeqCst) + 1;
                                bytes_done.fetch_add(data.len() as u64, Ordering::SeqCst);
                                let _ = n;
                                emit_shared(&app, &done_files, &bytes_done, total_files, total_bytes, rel);
                            }
                            let _ = &small;
                        }

                        for entry in group.iter().filter(|e| e.size > chunk_bytes) {
                            let cache = cache_path(&cache_dir, entry);
                            let mut file = match std::fs::File::create(&cache) {
                                Ok(f) => f,
                                Err(e) => {
                                    if let Ok(mut slot) = fail_slot_front.lock() {
                                        if slot.is_none() {
                                            *slot = Some(e.to_string());
                                        }
                                    }
                                    return Ok::<(), String>(());
                                }
                            };
                            let mut offset: u64 = 0;
                            let file_started = tokio::time::Instant::now();
                            let mut failed: Option<String> = None;
                            while offset < entry.size {
                                if is_cancelled() {
                                    return Err("cancelled".to_string());
                                }
                                if file_started.elapsed() > Duration::from_secs(900) {
                                    failed = Some(format!(
                                        "Скачивание одного файла заняло слишком долго: {}",
                                        entry.remote_path
                                    ));
                                    break;
                                }
                                let length = std::cmp::min(chunk_bytes, entry.size - offset);
                                let mut attempts = 0;
                                loop {
                                    match client
                                        .as_mut()
                                        .unwrap()
                                        .get_chunk_to_file(&entry.remote_path, offset, length, &mut file)
                                        .await
                                    {
                                        Ok(()) => {
                                            offset += length;
                                            bytes_done.fetch_add(length, Ordering::SeqCst);
                                            emit_shared(
                                                &app,
                                                &done_files,
                                                &bytes_done,
                                                total_files,
                                                total_bytes,
                                                &entry.remote_path,
                                            );
                                            break;
                                        }
                                        Err(e) => {
                                            if is_cancelled() {
                                                return Err("cancelled".to_string());
                                            }
                                            if attempts >= 1 {
                                                failed = Some(e.to_string());
                                                break;
                                            }
                                            attempts += 1;
                                            use std::io::{Seek, SeekFrom};
                                            match Client::connect(&host, port).await {
                                                Ok(c) => {
                                                    client = Some(c);
                                                    let _ = file.seek(SeekFrom::Start(offset));
                                                }
                                                Err(ce) => {
                                                    failed = Some(ce.to_string());
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                                if failed.is_some() {
                                    break;
                                }
                            }
                            drop(file);
                            if let Some(msg) = failed {
                                if let Ok(mut slot) = fail_slot_front.lock() {
                                    if slot.is_none() {
                                        *slot = Some(msg);
                                    }
                                }
                                return Ok::<(), String>(());
                            }
                            done_files.fetch_add(1, Ordering::SeqCst);
                            emit_shared(
                                &app,
                                &done_files,
                                &bytes_done,
                                total_files,
                                total_bytes,
                                &entry.remote_path,
                            );
                        }
                    }
                }
            })
            .buffer_unordered(worker_count);

        let mut worker_error: Option<String> = None;
        while let Some(result) = stream.next().await {
            if let Err(e) = result {
                worker_error = Some(e);
                break;
            }
        }
        if let Some(e) = worker_error {
            if e == "cancelled" || is_cancelled() {
                let _ = std::fs::remove_dir_all(&cache_dir);
                anyhow::bail!("cancelled");
            }
            return Err(anyhow::anyhow!(e));
        }
        if let Ok(slot) = fail_slot.lock() {
            if let Some(msg) = slot.as_ref() {
                return Err(anyhow::anyhow!(msg.clone()));
            }
        }
        if is_cancelled() {
            let _ = std::fs::remove_dir_all(&cache_dir);
            anyhow::bail!("cancelled");
        }
    }

    progress.phase("Проверка скачанных файлов…");
    {
        let cache_paths: Vec<PathBuf> = downloads.iter().map(|e| cache_path(&cache_dir, e)).collect();
        let hashes = sha256_many(&cache_paths);
        for (entry, actual) in downloads.iter().zip(hashes.iter()) {
            if is_cancelled() {
                let _ = std::fs::remove_dir_all(&cache_dir);
                anyhow::bail!("cancelled");
            }
            let expected = expected_hash(&manifest, entry);
            anyhow::ensure!(
                actual.eq_ignore_ascii_case(&expected),
                "Хэш не совпал: {}",
                entry.key
            );
        }
    }
    progress.step("mods");

    let backup_dir = cache_dir.join("backup");
    std::fs::create_dir_all(&backup_dir)?;
    let mut installed: Vec<PathBuf> = Vec::new();
    let mut backups: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut apply_error: Option<anyhow::Error> = None;

    'apply: {
        for stale in &stales {
            if is_cancelled() {
                apply_error = Some(anyhow::anyhow!("cancelled"));
                break 'apply;
            }
            if let Some(local) = &stale.local_path {
                if local.exists() {
                    let backup = backup_dir.join(sanitize(&stale.key));
                    if let Err(e) = std::fs::copy(local, &backup) {
                        apply_error = Some(e.into());
                        break 'apply;
                    }
                    backups.push((local.clone(), backup));
                    let _ = std::fs::remove_file(local);
                }
            }
        }
        for entry in &downloads {
            if is_cancelled() {
                apply_error = Some(anyhow::anyhow!("cancelled"));
                break 'apply;
            }
            let cache = cache_path(&cache_dir, entry);
            let dest = destination(&dir, entry);
            if let Some(parent) = dest.parent() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    apply_error = Some(e.into());
                    break 'apply;
                }
            }
            if !inside(&dir, &dest) {
                apply_error = Some(anyhow::anyhow!("Путь вне папки сборки: {}", entry.key));
                break 'apply;
            }
            if dest.exists() {
                let backup = backup_dir.join(sanitize(&entry.key));
                if let Err(e) = std::fs::copy(&dest, &backup) {
                    apply_error = Some(e.into());
                    break 'apply;
                }
                backups.push((dest.clone(), backup));
            }
            if let Err(e) = std::fs::rename(&cache, &dest).or_else(|_| {
                std::fs::copy(&cache, &dest).map(|_| ()).and_then(|_| std::fs::remove_file(&cache))
            }) {
                apply_error = Some(e.into());
                break 'apply;
            }
            installed.push(dest);
        }
    }

    if let Some(error) = apply_error {
        for dest in &installed {
            let _ = std::fs::remove_file(dest);
        }
        for (dest, backup) in &backups {
            if backup.exists() {
                if let Some(parent) = dest.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::copy(backup, dest);
            }
        }
        let _ = std::fs::remove_dir_all(&cache_dir);
        return Err(error);
    }

    if cache_dir.exists() {
        let _ = std::fs::remove_dir_all(&cache_dir);
    }

    crate::sync::mark_installed(
        &dir,
        &ping.pack_version,
        &ping.mc_version,
        &Some(resolved_loader.clone()).filter(|s| !s.is_empty()),
        &None,
    )?;
    Ok(())
}
