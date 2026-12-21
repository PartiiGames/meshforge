//! Rectangle packing for many small charts ([`super::pack::PackEffort::Fast`]).
//!
//! Our own code. Each chart is reduced to its bounding rectangle (after the
//! minimum-area-rectangle rotation done by the caller) grown by the margin,
//! and the rectangles are placed with a continuous *skyline* heuristic: the
//! skyline is a list of horizontal segments, and each rectangle (largest
//! first, in either 90° orientation when rotation is allowed) goes where its
//! top ends lowest, ties broken by the least area wasted underneath, then the
//! leftmost position. This is the "skyline, minimum height" family of
//! heuristics surveyed by J. Jylänki, "A Thousand Ways to Pack the Bin"
//! (2010). The atlas width is iterated towards a square.
//!
//! The cost is `O(charts · skyline segments)` per layout, microseconds to a
//! millisecond for hundreds of charts, against tens of milliseconds for the
//! raster packer; the price is the space charts could have nested into.

/// One placed rectangle: rotated by 90° (counter-clockwise, then shifted
/// back into the positive quadrant) or not, and its lower-left corner.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Placed {
    pub rot: bool,
    pub x: f64,
    pub y: f64,
}

pub(crate) struct BoxLayout {
    pub place: Vec<Placed>,
    /// Side of the square that holds every rectangle plus the outer margin.
    pub side: f64,
}

#[derive(Clone, Copy)]
struct Seg {
    x: f64,
    y: f64,
    w: f64,
}

/// Skyline layout of `size[i] + gap` rectangles in `order`, in a strip of
/// width `width`. Returns the placements (offset by `gap` so every
/// rectangle has `gap` to the left and bottom border too), the used width
/// and the height, both including the outer gap.
fn skyline(
    size: &[[f64; 2]],
    order: &[usize],
    width: f64,
    gap: f64,
    rotate: bool,
    place: &mut [Placed],
) -> (f64, f64) {
    let mut sky: Vec<Seg> = vec![Seg {
        x: 0.0,
        y: 0.0,
        w: width,
    }];
    let mut used_w = 0.0f64;
    let mut height = 0.0f64;
    let eps = 1e-9 * width.max(1.0);
    // Smallest side of the rectangles still to come, per position in `order`
    // (a skyline well narrower than that can never be used).
    let mut rest_min = vec![f64::INFINITY; order.len() + 1];
    for (k, &i) in order.iter().enumerate().rev() {
        let m = if rotate {
            size[i][0].min(size[i][1])
        } else {
            size[i][0]
        };
        rest_min[k] = rest_min[k + 1].min(m + gap);
    }
    for (k, &i) in order.iter().enumerate() {
        // (top, waste, x, seg index, rotated)
        let mut best: Option<(f64, f64, f64, usize, bool)> = None;
        for r in [false, true] {
            if r && !rotate {
                break;
            }
            let (w, h) = if r {
                (size[i][1] + gap, size[i][0] + gap)
            } else {
                (size[i][0] + gap, size[i][1] + gap)
            };
            if r && (size[i][0] - size[i][1]).abs() <= eps {
                break; // square: same as unrotated
            }
            for s in 0..sky.len() {
                let x = sky[s].x;
                if x + w > width + eps {
                    break;
                }
                // Resting height over [x, x + w); give up once it cannot
                // beat the best top so far.
                let limit = best.map_or(f64::INFINITY, |b| b.0 + eps - h);
                if sky[s].y > limit {
                    continue;
                }
                let mut y = 0.0f64;
                let mut j = s;
                while j < sky.len() && sky[j].x < x + w - eps {
                    y = y.max(sky[j].y);
                    j += 1;
                }
                if y > limit {
                    continue;
                }
                let top = y + h;
                let mut waste = 0.0;
                for g in &sky[s..j] {
                    let cover = (g.x + g.w).min(x + w) - g.x;
                    waste += cover * (y - g.y);
                }
                let better = match best {
                    None => true,
                    Some(b) => {
                        top < b.0 - eps || waste < b.1 - eps || (waste <= b.1 + eps && x < b.2)
                    }
                };
                if better {
                    best = Some((top, waste, x, s, r));
                }
            }
        }
        let (top, _, x, s, r) = best.expect("the strip is at least as wide as every rectangle");
        let w = if r {
            size[i][1] + gap
        } else {
            size[i][0] + gap
        };
        place[i] = Placed {
            rot: r,
            x: x + gap,
            y: top - if r { size[i][0] } else { size[i][1] },
        };
        // Replace the covered part of the skyline by one segment at `top`.
        let end = x + w;
        let mut j = s;
        while j < sky.len() && sky[j].x + sky[j].w <= end + eps {
            j += 1;
        }
        // Segments s..j are fully covered; segment j (if any) partly.
        if j < sky.len() && sky[j].x < end - eps {
            let cut = end - sky[j].x;
            sky[j].x = end;
            sky[j].w -= cut;
        }
        sky.splice(s..j, [Seg { x, y: top, w }]);
        // Merge equal neighbours.
        if s + 1 < sky.len() && (sky[s + 1].y - top).abs() <= eps {
            sky[s].w += sky[s + 1].w;
            sky.remove(s + 1);
        }
        if s > 0 && (sky[s - 1].y - top).abs() <= eps {
            sky[s - 1].w += sky[s].w;
            sky.remove(s);
        }
        // Raise wells too narrow for any remaining rectangle to their
        // lower neighbour (the space is lost anyway) and merge.
        let minw = rest_min[k + 1];
        let mut c = s.saturating_sub(1);
        while c < sky.len() && c <= s + 1 {
            if sky.len() > 1 && sky[c].w < minw {
                let l = if c > 0 { sky[c - 1].y } else { f64::INFINITY };
                let rr = if c + 1 < sky.len() {
                    sky[c + 1].y
                } else {
                    f64::INFINITY
                };
                if l > sky[c].y && rr > sky[c].y {
                    // Merge into the lower neighbour.
                    if l <= rr {
                        sky[c - 1].w += sky[c].w;
                        sky.remove(c);
                        c = c.saturating_sub(1);
                    } else {
                        sky[c + 1].x = sky[c].x;
                        sky[c + 1].w += sky[c].w;
                        sky.remove(c);
                    }
                    // Neighbours of equal height merge too.
                    if c + 1 < sky.len() && c < sky.len() && (sky[c + 1].y - sky[c].y).abs() <= eps
                    {
                        sky[c].w += sky[c + 1].w;
                        sky.remove(c + 1);
                    }
                    if c > 0 && c < sky.len() && (sky[c - 1].y - sky[c].y).abs() <= eps {
                        sky[c - 1].w += sky[c].w;
                        sky.remove(c);
                        c -= 1;
                    }
                    continue;
                }
            }
            c += 1;
        }
        used_w = used_w.max(end);
        height = height.max(top);
    }
    (used_w + gap, height + gap)
}

/// Packs rectangles `size` (each at least `> 0` on one side) into a square
/// with at least `margin · side` between any two and to the border. `None`
/// if no layout keeps that margin.
pub(crate) fn pack_boxes(size: &[[f64; 2]], margin: f64, rotate: bool) -> Option<BoxLayout> {
    let n = size.len();
    let max_side = size.iter().map(|s| s[0].max(s[1])).fold(0.0, f64::max);
    let min_fit = size
        .iter()
        .map(|s| if rotate { s[0].min(s[1]) } else { s[0] })
        .fold(0.0, f64::max);
    if super::geom::not_gt(max_side, 0.0) {
        return None;
    }
    // Longest side first (on the body and the test shapes this beat
    // shortest side first and matched trying both).
    let mut order: Vec<usize> = (0..n).collect();
    let long = |i: usize| size[i][0].max(size[i][1]);
    order.sort_by(|&a, &b| long(b).total_cmp(&long(a)).then(a.cmp(&b)));
    // One order at one gap: iterate the strip width towards a square and
    // keep the smallest side that honours the margin.
    // (The best width's layout is made again at the end rather than kept
    // as a copy: `skyline` depends only on its arguments, and one more
    // layout costs less than a second placement array for many charts.)
    let mut place = vec![Placed::default(); n];
    let mut run = |gap: f64| -> (Option<BoxLayout>, f64) {
        let pad_area: f64 = size.iter().map(|s| (s[0] + gap) * (s[1] + gap)).sum();
        let mut w = ((pad_area / 0.88).sqrt()).max(min_fit + 2.0 * gap);
        // (strip width, side) of the best layout so far.
        let mut best: Option<(f64, f64)> = None;
        let mut last = f64::NAN;
        let mut smallest = f64::INFINITY;
        for _ in 0..3 {
            let (uw, h) = skyline(size, &order, w - gap, gap, rotate, &mut place);
            last = w;
            let side = uw.max(h);
            // The height jumps with the width: stop once a step got worse.
            let worse = side > smallest;
            smallest = smallest.min(side);
            let ok = margin <= 0.0 || gap >= margin * side * (1.0 - 1e-9);
            if ok && best.is_none_or(|b| side < b.1) {
                best = Some((w, side));
            }
            let adj = (h / uw.max(1e-300)).sqrt();
            if worse || (adj - 1.0).abs() < 0.02 {
                break;
            }
            w = (w * adj).max(min_fit + 2.0 * gap);
        }
        let best = best.map(|(bw, side)| {
            if bw.to_bits() != last.to_bits() {
                skyline(size, &order, bw - gap, gap, rotate, &mut place);
            }
            BoxLayout {
                place: std::mem::take(&mut place),
                side,
            }
        });
        // (A layout ends the search, so `place` is not needed again.)
        (best, smallest)
    };
    // The gap depends on the final side: start from an estimate of it and
    // grow the gap until the layout honours the margin.
    // The first estimate is the side of a square holding the padded
    // rectangles at 88 % fill, plus 1 % slack, solved for the gap by a few
    // fixed-point steps (usually the first layout then keeps the margin).
    let pad_side = |g: f64| {
        let pa: f64 = size.iter().map(|s| (s[0] + g) * (s[1] + g)).sum();
        (pa / 0.88).sqrt().max(max_side + 2.0 * g)
    };
    let mut gap = margin * pad_side(0.0);
    for _ in 0..3 {
        gap = margin * 1.01 * pad_side(gap);
    }
    let mut best: Option<BoxLayout> = None;
    for _attempt in 0..6 {
        let (b, smallest) = run(gap);
        if b.is_some() || margin <= 0.0 {
            best = b;
            break;
        }
        gap = margin * smallest * 1.002;
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_do_not_overlap_and_keep_margin() {
        let mut size = Vec::new();
        let mut s = 12345u64;
        for _ in 0..500 {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let a = 0.05 + (s >> 40) as f64 / (1u64 << 24) as f64;
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let b = 0.05 + (s >> 40) as f64 / (1u64 << 24) as f64;
            size.push([a, b * 0.5]);
        }
        let margin = 0.002;
        let l = pack_boxes(&size, margin, true).expect("layout");
        let g = margin * l.side;
        let boxes: Vec<[f64; 4]> = size
            .iter()
            .zip(&l.place)
            .map(|(s, p)| {
                let (w, h) = if p.rot { (s[1], s[0]) } else { (s[0], s[1]) };
                [p.x, p.y, p.x + w, p.y + h]
            })
            .collect();
        let mut area = 0.0;
        for (i, a) in boxes.iter().enumerate() {
            area += (a[2] - a[0]) * (a[3] - a[1]);
            assert!(a[0] >= g * 0.999 && a[1] >= g * 0.999);
            assert!(a[2] <= l.side - g * 0.999 && a[3] <= l.side - g * 0.999);
            for b in &boxes[i + 1..] {
                let gap = (b[0] - a[2])
                    .max(a[0] - b[2])
                    .max(b[1] - a[3])
                    .max(a[1] - b[3]);
                assert!(gap >= g * 0.999, "gap {gap} < {g}");
            }
        }
        let fill = area / (l.side * l.side);
        assert!(fill > 0.75, "fill {fill}");
    }
}
