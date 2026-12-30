#!/usr/bin/env python3
"""A slow link in front of a device, to see how something does on one.

    scripts/slow-link.py LISTEN HOST:PORT [rate=1] [far=3] [queue=300] [nap=0]

Whoever connects to 127.0.0.1:LISTEN gets to HOST:PORT, but slowly:
    rate   Mbit/s, both ways together, as they share the air on Wi-Fi
    far    milliseconds that each way takes
    queue  milliseconds that something waits at most. What would have to wait longer is lost
    nap    share of the time in which nothing gets through, such as 0.1, as with radios that sleep
"""

import heapq
import random
import select
import socket
import sys
import time


class Air:
    """One packet after the other."""

    def __init__(self, rate, far, queue, nap):
        self.rate, self.far, self.queue, self.nap = rate, far, queue, nap
        self.free = self.asleep = self.awake = 0.0
        self.lost = self.sent = 0

    def there(self, size, now):
        """When it arrives, or None if it does not."""
        if self.free - now > self.queue:
            self.lost += 1
            return None
        if self.nap and now > self.awake:
            self.asleep = now + random.choice([0.03, 0.05, 0.1, 0.1, 0.2])
            self.awake = self.asleep + random.expovariate(self.nap / 0.1)
        self.free = max(self.free, now, self.asleep) + size / self.rate
        self.sent += 1
        return self.free + self.far


def main():
    if len(sys.argv) < 3 or sys.argv[1].startswith("-"):
        sys.exit(__doc__)
    how = {"rate": 1.0, "far": 3.0, "queue": 300.0, "nap": 0.0}
    for a in sys.argv[3:]:
        name, _, value = a.partition("=")
        if name not in how:
            sys.exit(__doc__)
        how[name] = float(value)
    air = Air(how["rate"] * 1e6 / 8, how["far"] / 1e3, how["queue"] / 1e3, how["nap"])
    # Each time the same naps.
    random.seed(7)

    host, port = sys.argv[2].rsplit(":", 1)
    here, there = (socket.socket(socket.AF_INET, socket.SOCK_DGRAM) for _ in range(2))
    here.bind(("127.0.0.1", int(sys.argv[1])))
    there.connect((host, int(port)))
    for s in (here, there):
        s.setblocking(False)
        s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 8 << 20)

    peer, waits, n, told = None, [], 0, time.monotonic()
    while True:
        now = time.monotonic()
        while waits and waits[0][0] <= now:
            _, _, back, data = heapq.heappop(waits)
            try:
                here.sendto(data, peer) if back else there.send(data)
            except OSError:
                pass
        if now - told > 10:
            print(f"{air.sent} packets, and {air.lost} lost", flush=True)
            told = now
        wait = min(0.05, waits[0][0] - now) if waits else 0.05
        for s in select.select([here, there], [], [], max(0, wait))[0]:
            for _ in range(200):
                try:
                    data, who = s.recvfrom(65536)
                except OSError:
                    break
                if s is here:
                    peer = who
                now = time.monotonic()
                at = air.there(len(data) + 28, now)
                if at is not None:
                    n += 1
                    heapq.heappush(waits, (at, n, s is there, data))


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
