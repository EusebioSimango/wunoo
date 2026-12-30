//! The pictures that Wunoo makes, for as long as somebody wants them.

use std::{
    fs::OpenOptions,
    io::{self, Read},
    os::windows::fs::OpenOptionsExt,
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::{AtomicBool, Ordering::Relaxed}},
    thread,
    time::Duration,
};

use windows::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;

use crate::wire::{HELLO, HIGH, PICTURE, PIPE, WIDE};

/// Wunoo may have to begin again.
const AGAIN: Duration = Duration::from_millis(300);

/// The last one, and the way to more of them.
pub struct Pictures(Arc<Inner>);

struct Inner {
    now: Mutex<Vec<u8>>,
    over: AtomicBool,
}

fn black() -> Vec<u8> {
    [16, 128].repeat(PICTURE / 2)
}

/// Nothing can go wrong while somebody has it.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Pictures {
    pub fn new() -> io::Result<Self> {
        let i = Arc::new(Inner { now: Mutex::new(black()), over: false.into() });
        let me = i.clone();
        thread::Builder::new().name("wunoo pictures".into()).spawn(move || {
            while !me.over.load(Relaxed) {
                if me.take().is_err() {
                    lock(&me.now).copy_from_slice(&black());
                    thread::sleep(AGAIN);
                }
            }
        })?;
        Ok(Self(i))
    }

    pub fn see<T>(&self, with: impl FnOnce(&[u8]) -> T) -> T {
        with(&lock(&self.0.now))
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        // The next one that comes is the last, and Wunoo sends a few each second.
        self.0.over.store(true, Relaxed);
    }
}

impl Inner {
    fn take(&self) -> io::Result<()> {
        // Whoever has that pipe may know who asks, but cannot do anything in the name of the service.
        let mut from = OpenOptions::new().read(true).security_qos_flags(SECURITY_IDENTIFICATION.0).open(PIPE)?;
        let mut hello = [0; HELLO.len()];
        from.read_exact(&mut hello)?;
        if hello != HELLO {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut next = black();
        while !self.over.load(Relaxed) {
            from.read_exact(&mut next)?;
            std::mem::swap(&mut *lock(&self.now), &mut next);
        }
        Ok(())
    }
}

/// The same in the form that most programs ask for: all the brightness, and below it the colours of
/// each four points (NV12). Its lines are `stride` long.
pub fn nv12(from: &[u8], to: &mut [u8], stride: usize) {
    let (light, colour) = to.split_at_mut(stride * HIGH);
    for (line, to) in from.chunks_exact(WIDE * 2).zip(light.chunks_mut(stride)) {
        for (to, two) in to.iter_mut().zip(line.as_chunks::<2>().0) {
            *to = two[0];
        }
    }
    for (lines, to) in from.chunks_exact(WIDE * 4).zip(colour.chunks_mut(stride)) {
        let (a, b) = lines.split_at(WIDE * 2);
        for ((to, a), b) in to.iter_mut().zip(a.as_chunks::<2>().0).zip(b.as_chunks::<2>().0) {
            *to = ((u16::from(a[1]) + u16::from(b[1])).div_ceil(2)) as u8;
        }
    }
}

pub fn yuy2(from: &[u8], to: &mut [u8], stride: usize) {
    for (line, to) in from.chunks_exact(WIDE * 2).zip(to.chunks_mut(stride)) {
        to[..line.len()].copy_from_slice(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_go_where_they_belong() {
        // The left half is red, and the lower one dark.
        let from: Vec<u8> = (0..PICTURE).map(|i| {
            let (x, y) = (i % (WIDE * 2), i / (WIDE * 2));
            match i % 4 {
                0 | 2 => if y < HIGH / 2 { 200 } else { 40 },
                1 => 90,
                _ => if x < WIDE { 220 } else { 110 },
            }
        }).collect();
        let stride = WIDE + 64;
        let mut to = vec![0; stride * HIGH * 3 / 2];
        nv12(&from, &mut to, stride);
        assert_eq!((to[0], to[stride * (HIGH - 1)]), (200, 40));
        let c = &to[stride * HIGH..];
        assert_eq!((&c[..2], &c[WIDE - 2..WIDE]), (&[90, 220][..], &[90, 110][..]));
        // Nothing beside the picture.
        assert!(to[WIDE..stride].iter().all(|b| *b == 0));
    }
}
