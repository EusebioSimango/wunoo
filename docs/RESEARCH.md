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
