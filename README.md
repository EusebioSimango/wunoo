# Wunoo

All your devices, working as one. No device is the main one: start a video here and
continue it there at the same second, send files, answer messages and calls, share the
clipboard. Everything goes directly between your own devices, encrypted, with no account
and no server.

Today that means Linux computers and Android phones, as many of each as you like. Other
systems are where it is going; see [the roadmap](docs/ROADMAP.md).

## What it does

| | |
|---|---|
| **All devices in one place** | Every device shows what it plays. Choose what to send, then where; with only one place to go, it just goes. |
| **Continue anywhere** | Moves what is playing, with its position, to or from this device, or between two others. The first device pauses only once the second has opened it. |
| **Files** | From the app, drag and drop, the file manager, or Share on the phone, where each device has its own button. Resumes after a lost connection and waits for a device that is away. |
| **Messages** | WhatsApp, SMS, Telegram, Signal and any other app whose notifications have a Reply button. Tested with SMS and a stand-in chat app so far; real WhatsApp accounts are next. |
| **Calls** | See who is calling, answer, silence, hang up, dial, search contacts. Music on the computer pauses. With several phones, choose which one calls. |
| **Clipboard, touchpad, keyboard, find my phone** | |

## Status

| Platform | |
|---|---|
| Android 11+ | Works |
| Linux, X11 | Works |
| Linux, Wayland | Works, except controlling the pointer; background clipboard depends on the desktop |
| Computer to computer | Works between Linux machines |
| Phone to phone | New; tried only between an emulator and test devices |
| Browsers | Extension for Chrome, Edge, Brave and Firefox. Optional: gives exact links and positions |
| iOS, Windows, macOS, HarmonyOS | Not started. See [docs/ROADMAP.md](docs/ROADMAP.md) |

## Try it

Computer:

    cargo run --release -p wunoo-desktop      # opens the window with the pairing code
    target/release/wunoo install              # menu entry, autostart, file manager, browser link

Phone (needs the Android SDK and NDK):

    rustup target add aarch64-linux-android x86_64-linux-android
    cd apps/android && ./gradlew :app:installDebug     # JDK 17 or 21

Then open Wunoo on both and scan the code. On the phone, Settings lists each permission
with what it is for; all of them are optional.

Android blocks notification access for apps installed from a file. If the switch is
greyed out: phone Settings, Apps, Wunoo, the three-dot menu, "Allow restricted settings".

Browser extension: open `chrome://extensions`, turn on developer mode, "Load unpacked",
choose `apps/browser-extension`.

A firewall on the computer is normally fine: while the pairing code is shown, and later to
reconnect, the computer calls the phone. If pairing still fails, or reconnecting is slow,
allow it: `sudo ufw allow 47474/udp`.

On Xiaomi phones also turn on Autostart for Wunoo (Settings, Apps, Permissions), or the
system stops it in the background.

## Command line

The window is not needed; `wunoo --headless` runs without one.

    wunoo status                     wunoo send photo.jpg folder/
    wunoo continue                   wunoo take
    wunoo open https://example.com   wunoo reply "<chat>" "On my way"
    wunoo call 600111222             wunoo ring

With several devices, say which: `wunoo send photo.jpg --to "Pixel 9"`,
`wunoo take --from "Pixel 9"`, `wunoo ring "Pixel 9"`. From one device to another:
`wunoo take --from "Pixel 9" --to "Work laptop"`.

## Layout

    crates/wunoo-core       identity, encryption, discovery, transfers, handoff (Rust, all platforms)
    crates/wunoo-desktop    desktop app and command line (Rust, Slint)
    apps/android           Android app (Kotlin, Compose) on top of wunoo-core
    apps/browser-extension
    docs                   architecture, protocol, roadmap

Tests: `cargo test`. `cargo test -- --ignored` adds one that searches YouTube.

## Licences to know about

The interface font, Familjen Grotesk, is under the SIL Open Font Licence. Slint, used for
the desktop window, is free under the GPL or its royalty-free licence (which asks for
attribution), or commercial. Decide which before distributing.
