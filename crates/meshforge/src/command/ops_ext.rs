//! Commands for props: export options and materials, inset, displace,
//! duplicate, join, and the degenerate-geometry report of `validate`.

use super::budget::region_border_edges;
use super::edit_ops::{failed, OpOutcome};
use super::scene_cmd::ObjectContent;
use super::types::*;
use super::{
    bbox_info, has_normals, object_bboxes, select, strip_normals, texture_cmd, Saved, Selection, Session,
    SessionObject,
};
use crate::attr::{AttrData, AttrDomain, MATERIAL};
use crate::io::{base64, gltf};
use crate::math::{length, sub};
use crate::scene_graph::NodeContent;
use std::sync::Arc;
use crate::{FaceId, Mesh, Scene, VertId};

/// Topology validation plus zero-area faces, zero-length edges, faces of one
/// shell crossing (errors) and separate parts overlapping (a warning).
pub(super) fn validate_info(m: &Mesh) -> ValidateInfo {
    let mut info = ValidateInfo::default();
    if let Err(e) = m.validate() {
        info.errors = e.iter().take(64).map(|x| x.to_string()).collect();
    }
    let diag = m.bounding_box().map_or(0.0, |b| length(b.size()));
    let eps = 1e-6 * diag.max(1e-6);
    for f in m.faces() {
        if m.face_area(f) <= eps * eps {
            info.zero_area_faces += 1;
            if info.zero_area_face_ids.len() < 16 {
                info.zero_area_face_ids.push(f.raw());
            }
        }
    }
    for e in m.edges() {
        let (a, b) = m.edge_vertices(e);
        if length(sub(m.position(a), m.position(b))) <= eps {
            info.degenerate_edges += 1;
            if info.degenerate_edge_ids.len() < 16 {
                info.degenerate_edge_ids.push([a.raw(), b.raw()]);
            }
        }
    }
    let t = touching_vertices(m, eps);
    info.touching_vertices = t.count;
    info.touching_vertex_pairs = t.examples;
    info.touching_vertices_capped = t.capped;
    let si = crate::ops::self_intersections(m, SELF_INTERSECTION_PROBES);
    info.self_intersections = si.within_shell;
    info.self_intersection_pairs = si.within_shell_pairs;
    info.overlapping_parts = si.between_shells;
    info.overlapping_part_pairs = si.between_shell_pairs;
    if !si.complete {
        info.self_intersections_sampled = Some(format!(
            "probed {} of {} triangles (capped on big meshes), so the count is a lower bound",
            si.probed, si.triangles
        ));
    }
    if info.zero_area_faces > 0 {
        info.errors.push(format!(
            "{} zero-area faces (e.g. {:?}); they shade badly and break booleans: delete_faces them or merge_by_distance",
            info.zero_area_faces, info.zero_area_face_ids
        ));
    }
    if info.degenerate_edges > 0 {
        info.errors.push(format!(
            "{} zero-length edges (e.g. {:?}); merge_by_distance welds them",
            info.degenerate_edges, info.degenerate_edge_ids
        ));
    }
    if info.touching_vertices > 0 {
        info.warnings.push(format!(
            "{}{} vertex pairs of one surface touch without sharing an edge (e.g. {:?}): it pinches onto itself, not watertight (often a boolean of parts that only touch along a face); redo the boolean with the parts overlapping a little (move one by 0.001)",
            info.touching_vertices,
            if info.touching_vertices_capped { "+" } else { "" },
            info.touching_vertex_pairs
        ));
    }
    if info.self_intersections > 0 {
        info.errors.push(format!(
            "{} face pairs pass through each other (e.g. {:?}); an unclamped bevel or an inset that folds over does this: undo it and use clamp: true or a smaller width",
            info.self_intersections, info.self_intersection_pairs
        ));
    }
    if info.overlapping_parts > 0 {
        info.warnings.push(format!(
            "{} face pairs of separate parts overlap (e.g. {:?}); fine for games; boolean union them if they must be one watertight surface",
            info.overlapping_parts, info.overlapping_part_pairs
        ));
    }
    if let Some(w) = m.crossed_outlines() {
        info.warnings.push(w);
    }
    info.valid = info.errors.is_empty();
    info
}

/// Most touching pairs `validate` counts before it stops ("10000+").
const TOUCHING_MAX_PAIRS: usize = 10_000;
/// Most candidate pairs it compares before it stops (a mesh scaled to a
/// point puts every vertex in one cell).
const TOUCHING_MAX_TESTS: usize = 20_000_000;

/// What [`touching_vertices`] found.
struct Touching {
    /// Pairs found (at most [`TOUCHING_MAX_PAIRS`]).
    count: usize,
    /// The first 16 found, sorted, lower vertex id first.
    examples: Vec<[u32; 2]>,
    /// The search stopped at a cap: `count` is a lower bound.
    capped: bool,
}

/// Pairs `[a, b]` of interior vertices of one shell within `eps` of each
/// other that share no edge: the surface touches itself there. Boundary
/// vertices are left out (seams cut on import, open cards), and so are
/// vertices of different shells (parts that touch: kitbashing). Bounded:
/// stops after [`TOUCHING_MAX_PAIRS`] pairs or [`TOUCHING_MAX_TESTS`]
/// candidate tests.
fn touching_vertices(m: &Mesh, eps: f32) -> Touching {
    use std::collections::HashMap;
    let (shell, _) = m.shell_ids();
    let shell_of = |v: VertId| -> Option<u32> {
        let h = m.vertex_halfedge(v)?;
        let f = m.face(h).or_else(|| m.face(m.twin(h)))?;
        shell.get(f.index()).copied()
    };
    let eps = eps.max(f32::MIN_POSITIVE);
    // Cells keyed by shell too, so parts of other shells are never tested.
    let cell = |p: [f32; 3], s: u32| {
        let c = p.map(|x| (x / eps).floor() as i64);
        [c[0], c[1], c[2], s as i64]
    };
    let mut grid: HashMap<[i64; 4], Vec<VertId>> = HashMap::new();
    let mut verts: Vec<(VertId, u32)> = Vec::new();
    for v in m.vertices() {
        let p = m.position(v);
        if p.iter().any(|x| !x.is_finite()) || m.is_boundary_vertex(v) {
            continue;
        }
        let Some(s) = shell_of(v) else { continue };
        verts.push((v, s));
        grid.entry(cell(p, s)).or_default().push(v);
    }
    let mut t = Touching {
        count: 0,
        examples: Vec::new(),
        capped: false,
    };
    let mut tests = 0usize;
    'all: for &(v, s) in &verts {
        let p = m.position(v);
        let c = cell(p, s);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let Some(list) = grid.get(&[c[0] + dx, c[1] + dy, c[2] + dz, c[3]]) else {
                        continue;
                    };
                    for &w in list {
                        if w.raw() <= v.raw() {
                            continue;
                        }
                        tests += 1;
                        if tests > TOUCHING_MAX_TESTS {
                            t.capped = true;
                            break 'all;
                        }
                        if length(sub(p, m.position(w))) > eps
                            || m.vertex_neighbors(v).any(|n| n == w)
                        {
                            continue;
                        }
                        t.count += 1;
                        if t.examples.len() < 16 {
                            t.examples.push([v.raw(), w.raw()]);
                        }
                        if t.count >= TOUCHING_MAX_PAIRS {
                            t.capped = true;
                            break 'all;
                        }
                    }
                }
            }
        }
    }
    t.examples.sort_unstable();
    t
}

/// True if any face of `m` has a material.
fn has_material(m: &Mesh) -> bool {
    m.attr(AttrDomain::Face, MATERIAL)
        .and_then(|a| a.as_i32())
        .is_some_and(|l| m.faces().any(|f| l.get(f.index()).is_some_and(|&k| k >= 0)))
}

/// Triangles `validate` probes for self-intersections before it samples.
const SELF_INTERSECTION_PROBES: usize = 20_000;

fn unit(field: &str, v: Option<f32>, default: f32) -> Result<f32, CommandError> {
    let x = v.unwrap_or(default);
    if x.is_finite() && (0.0..=1.0).contains(&x) {
        Ok(x)
    } else {
        Err(CommandError::invalid_with(
            field,
            format!("must be in 0..=1, got {x}"),
            "0..=1",
            "",
        ))
    }
}

/// A finite length within ±[`crate::MAX_COORDINATE`].
fn finite(field: &str, x: f32) -> Result<f32, CommandError> {
    if !x.is_finite() {
        Err(CommandError::invalid(field, "must be a finite number"))
    } else if !super::in_coord_range(x) {
        Err(CommandError::invalid_with(
            field,
            format!("{x} is outside ±1e9"),
            "-1e9..=1e9",
            super::COORD_HINT,
        ))
    } else {
        Ok(x)
    }
}

/// Most copies `export_glb` writes as nodes of their own.
const MAX_COPY_NODES: usize = 1 << 16;

impl Session {
    pub(super) fn materials_snapshot(&self, tx: &mut Vec<Saved>) {
        tx.push(Saved::Materials(self.materials.clone()));
    }

    /// Index of a material equal to `m` (by name and values), or a new one
    /// (renamed `name.1`, ... if the name is taken by a different material).
    pub(super) fn intern_material(&mut self, m: MaterialInfo) -> usize {
        let same = |x: &MaterialInfo| {
            MaterialInfo {
                name: m.name.clone(),
                index: x.index,
                ..m.clone()
            } == *x
        };
        if let Some(i) = self
            .materials
            .iter()
            .position(|x| x.name == m.name && same(x))
        {
            return i;
        }
        let mut name = m.name.clone();
        let mut k = 1;
        while self.materials.iter().any(|x| x.name == name) {
            name = format!("{}.{k}", m.name);
            k += 1;
        }
        let index = self.materials.len();
        self.materials.push(MaterialInfo { name, index, ..m });
        index
    }

    /// Re-points an imported mesh's face `material` layer (file material
    /// indices) at session materials made from the file's materials, and
    /// keeps the images their texture maps use (`file_images` caches the
    /// file image -> session image name mapping across objects).
    #[inline(never)]
    pub(super) fn adopt_file_materials(
        &mut self,
        tx: &mut Vec<Saved>,
        mesh: &mut Mesh,
        file: &gltf::MaterialSet,
        file_images: &mut [Option<Option<String>>],
        warnings: &mut Vec<String>,
    ) {
        let Some(layer) = mesh
            .attr(AttrDomain::Face, MATERIAL)
            .and_then(|a| a.as_i32())
        else {
            return;
        };
        let mut keys: Vec<i32> = layer.iter().copied().filter(|&k| k >= 0).collect();
        keys.sort_unstable();
        keys.dedup();
        if keys.is_empty() {
            return;
        }
        self.materials_snapshot(tx);
        let map: Vec<(i32, i32)> = keys
            .into_iter()
            .map(|k| {
                let m = file
                    .materials
                    .get(k as usize)
                    .cloned()
                    .unwrap_or(gltf::Material {
                        name: format!("material{k}"),
                        ..Default::default()
                    });
                // Images this material uses, interned first.
                for t in m.textures().into_iter().flatten() {
                    if let (Some(slot), Some(img)) =
                        (file_images.get_mut(t.image), file.images.get(t.image))
                    {
                        if slot.is_none() {
                            *slot = Some(self.intern_file_image(img, warnings));
                        }
                    }
                }
                let names: &[Option<Option<String>>] = file_images;
                let info = texture_cmd::material_from_gltf(&m, &|i| {
                    names.get(i).cloned().flatten().flatten()
                });
                (k, self.intern_material(info) as i32)
            })
            .collect();
        if let Some(l) = mesh
            .attr_mut(AttrDomain::Face, MATERIAL)
            .and_then(|a| a.as_i32_mut())
        {
            for v in l.iter_mut() {
                if let Ok(i) = map.binary_search_by_key(v, |p| p.0) {
                    *v = map[i].1;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn export(
        &self,
        op: &str,
        objects: Option<Vec<String>>,
        normals: Option<NormalsArg>,
        angle_deg: Option<f32>,
        path: Option<String>,
        apply_modifiers: bool,
        pose_clip: bool,
        animations: bool,
        morph_normals: bool,
        max_influences: Option<u32>,
        include_hidden: bool,
        instancing: InstancingArg,
    ) -> Result<CommandResult, CommandError> {
        let max_influences = max_influences.unwrap_or(4);
        if max_influences != 4 && max_influences != 8 {
            return Err(CommandError::invalid_with(
                "max_influences",
                format!("must be 4 or 8, got {max_influences}"),
                "4 or 8",
                "4 is what three.js and most engines read; 8 adds JOINTS_1/WEIGHTS_1",
            ));
        }
        // Vertices with more skin influences than the file will hold.
        let mut over = 0usize;
        let mut warnings = Vec::new();
        let idxs = self.export_indices(objects, include_hidden, &mut warnings)?;
        // Default `object`: objects without shading state export as
        // `auto` did before (the same bits).
        let normals = normals.unwrap_or(NormalsArg::Object);
        if angle_deg.is_some() && !matches!(normals, NormalsArg::Auto | NormalsArg::Object) {
            return Err(CommandError::invalid_with(
                "angle_deg",
                "only applies to normals: \"auto\" (and \"object\", for objects without shading)",
                "0..=180 with normals \"auto\"",
                "drop angle_deg, or set normals to \"auto\"",
            ));
        }
        let angle = angle_deg.unwrap_or(30.0);
        if !angle.is_finite() || !(0.0..=180.0).contains(&angle) {
            return Err(CommandError::invalid_with(
                "angle_deg",
                format!("must be in 0..=180, got {angle}"),
                "0..=180",
                "30 keeps boxes crisp and cylinders round",
            ));
        }
        if let Some(p) = &path {
            if p.trim().is_empty() {
                return Err(CommandError::invalid(
                    "path",
                    "must not be empty; omit it to only return the bytes",
                ));
            }
        }
        // Materials used by the exported objects, renumbered from 0.
        let mut remap: Vec<i32> = vec![-1; self.materials.len()];
        let mut used: Vec<usize> = Vec::new();
        let mut scene = Scene::new();
        let mut skel_map: Vec<(String, usize)> = Vec::new();
        let mut bbox: Option<crate::Aabb> = None;
        let idxs_for_clip = idxs.clone();
        let mut lines = Vec::new();
        // Session name and shape keys of each scene object, in scene order.
        let mut scene_objs: Vec<(String, Vec<crate::shape_keys::ShapeKey>)> = Vec::new();
        let mut tree = self.export_tree(&idxs, animations, &mut warnings);
        if matches!(instancing, InstancingArg::Nodes) {
            let copies: usize = idxs
                .iter()
                .filter_map(|&i| self.objects[i].shared()?.1)
                .map(|x| x.len())
                .sum();
            if copies > MAX_COPY_NODES {
                return Err(CommandError::invalid_with(
                    "instancing",
                    format!("\"nodes\" writes one node per copy, and the sets have {copies} copies"),
                    format!("at most {MAX_COPY_NODES} copies with \"nodes\""),
                    "\"instancing\":\"gpu\" (EXT_mesh_gpu_instancing) stores any number compactly; or export fewer sets",
                ));
            }
        }
        // Linked copies and animated sets that get a mesh of their own,
        // before any is built.
        let own: u64 = idxs
            .iter()
            .enumerate()
            .filter_map(|(at, &i)| {
                let (mesh, items) = self.objects[i].shared()?;
                let place = tree.as_ref().and_then(|t| Some((t, t.node[at]?)));
                let own = match items {
                    None => !place.is_some_and(|(t, k)| t.links(k)),
                    Some(_) => place.is_some_and(|(t, k)| t.moved[k]),
                };
                own.then_some(mesh.mesh.num_faces() as u64)
            })
            .fold(0, u64::saturating_add);
        if own > self.max_total_faces() {
            return Err(super::scene_cmd::copies_over(op, "objects", own, self.max_total_faces(), true));
        }
        // Scene object of each shared mesh written so far.
        let mut shared_objs: Vec<(*const super::scene_cmd::SharedMesh, usize)> = Vec::new();
        for (at, i) in idxs.into_iter().enumerate() {
            let o = &self.objects[i];
            let place = tree.as_ref().and_then(|t| t.node[at]);
            if let (Some(t), Some(k)) = (&mut tree, place) {
                match o.content() {
                    ObjectContent::Camera(c) => t.tree.nodes[k].content = NodeContent::Camera(*c),
                    ObjectContent::Light(l) => t.tree.nodes[k].content = NodeContent::Light(*l),
                    _ => {}
                }
            }
            if o.is_node_only() {
                continue;
            }
            // Shared meshes stay in their own space, written once.
            let own_space = match (o.shared(), &mut tree, place) {
                (Some((s, items)), Some(t), Some(k)) => {
                    if t.sheared[k] {
                        warnings.push(format!(
                            "'{}' is sheared, which a glTF node cannot hold: {}",
                            o.name,
                            if items.is_some() { "its copies are written without the shear" } else { "it is written with a mesh of its own" }
                        ));
                    }
                    let link = t.links(k) || items.is_some();
                    // The keys of an animated set drive a scene object, so
                    // it gets one of its own: its mesh is then stored twice.
                    let alone = items.is_some() && t.moved[k];
                    let known = shared_objs.iter().filter(|_| !alone).find(|(p, _)| *p == Arc::as_ptr(s)).map(|x| x.1);
                    let object = known.unwrap_or(scene.objects.len());
                    if link {
                        if let Some(b) = object_bboxes(o).0 {
                            let b = crate::Aabb { min: b.min, max: b.max };
                            bbox = Some(bbox.map_or(b, |a| crate::Aabb {
                                min: std::array::from_fn(|k| a.min[k].min(b.min[k])),
                                max: std::array::from_fn(|k| a.max[k].max(b.max[k])),
                            }));
                        }
                        t.tree.nodes[k].content = match items {
                            Some(x) => {
                                let (items, sheared) = t.items(k, &o.frame(), x);
                                if sheared {
                                    warnings.push(format!(
                                        "'{}' is sheared, which a glTF node cannot hold: its copies are written without the shear",
                                        o.name
                                    ));
                                }
                                NodeContent::Instances { object, items }
                            }
                            None => NodeContent::Object(object),
                        };
                        if known.is_some() {
                            continue;
                        }
                        if !alone {
                            shared_objs.push((Arc::as_ptr(s), object));
                        }
                    }
                    link
                }
                _ => false,
            };
            if let Some(h) = &o.hair {
                if let Some(b) = h.curves.bounding_box() {
                    bbox = Some(match bbox {
                        None => b,
                        Some(a) => crate::Aabb {
                            min: std::array::from_fn(|k| a.min[k].min(b.min[k])),
                            max: std::array::from_fn(|k| a.max[k].max(b.max[k])),
                        },
                    });
                }
                lines.push(h.line_set(&o.name));
                continue;
            }
            let sk = match &o.skeleton {
                Some(sn) => match skel_map.iter().find(|(n, _)| n == sn) {
                    Some((_, k)) => Some(*k),
                    None => {
                        let s = self.skeleton(sn).cloned().unwrap_or_default();
                        let k = scene.add_skeleton(s);
                        skel_map.push((sn.clone(), k));
                        Some(k)
                    }
                },
                None => None,
            };
            let mut mesh = if let (true, Some((s, _))) = (own_space, o.shared()) {
                s.mesh.clone()
            } else if o.shared().is_some() {
                o.world_mesh(op, self.max_total_faces())?.into_owned()
            } else if apply_modifiers {
                // Built once from the stack's stages, not copied out of the
                // cache (the same mesh as `evaluated()`).
                o.evaluated_view().into_mesh()
            } else {
                o.mesh.clone()
            };
            if let Some(l) = mesh
                .attr_mut(AttrDomain::Face, MATERIAL)
                .and_then(|a| a.as_i32_mut())
            {
                for v in l.iter_mut() {
                    let Some(&r) = usize::try_from(*v).ok().and_then(|k| remap.get(k)) else {
                        *v = -1;
                        continue;
                    };
                    if r >= 0 {
                        *v = r;
                        continue;
                    }
                    used.push(*v as usize);
                    remap[*v as usize] = used.len() as i32 - 1;
                    *v = used.len() as i32 - 1;
                }
            }
            if let Some(b) = mesh.bounding_box().filter(|_| !own_space) {
                bbox = Some(match bbox {
                    None => b,
                    Some(a) => crate::Aabb {
                        min: std::array::from_fn(|k| a.min[k].min(b.min[k])),
                        max: std::array::from_fn(|k| a.max[k].max(b.max[k])),
                    },
                });
            }
            // Weights are written only with a non-empty skeleton (a skin).
            // Raw entries are counted: export does not merge a repeated
            // joint, so the trim can drop a real influence.
            let skinned = sk.is_some_and(|k| !scene.skeletons[k].is_empty());
            if let (true, Some(w)) = (skinned, mesh.skin_weights()) {
                over += mesh
                    .vertices()
                    .filter(|v| {
                        v.index() < w.len() && w.get(v.index()).len() > max_influences as usize
                    })
                    .count();
            }
            let keys = self.export_shape_keys(o, &mut mesh, apply_modifiers, &mut warnings);
            if let (Some(t), Some(k), false) = (&mut tree, place, own_space) {
                t.tree.nodes[k].content = NodeContent::Object(scene.objects.len());
                if !t.world[k].is_identity() {
                    // In the node's space; exact also where the file's
                    // numbers round or cannot hold the object's shear.
                    let inv = t.world[k].inverse().unwrap_or_default();
                    crate::scene_graph::transform_mesh(&mut mesh, &inv);
                }
            }
            let k = scene.add_object(&o.name, mesh, sk);
            scene.objects[k].shape_keys = keys.clone();
            scene_objs.push((o.name.clone(), keys));
        }
        if animations && !self.actions.is_empty() {
            let (mut actions, skipped) = self.scene_actions(&skel_map, &scene_objs);
            let written: Vec<&str> = scene_objs.iter().map(|o| o.0.as_str()).collect();
            for (from, to) in self.clip_names_in_file(&written) {
                if let Some(a) = actions.iter_mut().find(|a| a.name == from) {
                    a.name = to;
                }
            }
            if skipped > 0 {
                warnings.push(format!(
                    "{skipped} action channel(s) drive objects, skeletons or shape keys that are not exported and were left out"
                ));
            }
            scene.actions = actions;
        }
        warnings.extend(self.live_constraints_warning(&idxs_for_clip));
        let clip = if pose_clip {
            Some(self.pose_clip(&idxs_for_clip, &skel_map, &mut warnings)?)
        } else {
            None
        };
        let (materials, images) = self.export_materials(&used);
        let opts = gltf::ExportOptions {
            normals: match normals {
                NormalsArg::Auto => gltf::ExportNormals::Auto(angle),
                NormalsArg::Flat => gltf::ExportNormals::Flat,
                NormalsArg::Smooth => gltf::ExportNormals::Smooth,
                NormalsArg::Keep => gltf::ExportNormals::Keep,
                NormalsArg::Object => gltf::ExportNormals::Object(angle),
            },
            materials,
            images,
            pose_clip: clip,
            lines,
            morph_normals,
            max_influences: max_influences as usize,
            tree: tree.map(|t| t.tree),
            instancing: match instancing {
                InstancingArg::Nodes => gltf::InstanceExport::Nodes,
                InstancingArg::Gpu => gltf::InstanceExport::Gpu,
            },
        };
        if over > 0 {
            warnings.push(format!(
                "{over} vertices have more than {max_influences} skin influences: the {max_influences} largest were written, rescaled to sum to 1 (weights_limit trims them in the session; max_influences: 8 writes up to 8)"
            ));
        }
        let (glb, st) =
            gltf::write_glb(&scene, &opts).map_err(|e| CommandError::Export {
                reason: e.to_string(),
            })?;
        if st.fallback_tangents > 0 {
            warnings.push(format!(
                "{} vertex tangent(s) were parallel to their normal (or missing): written as an arbitrary direction across the normal; re-run the op that made them after editing normals",
                st.fallback_tangents
            ));
        }
        if st.nonuniform_animated_joints > 0 {
            warnings.push(format!(
                "{} animated joint(s) have a non-uniformly scaled bind: glTF applies their keys after that scale, so viewers show them only approximately",
                st.nonuniform_animated_joints
            ));
        }
        if st.skinned_object_channels > 0 {
            warnings.push(format!(
                "{} object transform channel(s) drive skinned objects and were left out: glTF ignores a skinned mesh's own transform (key the skeleton's joints instead)",
                st.skinned_object_channels
            ));
        }
        if st.resampled_weight_channels > 0 {
            warnings.push(format!(
                "{} object(s) key shape-key weights with mixed interpolations: written as one linear weights channel per object (glTF allows one), exact at the keys",
                st.resampled_weight_channels
            ));
        }
        if st.nonuniform_pose_joints > 0 {
            warnings.push(format!(
                "{} posed joint(s) have a non-uniformly scaled bind: glTF applies the clip's rotation after that scale, so viewers show the pose only approximately (preview is exact)",
                st.nonuniform_pose_joints
            ));
        }
        Ok(CommandResult {
            op: op.into(),
            glb_bytes: Some(glb.len()),
            glb_base64: Some(base64::encode(&glb)),
            path,
            stats: Some(Stats {
                tris: st.triangles,
                vertices: st.vertices,
                faces: None,
                bbox: bbox.map(bbox_info),
                glb_bytes: Some(glb.len()),
                line_segments: (st.line_segments > 0).then_some(st.line_segments),
                ..Default::default()
            }),
            warnings,
            ..Default::default()
        })
    }

    /// The shape keys `o` exports with `mesh` (what export writes): their
    /// offset layers on `mesh`. With modifiers applied, each key's offsets
    /// are the stack evaluated on the key's shape minus the stack on the
    /// basis (so a mirror modifier mirrors them too); a key whose shape
    /// changes the evaluated vertex count keeps the offsets the stack
    /// carried, and one without any is dropped (warned).
    pub(super) fn export_shape_keys(
        &self,
        o: &SessionObject,
        mesh: &mut crate::Mesh,
        apply_modifiers: bool,
        warnings: &mut Vec<String>,
    ) -> Vec<crate::shape_keys::ShapeKey> {
        use crate::shape_keys as sk;
        if o.shape_keys.is_empty() {
            return Vec::new();
        }
        let mut keys = Vec::with_capacity(o.shape_keys.len());
        let evaluate = apply_modifiers && !o.modifiers.is_empty();
        for k in &o.shape_keys {
            if evaluate {
                if let Some(d) = sk::offsets(&o.mesh, &k.name) {
                    let mut shaped = o.mesh.clone();
                    for (p, x) in shaped.positions_mut().iter_mut().zip(d) {
                        *p = [p[0] + x[0], p[1] + x[1], p[2] + x[2]];
                    }
                    let ev = o.modifiers.evaluate(&shaped).mesh;
                    if ev.vertex_slots() == mesh.vertex_slots() {
                        let off = sk::offsets_to(mesh, ev.positions());
                        sk::set_offsets(mesh, &k.name, off);
                    }
                }
            }
            if sk::offsets(mesh, &k.name).is_some() {
                keys.push(k.clone());
            } else {
                warnings.push(format!(
                    "shape key '{}' of '{}' has no offsets on the exported mesh (an edit or modifier dropped them) and was left out",
                    k.name, o.name
                ));
            }
        }
        // Relative keys that were left out: relative to the basis.
        let names: Vec<String> = keys.iter().map(|k| k.name.clone()).collect();
        for k in keys.iter_mut() {
            if k.relative_to.as_ref().is_some_and(|r| !names.contains(r)) {
                k.relative_to = None;
            }
        }
        keys
    }

    /// `export_stl`: one binary STL of the objects (default all).
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn export_stl(
        &self,
        op: &str,
        objects: Option<Vec<String>>,
        apply_modifiers: bool,
        z_up: bool,
        path: Option<String>,
        posed: bool,
        include_hidden: bool,
    ) -> Result<CommandResult, CommandError> {
        if posed && !apply_modifiers {
            return Err(CommandError::invalid_with(
                "posed",
                "a pose applies to the evaluated mesh, not the cage",
                "posed with apply_modifiers true (the default)",
                "drop \"apply_modifiers\":false, or drop \"posed\"",
            ));
        }
        let mut warnings = Vec::new();
        let idxs = self.export_indices(objects, include_hidden, &mut warnings)?;
        if let Some(p) = &path {
            if p.trim().is_empty() {
                return Err(CommandError::invalid(
                    "path",
                    "must not be empty; omit it to only return the bytes",
                ));
            }
        }
        self.check_copies_of(op, &idxs)?;
        // What each object writes: its posed mesh, its evaluated stack read
        // in place (no mesh built for it), or its cage.
        enum Src<'a> {
            Posed(Box<Mesh>),
            Evaluated(crate::modifiers::EvaluationView<'a>),
            Cage(&'a Mesh),
            Built(Box<Mesh>),
        }
        let srcs: Vec<Src> = idxs
            .iter()
            .map(|&i| -> Result<Src, CommandError> {
                let o = &self.objects[i];
                let shown = if posed { self.posed_of(o) } else { None };
                Ok(match shown {
                    Some(m) => Src::Posed(Box::new(m)),
                    _ if o.shared().is_some() => Src::Built(Box::new(o.world_mesh(op, u64::MAX)?.into_owned())),
                    None if apply_modifiers => Src::Evaluated(o.evaluated_view()),
                    None => Src::Cage(&o.mesh),
                })
            })
            .collect::<Result<_, _>>()?;
        let refs: Vec<crate::MeshView> = srcs
            .iter()
            .map(|s| match s {
                Src::Posed(m) => crate::MeshView::of(m),
                Src::Evaluated(v) => v.mesh_view(),
                Src::Cage(m) => crate::MeshView::of(m),
                Src::Built(m) => crate::MeshView::of(m),
            })
            .collect();
        let stl = crate::io::stl::stl_views(&refs, z_up).map_err(|e| CommandError::Export {
            reason: format!("{e}; export fewer objects or decimate them"),
        })?;
        let tris = (stl.len() - 84) / 50;
        let mut bbox: Option<crate::Aabb> = None;
        let mut vertices = 0;
        for m in &refs {
            vertices += m.num_vertices();
            if let Some(b) = m.bounding_box() {
                bbox = Some(match bbox {
                    None => b,
                    Some(a) => crate::Aabb {
                        min: std::array::from_fn(|k| a.min[k].min(b.min[k])),
                        max: std::array::from_fn(|k| a.max[k].max(b.max[k])),
                    },
                });
            }
        }
        Ok(CommandResult {
            op: op.into(),
            stl_bytes: Some(stl.len()),
            stl_base64: Some(base64::encode(&stl)),
            path,
            stats: Some(Stats {
                tris,
                vertices,
                faces: None,
                bbox: bbox.map(bbox_info),
                ..Default::default()
            }),
            warnings,
            ..Default::default()
        })
    }

    /// The objects an export writes, in session order: `objects` (checked;
    /// default all), without hidden ones (`set_visibility`) unless
    /// `include_hidden`. Naming only hidden objects is an error; naming
    /// some among visible ones leaves them out with a warning. So are curve
    /// objects, which have no faces.
    pub(super) fn export_indices(
        &self,
        objects: Option<Vec<String>>,
        include_hidden: bool,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<usize>, CommandError> {
        let mut idxs = self.shown_indices(objects, include_hidden, warnings)?;
        let mut curves: Vec<&str> = Vec::new();
        idxs.retain(|&i| {
            let o = &self.objects[i];
            if o.curve.is_some() {
                curves.push(&o.name);
            }
            o.curve.is_none()
        });
        if curves.is_empty() {
            return Ok(idxs);
        }
        let names = format!("'{}'", curves.join("', '"));
        if idxs.is_empty() {
            return Err(CommandError::Export {
                reason: format!("{names}: only curves, which have no faces; curve_to_mesh makes a mesh of one"),
            });
        }
        warnings.push(format!(
            "{names}: curves were left out (curve_to_mesh makes a mesh of one)"
        ));
        Ok(idxs)
    }

    fn shown_indices(
        &self,
        objects: Option<Vec<String>>,
        include_hidden: bool,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<usize>, CommandError> {
        let named = objects.is_some();
        let idxs: Vec<usize> = match objects {
            Some(names) => {
                if names.is_empty() {
                    return Err(CommandError::invalid(
                        "objects",
                        "must not be empty; omit it to export everything",
                    ));
                }
                names
                    .iter()
                    .map(|n| self.require(n))
                    .collect::<Result<_, _>>()?
            }
            None => (0..self.objects.len()).collect(),
        };
        if idxs.is_empty() {
            return Err(CommandError::Export {
                reason: "the session has no objects".into(),
            });
        }
        if include_hidden {
            return Ok(idxs);
        }
        let (shown, hidden): (Vec<usize>, Vec<usize>) =
            idxs.into_iter().partition(|&i| !self.objects[i].hidden);
        if hidden.is_empty() {
            return Ok(shown);
        }
        let list = |n: usize| {
            let names: Vec<String> = hidden
                .iter()
                .take(n)
                .map(|&i| format!("'{}'", self.objects[i].name))
                .collect();
            let more = hidden.len().saturating_sub(n);
            if more > 0 {
                format!("{} and {more} more", names.join(", "))
            } else {
                names.join(", ")
            }
        };
        if shown.is_empty() {
            return Err(CommandError::invalid_with(
                if named { "objects" } else { "include_hidden" },
                format!(
                    "every object to export is hidden ({}); nothing to write",
                    list(8)
                ),
                "at least one visible object, or include_hidden true",
                "show one with {\"op\":\"set_visibility\",\"object\":\"NAME\",\"hidden\":false}, or add \"include_hidden\":true",
            ));
        }
        if named {
            warnings.push(format!(
                "{} hidden (set_visibility) and left out; \"include_hidden\":true exports hidden objects",
                list(8)
            ));
        }
        Ok(shown)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn inset(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        faces: Option<Vec<u32>>,
        thickness: f32,
        depth: Option<f32>,
        individual: bool,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let faces = self.resolve_faces(idx, faces)?;
        let thickness = finite("thickness", thickness)?;
        if thickness < 0.0 {
            return Err(CommandError::invalid_with(
                "thickness",
                format!("must be >= 0, got {thickness}"),
                ">= 0",
                "to push the faces in, use a negative depth",
            ));
        }
        let depth = finite("depth", depth.unwrap_or(0.0))?;
        if thickness == 0.0 && depth == 0.0 {
            return Err(CommandError::invalid_with(
                "thickness",
                "thickness and depth are both 0, so the inset faces would sit on the old ones with zero-area ring faces",
                "> 0 (or a non-zero depth)",
                "give a thickness such as 0.05",
            ));
        }
        if !individual && region_border_edges(&self.objects[idx].mesh, &faces) == 0 {
            let mut res = self.base_result(op, idx);
            res.warnings.push(
                "inset: the selection covers the whole closed surface, so it has no outline to inset; nothing changed. Use individual: true to inset each face".into(),
            );
            return Ok(res);
        }
        let fs: Vec<FaceId> = faces.into_iter().map(FaceId::new).collect();
        let mut res = self.run_edit_tagged(tx, op, idx, super::tags::TagRule::Inset, |m| {
            let r =
                crate::ops::inset_faces(m, &fs, thickness, depth, individual).map_err(
                    |e| match e {
                        crate::ops::InsetError::TooThick {
                            face,
                            max_thickness,
                        } => CommandError::invalid_with(
                            "thickness",
                            format!(
                                "{thickness} folds face {} over itself (degenerate faces)",
                                face.raw()
                            ),
                            format!("< about {max_thickness:.4} for that face"),
                            "lower thickness",
                        ),
                        e => failed("inset", e),
                    },
                )?;
            Ok(OpOutcome {
                select_faces: Some(r.inner_faces),
                ..Default::default()
            })
        })?;
        if thickness == 0.0 {
            res.warnings.push(
                "inset: thickness 0 with a depth is the same as extrude; the outline did not move"
                    .into(),
            );
        }
        Ok(res)
    }

    #[inline(never)]
    pub(super) fn displace(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        noise: NoiseArg,
        faces: Option<Vec<u32>>,
        vertices: Option<Vec<u32>>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let amplitude = finite("noise.amplitude", noise.amplitude.unwrap_or(0.1))?;
        let frequency = noise.frequency.unwrap_or(1.0);
        if !frequency.is_finite() || frequency <= 0.0 || !super::in_coord_range(frequency) {
            return Err(CommandError::invalid_with(
                "noise.frequency",
                format!("must be > 0 and <= 1e9, got {frequency}"),
                "> 0 and <= 1e9",
                "about 1 / (feature size); 2 gives bumps about half a unit across",
            ));
        }
        let octaves = noise.octaves.unwrap_or(1);
        if !(1..=8).contains(&octaves) {
            return Err(CommandError::invalid_with(
                "noise.octaves",
                format!("must be in 1..=8, got {octaves}"),
                "1..=8",
                "",
            ));
        }
        let lacunarity = noise.lacunarity.unwrap_or(2.0);
        if !lacunarity.is_finite() || lacunarity <= 0.0 || !super::in_coord_range(lacunarity) {
            return Err(CommandError::invalid_with(
                "noise.lacunarity",
                format!("must be > 0 and <= 1e9, got {lacunarity}"),
                "> 0 and <= 1e9",
                "",
            ));
        }
        let gain = noise.gain.unwrap_or(0.5);
        if !gain.is_finite() || gain < 0.0 || !super::in_coord_range(gain) {
            return Err(CommandError::invalid_with(
                "noise.gain",
                format!("must be >= 0 and <= 1e9, got {gain}"),
                ">= 0 and <= 1e9",
                "",
            ));
        }
        let o = &self.objects[idx];
        let verts: Vec<u32> = match (faces, vertices) {
            (Some(_), Some(_)) => {
                return Err(CommandError::invalid(
                    "faces",
                    "give faces or vertices, not both",
                ))
            }
            (Some(f), None) => {
                select::check_faces(&o.mesh, &o.name, &f)?;
                select::face_vertices(&o.mesh, &f)
            }
            (None, Some(v)) => {
                select::check_vertices(&o.mesh, &o.name, &v)?;
                Selection::new(Domain::Vertices, v).ids
            }
            (None, None) => o.mesh.vertices().map(|v| v.raw()).collect(),
        };
        if amplitude == 0.0 {
            let mut res = self.base_result(op, idx);
            res.warnings
                .push("displace: amplitude is 0; nothing moved".into());
            return Ok(res);
        }
        if has_normals(&o.mesh) {
            self.save_object(tx, &object);
        } else {
            self.save_positions(tx, idx);
        }
        let params = crate::ops::NoiseParams {
            seed: noise.seed.unwrap_or(0),
            amplitude: amplitude as f64,
            frequency: frequency as f64,
            octaves,
            lacunarity: lacunarity as f64,
            gain: gain as f64,
        };
        let ids: Vec<VertId> = verts.iter().map(|&v| VertId::new(v)).collect();
        let mesh = &mut self.obj_mut(idx).mesh;
        crate::ops::displace(mesh, &params, Some(&ids));
        strip_normals(mesh);
        let mut res = self.base_result(op, idx);
        res.moved_vertices = Some(ids.len());
        res.changed_objects = vec![object];
        Ok(res)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn set_material(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        name: Option<String>,
        color: Option<Vec<f32>>,
        metallic: Option<f32>,
        roughness: Option<f32>,
        target: Option<Target>,
        faces: Option<Vec<u32>>,
        extras: texture_cmd::MaterialExtras,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let name = name.unwrap_or_else(|| object.clone());
        if name.trim().is_empty() {
            return Err(CommandError::invalid("name", "must not be empty"));
        }
        let color: Option<[f32; 4]> = color
            .map(|c| texture_cmd::parse_color("color", &c))
            .transpose()?;
        let metallic = metallic
            .map(|m| unit("metallic", Some(m), 0.0))
            .transpose()?;
        let roughness = roughness
            .map(|r| unit("roughness", Some(r), 0.8))
            .transpose()?;
        let face_ids: Vec<u32> = match (faces, target) {
            (Some(_), Some(_)) => {
                return Err(CommandError::invalid(
                    "target",
                    "give faces or target, not both",
                ))
            }
            (Some(f), None) => self.resolve_faces(idx, Some(f))?,
            (None, Some(Target::Selection)) => self.resolve_faces(idx, None)?,
            (None, _) => self.objects[idx].mesh.faces().map(|f| f.raw()).collect(),
        };
        // The material as it will be (validated before anything changes).
        let existing = self.materials.iter().position(|m| m.name == name);
        let mut updated = match existing {
            Some(i) => self.materials[i].clone(),
            None => MaterialInfo {
                name: name.clone(),
                index: self.materials.len(),
                color: [0.8, 0.8, 0.8, 1.0],
                metallic: 0.0,
                roughness: 0.8,
                ..Default::default()
            },
        };
        self.apply_material_extras(&mut updated, extras)?;
        self.materials_snapshot(tx);
        let mi = match existing {
            Some(i) => {
                self.materials[i] = updated;
                let m = &mut self.materials[i];
                if let Some(c) = color {
                    m.color = c;
                }
                if let Some(x) = metallic {
                    m.metallic = x;
                }
                if let Some(x) = roughness {
                    m.roughness = x;
                }
                i
            }
            None => {
                self.materials.push(MaterialInfo {
                    color: color.unwrap_or(updated.color),
                    metallic: metallic.unwrap_or(updated.metallic),
                    roughness: roughness.unwrap_or(updated.roughness),
                    ..updated
                });
                self.materials.len() - 1
            }
        };
        self.save_object(tx, &object);
        let mesh = &mut self.obj_mut(idx).mesh;
        if mesh.attr(AttrDomain::Face, MATERIAL).is_none() {
            let n = mesh.face_slots();
            let _ = mesh.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(vec![-1; n]));
        }
        let layer = mesh
            .attr_mut(AttrDomain::Face, MATERIAL)
            .and_then(|a| a.as_i32_mut());
        let Some(layer) = layer else {
            return Err(CommandError::invalid(
                "object",
                "its face 'material' layer is not integer; cannot assign materials",
            ));
        };
        for &f in &face_ids {
            layer[f as usize] = mi as i32;
        }
        let mut res = self.base_result(op, idx);
        res.changed_objects = vec![object];
        res.material = Some(self.materials[mi].clone());
        res.assigned_faces = Some(face_ids.len());
        Ok(res)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn duplicate(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        object: String,
        name: Option<String>,
        translate: Option<[f32; 3]>,
        rotate_deg: Option<[f32; 3]>,
        scl: Option<ScaleArg>,
        pivot: Option<Pivot>,
        linked: bool,
        on_edit: Option<LinkedEdit>,
    ) -> Result<CommandResult, CommandError> {
        let idx = self.require(&object)?;
        let name = match name {
            Some(n) => {
                self.check_new_name(&n)?;
                n
            }
            None => self.unique_name(&object),
        };
        let xf = (translate, rotate_deg, scl, pivot);
        if let Some(r) = self.duplicate_node(tx, op, idx, &name, linked, on_edit, xf)? {
            return Ok(r);
        }
        let mut src = SessionObject::clone(&self.objects[idx]);
        if src.shared().is_some() {
            // An ordinary copy of a linked object has its own mesh.
            src.mesh = src.world_mesh(op, self.max_faces())?.into_owned();
            src.uv0_generated = src.shared().is_some_and(|(s, _)| s.uv0_generated);
        }
        self.insert_object(tx, name.clone(), std::mem::take(&mut src.mesh), src.skeleton.clone());
        let new = self.objects.len() - 1;
        self.copy_placement(&src, new);
        self.obj_mut(new).selection = src.selection;
        self.obj_mut(new).uv0_generated = src.uv0_generated;
        self.obj_mut(new).shape_keys = src.shape_keys;
        // A copy of a hidden object (a second cutter) stays hidden.
        self.obj_mut(new).hidden = src.hidden;
        let far = self.copy_animal(tx, idx, new)?;
        let mut res = if translate.is_some() || rotate_deg.is_some() || scl.is_some() {
            self.transform(
                tx,
                op,
                name.clone(),
                Some(Target::Object),
                None,
                None,
                translate,
                rotate_deg,
                scl,
                pivot,
                None,
            )?
        } else {
            if pivot.is_some() {
                return Err(CommandError::invalid(
                    "pivot",
                    "only applies with translate, rotate_deg or scale",
                ));
            }
            self.base_result(op, new)
        };
        res.moved_vertices = None;
        res.created_objects = std::iter::once(name).chain(far).collect();
        res.changed_objects = res.created_objects.clone();
        res.creature = self.creature_now(new);
        Ok(res)
    }

    #[inline(never)]
    pub(super) fn join(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        objects: Vec<String>,
        name: Option<String>,
        keep_sources: bool,
    ) -> Result<CommandResult, CommandError> {
        if objects.len() < 2 {
            return Err(CommandError::invalid_with(
                "objects",
                format!("needs at least 2 objects, got {}", objects.len()),
                ">= 2 object names",
                "to copy one object use duplicate",
            ));
        }
        for (i, n) in objects.iter().enumerate() {
            self.require(n)?;
            if objects[..i].contains(n) {
                return Err(CommandError::invalid(
                    "objects",
                    format!("'{n}' is listed twice"),
                ));
            }
        }
        let first = Arc::clone(&self.objects[self.require(&objects[0])?]);
        let skel = first.skeleton.clone();
        if let Some(n) = objects
            .iter()
            .find(|n| self.object(n).map(|o| &o.skeleton) != Some(&skel))
        {
            return Err(CommandError::invalid_with(
                "objects",
                format!(
                    "'{n}' is skinned to a different skeleton than '{}'",
                    objects[0]
                ),
                "objects that are all unskinned, or all skinned to one skeleton",
                "join unskinned props, or parts of one rig",
            ));
        }
        let name = name.unwrap_or_else(|| objects[0].clone());
        if name.trim().is_empty() {
            return Err(CommandError::invalid("name", "must not be empty"));
        }
        let reuses_source = !keep_sources && objects.contains(&name);
        if self.find(&name).is_some() && !reuses_source {
            return Err(CommandError::ObjectExists { name });
        }
        let parts: Vec<&Mesh> = objects
            .iter()
            .map(|n| &self.object(n).expect("checked").mesh)
            .collect();
        let generated = objects
            .iter()
            .all(|n| self.object(n).is_some_and(|o| o.uv0_generated));
        // Joined hidden cutters stay a hidden cutter; any visible part
        // makes the result visible.
        let hidden = objects
            .iter()
            .all(|n| self.object(n).is_some_and(|o| o.hidden));
        // Each part keeps its own material, so parts never painted stay
        // grey next to painted ones: say which, before they surprise.
        let painted: Vec<bool> = parts.iter().map(|m| has_material(m)).collect();
        let unpainted: Vec<&str> = objects
            .iter()
            .zip(&painted)
            .filter(|(_, &p)| !p)
            .map(|(n, _)| n.as_str())
            .collect();
        let join_warning = (painted.contains(&true) && !unpainted.is_empty()).then(|| {
            let list = unpainted
                .iter()
                .take(8)
                .map(|n| format!("'{n}'"))
                .collect::<Vec<_>>()
                .join(", ");
            let more = if unpainted.len() > 8 { ", ..." } else { "" };
            let (verb, it) = if unpainted.len() == 1 { ("stays", "it") } else { ("stay", "them") };
            format!(
                "join: {list}{more} had no material and {verb} grey (each part keeps its own); set_material {it} before joining (set_material on the joined object without faces repaints every part)"
            )
        });
        // Shape keys merge by name; a key that differs from the
        // same-named key of an earlier part is renamed in its part, so no
        // part changes shape. Parts without a key get zero offsets (join
        // fills missing layers with zeros).
        let plan = self.plan_join_keys(&objects);
        // Each part keeps only the offset layers of its kept keys, under
        // their joined names: join_meshes zero-fills every layer of every
        // part, so dropped and stray layers go first (the budget check
        // counts exactly these).
        let stripped: Vec<Option<Mesh>> = parts
            .iter()
            .zip(&plan.parts)
            .map(|(m, kept)| {
                crate::shape_keys::has_offsets(m).then(|| {
                    let keep: crate::hash::FxHashSet<&str> =
                        kept.iter().map(|x| x.0.as_str()).collect();
                    let mut c = (*m).clone();
                    c.vattrs.layers.retain(|(n, _)| {
                        n.strip_prefix(crate::shape_keys::LAYER_PREFIX)
                            .is_none_or(|k| keep.contains(k))
                    });
                    for (from, to) in kept {
                        if from != to {
                            crate::shape_keys::rename_offsets(&mut c, from, to);
                        }
                    }
                    c
                })
            })
            .collect();
        let parts: Vec<&Mesh> = parts
            .iter()
            .zip(&stripped)
            .map(|(m, r)| r.as_ref().unwrap_or(m))
            .collect();
        let mut keys = plan.keys;
        let dropped_keys = plan.dropped;
        let mut mesh = crate::ops::join_meshes(&parts).map_err(|e| failed("join", e))?;
        strip_normals(&mut mesh);
        // No orphan offsets: layers of keys the joined object does not have
        // (a part's stray layer, keys over the limit) go.
        let stray: Vec<String> = mesh
            .vattrs
            .layers
            .iter()
            .filter_map(|(n, _)| {
                let k = n.strip_prefix(crate::shape_keys::LAYER_PREFIX)?;
                (!keys.iter().any(|x| x.name == k)).then(|| n.clone())
            })
            .collect();
        for n in stray {
            mesh.remove_attr(AttrDomain::Vertex, &n);
        }
        let names: Vec<String> = keys.iter().map(|k| k.name.clone()).collect();
        for k in keys.iter_mut() {
            if k.relative_to.as_ref().is_some_and(|r| !names.contains(r)) {
                k.relative_to = None;
            }
        }
        let mut res = CommandResult {
            op: op.into(),
            ..Default::default()
        };
        res.warnings.extend(join_warning);
        res.warnings.extend(plan.warnings);
        if dropped_keys > 0 {
            res.warnings.push(format!(
                "join: {dropped_keys} shape key(s) were left out (an object holds at most {} keys)",
                crate::shape_keys::MAX_SHAPE_KEYS
            ));
        }
        // A pose carries over when every part (all on one skeleton) has the
        // same one; otherwise the joined object starts in bind pose.
        let poses: Vec<Option<super::ObjectPose>> = objects
            .iter()
            .map(|n| self.object(n).and_then(|o| o.pose.clone()))
            .collect();
        let pose = if poses.iter().all(|p| p.is_some() && *p == poses[0]) {
            poses[0].clone()
        } else {
            if poses.iter().any(Option::is_some) {
                res.warnings.push(
                    "the parts had different poses (or some none), so the joined object is in bind pose; pose it again"
                        .into(),
                );
            }
            None
        };
        let animals: Vec<String> = objects
            .iter()
            .filter(|n| self.object(n).is_some_and(|o| o.creature.is_some()))
            .cloned()
            .collect();
        let animal = animals.first().and_then(|n| self.object(n)?.creature.clone());
        if !keep_sources {
            for n in &objects {
                self.save_object(tx, n);
                let i = self.require(n)?;
                self.objects.remove(i);
                if *n != name {
                    res.deleted_objects.push(n.clone());
                }
            }
        }
        self.insert_object(tx, name.clone(), mesh, skel);
        let new = self.objects.len() - 1;
        self.obj_mut(new).uv0_generated = generated;
        self.obj_mut(new).pose = pose;
        self.obj_mut(new).shape_keys = keys;
        self.obj_mut(new).hidden = hidden;
        self.copy_placement(&first, new);
        self.join_animal(new, &animals, animal, keep_sources, &mut res);
        let base = self.base_result(op, new);
        res.object = base.object;
        res.counts = base.counts;
        res.selection = base.selection;
        res.stats = base.stats;
        if !reuses_source {
            res.created_objects.push(name.clone());
        }
        // A removed source that was a boolean operand: its users now pass
        // their input through (as after delete_object).
        for n in &res.deleted_objects {
            res.warnings.extend(self.operand_users(n));
            res.warnings.extend(self.constraint_users(n));
        }
        res.changed_objects = res.deleted_objects.clone();
        res.changed_objects.push(name);
        Ok(res)
    }
}
