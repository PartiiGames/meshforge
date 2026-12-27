//! Morph targets (shape keys) and animations (actions) in glTF.
//!
//! **Morph targets.** Each shape key of an object becomes one target of
//! every primitive of its mesh: `POSITION` offsets (with the min/max glTF
//! requires) and, unless turned off, `NORMAL` offsets; the mesh's
//! `weights` are the keys' values (muted keys 0) and `extras.targetNames`
//! their names (the convention Blender and three.js read). A key relative
//! to another key is written as its offset from that key (glTF targets are
//! always relative to the basis, so the blend matches); meshforge's own
//! settings (relative key, slider range, mute) ride along in
//! `extras.meshforge_shape_keys`, so meshforge reads every key back as it
//! was. On import, targets become shape keys again.
//!
//! **Animations.** Each [`Action`] becomes one glTF animation. Joint
//! channels (pose space, see [`crate::anim`]) are written as the joint
//! node's own transform, bind times pose: translation
//! `t_bind + R_bind (s_bind · t)`, rotation `q_bind · q`, scale
//! `s_bind · s` (exact for binds with a uniform scale; tangents of cubic
//! curves transform the same way without the offset). Object channels
//! target the object's node (written at the origin, so the values pass
//! through). The shape-key weight channels of an object are merged into
//! the one `weights` channel glTF allows per node: the union of their key
//! times, each key sampled there (exact for linear and step curves; cubic
//! curves keep their shape through the derivative at new keys). On import,
//! joint node transforms go back to pose space with the skeleton's binds,
//! a `weights` channel splits into one channel per shape key, and object
//! transforms are read for nodes at the origin with no parent.

use super::{decompose_trs, fix_normal, Bin, Ctx, ExportStats, GltfError, ARRAY_BUFFER};
use crate::anim::{
    quat_conj, quat_mul, quat_normalize, quat_rotate, Action, Channel, Curve, Interpolation, Path,
    Target, MAX_ACTIONS, MAX_KEYS, MAX_TIME,
};
use crate::attr::AttrData;
use crate::hash::FxHashMap;
use crate::math::MAT4_IDENTITY;
use crate::mesh::Mesh;
use crate::scene::Scene;
use crate::shape_keys::{self, ShapeKey, MAX_SHAPE_KEYS, MAX_SHAPE_KEY_OFFSETS};
use serde_json::{json, Map, Value};

/// glTF mesh extras key with meshforge's shape-key settings: a list, one
/// per target, of `{name, relative_to?, slider_min, slider_max, mute}`.
pub const SHAPE_KEYS_EXTRA: &str = "meshforge_shape_keys";

/// Decomposed local transform: translation, rotation, scale.
pub(super) type TrsParts = ([f32; 3], [f32; 4], [f32; 3]);

/// Which joints any action animates, per skeleton per bone.
pub(super) fn animated_joints(scene: &Scene) -> Vec<Vec<bool>> {
    let mut out: Vec<Vec<bool>> = scene.skeletons.iter().map(|s| vec![false; s.len()]).collect();
    for a in &scene.actions {
        for c in &a.channels {
            if let Target::Joint { skeleton, joint } = c.target {
                if let Some(b) = out.get_mut(skeleton).and_then(|v| v.get_mut(joint)) {
                    *b = true;
                }
            }
        }
    }
    out
}

/// Whether a scale is uniform (relative 1e-4).
pub(super) fn uniform(s: [f32; 3]) -> bool {
    let a = s.map(f32::abs);
    (a[0] - a[1]).abs() <= 1e-4 * a[0].max(a[1]) && (a[0] - a[2]).abs() <= 1e-4 * a[0].max(a[2])
}

/// Maps one pose-space value (or, `tangent`, a tangent) of `path` to node
/// space with the local bind `lb`.
fn pose_to_node(path: Path, lb: &TrsParts, v: &[f32], tangent: bool, out: &mut [f32]) {
    let (t, q, s) = lb;
    match path {
        Path::Translation => {
            let r = quat_rotate(*q, [s[0] * v[0], s[1] * v[1], s[2] * v[2]]);
            for k in 0..3 {
                out[k] = r[k] + if tangent { 0.0 } else { t[k] };
            }
        }
        Path::Rotation => {
            let r = quat_mul(*q, [v[0], v[1], v[2], v[3]]);
            out[..4].copy_from_slice(&r);
        }
        Path::Scale => {
            for k in 0..3 {
                out[k] = s[k] * v[k];
            }
        }
        Path::Weight => out[0] = v[0],
    }
}

/// The inverse of [`pose_to_node`].
fn node_to_pose(path: Path, lb: &TrsParts, v: &[f32], tangent: bool, out: &mut [f32]) {
    let (t, q, s) = lb;
    let div = |a: f32, b: f32| if b != 0.0 { a / b } else { a };
    match path {
        Path::Translation => {
            let d = if tangent {
                [v[0], v[1], v[2]]
            } else {
                [v[0] - t[0], v[1] - t[1], v[2] - t[2]]
            };
            let r = quat_rotate(quat_conj(*q), d);
            for k in 0..3 {
                out[k] = div(r[k], s[k]);
            }
        }
        Path::Rotation => {
            let r = quat_mul(quat_conj(*q), [v[0], v[1], v[2], v[3]]);
            out[..4].copy_from_slice(&r);
        }
        Path::Scale => {
            for k in 0..3 {
                out[k] = div(v[k], s[k]);
            }
        }
        Path::Weight => out[0] = v[0],
    }
}

/// Maps one value (`is_tangent` for cubic tangents) into `out`.
type ValueMap<'a> = &'a dyn Fn(&[f32], bool, &mut [f32]);

/// `curve` with every value mapped by `f(value, is_tangent, out)`.
fn map_curve(curve: &Curve, f: ValueMap<'_>) -> Curve {
    let w = curve.width;
    let cubic = curve.interpolation == Interpolation::CubicSpline;
    let mut values = vec![0.0; curve.values.len()];
    for (i, (src, dst)) in curve
        .values
        .chunks_exact(w)
        .zip(values.chunks_exact_mut(w))
        .enumerate()
    {
        let tangent = cubic && i % 3 != 1;
        f(src, tangent, dst);
    }
    if curve.interpolation != Interpolation::CubicSpline && w == 4 {
        for q in values.chunks_exact_mut(4) {
            let n = quat_normalize([q[0], q[1], q[2], q[3]]);
            q.copy_from_slice(&n);
        }
    }
    Curve {
        values,
        ..curve.clone()
    }
}

/// Transform keys relative to a node's rest transform `rest` (one scale for
/// all axes, or no rotation keys) as the node's own.
#[cfg(feature = "command")]
pub(crate) fn rest_to_node(path: Path, rest: &crate::anim::Trs, curve: &Curve) -> Curve {
    let lb = (rest.translation, rest.rotation, rest.scale);
    map_curve(curve, &|v, tan, o| pose_to_node(path, &lb, v, tan, o))
}

impl Bin {
    /// A float accessor of `n`-wide elements from a flat list.
    fn flat_floats(&mut self, v: &[f32], ty: &str, n: usize, minmax: bool) -> usize {
        let mut bytes = Vec::with_capacity(v.len() * 4);
        for x in v {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        let view = self.view(&bytes, None);
        let extra = if minmax && !v.is_empty() {
            let mut lo = vec![f32::INFINITY; n];
            let mut hi = vec![f32::NEG_INFINITY; n];
            for e in v.chunks_exact(n) {
                for k in 0..n {
                    lo[k] = lo[k].min(e[k]);
                    hi[k] = hi[k].max(e[k]);
                }
            }
            json!({ "min": lo, "max": hi })
        } else {
            json!({})
        };
        self.accessor(view, 5126, v.len() / n, ty, extra)
    }

    /// A morph target's VEC3 offsets: a sparse accessor (no base buffer
    /// view, so zeros, plus the vertices that move) when that is smaller
    /// than the dense list, else a dense one. Lossless: only exact zeros
    /// are left out. `minmax` (POSITION) covers every element.
    fn morph_deltas(&mut self, d: &[[f32; 3]], minmax: bool) -> usize {
        let moved: Vec<u32> = (0..d.len() as u32)
            .filter(|&i| d[i as usize].iter().any(|&x| x != 0.0))
            .collect();
        let small = d.len() <= 65536;
        let entry = if small { 14 } else { 16 };
        if moved.len() * entry >= d.len() * 12 {
            return self.floats(d, "VEC3", Some(ARRAY_BUFFER), minmax);
        }
        let mut a = json!({ "componentType": 5126, "count": d.len(), "type": "VEC3" });
        if moved.is_empty() {
            // All zeros: no buffer view and no sparse block (a sparse block
            // needs count >= 1), which glTF reads as zeros.
            if minmax {
                a["min"] = json!([0.0, 0.0, 0.0]);
                a["max"] = json!([0.0, 0.0, 0.0]);
            }
            self.accessors.push(a);
            return self.accessors.len() - 1;
        }
        let mut ib = Vec::with_capacity(moved.len() * 4);
        let mut vb = Vec::with_capacity(moved.len() * 12);
        for &i in &moved {
            if small {
                ib.extend_from_slice(&(i as u16).to_le_bytes());
            } else {
                ib.extend_from_slice(&i.to_le_bytes());
            }
            for x in d[i as usize] {
                vb.extend_from_slice(&x.to_le_bytes());
            }
        }
        let iv = self.view(&ib, None);
        let vv = self.view(&vb, None);
        a["sparse"] = json!({
            "count": moved.len(),
            "indices": { "bufferView": iv, "componentType": if small { 5123 } else { 5125 } },
            "values": { "bufferView": vv },
        });
        if minmax && !d.is_empty() {
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            for v in d {
                for k in 0..3 {
                    lo[k] = lo[k].min(v[k]);
                    hi[k] = hi[k].max(v[k]);
                }
            }
            a["min"] = json!(lo);
            a["max"] = json!(hi);
        }
        self.accessors.push(a);
        self.accessors.len() - 1
    }
}

/// How the exporter made an object's written normals, for its morph
/// normal offsets.
pub(super) enum NormalSource {
    /// Corner normals of this mode (picked per written vertex through the
    /// flattening's corner sources).
    Mode(crate::ops::NormalMode),
    /// Vertex normals (the mesh had no normal layer, or kept a stored one:
    /// then the offsets are the change of the smooth vertex normals).
    Vertex,
}

/// Writes object `m`'s shape keys as morph targets for the written vertices
/// `vert_src` (mesh vertex slot per written vertex) / `corner_src` (corner
/// per written vertex). Returns the targets (one JSON object per key) and
/// the mesh's default weights.
#[allow(clippy::too_many_arguments)]
pub(super) fn morph_targets(
    m: &Mesh,
    keys: &[ShapeKey],
    vert_src: &[u32],
    corner_src: &[u32],
    normals: &[[f32; 3]],
    source: &NormalSource,
    write_normals: bool,
    bin: &mut Bin,
    stats: &mut ExportStats,
) -> (Vec<Value>, Vec<f32>) {
    let mut targets = Vec::with_capacity(keys.len());
    let mut weights = Vec::with_capacity(keys.len());
    let n = vert_src.len();
    // Normals of a full key shape (basis + offsets) per written vertex.
    let shaped_normals = |d: Option<&[[f32; 3]]>| -> Vec<[f32; 3]> {
        let mut sm = m.clone();
        if let Some(d) = d {
            for (p, o) in sm.positions_mut().iter_mut().zip(d) {
                *p = [p[0] + o[0], p[1] + o[1], p[2] + o[2]];
            }
        }
        match source {
            NormalSource::Mode(md) => {
                let c = crate::ops::shaded_corner_normals(&sm, *md);
                (0..n)
                    .map(|o| {
                        let h = corner_src[o];
                        if h == u32::MAX {
                            [0.0, 0.0, 1.0]
                        } else {
                            fix_normal(c[h as usize])
                        }
                    })
                    .collect()
            }
            NormalSource::Vertex => {
                let vn = sm.vertex_normals();
                vert_src.iter().map(|&v| fix_normal(vn[v as usize])).collect()
            }
        }
    };
    let basis_vertex = match source {
        NormalSource::Vertex if write_normals => Some(shaped_normals(None)),
        _ => None,
    };
    for (i, k) in keys.iter().enumerate() {
        let eff = shape_keys::effective_offsets(m, keys, i);
        let d: Vec<[f32; 3]> = match &eff {
            Some(e) => vert_src.iter().map(|&v| e[v as usize]).collect(),
            None => vec![[0.0; 3]; n],
        };
        let mut t = Map::new();
        t.insert("POSITION".into(), json!(bin.morph_deltas(&d, true)));
        if write_normals {
            let full = shape_keys::offsets(m, &k.name);
            let rel = k
                .relative_to
                .as_deref()
                .filter(|r| *r != k.name)
                .and_then(|r| shape_keys::offsets(m, r));
            let a = shaped_normals(full);
            // The relative shape's normals: the basis's written normals,
            // or (stored normals) the basis vertex normals, or the
            // relative key's shape.
            let b: Vec<[f32; 3]> = match (rel, &basis_vertex) {
                (Some(r), _) => shaped_normals(Some(r)),
                (None, Some(bv)) => bv.clone(),
                (None, None) => normals.to_vec(),
            };
            let nd: Vec<[f32; 3]> = a
                .iter()
                .zip(&b)
                .map(|(x, y)| [x[0] - y[0], x[1] - y[1], x[2] - y[2]])
                .collect();
            t.insert("NORMAL".into(), json!(bin.morph_deltas(&nd, false)));
        }
        targets.push(Value::Object(t));
        weights.push(if k.mute {
            0.0
        } else {
            shape_keys::clamp_value(k, k.value)
        });
        stats.morph_targets += 1;
    }
    (targets, weights)
}

/// The mesh extras for `keys`: `targetNames` and [`SHAPE_KEYS_EXTRA`].
pub(super) fn shape_key_extras(keys: &[ShapeKey], extras: &mut Map<String, Value>) {
    extras.insert(
        "targetNames".into(),
        json!(keys.iter().map(|k| k.name.as_str()).collect::<Vec<_>>()),
    );
    let mf: Vec<Value> = keys
        .iter()
        .map(|k| {
            let mut o = json!({
                "name": k.name,
                "slider_min": k.slider_min,
                "slider_max": k.slider_max,
                "mute": k.mute,
            });
            // A muted key exports weight 0; its own value rides here.
            if k.mute {
                o["value"] = json!(k.value);
            }
            if let Some(r) = &k.relative_to {
                o["relative_to"] = json!(r);
            }
            o
        })
        .collect();
    extras.insert(SHAPE_KEYS_EXTRA.into(), json!(mf));
}

/// Cubic tangents `(in, out)` of `c` at time `t`: a key's own tangents at
/// a key, the curve's derivative between keys, zero outside the keys.
fn tangents_at(c: &Curve, t: f32) -> (Vec<f32>, Vec<f32>) {
    let w = c.width;
    let n = c.times.len();
    let zero = vec![0.0; w];
    if n == 0 || t < c.times[0] || t > c.times[n - 1] {
        return (zero.clone(), zero);
    }
    let st = 3 * w;
    if let Ok(k) = c.times.binary_search_by(|x| x.total_cmp(&t)) {
        let a = c.values[k * st..k * st + w].to_vec();
        let b = c.values[k * st + 2 * w..k * st + 3 * w].to_vec();
        // Outside the keys the curve is flat: no in-tangent at the first
        // key, no out-tangent at the last.
        let a = if k == 0 { zero.clone() } else { a };
        let b = if k + 1 == n { zero } else { b };
        return (a, b);
    }
    let k = c.times.partition_point(|&x| x <= t) - 1;
    let (t0, t1) = (c.times[k], c.times[k + 1]);
    let dt = t1 - t0;
    let s = (t - t0) / dt;
    let v0 = &c.values[k * st + w..k * st + 2 * w];
    let b0 = &c.values[k * st + 2 * w..k * st + 3 * w];
    let a1 = &c.values[(k + 1) * st..(k + 1) * st + w];
    let v1 = &c.values[(k + 1) * st + w..(k + 1) * st + 2 * w];
    let d: Vec<f32> = (0..w)
        .map(|i| {
            let p = (6.0 * s * s - 6.0 * s) * v0[i]
                + (3.0 * s * s - 4.0 * s + 1.0) * dt * b0[i]
                + (-6.0 * s * s + 6.0 * s) * v1[i]
                + (3.0 * s * s - 2.0 * s) * dt * a1[i];
            p / dt
        })
        .collect();
    (d.clone(), d)
}

/// The `weights` curve of an object with `keys`, merged from its per-key
/// channels (`None`: that key is not animated and holds its value).
/// Returns the curve (width = number of keys) and whether it had to be
/// resampled to linear (mixed interpolations).
fn merge_weights(keys: &[ShapeKey], chans: &[Option<&Curve>]) -> (Curve, bool) {
    let nk = keys.len();
    let mut times: Vec<f32> = chans
        .iter()
        .flatten()
        .flat_map(|c| c.times.iter().copied())
        .collect();
    times.sort_by(f32::total_cmp);
    times.dedup();
    let interps: Vec<Interpolation> = chans.iter().flatten().map(|c| c.interpolation).collect();
    let same = interps.windows(2).all(|w| w[0] == w[1]);
    let interp = if same {
        interps.first().copied().unwrap_or(Interpolation::Linear)
    } else {
        Interpolation::Linear
    };
    let held = |k: usize| -> f32 {
        if keys[k].mute {
            0.0
        } else {
            shape_keys::clamp_value(&keys[k], keys[k].value)
        }
    };
    let mut values = Vec::with_capacity(times.len() * nk * if interp == Interpolation::CubicSpline { 3 } else { 1 });
    let mut o = [0.0f32];
    for &t in &times {
        let mut vals = vec![0.0; nk];
        for (k, c) in chans.iter().enumerate() {
            vals[k] = match c {
                Some(c) => {
                    c.sample(t, false, &mut o);
                    o[0]
                }
                None => held(k),
            };
        }
        if interp == Interpolation::CubicSpline {
            let mut ins = vec![0.0; nk];
            let mut outs = vec![0.0; nk];
            for (k, c) in chans.iter().enumerate() {
                if let Some(c) = c {
                    let (a, b) = tangents_at(c, t);
                    ins[k] = a[0];
                    outs[k] = b[0];
                }
            }
            values.extend(ins);
            values.extend(vals);
            values.extend(outs);
        } else {
            values.extend(vals);
        }
    }
    (
        Curve {
            interpolation: interp,
            width: nk,
            times,
            values,
        },
        !same,
    )
}

/// One sampler and channel for `c` on `node`; key times are shared between
/// channels with the same times.
#[allow(clippy::too_many_arguments)]
fn put_channel(
    bin: &mut Bin,
    inputs: &mut FxHashMap<Vec<u32>, usize>,
    stats: &mut ExportStats,
    node: usize,
    path: Path,
    c: &Curve,
    samplers: &mut Vec<Value>,
    channels: &mut Vec<Value>,
) {
    if c.times.is_empty() {
        return;
    }
    // One cubic key has no segment to shape: written as STEP (the same
    // constant curve) without its tangents.
    let single;
    let c = if c.interpolation == Interpolation::CubicSpline && c.times.len() == 1 {
        single = Curve {
            interpolation: Interpolation::Step,
            width: c.width,
            times: c.times.clone(),
            values: c.value(0).to_vec(),
        };
        &single
    } else {
        c
    };
    let key: Vec<u32> = c.times.iter().map(|t| t.to_bits()).collect();
    let input = *inputs.entry(key).or_insert_with(|| {
        let t: Vec<[f32; 1]> = c.times.iter().map(|&t| [t]).collect();
        bin.floats(&t, "SCALAR", None, true)
    });
    let ty = match (path, c.width) {
        (Path::Weight, _) => "SCALAR",
        (_, 4) => "VEC4",
        _ => "VEC3",
    };
    let n = if ty == "SCALAR" { 1 } else { c.width };
    let output = bin.flat_floats(&c.values, ty, n, false);
    samplers.push(json!({
        "input": input,
        "output": output,
        "interpolation": c.interpolation.gltf_name(),
    }));
    channels.push(json!({
        "sampler": samplers.len() - 1,
        "target": { "node": node, "path": path.gltf_name() },
    }));
    stats.animation_channels += 1;
}

/// Writes `scene.actions` as glTF animations. `skel_base`: the first joint
/// node of each skeleton (`None`: not written); `object_node`: each
/// object's node.
pub(super) fn write_actions(
    scene: &Scene,
    bin: &mut Bin,
    skel_base: &[Option<usize>],
    object_node: &[Option<usize>],
    stats: &mut ExportStats,
) -> Result<Vec<Value>, GltfError> {
    let mut out = Vec::new();
    let mut inputs: FxHashMap<Vec<u32>, usize> = FxHashMap::default();
    for (ai, a) in scene.actions.iter().enumerate() {
        let mut samplers: Vec<Value> = Vec::new();
        let mut channels: Vec<Value> = Vec::new();
        // Weight channels per object, merged.
        let mut weights: FxHashMap<usize, Vec<Option<&Curve>>> = FxHashMap::default();
        for c in &a.channels {
            c.curve.validate().map_err(|e| {
                GltfError::Invalid(format!("action {ai} ({}): {e}", a.name))
            })?;
            if c.curve.width != c.path.width() {
                return Err(GltfError::Invalid(format!(
                    "action {ai} ({}): a {:?} channel needs {} floats per key, has {}",
                    a.name,
                    c.path,
                    c.path.width(),
                    c.curve.width
                )));
            }
            match (c.target, c.path) {
                (Target::Joint { skeleton, joint }, p) if p != Path::Weight => {
                    let (Some(Some(base)), Some(sk)) =
                        (skel_base.get(skeleton), scene.skeletons.get(skeleton))
                    else {
                        stats.skipped_channels += 1;
                        continue;
                    };
                    let Some(local) = (joint < sk.len()).then(|| sk.local_bind(joint)).flatten()
                    else {
                        stats.skipped_channels += 1;
                        continue;
                    };
                    let lb = decompose_trs(&local);
                    let nc = map_curve(&c.curve, &|v, tan, o| pose_to_node(p, &lb, v, tan, o));
                    put_channel(bin, &mut inputs, stats, base + joint, p, &nc, &mut samplers, &mut channels);
                }
                (Target::Object(o), p) if p != Path::Weight => {
                    let Some(Some(node)) = object_node.get(o) else {
                        stats.skipped_channels += 1;
                        continue;
                    };
                    // glTF ignores a skinned mesh node's transform (its
                    // joints place it), so these channels would do nothing
                    // in a viewer: left out and counted. Skinned = written
                    // with a skin (a skeleton and weights), as the mesh
                    // export decides.
                    if scene
                        .objects
                        .get(o)
                        .is_some_and(|x| x.skeleton.is_some() && x.mesh.skin_weights().is_some())
                    {
                        stats.skinned_object_channels += 1;
                        continue;
                    }
                    put_channel(bin, &mut inputs, stats, *node, p, &c.curve, &mut samplers, &mut channels);
                }
                (Target::ShapeKey { object, key }, Path::Weight) => {
                    let nk = scene.objects.get(object).map_or(0, |o| o.shape_keys.len());
                    if key >= nk || object_node.get(object).copied().flatten().is_none() {
                        stats.skipped_channels += 1;
                        continue;
                    }
                    let e = weights.entry(object).or_insert_with(|| vec![None; nk]);
                    // A second channel for the same key: the first wins.
                    if e[key].is_none() {
                        e[key] = Some(&c.curve);
                    } else {
                        stats.skipped_channels += 1;
                    }
                }
                _ => stats.skipped_channels += 1,
            }
        }
        let mut objs: Vec<usize> = weights.keys().copied().collect();
        objs.sort_unstable();
        for o in objs {
            let (curve, resampled) = merge_weights(&scene.objects[o].shape_keys, &weights[&o]);
            if resampled {
                stats.resampled_weight_channels += 1;
            }
            let node = object_node[o].expect("checked above");
            put_channel(bin, &mut inputs, stats, node, Path::Weight, &curve, &mut samplers, &mut channels);
        }
        if !channels.is_empty() {
            out.push(json!({ "name": a.name, "samplers": samplers, "channels": channels }));
        }
    }
    Ok(out)
}

/// Most animation floats (key times plus values, every channel counted,
/// repeated ones too) one glTF import reads: 128 MiB.
pub const MAX_IMPORT_ANIM_FLOATS: usize = 1 << 25;

/// Shape keys of an imported mesh: names from `extras.targetNames`
/// (unique, `key{i}` when missing), values from the node's or mesh's
/// `weights`, meshforge's own settings from [`SHAPE_KEYS_EXTRA`].
pub(super) fn import_shape_keys(mesh: &Value, node: Option<&Value>, count: usize) -> Vec<ShapeKey> {
    let names = mesh
        .pointer("/extras/targetNames")
        .and_then(Value::as_array);
    let ours = mesh
        .pointer(&format!("/extras/{SHAPE_KEYS_EXTRA}"))
        .and_then(Value::as_array);
    let weights = node
        .and_then(|n| n.get("weights"))
        .or_else(|| mesh.get("weights"))
        .and_then(Value::as_array);
    let mut keys: Vec<ShapeKey> = Vec::with_capacity(count);
    for i in 0..count {
        let base = names
            .and_then(|a| a.get(i))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("key{i}"));
        let mut name = base.clone();
        let mut k = 1;
        while keys.iter().any(|x| x.name == name) {
            name = format!("{base}.{k}");
            k += 1;
        }
        let mut sk = ShapeKey::new(&name);
        if let Some(o) = ours.and_then(|a| a.get(i)) {
            let f = |key: &str, d: f32| {
                o.get(key)
                    .and_then(Value::as_f64)
                    .map(|x| x as f32)
                    .filter(|x| x.is_finite())
                    .unwrap_or(d)
            };
            sk.slider_min = f("slider_min", 0.0);
            sk.slider_max = f("slider_max", 1.0);
            sk.mute = o.get("mute").and_then(Value::as_bool).unwrap_or(false);
            sk.relative_to = o
                .get("relative_to")
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        let w = weights
            .and_then(|a| a.get(i))
            .and_then(Value::as_f64)
            .map(|x| x as f32)
            .filter(|x| x.is_finite())
            .unwrap_or(0.0);
        // A muted key was written with weight 0; its value is in our extras.
        let w = match ours.and_then(|a| a.get(i)) {
            Some(o) if sk.mute => o
                .get("value")
                .and_then(Value::as_f64)
                .map(|x| x as f32)
                .filter(|x| x.is_finite())
                .unwrap_or(w),
            _ => w,
        };
        // Values outside 0..=1 widen the slider so they survive.
        sk.slider_min = sk.slider_min.min(w);
        sk.slider_max = sk.slider_max.max(w);
        sk.value = w;
        keys.push(sk);
    }
    // Relative keys must name an earlier-resolvable key: drop self, unknown
    // and cyclic references (they count as the basis).
    for i in 0..keys.len() {
        let mut seen = vec![i];
        let mut cur = keys[i].relative_to.clone();
        let mut ok = true;
        while let Some(r) = cur {
            match keys.iter().position(|k| k.name == r) {
                Some(j) if !seen.contains(&j) => {
                    seen.push(j);
                    cur = keys[j].relative_to.clone();
                }
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            keys[i].relative_to = None;
        }
    }
    keys
}

/// Turns target offsets read from the file (relative to each key's
/// relative key) into offsets from the basis, in dependency order.
pub(super) fn resolve_relative(keys: &[ShapeKey], offs: &mut [Vec<[f32; 3]>]) {
    let mut done = vec![false; keys.len()];
    // At most keys.len() rounds: every round resolves at least one key
    // (references are acyclic after `import_shape_keys`).
    for _ in 0..keys.len() {
        let mut progress = false;
        for i in 0..keys.len() {
            if done[i] {
                continue;
            }
            match keys[i].relative_to.as_deref().and_then(|r| keys.iter().position(|k| k.name == r)) {
                None => {
                    done[i] = true;
                    progress = true;
                }
                Some(j) if done[j] => {
                    let (a, b) = if i < j {
                        let (l, r) = offs.split_at_mut(j);
                        (&mut l[i], &r[0])
                    } else {
                        let (l, r) = offs.split_at_mut(i);
                        (&mut r[0], &l[j])
                    };
                    for (x, y) in a.iter_mut().zip(b.iter()) {
                        for c in 0..3 {
                            x[c] += y[c];
                        }
                    }
                    done[i] = true;
                    progress = true;
                }
                Some(_) => {}
            }
        }
        if !progress {
            break;
        }
    }
}

/// Node rest transform parts (matrix decomposed).
fn node_rest(n: &Value) -> TrsParts {
    let m = Ctx::node_local(n);
    decompose_trs(&m)
}

/// Where a node sits in the imported scene.
#[derive(Clone, Copy)]
pub(super) enum NodeRole {
    /// Not imported as anything animatable.
    None,
    /// Joint `joint` of skeleton `skeleton`.
    Joint { skeleton: usize, joint: usize },
    /// Object `object`; `free`: unskinned, no parent and rest at the
    /// origin, so its transform channels apply as they are; with a node
    /// tree, unskinned under parents that stay still, and the channels are
    /// read relative to its rest transform ([`Ctx::keyable`]).
    Object { object: usize, free: bool },
}

impl Ctx<'_> {
    /// Reads every animation into an [`Action`]. `roles`: each node's role;
    /// channels on other nodes, or that cannot be read, are skipped with a
    /// warning.
    pub(super) fn read_actions(
        &self,
        scene: &Scene,
        roles: &[NodeRole],
        warnings: &mut Vec<String>,
    ) -> Result<Vec<Action>, GltfError> {
        let nodes = super::arr(self.doc, "nodes");
        let mut out = Vec::new();
        // Floats read over every animation, and channels left out because
        // that would pass MAX_IMPORT_ANIM_FLOATS.
        let mut read_floats = 0usize;
        let mut over_budget = 0usize;
        let anims = super::arr(self.doc, "animations");
        if anims.len() > MAX_ACTIONS {
            warnings.push(format!(
                "{} animation(s) after the first {MAX_ACTIONS} were dropped (at most {MAX_ACTIONS} actions)",
                anims.len() - MAX_ACTIONS
            ));
        }
        for (ai, a) in anims.iter().take(MAX_ACTIONS).enumerate() {
            let name = a
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("action{ai}"));
            let samplers = super::arr(a, "samplers");
            let mut action = Action {
                name: name.clone(),
                channels: Vec::new(),
            };
            let mut skipped = 0usize;
            // Channels whose keys break the curve rules or the limits.
            let mut bad = 0usize;
            // Joint paths animated, per (skeleton, joint).
            let mut joint_paths: Vec<((usize, usize), Path)> = Vec::new();
            let mut first_time = f32::INFINITY;
            for ch in super::arr(a, "channels") {
                let target = ch.get("target");
                let node = target.and_then(|t| super::get_usize(t, "node"));
                let path = match target.and_then(|t| t.get("path")).and_then(Value::as_str) {
                    Some("translation") => Path::Translation,
                    Some("rotation") => Path::Rotation,
                    Some("scale") => Path::Scale,
                    Some("weights") => Path::Weight,
                    _ => {
                        skipped += 1;
                        continue;
                    }
                };
                let (Some(node), Some(s)) = (
                    node.filter(|&n| n < nodes.len()),
                    super::get_usize(ch, "sampler").and_then(|s| samplers.get(s)),
                ) else {
                    skipped += 1;
                    continue;
                };
                let Some(interp) =
                    Interpolation::from_gltf(s.get("interpolation").and_then(Value::as_str))
                else {
                    skipped += 1;
                    continue;
                };
                let (Some(ia), Some(oa)) = (super::get_usize(s, "input"), super::get_usize(s, "output"))
                else {
                    skipped += 1;
                    continue;
                };
                // Bounded before reading (untrusted counts could ask for
                // huge allocations): the input is one float per key, the
                // output exactly what the path takes per key (3 for
                // translation and scale, 4 for rotation, one per shape key
                // for weights; x3 for cubic), and every channel read, a
                // repeated one too, counts against the whole import's
                // budget.
                let per = if interp == Interpolation::CubicSpline { 3 } else { 1 };
                let width = match (roles.get(node).copied().unwrap_or(NodeRole::None), path) {
                    (NodeRole::Object { object, .. }, Path::Weight) => {
                        scene.objects[object].shape_keys.len()
                    }
                    (_, Path::Weight) => 0,
                    (_, p) => p.width(),
                };
                if width == 0 {
                    skipped += 1;
                    continue;
                }
                let accs = super::arr(self.doc, "accessors");
                let shape = |acc: usize| -> Option<(usize, usize)> {
                    let x = accs.get(acc)?;
                    let n = match x.get("type").and_then(Value::as_str)? {
                        "SCALAR" => 1,
                        "VEC3" => 3,
                        "VEC4" => 4,
                        _ => return None,
                    };
                    Some((super::get_usize(x, "count")?, n))
                };
                let (Some((keys, 1)), Some((outs, oc))) = (shape(ia), shape(oa)) else {
                    bad += 1;
                    continue;
                };
                let floats = keys.saturating_mul(1 + per * width);
                if keys > MAX_KEYS || outs.saturating_mul(oc) != keys.saturating_mul(per * width) {
                    bad += 1;
                    continue;
                }
                if read_floats.saturating_add(floats) > MAX_IMPORT_ANIM_FLOATS {
                    over_budget += 1;
                    continue;
                }
                read_floats += floats;
                let (times, _) = self.read_f32(ia)?;
                let (vals, _) = self.read_f32(oa)?;
                if times.is_empty()
                    || times.iter().any(|t| !(0.0..=MAX_TIME).contains(t))
                    || times.windows(2).any(|w| w[1] <= w[0])
                    || vals.iter().any(|v| !v.is_finite())
                {
                    bad += 1;
                    continue;
                }
                if let Some(&t0) = times.first() {
                    first_time = first_time.min(t0);
                }
                match (roles.get(node).copied().unwrap_or(NodeRole::None), path) {
                    (NodeRole::Joint { skeleton, joint }, p) if p != Path::Weight => {
                        let w = p.width();
                        if vals.len() != times.len() * w * per {
                            skipped += 1;
                            continue;
                        }
                        let local = scene.skeletons[skeleton]
                            .local_bind(joint)
                            .unwrap_or(MAT4_IDENTITY);
                        let lb = decompose_trs(&local);
                        let c = Curve {
                            interpolation: interp,
                            width: w,
                            times,
                            values: vals,
                        };
                        let c = map_curve(&c, &|v, tan, o| node_to_pose(p, &lb, v, tan, o));
                        joint_paths.push(((skeleton, joint), p));
                        action.channels.push(Channel {
                            target: Target::Joint { skeleton, joint },
                            path: p,
                            curve: c,
                        });
                    }
                    (NodeRole::Object { object, .. }, Path::Weight) => {
                        let nk = scene.objects[object].shape_keys.len();
                        if nk == 0 || vals.len() != times.len() * nk * per {
                            skipped += 1;
                            continue;
                        }
                        for k in 0..nk {
                            let mut v = Vec::with_capacity(times.len() * per);
                            for e in vals.chunks_exact(nk) {
                                v.push(e[k]);
                            }
                            action.channels.push(Channel {
                                target: Target::ShapeKey { object, key: k },
                                path: Path::Weight,
                                curve: Curve {
                                    interpolation: interp,
                                    width: 1,
                                    times: times.clone(),
                                    values: v,
                                },
                            });
                        }
                    }
                    (NodeRole::Object { object, free: true }, p) => {
                        let w = p.width();
                        if vals.len() != times.len() * w * per {
                            skipped += 1;
                            continue;
                        }
                        let mut c = Curve {
                            interpolation: interp,
                            width: w,
                            times,
                            values: vals,
                        };
                        if p == Path::Rotation && interp != Interpolation::CubicSpline {
                            for q in c.values.chunks_exact_mut(4) {
                                let n = quat_normalize([q[0], q[1], q[2], q[3]]);
                                q.copy_from_slice(&n);
                            }
                        }
                        let rest = Ctx::node_local(&nodes[node]);
                        if rest != MAT4_IDENTITY {
                            let lb = decompose_trs(&rest);
                            c = map_curve(&c, &|v, tan, o| node_to_pose(p, &lb, v, tan, o));
                        }
                        action.channels.push(Channel {
                            target: Target::Object(object),
                            path: p,
                            curve: c,
                        });
                    }
                    _ => skipped += 1,
                }
            }
            // A joint whose file rest differs from its bind: the paths the
            // clip leaves alone hold the rest (glTF plays them from the node).
            let t0 = if first_time.is_finite() { first_time } else { 0.0 };
            let mut animated: Vec<(usize, usize)> = joint_paths.iter().map(|x| x.0).collect();
            animated.sort_unstable();
            animated.dedup();
            for (s, j) in animated {
                let Some(node) = roles.iter().position(|r| matches!(r, NodeRole::Joint { skeleton, joint } if *skeleton == s && *joint == j)) else {
                    continue;
                };
                let rest = node_rest(&nodes[node]);
                let local = scene.skeletons[s].local_bind(j).unwrap_or(MAT4_IDENTITY);
                let lb = decompose_trs(&local);
                for p in [Path::Translation, Path::Rotation, Path::Scale] {
                    if joint_paths.contains(&((s, j), p)) {
                        continue;
                    }
                    let v: Vec<f32> = match p {
                        Path::Translation => rest.0.to_vec(),
                        Path::Rotation => rest.1.to_vec(),
                        _ => rest.2.to_vec(),
                    };
                    let mut o = vec![0.0; p.width()];
                    node_to_pose(p, &lb, &v, false, &mut o);
                    let ident: &[f32] = match p {
                        Path::Translation => &[0.0; 3],
                        Path::Rotation => &[0.0, 0.0, 0.0, 1.0],
                        _ => &[1.0; 3],
                    };
                    let off = o
                        .iter()
                        .zip(ident)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0, f32::max);
                    if off > 1e-5 {
                        if p == Path::Rotation {
                            let n = quat_normalize([o[0], o[1], o[2], o[3]]);
                            o.copy_from_slice(&n);
                        }
                        action.channels.push(Channel {
                            target: Target::Joint { skeleton: s, joint: j },
                            path: p,
                            curve: Curve {
                                interpolation: Interpolation::Step,
                                width: p.width(),
                                times: vec![t0],
                                values: o,
                            },
                        });
                    }
                }
            }
            let before = action.channels.len();
            action.channels.retain(|c| c.curve.validate().is_ok() && c.curve.width == c.path.width());
            bad += before - action.channels.len();
            if bad > 0 {
                warnings.push(format!(
                    "animation '{name}': {bad} channel(s) skipped (no keys, a key time outside 0..={MAX_TIME} s or not increasing, a value that is not finite, more than {MAX_KEYS} keys, or the wrong number of values)"
                ));
            }
            if skipped > 0 {
                warnings.push(format!(
                    "animation '{name}': {skipped} channel(s) skipped (unsupported path or interpolation, bad sampler, a node that is not a joint or a mesh, or an object transform on a node with a parent, a skin or a rest transform)"
                ));
            }
            out.push(action);
        }
        if over_budget > 0 {
            warnings.push(format!(
                "{over_budget} animation channel(s) were left out: the file's animations hold more than {MAX_IMPORT_ANIM_FLOATS} key floats, the most one import reads"
            ));
        }
        Ok(out)
    }
}

/// Offsets of every target of a gathered mesh, read per primitive into
/// `dst` (one list per target, `base` vertices already there). More than
/// [`MAX_SHAPE_KEYS`] targets is an error (the file is untrusted); targets
/// that cannot be read, and primitives whose target count differs from
/// the first one's, add a warning (the missing offsets are zero).
pub(super) fn gather_targets(
    ctx: &Ctx,
    prim: &Value,
    prim_index: usize,
    base: usize,
    n: usize,
    dst: &mut Vec<Vec<[f32; 3]>>,
    warnings: &mut Vec<String>,
) -> Result<(), GltfError> {
    let targets = super::arr(prim, "targets");
    if targets.len() > MAX_SHAPE_KEYS {
        return Err(GltfError::Invalid(format!(
            "primitive {prim_index} has {} morph targets; at most {MAX_SHAPE_KEYS} are read",
            targets.len()
        )));
    }
    let keys = dst.len().max(targets.len()) as u64;
    if ((base + n) as u64).saturating_mul(keys) > MAX_SHAPE_KEY_OFFSETS {
        return Err(GltfError::Invalid(format!(
            "a mesh of {} vertices with {keys} morph targets holds more than {MAX_SHAPE_KEY_OFFSETS} offsets, the most one object keeps",
            base + n
        )));
    }
    if dst.is_empty() && !targets.is_empty() {
        if base > 0 {
            warnings.push(format!(
                "primitive {prim_index} has {} morph target(s), earlier primitives of its mesh have none: their offsets are zero",
                targets.len()
            ));
        }
        dst.resize(targets.len(), vec![[0.0; 3]; base]);
    } else if targets.len() != dst.len() {
        warnings.push(format!(
            "primitive {prim_index} has {} morph target(s), the mesh's first primitive with targets has {}: missing offsets are zero, extra targets were left out",
            targets.len(),
            dst.len()
        ));
    }
    for (t, d) in dst.iter_mut().enumerate() {
        if let Some(a) = targets.get(t).and_then(|x| super::get_usize(x, "POSITION")) {
            // The count is checked before reading: an accessor without a
            // buffer view allocates `count` zeros.
            let count = super::arr(ctx.doc, "accessors")
                .get(a)
                .and_then(|x| super::get_usize(x, "count"));
            let (v, nc) = if count == Some(n) {
                ctx.read_f32(a)?
            } else {
                (Vec::new(), 3)
            };
            if nc == 3 && v.len() == n * 3 {
                d.extend(v.chunks_exact(3).map(|c| [c[0], c[1], c[2]]));
            } else {
                warnings.push(format!(
                    "primitive {prim_index}, morph target {t}: POSITION is not {n} VEC3 floats (count {}, {nc} per element); its offsets were read as zero",
                    count.map_or("missing".to_string(), |c| c.to_string())
                ));
            }
        }
        d.resize(base + n, [0.0; 3]);
    }
    Ok(())
}

/// Writes `keys` with their per-vertex offsets (`offs[k][mesh vertex]`) onto `m`.
pub(super) fn set_shape_layers(m: &mut Mesh, keys: &[ShapeKey], offs: Vec<Vec<[f32; 3]>>) {
    for (k, d) in keys.iter().zip(offs) {
        let ok = m
            .set_attr(
                crate::attr::AttrDomain::Vertex,
                &shape_keys::layer_name(&k.name),
                AttrData::Vec3(d),
            )
            .is_ok();
        debug_assert!(ok, "one offset per vertex slot");
    }
}
