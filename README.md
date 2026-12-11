<div align="center">

<img src="docs/img/logo.png" width="96" alt="SendIt logo">

# SendIt

**Drag a file onto one laptop. It lands on the other. Same Wi-Fi, no cloud, no account.**

<a href="https://github.com/raj742133/sendit/releases/latest/download/SendIt.exe"><img src="docs/img/download.svg" width="400" alt="Download SendIt.exe for Windows"></a>
<br>
<sub>Windows 10/11: unsigned, so SmartScreen may ask, <b>More info → Run anyway</b> · <b>macOS:</b> no prebuilt dmg yet, <a href="#macos">build it on a Mac in two commands</a></sub>

![Rust](https://img.shields.io/badge/Rust-axum%20%2B%20tokio-b7410e?logo=rust&logoColor=white)
![Tauri](https://img.shields.io/badge/Tauri-2-24c8db?logo=tauri&logoColor=white)
![Platform](https://img.shields.io/badge/app-Windows%20%C2%B7%20macOS%20(build%20it)-0078d4)
![LocalSend](https://img.shields.io/badge/nearby-LocalSend%20v2%20compatible-2a3099)
![Guest](https://img.shields.io/badge/guest-any%20browser-2a3099)
![Tests](https://img.shields.io/badge/server%20checks-51%20passing-2e7d32)

<img src="docs/img/demo.gif" alt="A tablet sends two files and a note; they drop onto the host's Arrivals sheet with NEW stamps" width="880">

<sub>Real UI, recorded from a running room: a second device sends files and a note, and they stamp onto the Arrivals sheet.</sub>

</div>

---

## What it is

SendIt is a small desktop app for Windows (prebuilt) and macOS (build from source). Run it and two things happen.

**1. Nearby devices, like LocalSend.** Any other device on the same Wi-Fi running SendIt (or [LocalSend](https://github.com/localsend/localsend)) shows up in a **Nearby devices** panel. Drop files or a whole folder on its card, it taps **Accept**, and they transfer directly. No link, no setup.

**2. A private link.** Open the link in any browser on another laptop on the same network, the host taps **Let in**, and both machines can drag and drop files, whole folders and quick notes to each other.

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
| **Nearby devices** | Finds SendIt and LocalSend apps on the same network by itself (LocalSend v2 protocol, multicast). Send files or folders to a card; the receiver must accept every transfer. A running send shows speed and time left and can be cancelled from the card. Transfers to HTTPS devices are encrypted and pinned to the announced certificate. Send a text or the clipboard with the **Text** button; it arrives as a note. An optional PIN protects you from strangers. A switch turns visibility off. |
| **Two-way drag and drop** | Files and whole folders, either direction. Large files stream straight to disk instead of sitting in memory. |
| **Private by default** | A random 128-bit secret in the link, plus the host must approve every new device. |
| **Notes and links** | Paste text, a link or a snippet and it arrives as a note with a Copy button. Paste a screenshot with `Ctrl+V` and it is sent as a file. |
| **Folders as `.zip`** | A folder lands as a folder on the host. Guests get it back as a streamed zip. |
| **QR code** | Scan from a phone on the same Wi-Fi. Pick which network adapter's address to encode if you have several. |
| **Updates in the app** | Checks GitHub for a newer release, shows a banner, and **Update now** downloads, verifies the checksum and the author's signature, and installs it. You can read what changed in the banner or skip a version. Not available when the exe sits in a protected folder like Program Files; it then links to the release page. |
| **Right-click menu (Windows)** | The footer button **Add to right-click menu** adds **Send with SendIt** to Explorer's menu for files and folders (this Windows user only, no admin rights). Whatever you pick joins your Send list, ready for the private link or a nearby device. **Remove from right-click menu** undoes it. |
| **Resume** | A dropped Wi-Fi connection does not lose an upload from the web page: the page reconnects, asks how many bytes arrived and sends the rest. The same works between two SendIt apps on Nearby. Sending to other LocalSend apps starts over, because that protocol cannot resume. Half-finished uploads are cleaned up after a day. |
| **Several devices at once** | Tick **Select** on two or more nearby devices, then **Send files** or **Folder** once: the same files are offered to each device, and each one accepts on its own. |
| **Pause and resume** | **Pause** on a running send to another SendIt drops the connection on purpose; the other side keeps what arrived and **Resume** carries on from there, even after a long break. Other LocalSend apps cannot do this, so the button only appears for SendIt receivers. |
| **Home-screen icon on phones** | The private link page can be added to a phone's home screen with the SendIt icon and opens without the browser bar. It is a shortcut to your link, not a Share-menu target: browsers only allow that over a trusted HTTPS address, and a link on your own Wi-Fi has none. |
| **Notifications** | In the desktop app, choose for each kind of event (someone wants to join, a device wants to send you files, files or notes arrived) whether you get nothing, a notification, or a notification and a sound. **Mute** for an hour, four hours or until you turn it back on, and SendIt stays quiet by itself while Windows reports a presentation or a full-screen app. **Send a test** shows what your settings do. |
| **Clipboard** | **Clipboard** on a nearby device sends whatever you last copied as a note, in one click. |
| **History** | Under the transfer list, **Received** shows everything that arrived, newest first and grouped by day: files and notes from nearby devices and files from phones on your link, with a count of what is new since you last looked. **Sent** and **All** are one click away, and the search covers names and devices. Each file has **Open**, **Show** and **Send again**; programs and scripts (.exe, .bat, .lnk and similar) can be shown but are never started from here. Only names, sizes and times are kept, never contents. |
| **Auto-send folder** | Pick a folder and a nearby device and new files that appear in the folder are offered to that device by themselves. Files already there are left alone, half-downloaded files wait until they are finished, and the folder you receive into cannot be chosen. |
| **Trusted devices** | Each SendIt shows a short code. After you compare it with the code on the other device and press **Trust**, files from that device are accepted without a prompt or PIN. Offers are signed, so a device that only knows the name cannot pose as it. This works between SendIt apps only, over the encrypted connection only, and sending to you through a trusted PC also covers the phones it shares for. |
| **Phones can use Nearby too** | Off by default. With **Let approved devices on my link send to these devices** switched on, a phone or laptop you approved on the private link sees the nearby devices (names only, no addresses) and can send files or text to them through your PC. The receiving device still has to accept and is told which device it came from ("Phone via GHOST"). Guests can only see and cancel their own sends and can never send files from your disk. |
| **Tray app** | Closing the window keeps the link alive. Native notifications for join requests and arrivals. One instance at a time. |
| **Native touches on the host** | File and folder pickers, drop straight from Explorer, **Show in folder** for anything received. |
| **No file overwrites** | Name clashes become `report (1).pdf`. Windows-reserved and illegal names are sanitised. |
| **Two themes, each light and dark** | Waybill and Plain, with a System / Light / Dark button. Chosen per browser, remembered, and available on the join page too. |

## Themes

<div align="center">
<img src="docs/img/themes.gif" alt="Cycling through Waybill and Plain, each in light and dark" width="880">
</div>

One semantic token set (`web/style.css`) re-pointed per `data-theme` and `data-mode`, so each theme is a complete design, not a colour swap. The mode button cycles System, Light and Dark.

<table>
<tr>
<td width="50%" align="center"><b>Waybill, light</b><br>A carbon-copy consignment note. One ultramarine ink, canary second sheet, rubber stamps for state.<br><br><img src="docs/img/theme-waybill-light.png" alt="Waybill light"></td>
<td width="50%" align="center"><b>Waybill, dark</b><br>The same note at night. The canary becomes the action colour.<br><br><img src="docs/img/theme-waybill-dark.png" alt="Waybill dark"></td>
</tr>
<tr>
<td width="50%" align="center"><b>Plain, light</b><br>Neutral utility: white cards, one blue, system fonts. No opinions.<br><br><img src="docs/img/theme-plain-light.png" alt="Plain light"></td>
<td width="50%" align="center"><b>Plain, dark</b><br>The same, on near-black with a softer blue.<br><br><img src="docs/img/theme-plain-dark.png" alt="Plain dark"></td>
</tr>
</table>

The first visit follows your system's light or dark preference.

### Nearby devices

<div align="center">
<img src="docs/img/nearby-waybill-light.png" width="880" alt="An incoming offer with a countdown, and the Nearby devices panel">
<br><br>
<img src="docs/img/nearby-plain-dark.png" width="880" alt="The same in Plain dark">
</div>

An incoming offer lists the sender, file count, size and names, with Accept and Decline and a 60 second countdown. Drag files from Explorer or Finder onto a device card to send; the card lights up when you hover.

### On a phone

<div align="center">
<img src="docs/img/mobile-join.png" width="23%" alt="The join page on a phone">
<img src="docs/img/mobile-host.png" width="23%" alt="Host view on a phone, Waybill">
<img src="docs/img/mobile-plain-dark.png" width="23%" alt="Host view on a phone, Plain dark">
</div>

Under 860 px the two sheets collapse into a **Send / Arrivals** tab switch, with an unread badge on Arrivals.

## Download

<div align="center">

<a href="https://github.com/raj742133/sendit/releases/latest/download/SendIt.exe"><img src="docs/img/download.svg" width="400" alt="Download SendIt.exe for Windows"></a>

</div>

**Windows:** one file, about 7 MB. Double-click it and it runs. Allow it through the firewall on private networks if Windows asks. It is not code-signed, so SmartScreen may say "unknown publisher": choose **More info**, then **Run anyway**. Next time, the app tells you when a newer version is out and can update itself.

<a id="macos"></a>

**macOS (10.15 or newer):** there is no prebuilt dmg yet. A dmg cannot be built on Windows, and the GitHub Actions workflow that builds one (`.github/workflows/macos.yml`) is ready but could not run: GitHub refused to start the job because the account has a billing issue. Once that is sorted, run it from the Actions tab (or push a tag) and it attaches `SendIt.dmg` to the release. Until then, on a Mac with [Rust](https://rustup.rs) and Node installed:

```bash
git clone https://github.com/raj742133/sendit && cd sendit && npm ci
npx tauri build --target universal-apple-darwin --bundles dmg   # dmg ends up in src-tauri/target/universal-apple-darwin/release/bundle/dmg/
```

It is ad-hoc signed, not notarized, so the first launch needs right-click, Open. None of the macOS side has been run on a Mac yet. If you build one, `node scripts/archive-build.mjs macos path/to/SendIt.dmg` files it under `builds/macos/`.

**Older versions:** every build is kept in [`builds/`](builds/README.md), sorted by platform and version (`builds/windows/v1.0.0/`, `builds/windows/v1.1.0/`, and `builds/macos/` for Mac builds), each with a SHA-256 checksum.

The other laptop only needs a browser for the private link. For Nearby devices, both ends run SendIt (or LocalSend).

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
| Updates | The desktop app checks GitHub Releases (one HTTPS request, no personal data, on start and every 6 hours) and shows a banner when a newer version exists. **Update now** downloads the release asset from this repo only, checks it against the published `.sha256` file and an Ed25519 signature (`.sig`) made with the author's private key, which stays off GitHub, so a hijacked GitHub account alone cannot push an update. It then replaces itself and restarts (Windows) or opens the dmg (macOS). It never installs anything it cannot verify, and the host has to press the button. A release without a `.sig` (for example a dmg built by CI) is only linked, not installed. To publish: build, run `node scripts/sign-release.mjs sign SendIt.exe <version>`, and upload the exe, `.sha256` and `.sig`. |
| Firewall | The installer's rule only admits `LocalSubnet`. |
| Nearby: accept first | Every incoming offer waits for the host to press **Accept**. Nothing is written before that, tokens are per file and single use, the sender's address must match, requests from web pages (an `Origin` header) are refused, and spam is limited (4 pending offers, 8 per minute per address). |
| Nearby: trusted devices | A signing key per install (`pair.key`). Each offer is signed over the time, the receiver's key and a hash of the offer, accepted once, within a minute, and only over HTTPS. Compare the code before trusting. Forget a device from the **Your code** line. |
| Nearby: opt out | **Visible to nearby devices** off stops announcing and stops answering. Files from nearby devices are never shown to browser guests. |

**Known limits.** Nearby transfers between SendIt and other devices that announce HTTPS are encrypted: each install keeps one self-signed certificate, and a sender only talks to the certificate the device announced. A device that announces plain HTTP is shown as "not encrypted" on its card. The first announcement on the network is not authenticated, and a receiver cannot tell who a sender really is (LocalSend senders show no certificate), so every offer still needs your Accept and there is no auto-accept. The private-link page for browsers is plain HTTP, so anyone sniffing your Wi-Fi could read it; that is fine at home and not fine on public Wi-Fi. An optional **PIN** (nearby panel) makes senders type a code before you even see their offer; wrong guesses are limited to 5 a minute. Zip downloads use the classic zip format, so a single folder download is capped at 4 GB. Uploads from a browser page resume by themselves after a dropped connection (the server keeps what arrived and the page sends the rest); single-file downloads resume through the browser. Zip downloads and transfers to nearby devices (LocalSend has no resume) start over.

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
scripts/e2e-nearby.mjs   23 checks: two servers find each other and exchange files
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
node scripts/e2e-nearby.mjs                       # 23 nearby-device checks
```

Copy the built `SendIt.exe` into `dist\` if you want to use `Install.cmd`.

To keep a build next to the earlier ones, bump the version in `package.json` and `src-tauri/tauri.conf.json`, then run `npm run archive -- windows dist/SendIt.exe` (or `-- macos <file>`). It files the build under `builds/<platform>/v<version>/`, writes its checksum and refreshes `builds/README.md`. Existing versions are never overwritten.

`npx tauri build --bundles nsis` also produces a conventional NSIS installer (with the firewall hooks in `src-tauri/installer-hooks.nsh`). It downloads the NSIS toolchain from GitHub on first run, which some antivirus products block, which is why `Install.cmd` exists.

### Regenerating the pictures

`npm run media` starts a throwaway room with demo devices, drives headless Edge or Chrome over the DevTools protocol, and rebuilds everything in `docs/img/`. It needs Python with Pillow for the GIFs.

## Status

Built and tested on one Windows machine: the server, the web UI in a browser, and the desktop app starting and serving. 37 end-to-end checks cover joins, approval, streamed uploads, resumed uploads, downloads, zips, folders, notes and the security rules; 120 more run three SendIt servers that discover each other over multicast and exchange files, text, the clipboard, history, the auto-send folder, trusted devices, a PIN, HTTPS and a transfer that breaks half way and resumes, sending to several devices, pausing a send, the received history and notification settings; 13 cover signed updates. **Not yet tested:** two physical devices on Wi-Fi, a real LocalSend app on the other end, the firewall rule on a clean machine, and anything on macOS or Linux (there is no Linux build).

## About

Made by [raj742133](https://github.com/raj742133). The app links here too (footer and tray menu). The nearby protocol follows [LocalSend](https://github.com/localsend/localsend)'s open v2 spec; SendIt shares no code with it.

## Credits

Fonts (self-hosted, so it works offline): [Barlow Condensed](https://fonts.google.com/specimen/Barlow+Condensed), [Barlow Semi Condensed](https://fonts.google.com/specimen/Barlow+Semi+Condensed), [Courier Prime](https://fonts.google.com/specimen/Courier+Prime) and [JetBrains Mono](https://www.jetbrains.com/lp/mono/), all under the SIL Open Font License.
