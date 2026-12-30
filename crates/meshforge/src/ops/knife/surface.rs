//! Lines over the surface: from point to point, triangle by triangle.

use super::cells::Cut;
use super::fan::{pos64, unit, vcross, vdot, vlen, vnear, vsub, At, Bit, Fan, Run, N, V};
use super::{KnifeError, Work, MAX_KNIFE_PIECES};
use crate::handles::{EdgeId, FaceId, HalfEdgeId, VertId};
use crate::hash::FxHashMap;
use crate::math::Point3;
use crate::mesh::{Mesh, NONE};
use crate::weights::bvh::Bvh;

/// A point on the surface, the same from all triangles it is on.
#[derive(Clone, Copy, PartialEq)]
enum Spot {
    Vert(u32),
    /// Steps along an edge.
    Edge {
        e: u32,
        t: i64,
    },
    /// Steps along a diagonal of a face.
    Inner {
        f: u32,
        w: u32,
        t: i64,
    },
    /// Inside a triangle of a face.
    In {
        f: u32,
        tri: u32,
        at: At,
    },
}

/// The faces seen so far as their triangles.
struct Walker<'a> {
    mesh: &'a Mesh,
    thr: f64,
    fans: FxHashMap<u32, Fan>,
}

impl Walker<'_> {
    fn fan(&mut self, f: u32, work: &mut Work) -> Result<&Fan, KnifeError> {
        if !self.fans.contains_key(&f) {
            work.step(16 * self.mesh.face_degree(FaceId(f)))?;
            self.fans.insert(f, Fan::new(self.mesh, f));
        }
        Ok(&self.fans[&f])
    }

    /// The point `x` of triangle `tri` of face `f`.
    fn spot(&self, f: u32, tri: u32, x: At) -> Spot {
        let fan = &self.fans[&f];
        match x {
            At::Corner(c) => Spot::Vert(fan.vs[c as usize]),
            At::Wire { w, t } if fan.is_edge(w) => Spot::Edge {
                e: fan.hs[w as usize] >> 1,
                t,
            },
            At::Wire { w, t } => Spot::Inner { f, w, t },
            At::In { .. } => Spot::In { f, tri, at: x },
        }
    }

    /// The vertex, side or inside of a triangle at `p`.
    fn locate(&self, f: u32, tri: u32, p: V, key: u32) -> Spot {
        let fan = &self.fans[&f];
        let k = tri as usize;
        let c = fan.tris[k].map(|c| fan.corner(self.mesh, c));
        let mut best = (self.thr, None);
        for (c, &at) in fan.tris[k].iter().zip(&c) {
            let d = vlen(vsub(p, at));
            if d <= best.0 {
                best = (d, Some(At::Corner(*c)));
            }
        }
        if best.1.is_none() {
            for &w in &fan.sides[k] {
                let [a, b] = fan.wires[w as usize].map(|c| fan.corner(self.mesh, c));
                let (r, d) = vnear(a, b, p);
                if d <= best.0 {
                    best = (d, Some(fan.on(w, (r * N as f64).round() as i64)));
                }
            }
        }
        let at = best.1.unwrap_or_else(|| {
            let (a, b, q) = (vsub(c[1], c[0]), vsub(c[2], c[0]), vsub(p, c[0]));
            let n = vcross(a, b);
            let part = |x: V| ((vdot(x, n) / vdot(n, n) * N as f64).round() as i64).clamp(1, N - 2);
            let x = part(vcross(q, b));
            let y = part(vcross(a, q)).min(N - 1 - x);
            At::In { key, x, y }
        });
        self.spot(f, tri, at)
    }

    /// The triangles at a point, and what it is in each.
    fn around(
        &mut self,
        s: Spot,
        out: &mut Vec<(u32, u32, At)>,
        work: &mut Work,
    ) -> Result<(), KnifeError> {
        out.clear();
        match s {
            Spot::Vert(v) => {
                let faces: Vec<u32> = self.mesh.vertex_faces(VertId(v)).map(|f| f.0).collect();
                for f in faces {
                    let fan = self.fan(f, work)?;
                    for (k, t) in (0..).zip(&fan.tris) {
                        let own = t.iter().filter(|&&c| fan.vs[c as usize] == v);
                        out.extend(own.map(|&c| (f, k, At::Corner(c))));
                    }
                    let n = 4 * fan.tris.len();
                    work.step(n)?;
                }
            }
            Spot::Edge { e, t } => {
                for h in [2 * e, 2 * e + 1] {
                    let f = self.mesh.he[h as usize].face;
                    if f != NONE {
                        let fan = self.fan(f, work)?;
                        let w = fan.hs.iter().position(|&x| x == h).expect("its edge") as u32;
                        out.push((f, fan.at[w as usize][0], At::Wire { w, t }));
                    }
                }
            }
            Spot::Inner { f, w, t } => {
                let two = self.fan(f, work)?.at[w as usize];
                out.extend(two.map(|k| (f, k, At::Wire { w, t })));
            }
            Spot::In { f, tri, at } => out.push((f, tri, at)),
        }
        Ok(())
    }

    fn normal(&self, f: u32, tri: u32) -> V {
        let fan = &self.fans[&f];
        let [a, b, c] = fan.tris[tri as usize].map(|c| fan.corner(self.mesh, c));
        unit(vcross(vsub(b, a), vsub(c, a)))
    }

    fn place(&self, x: (u32, u32, At)) -> V {
        self.fans[&x.0].point(self.mesh, x.1 as usize, x.2)
    }

    /// Follows the plane through `p` and `q` that stands on the surface from
    /// `p` to `q`; `None` if that way ends before. Every step starts where
    /// the last one ended, so the line has no gaps whatever is rounded.
    fn walk(
        &mut self,
        p: Spot,
        q: Spot,
        work: &mut Work,
        out: &mut Vec<(u32, Bit)>,
    ) -> Result<Option<()>, KnifeError> {
        let (mut at, mut goal) = (Vec::new(), Vec::new());
        let mut n = [0.0; 3];
        for (s, list) in [(p, &mut at), (q, &mut goal)] {
            self.around(s, list, work)?;
            // Each face once, by its own normal.
            let mut fs: Vec<u32> = list.iter().map(|x| x.0).collect();
            fs.dedup();
            let own = fs.iter().fold([0.0; 3], |s, &f| {
                let n = unit(self.mesh.face_newell(FaceId(f)).map(|x| x as f64));
                std::array::from_fn(|k| s[k] + n[k])
            });
            let own = unit(own);
            n = std::array::from_fn(|k| n[k] + own[k]);
        }
        let to = self.place(goal[0]);
        let dir = unit(vsub(to, self.place(at[0])));
        let mut plane = vcross(dir, n);
        if vlen(plane) <= 1e-6 {
            plane = vcross(dir, self.normal(at[0].0, at[0].1));
        }
        if vlen(plane) <= 1e-6 {
            return Ok(None);
        }
        let mut plane = unit(plane);
        goal.sort_unstable_by_key(|x| (x.0, x.1));
        let mut heading = dir;
        let mut last = (NONE, NONE);
        for _ in 0..8 * self.mesh.num_halfedges() + 16 {
            let mut best: Option<(f64, V, (u32, u32, At), At, bool)> = None;
            work.step(32 * at.len())?;
            // (Snapping to a corner moves the line; aim at the end again.)
            let left = vsub(to, self.place(at[0]));
            let anew = unit(vcross(left, n));
            if vlen(left) > 8.0 * self.thr && vdot(anew, plane) > 0.99 {
                plane = anew;
            }
            for &x in at.iter().filter(|x| (x.0, x.1) != last) {
                let (f, k, from) = x;
                let narrow = self.fans[&f].narrow(self.mesh, k as usize, self.thr);
                // (Over a triangle without width on as before.)
                let on = match narrow {
                    true => heading,
                    false => unit(vcross(self.normal(f, k), plane)),
                };
                let own = goal.binary_search_by_key(&(f, k), |g| (g.0, g.1));
                let own = own.ok().map(|i| goal[i].2);
                let mut near = false;
                let ahead = vdot(vsub(to, self.place(x)), on) > -self.thr;
                let (end, there) = match own.filter(|&g| g != from && ahead) {
                    Some(g) => (g, true),
                    None => {
                        let (fan, k) = (&self.fans[&f], k as usize);
                        let place = |x: At| fan.point(self.mesh, k, x);
                        let start = place(from);
                        let end = if narrow {
                            // To its other side, but not back or aside.
                            fan.beside(self.mesh, k, from, start).filter(|&x| {
                                let d = vsub(place(x), start);
                                vdot(d, on) >= -self.thr && vdot(d, plane).abs() <= 2.0 * self.thr
                            })
                        } else {
                            fan.onward(self.mesh, k, from, on, self.thr)
                        };
                        // Past the end, which is in a triangle beside this
                        // one too narrow to tell: over to that.
                        let far = |x: At| vlen(vsub(place(x), to));
                        let aside = end
                            .filter(|&x| ahead && vnear(start, place(x), to).1 <= self.thr)
                            .and_then(|_| fan.beside(self.mesh, k, from, to))
                            .filter(|&x| far(x) <= 2.0 * self.thr);
                        match aside.or(end) {
                            Some(end) => {
                                near = aside.is_some();
                                (end, false)
                            }
                            None => continue,
                        }
                    }
                };
                let first = if there {
                    4.0
                } else if near {
                    2.0
                } else {
                    0.0
                };
                let good = vdot(on, heading) + first - if narrow { 0.5 } else { 0.0 };
                if best.as_ref().is_none_or(|b| good > b.0) {
                    best = Some((good, on, x, end, there));
                }
            }
            let Some((_, on, (f, tri, a), b, there)) = best else {
                #[cfg(test)]
                {
                    println!("STUCK to {to:?} heading {heading:?} plane {plane:?} last {last:?}");
                    for &x in &at {
                        let c = self.fans[&x.0].tris[x.1 as usize]
                            .map(|c| self.fans[&x.0].corner(self.mesh, c));
                        println!(" {x:?} at {:?} of {c:?}", self.place(x));
                    }
                    println!(
                        " path {:?} goal {goal:?}",
                        &out[out.len().saturating_sub(12)..]
                    );
                }
                return Ok(None);
            };
            if out.len() >= MAX_KNIFE_PIECES {
                return Err(KnifeError::TooComplex);
            }
            let run = Run::ODD;
            out.push((f, Bit { tri, a, b, run }));
            let next = self.spot(f, tri, b);
            if there || next == q {
                return Ok(Some(()));
            }
            // (From a corner the way may lead on along the same triangle.)
            last = match next {
                Spot::Vert(_) => (NONE, NONE),
                _ => (f, tri),
            };
            heading = on;
            self.around(next, &mut at, work)?;
        }
        Ok(None)
    }
}

/// The bits of the line through `points`, by face.
pub(super) fn cuts(
    mesh: &Mesh,
    points: &[Point3],
    closed: bool,
    thr: f64,
) -> Result<Vec<Cut>, KnifeError> {
    let tris = mesh.triangulate();
    let ids: Vec<[u32; 3]> = tris
        .iter()
        .map(|t| t.map(|h| mesh.he[h.index()].from))
        .collect();
    let face = |t: usize| mesh.he[tris[t][0].index()].face;
    let bvh = Bvh::new(mesh.positions(), &ids);
    let mut work = Work::new();
    let mut walker = Walker {
        mesh,
        thr,
        fans: FxHashMap::default(),
    };
    // The points on the surface, but for those on top of the last one.
    let mut spots: Vec<(usize, V, Spot)> = Vec::with_capacity(points.len());
    for (i, &p) in points.iter().enumerate() {
        let hit = bvh
            .closest_point_f64(p, f32::INFINITY)
            .ok_or(KnifeError::NoFaces)?;
        let p = hit.point.map(|x| x as f64);
        if spots.last().is_some_and(|x| vlen(vsub(x.1, p)) <= thr) {
            continue;
        }
        // Which triangle of its face: they come one after the other.
        let t = hit.tri as usize;
        let f = face(t);
        let n = mesh.face_degree(FaceId(f));
        work.step(4 * n)?;
        let first = (t.saturating_sub(n)..=t).find(|&k| face(k) == f);
        let tri = (t - first.expect("itself")) as u32;
        walker.fan(f, &mut work)?;
        spots.push((i, p, walker.locate(f, tri, p, i as u32)));
    }
    drop(bvh);
    while closed && spots.len() > 1 && vlen(vsub(spots[0].1, spots[spots.len() - 1].1)) <= thr {
        spots.pop();
    }
    let mut bits = Vec::new();
    let n = spots.len();
    for i in 0..if closed && n > 1 { n } else { n - 1 } {
        let (p, q) = (&spots[i], &spots[(i + 1) % n]);
        if p.2 != q.2 {
            (walker.walk(p.2, q.2, &mut work, &mut bits)?).ok_or(KnifeError::OffSurface(p.0))?;
        }
    }
    let mut fans = walker.fans;
    bits.sort_by_key(|x| x.0);
    Ok((bits.chunk_by(|a, b| a.0 == b.0))
        .map(|own| Cut {
            fan: fans.remove(&own[0].0).expect("walked over"),
            bits: own.iter().map(|x| x.1).collect(),
        })
        .collect())
}

/// The faces on the smaller side (by area) of a closed line that runs along
/// `edges` an odd number of times, ascending; none if it does not part the
/// surface.
pub(super) fn smaller_side(mesh: &Mesh, edges: &[EdgeId]) -> Vec<FaceId> {
    let mut wall = vec![false; mesh.he.len() / 2];
    for e in edges {
        wall[e.index()] = true;
    }
    // From one side of the line to the other over every wall.
    let mut part = vec![0u8; mesh.f_he.len()];
    let mut sides: [(f64, Vec<FaceId>); 2] = Default::default();
    let mut open: Vec<u32> = Vec::new();
    for e in edges {
        let f = mesh.he[2 * e.index()].face;
        if f == NONE || part[f as usize] != 0 {
            continue;
        }
        part[f as usize] = 1;
        open.push(f);
        while let Some(f) = open.pop() {
            let own = part[f as usize];
            let side = &mut sides[own as usize - 1];
            side.0 += mesh.face_area(FaceId(f)) as f64;
            side.1.push(FaceId(f));
            for h in mesh.face_halfedges(FaceId(f)) {
                let g = mesh.he[HalfEdgeId(h.0 ^ 1).index()].face;
                if g == NONE {
                    continue;
                }
                let to = if wall[h.index() >> 1] { 3 - own } else { own };
                match part[g as usize] {
                    0 => {
                        part[g as usize] = to;
                        open.push(g);
                    }
                    x if x != to => return Vec::new(),
                    _ => {}
                }
            }
        }
    }
    let [a, b] = sides;
    let mut small = if a.0 <= b.0 { a.1 } else { b.1 };
    small.sort_unstable();
    small
}
