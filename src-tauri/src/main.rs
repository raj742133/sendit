// SendIt desktop shell: a Tauri window around the Rust room server.
// The window shows the same web UI every guest sees; the host extras (native pickers,
// drop from Explorer, "show in folder") come from host-only endpoints and window events.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use sendit_core::room::{ChooseFolderFn, PickFn};
use sendit_core::{util, Hooks, NotifyMode, PickKind, Room, RoomEvent, RoomOptions};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, DragDropEvent, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_notification::NotificationExt;

struct AppState {
    room: Room,
    quitting: AtomicBool,
    hinted: AtomicBool,
}

fn toast(app: &AppHandle, title: &str, body: &str) {
    let _ = app.notification().builder().title(title).body(body).show();
}

/// Show a notification for an event of this `kind` if the person's settings allow it right now.
/// A notification is skipped while the window is in front, but the sound still plays.
fn notify(app: &AppHandle, kind: &str, title: &str, body: &str) {
    let Some(st) = app.try_state::<AppState>() else { return };
    let mode = st.room.notify_mode(kind);
    if mode == NotifyMode::Off {
        return;
    }
    if mode == NotifyMode::Sound {
        util::beep();
    }
    if let Some(w) = app.get_webview_window("main") {
        if w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false) {
            return;
        }
    }
    toast(app, title, body);
}

/// Files and folders passed on the command line (the Explorer "Send with SendIt" entry) join the Send list.
fn add_paths_from_args(app: &AppHandle, args: &[String], cwd: Option<&str>) {
    let paths: Vec<std::path::PathBuf> = args
        .iter()
        .filter(|a| !a.starts_with('-'))
        .map(|a| match cwd {
            Some(c) if !std::path::Path::new(a).is_absolute() => std::path::Path::new(c).join(a),
            _ => std::path::PathBuf::from(a),
        })
        .filter(|p| p.exists())
        .take(200)
        .collect();
    if paths.is_empty() {
        return;
    }
    if let Some(st) = app.try_state::<AppState>() {
        let room = st.room.clone();
        tauri::async_runtime::spawn(async move {
            room.add_local_paths(paths).await;
        });
    }
}

fn show_main(app: &AppHandle) {
    match app.get_webview_window("main") {
        Some(w) => {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
        }
        None => {
            let _ = create_window(app);
        }
    }
}

fn create_window(app: &AppHandle) -> tauri::Result<()> {
    let room = app.state::<AppState>().room.clone();
    let url = room.info().host_url;
    let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.parse().expect("valid local url")))
        .title("SendIt")
        .inner_size(1180.0, 780.0)
        .min_inner_size(880.0, 620.0)
        .center()
        .background_color(tauri::window::Color(223, 228, 238, 255))
        .on_navigation(|u| u.host_str() == Some("127.0.0.1"))
        .build()?;

    let handle = app.clone();
    let w = win.clone();
    win.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { api, .. } => {
            let st = handle.state::<AppState>();
            if st.quitting.load(Ordering::Relaxed) {
                return;
            }
            api.prevent_close();
            let _ = w.hide();
            if !st.hinted.swap(true, Ordering::Relaxed) {
                toast(&handle, "SendIt is still running", "Your link stays active. Quit from the tray icon when you are done.");
            }
        }
        WindowEvent::DragDrop(DragDropEvent::Enter { position, .. }) | WindowEvent::DragDrop(DragDropEvent::Over { position }) => {
            let _ = w.eval(format!("window.__sendit && window.__sendit.drag(true, {}, {})", position.x, position.y));
        }
        WindowEvent::DragDrop(DragDropEvent::Leave) => {
            let _ = w.eval("window.__sendit && window.__sendit.drag(false)");
        }
        WindowEvent::DragDrop(DragDropEvent::Drop { paths, position }) => {
            // The page decides where the drop landed: a nearby device's card, or this room's Send sheet.
            let list: Vec<String> = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
            let json = serde_json::to_string(&list).unwrap_or_else(|_| "[]".into());
            let _ = w.eval(format!("window.__sendit && window.__sendit.dropPaths({json}, {}, {})", position.x, position.y));
        }
        _ => {}
    });
    Ok(())
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open SendIt", true, None::<&str>)?;
    let folder = MenuItem::with_id(app, "folder", "Open received files", true, None::<&str>)?;
    let github = MenuItem::with_id(app, "github", "SendIt on GitHub", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &folder, &github, &sep, &quit])?;
    TrayIconBuilder::new()
        .icon(app.default_window_icon().expect("bundle icon").clone())
        .tooltip("SendIt")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main(app),
            "folder" => util::open_folder(&app.state::<AppState>().room.receive_dir()),
            "github" => util::open_url("https://github.com/raj742133/sendit"),
            "quit" => {
                app.state::<AppState>().quitting.store(true, Ordering::Relaxed);
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            add_paths_from_args(app, &args[1.min(args.len())..], Some(cwd.as_str()));
            show_main(app)
        }))
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let handle = app.handle().clone();

            let pick: PickFn = Arc::new(|kind| {
                Box::pin(async move {
                    match kind {
                        PickKind::Files => rfd::AsyncFileDialog::new()
                            .set_title("Choose files to send")
                            .pick_files()
                            .await
                            .map(|v| v.into_iter().map(|f| f.path().to_path_buf()).collect())
                            .unwrap_or_default(),
                        PickKind::Folder => rfd::AsyncFileDialog::new()
                            .set_title("Choose a folder to send")
                            .pick_folder()
                            .await
                            .map(|f| vec![f.path().to_path_buf()])
                            .unwrap_or_default(),
                    }
                })
            });
            let choose: ChooseFolderFn = Arc::new(|current| {
                Box::pin(async move {
                    rfd::AsyncFileDialog::new()
                        .set_title("Where should received files go?")
                        .set_directory(current)
                        .pick_folder()
                        .await
                        .map(|f| f.path().to_path_buf())
                })
            });
            let h2 = handle.clone();
            let on_event = Arc::new(move |e: RoomEvent| match e {
                RoomEvent::JoinRequest { name } => notify(&h2, "joins", "A device wants to join", &format!("{name} is asking to connect.")),
                RoomEvent::Item { from, from_name, kind, name } => {
                    if from != sendit_core::HOST_ID {
                        let what = if kind == "text" { "a note" } else { "a file" };
                        notify(&h2, "received", &format!("{from_name} sent {what}"), &name);
                    }
                }
                RoomEvent::Offer { from_name, files, bytes } => notify(
                    &h2,
                    "offers",
                    &format!("{from_name} wants to send you files"),
                    &format!("{files} file{} · {}. Open SendIt to accept.", if files == 1 { "" } else { "s" }, human_bytes(bytes)),
                ),
                RoomEvent::Test => {
                    // A test shows even with the window in front, so the person can see and hear what they chose.
                    if let Some(st) = h2.try_state::<AppState>() {
                        let mode = st.room.notify_mode("received");
                        if mode != NotifyMode::Off {
                            if mode == NotifyMode::Sound {
                                util::beep();
                            }
                            toast(&h2, "SendIt test", "This is how a notification looks.");
                        }
                    }
                }
                RoomEvent::Quit => h2.exit(0),
                RoomEvent::Rotated => {
                    let h3 = h2.clone();
                    let _ = h2.run_on_main_thread(move || {
                        if let Some(w) = h3.get_webview_window("main") {
                            let url = h3.state::<AppState>().room.info().host_url;
                            let _ = w.eval(format!("location.href = {}", serde_json_string(&url)));
                        }
                    });
                }
            });

            let room = Room::new(RoomOptions {
                config_dir: app.path().app_data_dir()?,
                receive_dir: app.path().download_dir()?.join("SendIt"),
                host_name: gethostname::gethostname().to_string_lossy().into_owned(),
                hooks: Hooks { pick: Some(pick), choose_folder: Some(choose), on_event: Some(on_event) },
                port: None,
            })?;
            tauri::async_runtime::block_on(room.start())?;
            app.manage(AppState { room, quitting: AtomicBool::new(false), hinted: AtomicBool::new(false) });

            build_tray(&handle)?;
            create_window(&handle)?;
            let args: Vec<String> = std::env::args().skip(1).collect();
            add_paths_from_args(&handle, &args, None);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building SendIt");

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            if let Some(st) = handle.try_state::<AppState>() {
                let room = st.room.clone();
                tauri::async_runtime::block_on(room.stop());
            }
        }
    });
}

fn human_bytes(n: u64) -> String {
    let n = n as f64;
    if n >= 1_073_741_824.0 {
        format!("{:.1} GB", n / 1_073_741_824.0)
    } else if n >= 1_048_576.0 {
        format!("{:.1} MB", n / 1_048_576.0)
    } else {
        format!("{:.0} KB", (n / 1024.0).max(1.0))
    }
}

/// Quote a string for safe use inside injected JavaScript.
fn serde_json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
