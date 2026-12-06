//! Edge padding ("extend" margin): grows baked texels outward ring by ring
//! so texture filtering and mip levels near UV seams read plausible values
//! instead of the background.
//!
//! Ring `k` fills every empty texel with at least one 8-neighbour filled by
//! the baked area or an earlier ring, with the mean of those neighbours.
//! Values of a ring are computed from the state before it, so the result
//! does not depend on visiting order.

/// Coverage value of a texel nobody wrote.
pub const MASK_EMPTY: u8 = 0;
/// Coverage value of a baked texel (its centre lies in a UV triangle).
pub const MASK_BAKED: u8 = 1;
/// Coverage value of a texel filled by the margin.
pub const MASK_MARGIN: u8 = 2;

/// Pads `data` (`channels` floats per texel, `w × h` texels) by `margin`
/// rings around the texels whose `mask` is not [`MASK_EMPTY`]; filled texels
/// get [`MASK_MARGIN`]. Returns the number of texels filled.
pub fn dilate(data: &mut [f32], mask: &mut [u8], w: u32, h: u32, channels: usize, margin: u32) -> usize {
    let (w, h) = (w as usize, h as usize);
    debug_assert_eq!(mask.len(), w * h);
    debug_assert_eq!(data.len(), w * h * channels);
    let neighbours = |i: usize, f: &mut dyn FnMut(usize)| {
        let (x, y) = (i % w, i / w);
        for dy in -1i64..=1 {
            for dx in -1i64..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                    f(ny as usize * w + nx as usize);
                }
            }
        }
    };
    // Initial frontier: empty texels touching a filled one.
    let mut queued = vec![false; w * h];
    let mut frontier = Vec::new();
    for i in 0..w * h {
        if mask[i] != MASK_EMPTY {
            continue;
        }
        let mut touch = false;
        neighbours(i, &mut |j| touch |= mask[j] != MASK_EMPTY);
        if touch {
            queued[i] = true;
            frontier.push(i);
        }
    }
    let mut filled = 0;
    let mut vals: Vec<f32> = Vec::new();
    for _ in 0..margin {
        if frontier.is_empty() {
            break;
        }
        vals.clear();
        vals.resize(frontier.len() * channels, 0.0);
        for (k, &i) in frontier.iter().enumerate() {
            let mut n = 0u32;
            let acc = &mut vals[k * channels..(k + 1) * channels];
            neighbours(i, &mut |j| {
                if mask[j] != MASK_EMPTY {
                    n += 1;
                    for c in 0..channels {
                        acc[c] += data[j * channels + c];
                    }
                }
            });
            let s = 1.0 / n.max(1) as f32;
            for a in acc.iter_mut() {
                *a *= s;
            }
        }
        for (k, &i) in frontier.iter().enumerate() {
            data[i * channels..(i + 1) * channels].copy_from_slice(&vals[k * channels..(k + 1) * channels]);
            mask[i] = MASK_MARGIN;
        }
        filled += frontier.len();
        let mut next = Vec::new();
        for &i in &frontier {
            neighbours(i, &mut |j| {
                if mask[j] == MASK_EMPTY && !queued[j] {
                    queued[j] = true;
                    next.push(j);
                }
            });
        }
        frontier = next;
    }
    filled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_by_margin_rings() {
        let (w, h) = (9u32, 9u32);
        let mut mask = vec![MASK_EMPTY; 81];
        let mut data = vec![0.0f32; 81];
        mask[40] = MASK_BAKED;
        data[40] = 0.5;
        let n = dilate(&mut data, &mut mask, w, h, 1, 2);
        // Two Chebyshev rings around the centre: 5x5 - 1.
        assert_eq!(n, 24);
        for y in 0..9 {
            for x in 0..9 {
                let i = y * 9 + x;
                let ring = (x as i32 - 4).abs().max((y as i32 - 4).abs());
                if ring == 0 {
                    assert_eq!(mask[i], MASK_BAKED);
                } else if ring <= 2 {
                    assert_eq!(mask[i], MASK_MARGIN);
                    assert_eq!(data[i], 0.5);
                } else {
                    assert_eq!(mask[i], MASK_EMPTY);
                }
            }
        }
    }
}
