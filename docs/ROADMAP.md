# Roadmap

## Before a first release
- Use it daily on real phones. Tested on an emulator and on one Xiaomi (Android 17, HyperOS,
  phone as hotspot): battery use, long sleep and other manufacturers are still open.
- How warm phones get. On the Xiaomi, three minutes of lending the camera while it charged and was
  the hotspot were enough for HyperOS to switch the hotspot off. Since then a warm phone does less,
  see `Heat.kt`; whether that is enough for a call of an hour is still to be tried.
- The switches with which many makers stop apps in the background: Wunoo now notices when it was stopped, and opens the
  place where the switch is on phones of Tecno, Infinix, itel, Oppo, Realme, OnePlus, Vivo and Huawei, or else what
  Android says about the app. To be tried on real ones, as no maker documents where it is.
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

## Now: screens and cameras
In this order, each useful alone. Nothing starts without a yes on the device that is shown, and it
says all the time that it is being shown.
1. Done: see the screen of any device on any other, live, encrypted like the rest, and hear it.
   Some apps on Android let no other app hear them; they stay audible on the phone. Under Wayland it
   is tried with GNOME 46; KDE Plasma and others are still to be tried.
2. Done: share it in a call. In a call in an app on the phone, the computer's card for it has a
   button that opens its screen there, and from there one gets back into the call to share it. In
   a call in the browser of the computer, the phone's window is what is shared. To be tried in a
   real call of WhatsApp.
3. Done: the camera and the microphone of the phone as those of the computer, for calls in the
   browser, Meet or Zoom. On Linux the camera goes through v4l2loopback, which needs an administrator
   once, and the microphone through PipeWire, which needs nobody. On Windows 11 the camera is one like any
   other, and was tried on GitHub's computers only. To be tried in a real call. Still to come: the
   microphone on Windows, which takes a driver, and both on a Mac.
4. Done: use the shown device with mouse, keyboard and touch. A phone allows that once, in
   Android's settings for accessibility. To be tried on a real phone. Files dropped on its window
   are sent to it. Still to come: two fingers on a touchpad with Wayland.

The camera of a computer can be seen on the other devices since then, and used by the programs of another
computer. Its microphone can be heard with it. Still to come: the microphone of a computer for
the programs of others.

The camera of the computer inside WhatsApp on the phone is not something an
ordinary app can offer: a virtual camera takes permissions of the system. Its picture can be shared
as a screen instead, as in 2.

5. Done: a computer as a wireless display for phones without Wunoo, for DeX above all. Tried with one Samsung
   and one computer. Still to come: other phones, and Fedora with its own firewall.

6. Now: DeX on Windows. Windows is the display and gives its picture and sound to Wunoo, which gives mouse and
   keyboard back to the phone. All of it was tried with one Samsung and one Windows 11 in the small program in
   [tools/wireless-display-windows](../tools/wireless-display-windows), and is in the app now, where it is still
   to be tried.

## The app for Windows
Its first version has what `README.md` says. What it does not have is in `src/windows/later.rs`. In this order:
1. Done: showing the screen of the computer, hearing it, and using it from another device. To be tried on
   computers with different graphics chips, and with several monitors.
2. Copied files, the bin and dragging to the edge of the screen are there. What comes in on the computer for
   the phone is not: Windows shows the messages of other programs only to apps that have a package.
3. One mouse for several computers and the folders of other devices in the Explorer are there, and to be
   tried with real ones, as are the phone as camera, and Bluetooth where there is no network. Then the
   microphone of the phone.
4. Talking on the computer in a call is there. To be tried with real phones and on different versions of
   Windows: nothing official says how far it lets other programs do that.

The installer needs a certificate, or Windows warns everybody who opens it.

## Next
- Phone to phone on two real phones.
- One sound on several devices at the same moment: to be heard in a real room, with a real phone, and with headphones. Phones,
  and Macs before 14.2, are silent themselves while others play for them; all other computers join in.
- How far a file is, in the status bar of phones with Android 16 and later: to be seen on a real one, as
  on HyperOS in its island.
- Calls on another phone go through a computer with Linux that is near the first one. To be tried with two
  real phones: how long the voices take, and whether there is an echo. Without such a computer only the
  carrier can forward a call, which may cost money, so it would have to be a clear choice.
- The same through a computer with Windows. It gives nobody the sound of the call, so it would have to
  play it on a loudspeaker that does not exist, which takes a driver.
- Copies within the folders of another device are made there, if a computer with Linux or a phone asks for them. From
  the Explorer they go through this computer, there and back.
- The folders of other devices in KDE's file manager, where nobody has tried them yet.
- Wayland on desktops other than GNOME, where nobody has tried it yet: the clipboard while no window of
  Wunoo is in front, characters that the keyboard does not have, and the mouse that goes over from there.
- With Wayland, other windows can cover the one that says who sees this screen. So the window of Wunoo says it as well.
  Other desktops than GNOME may let it stay on top.
- Emoji on a computer with Linux and no graphics chip: its font has only small pictures of them, which are not drawn there,
  so a message that is nothing but one looks empty.
- A second monitor on a phone, a tablet or another computer: done for GNOME on Wayland, tried with an emulated phone in a
  desktop without real monitors. To be tried with real ones. Windows takes a driver for it, X11 has no way to
  make a monitor that every graphics chip knows, and a Mac only one that Apple does not describe.
- macOS: a first app is there, and to be tried on real Macs. Then its video through the chip instead of
  the processor, Macs with Intel, dragging, pasting files of other
  devices in the Finder, calls, and the phone as camera. It is not signed, which costs a yearly fee.
- iOS: a first app is there, tried only in the simulator. To be tried on real iPhones and iPads, which takes somebody
  who signs it with their own account. Then: showing its screen to others (iOS lets an app do that with an extension), its
  camera and microphone for computers, messages and calls of other phones, a widget, and Siri.
- The cover across the whole media card in the notification shade, as the home screen widget has
  it. Not possible as of 2026-12-25: the system draws that card, white and with a small picture on
  HyperOS, and an app gives it only the title, the cover, the progress and the buttons. A
  notification of our own would not do either, as since Android 12 they no longer get the full
  area. Look again when Android or HyperOS offers more.
- Sharper covers from Edge, which gives them at only 150x83.
- Phone volume keys for the volume of other devices work on HyperOS (Android 17), but not on
  Google's Android 14, which wants a media route for that.

## Later
- HarmonyOS: the app in `apps/harmony` is a first one. To come: showing its own screen and camera.
- Reach devices outside the home network, with an encrypted relay or a VPN.
- Without a common network large files take long by Bluetooth. One device could open a network of its
  own for them, and hand the way into it to the other one by Bluetooth.
- Two phones that are near each other but not paired by Bluetooth, through Bluetooth Low Energy.
