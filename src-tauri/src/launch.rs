use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize)]
pub struct LaunchPreview {
    pub java: Option<String>,
    pub main_class: String,
    pub args: Vec<String>,
    pub note: String,
}

pub fn build_preview(instance: &PathBuf, nickname: &str, ram_mb: u32, server: &str, minecraft_version: &str) -> LaunchPreview {
    let java = crate::java::find_java(instance).map(|p| p.display().to_string());
    let args = vec![
        format!("-Xmx{}M", ram_mb),
        "-Xms512M".to_string(),
        format!("-Derrnicraft.instance={}", instance.display()),
        "--username".to_string(),
        nickname.to_string(),
        "--version".to_string(),
        minecraft_version.to_string(),
        "--gameDirectory".to_string(),
        instance.display().to_string(),
        "--quickPlayMultiplayer".to_string(),
        server.to_string(),
    ];
    LaunchPreview {
        java,
        main_class: "net.fabricmc.loader.impl.launch.knot.KnotClient".to_string(),
        args,
        note: "classpath vanilla/fabric и assets собираются в sync/launch по version.json, здесь только превью аргументов".to_string(),
    }
}
