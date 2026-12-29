//! The node tree: hierarchy, shared meshes, instances, cameras
//! (glTF core) and lights (`KHR_lights_punctual`), and
//! `EXT_mesh_gpu_instancing`.

use super::*;
use crate::anim::Trs;
use crate::scene_graph::{
    Affine, Camera, Light, LightKind, NodeContent, NodeTree, TreeNode, MAX_INSTANCES,
    SHEAR_TOLERANCE,
};
use std::sync::Arc;

pub(super) const LIGHTS: &str = "KHR_lights_punctual";
pub(super) const INSTANCING: &str = "EXT_mesh_gpu_instancing";

/// `scenes[0].extras.meshforge_tree: 1` marks a file whose node tree is
/// meant (import keeps it even when every node is a root).
pub const TREE_EXTRA: &str = "meshforge_tree";
/// `node.extras.meshforge_collections`: the collections a node is in.
pub const COLLECTIONS_EXTRA: &str = "meshforge_collections";
/// `node.extras.meshforge_instances: "rocks"` marks a node whose children
/// `rocks.0`, `rocks.1`, ... are the copies of one instance set.
pub const INSTANCES_EXTRA: &str = "meshforge_instances";

/// How [`NodeContent::Instances`] are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InstanceExport {
    /// One child node per copy (every viewer).
    #[default]
    Nodes,
    /// `EXT_mesh_gpu_instancing` (smaller; the viewer must support it).
    Gpu,
}

fn put(n: &mut Value, x: &Trs) {
    put_trs(n, (x.translation, x.rotation, x.scale));
}

/// What [`write_tree`] adds outside the nodes.
#[derive(Default)]
pub(super) struct TreeParts {
    pub cameras: Vec<Value>,
    pub lights: Vec<Value>,
    pub used: Vec<&'static str>,
    pub required: Vec<&'static str>,
}

/// Writes the tree's nodes after `nodes`. `mesh_of[i]`: glTF mesh and skin
/// of scene object `i`. Sets `object_node[i]` to the first node with it.
pub(super) fn write_tree(
    tree: &NodeTree,
    how: InstanceExport,
    mesh_of: &[(usize, Option<usize>)],
    bin: &mut Bin,
    nodes: &mut Vec<Value>,
    scene_nodes: &mut Vec<usize>,
    object_node: &mut [Option<usize>],
) -> Result<TreeParts, GltfError> {
    if tree.order().is_none() {
        return invalid("the node tree has a cycle or a parent out of range");
    }
    let copies = tree.nodes.iter().map(|n| match &n.content {
        NodeContent::Instances { items, .. } => items.len(),
        _ => 0,
    });
    if copies.sum::<usize>() > MAX_INSTANCES {
        return invalid(format!("more than {MAX_INSTANCES} instances, which the importer refuses"));
    }
    let base = nodes.len();
    let mut out = TreeParts::default();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); tree.nodes.len()];
    for (i, n) in tree.nodes.iter().enumerate() {
        if let Some(p) = n.parent {
            children[p].push(base + i);
        }
    }
    let mut copies: Vec<Value> = Vec::new();
    for (i, n) in tree.nodes.iter().enumerate() {
        let mut v = json!({ "name": n.name });
        put(&mut v, &n.local.decompose().0);
        let mut extras = Map::new();
        if !n.collections.is_empty() {
            extras.insert(COLLECTIONS_EXTRA.into(), json!(n.collections));
        }
        let mesh = |o: usize| {
            mesh_of
                .get(o)
                .copied()
                .ok_or_else(|| GltfError::Invalid(format!("node '{}': no object {o}", n.name)))
        };
        match &n.content {
            NodeContent::Empty => {}
            NodeContent::Object(o) => {
                let (m, skin) = mesh(*o)?;
                v["mesh"] = json!(m);
                if let Some(s) = skin {
                    v["skin"] = json!(s);
                }
                object_node[*o].get_or_insert(base + i);
            }
            NodeContent::Instances { object, items } => {
                let (m, _) = mesh(*object)?;
                object_node[*object].get_or_insert(base + i);
                if how == InstanceExport::Gpu && !items.is_empty() {
                    v["mesh"] = json!(m);
                    let mut attrs = Map::new();
                    let t: Vec<[f32; 3]> = items.iter().map(|x| x.translation).collect();
                    let r: Vec<[f32; 4]> = items.iter().map(|x| x.rotation).collect();
                    let s: Vec<[f32; 3]> = items.iter().map(|x| x.scale).collect();
                    attrs.insert("TRANSLATION".into(), json!(bin.floats(&t, "VEC3", None, false)));
                    if r.iter().any(|q| *q != [0.0, 0.0, 0.0, 1.0]) {
                        attrs.insert("ROTATION".into(), json!(bin.floats(&r, "VEC4", None, false)));
                    }
                    if s.iter().any(|x| *x != [1.0; 3]) {
                        attrs.insert("SCALE".into(), json!(bin.floats(&s, "VEC3", None, false)));
                    }
                    v["extensions"] = json!({ INSTANCING: { "attributes": attrs } });
                    // A viewer without it would show one copy: refuse there.
                    out.used.push(INSTANCING);
                    out.required.push(INSTANCING);
                } else {
                    // The copies' name, which tells them from other children
                    // also when a tool renames the set's node.
                    extras.insert(INSTANCES_EXTRA.into(), json!(n.name));
                    let first = base + tree.nodes.len() + copies.len();
                    for (k, x) in items.iter().enumerate() {
                        let mut c = json!({ "name": format!("{}.{k}", n.name), "mesh": m });
                        put(&mut c, x);
                        copies.push(c);
                        children[i].push(first + k);
                    }
                }
            }
            NodeContent::Camera(c) => {
                v["camera"] = json!(out.cameras.len());
                out.cameras.push(camera_json(&n.name, c));
            }
            NodeContent::Light(l) => {
                v["extensions"] = json!({ LIGHTS: { "light": out.lights.len() } });
                out.lights.push(light_json(&n.name, l));
                out.used.push(LIGHTS);
            }
        }
        if !children[i].is_empty() {
            v["children"] = json!(children[i]);
        }
        if !extras.is_empty() {
            v["extras"] = Value::Object(extras);
        }
        nodes.push(v);
        if n.parent.is_none() {
            scene_nodes.push(base + i);
        }
    }
    nodes.extend(copies);
    for l in [&mut out.used, &mut out.required] {
        l.sort_unstable();
        l.dedup();
    }
    Ok(out)
}

fn camera_json(name: &str, c: &Camera) -> Value {
    match *c {
        Camera::Perspective { yfov, aspect, znear, zfar } => {
            let mut p = json!({ "yfov": yfov, "znear": znear });
            if let Some(a) = aspect {
                p["aspectRatio"] = json!(a);
            }
            if let Some(f) = zfar {
                p["zfar"] = json!(f);
            }
            json!({ "name": name, "type": "perspective", "perspective": p })
        }
        Camera::Orthographic { xmag, ymag, znear, zfar } => json!({
            "name": name, "type": "orthographic",
            "orthographic": { "xmag": xmag, "ymag": ymag, "znear": znear, "zfar": zfar },
        }),
    }
}

fn light_json(name: &str, l: &Light) -> Value {
    let kind = match l.kind {
        LightKind::Directional => "directional",
        LightKind::Point => "point",
        LightKind::Spot { .. } => "spot",
    };
    let mut v = json!({ "name": name, "type": kind, "color": l.color, "intensity": l.intensity });
    if let LightKind::Spot { inner, outer } = l.kind {
        v["spot"] = json!({ "innerConeAngle": inner, "outerConeAngle": outer });
    }
    if let Some(r) = l.range {
        v["range"] = json!(r);
    }
    v
}

fn num(v: &Value, key: &str) -> Option<f32> {
    v.get(key).and_then(Value::as_f64).map(|x| x as f32).filter(|x| x.is_finite())
}

fn read_camera(c: &Value) -> Option<Camera> {
    let pos = |v: Option<f32>| v.filter(|&x| x > 0.0);
    if let Some(p) = c.get("perspective") {
        let znear = pos(num(p, "znear"))?;
        return Some(Camera::Perspective {
            yfov: pos(num(p, "yfov")).filter(|&y| y < std::f32::consts::PI)?,
            aspect: pos(num(p, "aspectRatio")),
            znear,
            zfar: num(p, "zfar").filter(|&f| f > znear),
        });
    }
    let o = c.get("orthographic")?;
    let znear = num(o, "znear").filter(|&x| x >= 0.0)?;
    Some(Camera::Orthographic {
        // Negative magnifications are allowed (discouraged) and mean a flip.
        xmag: pos(num(o, "xmag").map(f32::abs))?,
        ymag: pos(num(o, "ymag").map(f32::abs))?,
        znear,
        zfar: num(o, "zfar").filter(|&f| f > znear)?,
    })
}

fn read_light(l: &Value) -> Option<Light> {
    let kind = match l.get("type").and_then(Value::as_str)? {
        "directional" => LightKind::Directional,
        "point" => LightKind::Point,
        "spot" => {
            let s = l.get("spot").cloned().unwrap_or(Value::Null);
            let outer = num(&s, "outerConeAngle")
                .unwrap_or(std::f32::consts::FRAC_PI_4)
                .clamp(1e-4, std::f32::consts::FRAC_PI_2);
            LightKind::Spot {
                inner: num(&s, "innerConeAngle").unwrap_or(0.0).clamp(0.0, outer * 0.999),
                outer,
            }
        }
        _ => return None,
    };
    let c = arr(l, "color");
    let ch = |i: usize| c.get(i).and_then(Value::as_f64).map_or(1.0, |x| x as f32).clamp(0.0, 1.0);
    Some(Light {
        kind,
        color: [ch(0), ch(1), ch(2)],
        intensity: num(l, "intensity").unwrap_or(1.0).max(0.0),
        range: num(l, "range").filter(|&r| r > 0.0 && kind != LightKind::Directional),
    })
}

fn light_index(n: &Value) -> Option<usize> {
    n.pointer("/extensions/KHR_lights_punctual/light").and_then(Value::as_u64).map(|x| x as usize)
}

/// `q` normalized; one that already is to rounding keeps its bits, so a
/// file read back gives the numbers it was written from.
fn unit(q: [f32; 4]) -> [f32; 4] {
    let l: f32 = q.iter().map(|x| x * x).sum();
    if (l - 1.0).abs() < 1e-6 {
        q
    } else {
        crate::anim::quat_normalize(q)
    }
}

fn instancing(n: &Value) -> Option<&Value> {
    n.pointer("/extensions/EXT_mesh_gpu_instancing/attributes")
}

/// Copies the instancing attributes `a` name (the accessors' counts).
fn instance_count(doc: &Value, a: &Value) -> usize {
    ["TRANSLATION", "ROTATION", "SCALE"]
        .iter()
        .filter_map(|k| arr(doc, "accessors").get(get_usize(a, k)?))
        .filter_map(|x| get_usize(x, "count"))
        .max()
        .unwrap_or(0)
}

/// Mesh `m` has the same vertices for every node that uses it.
fn shareable(mesh: &Value) -> bool {
    arr(mesh, "primitives").iter().all(|p| arr(p, "targets").is_empty())
}

/// What a glTF file holds, from its JSON alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GltfOutline {
    /// The file has a hierarchy above its meshes, cameras, lights or
    /// instances: [`import_nodes`] would keep a tree.
    pub tree: bool,
    /// Triangles stored, each shared mesh once.
    pub stored_triangles: u64,
    /// Copies in `EXT_mesh_gpu_instancing` sets, over all nodes.
    pub instances: u64,
}

/// Reads a file's [`GltfOutline`].
pub fn outline(bytes: &[u8]) -> Result<GltfOutline, GltfError> {
    let (json_bytes, _) = split_container(bytes)?;
    let doc: Value =
        serde_json::from_slice(json_bytes).map_err(|e| GltfError::Json(e.to_string()))?;
    let mut seen = vec![false; arr(&doc, "meshes").len()];
    let stored = arr(&doc, "nodes")
        .iter()
        .zip(moving(&doc))
        .filter_map(|(n, moves)| get_usize(n, "mesh").map(|m| (n, m, moves)))
        .filter(|&(n, m, moves)| {
            let once = !moves && n.get("skin").is_none() && arr(&doc, "meshes").get(m).is_some_and(shareable);
            let first = seen.get(m).is_some_and(|s| !s);
            if let (true, Some(s)) = (once, seen.get_mut(m)) {
                *s = true;
            }
            !once || first
        })
        .map(|(_, m, _)| super::mesh_triangles(&doc, m))
        .fold(0, u64::saturating_add);
    let instances = arr(&doc, "nodes")
        .iter()
        .filter(|n| n.get("mesh").is_some())
        .filter_map(instancing)
        .map(|a| instance_count(&doc, a) as u64)
        .fold(0, u64::saturating_add);
    Ok(GltfOutline { tree: has_tree(&doc), stored_triangles: stored, instances })
}

fn parents(doc: &Value) -> Vec<Option<usize>> {
    let nodes = arr(doc, "nodes");
    let mut parent = vec![None; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        for c in arr(n, "children") {
            let c = c.as_u64().map(|c| c as usize).filter(|&c| c < nodes.len() && c != i);
            if let Some(c) = c {
                parent[c].get_or_insert(i);
            }
        }
    }
    parent
}

/// Which nodes an animation moves, turns or scales.
pub(super) fn moving(doc: &Value) -> Vec<bool> {
    let mut out = vec![false; arr(doc, "nodes").len()];
    for c in arr(doc, "animations").iter().flat_map(|a| arr(a, "channels")) {
        let Some(t) = c.get("target") else { continue };
        let path = t.get("path").and_then(Value::as_str);
        if matches!(path, Some("translation" | "rotation" | "scale")) {
            if let Some(x) = get_usize(t, "node").and_then(|n| out.get_mut(n)) {
                *x = true;
            }
        }
    }
    out
}

fn joints(doc: &Value) -> Vec<bool> {
    let mut out = vec![false; arr(doc, "nodes").len()];
    for s in arr(doc, "skins") {
        for j in arr(s, "joints") {
            if let Some(x) = j.as_u64().and_then(|j| out.get_mut(j as usize)) {
                *x = true;
            }
        }
    }
    out
}

fn has_tree(doc: &Value) -> bool {
    if arr(doc, "scenes")
        .iter()
        .any(|s| s.pointer(&format!("/extras/{TREE_EXTRA}")).is_some())
    {
        return true;
    }
    let nodes = arr(doc, "nodes");
    let (parent, joint, moves) = (parents(doc), joints(doc), moving(doc));
    let mut plain = None;
    nodes.iter().enumerate().any(|(i, n)| {
        if n.get("camera").is_some() || light_index(n).is_some() || instancing(n).is_some() {
            return true;
        }
        if n.get("mesh").is_none() || n.get("skin").is_some() {
            return false;
        }
        // Keys relative to a place of its own.
        if moves[i] && Ctx::node_local(n) != crate::math::MAT4_IDENTITY {
            return true;
        }
        // A parent that is a node of its own, not only joints.
        let mut at = parent[i];
        let mut steps = 0;
        while let Some(p) = at {
            if !joint[p] {
                plain = Some(p);
                return true;
            }
            steps += 1;
            if steps > nodes.len() {
                return false;
            }
            at = parent[p];
        }
        false
    }) || plain.is_some()
}

/// What [`import_nodes`] read.
#[derive(Clone, Debug, Default)]
pub struct NodeImport {
    /// Objects, skeletons and actions. With a `tree`, the mesh of an object
    /// a node holds is in that node's space; skinned objects are in scene
    /// space either way.
    pub scene: Scene,
    /// Per object, what the builder repaired.
    pub stats: Vec<ImportStats>,
    /// What was not read.
    pub warnings: Vec<String>,
    /// The node tree (`None`: a file without one, read as
    /// [`super::import_full`] does).
    pub tree: Option<NodeTree>,
}

/// Imports a file with its node tree: parents, empties, shared meshes,
/// instances, cameras and lights. A file with none of those (every mesh
/// node a root, or only a skeleton above it) comes back without a tree and
/// exactly as [`super::import_full`] reads it.
pub fn import_nodes(
    bytes: &[u8],
    opts: &ImportOptions,
    resolver: Option<Resolver<'_>>,
) -> Result<NodeImport, GltfError> {
    let (json_bytes, glb_bin) = split_container(bytes)?;
    let doc: Value =
        serde_json::from_slice(json_bytes).map_err(|e| GltfError::Json(e.to_string()))?;
    let ctx = Ctx::new(&doc, glb_bin, resolver)?;
    ctx.run(opts, has_tree(&doc)).map(|r| r.0)
}

/// Which nodes of the file an import came from, by their place in `nodes`.
#[cfg_attr(not(feature = "command"), allow(dead_code))]
pub(crate) struct FileNodes {
    /// Per object of the scene, the node it was read for (the first with a
    /// shared mesh). `None`: a mesh no node has.
    pub objects: Vec<Option<usize>>,
    /// Per object of the scene: the file states its name (its node's, or that
    /// of a mesh no node has).
    pub called: Vec<bool>,
    /// Per node of the tree, the node in the file.
    pub tree: Vec<usize>,
    /// Per node in the file: it has a name.
    pub named: Vec<bool>,
    /// Per node in the file: it has a mesh itself.
    pub mesh: Vec<bool>,
}

/// [`import_nodes`] (`keep`) or [`super::import_full`], and where in the file
/// it all was.
#[cfg(feature = "command")]
pub(crate) fn import_with_nodes(
    bytes: &[u8],
    keep: bool,
) -> Result<(NodeImport, FileNodes), GltfError> {
    let (json_bytes, glb_bin) = split_container(bytes)?;
    let doc: Value =
        serde_json::from_slice(json_bytes).map_err(|e| GltfError::Json(e.to_string()))?;
    let ctx = Ctx::new(&doc, glb_bin, None)?;
    ctx.run(&ImportOptions::default(), keep && has_tree(&doc))
}

/// Mesh uses while a tree import runs.
pub(super) struct Sharing {
    /// Uses of each mesh by unskinned nodes (an instance set counts as two).
    uses: Vec<usize>,
    /// Object made for a shared mesh.
    pub object: Vec<Option<usize>>,
    /// Object of each node.
    pub node_object: Vec<Option<usize>>,
}

impl Ctx<'_> {
    pub(super) fn sharing(&self) -> Sharing {
        let meshes = arr(self.doc, "meshes");
        let nodes = arr(self.doc, "nodes");
        let mut uses = vec![0usize; meshes.len()];
        for n in nodes.iter().filter(|n| n.get("skin").is_none()) {
            if let Some(u) = get_usize(n, "mesh").and_then(|m| uses.get_mut(m)) {
                *u += if instancing(n).is_some() { 2 } else { 1 };
            }
        }
        for (u, m) in uses.iter_mut().zip(meshes) {
            if !shareable(m) {
                *u = 0;
            }
        }
        Sharing {
            uses,
            object: vec![None; meshes.len()],
            node_object: vec![None; nodes.len()],
        }
    }

    /// Animated instance sets written as a node with one child per copy:
    /// (node, object), where the copies are all that shows the object.
    pub(super) fn moving_sets(&self, sharing: &Sharing, moving: &[bool]) -> Vec<(usize, usize)> {
        let mut kids: Vec<Vec<usize>> = vec![Vec::new(); moving.len()];
        for (i, p) in parents(self.doc).into_iter().enumerate() {
            if let Some(p) = p {
                kids[p].push(i);
            }
        }
        let mut shown = std::collections::HashMap::new();
        for o in sharing.node_object.iter().flatten() {
            *shown.entry(*o).or_insert(0usize) += 1;
        }
        let (sets, _) = self.copy_sets(sharing, &kids, &joints(self.doc));
        sets.into_iter()
            .enumerate()
            .filter_map(|(i, set)| set.map(|(o, items)| (i, o, items.len())))
            .filter(|&(i, o, copies)| moving[i] && shown.get(&o) == Some(&copies))
            .map(|(i, o, _)| (i, o))
            .collect()
    }

    /// Instance sets written as a node with one child per copy: per node, the
    /// object and its copies; and which nodes are such copies.
    #[allow(clippy::type_complexity)]
    fn copy_sets(
        &self,
        sharing: &Sharing,
        kids: &[Vec<usize>],
        joint: &[bool],
    ) -> (Vec<Option<(usize, Vec<Trs>)>>, Vec<bool>) {
        let nodes = arr(self.doc, "nodes");
        let nn = nodes.len();
        let skinned = |i: usize| nodes[i].get("skin").is_some() && sharing.node_object[i].is_some();
        let mut sets: Vec<Option<(usize, Vec<Trs>)>> = vec![None; nn];
        let mut copy = vec![false; nn];
        for i in 0..nn {
            let Some(flag) = nodes[i].pointer(&format!("/extras/{INSTANCES_EXTRA}")) else { continue };
            if nodes[i].get("mesh").is_some() || joint[i] {
                continue;
            }
            // Other children (objects parented to the set) stay nodes.
            let prefix = format!("{}.", flag.as_str().or(nodes[i].get("name").and_then(Value::as_str)).unwrap_or(""));
            let cs: Vec<usize> = kids[i]
                .iter()
                .copied()
                .filter(|&c| {
                    kids[c].is_empty()
                        && !skinned(c)
                        && instancing(&nodes[c]).is_none()
                        && nodes[c].get("extras").is_none()
                        && nodes[c]
                            .get("name")
                            .and_then(Value::as_str)
                            .and_then(|n| n.strip_prefix(&prefix))
                            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
                })
                .collect();
            let Some(o) = cs.first().and_then(|&c| sharing.node_object[c]) else { continue };
            if cs.iter().any(|&c| sharing.node_object[c] != Some(o)) || cs.len() > MAX_INSTANCES {
                continue;
            }
            let mut items = Vec::with_capacity(cs.len());
            for &c in &cs {
                let t = match Self::trs(&nodes[c]) {
                    Some(t) => Trs { rotation: unit(t.rotation), ..t },
                    None => match Self::local(&nodes[c]).decompose() {
                        (t, err) if err <= SHEAR_TOLERANCE => t,
                        _ => break,
                    },
                };
                items.push(t);
            }
            if items.len() == cs.len() {
                cs.iter().for_each(|&c| copy[c] = true);
                sets[i] = Some((o, items));
            }
        }
        (sets, copy)
    }

    /// Whether the transform channels of mesh node `n` can be read relative
    /// to its rest transform: nothing above it is animated, and it has one
    /// scale for all axes (its parents' together with its own as well).
    pub(super) fn keyable(&self, n: usize, parent: &[Option<usize>], moving: &[bool]) -> bool {
        let nodes = arr(self.doc, "nodes");
        let ok = |a: &Affine| a.is_usable() && a.is_even();
        let mut at = Self::local(&nodes[n]);
        if !ok(&at) {
            return false;
        }
        let (mut up, mut steps) = (parent[n], 0);
        while let Some(p) = up {
            steps += 1;
            if moving[p] || steps > nodes.len() {
                return false;
            }
            at = Self::local(&nodes[p]).mul(&at);
            up = parent[p];
        }
        ok(&at)
    }

    fn local(n: &Value) -> Affine {
        Self::trs(n).map_or_else(|| Affine::from_mat4(&Self::node_local(n)), |t| Affine::from_trs(&t))
    }

    /// The node's translation, rotation and scale (`None`: it has a matrix).
    fn trs(n: &Value) -> Option<Trs> {
        if n.get("matrix").and_then(Value::as_array).is_some_and(|m| m.len() == 16) {
            return None;
        }
        let f = |key: &str| arr(n, key);
        let get = |a: &[Value], i: usize, d: f32| a.get(i).and_then(Value::as_f64).map_or(d, |x| x as f32);
        let (t, r, s) = (f("translation"), f("rotation"), f("scale"));
        Some(Trs {
            translation: std::array::from_fn(|i| get(t, i, 0.0)),
            rotation: std::array::from_fn(|i| get(r, i, if i == 3 { 1.0 } else { 0.0 })),
            scale: std::array::from_fn(|i| get(s, i, 1.0)),
        })
    }

    /// The copies of an instanced node; `total` counts the file's.
    fn read_instances(&self, a: &Value, total: &mut usize) -> Result<Vec<Trs>, GltfError> {
        *total = total.saturating_add(instance_count(self.doc, a));
        if *total > MAX_INSTANCES {
            return invalid(format!("{INSTANCING}: more than {MAX_INSTANCES} instances in the file"));
        }
        let get = |key: &str, n: usize| -> Result<Option<Vec<f32>>, GltfError> {
            let Some(i) = get_usize(a, key) else { return Ok(None) };
            if arr(self.doc, "accessors").get(i).is_some_and(|a| a.get("bufferView").is_none()) {
                return invalid(format!("{INSTANCING}: {key} (accessor {i}) has no data"));
            }
            let (v, nc) = self.read_f32(i)?;
            if nc != n || v.iter().any(|x| !x.is_finite()) {
                return invalid(format!("{INSTANCING}: bad {key}"));
            }
            Ok(Some(v))
        };
        let (t, r, s) = (get("TRANSLATION", 3)?, get("ROTATION", 4)?, get("SCALE", 3)?);
        let lens = [
            t.as_ref().map(|v| v.len() / 3),
            r.as_ref().map(|v| v.len() / 4),
            s.as_ref().map(|v| v.len() / 3),
        ];
        let n = lens.iter().flatten().copied().max().unwrap_or(0);
        if lens.iter().flatten().any(|&l| l != n) {
            return invalid(format!("{INSTANCING}: attributes of different lengths"));
        }
        let at = |v: &Option<Vec<f32>>, k: usize, d: f32| v.as_ref().map_or(d, |v| v[k]);
        Ok((0..n)
            .map(|i| Trs {
                translation: std::array::from_fn(|k| at(&t, i * 3 + k, 0.0)),
                rotation: unit(std::array::from_fn(|k| {
                    at(&r, i * 4 + k, if k == 3 { 1.0 } else { 0.0 })
                })),
                scale: std::array::from_fn(|k| at(&s, i * 3 + k, 1.0)),
            })
            .collect())
    }

    /// Builds the tree once every mesh node has its object. Also returns, per
    /// node of the tree, the node in the file.
    pub(super) fn read_tree(
        &self,
        sharing: &Sharing,
        warnings: &mut Vec<String>,
    ) -> Result<(NodeTree, Vec<usize>), GltfError> {
        let nodes = arr(self.doc, "nodes");
        let nn = nodes.len();
        let (parent, joint) = (parents(self.doc), joints(self.doc));
        // Parents first; a node on a cycle is left out.
        let mut order: Vec<usize> = (0..nn).filter(|&i| parent[i].is_none()).collect();
        let mut kids: Vec<Vec<usize>> = vec![Vec::new(); nn];
        for (i, p) in parent.iter().enumerate() {
            if let Some(p) = p {
                kids[*p].push(i);
            }
        }
        let mut k = 0;
        while k < order.len() {
            order.extend(kids[order[k]].iter().copied());
            k += 1;
        }
        if order.len() < nn {
            warnings.push(format!("{} node(s) are their own ancestors and were left out", nn - order.len()));
        }
        let skinned = |i: usize| nodes[i].get("skin").is_some() && sharing.node_object[i].is_some();
        let (mut sets, copy) = self.copy_sets(sharing, &kids, &joint);
        // Plain nodes stay unless they only carry a skeleton.
        let mut content = vec![false; nn];
        let mut bones = vec![false; nn];
        for &i in order.iter().rev() {
            let own = sharing.node_object[i].is_some() && !skinned(i) && !copy[i]
                || nodes[i].get("camera").is_some()
                || light_index(&nodes[i]).is_some()
                || sets[i].is_some();
            content[i] |= own;
            bones[i] |= joint[i];
            if let Some(p) = parent[i] {
                content[p] |= content[i];
                bones[p] |= bones[i];
            }
        }
        let mut world = vec![Affine::IDENTITY; nn];
        for &i in &order {
            let l = Self::local(&nodes[i]);
            world[i] = parent[i].map_or(l, |p| world[p].mul(&l));
        }
        let mut id: Vec<Option<usize>> = vec![None; nn];
        let mut at = Vec::new();
        let mut tree = NodeTree::default();
        let (mut loose, mut copies) = (0usize, 0usize);
        for &i in &order {
            let n = &nodes[i];
            if joint[i] && sharing.node_object[i].is_none() || copy[i] {
                continue;
            }
            if sharing.node_object[i].is_none() && !content[i] && bones[i] {
                continue;
            }
            let name = n
                .get("name")
                .and_then(Value::as_str)
                .map_or_else(|| format!("node{i}"), str::to_string);
            let mut node = TreeNode { name, ..Default::default() };
            if let Value::Array(c) = n.pointer(&format!("/extras/{COLLECTIONS_EXTRA}")).unwrap_or(&Value::Null) {
                node.collections = c.iter().filter_map(Value::as_str).map(str::to_string).collect();
                node.collections.sort();
                node.collections.dedup();
            }
            if skinned(i) {
                // A skinned mesh ignores its node's transform.
                node.content = NodeContent::Object(sharing.node_object[i].expect("skinned object"));
                id[i] = Some(tree.nodes.len());
                at.push(i);
                tree.nodes.push(node);
                continue;
            }
            let mut up = parent[i];
            while let Some(p) = up {
                if id[p].is_some() && !skinned(p) {
                    break;
                }
                up = parent[p];
            }
            if up.is_none() && parent[i].is_some_and(|p| joint[p]) {
                loose += 1;
            }
            node.parent = up.and_then(|p| id[p]);
            node.local = if up == parent[i] {
                Self::local(n)
            } else {
                match up.and_then(|p| world[p].inverse()) {
                    Some(inv) => inv.mul(&world[i]),
                    None => world[i],
                }
            };
            let camera = get_usize(n, "camera")
                .map(|c| arr(self.doc, "cameras").get(c).and_then(read_camera));
            let light = light_index(n).map(|l| {
                self.doc
                    .pointer(&format!("/extensions/{LIGHTS}/lights/{l}"))
                    .and_then(read_light)
            });
            node.content = if let Some(o) = sharing.node_object[i] {
                let own = get_usize(n, "mesh").is_some_and(|m| !sharing.is_shared(m));
                match instancing(n) {
                    Some(_) if own => {
                        warnings.push(format!("'{}': instances of a mesh with morph targets are not supported; read once", node.name));
                        NodeContent::Object(o)
                    }
                    Some(a) => NodeContent::Instances { object: o, items: Arc::new(self.read_instances(a, &mut copies)?) },
                    None => NodeContent::Object(o),
                }
            } else if let Some((object, items)) = sets[i].take() {
                NodeContent::Instances { object, items: Arc::new(items) }
            } else {
                match (camera, light) {
                    (Some(Some(c)), _) => NodeContent::Camera(c),
                    (_, Some(Some(l))) => NodeContent::Light(l),
                    (None, None) => NodeContent::Empty,
                    _ => {
                        warnings.push(format!("'{}': its camera or light is not valid; kept as an empty", node.name));
                        NodeContent::Empty
                    }
                }
            };
            // glTF lets one node hold a mesh, a camera and a light.
            let held = [sharing.node_object[i].is_some(), camera.is_some(), light.is_some()];
            if held.iter().filter(|&&x| x).count() > 1 {
                warnings.push(format!("'{}' holds more than one of mesh, camera and light; only the first was read", node.name));
            }
            id[i] = Some(tree.nodes.len());
            at.push(i);
            tree.nodes.push(node);
        }
        if loose > 0 {
            warnings.push(format!(
                "{loose} node(s) are parented to a skeleton's joint: they keep their place but do not follow it"
            ));
        }
        Ok((tree, at))
    }
}

impl Sharing {
    pub(super) fn is_shared(&self, mesh: usize) -> bool {
        self.uses[mesh] > 1
    }
}
