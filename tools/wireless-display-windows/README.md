# A test: DeX on Windows

A small program that finds out how a Windows computer can be a wireless display for a phone, such
as a Samsung with DeX. On Linux, Wunoo can do that already. For Windows there are two ways, and
only a real computer with a real phone can tell which one works:

1. Windows is the display itself, and gives the picture and the sound to the program.
2. Windows only links the phone, and the program does the rest as Wunoo does on Linux.

It tries both, asks what you see, and writes what came of it to `wunoo-dex-test.txt`, next to the
program. There are no names or addresses in that file, and nothing is sent anywhere.

If "Projecting to this PC" is on in the settings of Windows, Windows lets no program change how it
is a display. The test then opens these settings and asks to switch it off for the time of the test.

It needs Windows 10 (version 1903) or 11, and a Wi-Fi that can link directly (Wi-Fi Direct).
Nothing is installed.

## To build it

    cargo build --release

`wunoo-dex-test --check check.ts` tries all that needs no phone: a pretended one, on the same
computer, shows a film. GitHub does that with each change, see `.github/workflows/dex-on-windows.yml`.
