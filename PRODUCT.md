# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Stack

Delegated: Rust. A Tauri 2 shell (Windows exe and NSIS installer, macOS dmg built in CI, tray, notifications, native pickers) around an axum HTTP server in the same process; the UI is plain static HTML/CSS/JS embedded in the binary and served to any browser on the same Wi-Fi. Two user-selectable themes (waybill, plain), each in light and dark. Nearby devices use the LocalSend v2 protocol (UDP multicast discovery plus HTTP), so SendIt and LocalSend apps can exchange files; every incoming transfer needs the host's Accept.

## Users

One person moving files between their own laptops (and occasionally a phone) on the same home/office Wi-Fi. Host is a Windows laptop running the installed app; the other laptop only opens a link in a browser. Not a team, not the internet.

## Product Purpose

Run the app, get a private link, open it on the other laptop, drag files either way. No accounts, no cloud, no cable. Success: first transfer within 30 seconds of opening the app, nothing leaves the local network.

## Positioning

Local-only and approval-gated: files travel laptop to laptop over the Wi-Fi, a long secret link plus a host-side "let this device in" step guards the room. No upload to anyone's server.

## Operating Context

Windows 11 host (installed app, tray, firewall prompt on first run). Guest is a browser on another Windows laptop (maybe Mac/phone later). Plain HTTP on the LAN. Files received are saved to a folder on the host (default Downloads\SendIt). Large files (GBs) must stream, not buffer.

## Capabilities and Constraints

- Secret link on the LAN, per-session token; new devices need host approval.
- Drag and drop files and whole folders, both directions, with progress.
- Quick text/clipboard snippets.
- QR code of the link for phones.
- Streaming uploads/downloads; no size limit beyond disk.
- Windows installer with logo, Start Menu entry, firewall rule.
- Open decision: no HTTPS (self-signed certs warn); stated honestly in the app.

## Brand Commitments

Name: SendIt. Needs an original logo (app icon + installer icon).

## Evidence on Hand

None: no existing UI, assets, or users. Nothing to fabricate (no testimonials/benchmarks).

## Product Principles

1. The link is the product: getting it onto the other laptop must be the easiest thing in the app.
2. Local and honest: say plainly what is and isn't protected.
3. Both directions are equal: sending and receiving are the same gesture.
4. Never lose a transfer silently: progress, errors, and where files landed are always visible.

## Accessibility & Inclusion

Keyboard-operable (file picker, approve/deny), visible focus, respects reduced motion, readable contrast.
