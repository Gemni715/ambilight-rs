//! Probe the XDG screencast portal on this live KDE/Wayland session and dump
//! every field of each returned monitor stream, alongside the sysfs connector
//! list, so the capture module can pin down a stable displayId strategy.
//!
//! Run:  cargo run --example probe_portal
use std::fs;

use ashpd::desktop::{
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
};

fn sysfs_connectors() {
    // Enumerate /sys/class/drm/card*-*/ and print connector name + EDID size.
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        println!("(no /sys/class/drm)");
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("card") || !name.contains('-') {
            continue;
        }
        let path = entry.path();
        // status
        let status = fs::read_to_string(path.join("status")).unwrap_or_default();
        let enabled = status.trim() == "connected";
        // EDID
        let edid = fs::read(path.join("edid")).unwrap_or_default();
        let mut info = String::new();
        if edid.len() >= 128 {
            // physical size cm at bytes 0x14..0x18 (little endian 16-bit pairs)
            let w_cm = u16::from_le_bytes([edid[0x14], edid[0x15]]) as i32;
            let h_cm = u16::from_le_bytes([edid[0x16], edid[0x17]]) as i32;
            info = format!("w_cm={} h_cm={}", w_cm, h_cm);
            // digital separation / pixel dimensions from detailed timing if present
        }
        println!(
            "connector {:20} enabled={:<5} {}",
            name, enabled, info
        );
    }
}

#[tokio::main]
async fn main() {
    println!("== sysfs connectors ==");
    sysfs_connectors();

    println!("\n== portal screencast streams ==");
    let proxy = match Screencast::new().await {
        Ok(p) => p,
        Err(e) => {
            println!("Screencast::new failed: {e:?}");
            return;
        }
    };
    eprintln!("[probe] portal proxy ok, version={}", proxy.version());
    let session = match proxy.create_session(Default::default()).await {
        Ok(s) => s,
        Err(e) => {
            println!("create_session failed: {e:?}");
            return;
        }
    };
    eprintln!("[probe] session created; calling select_sources (a dialog may appear)...");
    // Select ALL monitors, hidden cursor, multiple sources.
    let select = proxy
        .select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_cursor_mode(CursorMode::HIDDEN)
                .set_sources(SourceType::MONITOR)
                .set_multiple(true)
                .set_persist_mode(ashpd::desktop::PersistMode::DoNot),
        )
        .await;
    match select {
        Ok(req) => {
            if let Err(e) = req.response() {
                println!("select_sources response failed: {e:?}");
                return;
            }
        }
        Err(e) => {
            println!("select_sources failed: {e:?}");
            return;
        }
    }
    eprintln!("[probe] select_sources done; calling start (a dialog may appear)...");

    let start = proxy.start(&session, None, Default::default()).await;
    eprintln!("[probe] start().await returned; is_err={}", start.is_err());
    let response = match start {
        Ok(req) => {
            eprintln!("[probe] calling req.response()...");
            match req.response() {
                Ok(r) => r,
                Err(e) => {
                    println!("start response failed: {e:?}");
                    return;
                }
            }
        }
        Err(e) => {
            println!("start failed: {e:?}");
            return;
        }
    };
    eprintln!("[probe] start response ok");

    let streams: &[ashpd::desktop::screencast::Stream] = response.streams();
    println!("stream count: {}", streams.len());
    for (i, s) in streams.iter().enumerate() {
        println!(
            "[{i}] node_id={} source_type={:?} size={:?} position={:?} id={:?} mapping_id={:?} pipewire_serial={:?}",
            s.pipe_wire_node_id(),
            s.source_type(),
            s.size(),
            s.position(),
            s.id(),
            s.mapping_id(),
            s.pipewire_serial(),
        );
    }
}