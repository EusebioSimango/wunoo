// What Wunoo and the camera that Windows loads agree on. Both have this file.

/// By which Windows finds it.
pub const CLASS: u128 = 0x5d1c_0b3e_8a47_4f6b_9a2c_5755_4e4f_4f01;
/// Whoever wants pictures opens this, and has it open for as long as somebody looks.
pub const PIPE: &str = r"\\.\pipe\wunoo-camera";
/// Comes first. Then one picture after the other, as soon as there is a new one, or else a few times
/// a second.
pub const HELLO: [u8; 8] = *b"wunoocm1";
pub const WIDE: usize = 1280;
pub const HIGH: usize = 720;
/// Two bytes for each point: brightness, and one of the two colours in turn (YUY2).
pub const PICTURE: usize = WIDE * HIGH * 2;
