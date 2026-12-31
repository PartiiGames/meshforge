//! The lower body: sides with wheel arches, nose, tail, bonnet, boot and
//! underside as one closed surface.
//!
//! The half with `x >= 0` is a grid of columns (from the middle of the nose
//! around the side to the middle of the tail) and rows (sill to shoulder);
//! around each wheel a block of the side is replaced by quads that run from
//! the arch to the block's edge. The mirror image makes the other half.

use super::layout::{at, Build, Lay, Rect};
use super::shell::{lerp, poly, smooth, Look, Mat, Shell, Uv, P2, P3};

pub(super) const WHITE: P3 = [1.0; 3];
/// Unpainted plastic.
pub(super) const PLASTIC: P3 = [0.022, 0.023, 0.025];
pub(super) const CHROME: P3 = [0.55, 0.56, 0.58];
/// The edge of a headlight.
const GASKET: P3 = [0.045, 0.046, 0.050];
pub(super) const BLACK: P3 = [0.008, 0.008, 0.009];

pub(super) const fn paint(tag: &'static str, uv: Uv) -> Look {
    Look {
        mat: Mat::Paint,
        tag,
        color: WHITE,
        uv,
    }
}

pub(super) const fn trim(tag: &'static str, color: P3) -> Look {
    Look {
        mat: Mat::Trim,
        tag,
        color,
        uv: Uv::Flat(at::PLAIN, 24.0),
    }
}

/// Row at the top of the wheel blocks.
const TOP: usize = 8;
/// Row of the sill line.
const SILL: usize = 2;
/// Sharp edges run between these groups of faces, see `Face::group`.
const LOW: u8 = 1;
const SIDE: u8 = 2;
const SHOULDER: u8 = 3;

/// The near version's columns of nose and tail, from the middle outwards, that
/// the far one keeps: grille and lamps end at the same places.
const FAR_NOSE: [usize; 5] = [0, 2, 4, 6, 7];
const FAR_TAIL: [usize; 5] = [0, 3, 5, 6, 7];

/// The columns' places.
struct Cols {
    /// Plan `(x, z)` at the widest line.
    plan: Vec<P2>,
    /// Outward direction in plan.
    out: Vec<P2>,
    /// How much of nose or tail: 0 on the side, 1 at the middle.
    end: Vec<f32>,
    nose: usize,
    /// First and last column of the wheel blocks, front and rear.
    wheel: Vec<[usize; 2]>,
}

/// A quarter of a superellipse from `(0, l)` to `(w, 0)`: `n + 1` points
/// spread by arc length, denser where it bends.
pub(super) fn quarter(w: f32, l: f32, e: f32, n: usize) -> Vec<P2> {
    const M: usize = 128;
    let k = 2.0 / e;
    let p: Vec<P2> = (0..=M)
        .map(|i| match i {
            0 => [0.0, l],
            M => [w, 0.0],
            _ => {
                let (s, c) = (
                    libm::sinf(std::f32::consts::FRAC_PI_2 * i as f32 / M as f32),
                    libm::cosf(std::f32::consts::FRAC_PI_2 * i as f32 / M as f32),
                );
                [w * libm::powf(s, k), l * libm::powf(c, k)]
            }
        })
        .collect();
    let seg = |a: P2, b: P2| {
        let d = [b[0] - a[0], b[1] - a[1]];
        ((d[0] * d[0] + d[1] * d[1]).sqrt(), d)
    };
    let mut at = vec![0.0f32];
    let mut last = [1.0f32, 0.0f32];
    for q in p.windows(2) {
        let (l, d) = seg(q[0], q[1]);
        let u = [d[0] / l.max(1e-12), d[1] / l.max(1e-12)];
        let turn = (last[0] * u[1] - last[1] * u[0]).abs();
        last = u;
        at.push(at[at.len() - 1] + l + 0.28 * w.min(l * 1e9) * turn);
    }
    let total = at[M];
    (0..=n)
        .map(|i| {
            if i == 0 {
                return p[0];
            }
            if i == n {
                return p[M];
            }
            let t = total * i as f32 / n as f32;
            let j = at.iter().rposition(|&a| a <= t).unwrap_or(0).min(M - 1);
            let f = (t - at[j]) / (at[j + 1] - at[j]).max(1e-12);
            [lerp(p[j][0], p[j + 1][0], f), lerp(p[j][1], p[j + 1][1], f)]
        })
        .collect()
}

/// Outward normals of a plan line that runs from the nose to the tail.
pub(super) fn outs(plan: &[P2]) -> Vec<P2> {
    let n = plan.len();
    (0..n)
        .map(|i| {
            if i == 0 {
                return [0.0, 1.0];
            }
            if i == n - 1 {
                return [0.0, -1.0];
            }
            let (a, b) = (plan[i - 1], plan[i + 1]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
            [-d[1] / l, d[0] / l]
        })
        .collect()
}

fn cols(l: &Lay) -> Cols {
    let nose = l.n(7, FAR_NOSE.len() - 1);
    let ends = |x: f32, deep: f32, e: f32, keep: [usize; 5]| -> Vec<P2> {
        let all = quarter(x, deep, e, 7);
        if l.far {
            keep.map(|i| all[i]).to_vec()
        } else {
            all
        }
    };
    let (b, ax) = (l.block, l.s.axle);
    // Ends of the wheel blocks, and where nose and tail start to bend.
    let (zf, zr) = (ax[0] + b, ax[l.s.arches - 1] - b);
    let bend = |z: f32, end: f32| if (z - end).abs() > 0.04 { end } else { z };
    let z0 = bend(zf, (l.nose() - l.s.bend[0]).max(zf));
    let z1 = bend(zr, (l.s.tail + l.s.bend[1]).min(zr));
    let mut plan: Vec<P2> = ends(l.width(z0), l.nose() - z0, l.s.blunt[0], FAR_NOSE)
        .into_iter()
        .map(|p| [p[0], z0 + p[1]])
        .collect();
    let run = |plan: &mut Vec<P2>, a: f32, e: f32, n: usize| {
        for i in 1..=n {
            let z = lerp(a, e, i as f32 / n as f32);
            plan.push([l.width(z), z]);
        }
    };
    let straight = 1;
    if z0 > zf {
        run(&mut plan, z0, zf, straight);
    }
    let mut wheel = Vec::new();
    let (na, nd) = (l.n(8, 4), l.n(5, if l.s.build == Build::Car { 2 } else { 1 }));
    for w in 0..l.s.arches {
        let first = plan.len() - 1;
        for i in 1..=na {
            let z = ax[w] + b - 2.0 * b * i as f32 / na as f32;
            plan.push([l.width(z), z]);
        }
        wheel.push([first, plan.len() - 1]);
        if w + 1 < l.s.arches {
            run(&mut plan, ax[0] - b, ax[1] + b, nd);
        }
    }
    if z1 < zr {
        run(&mut plan, zr, z1, straight);
    }
    let tail: Vec<P2> = ends(l.width(z1), z1 - l.s.tail, l.s.blunt[1], FAR_TAIL)
        .into_iter()
        .rev()
        .skip(1)
        .map(|p| [p[0], z1 - p[1]])
        .collect();
    plan.extend(tail);
    let mut out = outs(&plan);
    let n = plan.len();
    // Straight out on the side, so the blocks' edges stay in their planes.
    for o in &mut out[nose..n - nose] {
        *o = [1.0, 0.0];
    }
    let end = out.iter().map(|o| smooth(0.10, 0.85, o[1].abs())).collect();
    Cols {
        plan,
        out,
        end,
        nose,
        wheel,
    }
}

/// Inset of the side at height share `v`.
fn side_in(l: &Lay, v: f32) -> f32 {
    let p: Vec<P2> = l.s.rows.iter().map(|r| [r[0], r[1]]).collect();
    poly(&p, v)
}

/// What the other parts need to know of the finished body.
pub(super) struct Tub {
    /// Grid positions `[row][column]` of the skin (before regions sink).
    pub grid: Vec<Vec<P3>>,
    pub nose: usize,
}

impl Tub {
    /// The skin at a fractional column and row, and its outward normal.
    pub fn at(&self, c: f32, r: f32) -> (P3, P3) {
        let (nc, nr) = (self.grid[0].len(), self.grid.len());
        let (i, j) = (
            (c.max(0.0) as usize).min(nc - 2),
            (r.max(0.0) as usize).min(nr - 2),
        );
        let (u, v) = (c - i as f32, r - j as f32);
        let (g, m) = (&self.grid, super::shell::mix);
        let (a, b) = (m(g[j][i], g[j][i + 1], u), m(g[j + 1][i], g[j + 1][i + 1], u));
        let (e, f) = (m(g[j][i], g[j + 1][i], v), m(g[j][i + 1], g[j + 1][i + 1], v));
        let n = super::shell::norm(super::shell::cross(
            super::shell::sub(f, e),
            super::shell::sub(b, a),
        ));
        (m(a, b, v), n)
    }

    /// Fractional column on the front (or rear) quarter where `x` is `x`,
    /// at row `r`.
    pub fn col_at(&self, x: f32, r: f32, rear: bool) -> f32 {
        let n = self.grid[0].len() - 1;
        for i in 0..self.nose + 2 {
            let (c0, c1) = if rear {
                ((n - i) as f32, (n - i - 1) as f32)
            } else {
                (i as f32, i as f32 + 1.0)
            };
            let (a, b) = (self.at(c0, r).0[0], self.at(c1, r).0[0]);
            if x <= b {
                return lerp(c0, c1, ((x - a) / (b - a)).clamp(0.0, 1.0));
            }
        }
        if rear {
            (n - self.nose) as f32
        } else {
            self.nose as f32
        }
    }
}

/// Fills the top inside a ring of columns: `across` columns of the front
/// and of the rear edge, the rest its side. `height(x, z, half width,
/// distance to the front or rear edge)`.
/// Between the two `hidden` z another part covers the middle: few faces.
pub(super) fn cap(
    b: &mut Shell,
    ring: &[u32],
    across: usize,
    height: impl Fn(f32, f32, f32, f32) -> f32,
    hidden: P2,
    look: Look,
) {
    let n = ring.len();
    let ns = n - 1 - 2 * across;
    let p = |i: usize| b.pos[ring[i] as usize];
    let (s0, s1) = (p(across), p(across + ns));
    let reach = (0.42 * (s0[2] - s1[2])).min(0.6);
    let mut rows: Vec<Vec<u32>> = Vec::new();
    let mut bare = vec![false; ns + 1];
    let mut pts: Vec<Vec<P3>> = Vec::new();
    for k in 0..=ns {
        let side = p(across + k);
        // Lines across bend like the front or rear edge near them.
        let e0 = (1.0 - (s0[2] - side[2]) / reach).max(0.0);
        let e1 = (1.0 - (side[2] - s1[2]) / reach).max(0.0);
        let (e0, e1) = (e0 * e0, e1 * e1);
        pts.push(
            (0..=across)
                .map(|i| {
                    if i == across {
                        return side;
                    }
                    let (f, r) = (p(i), p(n - 1 - i));
                    let a = i as f32 / across as f32;
                    let x = lerp(lerp(side[0] * a, f[0], e0), r[0], e1);
                    // In step with the side, so rows never cross.
                    let z = lerp(f[2], r[2], (s0[2] - side[2]) / (s0[2] - s1[2]));
                    [x, height(x, z, side[0], (f[2] - z).min(z - r[2])), z]
                })
                .collect(),
        );
    }
    for (k, row) in pts.iter().enumerate() {
        bare[k] = across > 2
            && k > 0
            && k < ns
            && row.iter().all(|p| p[2] > hidden[0] && p[2] < hidden[1]);
        rows.push(
            row.iter()
                .enumerate()
                .map(|(i, &q)| {
                    if k == 0 {
                        ring[i]
                    } else if k == ns {
                        ring[n - 1 - i]
                    } else if i == across {
                        ring[across + k]
                    } else if bare[k] && i > 0 && i < across - 1 {
                        u32::MAX
                    } else {
                        b.vert(q)
                    }
                })
                .collect(),
        );
    }
    for k in 0..ns {
        let mut from = 0;
        if bare[k] || bare[k + 1] {
            // One face over the hidden middle.
            let real = |r: &Vec<u32>| -> Vec<u32> {
                r[..across].iter().copied().filter(|&v| v != u32::MAX).collect()
            };
            let mut f = real(&rows[k]);
            f.extend(real(&rows[k + 1]).iter().rev());
            b.face(&f, look);
            from = across - 1;
        }
        for i in from..across {
            b.face(
                &[
                    rows[k][i],
                    rows[k][i + 1],
                    rows[k + 1][i + 1],
                    rows[k + 1][i],
                ],
                look,
            );
        }
    }
}

/// The open bed behind the cab: the rim on top of its walls, the walls and
/// the floor, from the column `at` of the deck's edge to the tail. Returns
/// the edge of what is left of the deck in front of it.
fn bed(b: &mut Shell, l: &Lay, ring: &[u32], across: usize, at: usize, deck: Look) -> Vec<u32> {
    const WALL: f32 = 0.075;
    let start = b.pos[ring[at] as usize];
    // The deck's rear edge, middle to side; its last corner is the rim's.
    let edge: Vec<u32> = (0..across)
        .map(|i| {
            let x = (start[0] - WALL) * i as f32 / (across - 1) as f32;
            b.vert([x, start[1], start[2]])
        })
        .collect();
    let rim = &ring[at..];
    let plan: Vec<P2> = rim
        .iter()
        .map(|&v| b.pos[v as usize])
        .map(|p| [p[0], p[2]])
        .collect();
    // Towards the tail's corners the walls close in like the skin itself:
    // a line moved inwards would fold there.
    let turn = l.s.tail + l.s.bend[1];
    // Over the wheels, with room for their arches.
    let floor = l.arch_y + l.arch_r + 0.03;
    let (mut inner, mut low) = (vec![edge[across - 1]], Vec::new());
    for (&v, q) in rim.iter().zip(&plan).skip(1) {
        let z = q[1] + (turn - q[1]).max(0.0) * WALL / l.s.bend[1];
        let y = b.pos[v as usize][1];
        inner.push(b.vert([q[0] * (1.0 - WALL / plan[0][0]), y, z]));
    }
    for &v in &inner {
        let p = b.pos[v as usize];
        low.push(b.vert([p[0], floor, p[2]]));
    }
    let liner = trim("bed", [0.030, 0.031, 0.034]);
    let wall = paint("bed", Uv::Flat(at::PLAIN, 24.0));
    for k in 0..rim.len() - 1 {
        b.face(&[inner[k], rim[k], rim[k + 1], inner[k + 1]], deck);
        b.face(&[low[k], inner[k], inner[k + 1], low[k + 1]], wall);
    }
    let mid = b.vert([0.0, floor, start[2]]);
    let mut front = edge.clone();
    front.extend([low[0], mid]);
    b.face(&front, wall);
    low.push(mid);
    b.face(&low, liner);
    let mut left = ring[..=at].to_vec();
    left.extend(edge.iter().rev());
    left
}

/// The skin at column `i` of a row of the style's.
fn point(l: &Lay, c: &Cols, i: usize, row: usize) -> P3 {
    let [v, ins @ ..] = l.s.rows[row];
    let n = c.plan.len();
    let tail = i > n / 2;
    // The openings of nose and tail narrow downwards.
    let k = if tail { n - 1 - i } else { i };
    let lean = 0.55 * (0.72 - v).clamp(-0.1, 0.5);
    let (mut p, o) = (c.plan[i], c.out[i]);
    if !l.far && k > 0 && k < c.nose {
        let j = if tail { i + 1 } else { i - 1 };
        let f = lean * if k + 4 >= c.nose { 1.0 } else { 0.5 };
        p = [lerp(p[0], c.plan[j][0], f), lerp(p[1], c.plan[j][1], f)];
    }
    let (x, zc) = if k <= c.nose {
        // Nose and tail shrink towards their root: unlike a line moved
        // inwards, their corners never fold.
        let root = c.plan[if tail { n - 1 - c.nose } else { c.nose }];
        let deep = if tail { root[1] - l.s.tail } else { l.nose() - root[1] };
        let e = if tail { ins[2] } else { ins[1] };
        // A nose cut short by large wheels keeps its shape, flatter.
        let most = l.s.rows[l.s.rows.len() - 1][if tail { 3 } else { 2 }];
        let e = if l.s.build == Build::Car { e } else { e * (0.8 * deep / most).min(1.0) };
        (
            p[0] * (root[0] - ins[0]) / root[0],
            root[1] + (p[1] - root[1]) * (1.0 - e / deep),
        )
    } else {
        (p[0] - o[0] * ins[0], p[1])
    };
    let y = lerp(l.sill(p[1]), l.shoulder.at(zc), v);
    // The headlight's outer edge leans back with the wing.
    let zc = match row {
        5..=7 if i == c.nose => zc + [0.060, 0.034, 0.012][row - 5],
        _ => zc,
    };
    [if i == 0 || i == n - 1 { 0.0 } else { x }, y, zc]
}

/// The upper corners between grille and headlight: at the top of the nose
/// and at the headlight. The bonnet's shut line passes through both.
pub(super) fn bonnet_corner(l: &Lay) -> [P3; 2] {
    let near = Lay {
        far: false,
        ..l.clone()
    };
    let c = cols(&near);
    let p = |i: usize, r| point(&near, &c, i, r);
    let i = c.nose - 3;
    [super::shell::mix(p(i, 11), p(i + 1, 11), 0.6), p(i, 8)]
}

pub(super) fn tub(b: &mut Shell, l: &Lay) -> Tub {
    let (v0, f0) = (b.pos.len(), b.faces.len());
    let c = cols(l);
    let n = c.plan.len();
    let rear = n - 1 - c.nose;
    let far_rows: &[usize] = &[0, 2, 5, 7, 8, 11];
    let all: Vec<usize> = (0..l.s.rows.len()).collect();
    let rows: &[usize] = if l.far { far_rows } else { &all };
    let top = rows.iter().position(|&r| r == TOP).unwrap_or(0);

    let sill = rows.iter().position(|&r| r == SILL).unwrap_or(0);
    let k = l.n(1, 0);
    // From the headlight's inner end to the tail light's, and the doors.
    let flank = c.nose - l.n(3, 2)..n - 1 - c.nose + 3 + k;
    let doors = c.wheel[0][1]..c.wheel.get(1).map_or(rear, |w| w[0]);
    let group = |r: usize, i: usize| -> u8 {
        let block = i >= c.nose && i < n - 1 - c.nose;
        if !flank.contains(&i) {
            0
        } else if r >= top {
            SHOULDER
        } else if doors.contains(&i) && r < sill {
            LOW
        } else if block || rows[r] >= 5 {
            SIDE
        } else {
            0
        }
    };

    // The skin.
    let grid: Vec<Vec<P3>> = rows
        .iter()
        .map(|&r| (0..n).map(|i| point(l, &c, i, r)).collect())
        .collect();
    let in_wheel = |i: usize| c.wheel.iter().any(|w| i > w[0] && i < w[1]);
    let ids: Vec<Vec<u32>> = grid
        .iter()
        .enumerate()
        .map(|(r, g)| {
            (0..n)
                .map(|i| {
                    if r < top && in_wheel(i) {
                        u32::MAX
                    } else {
                        b.vert(g[i])
                    }
                })
                .collect()
        })
        .collect();
    let mut cell = vec![vec![usize::MAX; n]; rows.len()];
    for r in 0..rows.len() - 1 {
        for i in 0..n - 1 {
            if r < top && c.wheel.iter().any(|w| i >= w[0] && i < w[1]) {
                continue;
            }
            let ends = c.end[i].min(c.end[i + 1]) > 0.5;
            let uv = match (ends, i > n / 2) {
                (false, _) => Uv::Side,
                (true, false) => Uv::Front,
                (true, true) => Uv::Rear,
            };
            cell[r][i] = b.faces.len();
            let look = paint("body", uv);
            b.face(
                &[ids[r][i], ids[r][i + 1], ids[r + 1][i + 1], ids[r + 1][i]],
                look,
            );
            b.faces[cell[r][i]].group = group(r, i);
        }
    }

    // Wheel blocks.
    let mut floor_line: Vec<Vec<u32>> = Vec::new();
    for (w, side) in c.wheel.iter().enumerate() {
        floor_line.push(arch(b, l, w, *side, &ids, [sill, top]));
    }

    // Bonnet and boot.
    let across = c.nose - l.n(2, 1);
    let deck_look = paint("body", Uv::Top);
    // The glass house stands on all but its edge.
    let front = if l.s.build == Build::Sports { 0.32 } else { 0.14 };
    let hidden = [l.s.belt_z[0] + 0.12, l.s.belt_z[1] - front];
    let height = |x, z, w, e| {
        // Rises from the edges without a step.
        let y = l.shoulder.at(z);
        y + (l.deck(x, z, w) - y) * smooth(-0.02, 0.30, e)
    };
    let ring = &ids[rows.len() - 1];
    if l.s.build == Build::Pickup {
        let front = bed(b, l, ring, across, c.wheel[1][0], deck_look);
        cap(b, &front, across, height, hidden, deck_look);
    } else {
        cap(b, ring, across, height, hidden, deck_look);
    }

    // Underside: strips between the two sills; the wells cut in.
    let dark = trim("underside", BLACK);
    let low = &ids[0];
    let mut line: Vec<u32> = Vec::new();
    for i in 0..n {
        if let Some(w) = c.wheel.iter().position(|w| i > w[0] && i < w[1]) {
            if i == c.wheel[w][0] + 1 {
                line.extend(&floor_line[w]);
            }
        } else {
            line.push(low[i]);
        }
    }
    // Middle line vertices below the sills, one per place of the line.
    let mids: Vec<u32> = line
        .iter()
        .enumerate()
        .map(|(k, &v)| {
            if k == 0 || k == line.len() - 1 {
                v
            } else {
                let p = b.pos[v as usize];
                b.vert([0.0, p[1], p[2]])
            }
        })
        .collect();
    // Places at the same z share their middle vertex.
    let mut mids = mids;
    for k in 1..mids.len() {
        let (a, q) = (b.pos[mids[k - 1] as usize], b.pos[mids[k] as usize]);
        if a == q {
            mids[k] = mids[k - 1];
        }
    }
    for k in 0..line.len() - 1 {
        // A corner of a well: the step in x needs no strip of its own, but
        // the strips beside it must meet it.
        let (v, w) = (line[k], line[k + 1]);
        if mids[k] == mids[k + 1] {
            continue;
        }
        let next = (k + 2 < line.len() && mids[k + 1] == mids[k + 2]).then(|| line[k + 2]);
        let prev = (k > 0 && mids[k - 1] == mids[k]).then(|| line[k - 1]);
        // `line[k + 2]` is the inner corner when the step goes inwards.
        let x_of = |a: u32| b.pos[a as usize][0];
        let next = next.filter(|&x| x_of(x) < x_of(w));
        let prev = prev.filter(|&x| x_of(x) < x_of(v));
        let (mut v1, mut w1) = (v, w);
        if let Some(x) = next {
            b.face(&[v, x, w], dark);
            w1 = x;
        }
        if let Some(x) = prev {
            b.face(&[x, w, v], dark);
            v1 = x;
        }
        b.face(&[v1, mids[k], mids[k + 1], w1], dark);
    }
    features(b, l, &c, &cell, rows);
    b.mirror_since(v0, f0);
    Tub { grid, nose: c.nose }
}

/// The parts of the skin that sink or change material.
fn features(b: &mut Shell, l: &Lay, c: &Cols, cell: &[Vec<usize>], rows: &[usize]) {
    let n = c.plan.len();
    // The faces between two rows and two columns; with a rectangle they
    // show all of it.
    let pick = |b: &mut Shell, r: [usize; 2], i: [usize; 2], to: Option<Rect>| -> Vec<usize> {
        let mut v = Vec::new();
        for (k, w) in rows.windows(2).enumerate() {
            if w[0] < r[0] || w[1] > r[1] {
                continue;
            }
            for j in i[0]..i[1] {
                let f = cell[k][j];
                if f == usize::MAX {
                    continue;
                }
                v.push(f);
                if let Some(t) = to {
                    // Columns count from the middle outwards, as up close.
                    let place = |j: usize| {
                        let k = j.min(n - 1 - j);
                        let k = match (l.far, j > n / 2) {
                            (false, _) => k,
                            (true, false) => FAR_NOSE[k],
                            (true, true) => FAR_TAIL[k],
                        };
                        k as f32
                    };
                    let u = |j: usize| {
                        let s = (place(j) - place(i[0])) / (place(i[1]) - place(i[0]));
                        let s = if j > n / 2 { 1.0 - s } else { s };
                        t[0] + 2.0 + s * (t[2] - 4.0)
                    };
                    let y = |r_: usize| {
                        let (a, e) = (l.s.rows[r[0]][0], l.s.rows[r[1]][0]);
                        t[1] + 2.0 + (1.0 - (l.s.rows[r_][0] - a) / (e - a)) * (t[3] - 4.0)
                    };
                    b.faces[f].px = vec![
                        [u(j), y(w[0])],
                        [u(j + 1), y(w[0])],
                        [u(j + 1), y(w[1])],
                        [u(j), y(w[1])],
                    ];
                }
            }
        }
        v
    };
    let given = |mat, tag, color| Look {
        mat,
        tag,
        color,
        uv: Uv::Given,
    };
    let m = c.nose;
    let vent = given(Mat::Trim, "grille", [0.07, 0.07, 0.075]);
    // Grille and headlights stand side by side, right under the bonnet.
    if l.s.mouth {
        let mouth = pick(b, [2, 5], [0, m - l.n(2, 1)], Some(at::VENT));
        b.recess(&mouth, 0.05, 0.016, vent, trim("grille", BLACK));
    } else if l.far {
        // The intake below it is painted on, see `atlas`.
        let grille = pick(b, [5, 7], [0, m - 2], Some(at::VENT));
        b.recess(&grille, 0.045, 0.014, vent, trim("grille", CHROME));
    } else {
        let grille = pick(b, [5, 7], [0, m - 3], Some(at::VENT));
        b.recess(&grille, 0.045, 0.014, vent, trim("grille", CHROME));
        let intake = pick(b, [2, 3], [0, m - 3], Some(at::VENT));
        b.recess(&intake, 0.05, 0.010, vent, trim("grille", BLACK));
        let side = pick(b, [2, 3], [m - 2, m], Some(at::VENT));
        b.recess(&side, 0.035, 0.016, vent, trim("grille", BLACK));
    }
    let head = pick(b, [5, 8], [m - l.n(3, 2), m], Some(at::HEAD));
    let lamp = given(Mat::Lights, "headlights", WHITE);
    b.recess(&head, l.n(26, 8) as f32 * 1e-3, 0.006, lamp, trim("headlights", GASKET));
    let tail = pick(b, [5, 8], [n - 1 - m, n - 1 - m + l.n(l.s.tail_cols[0], l.s.tail_cols[1])], Some(at::TAIL));
    let lamp = given(Mat::Lights, "taillights", WHITE);
    b.recess(&tail, l.n(19, 8) as f32 * 1e-3, 0.008, lamp, trim("taillights", BLACK));
}

/// The block of the side around wheel `w`, with its arch and well. Returns
/// the underside's edge there, front to rear.
fn arch(b: &mut Shell, l: &Lay, w: usize, side: [usize; 2], ids: &[Vec<u32>], [sill, top]: [usize; 2]) -> Vec<u32> {
    let (zc, yc, r) = (l.s.axle[w], l.arch_y, l.arch_r);
    // The block's edge from the front sill up, across and down.
    let mut edge: Vec<u32> = Vec::new();
    edge.extend((0..top).map(|k| ids[k][side[0]]));
    edge.extend((side[0]..=side[1]).map(|i| ids[top][i]));
    edge.extend((0..top).rev().map(|k| ids[k][side[1]]));
    let n = edge.len();
    let y0 = l.s.floor;
    let half = (r * r - (yc - y0) * (yc - y0)).max(1e-4).sqrt();
    // Angle from straight up, positive to the front.
    let a0 = libm::atan2f(half, y0 - yc);
    let skin = |z: f32, y: f32, flare: f32| -> P3 {
        let v = (y - l.sill(z)) / (l.shoulder.at(z) - l.sill(z));
        [l.width(z) - side_in(l, v) + flare, y, z]
    };
    // Rings: the arch's edge, its lip, where the lip runs out.
    let outs: &[f32] = if l.far { &[0.0] } else { &[0.0, 0.028, 0.062] };
    let ang: Vec<f32> = (0..n)
        .map(|k| {
            let even = a0 - 2.0 * a0 * k as f32 / (n - 1) as f32;
            let p = b.pos[edge[k] as usize];
            let own = libm::atan2f(p[2] - zc, p[1] - yc);
            if k == 0 || k == n - 1 {
                even
            } else {
                lerp(even, own, 0.5)
            }
        })
        .collect();
    // How far the block reaches from the hub in a direction: its edge is
    // straight between two vertices, nearer than either of them.
    let rim: Vec<P2> = edge
        .iter()
        .map(|&v| b.pos[v as usize])
        .map(|p| [p[2] - zc, p[1] - yc])
        .collect();
    let reach = |s: f32, c: f32| {
        rim.windows(2)
            .filter_map(|w| {
                let (p, q) = (w[0], w[1]);
                let (d0, d1) = (p[0] * c - p[1] * s, q[0] * c - q[1] * s);
                if d0 * d1 > 0.0 || d0 == d1 {
                    return None;
                }
                let t = d0 / (d0 - d1);
                let along = lerp(p[0], q[0], t) * s + lerp(p[1], q[1], t) * c;
                (along > 0.0).then_some(along)
            })
            .fold(f32::MAX, f32::min)
    };
    let mut rings: Vec<Vec<u32>> = Vec::new();
    for (q, &o) in outs.iter().enumerate() {
        // Never past the block's edge, which is near over the arch.
        let share = [0.0, 0.35, 0.7][q];
        let most = [0.0, 0.42, 0.85][q];
        let ring = (0..n)
            .map(|k| {
                let (s, c) = super::shell::sincos(ang[k]);
                let e = b.pos[edge[k] as usize];
                let room = ((e[2] - zc) * (e[2] - zc) + (e[1] - yc) * (e[1] - yc)).sqrt() - r;
                let line = reach(s, c) - r;
                let rr = r + o.min(share * room.max(0.0)).min(most * line.max(0.0));
                // The lip; gone at the last ring, so the crease above it
                // runs on undisturbed.
                let flare = [1.0, 0.42, 0.0][q] * 0.022 * (room / 0.06).clamp(0.5, 1.0);
                let (z, y) = if k == 0 || k == n - 1 {
                    // Along the sill.
                    let h = half + o * r / half.max(0.5 * r);
                    (zc + if k == 0 { h } else { -h }, y0)
                } else {
                    (zc + s * rr, (yc + c * rr).max(y0 + 1e-3))
                };
                b.vert(skin(z, y, flare))
            })
            .collect();
        rings.push(ring);
    }
    rings.push(edge);
    for (q, r) in rings.windows(2).enumerate() {
        for k in 0..n - 1 {
            let look = paint("body", Uv::Side);
            let f = b.faces.len();
            b.face(&[r[1][k], r[0][k], r[0][k + 1], r[1][k + 1]], look);
            if q + 2 == rings.len() && b.faces.len() > f {
                // The band at the block's edge; the sill line ends in it.
                let up = if w == 0 { n - 2 - k } else { k };
                b.faces[f].group = if up < sill { LOW } else { SIDE };
            }
        }
    }
    // The well: a sleeve inwards and its flat end.
    let dark = trim("wheel_wells", BLACK);
    let deep = l.well();
    let lip: Vec<u32> = rings[0].clone();
    // A short return first, so the arch has a thickness.
    let inner: Vec<u32> = lip
        .iter()
        .map(|&v| {
            let p = b.pos[v as usize];
            b.vert([deep, p[1], p[2]])
        })
        .collect();
    for k in 0..n - 1 {
        b.face(&[lip[k], inner[k], inner[k + 1], lip[k + 1]], dark);
    }
    b.face(&inner.iter().rev().copied().collect::<Vec<_>>(), dark);
    let m = rings.len() - 1;
    let mut line: Vec<u32> = (0..m).rev().map(|q| rings[q][0]).collect();
    line.extend([inner[0], inner[n - 1]]);
    line.extend((0..m).map(|q| rings[q][n - 1]));
    line
}
