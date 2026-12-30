//! What Wunoo says about itself goes out in a thread of its own. While the disk is busy, a line can
//! take seconds, and neither the pointer nor a call may wait for that.

use std::{
    io::{self, Write},
    sync::mpsc::{SyncSender, sync_channel},
    thread,
    time::Duration,
};

/// So many lines can wait. The rest is left out.
const WAITING: usize = 4096;
/// So long the last ones may take when Wunoo ends.
const LAST: Duration = Duration::from_millis(500);

enum Said {
    Line(Vec<u8>),
    /// Everything before this is written.
    All(SyncSender<()>),
}

#[derive(Clone)]
pub struct Log(SyncSender<Said>);

impl Log {
    pub fn to(mut out: impl Write + Send + 'static) -> Self {
        let (tx, rx) = sync_channel(WAITING);
        thread::spawn(move || {
            for s in rx {
                match s {
                    Said::Line(l) => drop(out.write_all(&l)),
                    Said::All(done) => drop(done.send(())),
                }
            }
        });
        Self(tx)
    }

    /// As long as this is there, the last lines are waited for.
    pub fn last(&self) -> Last {
        Last(self.clone())
    }
}

impl Write for Log {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        let _ = self.0.try_send(Said::Line(line.into()));
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct Last(Log);

impl Drop for Last {
    fn drop(&mut self) {
        let (tx, rx) = sync_channel(1);
        if self.0.0.try_send(Said::All(tx)).is_ok() {
            let _ = rx.recv_timeout(LAST);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc::Sender, time::Instant};

    /// A disk that is busy at first.
    struct Slow(Sender<Vec<u8>>, bool);

    impl Write for Slow {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            if !std::mem::replace(&mut self.1, true) {
                thread::sleep(Duration::from_millis(800));
            }
            let _ = self.0.send(b.into());
            Ok(b.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn nobody_waits_for_the_disk_and_the_last_line_is_there() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut log = Log::to(Slow(tx, false));
        let last = log.last();
        let began = Instant::now();
        for i in 0..WAITING * 2 {
            log.write_all(format!("{i}\n").as_bytes()).unwrap();
        }
        assert!(began.elapsed() < Duration::from_millis(600), "{:?}", began.elapsed());
        thread::sleep(Duration::from_millis(1000));
        log.write_all(b"the end").unwrap();
        drop(last);
        let all: Vec<_> = rx.try_iter().collect();
        assert!((WAITING..=WAITING + 3).contains(&all.len()), "{}", all.len());
        assert_eq!((all[0].as_slice(), all.last().unwrap().as_slice()), (b"0\n".as_slice(), b"the end".as_slice()));
    }
}
