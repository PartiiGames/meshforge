//! Weight curves (levels, invert, quantize) and mirroring.

use super::*;
use crate::shape_keys::mirror_map;

/// What [`adjust_weights`] does to a weight `w`, in this order: levels
/// `(w + offset) x gain` clamped to 0..=1, then `invert` (`1 - w`), then
/// rounding to `steps` equal steps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeightCurve {
    /// Added first.
    pub offset: f32,
    /// Multiplies the sum.
    pub gain: f32,
    /// `1 - w`.
    pub invert: bool,
    /// Rounds to multiples of `1 / steps` (halves up).
    pub steps: Option<u32>,
}

impl Default for WeightCurve {
    fn default() -> Self {
        WeightCurve {
            offset: 0.0,
            gain: 1.0,
            invert: false,
            steps: None,
        }
    }
}

impl WeightCurve {
    /// The new weight, in 0..=1.
    pub fn apply(&self, w: f32) -> f32 {
        let mut x = w as f64;
        if self.offset != 0.0 || self.gain != 1.0 {
            x = ((x + self.offset as f64) * self.gain as f64).clamp(0.0, 1.0);
        }
        if self.invert {
            x = 1.0 - x;
        }
        if let Some(n) = self.steps.filter(|&n| n > 0) {
            // The epsilon puts 0.1 x 5 (an f32 a hair off a half) where the
            // decimal number belongs.
            // Not below 0, so cutting the fraction off is the floor.
            x = (x.max(0.0) * n as f64 + 0.5 + 1e-7) as i64 as f64 / n as f64;
        }
        (x as f32).clamp(0.0, 1.0)
    }
}

/// Applies `curve` to the chosen vertices' weights: every influence, or
/// joint `only`. A joint a vertex does not have counts as 0 with `only` (so
/// inverting a group fills the vertices outside it) and is left alone
/// without. Weights that become 0 are removed. A vertex with
/// [`MAX_INFLUENCES`] other joints cannot take `only` and is `skipped`.
/// With `normalize` the weights are then scaled to sum to 1. A mesh
/// without skin weights: `None`.
pub fn adjust_weights(
    mesh: &mut Mesh,
    verts: Option<&[VertId]>,
    only: Option<u16>,
    curve: &WeightCurve,
    normalize: bool,
) -> Option<WeightEditReport> {
    let sel = chosen(mesh, verts);
    let absent = curve.apply(0.0);
    with_weights(mesh, false, |_, w| {
        let mut rep = WeightEditReport {
            vertices: sel.len(),
            ..Default::default()
        };
        for &v in &sel {
            let v = v as usize;
            let mut buf = [Influence::default(); MAX_INFLUENCES];
            let mut n = w.get(v).len();
            buf[..n].copy_from_slice(w.get(v));
            let mut found = false;
            for i in &mut buf[..n] {
                if only.is_none_or(|b| b == i.bone) {
                    i.weight = curve.apply(i.weight);
                    found = true;
                }
            }
            if let (Some(bone), false, true) = (only, found, absent > 0.0) {
                if n == MAX_INFLUENCES {
                    rep.skipped += 1;
                    rep.unweighted += usize::from(n == 0);
                    continue;
                }
                buf[n] = Influence {
                    bone,
                    weight: absent,
                };
                n += 1;
            }
            if normalize {
                rescale_to_one(&mut buf[..n]);
            }
            put(w, v, &buf[..n], &mut rep);
        }
        rep
    })
}

/// Which side [`mirror_weights`] and [`mirror_layer`] read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MirrorFrom {
    /// Both sides swap.
    #[default]
    Both,
    /// The side where the axis is positive is copied to the other.
    Positive,
    /// The side where the axis is negative is copied to the other.
    Negative,
}

/// Where a vertex takes its weights from.
enum Source {
    /// Nowhere: it stays.
    Keep,
    /// The mirrored vertex.
    Other(usize),
    /// Itself, made symmetric (on the plane, copying one side).
    Even,
}

struct Mirror {
    map: Vec<u32>,
    side: Vec<f32>,
    from: MirrorFrom,
    tolerance: f32,
}

impl Mirror {
    fn new(mesh: &Mesh, axis: usize, tolerance: f32, from: MirrorFrom) -> Self {
        Mirror {
            map: mirror_map(mesh, axis, tolerance).0,
            side: mesh.positions().iter().map(|p| p[axis]).collect(),
            from,
            tolerance,
        }
    }

    /// `None`: no partner.
    fn source(&self, v: usize) -> Option<Source> {
        let x = self.side[v];
        let middle = x.abs() <= self.tolerance;
        let takes = match self.from {
            MirrorFrom::Both => true,
            MirrorFrom::Positive => middle || x < 0.0,
            MirrorFrom::Negative => middle || x > 0.0,
        };
        if !takes {
            return Some(Source::Keep);
        }
        let u = self.map[v];
        if u == u32::MAX {
            return None;
        }
        Some(if middle && self.from != MirrorFrom::Both {
            Source::Even
        } else {
            Source::Other(u as usize)
        })
    }
}

/// Mirrors the chosen vertices' weights across the plane `axis = 0`: each
/// takes the weights of the vertex at its mirrored position (within
/// `tolerance`), with joint `j` becoming `flip[j]` (left to right and back;
/// see [`flip_joint_name`]). [`MirrorFrom`] swaps the sides or copies one to
/// the other; copying makes the vertices on the plane symmetric. Vertices
/// without a partner stay as they are; the second number counts them. A mesh
/// without skin weights: `None`.
pub fn mirror_weights(
    mesh: &mut Mesh,
    verts: Option<&[VertId]>,
    axis: usize,
    tolerance: f32,
    from: MirrorFrom,
    flip: &[u16],
) -> Option<(WeightEditReport, usize)> {
    let sel = chosen(mesh, verts);
    let mirror = Mirror::new(mesh, axis, tolerance, from);
    let flipped = |b: u16| flip.get(b as usize).copied().unwrap_or(b);
    with_weights(mesh, false, |_, w| {
        let mut rep = WeightEditReport {
            vertices: sel.len(),
            ..Default::default()
        };
        let mut unmatched = 0;
        let old = w.clone();
        let mut acc: Vec<(u16, f64)> = Vec::new();
        for &v in &sel {
            let v = v as usize;
            acc.clear();
            match mirror.source(v) {
                None => {
                    unmatched += 1;
                    continue;
                }
                Some(Source::Keep) => continue,
                Some(Source::Other(u)) => {
                    for i in old.get(u) {
                        accumulate(&mut acc, flipped(i.bone), i.weight as f64);
                    }
                }
                Some(Source::Even) => {
                    for i in old.get(v) {
                        accumulate(&mut acc, i.bone, 0.5 * i.weight as f64);
                        accumulate(&mut acc, flipped(i.bone), 0.5 * i.weight as f64);
                    }
                }
            }
            let mut new: Vec<Influence> = acc
                .iter()
                .map(|&(bone, x)| Influence {
                    bone,
                    weight: x as f32,
                })
                .collect();
            if new.len() > MAX_INFLUENCES {
                let total: f64 = acc.iter().map(|x| x.1).sum();
                new.sort_unstable_by(by_weight);
                rep.capped += new.len() - MAX_INFLUENCES;
                new.truncate(MAX_INFLUENCES);
                rescale_to_one(&mut new);
                for i in &mut new {
                    i.weight = (i.weight as f64 * total) as f32;
                }
            }
            put(w, v, &new, &mut rep);
        }
        (rep, unmatched)
    })
}

/// [`mirror_weights`] for the float vertex layer `name`. `None`: no such
/// layer.
pub fn mirror_layer(
    mesh: &mut Mesh,
    name: &str,
    verts: Option<&[VertId]>,
    axis: usize,
    tolerance: f32,
    from: MirrorFrom,
) -> Option<(WeightEditReport, usize)> {
    let sel = chosen(mesh, verts);
    let mirror = Mirror::new(mesh, axis, tolerance, from);
    let Some(AttrData::F32(vals)) = mesh.attr_mut(AttrDomain::Vertex, name) else {
        return None;
    };
    let old = vals.clone();
    let mut rep = WeightEditReport {
        vertices: sel.len(),
        ..Default::default()
    };
    let mut unmatched = 0;
    for &v in &sel {
        let v = v as usize;
        match mirror.source(v) {
            None => unmatched += 1,
            Some(Source::Other(u)) if old[u].to_bits() != old[v].to_bits() => {
                vals[v] = old[u];
                rep.changed += 1;
            }
            _ => {}
        }
    }
    Some((rep, unmatched))
}

/// The other side's name of a joint, or `None` when `name` names no side:
/// `l` / `r` or `left` / `right` as a word (`arm_l`, `L.arm`, `hand.R.001`,
/// `left foot`), or `Left` / `Right` inside a camel-case name
/// (`mixamorig:LeftArm`).
pub fn flip_joint_name(name: &str) -> Option<String> {
    const PAIRS: [(&str, &str); 5] = [
        ("l", "r"),
        ("L", "R"),
        ("left", "right"),
        ("Left", "Right"),
        ("LEFT", "RIGHT"),
    ];
    let other = |word: &str| {
        PAIRS.iter().find_map(|&(a, b)| {
            if word == a {
                Some(b)
            } else if word == b {
                Some(a)
            } else {
                None
            }
        })
    };
    let splits = |c: char| matches!(c, '_' | '.' | '-' | ' ' | ':' | '|' | '/');
    // The last side word: a chain's own name comes before its side.
    let mut hit = None;
    let mut at = 0;
    for word in name.split(splits) {
        if let Some(o) = other(word) {
            hit = Some((at, word.len(), o));
        }
        at += word.len();
        at += name[at..].chars().next().map_or(0, char::len_utf8);
    }
    if hit.is_none() {
        for (a, b) in [("Left", "Right"), ("Right", "Left")] {
            let whole = |i: usize| {
                !name[i + a.len()..]
                    .chars()
                    .next()
                    .is_some_and(char::is_lowercase)
            };
            if let Some(i) = name.find(a).filter(|&i| whole(i)) {
                hit = Some((i, a.len(), b));
                break;
            }
        }
    }
    let (i, n, o) = hit?;
    Some(format!("{}{o}{}", &name[..i], &name[i + n..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_order_and_rounding() {
        let lv = WeightCurve {
            offset: 0.1,
            gain: 2.0,
            ..Default::default()
        };
        for (w, want) in [(0.0, 0.2), (0.1, 0.4), (0.375, 0.95), (0.6, 1.0)] {
            assert!((lv.apply(w) - want).abs() < 1e-6, "{w}");
        }
        let q = WeightCurve {
            steps: Some(4),
            ..Default::default()
        };
        for (w, want) in [
            (0.124, 0.0),
            (0.125, 0.25),
            (0.374, 0.25),
            (0.375, 0.5),
            (0.876, 1.0),
        ] {
            assert_eq!(q.apply(w), want, "{w}");
        }
        let one = WeightCurve {
            steps: Some(1),
            invert: true,
            ..Default::default()
        };
        assert_eq!((one.apply(0.2), one.apply(0.8)), (1.0, 0.0));
        // Nothing asked: the same bits.
        let same = WeightCurve::default();
        for w in [0.1f32, 0.333_333_34, 1.0] {
            assert_eq!(same.apply(w).to_bits(), w.to_bits());
        }
    }

    #[test]
    fn names_flip_both_ways() {
        for (a, b) in [
            ("arm_l", "arm_r"),
            ("L.arm", "R.arm"),
            ("hand.L.001", "hand.R.001"),
            ("left foot", "right foot"),
            ("mixamorig:LeftArm", "mixamorig:RightArm"),
            ("LeftHandIndex1", "RightHandIndex1"),
            ("leg_front_left", "leg_front_right"),
            ("Bein-L-ü", "Bein-R-ü"),
        ] {
            assert_eq!(flip_joint_name(a).as_deref(), Some(b));
            assert_eq!(flip_joint_name(b).as_deref(), Some(a));
        }
        for n in ["spine", "tail_1", "Leftover", "roller", "", "_"] {
            assert_eq!(flip_joint_name(n), None, "{n}");
        }
    }
}
