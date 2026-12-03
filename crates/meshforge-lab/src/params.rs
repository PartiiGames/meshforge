//! The params file: weights options, corrective modes, bodies, poses,
//! metrics and renders. Parsed from a `serde_json::Value` so a sweep can set
//! any dotted path (`options.finger_smoothing`) before parsing.
//!
//! `options` keys map onto [`AutoWeightsOptions`] fields by name (the table
//! in [`apply_options`]). A key this build does not know is an error, so a
//! typo never silently runs the defaults. When a weights change adds a field
//! (W7: `shoulder_style`, `shoulder_smoothing`, `transfer.loose_blend`), add
//! one line to the table.

use meshforge::weights::{
    AutoWeightsOptions, InpaintEnergy, Method, ShoulderStyle, TransferOptions,
};
use serde::Deserialize;
use serde_json::Value;

/// Default bodies: the game and phone tiers of both hlab heroes, and the
/// CC0 body (game tier) with its base layer.
pub const DEFAULT_BODIES: [&str; 5] = [
    "hero-man/game",
    "hero-man/phone",
    "hero-woman/game",
    "hero-woman/phone",
    "cc0/game",
];

/// Poses a metric or a render can use. hlab bodies take the clips from
/// their GLB; the CC0 body (no clips) gets synthetic equivalents.
pub const POSES: [&str; 5] = [
    "grip_fist",
    "sfist",
    "test_fist_curl",
    "test_arms_overhead",
    "test_forearm_twist",
];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Render {
    /// `hero-woman/game`, ...
    pub body: String,
    /// One of [`POSES`].
    pub pose: String,
    /// Clip frame 0..=8 (9 evenly spaced samples); default the last.
    #[serde(default = "last_frame")]
    pub frame: usize,
    /// `none`, `shipped`, or `rebuilt` (A with hlab's shipped correctives,
    /// B with them rebuilt from B's weights). Default `none`.
    #[serde(default = "none_mode")]
    pub correctives: String,
    /// Columns side by side: `A` (hlab's weights) and/or `B` (ours).
    /// Default both (B alone on bodies without hlab weights).
    #[serde(default = "ab")]
    pub columns: Vec<String>,
    /// Panel size in pixels (width, height). Default 520 × 620.
    #[serde(default = "panel")]
    pub size: (usize, usize),
}

fn last_frame() -> usize {
    8
}
fn none_mode() -> String {
    "none".into()
}
fn ab() -> Vec<String> {
    vec!["A".into(), "B".into()]
}
fn panel() -> (usize, usize) {
    (520, 620)
}

#[derive(Clone, Debug)]
pub struct Params {
    pub options: AutoWeightsOptions,
    /// Corrective modes evaluated per body: `none` (plain LBS) and/or
    /// `shipped` (hlab's shipped corrective shapes on, for A and B).
    pub correctives: Vec<String>,
    pub bodies: Vec<String>,
    pub poses: Vec<String>,
    /// Metric names or prefixes (`grip`, `twist.kink`), or `all`.
    pub metrics: Vec<String>,
    pub renders: Vec<Render>,
    /// Metric names shown in the sweep summary (default: every selected).
    pub summary: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[serde(default)]
    options: Value,
    #[serde(default)]
    correctives: Option<Value>,
    #[serde(default)]
    bodies: Option<Vec<String>>,
    #[serde(default)]
    poses: Option<Vec<String>>,
    #[serde(default)]
    metrics: Option<Vec<String>>,
    #[serde(default)]
    renders: Vec<Render>,
    #[serde(default)]
    summary: Vec<String>,
    /// Sweep grid (`--sweep` only): ignored here.
    #[serde(default)]
    #[allow(dead_code)]
    sweep: Value,
    /// Free-form note, echoed into metrics.json.
    #[serde(default)]
    #[allow(dead_code)]
    note: Value,
}

pub fn parse(v: &Value) -> Result<Params, String> {
    let raw: Raw = serde_json::from_value(v.clone()).map_err(|e| format!("params: {e}"))?;
    let mut options = AutoWeightsOptions::default();
    apply_options(&mut options, &raw.options)?;
    let correctives = match raw.correctives {
        None | Some(Value::Null) => vec!["none".to_string()],
        Some(Value::String(s)) if s == "both" => vec!["none".into(), "shipped".into()],
        Some(Value::String(s)) if s == "all" => {
            vec!["none".into(), "shipped".into(), "rebuilt".into()]
        }
        Some(Value::String(s)) => vec![s],
        Some(x) => serde_json::from_value::<Vec<String>>(x).map_err(|e| {
            format!("correctives: {e} (want \"none\", \"shipped\", \"rebuilt\", \"both\", \"all\" or a list)")
        })?,
    };
    for c in &correctives {
        if c != "none" && c != "shipped" && c != "rebuilt" {
            return Err(format!(
                "correctives: unknown mode {c:?} (none | shipped | rebuilt | both | all)"
            ));
        }
    }
    let bodies = raw
        .bodies
        .unwrap_or_else(|| DEFAULT_BODIES.iter().map(|s| s.to_string()).collect());
    let poses = raw
        .poses
        .unwrap_or_else(|| POSES.iter().map(|s| s.to_string()).collect());
    for p in poses.iter().chain(raw.renders.iter().map(|r| &r.pose)) {
        if !POSES.contains(&p.as_str()) {
            return Err(format!("unknown pose {p:?}; poses: {}", POSES.join(", ")));
        }
    }
    for r in &raw.renders {
        if r.frame > 8 {
            return Err(format!("render {}: frame {} > 8", r.body, r.frame));
        }
        if !["none", "shipped", "rebuilt"].contains(&r.correctives.as_str()) {
            return Err(format!(
                "render {}: correctives none | shipped | rebuilt",
                r.body
            ));
        }
        if r.columns.is_empty() || r.columns.iter().any(|c| c != "A" && c != "B") {
            return Err(format!("render {}: columns are \"A\" and/or \"B\"", r.body));
        }
        if r.size.0 < 64 || r.size.1 < 64 || r.size.0 > 2048 || r.size.1 > 2048 {
            return Err(format!("render {}: size 64..=2048", r.body));
        }
    }
    let metrics = raw.metrics.unwrap_or_else(|| vec!["all".into()]);
    for m in &metrics {
        if m != "all" && !crate::metrics::ALL.iter().any(|n| selects(m, n)) {
            return Err(format!(
                "metrics: {m:?} matches nothing (see docs/lab.md for the names)"
            ));
        }
    }
    Ok(Params {
        options,
        correctives,
        bodies,
        poses,
        metrics,
        renders: raw.renders,
        summary: raw.summary,
    })
}

/// `sel` selects metric `name`: equal, a dotted prefix of it, or `all`.
pub fn selects(sel: &str, name: &str) -> bool {
    sel == "all"
        || sel == name
        || (name.starts_with(sel) && name.as_bytes().get(sel.len()) == Some(&b'.'))
}

fn de<T: serde::de::DeserializeOwned>(k: &str, v: &Value) -> Result<T, String> {
    serde_json::from_value(v.clone()).map_err(|e| format!("options.{k}: {e}"))
}

macro_rules! fields {
    ($o:expr, $k:expr, $v:expr, $prefix:literal; $($name:ident : $ty:ty),* $(,)?) => {
        match $k {
            $(stringify!($name) => {
                $o.$name = de::<$ty>(concat!($prefix, stringify!($name)), $v)?;
                true
            })*
            _ => false,
        }
    };
}

/// Sets the `AutoWeightsOptions` fields named in `v` (an object).
pub fn apply_options(o: &mut AutoWeightsOptions, v: &Value) -> Result<(), String> {
    let map = match v {
        Value::Null => return Ok(()),
        Value::Object(m) => m,
        _ => return Err("options: want an object".into()),
    };
    for (k, v) in map {
        let known = fields!(o, k.as_str(), v, "";
            max_influences: u8,
            min_weight: f32,
            heat_c: f32,
            unattached_fallback_ratio: f32,
            weld_epsilon_rel: f32,
            finger_blend: f32,
            finger_dorsal_shift: f32,
            finger_smoothing: u32,
            finger_tip_lag: f32,
            finger_palm_shift: f32,
            finger_root_smoothing: u32,
            finger_root_cos: f32,
            finger_palm_widen: f32,
            finger_axial_widen: f32,
            finger_axial_widen_distal: f32,
            finger_sparse_tip_lag: f32,
            finger_sparse_base_shift: f32,
            finger_sparse_root_smoothing: u32,
            finger_thumb_base: f32,
            sleeve_hand_cap: f32,
            shoulder_smoothing: u32,
            twist_ramp: (f32, f32),
            hip_crease: bool,
            clavicle_sternum: bool,
            face_jaw: bool,
            face_throat_cap: bool,
            hair_blend: f32,
            max_factor_bytes: usize,
            visibility_candidates: u8,
        );
        if known {
            continue;
        }
        match k.as_str() {
            "method" => {
                o.method = match v.as_str() {
                    Some("auto") => Method::Auto,
                    Some("heat") => Method::Heat,
                    _ => return Err("options.method: \"auto\" | \"heat\"".into()),
                }
            }
            "smoothing" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct S {
                    iterations: Option<u32>,
                    lambda: Option<f32>,
                }
                let s: S = de("smoothing", v)?;
                if let Some(x) = s.iterations {
                    o.smoothing.iterations = x;
                }
                if let Some(x) = s.lambda {
                    o.smoothing.lambda = x;
                }
            }
            "shoulder_style" => {
                o.shoulder_style = match v.as_str() {
                    Some("heat") => ShoulderStyle::Heat,
                    Some("hlab") => ShoulderStyle::Hlab,
                    _ => return Err("options.shoulder_style: \"heat\" | \"hlab\"".into()),
                }
            }
            "transfer" => apply_transfer(&mut o.transfer, v)?,
            _ => {
                return Err(format!(
                    "options.{k}: not an AutoWeightsOptions field in this build \
                     (a newer field needs a line in crates/meshforge-lab/src/params.rs)"
                ))
            }
        }
    }
    Ok(())
}

/// Sets the `TransferOptions` fields named in `v` (`options.transfer`; also
/// used for the separate garment files).
pub fn apply_transfer(t: &mut TransferOptions, v: &Value) -> Result<(), String> {
    let Value::Object(map) = v else {
        return Err("options.transfer: want an object".into());
    };
    for (k, v) in map {
        let known = fields!(t, k.as_str(), v, "transfer.";
            max_distance_rel: f32,
            max_normal_angle_deg: f32,
            allow_flipped_normals: bool,
            exact_distance: Option<f32>,
            boundary_smoothing_iters: u32,
            max_influences: u8,
            min_weight: f32,
            weld_epsilon_rel: f32,
            fallback_smoothing_iters: u32,
            loose_blend: f32,
        );
        if known {
            continue;
        }
        match k.as_str() {
            "energy" => {
                t.energy = match v.as_str() {
                    Some("biharmonic") => InpaintEnergy::Biharmonic,
                    Some("laplacian") => InpaintEnergy::Laplacian,
                    _ => {
                        return Err("options.transfer.energy: \"biharmonic\" | \"laplacian\"".into())
                    }
                }
            }
            _ => {
                return Err(format!(
                    "options.transfer.{k}: not a TransferOptions field in this build"
                ))
            }
        }
    }
    Ok(())
}

/// Sets `path` (dotted, e.g. `options.finger_smoothing`) in `v`, creating
/// objects on the way.
pub fn set_path(v: &mut Value, path: &str, x: Value) -> Result<(), String> {
    let mut cur = v;
    let parts: Vec<&str> = path.split('.').collect();
    for (i, p) in parts.iter().enumerate() {
        if !cur.is_object() {
            if cur.is_null() {
                *cur = Value::Object(Default::default());
            } else {
                return Err(format!("sweep: {path}: {p} is not an object"));
            }
        }
        let m = cur.as_object_mut().unwrap();
        if i + 1 == parts.len() {
            m.insert(p.to_string(), x);
            return Ok(());
        }
        cur = m.entry(p.to_string()).or_insert(Value::Null);
    }
    Ok(())
}

/// The grid of a sweep file: every combination of `sweep`'s arrays (in key
/// order), each applied onto the base params. Returns (label, params JSON).
pub fn sweep_grid(v: &Value) -> Result<Vec<(String, Value)>, String> {
    let Some(Value::Object(sw)) = v.get("sweep") else {
        return Err("--sweep: the file needs a \"sweep\" object of arrays".into());
    };
    let axes: Vec<(&String, &Vec<Value>)> = sw
        .iter()
        .map(|(k, x)| {
            x.as_array()
                .filter(|a| !a.is_empty())
                .map(|a| (k, a))
                .ok_or(format!("sweep.{k}: want a non-empty array"))
        })
        .collect::<Result<_, _>>()?;
    let total: usize = axes.iter().map(|a| a.1.len()).product();
    if total > 4096 {
        return Err(format!("sweep: {total} points (max 4096)"));
    }
    let mut out = Vec::with_capacity(total);
    for mut i in 0..total {
        let mut p = v.clone();
        if let Some(o) = p.as_object_mut() {
            o.remove("sweep");
        }
        let mut label = Vec::new();
        for (k, vals) in axes.iter().rev() {
            let x = &vals[i % vals.len()];
            i /= vals.len();
            set_path(&mut p, k, x.clone())?;
            label.push(format!("{}={}", k.trim_start_matches("options."), x));
        }
        label.reverse();
        out.push((label.join(" "), p));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn options_map_onto_fields() {
        let p = parse(&json!({
            "options": {"finger_smoothing": 7, "finger_tip_lag": 0.2, "twist_ramp": [0.1, 0.9],
                        "method": "heat", "smoothing": {"iterations": 3},
                        "transfer": {"exact_distance": 0.004, "energy": "laplacian"}},
            "correctives": "both"
        }))
        .unwrap();
        let q = parse(&json!({
            "options": {"shoulder_style": "hlab", "shoulder_smoothing": 4,
                        "sleeve_hand_cap": 0.5, "transfer": {"loose_blend": 1.5}},
            "correctives": "all"
        }))
        .unwrap();
        assert_eq!(q.options.shoulder_style, ShoulderStyle::Hlab);
        assert_eq!(q.options.shoulder_smoothing, 4);
        assert_eq!(q.options.sleeve_hand_cap, 0.5);
        assert_eq!(q.options.transfer.loose_blend, 1.5);
        assert_eq!(q.correctives, vec!["none", "shipped", "rebuilt"]);
        assert_eq!(p.options.finger_smoothing, 7);
        assert_eq!(p.options.finger_tip_lag, 0.2);
        assert_eq!(p.options.twist_ramp, (0.1, 0.9));
        assert_eq!(p.options.method, Method::Heat);
        assert_eq!(p.options.smoothing.iterations, 3);
        assert_eq!(p.options.transfer.exact_distance, Some(0.004));
        assert_eq!(p.options.transfer.energy, InpaintEnergy::Laplacian);
        assert_eq!(p.correctives, vec!["none", "shipped"]);
        assert_eq!(p.bodies.len(), DEFAULT_BODIES.len());
    }

    #[test]
    fn bad_input_is_an_error_not_a_default() {
        assert!(parse(&json!({"options": {"finger_smothing": 3}})).is_err());
        assert!(parse(&json!({"options": {"finger_smoothing": "x"}})).is_err());
        assert!(parse(&json!({"optoins": {}})).is_err());
        assert!(parse(&json!({"poses": ["t_pose"]})).is_err());
        assert!(parse(&json!({"metrics": ["nope"]})).is_err());
        assert!(parse(&json!({"correctives": "rebuilt_x"})).is_err());
        assert!(parse(&json!({"options": {"shoulder_style": "x"}})).is_err());
    }

    #[test]
    fn selection() {
        assert!(selects("grip", "grip.flip"));
        assert!(selects("grip.flip", "grip.flip"));
        assert!(!selects("grip.fl", "grip.flip"));
        assert!(!selects("gri", "grip.flip"));
        assert!(selects("all", "twist.kink"));
    }

    #[test]
    fn sweep_is_a_cartesian_grid() {
        let g = sweep_grid(&json!({
            "bodies": ["cc0/game"],
            "sweep": {"options.finger_smoothing": [2, 4, 8], "options.finger_tip_lag": [0.2, 0.3]}
        }))
        .unwrap();
        assert_eq!(g.len(), 6);
        let pts: Vec<(u32, f32)> = g
            .iter()
            .map(|(_, v)| {
                let p = parse(v).unwrap();
                (p.options.finger_smoothing, p.options.finger_tip_lag)
            })
            .collect();
        for s in [2, 4, 8] {
            for t in [0.2, 0.3] {
                assert!(pts.contains(&(s, t)), "{pts:?}");
            }
        }
        assert!(g[0].0.contains("finger_smoothing="));
    }
}
