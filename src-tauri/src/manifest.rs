use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub pack_version: String,
    pub minecraft: String,
    pub fabric_loader: Option<String>,
    pub fabric_api: Option<String>,
    pub server: String,
    pub files: Vec<ManifestFile>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ManifestFile {
    pub path: String,
    pub url: String,
    pub sha1: String,
    pub size: u64,
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncPlan {
    pub pack_version: String,
    pub total_files: usize,
    pub to_download: Vec<ManifestFile>,
    pub total_bytes: u64,
}
