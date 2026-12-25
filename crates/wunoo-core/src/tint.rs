//! The colour a cover lends to its card. Here, so that every device picks the same one.

/// What stands out in a picture, dark enough for white words on it. `rgb` holds three
/// bytes for each pixel; a small copy of the picture is enough, 32 by 32.
pub fn of_cover(rgb: &[u8]) -> Option<u32> {
    const SLICES: usize = 24;
    // Sums of red, green, blue and weight for each slice of the colour wheel.
    let mut wheel = [[0f32; 4]; SLICES];
    let (mut count, mut light) = (0f32, 0f32);
    for p in rgb.chunks_exact(3) {
        let [r, g, b] = [p[0], p[1], p[2]].map(|v| v as f32 / 255.0);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        count += 1.0;
        light += (max + min) / 2.0;
        // Nobody would call these a colour.
        let vivid = max - min;
        if vivid < 0.12 {
            continue;
        }
        let at = (hsl([r, g, b])[0] * SLICES as f32) as usize % SLICES;
        for (sum, v) in wheel[at].iter_mut().zip([r, g, b, 1.0]) {
            *sum += v * vivid;
        }
    }
    if count == 0.0 {
        return None;
    }
    // A colour often straddles two slices.
    let near = |i: usize| {
        let mut s = [0f32; 4];
        for j in [i + SLICES - 1, i, i + 1] {
            for (a, b) in s.iter_mut().zip(wheel[j % SLICES]) {
                *a += b;
            }
        }
        s
    };
    let best = (0..SLICES).map(near).max_by(|a, b| a[3].total_cmp(&b[3]))?;
    let [h, s, mut l] = if best[3] / count > 0.015 {
        let [h, s, l] = hsl([best[0] / best[3], best[1] / best[3], best[2] / best[3]]);
        [h, s.clamp(0.3, 0.75), l]
    } else {
        // Black and white: a grey as light as the picture.
        [0.0, 0.0, light / count]
    };
    l = l.clamp(0.18, 0.6);
    while l > 0.0 && contrast_with_white(rgb_of([h, s, l])) < 5.0 {
        l -= 0.01;
    }
    let [r, g, b] = rgb_of([h, s, l]).map(|v| (v * 255.0).round() as u32);
    Some(r << 16 | g << 8 | b)
}

fn hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (d, l) = (max - min, (max + min) / 2.0);
    if d == 0.0 {
        return [0.0, 0.0, l];
    }
    let h = if max == r {
        (g - b) / d
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [(h / 6.0).rem_euclid(1.0), d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6), l]
}

fn rgb_of([h, s, l]: [f32; 3]) -> [f32; 3] {
    let a = s * l.min(1.0 - l);
    [0.0, 8.0, 4.0].map(|n| {
        let k = (n + h * 12.0) % 12.0;
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    })
}

/// As the accessibility guidelines count it; words need 4.5.
fn contrast_with_white(rgb: [f32; 3]) -> f32 {
    let [r, g, b] = rgb.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
    1.05 / (0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(parts: &[([u8; 3], usize)]) -> Vec<u8> {
        parts.iter().flat_map(|(c, n)| c.repeat(*n)).collect()
    }
    fn parts(c: u32) -> [f32; 3] {
        [c >> 16, c >> 8 & 255, c & 255].map(|v| v as f32 / 255.0)
    }
    fn hue(c: u32) -> f32 {
        hsl(parts(c))[0] * 360.0
    }

    #[test]
    fn finds_what_stands_out() {
        // A turquoise label on a black record.
        let c = of_cover(&picture(&[([28, 28, 28], 700), ([50, 215, 220], 250), ([230, 180, 160], 74)])).unwrap();
        assert!((hue(c) - 181.0).abs() < 8.0, "{c:06x}");
        // Red on both sides of where the wheel begins.
        let c = of_cover(&picture(&[([220, 20, 40], 300), ([220, 40, 20], 300), ([20, 90, 220], 350)])).unwrap();
        assert!(hue(c) < 15.0 || hue(c) > 345.0, "{c:06x}");
    }

    #[test]
    fn white_words_are_readable_on_any_of_them() {
        for r in (0..=255).step_by(15) {
            for g in (0..=255).step_by(15) {
                for b in (0..=255).step_by(15) {
                    let c = of_cover(&picture(&[([r, g, b], 100)])).unwrap();
                    assert!(contrast_with_white(parts(c)) >= 4.9, "{r} {g} {b}: {c:06x}");
                }
            }
        }
    }

    #[test]
    fn grey_stays_grey_and_nothing_is_nothing() {
        let [r, g, b] = parts(of_cover(&picture(&[([255; 3], 500), ([0; 3], 500)])).unwrap());
        assert!(r == g && g == b);
        assert_eq!(of_cover(&[]), None);
        assert_eq!(of_cover(&[1, 2]), None);
    }
}
