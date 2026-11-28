//! The card builder: strands -> clumps -> sub-clumps -> tier budget ->
//! ribbons -> cleanup -> rig.

use super::cleanup::{self, GuideShell};
use super::geom::{bbox, dist, lerp3, smoothstep, Surface};
use super::lod::{self, Unit, NS};
use super::rig;
use super::{Card, CardKind, CardOptions, CardsReport, Guides, HairCards, Scalp, StrandRoot};
use crate::math::{add, cross, dot, normalize, scale, sub, Point3, Vec3};
use std::collections::BTreeMap;

/// Wall clock where the target has one (`wasm32-unknown-unknown` does not).
pub(crate) struct Clock {
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    t: std::time::Instant,
}

impl Clock {
    pub(crate) fn start() -> Clock {
        Clock {
            #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
            t: std::time::Instant::now(),
        }
    }
    // On wasm32-unknown-unknown nothing is pushed (no clock).
    #[allow(unused_variables, clippy::ptr_arg)]
    pub(crate) fn lap(&mut self, name: &'static str, out: &mut Vec<(&'static str, f32)>) {
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        {
            let now = std::time::Instant::now();
            out.push((name, (now - self.t).as_secs_f32() * 1e3));
            self.t = now;
        }
    }
}

/// A strand ready for the builder: re-rooted and resampled.
pub(crate) struct Prepared {
    pub root: StrandRoot,
    pub normal: Vec3,
    /// NS samples, uniform in arc length, first = root point.
    pub samples: Vec<Point3>,
    /// Width at each sample.
    pub width: Vec<f32>,
    /// Original points (first replaced by the root point).
    pub points: Vec<Point3>,
    pub point_width: Vec<f32>,
    pub length: f32,
    pub clump: u32,
}

fn resample(points: &[Point3], widths: &[f32], n: usize) -> (Vec<Point3>, Vec<f32>) {
    let mut cum = vec![0.0f32; points.len()];
    for i in 1..points.len() {
        cum[i] = cum[i - 1] + dist(points[i - 1], points[i]);
    }
    let total = *cum.last().unwrap_or(&0.0);
    let mut out = Vec::with_capacity(n);
    let mut wout = Vec::with_capacity(n);
    let mut seg = 0usize;
    for k in 0..n {
        let s = total * k as f32 / (n - 1) as f32;
        while seg + 2 < points.len() && cum[seg + 1] < s {
            seg += 1;
        }
        let l = cum[seg + 1] - cum[seg];
        let t = if l > 0.0 { ((s - cum[seg]) / l).clamp(0.0, 1.0) } else { 0.0 };
        out.push(lerp3(points[seg], points[seg + 1], t));
        wout.push(widths[seg] + (widths[seg + 1] - widths[seg]) * t);
    }
    (out, wout)
}

/// Re-roots and resamples the strands. Returns them and the re-root count.
pub(crate) fn prepare(guides: &Guides, scalp: &Surface, kinds: &[String], center: Point3) -> (Vec<Prepared>, u32) {
    let mut out = Vec::new();
    let mut rerooted = 0u32;
    let mut buf = Vec::new();
    for s in &guides.strands {
        if !kinds.is_empty() && !kinds.contains(&s.kind) {
            continue;
        }
        if s.points.len() < 2 || s.points.iter().flatten().any(|c| !c.is_finite()) {
            continue;
        }
        let ntri = scalp.tris.len() as u32;
        let given = s.root.filter(|r| r.tri < ntri && r.bary.iter().all(|b| b.is_finite()));
        let (root, rp) = match given {
            Some(r) => {
                let sum = r.bary[0] + r.bary[1] + r.bary[2];
                let b = if sum.abs() > 1e-6 { [r.bary[0] / sum, r.bary[1] / sum, r.bary[2] / sum] } else { [1.0 / 3.0; 3] };
                let rr = StrandRoot { tri: r.tri, bary: b };
                (rr, scalp.point_at(r.tri, b))
            }
            None => match scalp.closest(s.points[0], &mut buf) {
                Some(h) => {
                    rerooted += 1;
                    (StrandRoot { tri: h.tri, bary: h.bary }, h.point)
                }
                None => (StrandRoot { tri: 0, bary: [1.0, 0.0, 0.0] }, s.points[0]),
            },
        };
        let normal = if scalp.tris.is_empty() {
            normalize(sub(rp, center))
        } else {
            scalp.normal_at(root.tri, root.bary)
        };
        let mut points = s.points.clone();
        points[0] = rp;
        let pw: Vec<f32> = (0..points.len()).map(|i| s.width_at(i).max(0.0)).collect();
        let (samples, width) = resample(&points, &pw, NS);
        let length: f32 = points.windows(2).map(|w| dist(w[0], w[1])).sum();
        if length <= 1e-5 {
            continue;
        }
        out.push(Prepared {
            root,
            normal,
            samples,
            width,
            points,
            point_width: pw,
            length,
            clump: s.clump,
        });
    }
    (out, rerooted)
}

fn unit_of(members: Vec<u32>, st: &[Prepared]) -> Unit {
    let mut center = vec![[0.0f32; 3]; NS];
    for &m in &members {
        for i in 0..NS {
            center[i] = add(center[i], st[m as usize].samples[i]);
        }
    }
    let inv = 1.0 / members.len().max(1) as f32;
    for c in &mut center {
        *c = scale(*c, inv);
    }
    Unit {
        clump: members.iter().map(|&m| st[m as usize].clump).min().unwrap_or(0),
        npts: members.iter().map(|&m| st[m as usize].points.len() as u32).max().unwrap_or(2),
        members,
        center,
    }
}

/// Widest spread of a unit: (sample index, width, farthest member).
fn spread(u: &Unit, st: &[Prepared]) -> (usize, f32, u32) {
    let mut best = (0usize, 0.0f32, u.members[0]);
    for i in 0..NS {
        for &m in &u.members {
            let w = 2.0 * dist(st[m as usize].samples[i], u.center[i]) + st[m as usize].width[i];
            if w > best.1 {
                best = (i, w, m);
            }
        }
    }
    best
}

/// Splits a unit at the median of its members along its widest spread.
fn split(u: &Unit, st: &[Prepared]) -> (Unit, Unit) {
    let (i, _, far) = spread(u, st);
    let axis = normalize(sub(st[far as usize].samples[i], u.center[i]));
    let mut ord: Vec<(f32, u32)> = u
        .members
        .iter()
        .map(|&m| (dot(sub(st[m as usize].samples[i], u.center[i]), axis), m))
        .collect();
    ord.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
    let half = ord.len() / 2;
    let mut a: Vec<u32> = ord[..half].iter().map(|x| x.1).collect();
    let mut b: Vec<u32> = ord[half..].iter().map(|x| x.1).collect();
    a.sort_unstable();
    b.sort_unstable();
    (unit_of(a, st), unit_of(b, st))
}

/// Clumps, split until each card is no wider than `max_w`.
fn units(st: &[Prepared], max_w: f32) -> (Vec<Unit>, u32) {
    let mut clumps: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (i, s) in st.iter().enumerate() {
        clumps.entry(s.clump).or_default().push(i as u32);
    }
    let nclumps = clumps.len() as u32;
    let mut out = Vec::new();
    for (_, members) in clumps {
        let mut stack = vec![unit_of(members, st)];
        while let Some(u) = stack.pop() {
            let (_, w, _) = spread(&u, st);
            if u.members.len() < 2 || w <= max_w {
                out.push(u);
                continue;
            }
            let (a, b) = split(&u, st);
            // Second half first on the stack so the first half pops first.
            stack.push(b);
            stack.push(a);
        }
    }
    (out, nclumps)
}

/// More sub-clumps while the budget has room (hero): splits the widest
/// unit until `target` units. Each split replaces a unit in place and
/// appends its second half.
fn split_to(us: &mut Vec<Unit>, st: &[Prepared], target: usize) {
    let mut width: Vec<f32> = us
        .iter()
        .map(|u| if u.members.len() < 2 { -1.0 } else { spread(u, st).1 })
        .collect();
    while us.len() < target {
        let mut best = usize::MAX;
        for i in 0..us.len() {
            if width[i] > 0.0 && (best == usize::MAX || width[i] > width[best]) {
                best = i;
            }
        }
        if best == usize::MAX {
            break;
        }
        let (a, b) = split(&us[best], st);
        let wa = if a.members.len() < 2 { -1.0 } else { spread(&a, st).1 };
        let wb = if b.members.len() < 2 { -1.0 } else { spread(&b, st).1 };
        us[best] = a;
        width[best] = wa;
        us.push(b);
        width.push(wb);
    }
}

/// Head centre and neck pivot of a surface.
pub(crate) fn head_frame(pos: &[Point3]) -> (Point3, Point3, f32) {
    let (lo, hi) = bbox(pos.iter().copied());
    let c = scale(add(lo, hi), 0.5);
    let r = 0.25 * ((hi[0] - lo[0]) + (hi[2] - lo[2]));
    (c, [c[0], lo[1] + 0.1 * (hi[1] - lo[1]), c[2]], r)
}

/// Builds hair cards from guide strands. See the module docs.
pub fn cards_from_guides(guides: &Guides, scalp: &Scalp, opts: &CardOptions) -> HairCards {
    let mut timings = Vec::new();
    let mut clock = Clock::start();
    let scalp_s = Surface::new(&scalp.positions, &scalp.triangles);
    let head_s = opts.head.as_ref().map(|h| Surface::new(&h.positions, &h.triangles));
    let head = head_s.as_ref().unwrap_or(&scalp_s);
    let (bc, pivot, _) = head_frame(head.pos);
    let center = opts.head_center.unwrap_or(bc);
    let (st, rerooted) = prepare(guides, &scalp_s, &opts.kinds, center);
    clock.lap("prepare", &mut timings);

    let tier = opts.tier;
    let max_w = tier.max_card_width(opts.max_card_width);
    let (mut us, nclumps) = units(&st, opts.max_card_width);
    let nunits = us.len() as u32;
    clock.lap("clumps", &mut timings);

    // Budget in strip segments (two triangles each), with the fill reserve.
    let budget = tier.triangle_budget();
    let segments = (budget / 2) as usize;
    let reserve = if opts.fill_gaps { ((segments as f32) * opts.fill_budget.clamp(0.0, 0.9)) as usize } else { 0 };
    let guide_segments = segments - reserve;
    let nat: Vec<usize> = us.iter().map(|u| lod::natural_segments(u, opts.point_tolerance)).collect();
    let total_nat: usize = nat.iter().sum();
    let max_cards = tier.max_cards() as usize;
    if total_nat < guide_segments && us.len() < max_cards {
        // Room to spare: more, narrower sub-clumps (hero).
        let target = (us.len() * guide_segments / total_nat.max(1)).min(max_cards);
        split_to(&mut us, &st, target);
    }
    let nat: Vec<usize> = us.iter().map(|u| lod::natural_segments(u, opts.point_tolerance)).collect();
    let mut k = lod::plan_cards(&nat, guide_segments, max_cards);
    let mut buf = Vec::new();
    let mut nat;
    let mut mins;
    let mut rounds = 0;
    loop {
        if k < us.len() {
            us = lod::merge_to(us, k);
        }
        mins = us
            .iter()
            .map(|u| min_segments(u, head, center, opts.head_clearance, &mut buf))
            .collect::<Vec<_>>();
        nat = us
            .iter()
            .zip(&mins)
            .map(|(u, &m)| lod::natural_segments(u, opts.point_tolerance).max(m))
            .collect::<Vec<_>>();
        if nat.iter().sum::<usize>() <= guide_segments {
            break;
        }
        let need: usize = mins.iter().sum();
        rounds += 1;
        if need <= guide_segments || us.len() <= 1 || rounds >= 6 {
            break;
        }
        // Fewer cards so every card can keep its minimum.
        k = ((us.len() * guide_segments) / need).min(us.len() - 1).max(1);
    }
    let segs = lod::allocate_min(&nat, &mins, guide_segments);
    clock.lap("budget", &mut timings);

    let mut out = HairCards::default();
    let strips = opts.atlas_strips.max(1);
    // Strip by width rank: narrow cards get the first strips.
    let mut widths: Vec<(f32, usize)> = us
        .iter()
        .enumerate()
        .map(|(i, u)| (u.members.len() as f32, i))
        .collect();
    widths.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
    let mut strip_of = vec![0u32; us.len()];
    for (rank, &(_, i)) in widths.iter().enumerate() {
        strip_of[i] = (rank as u64 * strips as u64 / widths.len().max(1) as u64) as u32;
    }
    let keeps: Vec<Vec<usize>> = us
        .iter()
        .enumerate()
        .map(|(ui, u)| lod::refine_around(&u.center, Some(center), |count, _| count > segs[ui]))
        .collect();
    for (ui, u) in us.iter().enumerate() {
        ribbon(&mut out, u, &keeps[ui], &st, &scalp_s, center, max_w, strip_of[ui], ui as u32, opts, &mut buf);
    }
    clock.lap("ribbons", &mut timings);

    // Cleanup: shell clamp, then head push-out, then fill cards.
    let shell = GuideShell::new(&st, opts.shell_offset);
    // Push-out can lift rows off the shell and the clamp can pull them
    // back in: alternate twice, push last (crossing the head is worse).
    let all = vec![true; out.cards.len()];
    let (c1, _) = cleanup::clamp_to_shell(&mut out, &shell, head, &all);
    let (p1, pushed1) = cleanup::push_out(&mut out, head, opts.head_clearance, &all);
    let (c2, clamped2) = cleanup::clamp_to_shell(&mut out, &shell, head, &pushed1);
    let (p2, _) = cleanup::push_out(&mut out, head, opts.head_clearance, &clamped2);
    let clamped = c1 + c2;
    let mut pushed = p1 + p2;
    clock.lap("clamp+push", &mut timings);
    let mut fill_cards = 0;
    if opts.fill_gaps && reserve >= 1 {
        // A few rounds: each sees the cards of the last.
        let per = (cleanup::fill_rows(opts) - 1) as usize;
        for _ in 0..3 {
            let left = (reserve / per)
                .saturating_sub(fill_cards as usize)
                .min((tier.max_cards() as usize).saturating_sub(out.cards.len()));
            if left == 0 {
                break;
            }
            let first = out.cards.len();
            let made = cleanup::fill_gaps(&mut out, scalp, &scalp_s, head, &st, opts, max_w, left);
            let todo: Vec<bool> = (0..out.cards.len()).map(|i| i >= first).collect();
            pushed += cleanup::push_out(&mut out, head, opts.head_clearance, &todo).0;
            fill_cards += made;
            if made == 0 {
                break;
            }
        }
    }
    clock.lap("fill", &mut timings);

    let (skeleton, weights, chains) = rig::rig(&mut out, &st, &opts.rig, center, pivot);
    out.skeleton = skeleton;
    out.weights = weights;
    out.report.chains = chains.len() as u32;
    out.chains = chains;
    clock.lap("rig", &mut timings);

    out.report = CardsReport {
        tier: tier.name(),
        budget,
        triangles: out.triangles.len() as u32,
        cards: out.cards.len() as u32,
        fill_cards,
        strands: st.len() as u32,
        clumps: nclumps,
        units: nunits,
        clamped_vertices: clamped,
        pushed_vertices: pushed,
        rerooted,
        chains: out.chains.len() as u32,
        timings_ms: timings,
    };
    out
}

/// Fewest segments whose chords clear the head (a long chord over a curved
/// head cuts through it; lifting it off would pull the card off its
/// guides). Push-out may lift the root segment's far end by at most 2 mm
/// and other segments by 3 mm.
fn min_segments(u: &Unit, head: &Surface, center: Point3, clearance: f32, buf: &mut Vec<u32>) -> usize {
    let cap = (u.npts.max(2) as usize - 1).min(NS - 1);
    for n in 1..cap {
        let k = lod::refine_around(&u.center, Some(center), |count, _| count > n);
        let mut ok = true;
        'seg: for (j, w) in k.windows(2).enumerate() {
            let (a, b) = (u.center[w[0]], u.center[w[1]]);
            for t in [0.05f32, 0.15, 0.3, 0.5, 0.7] {
                let m = lerp3(a, b, t);
                if !head.near(m, clearance) {
                    continue;
                }
                let Some((sd, _)) = head.signed(m, buf) else { continue };
                // Near the root the push-out lifts the root row too (by up
                // to 1.5 mm); further out only the far row moves.
                let (need, limit) = if j == 0 && t <= 0.12 {
                    (cleanup::root_clearance(clearance, t) - sd, 0.0015)
                } else if j == 0 {
                    ((cleanup::root_clearance(clearance, t) - sd) / t, 0.002)
                } else {
                    (clearance - sd, 0.003)
                };
                if need > limit {
                    ok = false;
                    break 'seg;
                }
            }
        }
        if ok {
            return n;
        }
    }
    cap.max(1)
}

/// Appends one ribbon for `u` through the kept centreline samples.
#[allow(clippy::too_many_arguments)]
fn ribbon(
    out: &mut HairCards,
    u: &Unit,
    keep: &[usize],
    st: &[Prepared],
    scalp: &Surface,
    center: Point3,
    max_w: f32,
    strip: u32,
    index: u32,
    opts: &CardOptions,
    buf: &mut Vec<u32>,
) {
    // Re-root the card on the scalp.
    let (root, rp, n0) = match scalp.closest(u.center[0], buf) {
        Some(h) => (StrandRoot { tri: h.tri, bary: h.bary }, h.point, scalp.normal_at(h.tri, h.bary)),
        None => (st[u.members[0] as usize].root, u.center[0], st[u.members[0] as usize].normal),
    };
    let mut pts: Vec<Point3> = keep.iter().map(|&i| u.center[i]).collect();
    pts[0] = add(rp, scale(n0, cleanup::ROOT_LIFT));
    let mut cum = vec![0.0f32; pts.len()];
    for i in 1..pts.len() {
        cum[i] = cum[i - 1] + dist(pts[i - 1], pts[i]);
    }
    let total = cum.last().copied().unwrap_or(0.0).max(1e-9);
    let sign = if index % 2 == 0 { 1.0 } else { -1.0 };
    let twist = opts.twist_deg.to_radians() * sign;
    let first = out.positions.len() as u32;
    let mut prev_side: Option<Vec3> = None;
    for j in 0..pts.len() {
        let t = cum[j] / total;
        let tan = if j == 0 {
            sub(pts[1], pts[0])
        } else if j + 1 == pts.len() {
            sub(pts[j], pts[j - 1])
        } else {
            sub(pts[j + 1], pts[j - 1])
        };
        let tan = normalize(tan);
        let radial = normalize(sub(pts[j], center));
        let b = smoothstep(0.0, 0.4, t) * opts.facing_blend.clamp(0.0, 1.0);
        let mut nrm = normalize(lerp3(n0, radial, b));
        nrm = normalize(sub(nrm, scale(tan, dot(nrm, tan))));
        if nrm == [0.0; 3] {
            nrm = n0;
        }
        let mut side = normalize(cross(tan, nrm));
        // Twist about the tangent.
        let a = twist * t;
        let (sa, ca) = a.sin_cos();
        side = normalize(add(scale(side, ca), scale(nrm, sa)));
        if let Some(p) = prev_side {
            if dot(p, side) < 0.0 {
                side = scale(side, -1.0);
            }
        }
        prev_side = Some(side);
        let facing = normalize(cross(side, tan));
        // Width across the card: the members' spread along `side`.
        let ks = keep[j];
        let mut half = 0.0f32;
        for &m in &u.members {
            let s = &st[m as usize];
            let d = dot(sub(s.samples[ks], u.center[ks]), side).abs();
            half = half.max(d + 0.5 * s.width[ks]);
        }
        let taper = 1.0 + (opts.tip_taper - 1.0) * t.powf(1.2);
        let w = (2.0 * half).clamp(opts.min_card_width, max_w) * taper.max(0.05);
        let p = pts[j];
        out.positions.push(sub(p, scale(side, 0.5 * w)));
        out.positions.push(add(p, scale(side, 0.5 * w)));
        out.normals.push(facing);
        out.normals.push(facing);
        let s0 = opts.atlas[0] + (opts.atlas[2] - opts.atlas[0]) * strip as f32 / opts.atlas_strips.max(1) as f32;
        let s1 = opts.atlas[0] + (opts.atlas[2] - opts.atlas[0]) * (strip + 1) as f32 / opts.atlas_strips.max(1) as f32;
        let v = opts.atlas[1] + (opts.atlas[3] - opts.atlas[1]) * t;
        out.uvs.push([s0, v]);
        out.uvs.push([s1, v]);
    }
    push_strip_tris(out, first, pts.len() as u32);
    out.cards.push(Card {
        kind: CardKind::Guide,
        clump: u.clump,
        strands: u.members.len() as u32,
        root,
        first_vertex: first,
        rows: pts.len() as u32,
        strip,
        length: total,
        chain: None,
    });
}

/// Triangles of a strip of `rows` rows starting at vertex `first`, wound
/// so the front faces along the vertex normals.
pub(crate) fn push_strip_tris(out: &mut HairCards, first: u32, rows: u32) {
    for j in 0..rows.saturating_sub(1) {
        let (a, b) = (first + 2 * j, first + 2 * j + 1);
        let (c, d) = (a + 2, b + 2);
        let n = out.normals[a as usize];
        let (pa, pb, pc) = (out.positions[a as usize], out.positions[b as usize], out.positions[c as usize]);
        let f = cross(sub(pb, pa), sub(pc, pa));
        if dot(f, n) >= 0.0 {
            out.triangles.push([a, b, c]);
            out.triangles.push([b, d, c]);
        } else {
            out.triangles.push([a, c, b]);
            out.triangles.push([b, c, d]);
        }
    }
}
