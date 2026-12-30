# A wireless display, the simple way

Two small Python programs that make a Linux computer a wireless display. A Samsung phone shows
DeX there without a cable, other phones their screen, with sound, and the mouse and the keyboard
of the computer work on it. The phone needs nothing installed, and Wunoo is not needed either.

    sudo python3 -I tools/wireless-display/display.py

Then choose "Wunoo" on the phone: on a Samsung swipe down, hold "DeX" and pick the wireless one;
on others look for Cast, Smart View or Wireless display. The computer asks whether that phone
may show itself. Closing the window ends it, and puts back all that was changed.

In the window, F11 fills the screen, and F9 changes between two ways to use the mouse: the quick
one, whose pointer is drawn here at once, and the mouse of the phone, which knows more shapes but
comes with the picture.

## What it needs

- Wi-Fi that can link directly (Wi-Fi Direct), run by NetworkManager with wpa_supplicant, as on
  Ubuntu, Debian and Fedora. The computer stays in its own Wi-Fi meanwhile.
- Python 3.9 or newer, FFmpeg and SDL2: `sudo apt install ffmpeg libsdl2-2.0-0`

## If it does not work

- The phone does not find it: turn the Wi-Fi of the phone off and on. If that does not help,
  start it once with `--fresh`, which restarts the Wi-Fi of the computer.
- Films stay black: they are copy-protected, and apps show those only on displays that are
  licensed for it. This one is not, and does not pretend to be.

It was tried with a Galaxy S21 Ultra (One UI 6.1) on Ubuntu 24.04. `display.py` makes the link and
needs root for it; `view.py` shows the picture and runs as you.
