//! Lightmap UVs: a second UV layer (default `uv1`) whose charts never
//! overlap and keep a stated padding in texels at a stated lightmap
//! resolution, so a baker can write each texel once and filtering does not
//! bleed between charts (Blender's Lightmap Pack, as a solver).
//!
//! The charts come from [`super::unwrap`] (automatic low-stretch charts by
//! default; one chart per face as Blender's Lightmap Pack makes them; or
//! only the marked seams), packed with the margin `padding / resolution`.
//! The packer keeps that gap between every pair of charts and to the
//! border on its raster, so the layout has no overlap. When the gap cannot
//! be kept for that many charts it is narrowed and the report (and a
//! warning) give the padding actually kept. From 512 automatic charts on
//! (Standard quality) the packer's fast raster search is used: a much
//! cheaper pack, a little less tight (1449 charts: 50.6% instead of 54.8%).

use super::{ChartMode, Flatten, PackRotation, UnwrapOptions, UnwrapReport, UvError, UvQuality};
use crate::handles::EdgeId;
use crate::mesh::Mesh;

/// Where lightmap charts come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LightmapIslands {
    /// Automatic low-stretch charts (fewest seams, best texel use).
    #[default]
    Auto,
    /// One chart per face (Blender's Lightmap Pack): each face laid flat in
    /// its plane and packed by its bounding rectangle; no stretch, many seams.
    Faces,
    /// Only the mesh's marked seams (and boundaries) cut.
    Seams,
}

/// Options for [`lightmap_pack`].
#[derive(Clone, Debug, PartialEq)]
pub struct LightmapOptions {
    /// Corner layer to write (`Vec2`; created or replaced). Default `uv1`.
    pub layer: String,
    /// Lightmap resolution in texels (square), 16 ..= 16384. Default 1024.
    pub resolution: u32,
    /// Gap between charts, and to the border, in texels at `resolution`
    /// (0 ..= 64). Default 2.
    pub padding_px: f32,
    /// Chart source. Default [`LightmapIslands::Auto`].
    pub islands: LightmapIslands,
    /// Speed/quality preset of the auto and seam charts. Default standard.
    pub quality: UvQuality,
}

impl Default for LightmapOptions {
    fn default() -> Self {
        LightmapOptions {
            layer: "uv1".into(),
            resolution: 1024,
            padding_px: 2.0,
            islands: LightmapIslands::Auto,
            quality: UvQuality::Standard,
        }
    }
}

/// What [`lightmap_pack`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightmapReport {
    /// The unwrap's report (charts, seams, pack efficiency, warnings).
    pub unwrap: UnwrapReport,
    /// Padding kept between charts and to the border, in texels at the
    /// requested resolution (less than asked only with a warning).
    pub padding_px: f64,
}

/// [`LightmapIslands::Faces`]: every face laid flat in its own plane (an
/// isometric projection, no solve) and packed by its bounding rectangle
/// (the rectangle packer from 128 faces on), like Blender's Lightmap Pack.
fn faces_pack(
    mesh: &mut Mesh,
    opts: &LightmapOptions,
    margin: f32,
) -> Result<LightmapReport, UvError> {
    use super::geom::*;
    use super::pack;
    use crate::attr::{AttrDomain, AttrKind};
    if opts.layer.is_empty() {
        return Err(UvError::InvalidOption("layer name is empty".into()));
    }
    if let Some(a) = mesh.attr(AttrDomain::Corner, &opts.layer) {
        if a.kind() != AttrKind::Vec2 {
            return Err(UvError::LayerKind(opts.layer.clone()));
        }
    }
    struct Flat {
        corners: Vec<crate::handles::HalfEdgeId>,
        uv: Vec<V2>,
        tris: Vec<[u32; 3]>,
        boundary: Vec<[u32; 2]>,
        area3d: f64,
    }
    let flat: Vec<Flat> = mesh
        .faces()
        .map(|f| {
            let corners: Vec<_> = mesh.face_halfedges(f).collect();
            let pts: Vec<V3> = corners
                .iter()
                .map(|&h| v3(mesh.position(mesh.from_vertex(h))))
                .collect();
            let nw = mesh.face_newell(f);
            let n = norm3([nw[0] as f64, nw[1] as f64, nw[2] as f64]);
            // Basis: x along the first edge (in the plane), y = n x x.
            let e0 = sub3(pts[1 % pts.len()], pts[0]);
            let mut x = sub3(e0, scale3(n, dot3(e0, n)));
            if len3(x) == 0.0 {
                x = cross3(
                    n,
                    if n[0].abs() < 0.9 {
                        [1.0, 0.0, 0.0]
                    } else {
                        [0.0, 1.0, 0.0]
                    },
                );
            }
            let x = norm3(x);
            let y = cross3(n, x);
            let uv: Vec<V2> = pts
                .iter()
                .map(|p| {
                    let d = sub3(*p, pts[0]);
                    [dot3(d, x), dot3(d, y)]
                })
                .collect();
            let k = uv.len() as u32;
            let tris: Vec<[u32; 3]> = (1..k.saturating_sub(1)).map(|i| [0, i, i + 1]).collect();
            let boundary: Vec<[u32; 2]> = (0..k).map(|i| [i, (i + 1) % k]).collect();
            let area3d = tris
                .iter()
                .map(|t| {
                    0.5 * len3(cross3(
                        sub3(pts[t[1] as usize], pts[t[0] as usize]),
                        sub3(pts[t[2] as usize], pts[t[0] as usize]),
                    ))
                })
                .sum();
            Flat {
                corners,
                uv,
                tris,
                boundary,
                area3d,
            }
        })
        .collect();
    let mut report = UnwrapReport {
        charts: flat.len(),
        margin: margin as f64,
        ..Default::default()
    };
    let mut writes: Vec<(crate::handles::HalfEdgeId, [f32; 2])> = Vec::new();
    if !flat.is_empty() {
        let mut pcs: Vec<pack::PackChart> = flat
            .iter()
            .map(|c| pack::PackChart {
                uv: c.uv.clone(),
                tris: &c.tris,
                boundary: &c.boundary,
                area3d: c.area3d,
            })
            .collect();
        let out = pack::pack(
            &mut pcs,
            margin as f64,
            PackRotation::Arbitrary,
            pack::PackEffort::Fast,
        );
        report.margin = out.margin;
        if out.margin_reduced {
            report.warnings.push(format!(
                "margin {margin} is too wide for {} one-face charts; packed with margin {:.5} instead",
                flat.len(),
                out.margin
            ));
        }
        // A non-planar face laid flat can fold: count its flipped
        // triangles (the mesh's triangulation, as `measure` and `finish`
        // count them).
        let (mut tri, mut scratch) = (Vec::new(), Vec::new());
        for (c, puv) in flat.iter().zip(&out.uvs) {
            let Some(f) = c.corners.first().and_then(|&h| mesh.face(h)) else {
                continue;
            };
            tri.clear();
            mesh.triangulate_face_into(f, &mut tri, &mut scratch);
            // Through the stored f32 (v down) and back, as `finish` does,
            // so the count matches what `measure` reads.
            let at = |h: crate::handles::HalfEdgeId| -> V2 {
                let p = c
                    .corners
                    .iter()
                    .position(|&k| k == h)
                    .map(|i| puv[i])
                    .unwrap_or([0.0; 2]);
                [p[0] as f32 as f64, 1.0 - (1.0 - p[1]) as f32 as f64]
            };
            for t in &tri {
                let q = t.map(|h| v3(mesh.position(mesh.from_vertex(h))));
                let (e1, e2) = (sub3(q[1], q[0]), sub3(q[2], q[0]));
                let a3 = len3(cross3(e1, e2));
                let scale = dot3(e1, e1).max(dot3(e2, e2));
                if a3 > 2e-12 * scale && orient2(at(t[0]), at(t[1]), at(t[2])) < 0.0 {
                    report.flipped += 1;
                }
            }
        }
        if report.flipped > 0 {
            report
                .warnings
                .push(format!("{} triangles flipped", report.flipped));
        }
        for (c, puv) in flat.iter().zip(&out.uvs) {
            report.pack_efficiency += c
                .tris
                .iter()
                .map(|t| {
                    0.5 * orient2(puv[t[0] as usize], puv[t[1] as usize], puv[t[2] as usize]).abs()
                })
                .sum::<f64>();
            for (&h, p) in c.corners.iter().zip(puv) {
                writes.push((h, [p[0] as f32, (1.0 - p[1]) as f32]));
            }
        }
    }
    let data = mesh
        .add_attr(AttrDomain::Corner, &opts.layer, AttrKind::Vec2)
        .as_vec2_mut()
        .expect("Vec2 layer");
    for (h, p) in writes {
        data[h.index()] = p;
    }
    let padding_px = report.margin * opts.resolution as f64;
    Ok(LightmapReport {
        unwrap: report,
        padding_px,
    })
}

/// Writes non-overlapping lightmap UVs with padding into `opts.layer`. See
/// the module docs. The mesh is unchanged on error; other UV layers are
/// never touched.
pub fn lightmap_pack(mesh: &mut Mesh, opts: &LightmapOptions) -> Result<LightmapReport, UvError> {
    if !(16..=16384).contains(&opts.resolution) {
        return Err(UvError::InvalidOption(
            "resolution must be in 16 ..= 16384".into(),
        ));
    }
    if !(opts.padding_px.is_finite() && (0.0..=64.0).contains(&opts.padding_px)) {
        return Err(UvError::InvalidOption(
            "padding_px must be in 0 ..= 64".into(),
        ));
    }
    let margin = opts.padding_px / opts.resolution as f32;
    if margin > 0.2 {
        return Err(UvError::InvalidOption(format!(
            "padding_px {} at resolution {} is more than 20% of the map; use a higher resolution",
            opts.padding_px, opts.resolution
        )));
    }
    let (charts, seams): (ChartMode, Vec<EdgeId>) = match opts.islands {
        LightmapIslands::Auto => (ChartMode::Auto, Vec::new()),
        LightmapIslands::Seams => (ChartMode::Seams, Vec::new()),
        LightmapIslands::Faces => return faces_pack(mesh, opts, margin),
    };
    let u = UnwrapOptions {
        layer: opts.layer.clone(),
        charts,
        seams,
        flatten: Flatten::Isometric,
        margin,
        rotation: PackRotation::Arbitrary,
        quality: opts.quality,
        // A lightmap layer is generated, never hand-pinned.
        use_pins: false,
        ..Default::default()
    };
    let r = super::unwrap_as(mesh, &u, true)?;
    let padding_px = r.margin * opts.resolution as f64;
    Ok(LightmapReport {
        unwrap: r,
        padding_px,
    })
}
