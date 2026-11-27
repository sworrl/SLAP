use chrono::Local;
use serde::Serialize;
use std::fs::File;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::core::app_state::{apply_mp70_packet, AppState, RecordingStatus};

#[derive(Debug, Clone, Serialize)]
pub struct SerialPortInfo {
    pub device: String,
    pub description: String,
    pub hwid: String,
}

pub fn list_serial_ports() -> Vec<SerialPortInfo> {
    let Ok(ports) = serialport::available_ports() else {
        return Vec::new();
    };
    ports
        .into_iter()
        .map(|p| {
            let (desc, hwid) = match p.port_type {
                serialport::SerialPortType::UsbPort(u) => (
                    u.product.unwrap_or_else(|| "USB Serial".to_string()),
                    format!("{:04X}:{:04X}", u.vid, u.pid),
                ),
                serialport::SerialPortType::PciPort => ("PCI Serial".to_string(), "PCI".to_string()),
                serialport::SerialPortType::BluetoothPort => ("Bluetooth Serial".to_string(), "BT".to_string()),
                serialport::SerialPortType::Unknown => ("Serial Port".to_string(), "".to_string()),
            };
            SerialPortInfo {
                device: p.port_name,
                description: desc,
                hwid,
            }
        })
        .collect()
}

pub fn stop_serial_reader(app: &Arc<AppState>) {
    let flag = {
        let mut ser = app.serial.lock().unwrap();
        ser.reader_active = false;
        ser.stop_flag.take()
    };
    if let Some(f) = flag {
        f.store(true, Ordering::SeqCst);
    }
    {
        let mut sys = app.system.write().unwrap();
        sys.serial_connected = false;
    }
    app.broadcast_state();
}

pub fn start_serial_reader(app: Arc<AppState>, port_name: &str, baudrate: u32) -> Result<(), String> {
    stop_serial_reader(&app);

    let mut port = serialport::new(port_name, baudrate)
        .timeout(Duration::from_millis(100))
        .open()
        .map_err(|e| format!("Failed to open {} @ {}: {}", port_name, baudrate, e))?;

    let stop_flag = Arc::new(AtomicBool::new(false));
    {
        let mut ser = app.serial.lock().unwrap();
        ser.stop_flag = Some(stop_flag.clone());
        ser.reader_active = true;
    }
    {
        let mut sys = app.system.write().unwrap();
        sys.serial_connected = true;
    }
    app.broadcast_state();

    let app_bg = app.clone();
    std::thread::spawn(move || {
        let mut buf: Vec<u8> = Vec::with_capacity(1024);
        let mut chunk = [0u8; 512];

        while !stop_flag.load(Ordering::SeqCst) {
            match port.read(&mut chunk) {
                Ok(n) if n > 0 => {
                    let slice = &chunk[..n];
                    app_bg.recorder.lock().unwrap().write_bytes(slice);
                    buf.extend_from_slice(slice);

                    let packets = {
                        let mut p = app_bg.parser.lock().unwrap();
                        p.record_raw_chunk(slice);
                        p.extract_packets(&mut buf)
                    };
                    for pkt in packets {
                        apply_mp70_packet(&app_bg, &pkt, true);
                    }
                }
                Ok(_) => {}
                Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) => {
                    tracing::error!("Serial read error: {}", e);
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }

        {
            let mut ser = app_bg.serial.lock().unwrap();
            ser.reader_active = false;
        }
        {
            let mut sys = app_bg.system.write().unwrap();
            sys.serial_connected = false;
        }
        app_bg.broadcast_state();
    });

    Ok(())
}

pub fn start_recording(app: &Arc<AppState>, custom_path: Option<String>) -> Result<String, String> {
    let mut rec = app.recorder.lock().unwrap();
    if rec.active {
        return Ok(rec.path.clone().unwrap_or_default());
    }

    let path = if let Some(p) = custom_path {
        std::path::PathBuf::from(p)
    } else {
        let base = dirs::data_local_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
        let dir = base.join("slap").join("logs");
        std::fs::create_dir_all(&dir).map_err(|e| format!("Log dir error: {}", e))?;
        let ts = Local::now().format("%Y%m%d_%H%M%S");
        dir.join(format!("serial_recording_{}.bin", ts))
    };

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let file = File::create(&path).map_err(|e| format!("Cannot create {:?}: {}", path, e))?;
    let path_str = path.to_string_lossy().to_string();

    rec.file = Some(file);
    rec.path = Some(path_str.clone());
    rec.bytes_recorded = 0;
    rec.active = true;
    Ok(path_str)
}

pub fn stop_recording(app: &Arc<AppState>) -> RecordingStatus {
    let mut rec = app.recorder.lock().unwrap();
    rec.file = None;
    rec.active = false;
    rec.status()
}
