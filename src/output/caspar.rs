use serde::Serialize;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

#[derive(Debug, Clone, Serialize)]
pub struct CasparStatus {
    pub enabled: bool,
    pub connected: bool,
    pub host: String,
    pub port: u16,
    pub channel: u32,
    pub layer: u32,
}

pub struct CasparClient {
    pub host: String,
    pub port: u16,
    pub channel: u32,
    pub layer: u32,
    pub enabled: bool,
    stream: Option<TcpStream>,
}

impl CasparClient {
    pub fn new(host: String, port: u16, channel: u32, layer: u32, enabled: bool) -> Self {
        Self {
            host,
            port,
            channel,
            layer,
            enabled,
            stream: None,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.stream.is_some()
    }

    pub fn status(&self) -> CasparStatus {
        CasparStatus {
            enabled: self.enabled,
            connected: self.is_connected(),
            host: self.host.clone(),
            port: self.port,
            channel: self.channel,
            layer: self.layer,
        }
    }

    pub fn connect(&mut self) -> Result<(), String> {
        if self.stream.is_some() {
            return Ok(());
        }
        let addr_str = format!("{}:{}", self.host, self.port);
        let addr: SocketAddr = addr_str
            .to_socket_addrs()
            .map_err(|e| format!("Resolve failed: {}", e))?
            .next()
            .ok_or_else(|| "No resolved address".to_string())?;
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
            .map_err(|e| format!("Connect failed: {}", e))?;
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        let mut buf = [0u8; 512];
        let _ = stream.read(&mut buf);
        self.stream = Some(stream);
        Ok(())
    }

    pub fn disconnect(&mut self) {
        self.stream = None;
    }

    pub fn send(&mut self, command: &str) -> bool {
        if !self.enabled {
            return false;
        }
        if self.stream.is_none() && self.connect().is_err() {
            return false;
        }
        if let Some(stream) = &mut self.stream {
            let line = format!("{}\r\n", command);
            if stream.write_all(line.as_bytes()).is_ok() {
                return true;
            }
        }
        self.stream = None;
        false
    }

    pub fn update_scorebug(&mut self, json_data: &str) -> bool {
        let escaped = json_data.replace('"', "\\\"");
        let cmd = format!("CG {}-{} UPDATE 1 \"{}\"", self.channel, self.layer, escaped);
        self.send(&cmd)
    }

    pub fn trigger_goal(&mut self, side: &str) -> bool {
        let cmd = format!("CG {}-{} INVOKE 1 \"goal:{}\"", self.channel, self.layer, side);
        self.send(&cmd)
    }

    pub fn show_scorebug(&mut self) -> bool {
        let cmd = format!("CG {}-{} INVOKE 1 \"show\"", self.channel, self.layer);
        self.send(&cmd)
    }

    pub fn hide_scorebug(&mut self) -> bool {
        let cmd = format!("CG {}-{} INVOKE 1 \"hide\"", self.channel, self.layer);
        self.send(&cmd)
    }
}
