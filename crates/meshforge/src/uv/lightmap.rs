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
    use crate::attr::{AttrData, AttrDomain, AttrKind};
    if opts.layer.is_empty() {
        return Err(UvError::InvalidOption("layer name is empty".into()));
    }
    if let Some(a) = mesh.attr(AttrDomain::Corner, &opts.layer) {
        if a.kind() != AttrKind::Vec2 {
            return Err(UvError::LayerKind(opts.layer.clone()));
        }
    }
    // Every live face laid flat, in `mesh.faces()` order, in flat arrays
    // (one chart per face, often tens of thousands: no allocation per
    // face): face `j`'s corner UVs are `uv[start[j]..start[j + 1]]`, in
    // `face_halfedges` order, triangulated as a fan from corner 0.
    let n_live = mesh.num_faces();
    let mut start: Vec<u32> = Vec::with_capacity(n_live + 1);
    let mut uv: Vec<V2> = Vec::new();
    let mut area3d: Vec<f64> = Vec::with_capacity(n_live);
    let mut pts: Vec<V3> = Vec::new();
    start.push(0);
    for f in mesh.faces() {
        pts.clear();
        pts.extend(
            mesh.face_halfedges(f)
                .map(|h| v3(mesh.position(mesh.from_vertex(h)))),
        );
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
        uv.extend(pts.iter().map(|p| {
            let d = sub3(*p, pts[0]);
            [dot3(d, x), dot3(d, y)]
        }));
        start.push(uv.len() as u32);
        let k = pts.len() as u32;
        area3d.push(
            (1..k.saturating_sub(1))
                .map(|i| {
                    let t = [0, i, i + 1];
                    0.5 * len3(cross3(
                        sub3(pts[t[1] as usize], pts[t[0] as usize]),
                        sub3(pts[t[2] as usize], pts[t[0] as usize]),
                    ))
                })
                .sum(),
        );
    }
    drop(pts);
    // The fan triangles of a k-gon are the first k - 2 of the largest
    // face's; its boundary (closing edge last) is shared per corner count.
    let max_k = start.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0);
    let fan: Vec<[u32; 3]> = (1..max_k.saturating_sub(1))
        .map(|i| [0, i, i + 1])
        .collect();
    let mut rings: Vec<(u32, Vec<[u32; 2]>)> = Vec::new();
    for w in start.windows(2) {
        let k = w[1] - w[0];
        if !rings.iter().any(|r| r.0 == k) {
            rings.push((k, (0..k).map(|i| [i, (i + 1) % k]).collect()));
        }
    }
    let shape = |k: u32| -> (&[[u32; 3]], &[[u32; 2]]) {
        let ring = &rings
            .iter()
            .find(|r| r.0 == k)
            .expect("every corner count")
            .1;
        (&fan[..k.saturating_sub(2) as usize], ring)
    };
    let mut report = UnwrapReport {
        charts: n_live,
        margin: margin as f64,
        ..Default::default()
    };
    if n_live > 0 {
        let mut pcs: Vec<pack::PackChart> = Vec::with_capacity(n_live);
        let mut rest: &mut [V2] = &mut uv;
        for (w, &a) in start.windows(2).zip(&area3d) {
            let k = w[1] - w[0];
            let (c, r) = std::mem::take(&mut rest).split_at_mut(k as usize);
            rest = r;
            let (tris, boundary) = shape(k);
            pcs.push(pack::PackChart {
                uv: c,
                tris,
                boundary,
                area3d: a,
            });
        }
        drop(area3d);
        let out = pack::pack(
            &mut pcs,
            margin as f64,
            PackRotation::Arbitrary,
            pack::PackEffort::Fast,
        );
        drop(pcs);
        report.margin = out.margin;
        if out.margin_reduced {
            report.warnings.push(format!(
                "margin {margin} is too wide for {} one-face charts; packed with margin {:.5} instead",
                n_live, out.margin
            ));
        }
        // A non-planar face laid flat can fold: count its flipped
        // triangles (the mesh's triangulation, as `measure` and `finish`
        // count them).
        let (mut tri, mut scratch, mut corners) = (Vec::new(), Vec::new(), Vec::new());
        for (f, w) in mesh.faces().zip(start.windows(2)) {
            let puv = &uv[w[0] as usize..w[1] as usize];
            corners.clear();
            corners.extend(mesh.face_halfedges(f));
            tri.clear();
            mesh.triangulate_face_into_at(f, &mesh.pos, &mut tri, &mut scratch);
            // Through the stored f32 (v down) and back, as `finish` does,
            // so the count matches what `measure` reads.
            let at = |h: crate::handles::HalfEdgeId| -> V2 {
                let p = corners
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
        for w in start.windows(2) {
            let puv = &uv[w[0] as usize..w[1] as usize];
            report.pack_efficiency += shape(w[1] - w[0])
                .0
                .iter()
                .map(|t| {
                    0.5 * orient2(puv[t[0] as usize], puv[t[1] as usize], puv[t[2] as usize]).abs()
                })
                .sum::<f64>();
        }
    }
    // The layer's values are moved out while the mesh is read (the layer
    // keeps its place among the corner layers).
    let slot = mesh.add_attr(AttrDomain::Corner, &opts.layer, AttrKind::Vec2);
    let AttrData::Vec2(mut data) = std::mem::replace(slot, AttrData::Vec2(Vec::new())) else {
        unreachable!("add_attr made a Vec2 layer")
    };
    for (f, w) in mesh.faces().zip(start.windows(2)) {
        let puv = &uv[w[0] as usize..w[1] as usize];
        for (h, p) in mesh.face_halfedges(f).zip(puv) {
            data[h.index()] = [p[0] as f32, (1.0 - p[1]) as f32];
        }
    }
    *mesh
        .attr_mut(AttrDomain::Corner, &opts.layer)
        .expect("added above") = AttrData::Vec2(data);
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
