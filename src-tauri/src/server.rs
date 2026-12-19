use anyhow::{Context, Result};
use serde::Serialize;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(Debug, Clone, Serialize)]
pub struct ServerStatus {
    pub online: bool,
    pub players_online: u32,
    pub players_max: u32,
    pub players: Vec<String>,
    pub version: String,
    pub latency_ms: u128,
}

fn put_varint(out: &mut Vec<u8>, mut value: i32) {
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

async fn read_varint(stream: &mut TcpStream) -> Result<i32> {
    let mut result: i32 = 0;
    let mut shift = 0;
    loop {
        let mut buf = [0u8; 1];
        stream.read_exact(&mut buf).await?;
        result |= ((buf[0] & 0x7F) as i32) << shift;
        if buf[0] & 0x80 == 0 {
            break;
        }
        shift += 7;
        anyhow::ensure!(shift < 35, "varint too long");
    }
    Ok(result)
}

pub async fn ping(host: &str, port: u16) -> ServerStatus {
    let started = Instant::now();
    match tokio::time::timeout(Duration::from_secs(6), ping_inner(host, port)).await {
        Ok(Ok((online, max, players, version))) => ServerStatus {
            online: true,
            players_online: online,
            players_max: max,
            players,
            version,
            latency_ms: started.elapsed().as_millis(),
        },
        _ => ServerStatus {
            online: false,
            players_online: 0,
            players_max: 0,
            players: Vec::new(),
            version: String::new(),
            latency_ms: 0,
        },
    }
}

async fn ping_inner(host: &str, port: u16) -> Result<(u32, u32, Vec<String>, String)> {
    let mut stream = tokio::time::timeout(
        Duration::from_secs(5),
        TcpStream::connect((host, port)),
    )
    .await
    .context("connect timeout")??;

    let mut handshake = Vec::new();
    put_varint(&mut handshake, 0x00);
    put_varint(&mut handshake, 767);
    put_varint(&mut handshake, host.len() as i32);
    handshake.extend_from_slice(host.as_bytes());
    handshake.extend_from_slice(&port.to_be_bytes());
    put_varint(&mut handshake, 1);

    let mut packet = Vec::new();
    put_varint(&mut packet, handshake.len() as i32);
    packet.extend_from_slice(&handshake);
    packet.extend_from_slice(&[0x01, 0x00]);
    stream.write_all(&packet).await?;

    let _len = read_varint(&mut stream).await?;
    let packet_id = read_varint(&mut stream).await?;
    anyhow::ensure!(packet_id == 0, "unexpected packet id {packet_id}");
    let json_len = read_varint(&mut stream).await? as usize;
    anyhow::ensure!(json_len < 16 * 1024 * 1024, "status too large");
    let mut buf = vec![0u8; json_len];
    stream.read_exact(&mut buf).await?;
    let json: serde_json::Value = serde_json::from_slice(&buf)?;
    let online = json["players"]["online"].as_u64().unwrap_or(0) as u32;
    let max = json["players"]["max"].as_u64().unwrap_or(0) as u32;
    let mut players: Vec<String> = Vec::new();
    if let Some(sample) = json["players"]["sample"].as_array() {
        for entry in sample {
            if let Some(name) = entry["name"].as_str() {
                let name = name.trim();
                if !name.is_empty() && !players.iter().any(|p| p == name) {
                    players.push(name.to_string());
                }
            }
        }
    }
    let version = json["version"]["name"].as_str().unwrap_or("").to_string();
    Ok((online, max, players, version))
}
