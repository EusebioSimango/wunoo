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
| `pictures` | Lets each cover, face or sign of a program go over once, however often it is part of a message. |
| `transfer` | A stream per file, checked with BLAKE3, resumed from what is on disk. The sender keeps its queue in `sending.json` and the receiver notes what arrived under `arriving/`, so either may restart. Files handed over as open descriptors (Android) cannot be opened again and are not kept. |
| `handoff` | Turns "this player, this title" into a link others can open at a position. |

## One group

Devices are paired once. When two pair, each tells its other devices who joined, and they
trust the newcomer because a device they trust vouches for it. Removing a device removes it
everywhere. For each device the latest news wins, so it does not matter in which order
devices hear it, or that some were away. A device that was introduced but does not know
us is tried for a day, then dropped.

This means every device in the group can add another one. Remove a lost device from any of
the others; those that are off hear of it when they return.

## What plays elsewhere

Each device tells the others what it plays, whenever that changes. On Android a media session
stands for each other device, which is what puts it in the control centre; on Linux an MPRIS
player does the same for the sound menu. Wunoo skips its own players, and those of KDE
Connect, when it looks for what plays here, or devices would echo each other.

On a slow link a cover takes seconds, so it does not hold up the news. The message says which
cover it is, and a device that has not seen it yet asks for it, on a stream that gives way to
everything else. The app waits a moment for it, which is enough on Wi-Fi. If it takes longer, the
app hears the news without it, and once more when it is there. The same goes for the pictures in
notifications, of callers and contacts, and for the latest photos. Nothing of this is written to
disk: up to 12 MB are kept while Wunoo runs, those that were needed last.

## A call when the network drops
The sound of a moved call travels by Bluetooth, everything else over the network. If a phone
goes out of reach while its call is talked through a computer, the computer leaves the sound
alone. When the phone is back it says whether the call goes on, as it does to every device that
connects during one; if it does not, the computer lets go of the hands-free connection.

## Looking through folders
`FolderAsk {path}` asks what is in a folder; `Folder {path, allowed, entries, error}` answers,
folders first. Paths are relative to what the asked device shares, separated by `/`; empty is
the top. `FileWant {path}` asks for a file or folder, which then comes as an ordinary transfer.

Only `folders.rs` turns such a path into a real one. It refuses `..`, absolute paths, anything
hidden and links that lead outside. A phone shares its storage if the user allows "All files";
a computer shares the one folder its user chose, by default none.

## What can be done with a device from the others
Each device says what there is (`Abilities`): a computer can be locked, sent to sleep and turned
off; a phone has its light and, where Wunoo may act on it, can be locked. The others show each
thing by the name and the sign that came with it, so something new also works from devices that
have never heard of it. `Do {id}` asks for it.

Before some of it they ask once more (`sure`). Other things are only for the owner (`prove`): a
phone wants the finger or its code before it asks a computer to unlock. Computers cannot ask for
that and do not offer it. Even then a computer unlocks only if someone turned that on in its own
settings; it is off until then.

A computer also offers the programs that its user chose for that, or commands of their own. Only
the name and the picture of those go over the network, never what is run. `programs.rs` reads the
menu of the desktop for this.

A computer does not lock itself while its screen is seen elsewhere, as whoever looks from there
does not move its pointer.

## The screen of a computer with Wayland

There no program sees more than its own windows, or touches others. The desktop itself gives its
picture away, moves the pointer and presses keys for those that somebody at the computer has allowed
to, through `xdg-desktop-portal` (`linux/portal.rs`). Its question comes after that of Wunoo, and only
the first time: what the desktop hands out for the next time is kept in `allowed.json`, which only
the user can read. GNOME asks with a switch for "remote interaction" that is off at first. If it stays
off, the other device sees the screen, is told why it cannot use it, and the desktop asks again the
next time. A phone that is a touchpad needs pointer and keyboard without a picture; the desktop is
asked for those when it is used, and they are given back a minute after the last touch.

The pictures come through PipeWire (`linux/screen/cast.rs`), if possible as they lie in the graphics
card, with the pointer beside them and not in them, as on X11.

The desktop only presses keys that the keyboard has. So a letter with an accent that is made of two
strokes there is made of two strokes here as well (`linux/letters.rs`). What the keyboard cannot make at
all, such as 😀, is pasted with Shift and Insert: the clipboard is lent for that (`linux/loan.rs`) and has
its own content back a second later. A window that owns the clipboard is told when somebody fetches the
text, so that the next letter never comes too early. Desktops other than GNOME take no notice of such a
window, but let a program set the clipboard in a way of their own. It does not tell when, so it waits
a moment there. Nobody has tried that yet.

## The latest photos

A device asks once and is told about new pictures until it disconnects. What travels is a
small square of each of the last 18; the picture itself only when somebody opens it, as an
ordinary transfer. It needs its own permission on the phone, and works with "Select photos"
on Android 14 and later, which then shows only those.

## Moving a call

To a phone, a computer can be a Bluetooth hands-free unit, like a car. When one connects
during a call, Android sends the call's sound there, and takes it back when it leaves. Wunoo
connects and disconnects that one profile through BlueZ, and PipeWire carries the sound. The
messages between devices say only where the sound is and who should fetch it.

A phone also says whether its Bluetooth is on, or everyone would learn that only from a call
that does not come. No app may turn it on. So a computer that should fetch a call from a phone
where it is off sends `BluetoothAsk`, the phone opens its settings where the switch is, and the
call moves as soon as the phone says that it is on.

Wunoo disconnects the profile after the call, or the next one would go to the computer
without anyone asking. A phone may still connect by itself, as it does to a headset; how
often that happens in practice is not known yet.

## How a handoff works

1. The source finds the link: from the player or the browser extension if they give one,
   otherwise by searching YouTube for title, artist and duration. A result is used only if
   those agree. For apps Wunoo does not know, the duration must match as well.
2. The receiver opens it, with the position in the link if the site supports it. If not
   (Spotify), it seeks once the right title shows up in the media session.
3. The receiver confirms, and only then does the source pause.

To move something between two *other* devices, the one in your hand asks the first for the
handoff, hands it to the second, and passes the confirmation back. So it works even
before those two have found each other.

The search sends the title of what is playing to YouTube, only when you press Continue and
only if the app gave no link. Nothing else leaves the local network.

### What one sees of it

What goes from one device to another is seen to go there: the cover, or a tile for files, leaves its
card, flies to the card of the other device and lands beside its name. There it waits, in the
place of the device's icon, until that device says that it plays; then the card's cover grows out
of it. If nothing comes of it, it flies back, from halfway too. An app that a phone opens for it
opens out of the cover. The movement never holds anything up: it is told of each step
(`Crossing`) and shows it, on the phone in `Flight.kt`, on the computer in `flights.rs` and
`air.slint`. Those who turned animations off get none.

### Dots that went missing

On a Tiger Lake with Mesa 25.2, icons had holes in one of three starts, and outlines had gaps. What
is drawn into a texture that Intel's driver keeps compressed does not always come back whole. So
Wunoo asks the driver not to compress for it (`INTEL_DEBUG=noccs`, in `driver.rs`), and starts other
programs without that. To see it for yourself, set `INTEL_DEBUG` to something else.

## Messages, including WhatsApp

Messages come from the phone's notifications. A reply is handed back to the app's own
Reply action, so WhatsApp itself sends it. No second login, and nothing that breaks an
app's terms. The cost: only what appeared in a notification is known. There is no older
history, media arrive as the text of the notification, and archived or silenced chats that
notify nobody stay invisible. "Open WhatsApp Web" covers the rest.

Unofficial WhatsApp Web libraries would give full history. They break WhatsApp's terms and
accounts get banned for it, so Wunoo does not use them.

## What comes in on a computer

Programs tell the desktop over the session bus what to show. That bus lets programs of the same
user listen in, and Wunoo does so (`linux/news.rs`), but only while a phone wants to know: it has
to be turned on there, and can be turned off on the computer. What it hears is told only while
nobody is at the computer, because otherwise it would be said twice: the screen is locked, or
nothing was touched for two minutes. As soon as somebody is back, the phone takes it all away
again. What is clicked away on one side is gone on the other. How loud it is, how far a download
has got and what a program marks as passing is left out. Nothing of it is kept.

Phones have told their notifications to computers all along; other phones hear of them the same
way if they ask. If both have the same app and it says the same on both, the second one stays
silent. An answer only counts as sent once the phone that has to send it says so. Until then the
notification says that it is on its way, or that it was not sent, and offers to send it again.

## Platform limits that no app can remove

- **Android:** an app in the background cannot read the clipboard, hence the quick settings
  tile. Opening things without a tap needs "Display over other apps".
- **Calls:** Android gives the sound of a call only to the system and to Bluetooth. So it can
  move to a computer in Bluetooth range, but not over Wi-Fi, and not to another phone:
  Android phones do not act as hands-free units.
- **Volume keys:** the media session of another device takes them, but recent Android versions
  pass them on only to apps that also act as an audio route. Hence the slider on the card.
- **Wayland:** the desktop has to be asked for its screen and its pointer, see above. Not every one
  has an answer: those without the "remote desktop" portal can only be seen.
- **iOS:** no app may read other apps' notifications or control calls, and background time
  is short. Handoff through sharing, files and clipboard will be possible.
