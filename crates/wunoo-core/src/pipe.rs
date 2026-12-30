//! A link where there is no network. Anything that carries bytes in both directions, such as a
//! Bluetooth connection, is made to pass for one: the packets of the connection between two devices
//! go through it one after the other. So everything works as it does over Wi-Fi, only slower.

use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};

use socket2::{Domain, Protocol, Socket, Type};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::UdpSocket,
    time::timeout,
};

/// Says that this is Wunoo, and how what follows is to be read.
const HELLO: [u8; 8] = *b"wunoo\0\0\x01";
/// No packet is larger. Whoever says so speaks another language.
const LARGEST: usize = 2048;
/// So much is handed over at once, if it is there. Small pieces take a radio nearly as long.
const AT_ONCE: usize = 4 * 1024;
/// What waits here is late there, and what finds no room is lost, as on any slow link. So whoever
/// sends notices, and slows down.
const ROOM: usize = 32 * 1024;

/// Packets on their way through, from the port of this node to the other side and back.
pub(crate) struct Pipe {
    socket: UdpSocket,
}

impl Pipe {
    pub(crate) fn new(port: u16) -> io::Result<Self> {
        let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        s.set_recv_buffer_size(ROOM)?;
        s.bind(&SocketAddr::from((Ipv4Addr::LOCALHOST, 0)).into())?;
        // So nobody else on this device has a say in it.
        s.connect(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)).into())?;
        s.set_nonblocking(true)?;
        Ok(Self { socket: UdpSocket::from_std(s.into())? })
    }

    /// Here the node sends what is meant for the other side, and from here comes what that says.
    pub(crate) fn address(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// Until `stream` ends.
    pub(crate) async fn carry(&self, stream: impl AsyncRead + AsyncWrite) -> io::Result<()> {
        let odd = |what| io::Error::new(io::ErrorKind::InvalidData, what);
        let (r, mut w) = tokio::io::split(stream);
        let mut r = BufReader::with_capacity(8 * 1024, r);
        w.write_all(&HELLO).await?;
        w.flush().await?;
        let mut hello = [0; HELLO.len()];
        timeout(Duration::from_secs(10), r.read_exact(&mut hello)).await??;
        if hello != HELLO {
            return Err(odd("that is not Wunoo"));
        }
        let out = async {
            let mut b = [0; AT_ONCE + 2 + LARGEST];
            loop {
                self.socket.readable().await?;
                let mut n = 0;
                while n < AT_ONCE {
                    match self.socket.try_recv(&mut b[n + 2..]) {
                        Ok(len) => {
                            b[n..n + 2].copy_from_slice(&(len as u16).to_le_bytes());
                            n += 2 + len;
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                        // Nobody is at that port any more.
                        Err(e) => return Err(e),
                    }
                }
                w.write_all(&b[..n]).await?;
                w.flush().await?;
            }
        };
        let back = async {
            let mut b = [0; LARGEST];
            loop {
                let n = r.read_u16_le().await? as usize;
                let b = b.get_mut(..n).ok_or_else(|| odd("too large a packet"))?;
                r.read_exact(b).await?;
                // It could be lost on any network, too.
                let _ = self.socket.send(b).await;
            }
        };
        tokio::select! { r = out => r, r = back => r }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something in place of a node, and the pipe that leads there.
    async fn end() -> (UdpSocket, Pipe) {
        let node = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let pipe = Pipe::new(node.local_addr().unwrap().port()).unwrap();
        (node, pipe)
    }

    #[tokio::test]
    async fn packets_stay_what_they_are() {
        let ((a, pa), (b, pb)) = (end().await, end().await);
        let (x, y) = tokio::io::duplex(3000);
        let test = async {
            let mut buf = [0; 2048];
            for n in [1, 1200, 1452, 0, 7] {
                a.send_to(&vec![n as u8; n], pa.address().unwrap()).await.unwrap();
                let (got, from) = b.recv_from(&mut buf).await.unwrap();
                assert_eq!((got, from), (n, pb.address().unwrap()));
                assert!(buf[..n].iter().all(|b| *b == n as u8));
                b.send_to(&buf[..n], from).await.unwrap();
                assert_eq!(a.recv_from(&mut buf).await.unwrap(), (n, pa.address().unwrap()));
            }
        };
        tokio::select! {
            r = pa.carry(x) => panic!("{r:?}"),
            r = pb.carry(y) => panic!("{r:?}"),
            r = timeout(Duration::from_secs(20), test) => r.unwrap(),
        }
    }

    #[tokio::test]
    async fn whoever_speaks_another_language_is_not_listened_to() {
        let (_node, pipe) = end().await;
        let (x, mut y) = tokio::io::duplex(3000);
        y.write_all(b"AT+BRSF=59\r").await.unwrap();
        assert_eq!(pipe.carry(x).await.unwrap_err().kind(), io::ErrorKind::InvalidData);

        let (x, mut y) = tokio::io::duplex(3000);
        y.write_all(&HELLO).await.unwrap();
        y.write_all(&[0xff, 0xff]).await.unwrap();
        assert_eq!(pipe.carry(x).await.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}
