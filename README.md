# Twin

Your phone and your computer as one. Start a video on one and continue on the other at
the same second, send files, answer messages and calls, share the clipboard. Everything
goes directly between your own devices, encrypted, with no account and no server.

"Twin" is a working name.

## What it does

| | |
|---|---|
| **Continue there / here** | Moves what is playing, with its position. The first device pauses only once the second has opened it. |
| **Files** | From the app, drag and drop, the file manager, or Share on the phone. Resumes after a lost connection and waits for a device that is away. |
| **Messages** | WhatsApp, SMS, Telegram, Signal and any other app whose notifications have a Reply button. Tested with SMS and a stand-in chat app so far; real WhatsApp accounts are next. |
| **Calls** | See who is calling, answer, silence, hang up, dial, search contacts. Music on the computer pauses. |
| **Clipboard, touchpad, keyboard, find my phone** | |

## Status

| Platform | |
|---|---|
| Android 11+ | Works |
| Linux, X11 | Works |
| Linux, Wayland | Works, except controlling the pointer; background clipboard depends on the desktop |
| Computer to computer | Works between Linux machines |
| Browsers | Extension for Chrome, Edge, Brave and Firefox. Optional: gives exact links and positions |
| iOS, Windows, macOS, HarmonyOS | Not started. See [docs/ROADMAP.md](docs/ROADMAP.md) |

## Try it

Computer:

    cargo run --release -p twin-desktop      # opens the window with the pairing code
    target/release/twin install              # menu entry, autostart, file manager, browser link

Phone (needs the Android SDK and NDK):

    rustup target add aarch64-linux-android x86_64-linux-android
    cd apps/android && ./gradlew :app:installDebug     # JDK 17 or 21

Then open Twin on both and scan the code. On the phone, Settings lists each permission
with what it is for; all of them are optional.

Android blocks notification access for apps installed from a file. If the switch is
greyed out: phone Settings, Apps, Twin, the three-dot menu, "Allow restricted settings".

Browser extension: open `chrome://extensions`, turn on developer mode, "Load unpacked",
choose `apps/browser-extension`.

A firewall on the computer is normally fine: while the pairing code is shown, and later to
reconnect, the computer calls the phone. If pairing still fails, or reconnecting is slow,
allow it: `sudo ufw allow 47474/udp`.

On Xiaomi phones also turn on Autostart for Twin (Settings, Apps, Permissions), or the
system stops it in the background.

## Command line

The window is not needed; `twin --headless` runs without one.

    twin status                     twin send photo.jpg folder/
    twin continue                   twin take
    twin open https://example.com   twin reply "<chat>" "On my way"
    twin call 600111222             twin ring

## Layout

    crates/twin-core       identity, encryption, discovery, transfers, handoff (Rust, all platforms)
    crates/twin-desktop    desktop app and command line (Rust, Slint)
    apps/android           Android app (Kotlin, Compose) on top of twin-core
    apps/browser-extension
    docs                   architecture, protocol, roadmap

Tests: `cargo test`. `cargo test -- --ignored` adds one that searches YouTube.

## Licences to know about

The interface font, Familjen Grotesk, is under the SIL Open Font Licence. Slint, used for
the desktop window, is free under the GPL or its royalty-free licence (which asks for
attribution), or commercial. Decide which before distributing.
