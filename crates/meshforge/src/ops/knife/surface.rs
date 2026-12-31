//! Lines over the surface: from point to point, triangle by triangle.

use super::cells::{Cut, Tip};
use super::fan::{pos64, unit, vcross, vdot, vlen, vlerp, vnear, vsub, At, Bit, Fan, Run, N, V};
use super::{KnifeError, Work, MAX_KNIFE_PIECES};
use crate::handles::{EdgeId, FaceId, HalfEdgeId, VertId};
use crate::hash::FxHashMap;
use crate::math::Point3;
use crate::mesh::{Mesh, NONE};
use crate::weights::bvh::{closest_on_tri_f64, Bvh};
use std::cmp::Ordering;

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

    /// `s`, the place of `p`, as the vertex `p` is within the threshold of, or
    /// else the edge: the triangle `p` was found in may have only a diagonal
    /// there, one along the outline or by a corner of it, and a line that ends
    /// on that is loose. (What is near `p` itself counts: what is near `s`
    /// hangs on which diagonal took it.)
    fn outermost(&mut self, s: Spot, p: V, work: &mut Work) -> Result<Spot, KnifeError> {
        if matches!(s, Spot::Vert(_)) {
            return Ok(s);
        }
        let names = self.names(s, Some(p), work)?;
        let at = |s: Spot| match s {
            Spot::Vert(v) => Some((0, pos64(self.mesh, v))),
            Spot::Edge { e, t } => {
                let [a, b] =
                    [0, 1].map(|k| pos64(self.mesh, self.mesh.he[2 * e as usize + k].from));
                Some((1, vlerp(a, b, t as f64 / N as f64)))
            }
            _ => None,
        };
        let all = names.spots.iter().filter_map(|x| {
            let (kind, q) = at(x.0)?;
            Some((kind, vlen(vsub(q, p)), q, x.0)).filter(|x| x.1 <= self.thr)
        });
        let best = all.reduce(|x, y| {
            let off = x.1.total_cmp(&y.1).then_with(|| {
                let first = before(x.2, y.2, 0.0);
                first.map_or(Ordering::Equal, |x| {
                    if x {
                        Ordering::Less
                    } else {
                        Ordering::Greater
                    }
                })
            });
            match x.0.cmp(&y.0).then(off) {
                Ordering::Greater => y,
                _ => x,
            }
        });
        Ok(best.map_or(s, |x| x.3))
    }

    /// The end of a way that has these points, from there on.
    fn tip(&self, mut way: impl Iterator<Item = (u32, u32, At)>) -> Option<Tip> {
        let first = way.next()?;
        let p = self.place(first);
        let mut on = [0.0; 3];
        // (The last piece may be as short as the threshold.)
        for x in way {
            on = vsub(p, self.place(x));
            if vlen(on) > 8.0 * self.thr {
                break;
            }
        }
        let (on, up) = (unit(on), self.facing(first.0));
        Some(Tip { p, on, up })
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

    /// The own normal of face `f`.
    fn facing(&self, f: u32) -> V {
        unit(self.mesh.face_newell(FaceId(f)).map(|x| x as f64))
    }

    /// Of two triangles (by face) at one place, as front and back of a shape
    /// without thickness are, whether `a` is taken before `b`: by their
    /// normals, then by their faces'. `None` if either is as good.
    fn first(&self, a: (u32, u32), b: (u32, u32)) -> Option<bool> {
        before(self.normal(a.0, a.1), self.normal(b.0, b.1), 1e-6)
            .or_else(|| before(self.facing(a.0), self.facing(b.0), 1e-6))
    }

    /// Of two steps as straight, to `a` and to `b`, whether that to `a` is
    /// taken: by [`Walker::first`], as between front and back; on one side, as
    /// all over a flat shape, by which ends nearer to `plane` through `from`,
    /// and last by the place.
    fn rather(&self, a: (u32, u32, At), b: (u32, u32, At), from: V, plane: V) -> bool {
        self.first((a.0, a.1), (b.0, b.1)).unwrap_or_else(|| {
            let [p, q] = [a, b].map(|x| self.place(x));
            let off = |p: V| vdot(vsub(p, from), plane).abs();
            match off(p) - off(q) {
                d if d.abs() > 1e-3 * self.thr => d < 0.0,
                _ => before(p, q, self.thr) == Some(true),
            }
        })
    }

    fn place(&self, x: (u32, u32, At)) -> V {
        self.fans[&x.0].point(self.mesh, x.1 as usize, x.2)
    }

    /// Every name the point `s` has: the vertices and the places on edges and
    /// diagonals within the threshold of it, each reached from the last
    /// through a triangle that has both; and all triangles at any of them.
    /// (`near`: within that of this point, not of `s`.)
    fn names(&mut self, s: Spot, near: Option<V>, work: &mut Work) -> Result<Names, KnifeError> {
        let mut names = Names {
            spots: vec![(s, None)],
            tris: Vec::new(),
        };
        let mut seen: FxHashMap<(u32, u32), ()> = FxHashMap::default();
        let (mut at, mut p, mut i) = (Vec::new(), [0.0; 3], 0);
        while i < names.spots.len() {
            self.around(names.spots[i].0, &mut at, work)?;
            work.step(16 * at.len())?;
            if i == 0 {
                p = near.unwrap_or_else(|| self.place(at[0]));
            }
            for &(f, tri, x) in &at {
                if seen.insert((f, tri), ()).is_some() {
                    continue;
                }
                names.tris.push(((f, tri, x), i));
                // The other names here. (Where a corner is one, all at the
                // sides from it is met there; so it is with this one's own.)
                let fan = &self.fans[&f];
                let k = tri as usize;
                let corner = |c: u32| vlen(vsub(fan.corner(self.mesh, c), p)) <= self.thr;
                let own = |w: u32| match x {
                    At::Corner(c) => fan.wires[w as usize].contains(&c),
                    At::Wire { w: v, .. } => v == w,
                    At::In { .. } => false,
                };
                let corners = fan.tris[k].iter().filter(|&&c| corner(c));
                let sides = fan.sides[k].iter().filter(|&&w| {
                    let ends = fan.wires[w as usize];
                    !own(w) && !ends.iter().any(|&c| corner(c))
                });
                let near = sides.filter_map(|&w| {
                    let [a, b] = fan.wires[w as usize].map(|c| fan.corner(self.mesh, c));
                    let (r, d) = vnear(a, b, p);
                    (d <= self.thr).then(|| fan.on(w, (r * N as f64).round() as i64))
                });
                for b in corners.map(|&c| At::Corner(c)).chain(near) {
                    let spot = self.spot(f, tri, b);
                    if b != x && names.spots.iter().all(|x| x.0 != spot) {
                        work.step(names.spots.len())?;
                        let run = Run::ODD;
                        let hop = (f, Bit { tri, a: x, b, run });
                        names.spots.push((spot, Some((i, hop))));
                    }
                }
            }
            i += 1;
        }
        Ok(names)
    }

    /// From the first of `names` to `i`, after a step of a way that began at
    /// `start` in `out`. If that goes back to the side of the triangle the
    /// step began at, it goes there at once: else, near a corner, the way
    /// could leave that side and come back where it left, there and back.
    fn go_on(&self, names: &Names, i: usize, start: usize, out: &mut Vec<(u32, Bit)>) {
        let had = out.len();
        names.to(i, out);
        if had == start || out.len() == had {
            return;
        }
        let ((f, step), (g, hop)) = (out[had - 1], out[had]);
        let one = (f, step.tri, step.b) == (g, hop.tri, hop.a);
        if one && self.fans[&f].same_side(step.tri as usize, step.a, hop.b) {
            out.remove(had);
            out[had - 1].1.b = hop.b;
            if step.a == hop.b {
                out.remove(had - 1);
            }
        }
    }

    /// Follows the plane through `p` and `q` that stands on the surface from
    /// `p` to `q`; `None` if that way ends before. Every step starts where
    /// the last one ended, so the line has no gaps whatever is rounded.
    ///
    /// The way ends in the first triangle that has a name of `q`: straight
    /// over it, then by way of the names to `q`. A step starts at any name of
    /// where the last one ended. So nothing hangs on which way a triangle no
    /// wider than the threshold faces: no step crosses one, as all its points
    /// have a name on its longest side. (Where there are only such, the names
    /// themselves lead on.)
    ///
    /// Returns whether it got there, and whether the surface faces opposite
    /// ways at `p` and `q`: then it does not say which plane, or which way
    /// round, is meant (see [`Walker::walk`]).
    fn way(
        &mut self,
        p: Spot,
        q: Spot,
        work: &mut Work,
        out: &mut Vec<(u32, Bit)>,
    ) -> Result<(bool, bool), KnifeError> {
        let mut here = self.names(p, None, work)?;
        let goal = self.names(q, None, work)?;
        let normals = [&here, &goal].map(|names| {
            // Each face at the point itself once, by its own normal.
            let own = names.tris.iter().take_while(|x| x.1 == 0);
            let mut fs: Vec<u32> = own.map(|x| x.0 .0).collect();
            fs.dedup();
            let own: Vec<V> = fs.iter().map(|&f| self.facing(f)).collect();
            let sum = own.iter().fold([0.0; 3], |s, n| add(s, *n));
            (
                Some(unit(sum)).filter(|_| vlen(sum) > 0.01 * own.len() as f64),
                own,
            )
        });
        // (On the edge between front and back of a shape without thickness
        // they cancel: the other end says on which side it runs, and if that
        // is on one, too, the lesser of them all.)
        let [(a, own), (b, more)] = normals;
        let least = own
            .into_iter()
            .chain(more)
            .reduce(|x, y| match before(y, x, 1e-6) {
                Some(true) => y,
                _ => x,
            });
        let least = least.unwrap_or([0.0; 3]);
        let (a, b) = (a.or(b).unwrap_or(least), b.or(a).unwrap_or(least));
        let mut n = add(a, b);
        let (from, to) = (self.place(here.tris[0].0), self.place(goal.tris[0].0));
        let dir = unit(vsub(to, from));
        let mut plane = vcross(dir, n);
        let either = vlen(plane) <= 1e-6 || vlen(n) < 0.01;
        if either {
            // (The same from `q` to `p`.)
            n = vsub(a, b);
            plane = vcross(dir, n);
        }
        // (Straight through from one side to the other: every way round is as
        // good, and which plane is left is rounding.)
        if vlen(plane) <= 1e-5 {
            return Ok((false, either));
        }
        let mut plane = unit(plane);
        // A face both are on is crossed straight, also one that faces away from
        // the plane's side: if one triangle has both the way does so anyway.
        let has = |names: &Names, f: u32| names.tris.iter().any(|x| x.0 .0 == f);
        let mut both: Vec<u32> = (here.tris.iter().map(|x| x.0 .0))
            .filter(|&f| has(&goal, f))
            .collect();
        both.dedup();
        let goals: FxHashMap<(u32, u32), usize> = (goal.tris.iter().enumerate())
            .map(|(i, x)| ((x.0 .0, x.0 .1), i))
            .collect();
        let mut heading = dir;
        let start = out.len();
        for _ in 0..8 * self.mesh.num_halfedges() + 16 {
            if out.len() >= MAX_KNIFE_PIECES {
                return Err(KnifeError::TooComplex);
            }
            // (Of two faces back to back that have both points only the first
            // is meant, also where the other gets there in fewer steps.)
            let second = |f: u32| {
                let n = self.facing(f);
                let mut all = here.tris.iter().map(|x| x.0 .0).filter(|&g| g != f);
                all.any(|g| {
                    let m = self.facing(g);
                    vdot(m, n) < -0.999 && before(m, n, 1e-6) == Some(true) && has(&goal, g)
                })
            };
            let last = (here.tris.iter())
                .filter_map(|x| Some((x, goals.get(&(x.0 .0, x.0 .1))?)))
                .filter(|x| !second(x.0 .0 .0))
                .reduce(|x, y| {
                    let [a, b] = [y, x].map(|x| (x.0 .0 .0, x.0 .0 .1));
                    match self.first(a, b) {
                        Some(true) => y,
                        _ => x,
                    }
                });
            if let Some((&((f, tri, a), i), &g)) = last {
                let ((_, _, b), j) = goal.tris[g];
                self.go_on(&here, i, start, out);
                if a != b {
                    let run = Run::ODD;
                    out.push((f, Bit { tri, a, b, run }));
                }
                goal.back(j, out);
                return Ok((true, either));
            }
            work.step(32 * here.tris.len())?;
            // (Snapping to a corner moves the line; aim at the end again.)
            let left = vsub(to, self.place(here.tris[0].0));
            let anew = unit(vcross(left, n));
            if vlen(left) > 8.0 * self.thr && vdot(anew, plane) > 0.99 {
                #[cfg(test)]
                if vlen(vcross(anew, plane)) * vlen(left) > self.thr {
                    super::check::AIMED.set(super::check::AIMED.get() + 1);
                }
                plane = anew;
            }
            let from = self.place(here.tris[0].0);
            let mut best: Option<(f64, V, usize, At)> = None;
            // (Triangles no wider than the threshold only if no other leads on,
            // by how their face lies.)
            for slim in [false, true] {
                for (i, &((f, tri, a), _)) in here.tris.iter().enumerate() {
                    let (fan, k) = (&self.fans[&f], tri as usize);
                    if fan.narrow(self.mesh, k, self.thr) != slim {
                        continue;
                    }
                    let normal = match slim {
                        true => self.facing(f),
                        false => self.normal(f, tri),
                    };
                    let mut on = unit(vcross(normal, plane));
                    if vdot(on, heading) < -0.999 && both.contains(&f) {
                        on = on.map(|x| -x);
                    }
                    let end = fan.onward(self.mesh, k, a, on, self.thr);
                    let long = |b: &At| {
                        let [a, b] = [a, *b].map(|x| fan.point(self.mesh, k, x));
                        vlen(vsub(b, a)) > self.thr
                    };
                    // (A shorter step leads to a name of the same point.)
                    let Some(end) = end.filter(long) else {
                        continue;
                    };
                    let good = vdot(on, heading);
                    let better = |b: &(f64, V, usize, At)| match good - b.0 {
                        d if d.abs() > 1e-6 => d > 0.0,
                        _ => {
                            let (g, k, _) = here.tris[b.2].0;
                            self.rather((f, tri, end), (g, k, b.3), from, plane)
                        }
                    };
                    if (!slim || good > 0.0) && best.as_ref().is_none_or(better) {
                        best = Some((good, on, i, end));
                    }
                }
                if best.is_some() {
                    break;
                }
            }
            let Some((_, on, i, b)) = best else {
                // Only triangles smaller than the threshold here: on to the
                // name farthest ahead.
                let mut far = (1e-3 * self.thr, None);
                for &(x, i) in &here.tris {
                    let d = vsub(self.place(x), from);
                    let ahead = vdot(d, heading) - 0.5 * vdot(d, plane).abs();
                    if ahead > far.0 {
                        far = (ahead, Some((x, i)));
                    }
                }
                let Some(((f, tri, x), i)) = far.1 else {
                    return Ok((false, either));
                };
                self.go_on(&here, i, start, out);
                here = self.names(self.spot(f, tri, x), None, work)?;
                continue;
            };
            let ((f, tri, a), i) = here.tris[i];
            self.go_on(&here, i, start, out);
            let run = Run::ODD;
            out.push((f, Bit { tri, a, b, run }));
            heading = on;
            here = self.names(self.spot(f, tri, b), None, work)?;
        }
        Ok((false, either))
    }

    /// How long a way is, and how far apart its ends are.
    fn length(&self, way: &[(u32, Bit)]) -> (f64, f64) {
        let at = |f: u32, bit: &Bit, x: At| self.place((f, bit.tri, x));
        let step = |(f, x): &(u32, Bit)| vlen(vsub(at(*f, x, x.b), at(*f, x, x.a)));
        let apart = way.first().zip(way.last()).map(|((f, x), (g, y))| {
            let (a, b) = (at(*f, x, x.a), at(*g, y, y.b));
            vlen(vsub(b, a))
        });
        (way.iter().map(step).sum(), apart.unwrap_or(0.0))
    }

    /// The way from `p` to `q`, `None` if there is none. One from `p` and one
    /// from `q` can go round the surface on two sides, as where it faces
    /// opposite ways at the two, or one of them alone may get there. So where
    /// that may be (the way is far longer than the straight line, or there is
    /// none) both are tried, and the shorter is taken. Two that differ by no
    /// more than the threshold are equal, and that from the lesser place is
    /// taken. So the numbers of the mesh have no part in it, nor, but where a
    /// way is just under that length, has which of the two comes first.
    /// Returns whether the surface faced opposite ways.
    fn walk(
        &mut self,
        p: Spot,
        q: Spot,
        work: &mut Work,
        out: &mut Vec<(u32, Bit)>,
    ) -> Result<Option<bool>, KnifeError> {
        let first = out.len();
        let (there, either) = self.way(p, q, work, out)?;
        let (long, apart) = self.length(&out[first..]);
        let far = !there || long > ROUND * apart + self.thr;
        #[cfg(test)]
        let far = far && !super::check::ONCE.get();
        if !either && !far {
            return Ok(there.then_some(false));
        }
        let mut other = Vec::new();
        let (back, _) = self.way(q, p, work, &mut other)?;
        let turn = match (there, back) {
            (false, false) => return Ok(None),
            (true, true) => {
                let more = long - self.length(&other).0;
                let start =
                    |way: &[(u32, Bit)]| way.first().map(|(f, x)| self.place((*f, x.tri, x.a)));
                let (a, b) = (start(&out[first..]), start(&other));
                let first = a.zip(b).and_then(|(a, b)| before(a, b, self.thr));
                more > self.thr || more >= -self.thr && first == Some(false)
            }
            _ => back,
        };
        if turn {
            out.truncate(first);
            out.extend(other.iter().rev().map(|&(f, x)| {
                let (a, b) = (x.b, x.a);
                (f, Bit { a, b, ..x })
            }));
        }
        Ok(Some(either))
    }
}

/// All names of one point (see [`Walker::names`]).
struct Names {
    /// Each with the one before it on the way from the first, by its place
    /// here, and the bit from there.
    #[allow(clippy::type_complexity)]
    spots: Vec<(Spot, Option<(usize, (u32, Bit))>)>,
    /// Triangles, what the point is in each, and which of `spots` that is.
    tris: Vec<((u32, u32, At), usize)>,
}

impl Names {
    /// The way from name `i` back to the first.
    fn back(&self, mut i: usize, out: &mut Vec<(u32, Bit)>) {
        while let Some((up, (f, bit))) = self.spots[i].1 {
            let (a, b) = (bit.b, bit.a);
            out.push((f, Bit { a, b, ..bit }));
            i = up;
        }
    }

    /// The way from the first name to `i`.
    fn to(&self, i: usize, out: &mut Vec<(u32, Bit)>) {
        let first = out.len();
        self.back(i, out);
        out[first..].reverse();
        for (_, bit) in &mut out[first..] {
            (bit.a, bit.b) = (bit.b, bit.a);
        }
    }
}

fn add(a: V, b: V) -> V {
    std::array::from_fn(|k| a[k] + b[k])
}

/// A way more than so many times as long as the straight line may go round the
/// far side. (Half round a ball is 1.57.)
const ROUND: f64 = 1.5;

/// Whether `a` is the lesser of two places or directions; `None` if they are
/// the same but for `play`.
fn before(a: V, b: V, play: f64) -> Option<bool> {
    let d = (0..3).map(|k| a[k] - b[k]).find(|d| d.abs() > play);
    d.map(|d| d < 0.0)
}

/// The triangle nearest to `p` and what of it is. Of several as near the one
/// with the lesser place, there the one with the lesser normal, its own or
/// its face's (`facing`): which it is does not hang on how the mesh is
/// numbered.
fn nearest(
    bvh: &Bvh,
    p: Point3,
    facing: impl Fn(u32) -> V,
    thr: f64,
    work: &mut Work,
) -> Result<(usize, V), KnifeError> {
    let hit = bvh
        .closest_point_f64(p, f32::INFINITY)
        .ok_or(KnifeError::NoFaces)?;
    let q = p.map(|x| x as f64);
    let mut all: Vec<(f64, V, [V; 3], u32)> = Vec::new();
    // (That is rounded to f32, by less than the threshold.)
    let near = (hit.dist2 as f64).sqrt() * (1.0 + 1e-6) + thr;
    bvh.for_each_within(p, near as f32, |t, c| {
        let c = c.map(|x| x.map(|x| x as f64));
        let on = closest_on_tri_f64(q, c[0], c[1], c[2]).0;
        all.push((vlen(vsub(on, q)), on, c, t));
    });
    work.step(4 * all.len())?;
    let least = (all.iter())
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map_or((0.0, [0.0; 3]), |x| (x.0, x.1));
    let size = (q.iter().chain(&hit.point.map(|x| x as f64))).fold(0.0f64, |m, x| m.max(x.abs()));
    // (Front and back at one place are as near but for the rounding of their
    // corners: the nearest place is on both, up to that. Their own nearest
    // ones are farther apart the farther off `p` is. Elsewhere a surface may
    // be as near by chance alone.)
    let step = 2.0 * f32::EPSILON as f64 * size;
    all.retain(|&(d, _, [a, b, c], _)| {
        let on = closest_on_tri_f64(least.1, a, b, c).0;
        d - least.0 <= 64.0 * f64::EPSILON * size || vlen(vsub(on, least.1)) <= step
    });
    let normal = |[a, b, c]: [V; 3]| unit(vcross(vsub(b, a), vsub(c, a)));
    all.sort_unstable_by_key(|x| x.3);
    let best = all.into_iter().reduce(|x, y| {
        let first = before(y.1, x.1, thr).or(before(normal(y.2), normal(x.2), 1e-6));
        match first.or_else(|| before(facing(y.3), facing(x.3), 1e-6)) {
            Some(true) => y,
            _ => x,
        }
    });
    best.map(|x| (x.3 as usize, x.1)).ok_or(KnifeError::NoFaces)
}

/// The bits of the line through `points`, by face, how many of its steps
/// could go either way round (see [`Walker::walk`]), and how long the way is
/// in all: that hangs on no diagonal, unlike what is left of it once it is
/// joined and cut.
pub(super) fn cuts(
    mesh: &Mesh,
    points: &[Point3],
    closed: bool,
    thr: f64,
) -> Result<(Vec<Cut>, usize, f64), KnifeError> {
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
        let (t, p) = nearest(&bvh, p, |t| walker.facing(face(t as usize)), thr, &mut work)?;
        if spots.last().is_some_and(|x| vlen(vsub(x.1, p)) <= thr) {
            continue;
        }
        // Which triangle of its face: they come one after the other.
        let f = face(t);
        let n = mesh.face_degree(FaceId(f));
        work.step(4 * n)?;
        let first = (t.saturating_sub(n)..=t).find(|&k| face(k) == f);
        let tri = (t - first.expect("itself")) as u32;
        walker.fan(f, &mut work)?;
        let spot = walker.locate(f, tri, p, i as u32);
        spots.push((i, p, walker.outermost(spot, p, &mut work)?));
    }
    drop(bvh);
    while closed && spots.len() > 1 && vlen(vsub(spots[0].1, spots[spots.len() - 1].1)) <= thr {
        spots.pop();
    }
    let mut bits: Vec<(u32, Bit)> = Vec::new();
    let mut either = 0;
    let n = spots.len();
    for i in 0..if closed && n > 1 { n } else { n - 1 } {
        let (p, q) = (&spots[i], &spots[(i + 1) % n]);
        if p.2 != q.2 {
            // (What two steps share at a drawn point stays, however short: the
            // point may be all that ties the line to the outline.)
            let way = walker.walk(p.2, q.2, &mut work, &mut bits)?;
            either += usize::from(way.ok_or(KnifeError::OffSurface(p.0))?);
        }
    }
    let long = walker.length(&bits).0;
    let ends = |(f, x): &(u32, Bit)| [(*f, x.tri, x.a), (*f, x.tri, x.b)];
    let back = |x: &(u32, Bit)| {
        let [a, b] = ends(x);
        [b, a]
    };
    let mut tips = Vec::new();
    if !closed {
        tips.extend(walker.tip(bits.iter().flat_map(ends)));
        tips.extend(walker.tip(bits.iter().rev().flat_map(back)));
    }
    let mut fans = walker.fans;
    bits.sort_by_key(|x| x.0);
    let cuts = (bits.chunk_by(|a, b| a.0 == b.0))
        .map(|own| {
            let fan = fans.remove(&own[0].0).expect("walked over");
            let bits = by_corners(mesh, &fan, own.iter().map(|x| x.1).collect(), thr);
            let tips = tips.clone();
            Cut { fan, bits, tips }
        })
        .collect();
    Ok((cuts, either, long))
}

/// The bits with those along the longest side of a triangle no wider than the
/// threshold, and those across it, led along its other two sides, over the
/// corner between.
///
/// A face with a corner on a straight side can have such triangles, with a
/// diagonal along that side. The line may then run along the edges there one
/// way and along the diagonal, or across the triangle, the other way: the two
/// did not cancel, and what is between them became a part without width.
fn by_corners(mesh: &Mesh, fan: &Fan, bits: Vec<Bit>, thr: f64) -> Vec<Bit> {
    // Of each such triangle its longest side, if that is a diagonal; for
    // equal ones the last, so that each side led to comes before.
    let mut over: Vec<Option<usize>> = vec![None; fan.wires.len()];
    let mut thin = vec![false; fan.tris.len()];
    for k in (0..fan.tris.len()).filter(|&k| fan.narrow(mesh, k, thr)) {
        let long = |w: u32| {
            let [a, b] = fan.wires[w as usize].map(|c| fan.corner(mesh, c));
            vlen(vsub(b, a))
        };
        let most = (0..3).max_by(|&a, &b| {
            let [a, b] = [a, b].map(|s| fan.sides[k][s]);
            long(a).total_cmp(&long(b)).then(a.cmp(&b))
        });
        let s = most.expect("three sides");
        let w = fan.sides[k][s];
        if !fan.is_edge(w) {
            thin[k] = true;
            over[w as usize].get_or_insert(k);
        }
    }
    lead_over(fan, |c| fan.corner(mesh, c), bits, &over, &thin)
}

/// The bits along a wire that a triangle is `over` led along that one's other
/// two sides, and those across a `thin` one, too: each point to the nearest
/// one there, the corners being `at`.
pub(super) fn lead_over(
    fan: &Fan,
    at: impl Fn(u32) -> V,
    bits: Vec<Bit>,
    over: &[Option<usize>],
    thin: &[bool],
) -> Vec<Bit> {
    if !thin.contains(&true) {
        return bits;
    }
    let on = |w: u32, x: At| match x {
        At::Corner(c) => fan.wires[w as usize].contains(&c),
        At::Wire { w: v, .. } => v == w,
        At::In { .. } => false,
    };
    let along = |b: &Bit| {
        let own = fan.sides[b.tri as usize].iter();
        own.copied().find(|&w| on(w, b.a) && on(w, b.b))
    };
    let mut out = Vec::with_capacity(bits.len());
    let mut open = bits;
    open.reverse();
    while let Some(bit) = open.pop() {
        let inside = [bit.a, bit.b].iter().any(|x| matches!(x, At::In { .. }));
        // The triangle, for a bit along a side the one over that.
        let k = match along(&bit) {
            Some(w) => over[w as usize],
            None => Some(bit.tri as usize).filter(|&k| thin[k] && !inside),
        };
        let Some(k) = k else {
            out.push(bit);
            continue;
        };
        let s = (0..3).find(|&s| over[fan.sides[k][s] as usize] == Some(k));
        let Some(s) = s else {
            // (Beside another such triangle with the same longest side.)
            out.push(bit);
            continue;
        };
        let two = [1, 2].map(|i| fan.sides[k][(s + i) % 3]);
        let corner = At::Corner(fan.tris[k][(s + 2) % 3]);
        let tri = k as u32;
        let to = |x: At| {
            if two.iter().any(|&w| on(w, x)) {
                return x;
            }
            let (c, by) = (fan.tris[k].map(&at), fan.coords(k, x));
            let by = Fan::shares(by.map(|x| x as f64));
            let p = std::array::from_fn(|i| (0..3).map(|j| by[j] * c[j][i]).sum());
            let near = two.map(|w| {
                let [a, b] = fan.wires[w as usize].map(&at);
                let (r, d) = vnear(a, b, p);
                (d, fan.on(w, (r * N as f64).round() as i64))
            });
            near[usize::from(near[1].0 < near[0].0)].1
        };
        let (a, b) = (to(bit.a), to(bit.b));
        let ways = if two.iter().any(|&w| on(w, a) && on(w, b)) {
            vec![[a, b]]
        } else {
            vec![[a, corner], [corner, b]]
        };
        for [a, b] in [[bit.a, a], [b, bit.b]] {
            if a != b {
                out.push(Bit { tri, a, b, ..bit });
            }
        }
        for [a, b] in ways {
            if a != b {
                open.push(Bit { tri, a, b, ..bit });
            }
        }
    }
    out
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
