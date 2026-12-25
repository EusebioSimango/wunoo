# Roadmap

## Before a first release
- Use it daily on real phones. Tested on an emulator and on one Xiaomi (Android 17, HyperOS,
  phone as hotspot): battery use, long sleep and other manufacturers are still open.
- Guide people through the extra switches of manufacturers other than Xiaomi.
- Move real calls between real phones and computers, and see how each manufacturer behaves.
- Try the messaging apps people use, WhatsApp first, with real accounts.
- Get past Play Protect: it blocks the APK when it is opened from a browser, chat or file manager,
  most likely because Wunoo reads notifications. Installing over USB is the way for testing; for
  everybody else it takes the Play Store, or at least a verified developer account, which Google
  requires in some countries since September 2026 and plans to require everywhere in 2027.
- Name, signing keys, more packages (rpm, Flatpak), Play Store listing. Google reviews
  call log and SMS permissions strictly; a store version may have to leave those out.
- An outside review of pairing and transport.

## Next
- Phone to phone on two real phones.
- Calls from phone to phone. Android gives apps no way to the sound; forwarding by the carrier
  works but may cost money, so it has to be a clear choice.
- Wayland: pointer and keyboard through the remote desktop portal.
- Windows and macOS: the core and window are portable; media, notifications, clipboard and
  input each need a platform module next to `src/linux`.
- iOS app: Swift interface over the same core. Share sheet, files, clipboard, handoff.
- The cover of the video or song across the whole media card in the notification shade and the
  control centre, with the title and the buttons on top of it, instead of a small square. On
  HyperOS the system draws that card from what Wunoo gives it (white, with a small picture), so
  it takes a notification of our own. Looked into on 2026-12-25: Android lets an app give the
  title, the cover, the progress and the buttons, not the layout, and nothing published says that
  HyperOS offers more. Still to try on the phone: whether our own can stand in for the system's
  card in the shade without losing the one in the control centre and on the lock screen, which
  Android makes from the same notification, and without showing two.
  Edge gives covers of only 150x83, so a sharper one is needed as well.
- Previews of videos and documents that are on a computer; pictures have them, and so do
  photos, videos and songs on a phone.
- Phone volume keys for the volume of other devices work on HyperOS (Android 17), but not on
  Google's Android 14, which wants a media route for that.

## Later
- Use phone apps on the computer (screen mirroring with input).
- HarmonyOS: ArkTS interface over the core through N-API.
- Reach devices outside the home network, with an encrypted relay or a VPN.
