//! Garments from sewing patterns for the browser (`cloth` feature): a
//! T-shirt sewn from smooth-outlined panels and placed around a form,
//! ready for [`ClothEngine`](crate::ClothEngine). The runtime wraps it as
//! `meshforge.garment()`.

use meshforge::ops::garment::{tshirt, Fit, Garment, GarmentError, TshirtParams};
use meshforge::Point3;
use serde_json::{json, Map, Value};
use wasm_bindgen::prelude::*;

/// Option keys [`garment_tshirt`] accepts (snake_case JSON).
const KEYS: [&str; 14] = [
    "chest",
    "length",
    "sleeve_length",
    "cuff",
    "neck_width",
    "neck_depth",
    "back_neck_depth",
    "shoulder_width",
    "shoulder_drop",
    "armhole_depth",
    "cap_height",
    "target_vertices",
    "band",
    "fit",
];

/// `snake_case` -> `camelCase`, the runtime's option names.
fn camel(k: &str) -> String {
    let mut out = String::with_capacity(k.len());
    let mut up = false;
    for c in k.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// "field: why", the field as the runtime spells it, so the wrapper sets
/// `error.field`.
fn err(field: &str, msg: impl std::fmt::Display) -> JsError {
    JsError::new(&format!("{}: {msg}", camel(field)))
}

/// A bad option names its field ("capHeight: is too tall ..."); anything
/// else (a pattern that could not be sewn or meshed) has no field and the
/// runtime reports it as `op_failed`.
fn garment_err(e: GarmentError) -> JsError {
    match e {
        GarmentError::BadOption(k, why) => err(k, why),
        other => JsError::new(&other.to_string()),
    }
}

fn params(json: &str) -> Result<TshirtParams, JsError> {
    let v: Value = if json.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(json).map_err(|e| err("options", e))?
    };
    let o = v
        .as_object()
        .ok_or_else(|| err("options", "must be a JSON object"))?;
    if let Some(k) = o.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(err(
            k,
            format!("unknown T-shirt option; known: {}", KEYS.join(", ")),
        ));
    }
    let mut p = TshirtParams::default();
    for (k, val) in o {
        if k == "fit" {
            p.fit = match val.as_str() {
                Some("boxy") => Fit::Boxy,
                Some("regular") => Fit::Regular,
                Some("slim") => Fit::Slim,
                _ => {
                    return Err(err(
                        k,
                        format!("must be \"boxy\", \"regular\" or \"slim\", got {val}"),
                    ))
                }
            };
            continue;
        }
        let x = val
            .as_f64()
            .filter(|x| x.is_finite())
            .ok_or_else(|| err(k, format!("must be a finite number, got {val}")))?;
        match k.as_str() {
            "chest" => p.chest = x as f32,
            "length" => p.length = x as f32,
            "sleeve_length" => p.sleeve_length = x as f32,
            "cuff" => p.cuff = x as f32,
            "neck_width" => p.neck_width = x as f32,
            "neck_depth" => p.neck_depth = x as f32,
            "back_neck_depth" => p.back_neck_depth = x as f32,
            "shoulder_width" => p.shoulder_width = x as f32,
            "shoulder_drop" => p.shoulder_drop = x as f32,
            "armhole_depth" => p.armhole_depth = x as f32,
            "cap_height" => p.cap_height = x as f32,
            "band" => p.band = x as f32,
            "target_vertices" => {
                if x.fract() != 0.0 || !(0.0..=u32::MAX as f64).contains(&x) {
                    return Err(err(k, format!("must be a whole number, got {val}")));
                }
                p.target_vertices = x as u32
            }
            _ => unreachable!("checked above"),
        }
    }
    p.validate().map_err(garment_err)?;
    Ok(p)
}

/// A garment made by [`garment_tshirt`]: the welded mesh to simulate and,
/// per panel vertex, what a renderer needs (pattern coordinates and the
/// distance to the nearest finished edge, for hems and bands).
#[wasm_bindgen]
pub struct GarmentMesh {
    g: Garment,
    /// The `band` option, echoed in the report for the renderer.
    band: f32,
}

#[wasm_bindgen]
impl GarmentMesh {
    /// `x, y, z` per welded vertex (the cloth's vertices).
    pub fn positions(&self) -> Vec<f32> {
        self.g.positions.iter().flatten().copied().collect()
    }
    /// Triangles over the welded vertices.
    pub fn indices(&self) -> Vec<u32> {
        self.g.triangles.iter().flatten().copied().collect()
    }
    /// Vertices to bind to the form (shoulder seams).
    pub fn pins(&self) -> Vec<u32> {
        self.g.pins.clone()
    }
    /// The welded vertex each render vertex follows.
    pub fn render_source(&self) -> Vec<u32> {
        self.g.render.source.clone()
    }
    /// Pattern coordinates per render vertex (metres), `u, v`.
    pub fn render_uv(&self) -> Vec<f32> {
        self.g.render.uv.iter().flatten().copied().collect()
    }
    /// Distance to the nearest finished edge in the pattern (m).
    pub fn render_edge_distance(&self) -> Vec<f32> {
        self.g.render.edge_distance.clone()
    }
    /// Which finished edge: 1 neckline, 2 hem, 3 cuff.
    pub fn render_edge_kind(&self) -> Vec<u8> {
        self.g.render.edge_kind.clone()
    }
    /// Arc length along that edge (m).
    pub fn render_edge_along(&self) -> Vec<f32> {
        self.g.render.edge_along.clone()
    }
    /// Triangles over the render vertices (the same order as `indices`).
    pub fn render_indices(&self) -> Vec<u32> {
        self.g.render.triangles.iter().flatten().copied().collect()
    }
    /// The flat pattern for `ClothEngine::set_rest`: `u, v` (metres) per
    /// corner of every triangle of `indices()`, 6 numbers per triangle
    /// (the panel the triangle is cut from).
    pub fn pattern(&self) -> Vec<f32> {
        pattern(&self.g)
    }
    /// `{vertices, triangles, pins, spacing, placed_strain, max_strain,
    /// p95_strain, panels, waist_inset, crossings, crossings_complete (only
    /// when false), neck_stretch, band, warnings}` as JSON.
    pub fn report_json(&self) -> String {
        report_json(&self.g, self.band)
    }
}

/// [`GarmentMesh::pattern`]: each triangle corner's pattern coordinates,
/// those of the render vertex of its render triangle that follows it.
pub(crate) fn pattern(g: &Garment) -> Vec<f32> {
    let r = &g.render;
    debug_assert_eq!(g.triangles.len(), r.triangles.len(), "one render triangle per triangle");
    let mut out = Vec::with_capacity(g.triangles.len() * 6);
    for (t, rt) in g.triangles.iter().zip(&r.triangles) {
        for &v in t {
            let j = rt.iter().copied().find(|&j| r.source[j as usize] == v);
            debug_assert!(j.is_some(), "render triangle {rt:?} does not follow triangle {t:?}");
            out.extend_from_slice(&r.uv[j.unwrap_or(rt[0]) as usize]);
        }
    }
    out
}

/// [`GarmentMesh::report_json`]'s body (tested with a capped shirt).
fn report_json(g: &Garment, band: f32) -> String {
    let mut r = json!({
        "vertices": g.positions.len(),
        "triangles": g.triangles.len(),
        "pins": g.pins.len(),
        "spacing": g.spacing,
        "placed_strain": g.placed_strain,
        "max_strain": g.max_strain,
        "p95_strain": g.p95_strain,
        "panels": g.pattern.panels.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
        "waist_inset": g.waist_inset,
        "crossings": g.crossings,
        "neck_stretch": g.neck_stretch,
        "band": band,
        "warnings": g.warnings(),
    });
    // Like poke_through's `complete`: present only when false.
    if !g.crossings_complete {
        r["crossings_complete"] = json!(false);
    }
    r.to_string()
}

/// A crew-neck T-shirt sewn from front, back and sleeve panels around a
/// form (`form_positions`, `form_indices`: triangles; both empty: the
/// built-in dress form). `options_json` (snake_case, metres): `chest`,
/// `length`, `sleeve_length`, `cuff`, `neck_width`, `neck_depth`,
/// `back_neck_depth`, `shoulder_width`, `shoulder_drop`, `armhole_depth`,
/// `cap_height`, `target_vertices`, `band`, `fit` (`"boxy"`, `"regular"`,
/// `"slim"`).
#[wasm_bindgen]
pub fn garment_tshirt(
    options_json: &str,
    form_positions: &[f32],
    form_indices: &[u32],
) -> Result<GarmentMesh, JsError> {
    let p = params(options_json)?;
    let form: Option<(Vec<Point3>, Vec<[u32; 3]>)> =
        if form_positions.is_empty() && form_indices.is_empty() {
            None
        } else {
            if form_positions.len() % 3 != 0 || form_positions.iter().any(|c| !c.is_finite()) {
                return Err(err("form.positions", "needs finite x, y, z per vertex"));
            }
            if form_indices.is_empty() || form_indices.len() % 3 != 0 {
                return Err(err("form.indices", "needs 3 indices per triangle"));
            }
            let n = form_positions.len() / 3;
            if let Some(&i) = form_indices.iter().find(|&&i| i as usize >= n) {
                return Err(err(
                    "form.indices",
                    format!("index {i} is out of range ({n} vertices)"),
                ));
            }
            Some((
                form_positions
                    .chunks_exact(3)
                    .map(|c| [c[0], c[1], c[2]])
                    .collect(),
                form_indices
                    .chunks_exact(3)
                    .map(|c| [c[0], c[1], c[2]])
                    .collect(),
            ))
        };
    let g = tshirt(&p, form.as_ref().map(|(a, b)| (&a[..], &b[..]))).map_err(garment_err)?;
    Ok(GarmentMesh { g, band: p.band })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_checked() {
        assert!(params("{}").is_ok());
        assert!(params(r#"{"target_vertices": 3000, "chest": 1.1}"#).is_ok());
    }

    #[test]
    fn fields_are_named_as_the_runtime_does() {
        assert_eq!(camel("back_neck_depth"), "backNeckDepth");
        assert_eq!(camel("chest"), "chest");
        assert_eq!(camel("target_vertices"), "targetVertices");
    }

    /// `crossings_complete` is in the report only when the scan stopped at
    /// its cap (then with the lower-bound warning).
    #[test]
    fn the_report_says_when_the_crossing_count_is_a_lower_bound() {
        let mut p = TshirtParams::default();
        p.target_vertices = 600;
        let mut g = tshirt(&p, None).unwrap();
        let r: serde_json::Value = serde_json::from_str(&report_json(&g, 0.01)).unwrap();
        assert!(r.get("crossings_complete").is_none(), "{r}");
        g.crossings = 3;
        g.crossings_complete = false;
        let r: serde_json::Value = serde_json::from_str(&report_json(&g, 0.01)).unwrap();
        assert_eq!(r["crossings_complete"], false, "{r}");
        assert_eq!(r["crossings"], 3, "{r}");
        let warnings = r["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("lower bound")), "{r}");
    }
}
