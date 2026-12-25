# Roadmap

## Before a first release
- Use it daily on real phones. Tested on an emulator and on one Xiaomi (Android 17, HyperOS,
  phone as hotspot): battery use, long sleep and other manufacturers are still open.
- Guide people through the extra switches of manufacturers other than Xiaomi.
- Move real calls between real phones and computers, and see how each manufacturer behaves. A
  WhatsApp call on a Xiaomi works, with sound both ways; a call of the phone itself is still to do.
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
- The cover across the whole media card in the notification shade, as the home screen widget has
  it. Not possible as of 2026-12-25: the system draws that card, white and with a small picture on
  HyperOS, and an app gives it only the title, the cover, the progress and the buttons. A
  notification of our own would not do either, as since Android 12 they no longer get the full
  area. Look again when Android or HyperOS offers more.
- Smooth transitions, on the computer and the phone. Motion says what happened: what moves to
  another device leaves towards it and arrives there, the call bar grows into the large call and
  back, messages slide into place, a new cover fades in with its colours, pages follow each other.
  Quick, never in the way of the next click, and off for those who turn animations off.
- Sharper covers from Edge, which gives them at only 150x83.
- Phone volume keys for the volume of other devices work on HyperOS (Android 17), but not on
  Google's Android 14, which wants a media route for that.

## Later
- Use phone apps on the computer (screen mirroring with input).
- HarmonyOS: ArkTS interface over the core through N-API.
- Reach devices outside the home network, with an encrypted relay or a VPN.
