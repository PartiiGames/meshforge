//! `animal`: a four-legged animal, ready to play (see
//! [`crate::ops::creature`]): the skinned body, its coat material and
//! image, the skeleton, the clips, and a hidden far version.

use super::anim_cmd::NamedTarget;
use super::types::{Command, CommandError, CommandResult};
use super::{Saved, Session};
use serde::Serialize;

/// What an animal is made of: the facts `creature.json` holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CreatureInfo {
    /// Version of the joint-role list the skeleton follows.
    pub roles_version: String,
    /// Species.
    pub species: String,
    /// Version of the `animal` fields it was made from.
    pub spec_version: u32,
    /// Seed.
    pub seed: u32,
    /// The skeleton's name.
    pub skeleton: String,
    /// Name of the hidden far version.
    pub far_object: String,
    /// Triangles when built.
    pub triangles: usize,
    /// Triangles of the far version when built.
    pub far_triangles: usize,
    /// Materials.
    pub materials: usize,
    /// Texture width and height.
    pub texture_px: u32,
    /// Height at the withers, metres.
    pub height_m: f32,
    /// Clip names in the session, `idle` first (`idle.1` if that was
    /// taken). A file with one animal in it names them `idle` and `walk`.
    pub clips: Vec<String>,
    /// Speed at which the walk's feet stay put, metres per second.
    pub walk_speed_mps: f32,
}

/// An animal's clips as a file with one animal names them, in the order of
/// [`CreatureInfo::clips`].
const CLIPS: [&str; 2] = ["idle", "walk"];

impl Session {
    #[cfg(not(all(feature = "decimate", feature = "uv", feature = "weights")))]
    pub(super) fn animal_cmd(
        &mut self,
        _tx: &mut Vec<Saved>,
        _op: &str,
        _cmd: &Command,
    ) -> Result<CommandResult, CommandError> {
        Err(CommandError::unsupported("animal", "decimate, uv and weights"))
    }

    #[cfg(all(feature = "decimate", feature = "uv", feature = "weights"))]
    pub(super) fn animal_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: &Command,
    ) -> Result<CommandResult, CommandError> {
        use super::texture_cmd::SessionImage;
        use super::types::{MaterialInfo, SkeletonInfo, TextureSlot};
        use crate::attr::{AttrData, AttrDomain, MATERIAL};
        use crate::io::gltf::Image;
        use crate::ops::creature::{self, Species, ROLES_VERSION, TEXTURE_PX};

        let spec = spec_of(cmd)?;
        let Command::Animal { name, .. } = cmd else {
            unreachable!("animal_cmd takes an animal command")
        };
        let name = match name {
            Some(n) => {
                self.check_new_name(n)?;
                n.clone()
            }
            None => self.unique_name(spec.species.name()),
        };
        let far_name = self.unique_name(&format!("{name}_far"));
        self.check_new_name(&far_name)?;
        let unique = |base: String, taken: &dyn Fn(&str) -> bool| {
            let mut n = base.clone();
            let mut k = 1;
            while taken(&n) {
                n = format!("{base}.{k}");
                k += 1;
            }
            n
        };
        let skel = unique(format!("{name}_rig"), &|n| self.find_skeleton(n).is_some());
        let coat = unique(format!("{name}_coat"), &|n| {
            self.materials.iter().any(|m| m.name == n)
        });

        let out = creature::animal(&spec)?;
        // An undone animal leaves its image behind: the same bytes under
        // the same name are reused, others get a new name.
        let image = unique(coat.clone(), &|n| {
            self.images
                .iter()
                .any(|i| i.name == n && i.image.data.as_deref() != Some(&out.texture_png[..]))
        });
        if !self.images.iter().any(|i| i.name == image) {
            use super::texture_cmd::{MAX_IMAGES, MAX_TOTAL_IMAGE_BYTES};
            if self.images.len() >= MAX_IMAGES
                || self.total_image_bytes() + out.texture_png.len() > MAX_TOTAL_IMAGE_BYTES
            {
                return Err(CommandError::invalid_with(
                    "species",
                    "the coat texture does not fit in the session's image limits",
                    format!("{MAX_IMAGES} images, {} MB in all", MAX_TOTAL_IMAGE_BYTES >> 20),
                    "start a new session for more animals",
                ));
            }
            self.images.push(SessionImage {
                name: image.clone(),
                image: Image::embedded(&image, out.texture_png),
                width: TEXTURE_PX,
                height: TEXTURE_PX,
            });
        }
        let mut warnings = out.warnings;
        self.materials_snapshot(tx);
        let mat = self.materials.len();
        self.materials.push(MaterialInfo {
            name: coat,
            index: mat,
            color: [1.0; 4],
            metallic: 0.0,
            roughness: 0.75,
            base_color_texture: Some(TextureSlot {
                image,
                ..Default::default()
            }),
            ..Default::default()
        });
        let joints = out.skeleton.len();
        self.add_skeleton(tx, &skel, out.skeleton);
        let clips = self.add_imported_actions(tx, out.actions, std::slice::from_ref(&skel), &[], &mut warnings);
        let info = CreatureInfo {
            roles_version: ROLES_VERSION.into(),
            species: Species::name(spec.species).into(),
            spec_version: spec.version,
            seed: spec.seed,
            skeleton: skel.clone(),
            far_object: far_name.clone(),
            triangles: out.mesh.num_faces(),
            far_triangles: out.far.num_faces(),
            materials: 1,
            texture_px: TEXTURE_PX,
            height_m: out.height,
            clips,
            walk_speed_mps: out.walk_speed,
        };
        let mut at = 0;
        for (n, mut mesh, far) in [(&name, out.mesh, false), (&far_name, out.far, true)] {
            let layer = vec![mat as i32; mesh.face_slots()];
            let _ = mesh.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(layer));
            self.insert_object(tx, n.clone(), mesh, Some(skel.clone()));
            let i = self.objects.len() - 1;
            let o = self.obj_mut(i);
            o.hidden = far;
            if !far {
                at = i;
                o.creature = Some(std::sync::Arc::new(info.clone()));
            }
        }
        let mut res = self.base_result(op, at);
        res.created_objects = vec![name.clone(), far_name.clone()];
        res.changed_objects = vec![name, far_name];
        res.skeleton = Some(SkeletonInfo {
            name: skel,
            joints,
            tips: Vec::new(),
        });
        res.creature = Some(info);
        res.warnings = warnings;
        Ok(res)
    }

    /// Animals whose far version was called `from` now know it as `to`.
    pub(super) fn rename_far(&mut self, tx: &mut Vec<Saved>, from: &str, to: &str) {
        for i in 0..self.objects.len() {
            let o = &self.objects[i];
            if o.creature.as_ref().is_none_or(|c| c.far_object != from) {
                continue;
            }
            let name = o.name.clone();
            self.save_object(tx, &name);
            if let Some(c) = &mut self.obj_mut(i).creature {
                std::sync::Arc::make_mut(c).far_object = to.into();
            }
        }
    }

    /// Makes `new`, a plain copy of the animal `from`, an animal of its own:
    /// with a skeleton, a far version and clips that nothing else moves.
    /// Gives the far version's name.
    pub(super) fn copy_animal(
        &mut self,
        tx: &mut Vec<Saved>,
        from: usize,
        new: usize,
    ) -> Result<Option<String>, CommandError> {
        let src = std::sync::Arc::clone(&self.objects[from]);
        let (Some(info), Some(old_rig)) = (&src.creature, &src.skeleton) else {
            return Ok(None);
        };
        let Some(skeleton) = self.skeleton(old_rig).cloned() else {
            return Ok(None);
        };
        let name = self.objects[new].name.clone();
        let free = |base: String, taken: &dyn Fn(&str) -> bool| {
            let numbered = (1..).map(|k| format!("{base}.{k}"));
            let mut names = std::iter::once(base.clone()).chain(numbered);
            names.find(|n| !taken(n)).expect("unbounded")
        };
        let rig = free(format!("{name}_rig"), &|n| self.find_skeleton(n).is_some());
        self.add_skeleton(tx, &rig, skeleton);
        self.obj_mut(new).skeleton = Some(rig.clone());
        let far = self.far_of(from).map(|k| std::sync::Arc::clone(&self.objects[k]));
        let far_name = far.map(|f| {
            let n = self.unique_name(&format!("{name}_far"));
            self.insert_object(tx, n.clone(), f.mesh.clone(), Some(rig.clone()));
            let k = self.objects.len() - 1;
            self.copy_placement(&src, k);
            let o = self.obj_mut(k);
            o.hidden = f.hidden;
            o.uv0_generated = f.uv0_generated;
            n
        });

        // Every action that moves the animal, for the copy.
        let mine = |t: &NamedTarget| match t {
            NamedTarget::Joint { skeleton, joint } if skeleton == old_rig => Some(NamedTarget::Joint {
                skeleton: rig.clone(),
                joint: joint.clone(),
            }),
            NamedTarget::Object(o) if *o == src.name => Some(NamedTarget::Object(name.clone())),
            NamedTarget::ShapeKey { object, key } if *object == src.name => Some(NamedTarget::ShapeKey {
                object: name.clone(),
                key: key.clone(),
            }),
            _ => None,
        };
        let mut all = self.actions.clone();
        let mut clips = info.clips.clone();
        for a in &self.actions {
            let mut copy = a.clone();
            copy.channels.retain_mut(|c| match mine(&c.target) {
                Some(t) => {
                    c.target = t;
                    true
                }
                None => false,
            });
            if copy.channels.is_empty() {
                continue;
            }
            if all.len() >= crate::anim::MAX_ACTIONS {
                return Err(CommandError::invalid_with(
                    "object",
                    format!("a second '{}' needs clips of its own, and the session has {} actions, the most allowed", src.name, all.len()),
                    format!("at most {} actions", crate::anim::MAX_ACTIONS),
                    "delete_action the clips you do not need, or duplicate the animal in a new session",
                ));
            }
            let own = info.clips.iter().position(|c| *c == a.name);
            let base = own.and_then(|k| CLIPS.get(k).copied()).unwrap_or(&a.name);
            copy.name = free(base.to_string(), &|n| all.iter().any(|x| x.name == n));
            if let Some(k) = own {
                clips[k].clone_from(&copy.name);
            }
            all.push(copy);
        }
        // A clip the animal lost, the copy has not either.
        for (k, c) in clips.iter_mut().enumerate() {
            if *c == info.clips[k] {
                let base = CLIPS.get(k).copied().unwrap_or(c);
                *c = free(base.to_string(), &|n| all.iter().any(|x| x.name == n));
            }
        }
        if all.len() > self.actions.len() {
            tx.push(Saved::Actions(std::mem::replace(&mut self.actions, all)));
        }
        self.obj_mut(new).creature = Some(std::sync::Arc::new(CreatureInfo {
            skeleton: rig,
            far_object: far_name.clone().unwrap_or_default(),
            clips,
            ..CreatureInfo::clone(info)
        }));
        Ok(far_name)
    }

    /// The clips that go by another name in a file holding `objects`:
    /// (name in the session, name in the file). The session's second animal
    /// has to call its walk `walk.1`; alone in a file it is `walk` again.
    /// With several animals in the file, and for every other clip, the
    /// session's names stay.
    pub(super) fn clip_names_in_file(&self, objects: &[&str]) -> Vec<(String, String)> {
        let skeletons: Vec<&str> = objects
            .iter()
            .filter_map(|n| self.object(n)?.skeleton.as_deref())
            .collect();
        let mut animals: Vec<&CreatureInfo> = Vec::new();
        for c in self.objects.iter().filter_map(|o| o.creature.as_deref()) {
            let new = animals.iter().all(|a| a.skeleton != c.skeleton);
            if new && skeletons.contains(&c.skeleton.as_str()) {
                animals.push(c);
            }
        }
        let [animal] = animals[..] else {
            return Vec::new();
        };
        let written = |t: &NamedTarget| match t {
            NamedTarget::Joint { skeleton, .. } => skeletons.contains(&skeleton.as_str()),
            NamedTarget::Object(o) | NamedTarget::ShapeKey { object: o, .. } => {
                objects.contains(&o.as_str())
            }
        };
        let own = |t: &NamedTarget| matches!(t, NamedTarget::Joint { skeleton, .. } if *skeleton == animal.skeleton);
        let taken = |n: &str| {
            let mut a = self.actions.iter().filter(|a| a.name == n);
            a.any(|a| a.channels.iter().any(|c| written(&c.target)))
        };
        let drives = |n: &str| {
            let mut a = self.actions.iter().filter(|a| a.name == n);
            a.any(|a| a.channels.iter().any(|c| own(&c.target)))
        };
        let clips = animal.clips.iter().zip(CLIPS);
        clips
            .filter(|(c, n)| c != n && drives(c) && !taken(n))
            .map(|(c, n)| (c.clone(), n.to_string()))
            .collect()
    }

    /// `creature.json` for the animal `object`: the report the joint-role
    /// page describes, without what depends on the files: names, sizes,
    /// triangles, materials, texture and clips. The writer of the files
    /// reads those from them, as later commands can change them all.
    /// `file`: every object written to the same file. `walk_clip` is the
    /// name the walk has there, if it still exists; `walk_speed_mps` holds
    /// only if it does. `None` if `object` is not an animal, or its skeleton
    /// is gone.
    pub fn creature_report(&self, object: &str, file: &[&str]) -> Option<serde_json::Value> {
        let o = self.object(object)?;
        let c = o.creature.as_ref()?;
        let sk = self.skeleton(o.skeleton.as_deref()?)?;
        let roles: serde_json::Map<String, serde_json::Value> = sk
            .bones
            .iter()
            .filter_map(|b| Some((b.role.clone()?, b.name.clone().into())))
            .collect();
        let names = self.clip_names_in_file(file);
        let in_file = |c: &String| names.iter().find(|n| n.0 == *c).map_or(c, |n| &n.1).clone();
        let walk = c.clips.get(1).map(in_file);
        Some(serde_json::json!({
            "roles_version": c.roles_version,
            "species": c.species,
            "spec_version": c.spec_version,
            "seed": c.seed,
            "roles": roles,
            "height_m": c.height_m,
            "walk_clip": walk,
            "walk_speed_mps": c.walk_speed_mps,
            "far_object": c.far_object,
            "sources": [
                { "what": "shape, proportions, texture, weights and clips", "from": "generated by meshforge from its own numbers; no scans, photos or imported models", "licence": "MIT OR Apache-2.0" },
                { "what": "joint roles", "from": "Joint roles for four-legged animals 1.0", "licence": "facts, no licence" }
            ],
        }))
    }
}

#[cfg(all(feature = "decimate", feature = "uv", feature = "weights"))]
pub(super) fn spec_of(cmd: &Command) -> Result<crate::ops::creature::AnimalSpec, CommandError> {
    use super::types::{AnimalSpeciesArg, CoatPatternArg, EarShapeArg};
    use crate::ops::creature::{parse_hex_color, AnimalSpec, CoatPattern, EarShape, Species};
    let Command::Animal {
        name: _,
        version,
        species,
        seed,
        height,
        leg_length,
        body_length,
        girth,
        chest_depth,
        neck_length,
        muzzle_length,
        head_size,
        eye_size,
        ear_size,
        tail_length,
        ear_shape,
        tail_curl,
        coat,
        coat2,
        pattern,
        pattern_amount,
        eye_color,
    } = cmd
    else {
        unreachable!("spec_of takes an animal command")
    };
    let species = match species {
        None | Some(AnimalSpeciesArg::Dog) => Species::Dog,
        Some(AnimalSpeciesArg::Cat) => Species::Cat,
        Some(AnimalSpeciesArg::Fox) => Species::Fox,
    };
    let color = |f: &str, c: &Option<String>| c.as_deref().map(|c| parse_hex_color(f, c)).transpose();
    let mut s = AnimalSpec::new(species);
    s.version = version.unwrap_or(s.version);
    s.seed = seed.unwrap_or(0);
    s.height = *height;
    for (to, v) in [
        (&mut s.leg_length, leg_length),
        (&mut s.body_length, body_length),
        (&mut s.girth, girth),
        (&mut s.chest_depth, chest_depth),
        (&mut s.neck_length, neck_length),
        (&mut s.muzzle_length, muzzle_length),
        (&mut s.head_size, head_size),
        (&mut s.eye_size, eye_size),
        (&mut s.ear_size, ear_size),
        (&mut s.tail_length, tail_length),
        (&mut s.pattern_amount, pattern_amount),
    ] {
        if let Some(v) = v {
            *to = *v;
        }
    }
    s.ear_shape = ear_shape.map(|e| match e {
        EarShapeArg::Pointed => EarShape::Pointed,
        EarShapeArg::Round => EarShape::Round,
        EarShapeArg::Floppy => EarShape::Floppy,
    });
    s.tail_curl = *tail_curl;
    s.coat = color("coat", coat)?;
    s.coat2 = color("coat2", coat2)?;
    s.pattern = pattern.map(|p| match p {
        CoatPatternArg::Solid => CoatPattern::Solid,
        CoatPatternArg::Belly => CoatPattern::Belly,
        CoatPatternArg::Saddle => CoatPattern::Saddle,
        CoatPatternArg::Patches => CoatPattern::Patches,
        CoatPatternArg::Spots => CoatPattern::Spots,
        CoatPatternArg::Stripes => CoatPattern::Stripes,
        CoatPatternArg::Socks => CoatPattern::Socks,
    });
    s.eye_color = color("eye_color", eye_color)?;
    Ok(s)
}
