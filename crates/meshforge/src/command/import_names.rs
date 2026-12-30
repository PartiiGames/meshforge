//! What the objects of an imported glTF file are called.
//!
//! Every node keeps the name it has in the file, also where nodes share a
//! mesh and in whatever order they are written. Only a name that is taken
//! changes (`name.1`): one the session has, or a repeated one, which the
//! first keeps. The order: nodes with a mesh, as in the file; meshes no node
//! has; all other nodes (sets that are not their mesh's object too), parents
//! first. Nodes without a name take what is left: `node5`, or with a mesh of
//! their own that mesh's name.
//!
//! A file in which no nodes share a mesh gets the names 0.7.0 gave it, but
//! for the exceptions in the changelog of 0.8.0.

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
    /// The file has one object, and it is to be called exactly as the
    /// command says.
    pub exact: bool,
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

/// What asks for a name.
#[derive(Clone, Copy)]
enum For {
    Object(usize),
    Node(usize),
}

impl Session {
    /// Names for what an import of `scene` with `tree` adds. `prefix`: the
    /// command's `name`.
    #[inline(never)]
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
            exact: false,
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

        // Who asks, with which name, and whether the file says so; first the
        // place in the order.
        const UNUSED: usize = usize::MAX - 1;
        const OTHERS: usize = usize::MAX;
        let mut asks: Vec<(usize, For, String, bool)> = Vec::new();
        let one = scene.len() == 1;
        // Nodes placed nowhere are left out, unless a mesh would be lost.
        let kept = order.into_iter().filter(|&k| {
            world[k].is_usable()
                || matches!(tree.nodes[k].content, NodeContent::Object(o) if uses[o] == 1)
        });
        for k in kept {
            let (n, file) = (&tree.nodes[k], from.tree[k]);
            let mut own = or(&n.name, "node");
            let mut alone = tree.nodes.len() == 1;
            let mut place = if from.mesh[file] { file } else { OTHERS };
            match n.content {
                NodeContent::Object(o) => {
                    let first = from.objects[o] == Some(file);
                    if first && !named(file) {
                        own = or(&scene[o].name, "object");
                    }
                    if first || uses[o] == 1 {
                        out.holder[o] = Some(k);
                    }
                    alone = one && uses[o] == 1;
                }
                // A set is the object where they are called the same; else it
                // comes after the others.
                NodeContent::Instances { object: o, .. } => {
                    let first = from.objects[o] == Some(file);
                    if first && full(&own, alone) == full(&or(&scene[o].name, "object"), one) {
                        out.holder[o] = Some(k);
                    } else {
                        place = OTHERS;
                    }
                }
                _ => {}
            }
            let given = named(file) || alone && prefix.is_some();
            asks.push((place, For::Node(k), full(&own, alone), given));
            out.exact |= one && alone;
        }
        // Meshes without a node in the tree. (Where the nodes with one are
        // objects of their own, its name is only needed on the way. That of a
        // mesh only one set has is asked for in the file's order all the
        // same, as in 0.7.0: nodes without a name get the numbers they had.)
        let mut lone = vec![false; scene.len()];
        for n in &tree.nodes {
            if let NodeContent::Instances { object, .. } = n.content {
                lone[object] = uses[object] == 2;
            }
        }
        let mut gone = Vec::new();
        for (o, x) in scene
            .iter()
            .enumerate()
            .filter(|(o, _)| out.holder[*o].is_none())
        {
            let alone = one && (uses[o] == 0 || lone[o]);
            let name = full(&or(&x.name, "object"), alone);
            if uses[o] == 0 {
                let given = from.called[o] || alone && prefix.is_some();
                asks.push((
                    from.objects[o].unwrap_or(UNUSED),
                    For::Object(o),
                    name,
                    given,
                ));
                out.exact |= alone;
            } else if lone[o] {
                let place = from.objects[o].unwrap_or(UNUSED);
                asks.push((place, For::Object(o), name, false));
            } else {
                gone.push((For::Object(o), name));
            }
        }
        // (Stable: the others stay parents first.)
        asks.sort_by_key(|a| a.0);

        let mut taken: HashSet<String> = self.objects.iter().map(|o| o.name.clone()).collect();
        let mut late = Vec::new();
        for (_, who, name, own) in asks {
            if own && taken.insert(name.clone()) {
                out.give(who, name);
            } else {
                late.push((who, name));
            }
        }
        late.extend(gone);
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
