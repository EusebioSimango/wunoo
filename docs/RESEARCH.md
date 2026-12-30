# What we found out

Wunoo is made in public, and so is what we learn on the way. Here is what we measured, how, and what came of
it. All of it is free to use. Whoever measures something else is welcome to say so in an issue.

Most of it is about one question: how can devices act as one over a poor link? Much of the world has
2.4 GHz Wi-Fi with many others on it, or a phone as its hotspot.

**How far this goes.** Most figures come from one computer with Linux and one or two phones with Android. They
say what is possible, and not what every device does. The figures are from the time of the change that is named
with them, and are not measured anew with each version.

## A screen over 1 Mbit/s

Usually an encoder is told how much a link carries, and decides by itself how good each picture gets. On a slow
link that goes wrong in a circle: a picture that comes late is all new, so it is larger, so the next one comes
later still.

In Wunoo the encoder does not decide that, wherever it lets itself be told. Whoever looks says how long each picture took. From that we learn how long
it takes for each picture and for each byte, and choose how coarse the next one is
([`grain.rs`](../crates/wunoo-desktop/src/film/grain.rs)). What moves is there soon, and what stands still gets
sharp, a few tiles at a time.

A phone that scrolls, seen on a computer, in pictures a second and how old they are when they are seen:

| Link | First step (`258c25c`) | Second step (`9ac78f8`) |
|---|---|---|
| as fast as it is | 55, 56 ms | 66, 47 ms |
| 5 Mbit/s | 42, 84 ms | 59, 60 ms |
| 2 Mbit/s | 24, 79 ms | 57, 59 ms |
| 1 Mbit/s | 9, 174 ms | 41, 61 ms |
| 0.5 Mbit/s | 5, 303 ms | 21, 73 ms |

Before both, it was 4 to 8 pictures a second that were 200 ms old, on a fast link. What made the second step:

- We look how far a page has moved before the next picture is made. So we know what the encoder can take from the
  last one.
- A page that is all new and does not fit is sent half as wide and half as high, and enlarged there. It can be read
  as well as a coarse one in full size, with a third of the bytes.
- Whoever looks says every 40 ms that it is there. The next part says why.

## Radios sleep, and it costs more than a slow link

Two devices beside each other, on 5 GHz with hardly any traffic, got stuck for a tenth to half a second again and
again. It was the radio of the computer (a Qualcomm QCA6174, with a phone as hotspot):

- To save power it sleeps until one of the next beacons, which come every 102.4 ms. In 24 of 100 half-seconds nothing
  came through for more than 60 ms. When it was not allowed to sleep, it was 4 of 100.
- Wherever a list of networks is open, it looks for them every 15 seconds. For 7 seconds each time, packets took 60 ms
  and some 170, instead of 3.

No program for screens can make up for that, but it can notice. Wunoo measures whether it does harm, says so in plain
words, and offers a button that puts it right. Then it measures again, and undoes it if it was of no use.

## The usual answers to a full link are for cables

Most programs take each packet that is lost for a sign of a full link, and send less. As long as nothing is lost they
send more, until every buffer on the way is full, and then all that follows is late. Radios lose packets for other
reasons, and a file on its way must not hold up a picture or a key.

So Wunoo has a rule of its own ([`flow.rs`](../crates/wunoo-core/src/flow.rs)): it looks at how much really gets
through, and keeps so much on its way that the link never waits, and only little more. Its tests make up links and
run with every change. Among others, they want that:

- with one of 20 to 50 packets lost, more than 85 % of what the link carries is still used;
- with a radio that sleeps for 100 ms three times a second, half of all packets wait for less than 90 ms;
- when a link of 50 Mbit/s falls to 5, nine of ten packets wait for less than 70 ms three seconds later.

## When a link comes back, somebody has to notice

What is sent over a reliable connection is sent again when a later packet arrives and this one has not. If there is no
later one, it is tried again after a while, then after twice that time, and so on. So a link that was gone for four
seconds may stay silent for four more.

Something tiny now follows every 80 ms as long as a picture is missing. It shows at once that the link is back, and what
got lost.

## A picture that everybody has is not sent again

The cover of a song came with every change, to every device. At 0.25 Mbit/s the others saw a pause more than a second
later. Now each message only says which picture belongs to it. Whoever does not have it asks, on a stream
that gives way to everything else (`c241724`).

## A cache that is too small can cost more than none
Whoever opens a file of another device reads on from several places in it, and what they are likely to want next is
fetched before they ask. We kept four such places for each file. A file manager on Windows asks for more than that at
once. Then each of those that waited took the place of another, which asked again, and took the place of the next one:
in 26 seconds 2.4 GB went over for a file of 20 MB, and it was still not there. Nothing had failed, so nothing said so;
a test that hung in one of 300 runs did, once it counted what went over.

Now a place that somebody waits for is not given away, however many there are. 24 places of that file, read at the same
time and five times in a row, take 2.1 seconds instead of never ending. That is
`many_places_of_a_file_are_read_at_once` in [two_devices.rs](../crates/wunoo-core/tests/two_devices.rs).

## GNOME shows a program its screen, and sometimes leaves out what changed
Under Wayland the desktop lends a program its pictures in a few pieces of memory that take turns. We kept the latest one
until the next came, as there was nothing newer to show. But GNOME 46 takes the pieces strictly in turn, also for a
pointer that has only moved. When it came to the one that we still had, it left out what it had just drawn, and did
not make up for it: a menu that was closed stayed on the other device until something else changed. That was 26 of 273
pictures. Now a piece goes back after 40 ms, and we keep a copy in the graphics chip. Then it was none of 1,485.

A monitor that exists only for another device has more surprises, all in GNOME 46:

- **The last picture is left out.** GNOME skips a picture that comes sooner after the last one than was agreed on, and
  means to make up for it later. For such a monitor that often does not happen, so a menu that fades away stays half
  there. But the monitor keeps the rate that it was made with. So we ask for 60 pictures a second, and once it is there, we
  allow 1,000. It still shows 60, and none comes too soon. The code of GNOME 47 and 48 reads the same.
- **In the memory of the graphics chip it is still late.** We have not found out why. In ordinary memory it is right, so
  that is what we ask for there.
- **It cannot be pointed at.** The desktop portal compares each place with the size of the monitor, knows none
  for this one, and refuses all of them. The same portal hands out a line to the desktop (EI) that takes places on exactly
  that monitor. Clicks and drags end on the very dot they were meant for.

All of this was measured in a GNOME of its own without a real monitor
([`cast.rs`](../crates/wunoo-desktop/src/linux/screen/cast.rs),
[`straight.rs`](../crates/wunoo-desktop/src/linux/straight.rs)).

## Many loudspeakers, one moment

Two devices that play the same song a tenth of a second apart are worse than one of them. From about 30 ms on one hears two
of them, and most loudspeakers are later than that by themselves: a cable takes a few milliseconds, the loudspeaker of a phone
some tens, and headphones without a cable may take 200. There are systems that solve this for devices of one maker. We
wanted it between any two, over a network that is not good, and without anything to set up.

What each part needs is the time when it is to be heard, not when it is to be played. So:

- **One clock.** Each device asks the one that plays for its time, and draws a straight line through the answers. An answer
  that was quick is worth much more than one that was held up. The slope of that line is how much faster one clock runs than
  the other, and that adds up: 40 millionths are 9 ms after four minutes.
- **The real loudspeaker.** Each asks its own system when a sample that is written now will be heard, and hands it over so
  much earlier.
- **No jumps.** If one is off by a little, it plays at most half a percent faster or slower until it is right again. Only if it
  is off by more than 30 ms for a while, as with headphones that were just put on, does it begin anew, to the sample.
- **All wait for the slowest.** Each says how much time was left when the parts came. Sound begins a quarter of a second late,
  and if the link of one device needs more, all of them are heard later, together.
- **Opus is late as well.** It holds back 312 samples, or 6.5 ms. We found that as a gap that was always the same.

On Linux the device that plays joins in. Programs play to a loudspeaker that Wunoo makes for that time. It tells them how late it
is, and a player that asks, such as one for films, holds its pictures back by as much. In our trial the
program was told 285 ms.

Windows lets nobody make a loudspeaker without a driver, and a program that is silenced there hands nothing over either. But it
can hand over the sound of all programs but our own, as numbers with a point that floats, after they were multiplied with the volume
of each program. So we turn all others down to a ten-thousandth, where nobody hears them, and make what we get ten thousand times
louder again. Nothing gets lost by that: a tone at 0.25 of full volume came as 0.00025000 at a thousandth, with as little noise beside it as
before, and our own sound was not in it. Windows remembers the volumes of programs, so Wunoo writes down whom it owes theirs, and
gives them back even if one of the two ended meanwhile.

A Mac has what this takes since 14.2: a tap on all programs but our own, which mutes them for as long as somebody listens. On a
loudspeaker that can be listened to, a program at 0.25 and ours at 0.1 came as 0.1 alone, also from programs that began later, and the
program was back at once when the tap was gone, whatever ended it. Whoever is not allowed to do that gets silence and no error, and
starting it waits for as long as its user takes to answer. So nobody is muted before something was heard.

| Tried with | Apart |
| --- | --- |
| Three devices in one program, loudspeakers that take 25, 40 and 180 ms, clocks 90 millionths too fast and too slow | about 0.2 ms |
| A made-up link that holds parts up by up to 60 ms and loses one in a hundred, for one minute | below 1.5 ms |
| Two loudspeakers in a real sound system (PipeWire) without a sound card | 1 to 10 ms |

Nobody has measured it with a microphone in a real room yet, and there it is up to what each device says of its own
loudspeaker. Code: [`choir.rs`](../crates/wunoo-core/src/screen/choir.rs),
[`clock.rs`](../crates/wunoo-core/src/screen/clock.rs), [`steps.rs`](../crates/wunoo-core/src/screen/steps.rs).
Trial: `scripts/sound-try.sh`.

## Windows sometimes copies zeros

Windows has a way to show files that are somewhere else (Cloud Files, made for OneDrive). A program there may let it fetch
only the part of a file that is read. We did, so that a film begins at once. Then a test on GitHub's machines found a copy
that was not like the file. It said nothing of an error, and had the right size.

So we let six machines copy small files, 3 to 6 MiB, thousands of times, and compared each one:

| What Windows may do | Wrong copies |
| --- | --- |
| Fetch only the part that is read (`Partial`) | 122 of 21,840 |
| The same, in pieces of a stream | 77 of 13,920 |
| Begin at once, and fetch the rest meanwhile (`Progressive`) | 10 of 5,760 |
| Fetch all of it before anything is read (`Full`) | 0 of 15,840 |

What was wrong was always the end, after the last whole MiB, and there were only zeros. A moment later the file itself was
right, and a second copy, too. What we had handed to Windows was right each time. It also happened when one program copied one
file after the other, and when we answered in turn, or late. To let Windows check it all again before it is read, or to fetch
the end first, broke copying altogether.

We would rather wait than lose the end of a photo, so all of a file is fetched now. That is why a long film from another
device takes a while to open in the Explorer. Test: `copies_are_whole` in
[`mount.rs`](../crates/wunoo-desktop/src/windows/mount.rs).

## New emoji of Windows still have the old ones inside

Newer versions of Windows draw their emoji with gradients, in a format (`COLR` version 1) that many small libraries cannot
read. We feared that messages would show black shapes there. But the font keeps the older layers in plain colours beside
the new ones, for every emoji, so such a library is enough:

| Windows | `seguiemj.ttf` | Emoji with gradients | The same with plain layers |
| --- | --- | --- | --- |
| Server 2022 | 1.29 | 0 | 2,786 |
| Server 2025 | 1.60 | 3,372 | 3,372 |
| 11 on ARM | 1.70 | 3,487 | 3,487 |

The numbers are glyphs, and some emoji have several. Only where no graphics chip draws, Wunoo shows them as outlines.

## What it takes to be there all day

Something that is always there may not cost anything while nothing happens. On a laptop with Linux in daily use, Wunoo
had taken 117 seconds of its processor after 39 hours, with a phone that came and went: 0.08 % of one core. It woke up
about four times a second. It held 72 MB of memory, of which the system had put 45 aside, as they were not needed. This is
one computer, read from `/proc`, and neither a screen nor a camera was shown at that time.

Then we asked what wakes it. Two Wunoos on a network of their own, paired and with nothing to do, for five minutes: the
part that looks for devices woke 27 times a minute. It looked every 5 seconds whether this device had another address,
though the systems tell us of that, and it also sent each question to the device itself, which then had to read it. Now
it looks once a minute while all are there, and every 5 seconds only where somebody has just gone or the network has just
changed. That makes 10 times a minute, and for the whole core 57 and 68 instead of 77 and 88. Most of the rest are the
signs of life of the connection.

A warning for those who measure the same: in Android's emulator it seemed to be far more. Its router changes the port that
questions come from, and mDNS then answers with addresses that are good for only 10 seconds instead of 120.

## What we do not know yet

- How this does on 2.4 GHz with many others around, day after day, and not only on links that a program makes slow.
- How phones with other chips do. Encoders differ a lot in what they let a program decide.
- Whether a screen from Windows or from a Mac gets as good as that of a phone. The rule is the same, and nobody
  has measured it.

## Try it yourself

- [`scripts/slow-link.py`](../scripts/slow-link.py) puts a slow link in front of any device, such as one of 1 Mbit/s
  whose radio sleeps for a tenth of the time.
- [`scripts/rig.sh`](../scripts/rig.sh) measures how a real phone shows a page that scrolls, without looking at its
  screen.
- `cargo test -p wunoo-core flow` runs the links that are made up.
