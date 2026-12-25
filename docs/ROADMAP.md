# Roadmap

## Before a first release
- Use it daily on real phones. Tested on an emulator and on one Xiaomi (Android 17, HyperOS,
  phone as hotspot): battery use, long sleep and other manufacturers are still open.
- Guide people through the extra switches of manufacturers other than Xiaomi.
- Move real calls between real phones and computers, and see how each manufacturer behaves.
- Try the messaging apps people use, WhatsApp first, with real accounts.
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
- Thumbnails and search while looking through another device's folders.
- Phone volume keys for the volume of other devices work on HyperOS (Android 17), but not on
  Google's Android 14, which wants a media route for that.

## Later
- Use phone apps on the computer (screen mirroring with input).
- HarmonyOS: ArkTS interface over the core through N-API.
- Reach devices outside the home network, with an encrypted relay or a VPN.
