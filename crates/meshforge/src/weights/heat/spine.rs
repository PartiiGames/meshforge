//! Spine spread (design §20): where a pass takes weight off a limb or the
//! girdle and hands it to the trunk, the trunk's share goes to the spine
//! chain by height, the way MakeHuman's artist weights split it, instead
//! of to one joint (hlab's tee report, 2026-12-02).
//!
//! Two passes hand weight to the trunk: the hip crease pass (§16) gives
//! the legs' excess above the groin to `Hips`, and the clavicle pass (§18)
//! gives the girdle's excess on the chest to the clavicles' parent
//! (`UpperChest`). Heat leaves 0.5–0.8 leg weight on the belly up to the
//! navel and 0.5–0.9 girdle weight on the front of the chest down to the
//! lower ribs, so those two joints ended up holding the belly (Hips 0.5–0.7
//! up to 20 cm over the hip joint) and the chest (UpperChest 0.6–0.9 from
//! the notch down to the ribs). MakeHuman's weights split the trunk over
//! the five spine joints by height: on hlab's baseline man (front midline)
//! Spine1 0.6 at the navel, Spine2 0.4 and Chest 0.3 at the lower ribs,
//! Chest 0.75 over the sternum's lower half, UpperChest only above the
//! nipple line. When the spine bends (hlab's `bow`, which turns every spine
//! joint) the belly rows on `Hips` stay behind while the rows above them
//! turn, and the tee over them folds over (hlab: 107–175°, MakeHuman
//! 15–60°); when the arms reach forward the UpperChest rows on the lower
//! chest turn with the top of the spine while their neighbours do not.
//!
//! The chain is the clavicles' parent and its ancestors down to the hips
//! joint, `J0` (hips) … `Jk` (the top), with bind heights `y0 ≤ … ≤ yk`.
//! Joint `Ji` owns the heights from `yi` to `y(i+1)`; the boundary between
//! `J(i−1)` and `Ji` sits at `yi` and is blended over `±H`, with `H` a
//! fixed share of the chain's height (`SH`). So a row's trunk share is
//! split into at most three neighbouring spine joints, continuously, and
//! the split depends on the height alone: neighbouring rows always agree.
//!
//! The neck base (§20.2) is the third place: heat gives the girdle 0.5 of
//! the skin beside the neck's base (the trapezius under a crew collar),
//! where MakeHuman gives the neck 0.45 and the girdle 0.15–0.25, and hlab's
//! tee collar copies that skin (its neck glue). The clavicle pass caps the
//! girdle there too, by the horizontal distance from the neck joint, and
//! that excess goes to the neck.

use super::smoothstep;
use crate::math::Point3;
use crate::skin::{Influence, Skeleton};
use crate::weights::skeleton_roles::{base_name, Rig};

/// Half-width of each boundary's blend, as a share of the chain's height
/// (hips joint to the top spine joint): 0.15 is ±5.7 cm on hlab's baseline
/// man (MakeHuman's blends: about ±7 cm).
const SH: f32 = 0.15;

/// The spine chain, hips first, and its blend.
pub(super) struct SpineChain {
    joints: Vec<u16>,
    /// `b[i]`: the boundary between `joints[i]` and `joints[i + 1]`.
    b: Vec<f32>,
    h: f32,
}

impl SpineChain {
    /// The chain from the hips joint up to `top`, or `None` when `top` has
    /// no hips joint (`Hips` / `Pelvis`) among its ancestors or the heights
    /// do not rise.
    pub(super) fn new(rig: &Rig, skel: &Skeleton, top: u16) -> Option<SpineChain> {
        let n = skel.len();
        let mut chain = vec![top];
        loop {
            let j = *chain.last()? as usize;
            let nm = base_name(&skel.bones[j].name).to_ascii_lowercase();
            if nm == "hips" || nm == "pelvis" {
                break;
            }
            let p = skel.bones[j].parent.map(|p| p as usize).filter(|&p| p < n)?;
            if chain.contains(&(p as u16)) {
                return None;
            }
            chain.push(p as u16);
        }
        chain.reverse();
        if chain.len() < 2 {
            return None;
        }
        // Bind heights, made non-decreasing: a spine joint a few mm under
        // the hips joint (hlab's woman: `Spine` 0.4 mm below `Hips`) starts
        // where the hips joint does.
        let mut y: Vec<f32> = chain.iter().map(|&j| rig.pos[j as usize][1]).collect();
        for i in 1..y.len() {
            y[i] = y[i].max(y[i - 1]);
        }
        let h = SH * (y[y.len() - 1] - y[0]);
        if h <= 0.0 {
            return None;
        }
        Some(SpineChain {
            b: y[1..].to_vec(),
            joints: chain,
            h,
        })
    }

    /// Whether `j` is on the chain.
    pub(super) fn contains(&self, j: u16) -> bool {
        self.joints.contains(&j)
    }

    /// Adds `weight` to `out` in proportion to the chain joints' shares in
    /// `row` (the row's own split of the spine), or by height at `p` when
    /// `row` holds none of them.
    pub(super) fn push_like(&self, p: Point3, row: &[Influence], weight: f32, out: &mut Vec<Influence>) {
        if weight <= 0.0 {
            return;
        }
        let s: f32 = row.iter().filter(|x| self.contains(x.bone)).map(|x| x.weight).sum();
        if s <= 1e-6 {
            return self.push(p, weight, out);
        }
        for x in row.iter().filter(|x| self.contains(x.bone) && x.weight > 0.0) {
            out.push(Influence { bone: x.bone, weight: weight * x.weight / s });
        }
    }

    /// Adds `weight` at `p` to `out`, split over the chain by height.
    pub(super) fn push(&self, p: Point3, weight: f32, out: &mut Vec<Influence>) {
        if weight <= 0.0 {
            return;
        }
        let mut prev = 1.0f32;
        for (i, &j) in self.joints.iter().enumerate() {
            let next = match self.b.get(i) {
                Some(&b) => smoothstep((p[1] - (b - self.h)) / (2.0 * self.h)),
                None => 0.0,
            };
            let w = (prev - next).max(0.0) * weight;
            if w > 0.0 {
                out.push(Influence { bone: j, weight: w });
            }
            prev = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::MAT4_IDENTITY;
    use crate::weights::skeleton_roles::default_roles;

    fn chain_skel() -> Skeleton {
        let mut s = Skeleton::new();
        let mut add = |n: &str, p: Option<u16>, y: f32| {
            let mut m = MAT4_IDENTITY;
            m[13] = y;
            s.add_bone(n, p, m).unwrap()
        };
        let h = add("Hips", None, 1.0);
        let a = add("Spine", Some(h), 1.1);
        let b = add("Spine1", Some(a), 1.2);
        let c = add("Chest", Some(b), 1.3);
        add("Neck", Some(c), 1.5);
        s
    }

    #[test]
    fn split_is_continuous_and_sums() {
        let s = chain_skel();
        let rig = Rig::new(&s, &default_roles(&s));
        let c = SpineChain::new(&rig, &s, 3).unwrap();
        assert!(c.contains(0) && c.contains(3) && !c.contains(4));
        let mut last: Option<[f32; 4]> = None;
        for i in 0..=400 {
            let y = 0.9 + 0.5 * i as f32 / 400.0;
            let mut out = Vec::new();
            c.push([0.0, y, 0.0], 0.5, &mut out);
            let mut w = [0.0f32; 4];
            out.iter().for_each(|x| w[x.bone as usize] += x.weight);
            assert!((w.iter().sum::<f32>() - 0.5).abs() < 1e-5, "y {y}: {w:?}");
            assert!(out.len() <= 2, "y {y}: {out:?}");
            if let Some(l) = last {
                for k in 0..4 {
                    assert!((w[k] - l[k]).abs() < 0.02, "jump at y {y}: {l:?} -> {w:?}");
                }
            }
            last = Some(w);
        }
        // a row at a joint's height between the blends belongs to it alone
        let mut out = Vec::new();
        c.push([0.0, 1.15, 0.0], 1.0, &mut out);
        assert!(out.iter().any(|x| x.bone == 1 && x.weight > 0.5), "{out:?}");
        let mut out = Vec::new();
        c.push([0.0, 0.9, 0.0], 1.0, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].bone, 0);
    }

    #[test]
    fn no_hips_no_chain() {
        let mut s = Skeleton::new();
        let r = s.add_bone("Root", None, MAT4_IDENTITY).unwrap();
        s.add_bone("Spine", Some(r), MAT4_IDENTITY).unwrap();
        let rig = Rig::new(&s, &default_roles(&s));
        assert!(SpineChain::new(&rig, &s, 1).is_none());
    }
}
