# Architecture

One Rust core does everything two devices must agree on. Each platform adds a native
interface and the parts only its operating system can provide.

    Android (Kotlin, Compose) ─┐
    iOS (Swift), later ────────┤ UniFFI ─┐
    HarmonyOS (ArkTS), later ──┘         ├─ wunoo-core
    Linux, Windows, macOS (Slint) ───────┘

**Why Rust and native, not Flutter or React Native.** Nearly everything here is about the
operating system: notification listeners, media sessions, call control, share sheets. A
cross-platform interface would still need all of that in native code. The core, which is
worth sharing, is shared.

## Core

| Module | |
|---|---|
| `identity`, `tls` | An Ed25519 key per device. The device id is the hash of its public key. TLS 1.3 checks both sides against the paired ids. |
| `discovery` | mDNS, last known addresses, and addresses in pairing links. |
| `net`, `node` | One QUIC connection per pair, kept alive and re-established. `Node` is the whole API: calls in, events out. |
| `pairing` | One-time link, or a six-digit code compared by eye. |
| `transfer` | A stream per file, checked with BLAKE3, resumed from what is on disk. |
| `handoff` | Turns "this player, this title" into a link others can open at a position. |

## How a handoff works

1. The source finds the link: from the player or the browser extension if they give one,
   otherwise by searching YouTube for title, artist and duration. A result is used only if
   those agree. For apps Wunoo does not know, the duration must match as well.
2. The receiver opens it, with the position in the link if the site supports it. If not
   (Spotify), it seeks once the right title shows up in the media session.
3. The receiver confirms, and only then does the source pause.

To move something between two *other* devices, the one in your hand asks the first for the
handoff, hands it to the second, and passes the confirmation back. So the two never need to
be paired with each other, and need nothing new in the protocol.

The search sends the title of what is playing to YouTube, only when you press Continue and
only if the app gave no link. Nothing else leaves the local network.

## Messages, including WhatsApp

Messages come from the phone's notifications. A reply is handed back to the app's own
Reply action, so WhatsApp itself sends it. No second login, and nothing that breaks an
app's terms. The cost: only what appeared in a notification is known. There is no older
history, media arrive as the text of the notification, and archived or silenced chats that
notify nobody stay invisible. "Open WhatsApp Web" covers the rest.

Unofficial WhatsApp Web libraries would give full history. They break WhatsApp's terms and
accounts get banned for it, so Wunoo does not use them.

## Platform limits that no app can remove

- **Android:** an app in the background cannot read the clipboard, hence the quick settings
  tile. Opening things without a tap needs "Display over other apps".
- **Calls:** the sound stays on the phone. Android gives call audio only to the system.
  Routing it to the computer means acting as a Bluetooth headset (see the roadmap).
- **Wayland:** pointer control needs the remote desktop portal, not implemented yet.
- **iOS:** no app may read other apps' notifications or control calls, and background time
  is short. Handoff through sharing, files and clipboard will be possible.
