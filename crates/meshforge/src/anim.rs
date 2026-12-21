//! Keyframe animation: curves with glTF's three interpolations (`LINEAR`,
//! `STEP`, `CUBICSPLINE`), channels that drive joints, objects and shape
//! keys, and named actions (clips).
//!
//! Times are seconds. A [`Curve`] holds `width` floats per key (3 for a
//! translation or scale, 4 for a rotation quaternion `[x, y, z, w]`, 1 for a
//! shape-key weight); a cubic curve holds, per key, an in-tangent, the value
//! and an out-tangent, each `width` floats, in glTF's layout, with tangents
//! in units per second.
//!
//! Sampling follows the glTF 2.0 specification (Appendix C): before the
//! first key the first value, after the last the last; `STEP` holds a key's
//! value until the next; `LINEAR` interpolates linearly, rotations by
//! spherical linear interpolation along the shorter arc; `CUBICSPLINE` is a
//! cubic Hermite spline (`p(s) = (2s³-3s²+1)v₀ + (s³-2s²+s)Δt·b₀ +
//! (-2s³+3s²)v₁ + (s³-s²)Δt·a₁`), rotations normalised afterwards.
//! Trigonometry comes from `libm`, so native and wasm32 sample to the same
//! bits.
//!
//! Joint channels are in **pose space**, like the `pose` command and
//! Blender's pose bones: a translation in the joint's bind frame, a rotation
//! and a scale on top of its bind (identity = the bind pose). The glTF
//! writer turns them into node transforms (bind times pose) and the reader
//! back.

use crate::math::{mat4_from_trs, Mat4};

/// How a curve moves between keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Interpolation {
    /// Straight lines between keys (rotations: shortest-arc slerp).
    #[default]
    Linear,
    /// Each key's value holds until the next key.
    Step,
    /// Cubic Hermite spline through the keys with per-key in and out
    /// tangents (glTF `CUBICSPLINE`).
    CubicSpline,
}

impl Interpolation {
    /// The glTF sampler `interpolation` name.
    pub fn gltf_name(self) -> &'static str {
        match self {
            Interpolation::Linear => "LINEAR",
            Interpolation::Step => "STEP",
            Interpolation::CubicSpline => "CUBICSPLINE",
        }
    }

    /// From a glTF sampler `interpolation` name (default `LINEAR`).
    pub fn from_gltf(s: Option<&str>) -> Option<Self> {
        match s {
            None | Some("LINEAR") => Some(Interpolation::Linear),
            Some("STEP") => Some(Interpolation::Step),
            Some("CUBICSPLINE") => Some(Interpolation::CubicSpline),
            Some(_) => None,
        }
    }
}

/// What a channel animates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Path {
    /// `[x, y, z]` translation.
    Translation,
    /// Unit quaternion `[x, y, z, w]`.
    Rotation,
    /// `[x, y, z]` scale.
    Scale,
    /// One shape-key weight.
    Weight,
}

impl Path {
    /// Floats per value.
    pub fn width(self) -> usize {
        match self {
            Path::Translation | Path::Scale => 3,
            Path::Rotation => 4,
            Path::Weight => 1,
        }
    }

    /// The glTF channel `path` (`Weight` is glTF's `weights`).
    pub fn gltf_name(self) -> &'static str {
        match self {
            Path::Translation => "translation",
            Path::Rotation => "rotation",
            Path::Scale => "scale",
            Path::Weight => "weights",
        }
    }
}

/// Most keys in one channel (`keyframe` and `import_gltf`).
pub const MAX_KEYS: usize = 1 << 20;
/// Largest key time, seconds (`keyframe` and `import_gltf`).
pub const MAX_TIME: f32 = 1e6;
/// Most actions in a session (`keyframe` and `import_gltf`).
pub const MAX_ACTIONS: usize = 1024;

/// A keyframed curve.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Curve {
    /// How values move between keys.
    pub interpolation: Interpolation,
    /// Floats per value (see [`Path::width`]).
    pub width: usize,
    /// Key times in seconds, strictly increasing.
    pub times: Vec<f32>,
    /// `width` floats per key; for [`Interpolation::CubicSpline`]
    /// `3 * width` per key: in-tangent, value, out-tangent.
    pub values: Vec<f32>,
}

/// A curve that breaks [`Curve::validate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurveError(pub String);

impl std::fmt::Display for CurveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for CurveError {}

impl Curve {
    /// An empty curve.
    pub fn new(interpolation: Interpolation, width: usize) -> Self {
        Curve {
            interpolation,
            width,
            times: Vec::new(),
            values: Vec::new(),
        }
    }

    /// Floats stored per key (`3 * width` for cubic curves).
    pub fn stride(&self) -> usize {
        if self.interpolation == Interpolation::CubicSpline {
            3 * self.width
        } else {
            self.width
        }
    }

    /// Number of keys.
    pub fn keys(&self) -> usize {
        self.times.len()
    }

    /// Checks the layout: width 1..=4, finite strictly increasing times,
    /// `stride` finite values per key.
    pub fn validate(&self) -> Result<(), CurveError> {
        if !(1..=4).contains(&self.width) {
            return Err(CurveError(format!("width {} is not 1..=4", self.width)));
        }
        if self.times.iter().any(|t| !t.is_finite()) {
            return Err(CurveError("a key time is not finite".into()));
        }
        if self.times.windows(2).any(|w| w[1] <= w[0]) {
            return Err(CurveError("key times must increase".into()));
        }
        if self.values.len() != self.times.len() * self.stride() {
            return Err(CurveError(format!(
                "{} values for {} keys of {} floats",
                self.values.len(),
                self.times.len(),
                self.stride()
            )));
        }
        if self.values.iter().any(|v| !v.is_finite()) {
            return Err(CurveError("a key value is not finite".into()));
        }
        Ok(())
    }

    /// Key `k`'s value (the middle of a cubic key).
    pub fn value(&self, k: usize) -> &[f32] {
        let s = self.stride();
        let o = if self.interpolation == Interpolation::CubicSpline {
            self.width
        } else {
            0
        };
        &self.values[k * s + o..k * s + o + self.width]
    }

    /// Samples the curve at `t` into `out` (`width` floats). `rotation`:
    /// the values are quaternions (slerp for linear, normalised for
    /// cubic). An empty curve leaves `out` unchanged.
    pub fn sample(&self, t: f32, rotation: bool, out: &mut [f32]) {
        let n = self.times.len();
        let w = self.width;
        if n == 0 || out.len() < w {
            return;
        }
        let out = &mut out[..w];
        if n == 1 || t <= self.times[0] || t.is_nan() {
            out.copy_from_slice(self.value(0));
            return;
        }
        if t >= self.times[n - 1] {
            out.copy_from_slice(self.value(n - 1));
            return;
        }
        // Last key at or before t.
        let k = self.times.partition_point(|&x| x <= t) - 1;
        let (t0, t1) = (self.times[k], self.times[k + 1]);
        let dt = t1 - t0;
        let s = ((t - t0) / dt).clamp(0.0, 1.0);
        match self.interpolation {
            Interpolation::Step => out.copy_from_slice(self.value(k)),
            Interpolation::Linear => {
                let (a, b) = (self.value(k), self.value(k + 1));
                if rotation && w == 4 {
                    let q = quat_slerp(
                        [a[0], a[1], a[2], a[3]],
                        [b[0], b[1], b[2], b[3]],
                        s,
                    );
                    out.copy_from_slice(&q);
                } else {
                    for i in 0..w {
                        out[i] = a[i] + (b[i] - a[i]) * s;
                    }
                }
            }
            Interpolation::CubicSpline => {
                let st = 3 * w;
                let v0 = &self.values[k * st + w..k * st + 2 * w];
                let b0 = &self.values[k * st + 2 * w..k * st + 3 * w];
                let a1 = &self.values[(k + 1) * st..(k + 1) * st + w];
                let v1 = &self.values[(k + 1) * st + w..(k + 1) * st + 2 * w];
                let (s2, s3) = (s * s, s * s * s);
                let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
                let h10 = s3 - 2.0 * s2 + s;
                let h01 = -2.0 * s3 + 3.0 * s2;
                let h11 = s3 - s2;
                for i in 0..w {
                    out[i] = h00 * v0[i] + h10 * dt * b0[i] + h01 * v1[i] + h11 * dt * a1[i];
                }
                if rotation && w == 4 {
                    let q = quat_normalize([out[0], out[1], out[2], out[3]]);
                    out.copy_from_slice(&q);
                }
            }
        }
    }

    /// Sets key `value` (`width` floats) at time `t`: replaces the key at
    /// exactly `t` or inserts one in order. A cubic curve gets automatic
    /// tangents at the key and its two neighbours (finite differences of
    /// the neighbouring values over their time span, flat at the ends);
    /// the tangents of other keys are kept.
    pub fn set_key(&mut self, t: f32, value: &[f32]) {
        let w = self.width;
        let st = self.stride();
        let k = self.times.partition_point(|&x| x < t);
        let cubic = self.interpolation == Interpolation::CubicSpline;
        let mut key = vec![0.0; st];
        let o = if cubic { w } else { 0 };
        key[o..o + w].copy_from_slice(&value[..w]);
        if k < self.times.len() && self.times[k] == t {
            self.values[k * st..(k + 1) * st].copy_from_slice(&key);
        } else {
            self.times.insert(k, t);
            self.values.splice(k * st..k * st, key);
        }
        if cubic {
            for j in [k.wrapping_sub(1), k, k + 1] {
                if j < self.times.len() {
                    self.auto_tangent(j);
                }
            }
        }
    }

    /// Removes the key at exactly `t`; returns whether there was one.
    pub fn remove_key(&mut self, t: f32) -> bool {
        let Some(k) = self.times.iter().position(|&x| x == t) else {
            return false;
        };
        let st = self.stride();
        self.times.remove(k);
        self.values.drain(k * st..(k + 1) * st);
        if self.interpolation == Interpolation::CubicSpline {
            for j in [k.wrapping_sub(1), k] {
                if j < self.times.len() {
                    self.auto_tangent(j);
                }
            }
        }
        true
    }

    /// Quaternion curves: negates every key whose value points away from
    /// the key before it (`q` and `-q` are the same rotation), walking from
    /// the first key, so every segment takes the short way. A cubic curve
    /// gets new automatic tangents at the flipped keys and their
    /// neighbours. Returns how many keys were flipped.
    pub fn make_quat_continuous(&mut self) -> usize {
        if self.width != 4 {
            return 0;
        }
        let st = self.stride();
        let mut flipped = Vec::new();
        for k in 1..self.times.len() {
            let (p, q) = (self.value(k - 1), self.value(k));
            let d: f32 = (0..4).map(|i| p[i] * q[i]).sum();
            if d < 0.0 {
                self.values[k * st..(k + 1) * st]
                    .iter_mut()
                    .for_each(|x| *x = -*x);
                flipped.push(k);
            }
        }
        if self.interpolation == Interpolation::CubicSpline {
            let mut redo: Vec<usize> = flipped
                .iter()
                .flat_map(|&k| [k.wrapping_sub(1), k, k + 1])
                .filter(|&j| j < self.times.len())
                .collect();
            redo.sort_unstable();
            redo.dedup();
            for j in redo {
                self.auto_tangent(j);
            }
        }
        flipped.len()
    }

    /// Cubic curves: tangent of key `k` from its neighbours.
    fn auto_tangent(&mut self, k: usize) {
        let w = self.width;
        let st = 3 * w;
        let n = self.times.len();
        let mut m = vec![0.0f32; w];
        if k > 0 && k + 1 < n {
            let span = self.times[k + 1] - self.times[k - 1];
            for i in 0..w {
                let a = self.values[(k - 1) * st + w + i];
                let b = self.values[(k + 1) * st + w + i];
                m[i] = (b - a) / span;
            }
        }
        self.values[k * st..k * st + w].copy_from_slice(&m);
        self.values[k * st + 2 * w..k * st + 3 * w].copy_from_slice(&m);
    }

    /// The time of the first and the last key (`None` when empty).
    pub fn range(&self) -> Option<(f32, f32)> {
        Some((*self.times.first()?, *self.times.last()?))
    }
}

/// What a scene-level channel drives (indices into a [`crate::Scene`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    /// A joint of a skeleton (pose space: see the module docs).
    Joint {
        /// Index into `Scene::skeletons`.
        skeleton: usize,
        /// Bone index.
        joint: usize,
    },
    /// An object's transform, applied on top of its (world-space) mesh.
    Object(usize),
    /// A shape key's weight.
    ShapeKey {
        /// Index into `Scene::objects`.
        object: usize,
        /// Index into the object's `shape_keys`.
        key: usize,
    },
}

/// One animated property.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    /// What it drives.
    pub target: Target,
    /// Which property ([`Path::Weight`] for shape keys).
    pub path: Path,
    /// The keys.
    pub curve: Curve,
}

/// A named clip: channels played together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Action {
    /// Clip name.
    pub name: String,
    /// Channels.
    pub channels: Vec<Channel>,
}

impl Action {
    /// Time of the last key of any channel (0 when there are none).
    pub fn duration(&self) -> f32 {
        self.channels
            .iter()
            .filter_map(|c| c.curve.range())
            .map(|r| r.1)
            .fold(0.0, f32::max)
    }
}

/// Translation, rotation (unit quaternion `[x, y, z, w]`) and scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trs {
    /// Translation.
    pub translation: [f32; 3],
    /// Rotation quaternion `[x, y, z, w]`.
    pub rotation: [f32; 4],
    /// Scale.
    pub scale: [f32; 3],
}

impl Default for Trs {
    fn default() -> Self {
        Trs::IDENTITY
    }
}

impl Trs {
    /// No change.
    pub const IDENTITY: Trs = Trs {
        translation: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    };

    /// `T * R * S` as a column-major matrix.
    pub fn to_mat4(&self) -> Mat4 {
        mat4_from_trs(
            self.translation,
            quat_normalize(self.rotation),
            self.scale,
        )
    }

    /// Whether this is the identity (exactly).
    pub fn is_identity(&self) -> bool {
        *self == Trs::IDENTITY
    }
}

/// Hamilton product `a * b` of quaternions `[x, y, z, w]`.
pub fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

/// Conjugate (the inverse of a unit quaternion).
pub fn quat_conj(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

/// `q` scaled to unit length (identity when it has none).
pub fn quat_normalize(q: [f32; 4]) -> [f32; 4] {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l > 0.0 && l.is_finite() {
        q.map(|x| x / l)
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// Spherical linear interpolation along the shorter arc.
pub fn quat_slerp(a: [f32; 4], b: [f32; 4], s: f32) -> [f32; 4] {
    let mut d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let mut b = b;
    if d < 0.0 {
        d = -d;
        b = b.map(|x| -x);
    }
    if d > 0.9995 {
        let q: [f32; 4] = std::array::from_fn(|i| a[i] + (b[i] - a[i]) * s);
        return quat_normalize(q);
    }
    let th = libm::acosf(d.min(1.0));
    let sn = libm::sinf(th);
    let wa = libm::sinf((1.0 - s) * th) / sn;
    let wb = libm::sinf(s * th) / sn;
    quat_normalize(std::array::from_fn(|i| wa * a[i] + wb * b[i]))
}

/// The quaternion of [`crate::skin::euler_xyz_degrees`]: rotations about
/// X, then Y, then Z (`q = qz · qy · qx`).
pub fn quat_from_euler_xyz_degrees(deg: [f32; 3]) -> [f32; 4] {
    let h = deg.map(|d| d * (std::f32::consts::PI / 360.0));
    let qx = [libm::sinf(h[0]), 0.0, 0.0, libm::cosf(h[0])];
    let qy = [0.0, libm::sinf(h[1]), 0.0, libm::cosf(h[1])];
    let qz = [0.0, 0.0, libm::sinf(h[2]), libm::cosf(h[2])];
    quat_mul(qz, quat_mul(qy, qx))
}

/// Rotates `v` by the unit quaternion `q`.
pub fn quat_rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let p = quat_mul(quat_mul(q, [v[0], v[1], v[2], 0.0]), quat_conj(q));
    [p[0], p[1], p[2]]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{mat4_transform_point, MAT4_IDENTITY};
    use crate::skin::euler_xyz_degrees;

    fn close(a: &[f32], b: &[f32], eps: f32) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= eps)
    }

    #[test]
    fn linear_step_and_clamp() {
        let mut c = Curve::new(Interpolation::Linear, 3);
        c.set_key(0.0, &[0.0, 0.0, 0.0]);
        c.set_key(2.0, &[2.0, 4.0, -2.0]);
        c.validate().unwrap();
        let mut o = [0.0; 3];
        c.sample(0.5, false, &mut o);
        assert!(close(&o, &[0.5, 1.0, -0.5], 1e-6), "{o:?}");
        c.sample(-1.0, false, &mut o);
        assert_eq!(o, [0.0; 3]);
        c.sample(9.0, false, &mut o);
        assert_eq!(o, [2.0, 4.0, -2.0]);
        c.interpolation = Interpolation::Step;
        c.sample(1.99, false, &mut o);
        assert_eq!(o, [0.0; 3]);
        c.sample(2.0, false, &mut o);
        assert_eq!(o, [2.0, 4.0, -2.0]);
    }

    #[test]
    fn keys_insert_in_order_and_replace() {
        let mut c = Curve::new(Interpolation::Linear, 1);
        c.set_key(1.0, &[1.0]);
        c.set_key(0.0, &[0.0]);
        c.set_key(0.5, &[7.0]);
        c.set_key(0.5, &[0.5]);
        assert_eq!(c.times, vec![0.0, 0.5, 1.0]);
        assert_eq!(c.values, vec![0.0, 0.5, 1.0]);
        assert!(c.remove_key(0.5));
        assert!(!c.remove_key(0.25));
        assert_eq!(c.times, vec![0.0, 1.0]);
        c.validate().unwrap();
        // Out of order or non-finite times fail validation.
        let bad = Curve {
            interpolation: Interpolation::Linear,
            width: 1,
            times: vec![1.0, 0.0],
            values: vec![0.0, 0.0],
        };
        assert!(bad.validate().is_err());
    }

    #[test]
    fn cubic_hits_keys_and_follows_tangents() {
        // y = t^3 on [0, 1]: keys with exact derivatives reproduce it.
        let c = Curve {
            interpolation: Interpolation::CubicSpline,
            width: 1,
            times: vec![0.0, 1.0],
            // [in, value, out] per key; tangents per second.
            values: vec![0.0, 0.0, 0.0, 3.0, 1.0, 3.0],
        };
        c.validate().unwrap();
        let mut o = [0.0];
        for &t in &[0.0f32, 0.25, 0.5, 0.75, 1.0] {
            c.sample(t, false, &mut o);
            assert!((o[0] - t * t * t).abs() < 1e-6, "{t}: {}", o[0]);
        }
        // Scaled time span: tangents are per second, so the curve on
        // [0, 2] of (t/2)^3 has end derivatives 0 and 3/2.
        let c2 = Curve {
            times: vec![0.0, 2.0],
            values: vec![0.0, 0.0, 0.0, 1.5, 1.0, 1.5],
            ..c
        };
        c2.sample(1.0, false, &mut o);
        assert!((o[0] - 0.125).abs() < 1e-6, "{}", o[0]);
    }

    #[test]
    fn cubic_auto_tangents() {
        let mut c = Curve::new(Interpolation::CubicSpline, 1);
        c.set_key(0.0, &[0.0]);
        c.set_key(1.0, &[1.0]);
        c.set_key(2.0, &[0.0]);
        c.validate().unwrap();
        // Middle tangent (0 - 0)/2 = 0; ends flat: a smooth bump through the keys.
        assert_eq!(c.values, vec![0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
        let mut o = [0.0];
        c.sample(1.0, false, &mut o);
        assert_eq!(o[0], 1.0);
        c.sample(0.5, false, &mut o);
        assert!((o[0] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn rotation_slerp_shortest_arc_and_constant_speed() {
        let a = quat_from_euler_xyz_degrees([0.0, 0.0, 0.0]);
        let b = quat_from_euler_xyz_degrees([0.0, 0.0, 90.0]);
        let mut c = Curve::new(Interpolation::Linear, 4);
        c.set_key(0.0, &a);
        // The same rotation with the opposite sign: still the short way.
        c.set_key(1.0, &b.map(|x| -x));
        let mut o = [0.0; 4];
        c.sample(0.5, true, &mut o);
        let m = Trs {
            rotation: o,
            ..Trs::IDENTITY
        }
        .to_mat4();
        let p = mat4_transform_point(&m, [1.0, 0.0, 0.0]);
        let r = std::f32::consts::FRAC_1_SQRT_2;
        assert!(close(&p, &[r, r, 0.0], 1e-5), "{p:?}");
        // A third of the way: 30 degrees (slerp, not lerp).
        c.sample(1.0 / 3.0, true, &mut o);
        let m = Trs {
            rotation: o,
            ..Trs::IDENTITY
        }
        .to_mat4();
        let p = mat4_transform_point(&m, [1.0, 0.0, 0.0]);
        assert!(close(&p, &[0.8660254, 0.5, 0.0], 1e-5), "{p:?}");
    }

    #[test]
    fn euler_quaternion_matches_matrix() {
        for deg in [[30.0, 0.0, 0.0], [0.0, 45.0, 0.0], [10.0, -70.0, 120.0]] {
            let q = quat_from_euler_xyz_degrees(deg);
            let mq = mat4_from_trs([0.0; 3], q, [1.0; 3]);
            let me = euler_xyz_degrees(deg);
            assert!(close(&mq, &me, 1e-5), "{deg:?}: {mq:?} vs {me:?}");
        }
        assert_eq!(Trs::IDENTITY.to_mat4(), MAT4_IDENTITY);
        let q = quat_from_euler_xyz_degrees([0.0, 90.0, 0.0]);
        let v = quat_rotate(q, [0.0, 0.0, 1.0]);
        assert!(close(&v, &[1.0, 0.0, 0.0], 1e-6), "{v:?}");
    }

    #[test]
    fn action_duration() {
        let mut c = Curve::new(Interpolation::Linear, 1);
        c.set_key(0.25, &[0.0]);
        c.set_key(1.5, &[1.0]);
        let a = Action {
            name: "a".into(),
            channels: vec![Channel {
                target: Target::ShapeKey { object: 0, key: 0 },
                path: Path::Weight,
                curve: c,
            }],
        };
        assert_eq!(a.duration(), 1.5);
        assert_eq!(Action::default().duration(), 0.0);
    }
}
