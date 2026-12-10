<div align="center">

<img src="docs/img/logo.png" width="96" alt="SendIt logo">

# SendIt

**Drag a file onto one laptop. It lands on the other. Same Wi-Fi, no cloud, no account.**

<a href="https://github.com/raj742133/sendit/releases/latest/download/SendIt.exe"><img src="docs/img/download.svg" width="460" alt="Download SendIt.exe for Windows"></a>
<br>
<sub>Windows 10/11 · unsigned, so SmartScreen may ask: <b>More info → Run anyway</b></sub>

![Rust](https://img.shields.io/badge/Rust-axum%20%2B%20tokio-b7410e?logo=rust&logoColor=white)
![Tauri](https://img.shields.io/badge/Tauri-2-24c8db?logo=tauri&logoColor=white)
![Platform](https://img.shields.io/badge/host-Windows-0078d4?logo=windows&logoColor=white)
![Guest](https://img.shields.io/badge/guest-any%20browser-2a3099)
![Tests](https://img.shields.io/badge/server%20checks-28%20passing-2e7d32)

<img src="docs/img/demo.gif" alt="A tablet sends two files and a note; they drop onto the host's Arrivals sheet with NEW stamps" width="880">

<sub>Real UI, recorded from a running room: a second device sends files and a note, and they stamp onto the Arrivals sheet.</sub>

</div>

---

## What it is

SendIt is a small Windows app. Run it and you get a **private link**. Open the link in any browser on another laptop on the same network, the host taps **Let in**, and both machines can drag and drop files, whole folders and quick notes to each other.

There is nothing to install on the other laptop and nothing leaves your network. The server runs inside the desktop app, written in Rust.

<table>
<tr>
<td width="50%"><img src="docs/img/hero.png" alt="SendIt host window, Waybill theme"></td>
<td width="50%"><img src="docs/img/dragover.png" alt="Drop box while dragging a file over it">
<br><br>
<img src="docs/img/join-request.png" alt="A join request waiting for approval"></td>
</tr>
</table>

## How it works

```mermaid
sequenceDiagram
    participant H as Host laptop (SendIt.exe)
    participant G as Other laptop (browser)
    H->>H: Start local server on a random port, make a secret link
    H-->>G: You share the link (copy it, or scan the QR code)
    G->>H: Open link, "Ask to join"
    H-->>H: Join request appears, with a notification
    H->>G: "Let in" approves this device
    G->>H: Drop files / folders / notes (streamed to disk)
    H->>G: Drop files / folders / notes (download or .zip)
```

## Features

| | |
|---|---|
| **Two-way drag and drop** | Files and whole folders, either direction. Large files stream straight to disk instead of sitting in memory. |
| **Private by default** | A random 128-bit secret in the link, plus the host must approve every new device. |
| **Notes and links** | Paste text, a link or a snippet and it arrives as a note with a Copy button. Paste a screenshot with `Ctrl+V` and it is sent as a file. |
| **Folders as `.zip`** | A folder lands as a folder on the host. Guests get it back as a streamed zip. |
| **QR code** | Scan from a phone on the same Wi-Fi. Pick which network adapter's address to encode if you have several. |
| **Tray app** | Closing the window keeps the link alive. Native notifications for join requests and arrivals. One instance at a time. |
| **Native touches on the host** | File and folder pickers, drop straight from Explorer, **Show in folder** for anything received. |
| **No file overwrites** | Name clashes become `report (1).pdf`. Windows-reserved and illegal names are sanitised. |
| **Four themes** | Chosen per browser, remembered, and available on the join page too. |

## Themes

<div align="center">
<img src="docs/img/themes.gif" alt="Cycling through the four themes: Waybill, Carbon, Gate board and Plain" width="880">
</div>

One semantic token set (`web/style.css`) re-pointed per `data-theme`, so every theme is a complete design, not a colour swap.

<table>
<tr>
<td width="50%" align="center"><b>Waybill</b> (default)<br>A carbon-copy consignment note. One ultramarine ink, canary second sheet, rubber stamps for state.<br><br><img src="docs/img/theme-waybill.png" alt="Waybill theme"></td>
<td width="50%" align="center"><b>Carbon</b><br>The same waybill at night. The canary becomes the action colour.<br><br><img src="docs/img/theme-carbon.png" alt="Carbon theme"></td>
</tr>
<tr>
<td width="50%" align="center"><b>Gate board</b><br>A dark departures board in mono type. The link block turns into a boarding pass with the QR code on the stub.<br><br><img src="docs/img/theme-gate.png" alt="Gate board theme"></td>
<td width="50%" align="center"><b>Plain</b><br>Neutral utility: white cards, one blue, system fonts. No opinions.<br><br><img src="docs/img/theme-plain.png" alt="Plain theme"></td>
</tr>
</table>

The first visit follows your system's light or dark preference (Waybill or Carbon).

### On a phone

<div align="center">
<img src="docs/img/mobile-join.png" width="23%" alt="The join page on a phone">
<img src="docs/img/mobile-host.png" width="23%" alt="Host view on a phone, Waybill">
<img src="docs/img/mobile-gate.png" width="23%" alt="Host view on a phone, Gate board">
</div>

Under 860 px the two sheets collapse into a **Send / Arrivals** tab switch, with an unread badge on Arrivals.

## Download

<div align="center">

<a href="https://github.com/raj742133/sendit/releases/latest/download/SendIt.exe"><img src="docs/img/download.svg" width="460" alt="Download SendIt.exe for Windows"></a>

</div>

One file, about 5 MB. Double-click it and it runs. Allow it through the firewall on private networks if Windows asks.

**Older versions and other platforms:** every build is kept in [`builds/`](builds/README.md), sorted by platform and version (`builds/windows/v1.0.0/`, and `builds/macos/` once a Mac build exists), each with a SHA-256 checksum.

The other laptop only needs a browser. Windows 10 or 11 is needed on the host.

> The file is not code-signed, so SmartScreen may say "unknown publisher". Choose **More info**, then **Run anyway**. Checksums are on the [release page](https://github.com/raj742133/sendit/releases/latest).

### Optional: install it properly
Put `SendIt.exe` in a `dist\` folder next to `Install.cmd` (from this repo) and double-click **`Install.cmd`**. It copies the app to `C:\Program Files\SendIt`, adds a Start menu shortcut and a Settings, Apps entry, and adds a firewall rule that allows inbound connections **from your local subnet only**. Remove it with **`Uninstall.cmd`** or from Settings, Apps; your received files stay where they are.

## Use it

1. Start SendIt. The window shows your link, for example `http://192.168.1.20:47821/r/<secret>/`.
2. **Copy link** (or **QR code** for a phone) and open it on the other laptop.
3. Click **Ask to join**. On the host, click **Let in**.
4. Drag files, folders or notes onto the **Send** sheet. Whatever the other side sends appears on **Arrivals**.

Received files are saved to `Downloads\SendIt` by default. Change it at the bottom of Arrivals. **New link** kills the old link and removes every device.

## Privacy and security

| Rule | How it works |
|---|---|
| Stays on your LAN | The server listens on your local network. Nothing is uploaded to the internet. |
| Secret link | `/r/<128-bit token>/`. A wrong token or any other path answers `404` as if nothing is there. |
| Host approves everyone | New devices wait in a pending state with no access. At most 8 can be pending, and joins are rate limited (30 per minute per IP). |
| Cookies | `HttpOnly`, `SameSite=Strict`, scoped to the room path. Device secrets are stored as SHA-256 and compared in constant time. |
| CSRF | Every state-changing request needs an `x-sendit` header and a same-origin `Origin`. |
| DNS rebinding | The `Host` header must be an IP address or `localhost`. |
| Path traversal | Upload names and folder paths are sanitised and re-checked to stay inside the receive folder. |
| Revocable | **New link** rotates the token and host key, drops every device and ends all open streams. |
| Firewall | The installer's rule only admits `LocalSubnet`. |

**Known limits.** Traffic is plain HTTP, so anyone sniffing your Wi-Fi could read it. That is fine at home and not fine on public Wi-Fi. Zip downloads use the classic zip format, so a single folder download is capped at 4 GB. Resuming an interrupted transfer is not supported.

## Architecture

```
src-tauri/
  src/room.rs        the whole server: routing, auth, SSE, upload/download/zip (axum + tokio)
  src/zip.rs         streaming "stored" zip writer (no temp files)
  src/util.rs        LAN address detection, filename safety, open/reveal in Explorer
  src/main.rs        Tauri shell: window, tray, notifications, native pickers, drag-drop
  src/bin/sendit-cli.rs   same server without a window (prints the link and a QR in the terminal)
web/                 the UI every device sees: plain HTML, CSS and JS, embedded into the binary
scripts/e2e.mjs      28 end-to-end checks against the real server
scripts/capture.mjs  regenerates the screenshots and GIFs above from the live UI
```

- **One process, one UI.** The desktop window is a webview pointing at the same local server the other laptop uses. The host-only extras (pickers, Show in folder) are host-only HTTP endpoints, so the web page needs no special bridge.
- **Streaming everywhere.** Uploads write to a `.sendit-part` file and rename on completion. Downloads support `Range`. Zips are generated on the fly.
- **Live updates** use Server-Sent Events with 60 ms coalescing, so a burst of files redraws once.

## Build from source

Requirements: Rust (stable, MSVC toolchain), Node 20+ (only for the Tauri CLI and scripts), and WebView2 (already on Windows 11).

```powershell
npm install

# the desktop app, without bundling an installer -> src-tauri/target/release/SendIt.exe
npm run build

# headless server with a terminal QR code
npm run serve

# tests
cargo test --manifest-path src-tauri/Cargo.toml    # unit tests
cargo build --manifest-path src-tauri/Cargo.toml --bin sendit-cli
node scripts/e2e.mjs                               # 28 end-to-end checks
```

Copy the built `SendIt.exe` into `dist\` if you want to use `Install.cmd`.

To keep a build next to the earlier ones, bump the version in `package.json` and `src-tauri/tauri.conf.json`, then run `npm run archive -- windows dist/SendIt.exe` (or `-- macos <file>`). It files the build under `builds/<platform>/v<version>/`, writes its checksum and refreshes `builds/README.md`. Existing versions are never overwritten.

`npx tauri build --bundles nsis` also produces a conventional NSIS installer (with the firewall hooks in `src-tauri/installer-hooks.nsh`). It downloads the NSIS toolchain from GitHub on first run, which some antivirus products block, which is why `Install.cmd` exists.

### Regenerating the pictures

`npm run media` starts a throwaway room with demo devices, drives headless Edge or Chrome over the DevTools protocol, and rebuilds everything in `docs/img/`. It needs Python with Pillow for the GIFs.

## Status

Built and tested on one Windows machine: the server, the web UI in a browser, and the desktop app starting and serving. The 28 end-to-end checks cover joins, approval, streamed uploads, downloads, zips, folders, notes and the security rules above. **Not yet tested:** a real two-laptop transfer over Wi-Fi, and the firewall rule on a clean machine.

## Credits

Fonts (self-hosted, so it works offline): [Barlow Condensed](https://fonts.google.com/specimen/Barlow+Condensed), [Barlow Semi Condensed](https://fonts.google.com/specimen/Barlow+Semi+Condensed), [Courier Prime](https://fonts.google.com/specimen/Courier+Prime) and [JetBrains Mono](https://www.jetbrains.com/lp/mono/), all under the SIL Open Font License.
