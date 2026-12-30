//! Writes the headers of video, bit by bit.

#[derive(Default)]
pub struct Bits {
    bytes: Vec<u8>,
    /// Of the last byte, how many bits are still free.
    free: u32,
}

impl Bits {
    /// The `n` lowest bits of `v`.
    pub fn u(&mut self, n: u32, v: u32) -> &mut Self {
        for i in (0..n).rev() {
            if self.free == 0 {
                self.bytes.push(0);
                self.free = 8;
            }
            self.free -= 1;
            *self.bytes.last_mut().unwrap() |= ((v >> i & 1) as u8) << self.free;
        }
        self
    }

    pub fn flag(&mut self, v: bool) -> &mut Self {
        self.u(1, v as u32)
    }

    pub fn zeros(&mut self, n: u32) -> &mut Self {
        (0..n).fold(self, |b, _| b.u(1, 0))
    }

    /// Small numbers take few bits.
    pub fn ue(&mut self, v: u32) -> &mut Self {
        let n = 32 - (v + 1).leading_zeros();
        self.zeros(n - 1).u(n, v + 1)
    }

    pub fn se(&mut self, v: i32) -> &mut Self {
        self.ue(if v > 0 { v as u32 * 2 - 1 } else { v.unsigned_abs() * 2 })
    }

    /// A one, and zeros until the byte is full.
    pub fn align(&mut self) -> &mut Self {
        self.u(1, 1);
        self.zeros(self.free)
    }

    /// As it goes into the stream: after a mark, which must not appear anywhere else.
    /// With the number of bits that count.
    pub fn unit(&self) -> (Vec<u8>, u32) {
        let mut out = vec![0, 0, 0, 1];
        let mut zeros = 0;
        for &b in &self.bytes {
            if zeros >= 2 && b <= 3 {
                out.push(3);
                zeros = 0;
            }
            out.push(b);
            zeros = if b == 0 { zeros + 1 } else { 0 };
        }
        let n = out.len() as u32 * 8 - self.free;
        (out, n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_take_the_bits_they_should() {
        let mut b = Bits::default();
        // 1, 010, 011, 00100, then 1 and -1 as 010 and 011.
        b.ue(0).ue(1).ue(2).ue(3).se(1).se(-1);
        assert_eq!(b.unit(), (vec![0, 0, 0, 1, 0b1010_0110, 0b0100_0100, 0b1100_0000], 32 + 18));
        b.align();
        assert_eq!(b.unit(), (vec![0, 0, 0, 1, 0b1010_0110, 0b0100_0100, 0b1110_0000], 32 + 24));
        assert_eq!(Bits::default().ue(255).unit().1, 32 + 17);
    }

    #[test]
    fn nothing_looks_like_a_mark() {
        let mut b = Bits::default();
        b.u(32, 0x0000_0102).u(24, 0).u(8, 4);
        assert_eq!(b.unit().0, [0, 0, 0, 1, 0, 0, 3, 1, 2, 0, 0, 3, 0, 4]);
    }
}
