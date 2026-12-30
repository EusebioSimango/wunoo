//! The colours of the app. Here, so that all apps have the same ones, and so that it can be tested that
//! everything can be read with every cover there may be.
//!
//! Cobalt is this device, marigold any other. If covers lend their colours, all others follow from
//! those: equally light and equally strong, so that two of them stand well beside each other, and only
//! the hue tells them apart. That is counted in Oklch, where equal numbers also look equal.

/// All of them, as 0xRRGGBB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Colours {
    /// Behind everything, at the side of this device and at that of the others.
    pub ground_here: u32,
    pub ground_there: u32,
    /// What lies on it, and what lies on that.
    pub surface: u32,
    pub raised: u32,
    pub ink: u32,
    pub muted: u32,
    /// Parts what is there anyway.
    pub line: u32,
    /// Around what one can use, or it would not be seen.
    pub edge: u32,
    pub danger: u32,
    /// This device: a card, what is written on it, where a card ends at its foot, and words in its colour.
    pub here: u32,
    pub on_here: u32,
    pub here_low: u32,
    pub here_words: u32,
    /// The others.
    pub there: u32,
    pub on_there: u32,
    pub there_low: u32,
    pub there_words: u32,
    /// What is new, and wants to be seen. Always marigold, and never large.
    pub mark: u32,
    pub on_mark: u32,
    /// Those that are there, and play nothing.
    pub idle: u32,
    pub on_idle: u32,
    /// Buttons on a dark card, in the colour of where something goes.
    pub to_here: u32,
    pub on_to_here: u32,
    pub to_there: u32,
    pub on_to_there: u32,
}

const COBALT: f32 = 267.0;
const MARIGOLD: f32 = 76.0;
/// How light a card with the colour of a cover is. White is readable on it, whatever the hue.
const CARD: f32 = 0.44;
/// And at its foot.
const LOW: f32 = 0.3;

/// `here` and `there`: what the covers lend, see [`crate::tint::of_cover`].
pub fn all(here: Option<u32>, there: Option<u32>, dark: bool) -> Colours {
    let plain = plain(dark);
    let Some(lead) = here.or(there) else { return plain };
    let (strength, hue) = lends(lead);
    // Grey covers leave everything grey.
    let a_little = |l: f32, c: f32| rgb(l, c * (strength / 0.1).min(1.0), hue);
    let ground = |of: Option<u32>| {
        let (c, h) = lends(of.unwrap_or(lead));
        let (l, most) = if dark { (0.205, 0.018) } else { (0.948, 0.009) };
        rgb(l, most * (c / 0.1).min(1.0), h)
    };
    let (ground_here, ground_there) = (ground(here), ground(there));
    // Cobalt and marigold themselves would shout beside a cover, so they become as quiet as it is.
    let (idle, on_idle) = if dark { (rgb(0.36, 0.06, 62.0), rgb(0.95, 0.035, MARIGOLD)) } else { (rgb(0.89, 0.075, MARIGOLD), plain.on_there) };
    let (hc, h) = here.map_or((0.14, COBALT), lends);
    let (tc, t) = there.map_or((0.11, MARIGOLD), lends);
    let (here, here_low) = (rgb(CARD, hc, h), rgb(LOW, hc * 0.8, h));
    let (there, on_there, there_low) = match there {
        Some(_) => (rgb(CARD, tc, t), 0xffffff, rgb(LOW, tc * 0.8, t)),
        None => (idle, on_idle, idle),
    };
    let button = |c: f32, h: f32| (rgb(0.9, c * 0.65, h), rgb(0.27, c * 0.6, h));
    let ((to_here, on_to_here), (to_there, on_to_there)) = (button(hc, h), button(tc, t));
    let light = !dark;
    Colours {
        ground_here,
        ground_there,
        surface: if light { a_little(0.985, 0.005) } else { a_little(0.255, 0.027) },
        raised: if light { a_little(0.915, 0.02) } else { a_little(0.32, 0.034) },
        ink: if light { a_little(0.22, 0.035) } else { a_little(0.96, 0.012) },
        muted: if light { a_little(0.44, 0.035) } else { a_little(0.79, 0.03) },
        line: if light { a_little(0.86, 0.02) } else { a_little(0.4, 0.035) },
        edge: if light { a_little(0.6, 0.035) } else { a_little(0.61, 0.04) },
        danger: plain.danger,
        here,
        on_here: 0xffffff,
        here_low,
        here_words: if light { rgb(0.43, hc, h) } else { rgb(0.8, hc * 0.9, h) },
        there,
        on_there,
        there_low,
        there_words: if light { rgb(0.5, tc, t) } else { rgb(0.8, tc * 0.9, t) },
        mark: plain.mark,
        on_mark: plain.on_mark,
        idle,
        on_idle,
        to_here,
        on_to_here,
        to_there,
        on_to_there,
    }
}

/// The colours of one card: what a cover makes of it, and that at its foot. White is written on it.
pub fn card(tint: u32) -> (u32, u32) {
    let (c, h) = lends(tint);
    (rgb(CARD, c, h), rgb(LOW, c * 0.8, h))
}

/// Without covers.
fn plain(dark: bool) -> Colours {
    let (here, there, on_there) = if dark { (0x445ee8, 0xffbe45, 0x2a1c00) } else { (0x2b47d9, 0xffb524, 0x2a1c00) };
    let same = Colours {
        ground_here: 0xe8ebf4,
        ground_there: 0xe8ebf4,
        surface: 0xffffff,
        raised: 0xdce1ee,
        ink: 0x171b33,
        muted: 0x50567a,
        line: 0xd3d8e8,
        edge: 0x7a82a3,
        danger: 0xb8243f,
        here,
        on_here: 0xffffff,
        here_low: here,
        here_words: 0x2b47d9,
        there,
        on_there,
        there_low: there,
        there_words: 0x8f5a00,
        mark: there,
        on_mark: on_there,
        idle: there,
        on_idle: on_there,
        to_here: here,
        on_to_here: 0xffffff,
        to_there: there,
        on_to_there: on_there,
    };
    if !dark {
        return same;
    }
    Colours {
        ground_here: 0x12152a,
        ground_there: 0x12152a,
        surface: 0x1c2040,
        raised: 0x2b3059,
        ink: 0xedeffa,
        muted: 0xa3aacc,
        line: 0x3a4172,
        edge: 0x7179ab,
        danger: 0xff7d90,
        here_words: 0x94a6ff,
        there_words: 0xffbe45,
        ..same
    }
}

/// How strong, and which hue. Dark yellows look like mud, so they go to amber or to green.
fn lends(tint: u32) -> (f32, f32) {
    let (_, c, h) = oklch(tint);
    let h = match h {
        60.0..98.0 => 60.0 - (h - 60.0) * 0.1,
        98.0..135.0 => 135.0 + (135.0 - h) * 0.1,
        _ => h,
    };
    (if c < 0.02 { c } else { c.clamp(0.05, 0.12) }, h)
}

fn oklch(rgb: u32) -> (f32, f32, f32) {
    let [r, g, b] = [rgb >> 16, rgb >> 8 & 255, rgb & 255].map(|v| straight(v as f32 / 255.0));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
    let b = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
    (0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0))
}

/// As strong as a screen can show it, if that is less.
fn rgb(l: f32, c: f32, h: f32) -> u32 {
    let (sin, cos) = h.to_radians().sin_cos();
    let mut c = c;
    loop {
        let (a, b) = (c * cos, c * sin);
        let x = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let y = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
        let z = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        let all = [
            4.076_741_7 * x - 3.307_711_6 * y + 0.230_969_94 * z,
            -1.268_438 * x + 2.609_757_4 * y - 0.341_319_4 * z,
            -0.004_196_086_3 * x - 0.703_418_6 * y + 1.707_614_7 * z,
        ];
        if c <= 0.0 || all.iter().all(|v| (-0.0005..=1.0005).contains(v)) {
            let [r, g, b] = all.map(|v| (bent(v.clamp(0.0, 1.0)) * 255.0).round() as u32);
            return r << 16 | g << 8 | b;
        }
        c = (c - 0.002).max(0.0);
    }
}

fn straight(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}
fn bent(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the accessibility guidelines count it.
    fn contrast(a: u32, b: u32) -> f32 {
        let light = |c: u32| {
            let [r, g, b] = [c >> 16, c >> 8 & 255, c & 255].map(|v| straight(v as f32 / 255.0));
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    fn every_cover() -> Vec<Option<u32>> {
        let mut all = vec![None, Some(0x2e2e2e), Some(0x777777)];
        for r in (0..=255).step_by(51) {
            for g in (0..=255).step_by(51) {
                for b in (0..=255).step_by(51) {
                    all.push(crate::tint::of_cover(&[r as u8, g as u8, b as u8]));
                }
            }
        }
        all
    }

    #[test]
    fn everything_can_be_read_with_every_cover() {
        let covers = every_cover();
        for dark in [false, true] {
            for &here in &covers {
                for &there in &covers {
                    let c = all(here, there, dark);
                    let grounds = [c.ground_here, c.ground_there, c.surface];
                    let mut pairs = vec![
                        ("here", c.on_here, c.here, 4.5), ("its foot", c.on_here, c.here_low, 4.5),
                        ("there", c.on_there, c.there, 4.5), ("its foot", c.on_there, c.there_low, 4.5),
                        ("idle", c.on_idle, c.idle, 4.5), ("to here", c.on_to_here, c.to_here, 4.5),
                        ("to there", c.on_to_there, c.to_there, 4.5), ("mark", c.on_mark, c.mark, 4.5), ("ink on raised", c.ink, c.raised, 7.0),
                        ("muted on raised", c.muted, c.raised, 4.5),
                    ];
                    for g in grounds {
                        pairs.extend([
                            ("ink", c.ink, g, 7.0), ("muted", c.muted, g, 4.5), ("edge", c.edge, g, 3.0),
                            ("words", c.here_words, g, 4.5), ("their words", c.there_words, g, 4.5), ("danger", c.danger, g, 4.5),
                        ]);
                    }
                    // How far something is.
                    pairs.extend([("a bar", c.here_words, c.line, 3.0), ("a bar", c.there_words, c.line, 3.0)]);
                    // Buttons are seen on the other card, whose own colour is another one.
                    if there.is_some() {
                        pairs.push(("the button to here", c.to_here, c.there, 3.0));
                    }
                    pairs.push(("the button to there", c.to_there, c.here, 3.0));
                    for (what, a, b, least) in pairs {
                        let is = contrast(a, b);
                        assert!(is >= least, "{what}: {a:06x} on {b:06x} is {is:.2}, {here:x?} {there:x?} dark: {dark}");
                    }
                }
            }
        }
    }

    #[test]
    fn two_covers_are_equally_light() {
        let covers = every_cover();
        for &a in covers.iter().filter(|c| c.is_some()) {
            for &b in covers.iter().filter(|c| c.is_some()) {
                let c = all(a, b, false);
                assert_eq!((c.here, c.here_low), card(a.unwrap()));
                // Again, it is the same one.
                assert!((oklch(card(c.there).0).0 - oklch(c.there).0).abs() < 0.01);
                assert!((oklch(c.here).0 - oklch(c.there).0).abs() < 0.02, "{:06x} {:06x}", c.here, c.there);
            }
        }
    }

    #[test]
    fn there_and_back() {
        for c in [0x2b47d9, 0xffb524, 0x12152a, 0x808080, 0xffffff, 0] {
            let (l, k, h) = oklch(c);
            let back = rgb(l, k, h);
            for shift in [0, 8, 16] {
                assert!((c >> shift & 255).abs_diff(back >> shift & 255) <= 1, "{c:06x} {back:06x}");
            }
        }
    }
}
