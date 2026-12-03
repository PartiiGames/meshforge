//! Selections: evaluating [`Selector`]s against a mesh.

use super::types::{
    CommandError, Domain, EdgeSelect, SelectMode, SelectionInfo, Selector, MAX_LISTED_IDS,
};
use crate::math::{dot, normalize, sub};
use crate::{EdgeId, FaceId, Mesh, VertId};

/// A set of face or vertex ids of one object (sorted, unique).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    /// Faces or vertices.
    pub domain: Domain,
    /// Ids, ascending, unique.
    pub ids: Vec<u32>,
}

impl Selection {
    /// An empty face selection.
    pub fn empty() -> Self {
        Selection::default()
    }

    pub(crate) fn new(domain: Domain, mut ids: Vec<u32>) -> Self {
        ids.sort_unstable();
        ids.dedup();
        Selection { domain, ids }
    }

    /// True if nothing is selected.
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub(crate) fn info(&self) -> SelectionInfo {
        SelectionInfo {
            domain: self.domain,
            count: self.ids.len(),
            ids: self.ids.iter().take(MAX_LISTED_IDS).copied().collect(),
            truncated: self.ids.len() > MAX_LISTED_IDS,
        }
    }

    /// Drops ids that are no longer alive.
    pub(crate) fn retain_alive(&mut self, m: &Mesh) {
        match self.domain {
            Domain::Faces => self.ids.retain(|&f| m.is_face_alive(FaceId::new(f))),
            Domain::Vertices => self.ids.retain(|&v| m.is_vertex_alive(VertId::new(v))),
        }
    }

    /// The vertex ids covered by this selection (face vertices for faces).
    pub(crate) fn vertex_ids(&self, m: &Mesh) -> Vec<u32> {
        match self.domain {
            Domain::Vertices => self.ids.clone(),
            Domain::Faces => face_vertices(m, &self.ids),
        }
    }
}

/// Union of the vertices of `faces`, ascending.
pub(crate) fn face_vertices(m: &Mesh, faces: &[u32]) -> Vec<u32> {
    let mut mark = vec![false; m.vertex_slots()];
    for &f in faces {
        for v in m.face_vertices(FaceId::new(f)) {
            mark[v.index()] = true;
        }
    }
    ids_of(&mark)
}

fn ids_of(mark: &[bool]) -> Vec<u32> {
    mark.iter()
        .enumerate()
        .filter(|(_, &b)| b)
        .map(|(i, _)| i as u32)
        .collect()
}

/// Checks that every face id is alive.
pub(crate) fn check_faces(m: &Mesh, object: &str, ids: &[u32]) -> Result<(), CommandError> {
    if let Some(&f) = ids.iter().find(|&&f| !m.is_face_alive(FaceId::new(f))) {
        return Err(CommandError::FaceNotFound {
            object: object.into(),
            face: f,
            faces: m.num_faces(),
            face_slots: m.face_slots(),
        });
    }
    Ok(())
}

/// Checks that every vertex id is alive.
pub(crate) fn check_vertices(m: &Mesh, object: &str, ids: &[u32]) -> Result<(), CommandError> {
    if let Some(&v) = ids.iter().find(|&&v| !m.is_vertex_alive(VertId::new(v))) {
        return Err(CommandError::VertexNotFound {
            object: object.into(),
            vertex: v,
            vertices: m.num_vertices(),
            vertex_slots: m.vertex_slots(),
        });
    }
    Ok(())
}

fn all_ids(m: &Mesh, d: Domain) -> Vec<u32> {
    match d {
        Domain::Faces => m.faces().map(|f| f.raw()).collect(),
        Domain::Vertices => m.vertices().map(|v| v.raw()).collect(),
    }
}

fn in_box(p: [f32; 3], min: [f32; 3], max: [f32; 3]) -> bool {
    (0..3).all(|k| p[k] >= min[k] && p[k] <= max[k])
}

/// One ring of growth (`grow`) or erosion (`!grow`).
fn step(m: &Mesh, sel: &Selection, grow: bool) -> Selection {
    match sel.domain {
        Domain::Faces => {
            // Vertices touched by selected faces; "boundary" vertices also
            // touch an unselected face.
            let mut fsel = vec![false; m.face_slots()];
            for &f in &sel.ids {
                fsel[f as usize] = true;
            }
            let mut ids = Vec::new();
            if grow {
                let vs = face_vertices(m, &sel.ids);
                let mut out = fsel.clone();
                for v in vs {
                    for f in m.vertex_faces(VertId::new(v)) {
                        out[f.index()] = true;
                    }
                }
                ids = ids_of(&out);
            } else {
                for &f in &sel.ids {
                    let keep = m
                        .face_vertices(FaceId::new(f))
                        .all(|v| m.vertex_faces(v).all(|g| fsel[g.index()]));
                    if keep {
                        ids.push(f);
                    }
                }
            }
            Selection::new(Domain::Faces, ids)
        }
        Domain::Vertices => {
            let mut vsel = vec![false; m.vertex_slots()];
            for &v in &sel.ids {
                vsel[v as usize] = true;
            }
            if grow {
                let mut out = vsel.clone();
                for &v in &sel.ids {
                    for n in m.vertex_neighbors(VertId::new(v)) {
                        out[n.index()] = true;
                    }
                }
                Selection::new(Domain::Vertices, ids_of(&out))
            } else {
                let ids = sel
                    .ids
                    .iter()
                    .copied()
                    .filter(|&v| m.vertex_neighbors(VertId::new(v)).all(|n| vsel[n.index()]))
                    .collect();
                Selection::new(Domain::Vertices, ids)
            }
        }
    }
}

/// Evaluates `selector` and combines it with `current` per `mode`.
pub(crate) fn evaluate(
    m: &Mesh,
    object: &str,
    current: &Selection,
    selector: &Selector,
    mode: SelectMode,
) -> Result<Selection, CommandError> {
    let relational = matches!(
        selector,
        Selector::Invert | Selector::Grow(_) | Selector::Shrink(_) | Selector::None
    );
    if relational && mode != SelectMode::Replace {
        return Err(CommandError::invalid(
            "mode",
            "none, invert, grow and shrink act on the current selection; use the default mode (replace)",
        ));
    }
    let new = match selector {
        Selector::FacesFacing { dir, within_deg } => {
            let d = normalize(*dir);
            if d == [0.0; 3] {
                return Err(CommandError::invalid(
                    "faces_facing",
                    "direction must be non-zero, e.g. [0,1,0] for up (Y is up)",
                ));
            }
            if !within_deg.is_finite() || *within_deg < 0.0 {
                return Err(CommandError::invalid("within_deg", "must be >= 0"));
            }
            let c = within_deg.min(180.0).to_radians().cos() - 1e-6;
            let ids = m
                .faces()
                .filter(|&f| {
                    let n = m.face_normal(f);
                    n != [0.0; 3] && dot(n, d) >= c
                })
                .map(|f| f.raw())
                .collect();
            Selection::new(Domain::Faces, ids)
        }
        Selector::InBox { bbox, domain } => {
            let ids = match domain {
                Domain::Faces => m
                    .faces()
                    .filter(|&f| in_box(m.face_centroid(f), bbox.min, bbox.max))
                    .map(|f| f.raw())
                    .collect(),
                Domain::Vertices => m
                    .vertices()
                    .filter(|&v| in_box(m.position(v), bbox.min, bbox.max))
                    .map(|v| v.raw())
                    .collect(),
            };
            Selection::new(*domain, ids)
        }
        Selector::Faces(ids) => {
            check_faces(m, object, ids)?;
            Selection::new(Domain::Faces, ids.clone())
        }
        Selector::Vertices(ids) => {
            check_vertices(m, object, ids)?;
            Selection::new(Domain::Vertices, ids.clone())
        }
        Selector::All(d) => Selection::new(*d, all_ids(m, *d)),
        Selector::Tag(name) => {
            let mask = super::tags::mask(m, name)
                .ok_or_else(|| super::tags::unknown(m, object, "select.tag", name))?;
            let ids = m
                .faces()
                .map(|f| f.raw())
                .filter(|&f| mask[f as usize])
                .collect();
            Selection::new(Domain::Faces, ids)
        }
        Selector::None => Selection {
            domain: current.domain,
            ids: Vec::new(),
        },
        Selector::Invert => {
            let len = match current.domain {
                Domain::Faces => m.face_slots(),
                Domain::Vertices => m.vertex_slots(),
            };
            let mut mark = vec![true; len];
            for &i in &current.ids {
                mark[i as usize] = false;
            }
            let ids = all_ids(m, current.domain)
                .into_iter()
                .filter(|&i| mark[i as usize])
                .collect();
            Selection::new(current.domain, ids)
        }
        Selector::Grow(n) | Selector::Shrink(n) => {
            let grow = matches!(selector, Selector::Grow(_));
            let mut s = current.clone();
            for _ in 0..*n {
                let next = step(m, &s, grow);
                if next == s {
                    break;
                }
                s = next;
            }
            s
        }
    };
    if mode == SelectMode::Replace || current.is_empty() && mode == SelectMode::Add {
        return Ok(new);
    }
    if new.domain != current.domain && !current.is_empty() {
        return Err(CommandError::invalid(
            "mode",
            "add/subtract/intersect need the new and current selections in the same domain (faces or vertices)",
        ));
    }
    let set: std::collections::HashSet<u32> = new.ids.iter().copied().collect();
    let ids: Vec<u32> = match mode {
        SelectMode::Add => current.ids.iter().chain(&new.ids).copied().collect(),
        SelectMode::Subtract => current
            .ids
            .iter()
            .copied()
            .filter(|i| !set.contains(i))
            .collect(),
        SelectMode::Intersect => current
            .ids
            .iter()
            .copied()
            .filter(|i| set.contains(i))
            .collect(),
        SelectMode::Replace => unreachable!("handled above"),
    };
    Ok(Selection::new(new.domain, ids))
}

/// Face slots of a nested face selector (`of`, `a`, `b` of an edge
/// selector), evaluated against the current selection.
fn face_region(
    m: &Mesh,
    object: &str,
    current: &Selection,
    sel: &Selector,
    field: &str,
) -> Result<Vec<bool>, CommandError> {
    let s = evaluate(m, object, current, sel, SelectMode::Replace).map_err(|e| match e {
        // Name the nested key: select.of.tag, not select.tag.
        CommandError::InvalidArgument {
            field: f,
            reason,
            valid_range,
            hint,
        } => CommandError::InvalidArgument {
            field: match f.strip_prefix("select.") {
                Some(k) => format!("{field}.{k}"),
                None => format!("{field}.{f}"),
            },
            reason,
            valid_range,
            hint,
        },
        e => e,
    })?;
    if s.domain != Domain::Faces && !s.is_empty() {
        return Err(CommandError::invalid_with(
            field,
            "selects vertices; an edge selector needs a face selector here",
            "a face selector such as {\"tag\":\"top\"} or {\"faces_facing\":[0,1,0]}",
            "drop \"domain\":\"vertices\"",
        ));
    }
    let mut mark = vec![false; m.face_slots()];
    for &f in &s.ids {
        mark[f as usize] = true;
    }
    Ok(mark)
}

/// The two faces of edge `e` (`None` on an open side).
fn edge_faces(m: &Mesh, e: EdgeId) -> [Option<FaceId>; 2] {
    [m.face(e.halfedge(0)), m.face(e.halfedge(1))]
}

/// Evaluates an edge selector. `field` names it in errors (`select`).
/// `Border` without `of` uses the current face selection.
pub(crate) fn evaluate_edges(
    m: &Mesh,
    object: &str,
    current: &Selection,
    sel: &EdgeSelect,
    field: &str,
) -> Result<Vec<EdgeId>, CommandError> {
    let within = |d: f32| -> Result<f32, CommandError> {
        if d.is_finite() && (0.0..=90.0).contains(&d) {
            Ok(d)
        } else {
            Err(CommandError::invalid_with(
                &format!("{field}.within_deg"),
                format!("must be in 0..=90, got {d}"),
                "0..=90",
                "",
            ))
        }
    };
    // |cos| of the angle between an edge and the Y axis; `None` for a
    // degenerate edge (no direction: neither vertical nor horizontal).
    let dir_y = |e: EdgeId| {
        let (a, b) = m.edge_vertices(e);
        let d = sub(m.position(b), m.position(a));
        let len2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
        (len2 > 1e-24).then(|| normalize(d)[1].abs())
    };
    Ok(match sel {
        EdgeSelect::SharperThan(a) => {
            if !(a.is_finite() && (0.0..=180.0).contains(a)) {
                return Err(CommandError::invalid_with(
                    &format!("{field}.sharper_than_deg"),
                    format!("must be in 0..=180, got {a}"),
                    "0..=180",
                    "",
                ));
            }
            crate::ops::edges_by_angle(m, *a)
        }
        EdgeSelect::All => m.edges().collect(),
        EdgeSelect::Boundary => m.edges().filter(|&e| m.is_boundary_edge(e)).collect(),
        EdgeSelect::Vertical(d) => {
            let c = within(*d)?.to_radians().cos() - 1e-6;
            m.edges()
                .filter(|&e| dir_y(e).is_some_and(|y| y >= c))
                .collect()
        }
        EdgeSelect::Horizontal(d) => {
            let s = within(*d)?.to_radians().sin() + 1e-6;
            m.edges()
                .filter(|&e| dir_y(e).is_some_and(|y| y <= s))
                .collect()
        }
        EdgeSelect::Border(of) => {
            let region = match of {
                Some(s) => face_region(m, object, current, s, &format!("{field}.of"))?,
                None => {
                    if current.domain != Domain::Faces && !current.is_empty() {
                        return Err(CommandError::invalid_with(
                            &format!("{field}.of"),
                            "the current selection is vertices; border without \"of\" needs a face selection",
                            "a face selector in \"of\", or select faces first",
                            "e.g. {\"edges\":\"border\",\"of\":{\"tag\":\"top\"}}",
                        ));
                    }
                    let mut mark = vec![false; m.face_slots()];
                    if current.domain == Domain::Faces {
                        for &f in &current.ids {
                            mark[f as usize] = true;
                        }
                    }
                    mark
                }
            };
            let is = |f: Option<FaceId>| f.is_some_and(|f| region[f.index()]);
            m.edges()
                .filter(|&e| {
                    let [x, y] = edge_faces(m, e);
                    is(x) != is(y)
                })
                .collect()
        }
        EdgeSelect::Between(a, b) => {
            let ra = face_region(m, object, current, a, &format!("{field}.a"))?;
            let rb = face_region(m, object, current, b, &format!("{field}.b"))?;
            m.edges()
                .filter(|&e| match edge_faces(m, e) {
                    [Some(x), Some(y)] => {
                        let (x, y) = (x.index(), y.index());
                        // The two sides must differ: an edge inside a region
                        // that is both `a` and `b` is not "between" them.
                        let differ = ra[x] != ra[y] || rb[x] != rb[y];
                        differ && ((ra[x] && rb[y]) || (rb[x] && ra[y]))
                    }
                    _ => false,
                })
                .collect()
        }
    })
}
