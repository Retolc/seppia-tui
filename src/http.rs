//! Hand-rolled loopback HTTP/1.0 GETs (no HTTP crate).

use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HealthSnapshot {
    pub ready: bool,
    pub model_id: Option<String>,
    pub kv_format: Option<String>,
    pub drafter_kind: Option<String>,
    pub waiting: Option<u64>,
    pub running: Option<u64>,
}

pub fn parse_http_body(raw: &str) -> Option<String> {
    let idx = raw.find("\r\n\r\n").map(|i| i + 4).or_else(|| raw.find("\n\n").map(|i| i + 2))?;
    Some(raw[idx..].to_string())
}

const MAX_RESPONSE_BYTES: usize = 64 * 1024;

fn get_text(host: &str, port: u16, path: &str, timeout: Duration) -> Option<String> {
    let mut stream = (host, port)
        .to_socket_addrs()
        .ok()?
        .find_map(|addr| TcpStream::connect_timeout(&addr, timeout).ok())?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    let request = format!("GET {path} HTTP/1.0\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = String::new();
    let mut limited = stream.take(MAX_RESPONSE_BYTES as u64 + 1);
    limited.read_to_string(&mut raw).ok()?;
    if raw.len() > MAX_RESPONSE_BYTES {
        return None;
    }
    parse_http_body(&raw)
}

pub fn get_json(host: &str, port: u16, path: &str, timeout: Duration) -> Option<Value> {
    let body = get_text(host, port, path, timeout)?;
    serde_json::from_str(&body).ok()
}

pub fn port_bound(host: &str, port: u16) -> bool {
    (host, port).to_socket_addrs().ok().and_then(|mut it| it.next()).map_or(false, |addr| TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_ok())
}

pub fn snapshot_from_json(value: &Value) -> HealthSnapshot {
    let get_str = |keys: &[&str]| -> Option<String> {
        for k in keys {
            if let Some(s) = value.get(*k).and_then(Value::as_str) {
                return Some(s.to_string());
            }
        }
        None
    };
    let ready = value.get("ready").and_then(Value::as_bool).unwrap_or(false)
        || get_str(&["status"]).map_or(false, |s| matches!(s.to_ascii_lowercase().as_str(), "ready" | "ok"))
        || value.get("ok").and_then(Value::as_bool).unwrap_or(false);
    HealthSnapshot {
        ready,
        model_id: get_str(&["model", "model_id"]),
        kv_format: value.get("kv").and_then(|kv| kv.get("format")).and_then(Value::as_str).map(str::to_string),
        drafter_kind: value.get("drafter").and_then(|d| d.get("kind")).and_then(Value::as_str).map(str::to_string),
        waiting: value.get("waiting").and_then(Value::as_u64),
        running: value.get("running").and_then(Value::as_u64),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_body_after_header_separator() {
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ok\":true}";
        assert_eq!(parse_http_body(raw).as_deref(), Some("{\"ok\":true}"));
        assert_eq!(parse_http_body("no separator"), None);
    }

    #[test]
    fn snapshot_extracts_stats_fields() {
        let v: Value = serde_json::from_str(r#"{"ready":true,"model":"example","kv":{"format":"seal2"},"drafter":{"kind":"dflash2"},"waiting":0,"running":1}"#).unwrap();
        let s = snapshot_from_json(&v);
        assert!(s.ready);
        assert_eq!(s.model_id.as_deref(), Some("example"));
        assert_eq!(s.kv_format.as_deref(), Some("seal2"));
        assert_eq!(s.drafter_kind.as_deref(), Some("dflash2"));
        assert_eq!(s.running, Some(1));
    }

    #[test]
    fn rejects_oversized_http_response() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = std::io::Read::read(&mut stream, &mut request).unwrap();
            let body = format!("{{\"data\":\"{}\"}}", "x".repeat(128 * 1024));
            let response = format!(
                "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(), body
            );
            std::io::Write::write_all(&mut stream, response.as_bytes()).unwrap();
        });
        let result = get_json("127.0.0.1", port, "/health", Duration::from_millis(500));
        server.join().unwrap();
        assert!(result.is_none(), "oversized response was accepted");
    }

    #[test]
    fn snapshot_from_health_status() {
        let v: Value = serde_json::from_str(r#"{"status":"ready","ok":true}"#).unwrap();
        assert!(snapshot_from_json(&v).ready);
    }
}
