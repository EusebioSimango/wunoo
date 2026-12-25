# Roadmap

## Before a first release
- Use it daily on real phones. Tested on an emulator and on one Xiaomi (Android 17, HyperOS,
  phone as hotspot): battery use, long sleep and other manufacturers are still open.
- Guide people through the extra switches some manufacturers add, such as Autostart.
- Try the messaging apps people use, WhatsApp first, with real accounts.
- Name, signing keys, packages (deb, rpm, Flatpak), Play Store listing. Google reviews
  call log and SMS permissions strictly; a store version may have to leave those out.
- An outside review of pairing and transport.

## Next
- Phone to phone on two real phones, including calls: answer on phone B what rings on phone A.
- Wayland: pointer and keyboard through the remote desktop portal.
- Windows and macOS: the core and window are portable; media, notifications, clipboard and
  input each need a platform module next to `src/linux`.
- iOS app: Swift interface over the same core. Share sheet, files, clipboard, handoff.
- Browse the phone's files and photos from the computer.
- Call audio on the computer, through Bluetooth hands-free.

## Later
- Use phone apps on the computer (screen mirroring with input).
- HarmonyOS: ArkTS interface over the core through N-API.
- Reach devices outside the home network, with an encrypted relay or a VPN.
