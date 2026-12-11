//! Headless SendIt: `sendit-cli [--dir <receive folder>] [--config-dir <dir>] [--port <n>] [--no-open] [--json]`
use std::path::PathBuf;

use sendit_core::{util, Hooks, Room, RoomOptions};

fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1).cloned())
}

fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

#[tokio::main]
async fn main() {
    let config_dir = arg("--config-dir").map(PathBuf::from).unwrap_or_else(|| home().join(".sendit"));
    let receive_dir = arg("--dir").map(PathBuf::from).unwrap_or_else(|| home().join("Downloads").join("SendIt"));
    let hostname = arg("--name").unwrap_or_else(|| gethostname::gethostname().to_string_lossy().into_owned());

    let hooks = Hooks {
        on_event: Some(std::sync::Arc::new(|e| match e {
            sendit_core::RoomEvent::JoinRequest { name } => println!("\n  ! {name} wants to join. Approve it in the SendIt page."),
            sendit_core::RoomEvent::Item { from_name, name, .. } => println!("  < {from_name}: {name}"),
            sendit_core::RoomEvent::Offer { from_name, files, .. } => println!("
  ! {from_name} wants to send {files} file(s). Accept it in the SendIt page."),
            sendit_core::RoomEvent::Quit | sendit_core::RoomEvent::Test => {}
            sendit_core::RoomEvent::Rotated => println!("  Link changed."),
        })),
        ..Default::default()
    };
    let room = Room::new(RoomOptions { config_dir, receive_dir, host_name: hostname, hooks, port: arg("--port").and_then(|p| p.parse().ok()) }).expect("cannot create config folder");
    let info = match room.start().await {
        Ok(i) => i,
        Err(e) => {
            eprintln!("SendIt could not start: {e}");
            std::process::exit(1);
        }
    };

    if std::env::args().any(|a| a == "--json") {
        println!("{}", serde_json::json!({ "port": info.port, "hostUrl": info.host_url, "links": info.links, "receiveDir": info.receive_dir }));
    } else {
        println!("\n  SendIt is running.\n");
        if info.links.is_empty() {
            println!("  No network found. Connect to Wi-Fi and run again.\n");
        }
        for (n, l) in info.links.iter().enumerate() {
            println!("  {}  {}   ({})", if n == 0 { "Share this link" } else { "Alternative    " }, l.url, l.name);
        }
        if let Some(l) = info.links.first() {
            if let Ok(code) = qrcode::QrCode::new(l.url.as_bytes()) {
                let art = code.render::<qrcode::render::unicode::Dense1x2>().quiet_zone(true).build();
                println!("\n{art}\n");
            }
        }
        println!("  Files you receive go to: {}", info.receive_dir.display());
        println!("  Open on this laptop:     {}", info.host_url);
        println!("\n  Press Ctrl+C to stop.\n");
    }

    if !std::env::args().any(|a| a == "--no-open") {
        #[cfg(windows)]
        let _ = std::process::Command::new("cmd").args(["/c", "start", "", &info.host_url]).spawn();
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg(&info.host_url).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let _ = std::process::Command::new("xdg-open").arg(&info.host_url).spawn();
    }
    let _ = util::lan_addresses; // keep util linked for doc discoverability
    tokio::signal::ctrl_c().await.ok();
    room.stop().await;
}
