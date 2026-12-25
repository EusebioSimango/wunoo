# Protocol, version 1

The code in `crates/wunoo-core/src/proto.rs` is the reference.

- **Transport:** QUIC over UDP, port 47474 by default, ALPN `wunoo/1`.
- **Security:** TLS 1.3 with a certificate on both sides, post-quantum key exchange preferred.
  Certificates are self-signed; what counts is the key. Device id: base32 of the SHA-256 of
  the public key, 52 characters. An unpaired device can only ask to pair.
- **Discovery:** mDNS service `_wunoo._udp.local.`
- **Messages:** a little-endian `u32` length, then MessagePack with named fields. Unknown
  messages and fields are ignored, so versions can mix.
- **Files:** offered in a message, then one stream each. The receiver says from which byte to
  continue; a BLAKE3 hash closes the file. Names are cleaned and can never leave the
  download folder.

## Group

`group` carries the members (id, name, kind, addresses, when they joined) and the removals
(id, when). Only a paired device is listened to. The receiver merges, keeps the later of
joining and removal, and passes on what was news to it. At most 64 members.

## Pairing

**Link or QR:** `wunoo://pair?id=<device id>&s=<secret>&a=<address>&n=<name>`. The link fixes
the identity of the shown device, and the one-time secret proves the scanner saw it.

While it shows a link, a device also connects to the ones it has discovered nearby, and the
scanner uses that connection if it is there. This gets past firewalls that block incoming
connections, without weakening anything: an unpaired connection can still only ask to pair.

**Code:** for devices found on the network. Both sides show six digits derived from both keys
and two random values. The first value is committed to before the second is seen, so someone
in between cannot search for a matching code: one guess, one in a million.
