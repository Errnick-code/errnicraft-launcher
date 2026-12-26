use anyhow::{Context, Result};
use base64::{engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}, Engine};
use p256::ecdsa::{signature::Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

const MS_CLIENT_ID: &str = "00000000402b5328";
const AUTH_REPLY_URL: &str = "https://login.live.com/oauth20_desktop.srf";
const REQUESTED_SCOPE: &str = "service::user.auth.xboxlive.com::MBI_SSL";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub uuid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mc_token: Option<String>,
    #[serde(default)]
    pub mc_token_expires_at: i64,
    pub active: bool,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AccountView {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub uuid: String,
    pub active: bool,
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AccountsFile {
    accounts: Vec<Account>,
}

pub fn accounts_path() -> PathBuf {
    crate::sync::base_dir().join("accounts.json")
}

#[repr(C)]
struct DataBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(
        data_in: *const DataBlob,
        data_descr: *const u16,
        optional_entropy: *const DataBlob,
        reserved: *mut std::ffi::c_void,
        prompt_struct: *mut std::ffi::c_void,
        flags: u32,
        data_out: *mut DataBlob,
    ) -> i32;
    fn CryptUnprotectData(
        data_in: *const DataBlob,
        data_descr: *mut *mut u16,
        optional_entropy: *const DataBlob,
        reserved: *mut std::ffi::c_void,
        prompt_struct: *mut std::ffi::c_void,
        flags: u32,
        data_out: *mut DataBlob,
    ) -> i32;
}

fn dpapi_encrypt(data: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x01;
    let input = DataBlob {
        cb_data: data.len() as u32,
        pb_data: data.as_ptr() as *mut u8,
    };
    let mut output = DataBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return None;
    }
    let out = unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize).to_vec() };
    unsafe {
        LocalFree(output.pb_data as *mut _);
    }
    Some(out)
}

fn dpapi_decrypt(data: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x01;
    let input = DataBlob {
        cb_data: data.len() as u32,
        pb_data: data.as_ptr() as *mut u8,
    };
    let mut output = DataBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return None;
    }
    let out = unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize).to_vec() };
    unsafe {
        LocalFree(output.pb_data as *mut _);
    }
    Some(out)
}

fn protect_token(value: &str) -> String {
    if value.starts_with("dpapi:") {
        return value.to_string();
    }
    match dpapi_encrypt(value.as_bytes()) {
        Some(encrypted) => format!("dpapi:{}", STANDARD.encode(encrypted)),
        None => value.to_string(),
    }
}

fn unprotect_token(value: &str) -> Option<String> {
    match value.strip_prefix("dpapi:") {
        Some(rest) => {
            let raw = STANDARD.decode(rest).ok()?;
            let decrypted = dpapi_decrypt(&raw)?;
            String::from_utf8(decrypted).ok()
        }
        None => Some(value.to_string()),
    }
}

fn load() -> Vec<Account> {
    let path = accounts_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    match serde_json::from_str::<AccountsFile>(&text) {
        Ok(mut file) => {
            for account in &mut file.accounts {
                if let Some(token) = &account.refresh_token {
                    account.refresh_token = unprotect_token(token);
                }
                if let Some(token) = &account.mc_token {
                    account.mc_token = unprotect_token(token);
                }
            }
            file.accounts
        }
        Err(_) => Vec::new(),
    }
}

fn save(accounts: &[Account]) -> Result<()> {
    let path = accounts_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut stored: Vec<Account> = accounts.to_vec();
    for account in &mut stored {
        if let Some(token) = &account.refresh_token {
            account.refresh_token = Some(protect_token(token));
        }
        if let Some(token) = &account.mc_token {
            account.mc_token = Some(protect_token(token));
        }
    }
    let file = AccountsFile { accounts: stored };
    let text = serde_json::to_string_pretty(&file)?;
    std::fs::write(&path, text)?;
    Ok(())
}

fn view(account: &Account) -> AccountView {
    AccountView {
        id: account.id.clone(),
        name: account.name.clone(),
        kind: account.kind.clone(),
        uuid: account.uuid.clone(),
        active: account.active,
        pinned: account.pinned,
    }
}

pub fn list_accounts() -> Vec<AccountView> {
    load().iter().map(view).collect()
}

fn format_uuid(bytes: &[u8; 16]) -> String {
    let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        hex[0..4].join(""),
        hex[4..6].join(""),
        hex[6..8].join(""),
        hex[8..10].join(""),
        hex[10..16].join("")
    )
}

pub fn offline_uuid(name: &str) -> String {
    let input = format!("OfflinePlayer:{name}");
    let digest = md5::compute(input.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest.0);
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format_uuid(&bytes)
}

fn valid_name(name: &str) -> bool {
    (3..=16).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn add_offline(name: &str) -> Result<AccountView> {
    let name = name.trim();
    anyhow::ensure!(valid_name(name), "Ник: 3–16 символов, буквы, цифры и _");
    let mut accounts = load();
    anyhow::ensure!(
        !accounts.iter().any(|a| a.kind == "offline" && a.name.eq_ignore_ascii_case(name)),
        "Такой офлайн-аккаунт уже добавлен"
    );
    let uuid = offline_uuid(name);
    let first = accounts.is_empty();
    let account = Account {
        id: format!("offline:{uuid}"),
        name: name.to_string(),
        kind: "offline".to_string(),
        uuid: uuid.clone(),
        refresh_token: None,
        mc_token: None,
        mc_token_expires_at: 0,
        active: first,
        pinned: false,
    };
    accounts.push(account.clone());
    save(&accounts)?;
    Ok(view(&account))
}

pub fn set_active(id: &str) -> Result<AccountView> {
    let mut accounts = load();
    let mut found = false;
    for account in &mut accounts {
        account.active = account.id == id;
        if account.active {
            found = true;
        }
    }
    anyhow::ensure!(found, "Аккаунт не найден");
    save(&accounts)?;
    Ok(view(&accounts.iter().find(|a| a.active).unwrap()))
}

pub fn toggle_pin(id: &str) -> Result<AccountView> {
    let mut accounts = load();
    let pinned_count = accounts.iter().filter(|a| a.pinned).count();
    let mut result_view: Option<AccountView> = None;
    for account in &mut accounts {
        if account.id == id {
            if !account.pinned {
                anyhow::ensure!(pinned_count < 5, "Можно закрепить максимум 5 аккаунтов");
            }
            account.pinned = !account.pinned;
            result_view = Some(view(account));
        }
    }
    let result_view = result_view.context("Аккаунт не найден")?;
    save(&accounts)?;
    Ok(result_view)
}

pub fn delete(id: &str) -> Result<()> {
    let mut accounts = load();
    let before = accounts.len();
    accounts.retain(|a| a.id != id);
    anyhow::ensure!(accounts.len() != before, "Аккаунт не найден");
    if !accounts.is_empty() && !accounts.iter().any(|a| a.active) {
        accounts[0].active = true;
    }
    save(&accounts)
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn rand_bytes(n: usize) -> Vec<u8> {
    (0..n).map(|_| rand::random::<u8>()).collect()
}

fn rand_hex(n: usize) -> String {
    hex::encode(rand_bytes(n))
}

fn random_uuid() -> String {
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&rand_bytes(16));
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format_uuid(&bytes)
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent("ERRNICraftLauncher/0.1.0")
        .build()?)
}

struct DeviceKey {
    id: String,
    signing: SigningKey,
    x: String,
    y: String,
}

fn generate_key() -> Result<DeviceKey> {
    let mut secret = [0u8; 32];
    secret.copy_from_slice(&rand_bytes(32));
    let signing = SigningKey::from_slice(&secret).context("Ключ устройства")?;
    let public = VerifyingKey::from(&signing);
    let point = public.to_encoded_point(false);
    let x = point
        .x()
        .context("Публичный ключ")?
        .to_vec();
    let y = point
        .y()
        .context("Публичный ключ")?
        .to_vec();
    Ok(DeviceKey {
        id: random_uuid(),
        signing,
        x: URL_SAFE_NO_PAD.encode(x),
        y: URL_SAFE_NO_PAD.encode(y),
    })
}

fn proof_key(key: &DeviceKey) -> serde_json::Value {
    serde_json::json!({
        "kty": "EC",
        "x": key.x,
        "y": key.y,
        "crv": "P-256",
        "alg": "ES256",
        "use": "sig"
    })
}

async fn signed_post<T: serde::de::DeserializeOwned>(
    url: &str,
    path: &str,
    body: &serde_json::Value,
    key: &DeviceKey,
    unix_time: i64,
    contract: bool,
) -> Result<(T, Option<String>, i64)> {
    let body_bytes = serde_json::to_vec(body)?;
    let time = ((unix_time as u128) + 11644473600) * 10000000;
    let mut buffer = Vec::new();
    buffer.extend_from_slice(&1u32.to_be_bytes());
    buffer.push(0);
    buffer.extend_from_slice(&(time as u64).to_be_bytes());
    buffer.push(0);
    buffer.extend_from_slice(b"POST");
    buffer.push(0);
    buffer.extend_from_slice(path.as_bytes());
    buffer.push(0);
    buffer.push(0);
    buffer.extend_from_slice(&body_bytes);
    buffer.push(0);
    let signature: p256::ecdsa::Signature = key.signing.sign(&buffer);
    let mut sig_buffer = Vec::new();
    sig_buffer.extend_from_slice(&1i32.to_be_bytes());
    sig_buffer.extend_from_slice(&(time as u64).to_be_bytes());
    sig_buffer.extend_from_slice(&signature.to_bytes());
    let signature_b64 = STANDARD.encode(sig_buffer);

    let mut request = client()?
        .post(url)
        .header("Content-Type", "application/json; charset=utf-8")
        .header("Accept", "application/json")
        .header("Signature", signature_b64);
    if contract {
        request = request.header("x-xbl-contract-version", "1");
    }
    let resp = request
        .body(body_bytes)
        .send()
        .await
        .context("Нет связи с Xbox Live")?;
    let session_id = resp
        .headers()
        .get("X-SessionId")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let date_unix = resp
        .headers()
        .get(reqwest::header::DATE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| chrono::DateTime::parse_from_rfc2822(s).ok())
        .map(|d| d.timestamp())
        .unwrap_or(unix_time);
    let parsed: T = resp
        .json()
        .await
        .context("Xbox Live вернула неожиданный ответ")?;
    Ok((parsed, session_id, date_unix))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DeviceToken {
    not_after: String,
    token: String,
}

async fn device_token(key: &DeviceKey, unix_time: i64) -> Result<(DeviceToken, i64)> {
    let body = serde_json::json!({
        "Properties": {
            "AuthMethod": "ProofOfPossession",
            "Id": format!("{{{}}}", key.id.to_uppercase()),
            "DeviceType": "Win32",
            "Version": "10.16.0",
            "ProofKey": proof_key(key)
        },
        "RelyingParty": "http://auth.xboxlive.com",
        "TokenType": "JWT"
    });
    let (token, _, date) = signed_post(
        "https://device.auth.xboxlive.com/device/authenticate",
        "/device/authenticate",
        &body,
        key,
        unix_time,
        true,
    )
    .await?;
    Ok((token, date))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RedirectUri {
    msa_oauth_redirect: String,
}

async fn sisu_authenticate(
    token: &str,
    challenge: &str,
    key: &DeviceKey,
    unix_time: i64,
) -> Result<(String, String, i64)> {
    let body = serde_json::json!({
        "AppId": MS_CLIENT_ID,
        "DeviceToken": token,
        "Offers": [REQUESTED_SCOPE],
        "Query": {
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "state": rand_hex(32),
            "prompt": "select_account"
        },
        "RedirectUri": AUTH_REPLY_URL,
        "Sandbox": "RETAIL",
        "TokenType": "code",
        "TitleId": "1794566092"
    });
    let (redirect, session, date) = signed_post::<RedirectUri>(
        "https://sisu.xboxlive.com/authenticate",
        "/authenticate",
        &body,
        key,
        unix_time,
        true,
    )
    .await?;
    let session = session.context("Нет сессии входа")?;
    Ok((session, redirect.msa_oauth_redirect, date))
}

#[derive(Debug, Deserialize)]
struct OAuthToken {
    expires_in: u64,
    access_token: String,
    refresh_token: String,
}

async fn oauth_token(code: &str, verifier: &str) -> Result<OAuthToken> {
    let client = client()?;
    let resp = client
        .post("https://login.live.com/oauth20_token.srf")
        .header("Accept", "application/json")
        .form(&[
            ("client_id", MS_CLIENT_ID),
            ("code", code),
            ("code_verifier", verifier),
            ("grant_type", "authorization_code"),
            ("redirect_uri", AUTH_REPLY_URL),
            ("scope", REQUESTED_SCOPE),
        ])
        .send()
        .await
        .context("Нет связи с Microsoft")?;
    resp.error_for_status()
        .context("Microsoft отклонил код входа")?
        .json::<OAuthToken>()
        .await
        .context("Токен Microsoft не разобран")
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TokenInner {
    token: String,
    #[serde(default)]
    display_claims: serde_json::Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SisuAuthorize {
    title_token: TokenInner,
    user_token: TokenInner,
}

async fn sisu_authorize(
    session_id: &str,
    access_token: &str,
    device_token: &str,
    key: &DeviceKey,
    unix_time: i64,
) -> Result<(SisuAuthorize, i64)> {
    let body = serde_json::json!({
        "AccessToken": format!("t={access_token}"),
        "AppId": MS_CLIENT_ID,
        "DeviceToken": device_token,
        "ProofKey": proof_key(key),
        "Sandbox": "RETAIL",
        "SessionId": session_id,
        "SiteName": "user.auth.xboxlive.com",
        "RelyingParty": "http://xboxlive.com",
        "UseModernGamertag": true
    });
    let (result, _, date) = signed_post(
        "https://sisu.xboxlive.com/authorize",
        "/authorize",
        &body,
        key,
        unix_time,
        false,
    )
    .await?;
    Ok((result, date))
}

async fn xsts_authorize(
    authorize: &SisuAuthorize,
    device_token: &str,
    key: &DeviceKey,
    unix_time: i64,
) -> Result<(String, String)> {
    let body = serde_json::json!({
        "RelyingParty": "rp://api.minecraftservices.com/",
        "TokenType": "JWT",
        "Properties": {
            "SandboxId": "RETAIL",
            "UserTokens": [authorize.user_token.token],
            "DeviceToken": device_token,
            "TitleToken": authorize.title_token.token
        }
    });
    match signed_post::<TokenInner>(
        "https://xsts.auth.xboxlive.com/xsts/authorize",
        "/xsts/authorize",
        &body,
        key,
        unix_time,
        true,
    )
    .await
    {
        Ok((inner, _, _)) => {
            let uhs = inner.display_claims["xui"][0]["uhs"]
                .as_str()
                .context("Нет UHS")?
                .to_string();
            Ok((inner.token, uhs))
        }
        Err(error) => {
            let text = format!("{error:#}");
            if text.contains("2148916233") {
                anyhow::bail!("У аккаунта нет профиля Xbox");
            }
            if text.contains("2148916227") {
                anyhow::bail!("Аккаунт заблокирован в Xbox Live");
            }
            if text.contains("2148916229") {
                anyhow::bail!("Доступ аккаунта ограничен");
            }
            if text.contains("2148916235") {
                anyhow::bail!("Регион недоступен");
            }
            Err(error).context("XSTS отклонил вход")
        }
    }
}

async fn minecraft_profile(uhs: &str, xsts: &str) -> Result<(String, String, String, u64)> {
    let client = client()?;
    let login = client
        .post("https://api.minecraftservices.com/launcher/login")
        .json(&serde_json::json!({
            "platform": "PC_LAUNCHER",
            "xtoken": format!("XBL3.0 x={uhs};{xsts}")
        }))
        .send()
        .await
        .context("Нет связи с сервисами Minecraft")?
        .error_for_status()
        .context("Minecraft отклонил вход")?
        .json::<serde_json::Value>()
        .await?;
    let mc_access = login["access_token"]
        .as_str()
        .context("Нет токена Minecraft")?
        .to_string();
    let mc_expires_in = login["expires_in"].as_u64().unwrap_or(3600);
    let profile = client
        .get("https://api.minecraftservices.com/minecraft/profile")
        .bearer_auth(&mc_access)
        .send()
        .await?
        .error_for_status()
        .context("Профиль Minecraft не загрузился")?
        .json::<serde_json::Value>()
        .await?;
    let raw_id = profile["id"].as_str().context("Нет UUID профиля")?;
    let name = profile["name"]
        .as_str()
        .context("Нет ника профиля")?
        .to_string();
    let uuid = if raw_id.len() == 32 {
        format!(
            "{}-{}-{}-{}-{}",
            &raw_id[0..8], &raw_id[8..12], &raw_id[12..16], &raw_id[16..20], &raw_id[20..32]
        )
    } else {
        raw_id.to_string()
    };
    Ok((name, uuid, mc_access, mc_expires_in))
}

pub async fn microsoft_login(app: AppHandle) -> Result<AccountView> {
    let key = generate_key()?;
    let (device, date1) = device_token(&key, now_unix()).await?;
    let verifier = rand_hex(64);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    let (session_id, auth_url, date2) =
        sisu_authenticate(&device.token, &challenge, &key, date1).await?;

    let url: tauri::Url = auth_url.parse().context("Некорректный адрес входа")?;
    if let Some(old) = app.get_webview_window("signin") {
        let _ = old.close();
    }
    let window = WebviewWindowBuilder::new(&app, "signin", WebviewUrl::External(url))
        .title("Microsoft")
        .always_on_top(true)
        .focused(true)
        .inner_size(1000.0, 700.0)
        .min_inner_size(500.0, 500.0)
        .center()
        .build()
        .context("Окно входа не открылось")?;

    let code = {
        let started = SystemTime::now();
        loop {
            if app.get_webview_window("signin").is_none() {
                let _ = window.close();
                anyhow::bail!("cancelled");
            }
            if let Ok(current) = window.url() {
                let text = current.as_str();
                if text.starts_with(AUTH_REPLY_URL) {
                    if let Some((_, code)) =
                        current.query_pairs().find(|(k, _)| k == "code")
                    {
                        break code.to_string();
                    }
                }
            }
            if started.elapsed().unwrap_or_default() > Duration::from_secs(600) {
                let _ = window.close();
                anyhow::bail!("Время входа истекло");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let _ = window.close();

    let oauth = oauth_token(&code, &verifier).await?;
    let (authorize, date3) =
        sisu_authorize(&session_id, &oauth.access_token, &device.token, &key, date2).await?;
    let _ = date3;
    let (xsts, uhs) = xsts_authorize(&authorize, &device.token, &key, now_unix()).await?;
    let (name, uuid, mc_token, mc_expires_in) = minecraft_profile(&uhs, &xsts).await?;

    let mut accounts = load();
    for account in &mut accounts {
        account.active = false;
    }
    let id = format!("microsoft:{uuid}");
    let account = Account {
        id: id.clone(),
        name,
        kind: "microsoft".to_string(),
        uuid,
        refresh_token: Some(oauth.refresh_token),
        mc_token: Some(mc_token),
        mc_token_expires_at: now_unix() + mc_expires_in as i64,
        active: true,
        pinned: false,
    };
    if let Some(existing) = accounts.iter_mut().find(|a| a.id == id) {
        let pinned = existing.pinned;
        *existing = account.clone();
        existing.pinned = pinned;
    } else {
        accounts.push(account.clone());
    }
    save(&accounts)?;
    Ok(view(&account))
}

async fn oauth_refresh(refresh_token: &str) -> Result<OAuthToken> {
    let client = client()?;
    let resp = client
        .post("https://login.live.com/oauth20_token.srf")
        .header("Accept", "application/json")
        .form(&[
            ("client_id", MS_CLIENT_ID),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", REQUESTED_SCOPE),
        ])
        .send()
        .await
        .context("Нет связи с Microsoft")?;
    resp.error_for_status()
        .context("Microsoft отклонил обновление сессии")?
        .json::<OAuthToken>()
        .await
        .context("Токен Microsoft не разобран")
}

async fn refresh_mc_token(account: &mut Account) -> Result<String> {
    let refresh = account
        .refresh_token
        .clone()
        .context("Нет сессии Microsoft, войдите заново в разделе Аккаунт")?;
    let oauth = oauth_refresh(&refresh).await?;
    account.refresh_token = Some(oauth.refresh_token.clone());
    let key = generate_key()?;
    let (device, date1) = device_token(&key, now_unix()).await?;
    let verifier = rand_hex(64);
    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    let (session_id, _auth_url, date2) =
        sisu_authenticate(&device.token, &challenge, &key, date1).await?;
    let (authorize, _date3) =
        sisu_authorize(&session_id, &oauth.access_token, &device.token, &key, date2).await?;
    let (xsts, uhs) = xsts_authorize(&authorize, &device.token, &key, now_unix()).await?;
    let (name, uuid, mc_token, mc_expires_in) = minecraft_profile(&uhs, &xsts).await?;
    account.name = name;
    account.uuid = uuid;
    account.mc_token = Some(mc_token.clone());
    account.mc_token_expires_at = now_unix() + mc_expires_in as i64;
    Ok(mc_token)
}

pub async fn mc_token_for_launch(nickname: &str, uuid: &str) -> Result<String> {
    let mut accounts = load();
    let Some(account) = accounts
        .iter_mut()
        .find(|a| a.kind == "microsoft" && (a.uuid == uuid || a.name == nickname))
    else {
        return Ok("0".to_string());
    };
    let now = now_unix();
    if let Some(token) = &account.mc_token {
        if account.mc_token_expires_at > now + 60 {
            return Ok(token.clone());
        }
    }
    let token = refresh_mc_token(account).await?;
    save(&accounts)?;
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_real_account_token() {
        if std::env::var("ERRNICRAFT_TEST_REFRESH").ok().as_deref() != Some("1") {
            return;
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let accounts = load();
            let Some(ms) = accounts.iter().find(|a| a.kind == "microsoft") else {
                panic!("нет microsoft-аккаунта в accounts.json");
            };
            let (name, uuid) = (ms.name.clone(), ms.uuid.clone());
            let token = mc_token_for_launch(&name, &uuid).await.expect("refresh failed");
            assert!(token.len() > 20, "token too short");
            eprintln!("refreshed mc token for {name}, len={}", token.len());
        });
    }
}
