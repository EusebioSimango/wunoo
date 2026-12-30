# A test: DeX on Windows

A small program that finds out how a Windows computer can be a wireless display for a phone, such
as a Samsung with DeX, and be its mouse and keyboard. On Linux, Wunoo can do that already.

Windows is the display, and gives the picture and the sound to the program. What the mouse and the
keyboard do goes back to the phone, which sees a keyboard, a mouse and a pen as if they were
plugged in. That last part is not described by Microsoft, but it is the same from Windows 10
(1903) to 11 (26H1).

The program asks what you see, and writes what came of it to `wunoo-dex-test.txt`, next to it.
There are no names or addresses in that file, nor what you type, and nothing is sent anywhere.

If "Projecting to this PC" is on in the settings of Windows, Windows lets no program change how it
is a display. The test then opens these settings and asks to switch it off for the time of the test.

It needs Windows 10 (version 1903) or 11, and a Wi-Fi that can link directly (Wi-Fi Direct).
Nothing is installed.

Another way was tried as well: Windows only links the phone, and the program does the rest, as on
Linux. That does not work, as Windows lets no program say over Wi-Fi Direct that it is a display.

## To build it

    cargo build --release

`wunoo-dex-test --check` tries all that needs no phone. GitHub does that with each change, see
`.github/workflows/dex-on-windows.yml`.
