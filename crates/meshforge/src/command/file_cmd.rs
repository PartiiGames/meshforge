//! Scene trees in and out of glTF, and the OBJ, PLY and 3MF commands.

use super::import_names::{self, ImportNames};
use super::scene_cmd::{quoted, ObjectContent, ObjectNode, SharedMesh};
use super::*;
use crate::anim::Trs;
use crate::io::obj::{export_obj, ObjMaterial, ObjOptions, GROUP};
use crate::io::part::Part;
use crate::io::ply::{export_ply, import_ply, ply_face_count, PlyOptions};
use crate::io::threemf::{export_3mf, ThreemfMaterial};
use crate::ops::NormalMode;
use crate::scene_graph::{transform_mesh, Affine, NodeContent, NodeTree, TreeNode, SHEAR_TOLERANCE};

/// Where each exported object goes in the node tree.
pub(super) struct ExportTree {
    pub tree: NodeTree,
    /// Tree node of each exported object (by position in the export list;
    /// `None`: hair or a curve).
    pub node: Vec<Option<usize>>,
    /// Scene transform of each tree node as the file will give it.
    pub world: Vec<Affine>,
    /// Nodes whose transform the file cannot hold exactly (shear).
    pub sheared: Vec<bool>,
    /// Nodes that do not stand at their object's own transform: roots for
    /// skinned meshes, and where the keys of animated ones act.
    pub moved: Vec<bool>,
}

impl ExportTree {
    /// Whether a linked copy at node `k` can keep its link: the file then
    /// places the shared mesh exactly.
    pub(super) fn links(&self, k: usize) -> bool {
        !self.sheared[k] && !self.moved[k]
    }

    /// The copies `items` of a set with the transform `frame`, in the space
    /// of its node `k`, and whether they lose a shear there.
    pub(super) fn items(&self, k: usize, frame: &Affine, items: &Arc<Vec<Trs>>) -> (Arc<Vec<Trs>>, bool) {
        if !self.moved[k] {
            return (Arc::clone(items), false);
        }
        let a = self.world[k].inverse().unwrap_or_default().mul(frame);
        let mut sheared = false;
        let out = items
            .iter()
            .map(|x| {
                let (t, err) = a.mul(&Affine::from_trs(x)).decompose();
                sheared |= err > SHEAR_TOLERANCE * 10.0;
                t
            })
            .collect();
        (Arc::new(out), sheared)
    }
}

impl Session {
    /// The node tree of an export (`None` when no exported object has a
    /// node: the file is then written as it always was).
    pub(super) fn export_tree(
        &self,
        idxs: &[usize],
        animations: bool,
        warnings: &mut Vec<String>,
    ) -> Option<ExportTree> {
        // Objects whose own transform is animated, and the frame their keys
        // act in.
        let animated: std::collections::HashMap<&str, Affine> = self
            .actions
            .iter()
            .filter(|_| animations)
            .flat_map(|a| &a.channels)
            .filter_map(|c| match &c.target {
                anim_cmd::NamedTarget::Object(o) => Some((o.as_str(), c.frame)),
                _ => None,
            })
            .collect();
        let plain = |o: &SessionObject| {
            o.node().is_none() && animated.get(o.name.as_str()).is_none_or(Affine::is_identity)
        };
        if idxs.iter().all(|&i| plain(&self.objects[i])) {
            return None;
        }
        let mut tree = NodeTree::default();
        let mut node = vec![None; idxs.len()];
        let mut of: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for (k, &i) in idxs.iter().enumerate() {
            let o = &self.objects[i];
            if o.placeless().is_some() || of.contains_key(o.name.as_str()) {
                continue;
            }
            node[k] = Some(tree.nodes.len());
            of.insert(&o.name, tree.nodes.len());
            tree.nodes.push(TreeNode {
                name: o.name.clone(),
                collections: o.node().map_or(Vec::new(), |n| n.collections.clone()),
                ..Default::default()
            });
        }
        // Skinned meshes and objects whose own transform is animated stay
        // roots: glTF ignores the first's node and replaces the second's.
        let fixed: Vec<bool> = tree
            .nodes
            .iter()
            .map(|n| {
                let o = self.object(&n.name).expect("exported");
                o.skeleton.is_some() || animated.contains_key(n.name.as_str())
            })
            .collect();
        let mut dropped = Vec::new();
        for k in 0..tree.nodes.len() {
            let o = self.object(&tree.nodes[k].name).expect("exported");
            let mut up = o.node().and_then(|n| n.parent.as_deref());
            if fixed[k] {
                if up.is_some() {
                    dropped.push(o.name.clone());
                }
                continue;
            }
            // Over parents that are not exported.
            while let Some(p) = up {
                if let Some(&j) = of.get(p) {
                    tree.nodes[k].parent = Some(j);
                    break;
                }
                up = self.object(p).and_then(|o| o.node()).and_then(|n| n.parent.as_deref());
            }
        }
        if !dropped.is_empty() {
            warnings.push(format!(
                "{} are skinned or have an animated transform, so they are written without their parent, in place",
                quoted(&dropped)
            ));
        }
        let order = tree.order().expect("the session has no parent cycles");
        let mut world = vec![Affine::IDENTITY; tree.nodes.len()];
        let mut sheared = vec![false; tree.nodes.len()];
        for k in order {
            if fixed[k] {
                let o = self.object(&tree.nodes[k].name).expect("exported");
                if let Some(f) = animated.get(o.name.as_str()).filter(|_| o.mesh.skin_weights().is_none()) {
                    // The rest pose of the node its keys drive.
                    world[k] = Affine::from_trs(&f.decompose().0);
                    tree.nodes[k].local = world[k];
                }
                continue;
            }
            let frame = self.object(&tree.nodes[k].name).expect("exported").frame();
            let up = tree.nodes[k].parent.map_or(Affine::IDENTITY, |p| world[p]);
            let local = up.inverse().unwrap_or_default().mul(&frame);
            let (t, err) = local.decompose();
            sheared[k] = err > SHEAR_TOLERANCE;
            // What a reader computes from the written f32 numbers.
            let written = Affine::from_trs(&t);
            world[k] = up.mul(&written);
            tree.nodes[k].local = written;
        }
        Some(ExportTree { tree, node, world, sheared, moved: fixed })
    }

    /// Puts an imported node tree in the session. `names`: the scene
    /// objects' meshes were inserted under these names, in node space.
    /// `plan`: the names of the nodes; without it, 0.7.0's.
    /// Returns the sets that stand for a scene object under another name.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn place_tree(
        &mut self,
        tx: &mut Vec<Saved>,
        tree: NodeTree,
        prefix: Option<&str>,
        names: &[String],
        plan: Option<&ImportNames>,
        res: &mut CommandResult,
    ) -> Vec<(usize, String)> {
        let mut sets = Vec::new();
        let Some(order) = tree.order() else { return sets };
        let world = tree.world().expect("ordered");
        let uses = import_names::uses(&tree, names.len());
        let mut shared: Vec<Option<Arc<SharedMesh>>> = vec![None; names.len()];
        let mut taken = vec![false; names.len()];
        let mut name_of: Vec<Option<String>> = vec![None; tree.nodes.len()];
        let mut flat = Vec::new();
        for k in order {
            let n = &tree.nodes[k];
            let ok = world[k].is_usable();
            let parent = n.parent.and_then(|p| name_of[p].clone());
            let mut node = ObjectNode {
                parent: parent.filter(|_| ok),
                frame: if ok { world[k] } else { Affine::IDENTITY },
                collections: n.collections.clone(),
                content: ObjectContent::Mesh,
            };
            let (object, items) = match &n.content {
                NodeContent::Object(o) => (Some(*o), None),
                NodeContent::Instances { object, items } => (Some(*object), Some(Arc::clone(items))),
                NodeContent::Empty => {
                    node.content = ObjectContent::Empty;
                    (None, None)
                }
                NodeContent::Camera(c) => {
                    node.content = ObjectContent::Camera(*c);
                    (None, None)
                }
                NodeContent::Light(l) => {
                    node.content = ObjectContent::Light(*l);
                    (None, None)
                }
            };
            if !ok {
                flat.push(n.name.clone());
                if object.is_none() || items.is_some() || object.is_some_and(|o| uses[o] > 1) {
                    continue;
                }
            }
            let base = match prefix {
                Some(p) if tree.nodes.len() == 1 => p.to_string(),
                Some(p) => format!("{p}/{}", n.name),
                None if n.name.is_empty() => "node".into(),
                None => n.name.clone(),
            };
            let new_name = |s: &Self| plan.map_or_else(|| s.unique_name(&base), |p| p.nodes[k].clone());
            let Some(o) = object else {
                let name = new_name(self);
                self.insert_object(tx, name.clone(), Mesh::default(), None);
                let last = self.objects.len() - 1;
                self.obj_mut(last).node = Some(Box::new(node));
                res.created_objects.push(name.clone());
                name_of[k] = Some(name);
                continue;
            };
            let i = self.find(&names[o]).expect("just inserted");
            if uses[o] == 1 {
                // Its own mesh: in scene space, like every object.
                let obj = self.obj_mut(i);
                let skinned = obj.skeleton.is_some();
                if !skinned {
                    transform_mesh(&mut obj.mesh, &world[k]);
                }
                if ok && !skinned {
                    obj.node = Some(Box::new(node));
                }
                name_of[k] = Some(names[o].clone());
                continue;
            }
            let mesh = match &shared[o] {
                Some(s) => Arc::clone(s),
                None => {
                    let s = Arc::new(SharedMesh {
                        mesh: std::mem::take(&mut self.obj_mut(i).mesh),
                        uv0_generated: false,
                    });
                    shared[o] = Some(Arc::clone(&s));
                    s
                }
            };
            node.content = ObjectContent::Linked { shared: mesh, items, on_edit: LinkedEdit::SingleUser };
            // An instance set has its own name, not that of its first copy;
            // the object holding the mesh goes once no node is left on it.
            let set = matches!(&node.content, ObjectContent::Linked { items: Some(_), .. });
            let own_name = match plan {
                Some(p) if p.holder[o] == Some(k) => {
                    taken[o] = true;
                    false
                }
                Some(_) => true,
                // 0.7.0 gave the first node, parents before children, the
                // object and with it the name of the first in the file.
                None => set && names[o] != base || std::mem::replace(&mut taken[o], true),
            };
            let (i, name) = if own_name {
                let name = new_name(self);
                self.insert_object(tx, name.clone(), Mesh::default(), None);
                res.created_objects.push(name.clone());
                if set && uses[o] == 2 {
                    sets.push((o, name.clone()));
                }
                (self.objects.len() - 1, name)
            } else {
                (i, names[o].clone())
            };
            self.obj_mut(i).node = Some(Box::new(node));
            name_of[k] = Some(name);
        }
        // An object only flattened nodes held has no mesh left to show.
        for (o, n) in names.iter().enumerate() {
            if uses[o] > 1 && !taken[o] {
                if let Some(i) = self.find(n) {
                    self.objects.remove(i);
                    tx.retain(|s| !matches!(s, Saved::Object { name, .. } if name == n));
                    res.created_objects.retain(|c| c != n);
                }
            }
        }
        if !flat.is_empty() {
            res.warnings.push(format!(
                "{} are scaled to nothing (or placed out of range): read without a transform of their own (empties and copies left out)",
                quoted(&flat)
            ));
        }
        sets
    }

    // ----- OBJ, PLY, 3MF ------------------------------------------------

    /// Normals per half-edge slot, as `export_glb` writes them.
    fn file_normals(m: &Mesh, n: NormalsArg, angle: f32) -> Vec<[f32; 3]> {
        let stored = || -> Option<Vec<[f32; 3]>> {
            if let Some(l) = m.attr(AttrDomain::Corner, NORMAL).and_then(|a| a.as_vec3()) {
                return Some(l.to_vec());
            }
            let l = m.attr(AttrDomain::Vertex, NORMAL)?.as_vec3()?;
            let mut out = vec![[0.0; 3]; m.halfedge_slots()];
            for h in m.faces().flat_map(|f| m.face_halfedges(f)) {
                out[h.index()] = l[m.from_vertex(h).index()];
            }
            Some(out)
        };
        let mode = match n {
            NormalsArg::Smooth => NormalMode::Smooth,
            NormalsArg::Flat => NormalMode::Flat,
            NormalsArg::Auto => NormalMode::Auto { angle_deg: angle },
            NormalsArg::Keep => match stored() {
                Some(l) => return l,
                None => NormalMode::Smooth,
            },
            NormalsArg::Object if crate::ops::has_shading(m) => match stored() {
                Some(l) => return l,
                None => NormalMode::Smooth,
            },
            NormalsArg::Object => NormalMode::Auto { angle_deg: angle },
        };
        crate::ops::shaded_corner_normals(m, mode)
    }

    /// The meshes a polygon file holds: name and what the object exports,
    /// in scene space.
    fn file_meshes(
        &self,
        op: &str,
        objects: Option<Vec<String>>,
        apply_modifiers: bool,
        include_hidden: bool,
        path: &Option<String>,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<(String, Mesh)>, CommandError> {
        if path.as_ref().is_some_and(|p| p.trim().is_empty()) {
            return Err(CommandError::invalid(
                "path",
                "must not be empty; omit it to only return the bytes",
            ));
        }
        let idxs = self.export_indices(objects, include_hidden, warnings)?;
        self.check_copies_of(op, &idxs)?;
        let (mut hair, mut curves) = (Vec::new(), Vec::new());
        let mut out = Vec::new();
        for i in idxs {
            let o = &self.objects[i];
            if o.hair.is_some() {
                hair.push(o.name.clone());
                continue;
            }
            if o.curve.is_some() {
                curves.push(o.name.clone());
                continue;
            }
            if o.is_node_only() {
                continue;
            }
            let mesh = if apply_modifiers && o.shared().is_none() {
                o.evaluated_view().into_mesh()
            } else {
                o.world_mesh(op, u64::MAX)?.into_owned()
            };
            out.push((o.name.clone(), mesh));
        }
        if !hair.is_empty() {
            warnings.push(format!("{} are hair objects and were left out", quoted(&hair)));
        }
        if !curves.is_empty() {
            warnings.push(format!(
                "{} are curve objects and were left out (curve_to_mesh makes a mesh of one)",
                quoted(&curves)
            ));
        }
        if out.is_empty() {
            return Err(CommandError::Export { reason: "no mesh objects to write".into() });
        }
        Ok(out)
    }

    fn file_result(
        op: &str,
        bytes: Vec<u8>,
        meshes: &[(String, Mesh)],
        path: Option<String>,
        warnings: Vec<String>,
    ) -> CommandResult {
        let bbox = Aabb::from_points(
            meshes
                .iter()
                .filter_map(|(_, m)| m.bounding_box())
                .flat_map(|b| [b.min, b.max]),
        );
        CommandResult {
            op: op.into(),
            file_bytes: Some(bytes.len()),
            file_base64: Some(base64::encode(&bytes)),
            path,
            stats: Some(Stats {
                tris: meshes.iter().map(|(_, m)| mesh_tris(m)).sum(),
                vertices: meshes.iter().map(|(_, m)| m.num_vertices()).sum(),
                faces: Some(meshes.iter().map(|(_, m)| m.num_faces()).sum()),
                bbox: bbox.map(bbox_info),
                ..Default::default()
            }),
            warnings,
            ..Default::default()
        }
    }

    fn file_angle(normals: NormalsArg, angle_deg: Option<f32>) -> Result<f32, CommandError> {
        if angle_deg.is_some() && !matches!(normals, NormalsArg::Auto | NormalsArg::Object) {
            return Err(CommandError::invalid("angle_deg", "only applies to normals \"auto\" and \"object\""));
        }
        let a = angle_deg.unwrap_or(30.0);
        if !(0.0..=180.0).contains(&a) {
            return Err(CommandError::invalid_with("angle_deg", format!("must be in 0..=180, got {a}"), "0..=180", ""));
        }
        Ok(a)
    }

    pub(super) fn export_obj_cmd(&self, op: &str, cmd: Command) -> Result<CommandResult, CommandError> {
        let Command::ExportObj {
            objects, apply_modifiers, normals, angle_deg, z_up, path, include_hidden,
        } = cmd
        else {
            unreachable!("dispatched on ExportObj")
        };
        let normals = normals.unwrap_or(NormalsArg::Object);
        let angle = Self::file_angle(normals, angle_deg)?;
        let mut warnings = Vec::new();
        let meshes = self.file_meshes(op, objects, apply_modifiers.unwrap_or(true), include_hidden.unwrap_or(false), &path, &mut warnings)?;
        let parts: Vec<Part> = meshes
            .iter()
            .map(|(n, m)| Part {
                normals: Some(Self::file_normals(m, normals, angle)),
                groups: face_groups(m),
                ..Part::new(n, m)
            })
            .collect();
        let mats: Vec<ObjMaterial> = self
            .materials
            .iter()
            .map(|m| {
                let k = m.emissive_strength.unwrap_or(1.0);
                ObjMaterial {
                    name: m.name.clone(),
                    color: m.color,
                    metallic: m.metallic,
                    roughness: m.roughness,
                    emissive: m.emissive.unwrap_or([0.0; 3]).map(|x| x * k),
                }
            })
            .collect();
        // The library sits beside the file under the same name.
        let lib = path.as_deref().map_or_else(
            || "model.mtl".to_string(),
            |p| {
                let file = p.rsplit(['/', '\\']).next().unwrap_or(p);
                crate::io::obj::token(&format!("{}.mtl", file.strip_suffix(".obj").unwrap_or(file)))
            },
        );
        let painted = parts.iter().any(|p| p.mesh.faces().any(|f| p.material(f.index()).is_some_and(|k| k < mats.len())));
        let opts = ObjOptions { z_up: z_up.unwrap_or(false), mtllib: painted.then(|| lib.clone()) };
        let (bytes, mtl) = export_obj(&parts, if painted { &mats } else { &[] }, &opts);
        if self.textured(&parts) {
            warnings.push("OBJ materials are written as plain colours: textures stay in export_glb".into());
        }
        let mut res = Self::file_result(op, bytes, &meshes, path, warnings);
        res.mtl_base64 = painted.then(|| base64::encode(&mtl));
        res.mtl_name = painted.then_some(lib);
        Ok(res)
    }

    /// A written face uses a material with a texture.
    fn textured(&self, parts: &[Part]) -> bool {
        parts.iter().any(|p| {
            p.mesh.faces().any(|f| {
                p.material(f.index())
                    .and_then(|k| self.materials.get(k))
                    .is_some_and(|m| m.base_color_texture.is_some())
            })
        })
    }

    pub(super) fn export_ply_cmd(&self, op: &str, cmd: Command) -> Result<CommandResult, CommandError> {
        let Command::ExportPly {
            objects, apply_modifiers, normals, angle_deg, format, z_up, path, include_hidden,
        } = cmd
        else {
            unreachable!("dispatched on ExportPly")
        };
        let normals = normals.unwrap_or(NormalsArg::Object);
        let angle = Self::file_angle(normals, angle_deg)?;
        let mut warnings = Vec::new();
        let meshes = self.file_meshes(op, objects, apply_modifiers.unwrap_or(true), include_hidden.unwrap_or(false), &path, &mut warnings)?;
        let parts: Vec<Part> = meshes
            .iter()
            .map(|(n, m)| Part { normals: Some(Self::file_normals(m, normals, angle)), ..Part::new(n, m) })
            .collect();
        let opts = PlyOptions {
            ascii: format == Some(PlyFormatArg::Ascii),
            z_up: z_up.unwrap_or(false),
        };
        let bytes = export_ply(&parts, &opts).map_err(|e| CommandError::Export { reason: e.to_string() })?;
        Ok(Self::file_result(op, bytes, &meshes, path, warnings))
    }

    pub(super) fn export_3mf_cmd(&self, op: &str, cmd: Command) -> Result<CommandResult, CommandError> {
        let Command::Export3mf { objects, apply_modifiers, mm_per_unit, path, include_hidden } = cmd else {
            unreachable!("dispatched on Export3mf")
        };
        let mm = mm_per_unit.unwrap_or(1000.0);
        if !(mm.is_finite() && mm > 0.0 && in_coord_range(mm)) {
            return Err(CommandError::invalid_with(
                "mm_per_unit",
                format!("must be > 0, got {mm}"),
                "> 0",
                "1000 when 1 unit is 1 metre, 1 when the scene is in millimetres",
            ));
        }
        let mut warnings = Vec::new();
        let meshes = self.file_meshes(op, objects, apply_modifiers.unwrap_or(true), include_hidden.unwrap_or(false), &path, &mut warnings)?;
        let open: Vec<String> = meshes
            .iter()
            .filter(|(_, m)| !m.boundary_loops().is_empty())
            .map(|(n, _)| n.clone())
            .collect();
        if !open.is_empty() {
            warnings.push(format!(
                "{} are not closed: slicers may refuse or repair them (fill_holes, or solidify for thin parts)",
                quoted(&open)
            ));
        }
        let parts: Vec<Part> = meshes.iter().map(|(n, m)| Part::new(n, m)).collect();
        let painted = parts.iter().any(|p| p.mesh.faces().any(|f| p.material(f.index()).is_some_and(|k| k < self.materials.len())));
        let mats: Vec<ThreemfMaterial> = self
            .materials
            .iter()
            .filter(|_| painted)
            .map(|m| ThreemfMaterial { name: m.name.clone(), color: m.color })
            .collect();
        let bytes = export_3mf(&parts, &mats, mm).map_err(|e| CommandError::Export { reason: e.to_string() })?;
        Ok(Self::file_result(op, bytes, &meshes, path, warnings))
    }

    pub(super) fn import_ply_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        data: String,
        name: Option<String>,
        z_up: bool,
    ) -> Result<CommandResult, CommandError> {
        let bytes = decode_b64("data", &data)?;
        let err = |e: crate::io::ply::PlyError| CommandError::Import { format: "ply".into(), reason: e.to_string() };
        self.check_budget_faces(
            op,
            ply_face_count(&bytes).map_err(err)?,
            Some("data"),
            "the file is too large for this session; decimate it first or raise max_faces",
        )?;
        let name = match name {
            Some(n) => self.check_new_name(&n).map(|()| n)?,
            None => self.unique_name("ply"),
        };
        let (mesh, rep) = import_ply(&bytes, z_up).map_err(err)?;
        self.insert_object(tx, name.clone(), mesh, None);
        let mut res = self.base_result(op, self.objects.len() - 1);
        if !rep.is_clean() {
            res.warnings.push(format!(
                "repaired on import ({} non-manifold edges cut, {} vertices split, {} degenerate faces dropped)",
                rep.nonmanifold_edges,
                rep.split_vertices,
                rep.dropped_faces.len()
            ));
        }
        res.created_objects = vec![name.clone()];
        res.changed_objects = vec![name];
        Ok(res)
    }
}

/// A mesh's named face tags as OBJ groups, else the groups an OBJ import
/// recorded.
#[allow(clippy::type_complexity)]
fn face_groups(m: &Mesh) -> Option<(Vec<String>, Vec<Vec<u32>>)> {
    let names = tags::user_names(m);
    let mut of = vec![Vec::new(); m.face_slots()];
    if !names.is_empty() {
        for (k, n) in names.iter().enumerate() {
            for (f, on) in tags::mask(m, n)?.into_iter().enumerate() {
                if on {
                    of[f].push(k as u32);
                }
            }
        }
        return Some((names, of));
    }
    let l = m.attr(AttrDomain::Face, GROUP)?.as_i32()?;
    let mut ids: Vec<i32> = m.faces().map(|f| l[f.index()]).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.len() < 2 {
        return None;
    }
    for f in m.faces() {
        let k = ids.binary_search(&l[f.index()]).expect("listed");
        of[f.index()].push(k as u32);
    }
    Some((ids.iter().map(|i| format!("group{i}")).collect(), of))
}
