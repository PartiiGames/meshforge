//! What the objects of an imported glTF file are called.
//!
//! Every node keeps the name it has in the file, also where nodes share a
//! mesh and in whatever order they are written. Only a name that is taken
//! changes (`name.1`): one the session has, or, of several nodes with the
//! same name, all but the first. "First" goes by the file's list of nodes,
//! nodes with a mesh before the others. Nodes without a name take what is
//! left: the first with a mesh is called as the mesh.

use super::*;
use crate::io::gltf::FileNodes;
use crate::scene_graph::{Affine, NodeContent, NodeTree};
use std::collections::{HashMap, HashSet};

/// The names an import gives.
pub(super) struct ImportNames {
    /// Per object of the file's scene.
    pub objects: Vec<String>,
    /// Per node of its tree (empty for one that is left out).
    pub nodes: Vec<String>,
    /// Per object, the node of the tree that is that object. The other nodes
    /// with it are objects of their own, linked to its mesh. `None`: none;
    /// where nodes have it all the same, the object goes when they are there.
    pub holder: Vec<Option<usize>>,
}

/// How many nodes hold each of `n` objects; a set of copies counts as two.
pub(super) fn uses(tree: &NodeTree, n: usize) -> Vec<usize> {
    let mut uses = vec![0usize; n];
    for x in &tree.nodes {
        match x.content {
            NodeContent::Object(o) => uses[o] += 1,
            NodeContent::Instances { object, .. } => uses[object] += 2,
            _ => {}
        }
    }
    uses
}

fn held(c: &NodeContent) -> Option<usize> {
    match c {
        NodeContent::Object(o) | NodeContent::Instances { object: o, .. } => Some(*o),
        _ => None,
    }
}

/// What asks for a name.
#[derive(Clone, Copy)]
enum For {
    Object(usize),
    Node(usize),
}

impl Session {
    /// Names for what an import of `scene` with `tree` adds. `prefix`: the
    /// command's `name`.
    pub(super) fn import_names(
        &self,
        scene: &[crate::Object],
        tree: Option<&NodeTree>,
        from: &FileNodes,
        prefix: Option<&str>,
    ) -> ImportNames {
        let empty = NodeTree::default();
        let tree = tree.unwrap_or(&empty);
        let (order, world) = match (tree.order(), tree.world()) {
            (Some(o), Some(w)) => (o, w),
            _ => (Vec::new(), vec![Affine::IDENTITY; tree.nodes.len()]),
        };
        let uses = uses(tree, scene.len());
        let mut out = ImportNames {
            objects: vec![String::new(); scene.len()],
            nodes: vec![String::new(); tree.nodes.len()],
            holder: vec![None; scene.len()],
        };
        let full = |own: &str, alone: bool| match prefix {
            Some(p) if alone => p.to_string(),
            Some(p) => format!("{p}/{own}"),
            None => own.to_string(),
        };
        let named = |file: usize| from.named.get(file).is_some_and(|&n| n);
        let or = |name: &str, other: &str| {
            if name.is_empty() {
                other.to_string()
            } else {
                name.to_string()
            }
        };

        // Who asks, with which name, and whether the file says so.
        let mut asks: Vec<(For, String, bool)> = Vec::new();
        // Nodes placed nowhere are left out, unless a mesh would be lost.
        let mut kept: Vec<usize> = order
            .into_iter()
            .filter(|&k| {
                world[k].is_usable()
                    || matches!(tree.nodes[k].content, NodeContent::Object(o) if uses[o] == 1)
            })
            .collect();
        // (Stable: the others stay parents first.)
        kept.sort_by_key(|&k| held(&tree.nodes[k].content).map_or(usize::MAX, |_| from.tree[k]));
        for k in kept {
            let (n, file) = (&tree.nodes[k], from.tree[k]);
            let mut own = or(&n.name, "node");
            let mut alone = tree.nodes.len() == 1;
            if let Some(o) = held(&n.content) {
                let first = from.objects[o] == Some(file);
                if first && !named(file) {
                    own = or(&scene[o].name, "object");
                }
                if uses[o] == 1 || first {
                    out.holder[o] = Some(k);
                }
                alone |= scene.len() == 1 && uses[o] == 1;
            }
            asks.push((For::Node(k), full(&own, alone), alone || named(file)));
        }
        // Meshes without a node in the tree.
        for (o, x) in scene
            .iter()
            .enumerate()
            .filter(|(o, _)| out.holder[*o].is_none())
        {
            let alone = scene.len() == 1 && uses[o] == 0;
            let named = uses[o] == 0 && from.objects[o].is_some_and(named);
            asks.push((
                For::Object(o),
                full(&or(&x.name, "object"), alone),
                alone || named,
            ));
        }

        let mut taken: HashSet<String> = self.objects.iter().map(|o| o.name.clone()).collect();
        let mut late = Vec::new();
        for (who, name, own) in asks {
            if own && taken.insert(name.clone()) {
                out.give(who, name);
            } else {
                late.push((who, name));
            }
        }
        // The number to try next, per name.
        let mut next: HashMap<String, usize> = HashMap::new();
        for (who, base) in late {
            let mut name = base.clone();
            while !taken.insert(name.clone()) {
                let i = next.entry(base.clone()).or_insert(1);
                name = format!("{base}.{i}");
                *i += 1;
            }
            out.give(who, name);
        }
        for (o, k) in out.holder.iter().enumerate() {
            if let Some(k) = k {
                out.objects[o] = out.nodes[*k].clone();
            }
        }
        out
    }
}

impl ImportNames {
    fn give(&mut self, who: For, name: String) {
        match who {
            For::Object(o) => self.objects[o] = name,
            For::Node(k) => self.nodes[k] = name,
        }
    }
}
