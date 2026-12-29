//! The dual surface: a vertex per surface patch in each grid cell, a quad
//! per grid edge whose ends lie on different sides.
//!
//! # Manifoldness
//! A cell's crossed edges are joined by segments across its six faces. A
//! face with one inside diagonal is ambiguous (two ways to join its four
//! crossed edges); both cells beside it read the same corners, so they
//! always agree. The segments form closed loops, each loop is one patch
//! and gets one vertex, so every vertex has a single fan. The only way two
//! quads pairs could share an edge's two vertices is an ambiguous face
//! whose two segments lie on one loop in both cells; such a face is joined
//! the other way, which splits the loop in both (cf. Wenger, "Isosurfaces:
//! Geometry, Topology, and Algorithms", on dual contouring manifolds). So
//! the result is a closed 2-manifold for any set of inside nodes.

use super::even::Even;
use super::rays::{Hit, Rays, NO_TRI};
use super::soup::Soup;
use super::{par, FRAC};
use crate::math::Point3;
use std::sync::atomic::{AtomicU32, Ordering};

/// Cell corner `dx | dy << 1 | dz << 2`; edge `4 * axis + (d1 | d2 << 1)`
/// with `d1, d2` the offsets along the other two axes in ascending order.
#[inline]
const fn edge_id(axis: usize, corner: usize) -> usize {
    4 * axis
        + match axis {
            0 => (corner >> 1) & 3,
            1 => (corner & 1) | ((corner >> 2) & 1) << 1,
            _ => corner & 3,
        }
}

/// The surface loops in a cell.
#[derive(Clone, Copy)]
struct Loops {
    /// Loops (0..=4).
    n: u8,
    /// Loop of each crossed edge (0xff: not crossed).
    of: [u8; 12],
    /// The next crossed edge around the loop (0xff: not crossed): the quads
    /// of an edge and the next one meet at the cell's face between them.
    next: [u8; 12],
    /// Ambiguous faces (bit `2 * axis + side`) with both segments on one loop.
    twice: u8,
}

/// Which corner of an edge's quad lies in the cell that has the edge as its
/// local edge `e` (when the edge's lower end is inside; else 3 minus it).
const CORNER: [u8; 12] = [2, 3, 1, 0, 2, 1, 3, 0, 2, 3, 1, 0];

/// Traces a cell's loops: `mask` has its inside corners, `flip` the faces
/// whose ambiguity is resolved the other way.
fn trace(mask: u8, flip: u8) -> Loops {
    let inside = |c: usize| mask >> c & 1 == 1;
    let mut next = [0xffu8; 12];
    // Per ambiguous face: one edge of each of its segments.
    let mut ambiguous = [(0xffu8, 0xffu8); 6];
    for axis in 0..3 {
        for side in 0..2 {
            let (b, c) = (1 << ((axis + 1) % 3), 1 << ((axis + 2) % 3));
            let s: usize = side << axis;
            // The face's corners, counter-clockwise from outside the cell.
            let k = if side == 1 {
                [s, s | b, s | b | c, s | c]
            } else {
                [s, s | c, s | b | c, s | b]
            };
            let e: [u8; 4] = std::array::from_fn(|i| {
                let (p, q) = (k[i], k[(i + 1) % 4]);
                edge_id((p ^ q).trailing_zeros() as usize, p) as u8
            });
            // Segments run from an edge going out to one coming in; the
            // neighbour face walks the edge the other way, so each crossed
            // edge gets one successor.
            let leaves = |i: usize| inside(k[i]) && !inside(k[(i + 1) % 4]);
            let enters = |i: usize| !inside(k[i]) && inside(k[(i + 1) % 4]);
            let n = (0..4).filter(|&i| leaves(i)).count();
            let face = 2 * axis + side;
            if n == 2 {
                let i = (0..2).find(|&i| leaves(i)).unwrap_or(0);
                // Around the outside corners (the inside ones stay
                // connected), or flipped around the inside corners.
                let step = if flip >> face & 1 == 1 { 3 } else { 1 };
                next[e[i] as usize] = e[(i + step) % 4];
                next[e[i + 2] as usize] = e[(i + 2 + step) % 4];
                ambiguous[face] = (e[i], e[i + 2]);
            } else if n == 1 {
                let (mut from, mut to) = (0, 0);
                for i in 0..4 {
                    if leaves(i) {
                        from = i;
                    }
                    if enters(i) {
                        to = i;
                    }
                }
                next[e[from] as usize] = e[to];
            }
        }
    }
    let mut l = Loops {
        n: 0,
        of: [0xff; 12],
        next,
        twice: 0,
    };
    for s in 0..12 {
        if next[s] == 0xff || l.of[s] != 0xff {
            continue;
        }
        let mut e = s;
        while l.of[e] == 0xff {
            l.of[e] = l.n;
            e = next[e] as usize;
        }
        l.n += 1;
    }
    for (f, &(a, b)) in ambiguous.iter().enumerate() {
        if a != 0xff && l.of[a as usize] == l.of[b as usize] {
            l.twice |= 1 << f;
        }
    }
    l
}

/// Bits of [`Cells::cell`]: z, corner mask, flipped faces.
const Z_BITS: u32 = 14;
const Z_MASK: u32 = (1 << Z_BITS) - 1;

#[inline]
fn mask_of(c: u32) -> u8 {
    (c >> Z_BITS) as u8
}
#[inline]
fn flip_of(c: u32) -> u8 {
    (c >> (Z_BITS + 8)) as u8
}

pub(super) struct Cells {
    /// Cells along x and y.
    ncx: usize,
    ncy: usize,
    /// First cell of column `(x, y)` = `x * ncy + y`.
    col: Vec<u32>,
    cell: Vec<u32>,
    /// First vertex and first quad of each cell (one extra entry each).
    vfirst: Vec<u32>,
    qfirst: Vec<u32>,
    table: Vec<Loops>,
}

/// The remeshed surface before it is a mesh.
pub(super) struct Surface {
    pub pos: Vec<Point3>,
    /// The source triangle nearest each vertex.
    pub vert_tri: Vec<u32>,
    /// Four vertices per quad.
    pub quads: Vec<u32>,
    /// The source triangle each quad stands on.
    pub quad_tri: Vec<u32>,
    /// For the side from each quad corner to the next: the corner where the
    /// same edge starts in the quad across it.
    pub pair: Vec<u32>,
}

/// Quads owned by a cell: its crossed edges at corner 0.
#[inline]
fn own_quads(mask: u8) -> u32 {
    let m = if mask & 1 == 1 { !mask } else { mask };
    (m >> 1 & 1) as u32 + (m >> 2 & 1) as u32 + (m >> 4 & 1) as u32
}

/// The inside bits of node slice `x`, into zeros: `words` words per y.
pub(super) fn fill_slice(
    z: &Rays,
    x: usize,
    ny: usize,
    words: usize,
    bits: &mut [u64],
    range: &mut [(u32, u32)],
) {
    for y in 0..ny {
        let row = &mut bits[y * words..(y + 1) * words];
        let (mut lo, mut hi) = (u32::MAX, 0u32);
        z.inside_runs(x, y, |a, b| {
            lo = lo.min(a as u32);
            hi = hi.max(b as u32);
            let (wa, wb) = (a / 64, (b - 1) / 64);
            let first = !0u64 << (a % 64);
            let last = !0u64 >> (63 - (b - 1) % 64);
            if wa == wb {
                row[wa] |= first & last;
            } else {
                row[wa] |= first;
                row[wa + 1..wb].fill(!0);
                row[wb] |= last;
            }
        });
        range[y] = (lo, hi);
    }
}

impl Cells {
    /// The cells the surface passes through; `zrays` along z.
    pub fn find(s: &Soup, zrays: &Rays) -> Cells {
        let [nx, ny, nz] = s.dims.0;
        let (ncx, ncy) = (nx - 1, ny - 1);
        // One spare word, so a cell's upper corners can always be read.
        let words = nz / 64 + 2;
        let table: Vec<Loops> = (0..=255u8).map(|m| trace(m, 0)).collect();
        let step = block(ncx);
        let blocks = par::map(ncx.div_ceil(step), |b| {
            let (x0, x1) = (b * step, ((b + 1) * step).min(ncx));
            let mut cell: Vec<u32> = Vec::new();
            let mut count: Vec<u32> = Vec::with_capacity((x1 - x0) * ncy);
            // (cell in this block, column) with a doubly crossed face.
            let mut odd: Vec<(u32, u32)> = Vec::new();
            let mut a = vec![0u64; ny * words];
            let mut c = vec![0u64; ny * words];
            let mut ra = vec![(u32::MAX, 0u32); ny];
            let mut rc = ra.clone();
            let mut even = Even::new(zrays, [nx, ny], words, x0);
            even.next(&mut a, &mut ra);
            for x in x0..x1 {
                even.next(&mut c, &mut rc);
                for y in 0..ncy {
                    let before = cell.len();
                    let rs = [ra[y], rc[y], ra[y + 1], rc[y + 1]];
                    let lo = rs.iter().map(|r| r.0).min().unwrap_or(0);
                    let hi = rs.iter().map(|r| r.1).max().unwrap_or(0);
                    if lo < hi {
                        // Node 0 is always outside, so lo >= 1.
                        for w in (lo as usize - 1) / 64..=hi as usize / 64 {
                            let i = [y * words + w, (y + 1) * words + w];
                            let l = [a[i[0]], c[i[0]], a[i[1]], c[i[1]]];
                            let h = [a[i[0] + 1], c[i[0] + 1], a[i[1] + 1], c[i[1] + 1]];
                            let u: [u64; 4] = std::array::from_fn(|k| l[k] >> 1 | h[k] << 63);
                            let any = l[0] | l[1] | l[2] | l[3] | u[0] | u[1] | u[2] | u[3];
                            let all = l[0] & l[1] & l[2] & l[3] & u[0] & u[1] & u[2] & u[3];
                            let mut on = any & !all;
                            while on != 0 {
                                let b = on.trailing_zeros();
                                on &= on - 1;
                                let mut m = 0u32;
                                for k in 0..4 {
                                    m |= ((l[k] >> b & 1) << k | (u[k] >> b & 1) << (k + 4)) as u32;
                                }
                                if table[m as usize].twice != 0 {
                                    odd.push((cell.len() as u32, (x * ncy + y) as u32));
                                }
                                cell.push(((w * 64) as u32 + b) | (m << Z_BITS));
                            }
                        }
                    }
                    count.push((cell.len() - before) as u32);
                }
                std::mem::swap(&mut a, &mut c);
                std::mem::swap(&mut ra, &mut rc);
            }
            (cell, count, odd)
        });
        let total: usize = blocks.iter().map(|b| b.0.len()).sum();
        let mut cell = Vec::with_capacity(total);
        let mut col = Vec::with_capacity(ncx * ncy + 1);
        let mut odd = Vec::new();
        let mut at = 0u32;
        for (c, n, o) in blocks {
            odd.extend(o.into_iter().map(|(i, k)| (i + cell.len() as u32, k)));
            cell.extend_from_slice(&c);
            for k in n {
                col.push(at);
                at += k;
            }
        }
        col.push(at);
        let mut s = Cells {
            ncx,
            ncy,
            col,
            cell,
            vfirst: Vec::new(),
            qfirst: Vec::new(),
            table,
        };
        s.untangle(&odd);
        s.number();
        s
    }

    fn loops(&self, i: usize) -> Loops {
        let c = self.cell[i];
        if flip_of(c) == 0 {
            self.table[mask_of(c) as usize]
        } else {
            trace(mask_of(c), flip_of(c))
        }
    }

    /// Flips every ambiguous face whose two segments lie on one loop in
    /// both of its cells. A flip splits a loop in both cells and never
    /// joins two, so one pass over the faces, in grid order, is enough.
    fn untangle(&mut self, odd: &[(u32, u32)]) {
        for &(i, k) in odd {
            let i = i as usize;
            let z = self.cell[i] & Z_MASK;
            for axis in 0..3 {
                if self.loops(i).twice >> (2 * axis + 1) & 1 == 0 {
                    continue;
                }
                let j = match axis {
                    0 => self.in_column(k as usize + self.ncy, z),
                    1 => self.in_column(k as usize + 1, z),
                    _ => Some(i + 1),
                };
                let Some(j) = j else { continue };
                if self.loops(j).twice >> (2 * axis) & 1 == 1 {
                    self.cell[i] |= 1 << (Z_BITS + 8 + 2 * axis as u32 + 1);
                    self.cell[j] |= 1 << (Z_BITS + 8 + 2 * axis as u32);
                }
            }
        }
    }

    fn in_column(&self, k: usize, z: u32) -> Option<usize> {
        let (a, b) = (self.col[k] as usize, self.col[k + 1] as usize);
        self.cell[a..b]
            .binary_search_by_key(&z, |c| c & Z_MASK)
            .ok()
            .map(|i| a + i)
    }

    fn number(&mut self) {
        let n = self.cell.len();
        self.vfirst = Vec::with_capacity(n + 1);
        self.qfirst = Vec::with_capacity(n + 1);
        let (mut v, mut q) = (0u32, 0u32);
        for i in 0..n {
            self.vfirst.push(v);
            self.qfirst.push(q);
            let c = self.cell[i];
            v += if flip_of(c) == 0 {
                self.table[mask_of(c) as usize].n as u32
            } else {
                self.loops(i).n as u32
            };
            q += own_quads(mask_of(c));
        }
        self.vfirst.push(v);
        self.qfirst.push(q);
    }

    pub fn quads(&self) -> usize {
        self.qfirst.last().map_or(0, |&q| q as usize)
    }

    fn vertices(&self) -> usize {
        self.vfirst.last().map_or(0, |&v| v as usize)
    }

    /// The vertex of cell `i` on its local edge `e`.
    #[inline]
    fn vertex(&self, i: usize, e: usize) -> u32 {
        let c = self.cell[i];
        let l = if flip_of(c) == 0 {
            self.table[mask_of(c) as usize].of[e]
        } else {
            self.loops(i).of[e]
        };
        debug_assert_ne!(l, 0xff);
        self.vfirst[i] + l as u32
    }

    /// Quads and vertices, from the crossings along x, y and z.
    pub fn surface(&self, s: &Soup, rays: [&Rays; 3]) -> Surface {
        let step = block(self.ncx);
        let nb = self.ncx.div_ceil(step);
        let col_end = |b: usize| ((b + 1) * step).min(self.ncx) * self.ncy;
        let cell_end = |b: usize| self.col[col_end(b)] as usize;
        let q_ends: Vec<usize> = (0..nb).map(|b| self.qfirst[cell_end(b)] as usize).collect();
        let v_ends: Vec<usize> = (0..nb).map(|b| self.vfirst[cell_end(b)] as usize).collect();
        // Quads: the four cells around each crossed edge, and where the
        // surface crosses it.
        let nq = self.quads();
        let mut quads = vec![0u32; 4 * nq];
        let mut hits: Vec<Hit> = vec![(0, 0); nq];
        {
            let q4: Vec<usize> = q_ends.iter().map(|e| 4 * e).collect();
            let blocks: Vec<_> = par::split(&mut quads, &q4)
                .into_iter()
                .zip(par::split(&mut hits, &q_ends))
                .collect();
            par::each(blocks, |b, (quads, hits)| {
                self.quads_of(b * step * self.ncy..col_end(b), rays, quads, hits);
            });
        }
        // Vertices: the mean of their patch's crossings.
        let nv = self.vertices();
        let mut pos = vec![[0f32; 3]; nv];
        let mut vert_tri = vec![NO_TRI; nv];
        // Every entry is written once, by the cell the corner lies in.
        let pair: Vec<AtomicU32> = (0..4 * nq).map(|_| AtomicU32::new(0)).collect();
        {
            let blocks: Vec<_> = par::split(&mut pos, &v_ends)
                .into_iter()
                .zip(par::split(&mut vert_tri, &v_ends))
                .collect();
            par::each(blocks, |b, (pos, tri)| {
                self.vertices_of(b * step * self.ncy..col_end(b), s, &hits, pos, tri, &pair);
            });
        }
        let quad_tri = hits.into_iter().map(|h| h.1).collect();
        Surface {
            pos,
            vert_tri,
            quads,
            quad_tri,
            pair: pair.into_iter().map(AtomicU32::into_inner).collect(),
        }
    }

    fn quads_of(
        &self,
        cols: std::ops::Range<usize>,
        rays: [&Rays; 3],
        quads: &mut [u32],
        hits: &mut [Hit],
    ) {
        let mut n = 0;
        for k in cols {
            let (x, y) = (k / self.ncy, k % self.ncy);
            let (a, b) = (self.col[k] as usize, self.col[k + 1] as usize);
            if a == b {
                continue;
            }
            // Columns at x and y are 0 only in the air around the mesh,
            // which has no crossed edges at corner 0.
            let mut left = self.cursor(k.checked_sub(self.ncy));
            let mut down = self.cursor(if y > 0 { Some(k - 1) } else { None });
            let mut diag = self.cursor(if y > 0 {
                k.checked_sub(self.ncy + 1)
            } else {
                None
            });
            for i in a..b {
                let c = self.cell[i];
                let m = mask_of(c);
                let low = m & 1 == 1;
                let differs = if low { !m } else { m };
                if differs & 0b10110 == 0 {
                    continue;
                }
                let z = (c & Z_MASK) as usize;
                let (zu, zl) = (z as u32, (z as u32).saturating_sub(1));
                // Cells below the row above: L, D at z - 1 before z.
                let l0 = left.at(self, zl);
                let l1 = left.at(self, zu);
                let d0 = down.at(self, zl);
                let d1 = down.at(self, zu);
                if differs >> 1 & 1 == 1 {
                    let v = [
                        self.vertex(d0, 3),
                        self.vertex(i - 1, 2),
                        self.vertex(i, 0),
                        self.vertex(d1, 1),
                    ];
                    put(quads, n, v, low);
                    hits[n] = rays[0].crossing(y, z, x, low);
                    n += 1;
                }
                if differs >> 2 & 1 == 1 {
                    let v = [
                        self.vertex(l0, 4 + 3),
                        self.vertex(l1, 4 + 1),
                        self.vertex(i, 4),
                        self.vertex(i - 1, 4 + 2),
                    ];
                    put(quads, n, v, low);
                    hits[n] = rays[1].crossing(x, z, y, low);
                    n += 1;
                }
                if differs >> 4 & 1 == 1 {
                    let g = diag.at(self, zu);
                    let v = [
                        self.vertex(g, 8 + 3),
                        self.vertex(d1, 8 + 2),
                        self.vertex(i, 8),
                        self.vertex(l1, 8 + 1),
                    ];
                    put(quads, n, v, low);
                    hits[n] = rays[2].crossing(x, y, z, low);
                    n += 1;
                }
            }
        }
        debug_assert_eq!(n, hits.len());
    }

    fn vertices_of(
        &self,
        cols: std::ops::Range<usize>,
        s: &Soup,
        hits: &[Hit],
        pos: &mut [Point3],
        tri: &mut [u32],
        pair: &[AtomicU32],
    ) {
        let mut n = 0;
        for k in cols {
            let (x, y) = (k / self.ncy, k % self.ncy);
            let (a, b) = (self.col[k] as usize, self.col[k + 1] as usize);
            if a == b {
                continue;
            }
            let last_y = y + 1 == self.ncy;
            let last_x = x + 1 == self.ncx;
            // The cells owning this cell's edges: columns by dx | dy << 1.
            let mut near = [
                self.cursor(Some(k)),
                self.cursor(if last_x { None } else { Some(k + self.ncy) }),
                self.cursor(if last_y { None } else { Some(k + 1) }),
                self.cursor(if last_x || last_y {
                    None
                } else {
                    Some(k + self.ncy + 1)
                }),
            ];
            for i in a..b {
                let c = self.cell[i];
                let z = c & Z_MASK;
                let l = self.loops(i);
                let mut sum = [[0i64; 3]; 4];
                let mut count = [0i64; 4];
                let mut pts = [([0i64; 3], NO_TRI); 12];
                // The quad corner in this cell, per crossed edge.
                let mut at = [0u32; 12];
                let lower: [usize; 4] = std::array::from_fn(|k| near[k].at(self, z));
                let upper: [usize; 4] = std::array::from_fn(|k| near[k].at(self, z + 1));
                let org = [x as i64 * FRAC, y as i64 * FRAC, z as i64 * FRAC];
                for e in 0..12 {
                    if l.of[e] == 0xff {
                        continue;
                    }
                    let (axis, d1, d2) = (e / 4, e & 1, e >> 1 & 1);
                    let d = match axis {
                        0 => [0, d1, d2],
                        1 => [d1, 0, d2],
                        _ => [d1, d2, 0],
                    };
                    let owner = if d[2] == 0 { lower } else { upper }[d[0] | d[1] << 1];
                    let om = mask_of(self.cell[owner]);
                    let differs = if om & 1 == 1 { !om } else { om };
                    let rank = match axis {
                        0 => 0,
                        1 => differs >> 1 & 1,
                        _ => (differs >> 1 & 1) + (differs >> 2 & 1),
                    };
                    let quad = self.qfirst[owner] + rank as u32;
                    let c = CORNER[e] as u32;
                    at[e] = 4 * quad + if om & 1 == 1 { c } else { 3 - c };
                    let hit = hits[quad as usize];
                    let mut p: [i64; 3] = std::array::from_fn(|a| org[a] + d[a] as i64 * FRAC);
                    p[axis] = hit.0 as i64;
                    pts[e] = (p, hit.1);
                    let j = l.of[e] as usize;
                    count[j] += 1;
                    for a in 0..3 {
                        sum[j][a] += p[a];
                    }
                }
                for e in 0..12 {
                    if l.of[e] != 0xff {
                        // The side leaving this cell and the one coming in.
                        let g = at[l.next[e] as usize];
                        pair[at[e] as usize].store(g & !3 | (g + 3) & 3, Ordering::Relaxed);
                    }
                }
                for j in 0..l.n as usize {
                    let c = count[j] as f64;
                    let mean = sum[j].map(|x| x as f64 / c);
                    pos[n] = s.point(mean);
                    let mut best = f64::INFINITY;
                    for e in 0..12 {
                        if l.of[e] as usize != j || pts[e].1 == NO_TRI {
                            continue;
                        }
                        let g: f64 = (0..3).map(|a| (pts[e].0[a] as f64 - mean[a]).powi(2)).sum();
                        if g < best {
                            best = g;
                            tri[n] = pts[e].1;
                        }
                    }
                    n += 1;
                }
            }
        }
        debug_assert_eq!(n, pos.len());
    }

    fn cursor(&self, column: Option<usize>) -> Cursor {
        match column {
            Some(k) => Cursor {
                i: self.col[k] as usize,
                end: self.col[k + 1] as usize,
            },
            None => Cursor { i: 0, end: 0 },
        }
    }
}

/// A place in a column's cells, for ascending z.
struct Cursor {
    i: usize,
    end: usize,
}

impl Cursor {
    /// The first cell at `z` or above: the cell at `z` when there is one.
    #[inline]
    fn at(&mut self, c: &Cells, z: u32) -> usize {
        while self.i < self.end && c.cell[self.i] & Z_MASK < z {
            self.i += 1;
        }
        self.i
    }
}

/// Quad `n`: `v` runs counter-clockwise seen from the edge's upper end, so
/// it faces outside as is when the lower end is inside.
#[inline]
fn put(quads: &mut [u32], n: usize, v: [u32; 4], low: bool) {
    let v = if low { v } else { [v[3], v[2], v[1], v[0]] };
    quads[4 * n..4 * n + 4].copy_from_slice(&v);
}

/// Cell slices per parallel block: fixed by the grid, not the threads.
fn block(ncx: usize) -> usize {
    ncx.div_ceil(64).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every corner pattern: each crossed edge is on one loop of 3 or more
    /// edges, and flipping a doubly crossed face splits its loop in two.
    #[test]
    fn loops_of_every_cell() {
        for m in 0..=255u8 {
            let l = trace(m, 0);
            let mut len = [0; 4];
            for axis in 0..3 {
                for c in 0..8usize {
                    if c >> axis & 1 == 1 {
                        continue;
                    }
                    let crossed = (m >> c & 1) != (m >> (c | 1 << axis) & 1);
                    let of = l.of[edge_id(axis, c)];
                    assert_eq!(crossed, of != 0xff, "{m:08b} axis {axis} corner {c}");
                    if crossed {
                        len[of as usize] += 1;
                    }
                }
            }
            for j in 0..l.n as usize {
                assert!(len[j] >= 3, "{m:08b}");
            }
            for f in 0..6 {
                if l.twice >> f & 1 == 1 {
                    let g = trace(m, 1 << f);
                    assert_eq!(g.n, l.n + 1, "{m:08b} face {f}");
                    assert_eq!(g.twice >> f & 1, 0);
                }
            }
        }
    }
}
