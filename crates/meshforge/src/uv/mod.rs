//! UV unwrapping and packing.
//!
//! [`unwrap`] cuts a mesh into charts, flattens each chart and packs the
//! charts into the unit square, writing a corner UV layer (`uv0` by default,
//! glTF convention: v points down). Seams are simply corner values that
//! differ across an edge; glTF export splits vertices exactly there, so the
//! mesh topology is never changed.
//!
//! Pipeline:
//!
//! 1. **Seams**: mesh boundaries, the caller's seam edges and (optionally)
//!    the seams already present in the target layer are hard cuts.
//! 2. **Charts** ([`ChartMode`]): either automatic segmentation into
//!    quasi-developable charts (`segment.rs`, after D-Charts, Julius et al.
//!    2005) or the connected regions between the given seams.
//! 3. **Topology**: every chart is made a disk. A chart with several
//!    boundary loops (a ring around a boss, a tube) gets a shortest edge path
//!    cut between loops; a closed chart or one with handles is split in two.
//! 4. **Flattening** (`param.rs`): LSCM (Lévy et al. 2002), then optionally
//!    ARAP (Liu et al. 2008) with an inversion-free line search (Smith and
//!    Schaefer 2015). A chart whose result has a flipped triangle or a
//!    self-crossing boundary is split in two and retried, down to single
//!    faces, so the output has no flipped triangles.
//! 5. **Packing** (`pack.rs`): uniform texel density, rotation, skyline
//!    raster packing with a guaranteed margin. Project mode with many
//!    charts (128 or more) packs the charts' bounding rectangles with a
//!    continuous skyline instead (`boxpack.rs`): far cheaper, at the cost of
//!    the space small charts could nest into.
//!
//! [`metrics::measure`] reports stretch, angle distortion, flips, charts,
//! seam length and packing efficiency for any UV layer.

mod boxpack;
mod chart;
mod edit;
mod geom;
mod lightmap;
pub mod metrics;
mod pack;
mod param;
mod pinned;
mod project;
mod relax;
mod segment;
mod slim;
mod solve;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_seams;
mod texel;
mod udim;

pub use edit::{align, stitch, AlignAxis, AlignMode, AlignReport, StitchOptions, StitchReport};
pub use lightmap::{lightmap_pack, LightmapIslands, LightmapOptions, LightmapReport};
pub use metrics::{measure, UvMetrics};
pub use pack::PackRotation;
pub use relax::{relax, RelaxOptions, RelaxReport};
pub use texel::{set_texel_density, texel_density, texel_density_all, IslandDensity, TexelStats};
pub use udim::{pack_udim, udim_number, UdimAssign, UdimOptions, UdimReport};

use crate::attr::{AttrDomain, AttrKind};
use crate::handles::{EdgeId, FaceId};
use crate::mesh::Mesh;
use chart::{ChartMesh, Ctx};
use geom::{V2, V3};
use param::ParamOpts;
use std::fmt;

/// How charts are formed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChartMode {
    /// Automatic segmentation into quasi-developable charts; the seams in
    /// [`UnwrapOptions`] are respected as hard cuts.
    #[default]
    Auto,
    /// Only the given seams (plus mesh boundaries) cut. Charts that are not
    /// disks are still cut or split as needed.
    Seams,
    /// Fast planar projection: faces are grouped by normal direction
    /// (normals within about [`UnwrapOptions::angle_limit_deg`] of each
    /// other) and each chart is projected orthographically onto its plane.
    /// No solve; more stretch than `Auto` on curved surfaces. The seams in
    /// [`UnwrapOptions`] are respected; `flatten` is ignored.
    Project,
}

/// Speed/quality preset of [`unwrap`] (auto and seam charts; project mode
/// ignores it). Both presets try a regular partition on smooth, uncut
/// quad rings with triangle fans at both ends from 2048 faces. The
/// partition must pass the usual curvature and developable fit checks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UvQuality {
    /// The default: no worse than Blender's Smart UV Project on stretch
    /// (L2 and max), packing efficiency, flips and overlap on every input of
    /// `uv_quality` (see `bench-blender/README.md`) except one known case
    /// (`cylinder_256x96` packs below Smart UV), and fast. Auto charts
    /// are also cut at edges sharper than 60 degrees (box-like parts pack
    /// into near-rectangles), ARAP runs only on charts whose conformal (LSCM)
    /// map has a worst-triangle stretch above 1.3, meshes from 2048 faces
    /// segment on small patches of faces instead of single faces, and few
    /// charts are packed with a wider search on a smaller raster.
    #[default]
    Standard,
    /// Least stretch and fewest seams: face-level segmentation without the
    /// sharp-edge cuts and ARAP on every chart (up to
    /// [`UnwrapOptions::arap_iterations`]). Slower.
    High,
}

/// How each chart is flattened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Flatten {
    /// Least squares conformal maps only (lowest angle distortion).
    Conformal,
    /// LSCM followed by as-rigid-as-possible refinement (lowest stretch).
    #[default]
    Isometric,
}

/// Options for [`unwrap`].
#[derive(Clone, Debug, PartialEq)]
pub struct UnwrapOptions {
    /// Corner layer to write (`Vec2`; created or replaced). Default `uv0`.
    pub layer: String,
    /// Chart formation. Default [`ChartMode::Auto`].
    pub charts: ChartMode,
    /// Extra seam edges (always cut).
    pub seams: Vec<EdgeId>,
    /// Treat edges where `layer` already has different corner UVs as seams.
    pub keep_existing_seams: bool,
    /// Cut at the mesh's marked seams ([`Mesh::seam_edges`]). Default true.
    pub use_marked_seams: bool,
    /// Keep pinned UVs in place (see [`pin_layer`]): a chart with two or
    /// more distinct pinned UVs is flattened with them held (LSCM, then
    /// ARAP for [`Flatten::Isometric`]) as one piece, without the free
    /// flattening or its fold retries; a chart with one is fitted to its
    /// previous UVs (rotation and scale) and moved onto the pin. Pinned
    /// charts are not packed; the others are packed as usual. Default true.
    pub use_pins: bool,
    /// Auto charts: how far (degrees) face normals may stray from the
    /// chart's developable proxy cone, as an RMS angle. Smaller gives more,
    /// flatter charts. Default 12.
    pub max_deviation_deg: f32,
    /// Flattening method. Default [`Flatten::Isometric`].
    pub flatten: Flatten,
    /// Most ARAP iterations for [`Flatten::Isometric`]; a chart stops
    /// earlier once an iteration proposes moving no UV point by more than
    /// 0.1% of the chart's size. Default 12.
    pub arap_iterations: u32,
    /// Minimum gap between charts and to the atlas border, in UV units
    /// (0 ..= 0.2). Default 0.005.
    pub margin: f32,
    /// Rotation freedom when packing. Default [`PackRotation::Arbitrary`].
    pub rotation: PackRotation,
    /// Project charts: the largest angle (degrees) between the normals of
    /// two faces in one chart, about; every face is within about half of it
    /// of its chart's projection direction, so the worst stretch is about
    /// `1 / cos(angle_limit_deg / 2)`. Smaller gives more charts and less
    /// stretch. Range (0, 180]. Default 66.
    pub angle_limit_deg: f32,
    /// Project charts: how much face area (1) versus face count (0) decides
    /// the projection directions. Range 0 ..= 1. Default 0.
    pub area_weight: f32,
    /// Speed/quality preset. Default [`UvQuality::Standard`].
    pub quality: UvQuality,
}

impl Default for UnwrapOptions {
    fn default() -> Self {
        UnwrapOptions {
            layer: crate::attr::UV0.to_string(),
            charts: ChartMode::Auto,
            seams: Vec::new(),
            keep_existing_seams: false,
            use_marked_seams: true,
            use_pins: true,
            max_deviation_deg: 12.0,
            flatten: Flatten::Isometric,
            arap_iterations: 12,
            margin: 0.005,
            rotation: PackRotation::Arbitrary,
            angle_limit_deg: 66.0,
            area_weight: 0.0,
            quality: UvQuality::Standard,
        }
    }
}

/// What [`unwrap`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnwrapReport {
    /// Number of charts written.
    pub charts: usize,
    /// Interior edges that ended up as seams.
    pub seam_edges: usize,
    /// Charts split because they were not disks or did not flatten cleanly.
    pub splits: usize,
    /// Edge paths cut to turn ring-shaped charts into disks.
    pub topology_cuts: usize,
    /// Triangles left flipped (always 0 unless a single face cannot be
    /// flattened without folding, e.g. a self-intersecting polygon).
    pub flipped: usize,
    /// Total UV area / unit square area.
    pub pack_efficiency: f64,
    /// Charts held by pinned UVs (left where the pins put them, not packed).
    pub pinned_charts: usize,
    /// The gap the packed charts keep between each other and to the border,
    /// in UV units: the requested margin, or less if it could not be kept
    /// (then a warning says so).
    pub margin: f64,
    /// Non-fatal notes.
    pub warnings: Vec<String>,
}

/// Why [`unwrap`] failed. The mesh is unchanged on error.
#[derive(Clone, Debug, PartialEq)]
pub enum UvError {
    /// An option is out of range.
    InvalidOption(String),
    /// A seam edge is not a live edge.
    BadSeam(u32),
    /// The target layer exists with a kind other than `Vec2` and
    /// `keep_existing_seams` was asked for.
    LayerKind(String),
    /// The UV layer an operation reads does not exist.
    MissingLayer(String),
    /// The UV layer an operation reads holds NaN or infinite UVs on live
    /// faces (e.g. from an imported file).
    NonFinite(String),
}

impl fmt::Display for UvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UvError::InvalidOption(s) => write!(f, "invalid option: {s}"),
            UvError::BadSeam(e) => write!(f, "seam edge {e} is not a live edge"),
            UvError::LayerKind(l) => write!(f, "layer {l} is not a Vec2 corner layer"),
            UvError::MissingLayer(l) => write!(f, "the mesh has no UV layer {l}"),
            UvError::NonFinite(l) => write!(
                f,
                "UV layer {l} holds NaN or infinite UVs; re-unwrap it (uv_unwrap) first"
            ),
        }
    }
}

impl std::error::Error for UvError {}

/// `Err(NonFinite)` if a live face's corner of `uv` (layer `layer`) is NaN
/// or infinite.
pub(crate) fn check_finite(mesh: &Mesh, layer: &str, uv: &[[f32; 2]]) -> Result<(), UvError> {
    let bad = mesh
        .faces()
        .flat_map(|f| mesh.face_halfedges(f))
        .any(|h| !(uv[h.index()][0].is_finite() && uv[h.index()][1].is_finite()));
    if bad {
        Err(UvError::NonFinite(layer.into()))
    } else {
        Ok(())
    }
}

/// `!(x > 0)`, true for NaN too (for option checks).
#[cfg(feature = "command")]
pub(crate) fn not_positive(x: f64) -> bool {
    geom::not_gt(x, 0.0)
}

/// Name of the corner layer holding the pins of UV layer `layer`
/// (`uv0` -> `uv0_pin`): an `I32` corner layer, non-zero = pinned. A pin
/// holds that face corner's UV through [`unwrap`] and [`relax`]. Ops carry
/// it like any `I32` corner layer (subdivision copies the parent corner).
pub fn pin_layer(layer: &str) -> String {
    format!("{layer}_pin")
}

/// Number of pinned corners of UV layer `layer` (live faces only).
pub fn num_pinned(mesh: &Mesh, layer: &str) -> usize {
    let Some(p) = mesh
        .attr(AttrDomain::Corner, &pin_layer(layer))
        .and_then(|a| a.as_i32())
    else {
        return 0;
    };
    mesh.faces()
        .flat_map(|f| mesh.face_halfedges(f))
        .filter(|h| p[h.index()] != 0)
        .count()
}

/// Pins (`pin = true`) or unpins the face corners `corners` (half-edges
/// with a face) of UV layer `layer`, creating the pin layer when needed and
/// removing it once nothing is pinned. Returns how many corners changed.
pub fn set_pins(
    mesh: &mut Mesh,
    layer: &str,
    corners: &[crate::handles::HalfEdgeId],
    pin: bool,
) -> usize {
    let name = pin_layer(layer);
    let exists = matches!(
        mesh.attr(AttrDomain::Corner, &name).map(|a| a.kind()),
        Some(AttrKind::I32)
    );
    if !pin && !exists {
        return 0;
    }
    let data = mesh
        .add_attr(AttrDomain::Corner, &name, AttrKind::I32)
        .as_i32_mut()
        .expect("I32 layer");
    let v = i32::from(pin);
    let mut changed = 0;
    for h in corners {
        let x = &mut data[h.index()];
        if (*x != 0) != pin {
            *x = v;
            changed += 1;
        }
    }
    if !pin && num_pinned(mesh, layer) == 0 {
        mesh.remove_attr(AttrDomain::Corner, &name);
    }
    changed
}

/// Edges where the corner layer `layer` has different values on the two
/// sides (at either end point). Empty if the layer is missing or not `Vec2`.
pub fn seams_from_layer(mesh: &Mesh, layer: &str) -> Vec<EdgeId> {
    let Some(uv) = mesh
        .attr(AttrDomain::Corner, layer)
        .and_then(|a| a.as_vec2())
    else {
        return Vec::new();
    };
    let same = |a: usize, b: usize| {
        uv[a][0].to_bits() == uv[b][0].to_bits() && uv[a][1].to_bits() == uv[b][1].to_bits()
    };
    mesh.edges()
        .filter(|&e| {
            let h = e.halfedge(0);
            let t = h.twin();
            #[allow(clippy::nonminimal_bool)] // older clippy (1.95) flags this
            let keep = !mesh.is_boundary_edge(e)
                && !(same(h.index(), mesh.next(t).index())
                    && same(mesh.next(h).index(), t.index()));
            keep
        })
        .collect()
}

/// Unwraps `mesh` into the corner layer `opts.layer`. See the module docs.
pub fn unwrap(mesh: &mut Mesh, opts: &UnwrapOptions) -> Result<UnwrapReport, UvError> {
    unwrap_as(mesh, opts, false)
}

/// [`unwrap`]; `lightmap`: many automatic charts use the fast raster
/// packer (see [`AUTO_FAST_MIN_CHARTS`]; only `lightmap_pack` asks).
pub(crate) fn unwrap_as(
    mesh: &mut Mesh,
    opts: &UnwrapOptions,
    lightmap: bool,
) -> Result<UnwrapReport, UvError> {
    if !(opts.margin.is_finite() && (0.0..=0.2).contains(&opts.margin)) {
        return Err(UvError::InvalidOption("margin must be in 0 ..= 0.2".into()));
    }
    if !(opts.max_deviation_deg.is_finite()
        && opts.max_deviation_deg > 0.0
        && opts.max_deviation_deg <= 90.0)
    {
        return Err(UvError::InvalidOption(
            "max_deviation_deg must be in (0, 90]".into(),
        ));
    }
    if !(opts.angle_limit_deg.is_finite()
        && opts.angle_limit_deg > 0.0
        && opts.angle_limit_deg <= 180.0)
    {
        return Err(UvError::InvalidOption(
            "angle_limit_deg must be in (0, 180]".into(),
        ));
    }
    if !(opts.area_weight.is_finite() && (0.0..=1.0).contains(&opts.area_weight)) {
        return Err(UvError::InvalidOption(
            "area_weight must be in 0 ..= 1".into(),
        ));
    }
    if opts.layer.is_empty() {
        return Err(UvError::InvalidOption("layer name is empty".into()));
    }
    for e in &opts.seams {
        if !mesh.is_edge_alive(*e) {
            return Err(UvError::BadSeam(e.raw()));
        }
    }
    let existing = if opts.keep_existing_seams {
        match mesh.attr(AttrDomain::Corner, &opts.layer) {
            Some(a) if a.kind() != AttrKind::Vec2 => {
                return Err(UvError::LayerKind(opts.layer.clone()))
            }
            _ => seams_from_layer(mesh, &opts.layer),
        }
    } else {
        Vec::new()
    };

    let (uv_out, report) = {
        let m: &Mesh = mesh;
        let marked = if opts.use_marked_seams {
            m.seam_edges()
        } else {
            Vec::new()
        };
        let mut extra = existing;
        extra.extend(marked);
        compute(m, opts, &extra, lightmap)
    };
    let layer = mesh.add_attr(AttrDomain::Corner, &opts.layer, AttrKind::Vec2);
    let data = layer.as_vec2_mut().expect("Vec2 layer");
    for (h, uv) in uv_out {
        data[h as usize] = uv;
    }
    Ok(report)
}

fn compute(
    mesh: &Mesh,
    opts: &UnwrapOptions,
    existing: &[EdgeId],
    lightmap: bool,
) -> (Vec<(u32, [f32; 2])>, UnwrapReport) {
    let mut report = UnwrapReport::default();
    let mut ctx = Ctx::new(mesh);
    for e in opts.seams.iter().chain(existing) {
        ctx.cut[e.index()] = true;
    }
    if opts.charts == ChartMode::Auto && opts.quality == UvQuality::Standard {
        cut_sharp_edges(mesh, &mut ctx);
    }
    let mut done = match opts.charts {
        ChartMode::Project => project_and_split(&mut ctx, opts, &mut report),
        ChartMode::Auto | ChartMode::Seams => flatten_charts(&mut ctx, opts, &mut report),
    };
    let (fixed, torn) = if opts.use_pins {
        (
            {
                let (fixed, warnings) = apply_pins(mesh, &mut done, opts);
                report.warnings.extend(warnings);
                fixed
            },
            pin_conflicts(mesh, &done, opts),
        )
    } else {
        (vec![false; done.len()], 0)
    };
    let (mut out, mut report) = finish(mesh, &ctx, done, fixed, opts, report, lightmap);
    if opts.use_pins {
        // Pinned corners keep their stored values bit for bit (the solver's
        // v-up round trip `1 - (1 - v)` is not exact below about 2^-29),
        // and each keeps its own value where pins disagree inside a chart.
        if let (Some(pins), Some(old)) = (
            mesh.attr(AttrDomain::Corner, &pin_layer(&opts.layer))
                .and_then(|a| a.as_i32()),
            mesh.attr(AttrDomain::Corner, &opts.layer)
                .and_then(|a| a.as_vec2()),
        ) {
            for (h, p) in out.iter_mut() {
                if pins[*h as usize] != 0 {
                    *p = old[*h as usize];
                }
            }
        }
        if torn > 0 {
            report.warnings.push(format!(
                "{torn} vertices have pinned corners with different UVs inside one chart (an old UV seam that is not a seam now); each corner keeps its own UV, so the chart is torn there: mark a seam along it (mark_seam from_uv) or unpin one side"
            ));
        }
    }
    (out, report)
}

/// Wedges (UV points of a chart) whose pinned corners carry different
/// stored UVs.
fn pin_conflicts(mesh: &Mesh, done: &[(ChartMesh, Vec<V2>)], opts: &UnwrapOptions) -> usize {
    let (Some(pins), Some(old)) = (
        mesh.attr(AttrDomain::Corner, &pin_layer(&opts.layer))
            .and_then(|a| a.as_i32()),
        mesh.attr(AttrDomain::Corner, &opts.layer)
            .and_then(|a| a.as_vec2()),
    ) else {
        return 0;
    };
    let mut n = 0;
    for (cm, _) in done {
        let mut first: Vec<Option<[u32; 2]>> = vec![None; cm.pos.len()];
        let mut bad = vec![false; cm.pos.len()];
        for &(h, w) in &cm.corners {
            if pins[h as usize] == 0 {
                continue;
            }
            let k = old[h as usize].map(f32::to_bits);
            match first[w as usize] {
                None => first[w as usize] = Some(k),
                Some(f) if f != k => bad[w as usize] = true,
                _ => {}
            }
        }
        n += bad.iter().filter(|&&b| b).count();
    }
    n
}

/// Pinned corners of `opts.layer`: re-flattens or moves every chart that
/// holds one (see [`UnwrapOptions::use_pins`]). Returns which charts are
/// pinned (they keep their UVs; the packer leaves them out).
fn apply_pins(
    mesh: &Mesh,
    done: &mut [(ChartMesh, Vec<V2>)],
    opts: &UnwrapOptions,
) -> (Vec<bool>, Vec<String>) {
    let pins = mesh
        .attr(AttrDomain::Corner, &pin_layer(&opts.layer))
        .and_then(|a| a.as_i32());
    let old = mesh
        .attr(AttrDomain::Corner, &opts.layer)
        .and_then(|a| a.as_vec2());
    let (Some(pins), Some(old)) = (pins, old) else {
        return (vec![false; done.len()], Vec::new());
    };
    // Stored v points down; the solver works with v up.
    let st = |h: u32| -> V2 {
        let p = old[h as usize];
        [p[0] as f64, 1.0 - p[1] as f64]
    };
    let arap = opts.flatten == Flatten::Isometric && opts.arap_iterations > 0;
    let res = par_map_mut(done, |(cm, uv)| {
        let (mut target, distinct) = pin_targets(cm, pins, old);
        if distinct == 0 {
            return (false, None);
        }
        // The chart's previous UVs; a mirrored layout (clockwise, v up) is
        // solved mirrored (u negated) and mirrored back: a conformal or
        // similarity map cannot reflect.
        let mut prev: Vec<Option<V2>> = vec![None; cm.pos.len()];
        for &(h, w) in &cm.corners {
            prev[w as usize].get_or_insert_with(|| st(h));
        }
        let mut prev: Vec<V2> = prev.into_iter().map(|p| p.unwrap_or([0.0; 2])).collect();
        let signed: f64 = cm
            .tris
            .iter()
            .map(|t| {
                geom::orient2(
                    prev[t[0] as usize],
                    prev[t[1] as usize],
                    prev[t[2] as usize],
                )
            })
            .sum();
        let mirrored = signed < 0.0;
        if mirrored {
            for p in prev.iter_mut() {
                p[0] = -p[0];
            }
            for t in target.iter_mut().flatten() {
                t[0] = -t[0];
            }
        }
        let unmirror = |uv: &mut Vec<V2>| {
            if mirrored {
                for p in uv.iter_mut() {
                    p[0] = -p[0];
                }
            }
        };
        match distinct {
            1 => {
                // Rotation and scale from the chart's previous UVs, then
                // onto the pin.
                if let Some(f) = pinned::similarity_fit(uv, &prev) {
                    for p in uv.iter_mut() {
                        *p = f(*p);
                    }
                }
                let (w, t) = target
                    .iter()
                    .enumerate()
                    .find_map(|(w, t)| t.map(|t| (w, t)))
                    .expect("one pin");
                let d = geom::sub2(t, uv[w]);
                for p in uv.iter_mut() {
                    p[0] += d[0];
                    p[1] += d[1];
                }
                for (p, t) in uv.iter_mut().zip(&target) {
                    if let Some(t) = t {
                        *p = *t;
                    }
                }
                unmirror(uv);
                (true, None)
            }
            _ => {
                let frames = pinned::frames(cm);
                let Ok(mut out) = pinned::lscm_pinned(cm, &frames, &target) else {
                    // The solve failed: fit the free layout to the pins
                    // (least squares, rotation and scale) and snap them.
                    // `flatten_charts` skips the free solve of charts with
                    // two or more pins: make it now (its LSCM even where it
                    // folds; the pins decide the shape anyway).
                    if uv.is_empty() {
                        *uv = param::lscm_unchecked(cm);
                    }
                    let warning = format!(
                        "the pinned solve failed on a chart of {} faces (face {}): its free layout was fitted to the pins instead",
                        cm.faces.len(),
                        cm.faces.first().map_or(0, |f| f.raw())
                    );
                    let (from, to): (Vec<V2>, Vec<V2>) = target
                        .iter()
                        .enumerate()
                        .filter_map(|(w, t)| t.map(|t| (uv[w], t)))
                        .unzip();
                    if let Some(f) = pinned::similarity_fit(&from, &to) {
                        for p in uv.iter_mut() {
                            *p = f(*p);
                        }
                    }
                    for (p, t) in uv.iter_mut().zip(&target) {
                        if let Some(t) = t {
                            *p = *t;
                        }
                    }
                    unmirror(uv);
                    return (true, Some(warning));
                };
                if arap {
                    let (_, auv, a3) = pinned::areas(cm, &frames, &out);
                    if auv > 0.0 && a3 > 0.0 {
                        let fixed: Vec<bool> = target.iter().map(|t| t.is_some()).collect();
                        let guard: Vec<bool> = cm
                            .tris
                            .iter()
                            .map(|t| {
                                geom::orient2(
                                    out[t[0] as usize],
                                    out[t[1] as usize],
                                    out[t[2] as usize],
                                ) > 0.0
                            })
                            .collect();
                        let mut refined = out.clone();
                        let scale = (auv / a3).sqrt();
                        if pinned::arap_pinned(
                            cm,
                            &frames,
                            scale,
                            &fixed,
                            &guard,
                            &mut refined,
                            opts.arap_iterations,
                        )
                        .is_ok()
                        {
                            out = refined;
                        }
                    }
                }
                unmirror(&mut out);
                *uv = out;
                (true, None)
            }
        }
    });
    let mut warnings = Vec::new();
    let fixed = res
        .into_iter()
        .map(|(f, w)| {
            warnings.extend(w);
            f
        })
        .collect();
    (fixed, warnings)
}

/// The pinned target of each wedge of `cm` (its first pinned corner's
/// stored UV, v up) and how many distinct targets there are (0, 1, or 2
/// for two or more).
fn pin_targets(cm: &ChartMesh, pins: &[i32], old: &[[f32; 2]]) -> (Vec<Option<V2>>, usize) {
    let mut target: Vec<Option<V2>> = vec![None; cm.pos.len()];
    let mut distinct: Vec<[u64; 2]> = Vec::new();
    for &(h, w) in &cm.corners {
        if pins[h as usize] != 0 && target[w as usize].is_none() {
            let p = old[h as usize];
            // Stored v points down; the solver works with v up.
            let p = [p[0] as f64, 1.0 - p[1] as f64];
            target[w as usize] = Some(p);
            let key = [p[0].to_bits(), p[1].to_bits()];
            if distinct.len() < 2 && !distinct.contains(&key) {
                distinct.push(key);
            }
        }
    }
    (target, distinct.len())
}

/// Project mode: group faces by normal, project each chart, bisect folds.
fn project_and_split(
    ctx: &mut Ctx,
    opts: &UnwrapOptions,
    report: &mut UnwrapReport,
) -> Vec<(ChartMesh, Vec<V2>)> {
    let nm = project::Normals::new(ctx);
    let charts = project::project_charts(
        ctx,
        &nm,
        opts.angle_limit_deg as f64,
        opts.area_weight as f64,
    );
    // Faces tilted further than this from their chart's direction are
    // peeled off into their own charts (bounds the worst stretch).
    let cap = (0.5 * opts.angle_limit_deg as f64 * 1.35).min(85.0);
    let cos_cap = libm::cos(cap.to_radians());
    let mut pending: Vec<(Vec<FaceId>, V3)> = charts;
    let mut done: Vec<(ChartMesh, Vec<V2>)> = Vec::with_capacity(pending.len());
    while !pending.is_empty() {
        // Directions (parallel), then peel steep faces (sequential: labels).
        let batch = std::mem::take(&mut pending);
        let dirs: Vec<V3> = par_map(&batch, |(faces, cluster)| {
            project::chart_direction(faces, &nm, *cluster)
        });
        let mut keep: Vec<(Vec<FaceId>, V3)> = Vec::with_capacity(batch.len());
        for ((faces, _), d) in batch.into_iter().zip(dirs) {
            match project::peel_steep(ctx, &faces, &nm, d, cos_cap) {
                Some(pieces) => {
                    report.splits += 1;
                    pending.extend(pieces.into_iter().map(|p| (p, d)));
                }
                None => keep.push((faces, d)),
            }
        }
        // Build and project (parallel).
        let c: &Ctx = ctx;
        let results: Vec<(ChartMesh, V3, Option<Vec<V2>>)> = par_map_owned(keep, |(faces, d)| {
            let cm = c.build_scratch(faces);
            let uv = project::project(&cm, d);
            (cm, d, uv)
        });
        ctx.free_scratch();
        for (cm, d, r) in results {
            match r {
                Some(uv) => done.push((cm, uv)),
                None => match ctx.bisect(&cm.faces) {
                    Some(pieces) => {
                        report.splits += 1;
                        pending.extend(pieces.into_iter().map(|p| (p, d)));
                    }
                    None => {
                        let n = nm.face[cm.faces[0].index()];
                        let uv = project::single_face(&cm, n).unwrap_or_else(|| {
                            report.warnings.push(format!(
                                "face {} could not be flattened without folds",
                                cm.faces[0].raw()
                            ));
                            vec![[0.0, 0.0]; cm.pos.len()]
                        });
                        done.push((cm, uv));
                    }
                },
            }
        }
    }
    done
}

/// Auto and seam modes: charts, disk topology, LSCM/ARAP, split failures.
fn flatten_charts(
    ctx: &mut Ctx,
    opts: &UnwrapOptions,
    report: &mut UnwrapReport,
) -> Vec<(ChartMesh, Vec<V2>)> {
    let charts = match opts.charts {
        ChartMode::Auto => {
            let g = segment::face_geometry(ctx);
            let tol = libm::sin((opts.max_deviation_deg as f64).to_radians());
            segment::auto_charts(ctx, &g, tol, opts.quality == UvQuality::Standard)
        }
        _ => segment::seam_charts(ctx),
    };
    let popts = ParamOpts {
        arap_iterations: if opts.flatten == Flatten::Isometric {
            opts.arap_iterations
        } else {
            0
        },
        // Standard quality: ARAP only where the conformal map stretches.
        arap_above: (opts.quality == UvQuality::Standard).then_some(ARAP_ABOVE),
        // Seam charts (an artist's seams, often long and spiky): ARAP leaves
        // the tips strongly compressed; SLIM spreads it out (the
        // `uv_seams_min_stretch` row's worst triangle).
        // Standard quality only: `high` keeps its layouts.
        slim_above: (opts.charts == ChartMode::Seams && opts.quality == UvQuality::Standard)
            .then_some(SLIM_ABOVE),
    };

    // Pinned corners (see `apply_pins`), when they are used.
    let mesh = ctx.mesh;
    let pin_src = opts
        .use_pins
        .then(|| {
            let pins = mesh
                .attr(AttrDomain::Corner, &pin_layer(&opts.layer))
                .and_then(|a| a.as_i32())?;
            let old = mesh
                .attr(AttrDomain::Corner, &opts.layer)
                .and_then(|a| a.as_vec2())?;
            Some((pins, old))
        })
        .flatten();
    let mut pending: Vec<Vec<FaceId>> = charts;
    let mut done: Vec<(ChartMesh, Vec<V2>)> = Vec::new();
    while !pending.is_empty() {
        // Topology: make every pending chart a disk (sequential; edits ctx).
        // Charts are disjoint and a cut or split only changes its own
        // chart, so the pending charts are built up front in parallel; the
        // pieces of splits are built as they come (processed first, as a
        // stack, the same order as building everything in turn).
        let mut ready: Vec<ChartMesh> = Vec::new();
        let c: &Ctx = ctx;
        let mut built: Vec<ChartMesh> =
            par_map_owned(std::mem::take(&mut pending), |faces| c.build_scratch(faces));
        let mut queue: Vec<Vec<FaceId>> = Vec::new();
        loop {
            let mut cm = match queue.pop() {
                Some(faces) => ctx.build(faces),
                None => match built.pop() {
                    Some(cm) => cm,
                    None => break,
                },
            };
            let mut guard = 0;
            while cm.loops.len() >= 2 && !cm.nonmanifold && guard < 64 {
                if !ctx.cut_between_loops(&cm) {
                    break;
                }
                report.topology_cuts += 1;
                guard += 1;
                let faces = std::mem::take(&mut cm.faces);
                cm = ctx.build(faces);
            }
            if cm.is_disk() || cm.faces.len() == 1 {
                ready.push(cm.without_topology());
            } else {
                match ctx.bisect(&cm.faces) {
                    Some(pieces) => {
                        report.splits += 1;
                        queue.extend(pieces);
                    }
                    None => ready.push(cm.without_topology()),
                }
            }
        }
        ctx.free_scratch();
        // Flatten (parallel with rayon), each chart with its own retries:
        // a chart that does not flatten cleanly is bisected and its pieces
        // flattened in the same task (pieces are built without labels, see
        // `Ctx::build_piece`), so the retries of one chart run alongside the
        // other charts instead of in global rounds. A piece that needs a
        // topology cut goes back to `pending` (cuts edit the shared `Ctx`).
        // Largest charts first, one task each, so the biggest chart does not
        // start last on a busy thread; results go back in chart order.
        let mut by_size: Vec<usize> = (0..ready.len()).collect();
        by_size.sort_by_key(|&i| (std::cmp::Reverse(ready[i].tris.len()), i));
        let c: &Ctx = ctx;
        // Congruent sectors need only one free solve. Never share a
        // pinned layout or the results of a split.
        let mut copies = Vec::new();
        if ctx.ring_charts && pin_src.is_none() && report.splits == 0 {
            let mut originals = Vec::new();
            by_size.retain(|&i| {
                if let Some(&j) = originals
                    .iter()
                    .find(|&&j| same_sector(&ready[i], &ready[j]))
                {
                    copies.push((i, j));
                    false
                } else {
                    originals.push(i);
                    true
                }
            });
        }
        let solved = par_map_each(&by_size, |&i| match pin_src {
            // Two or more pins: `apply_pins` solves the whole chart with
            // the pins held, so its free layout (and any bisection of it)
            // would be thrown away.
            Some((pins, old)) if pin_targets(&ready[i], pins, old).1 >= 2 => {
                Solved::Whole(Vec::new())
            }
            _ => solve_chart(c, &ready[i], &popts),
        });
        let mut slots: Vec<Option<Solved>> = (0..ready.len()).map(|_| None).collect();
        for (&i, r) in by_size.iter().zip(solved) {
            slots[i] = Some(r);
        }
        for (i, j) in copies {
            // Different diagonals can invert on a concave UV quad. The
            // boundary is identical, but check every destination triangle.
            slots[i] = Some(match &slots[j] {
                Some(Solved::Whole(uv))
                    if ready[i].tris.iter().all(|t| {
                        let [a, b, c] = t.map(|k| uv[k as usize]);
                        geom::orient2(a, b, c) > 0.0
                    }) =>
                {
                    Solved::Whole(uv.clone())
                }
                _ => solve_chart(c, &ready[i], &popts),
            });
        }
        for (cm, r) in ready.into_iter().zip(slots) {
            match r.expect("every chart solved") {
                Solved::Whole(uv) => done.push((cm, uv)),
                Solved::Single(uv, w) => {
                    report.warnings.push(w);
                    done.push((cm, uv));
                }
                Solved::Split(t) => {
                    // Labels in the order the pieces were made (a piece's
                    // own pieces relabel it).
                    ctx.label_pieces(&t.made);
                    report.splits += t.splits;
                    done.extend(t.done);
                    pending.extend(t.deferred);
                    report.warnings.extend(t.warnings);
                }
            }
        }
    }
    done
}

/// Same ordered wedges and intrinsic geometry to f32 rounding. On a
/// revolved profile, rotating a quad can change which of two equal
/// diagonals rounds shorter. Check edge lengths on both triangulations.
fn same_sector(a: &ChartMesh, b: &ChartMesh) -> bool {
    if a.pos.len() != b.pos.len()
        || a.tris.len() != b.tris.len()
        || a.boundary != b.boundary
        || !a
            .corners
            .iter()
            .map(|x| x.1)
            .eq(b.corners.iter().map(|x| x.1))
    {
        return false;
    }
    let matches = |t: &[u32; 3]| {
        (0..3).all(|k| {
            let (i, j) = (t[k] as usize, t[(k + 1) % 3] as usize);
            let squared = |cm: &ChartMesh| {
                let d = geom::sub3(cm.pos[i], cm.pos[j]);
                geom::dot3(d, d)
            };
            let (x, y) = (squared(a), squared(b));
            x > 0.0 && (x - y).abs() <= 1e-5 * x
        })
    };
    a.tris.iter().all(matches) && (a.tris == b.tris || b.tris.iter().all(matches))
}

/// One chart's flattening: the whole chart, or its pieces after bisection.
enum Solved {
    Whole(Vec<V2>),
    /// A single face that cannot be flattened cleanly, and the warning.
    Single(Vec<V2>, String),
    Split(Pieces),
}

/// The pieces of a chart that did not flatten cleanly.
#[derive(Default)]
struct Pieces {
    /// Every piece made, in order (each gets a fresh label).
    made: Vec<Vec<FaceId>>,
    splits: usize,
    done: Vec<(ChartMesh, Vec<V2>)>,
    /// Pieces that need a topology cut (back to the global loop).
    deferred: Vec<Vec<FaceId>>,
    warnings: Vec<String>,
}

impl Pieces {
    /// One bisection into `ps`, nothing solved yet.
    fn split_into(ps: &[Vec<FaceId>]) -> Self {
        Pieces {
            made: ps.to_vec(),
            splits: 1,
            ..Default::default()
        }
    }
    fn absorb(&mut self, sub: Pieces) {
        self.made.extend(sub.made);
        self.splits += sub.splits;
        self.done.extend(sub.done);
        self.deferred.extend(sub.deferred);
        self.warnings.extend(sub.warnings);
    }
}

/// What one piece of a bisection turned into.
enum Step {
    /// Solved (flattened, deferred for a cut, or the single-face fallback).
    Leaf(Pieces),
    /// Bisected again into these pieces.
    Split(Vec<Vec<FaceId>>),
}

/// Bisection levels run as nested parallel tasks; deeper levels of the
/// same chart run on a worklist instead, so a badly unbalanced bisection
/// cannot overflow the stack (wasm builds without rayon have a 1 MiB main
/// stack). 64 levels already give far more tasks than threads.
const MAX_NESTED_SPLITS: usize = 64;

/// Flattens `cm`; on failure bisects it and flattens the pieces (the same
/// steps as the global loop: pieces that are not disks are bisected again,
/// or deferred when they need a cut; a single face that cannot be flattened
/// keeps its LSCM layout with a warning). The pieces of each bisection run
/// in parallel; their results are joined in piece order, so the outcome
/// does not depend on the thread count.
fn solve_chart(ctx: &Ctx, cm: &ChartMesh, popts: &ParamOpts) -> Solved {
    match param::parameterize(cm, popts) {
        Ok(uv) => Solved::Whole(uv),
        Err(_) => match ctx.bisect_pieces(&cm.faces) {
            Some(ps) => Solved::Split(solve_pieces(ps, 0, MAX_NESTED_SPLITS, &|faces| {
                piece_step(ctx, faces, popts)
            })),
            None => {
                let (uv, w) = flatten_single_face(cm);
                Solved::Single(uv, w)
            }
        },
    }
}

/// The pieces of one bisection at nesting `depth`, each solved (and split
/// further) in parallel and joined in piece order; from `limit` levels on,
/// [`solve_pieces_flat`] (the same result, sequential, no recursion).
fn solve_pieces<F>(ps: Vec<Vec<FaceId>>, depth: usize, limit: usize, step: &F) -> Pieces
where
    F: Fn(Vec<FaceId>) -> Step + Sync + Send,
{
    if depth >= limit {
        return solve_pieces_flat(ps, step);
    }
    let mut t = Pieces::split_into(&ps);
    for sub in par_map_owned(ps, |faces| match step(faces) {
        Step::Leaf(p) => p,
        Step::Split(qs) => solve_pieces(qs, depth + 1, limit, step),
    }) {
        t.absorb(sub);
    }
    t
}

/// [`solve_pieces`] on a worklist: depth first, in piece order, so `made`
/// (each bisection's pieces, then its pieces' own) and the solved pieces
/// come out in the same order as the nested version.
fn solve_pieces_flat<F>(ps: Vec<Vec<FaceId>>, step: &F) -> Pieces
where
    F: Fn(Vec<FaceId>) -> Step,
{
    let mut t = Pieces::split_into(&ps);
    let mut stack: Vec<Vec<FaceId>> = ps.into_iter().rev().collect();
    while let Some(faces) = stack.pop() {
        match step(faces) {
            Step::Leaf(p) => t.absorb(p),
            Step::Split(qs) => {
                t.splits += 1;
                t.made.extend(qs.iter().cloned());
                stack.extend(qs.into_iter().rev());
            }
        }
    }
    t
}

/// One piece of a bisection: built, then deferred (needs a cut), flattened,
/// bisected again, or laid out by the single-face fallback.
fn piece_step(ctx: &Ctx, faces: Vec<FaceId>, popts: &ParamOpts) -> Step {
    let mut t = Pieces::default();
    let cm = ctx.build_piece(faces);
    if cm.loops.len() >= 2 && !cm.nonmanifold {
        t.deferred.push(cm.faces);
        return Step::Leaf(t);
    }
    if !(cm.is_disk() || cm.faces.len() == 1) {
        if let Some(ps) = ctx.bisect_pieces(&cm.faces) {
            return Step::Split(ps);
        }
    }
    let cm = cm.without_topology();
    match param::parameterize(&cm, popts) {
        Ok(uv) => t.done.push((cm, uv)),
        Err(_) => match ctx.bisect_pieces(&cm.faces) {
            Some(ps) => return Step::Split(ps),
            None => {
                let (uv, w) = flatten_single_face(&cm);
                t.warnings.push(w);
                t.done.push((cm, uv));
            }
        },
    }
    Step::Leaf(t)
}

/// A single face that cannot be flattened cleanly: its LSCM layout without
/// refinement, kept even where it folds (a planar projection if the solve
/// itself fails), and the warning.
fn flatten_single_face(cm: &ChartMesh) -> (Vec<V2>, String) {
    let uv = param::lscm_unchecked(cm);
    (
        uv,
        format!(
            "face {} could not be flattened without folds",
            cm.faces[0].raw()
        ),
    )
}

/// [`UvQuality::Standard`]: ARAP runs only on charts whose LSCM map has a
/// normalised worst-triangle (`L∞`) stretch above this. Chosen on the
/// `uv_quality` inputs (base and `--set big`): the smallest number of ARAP
/// runs that keeps every input no worse than Blender's Smart UV Project
/// (1.1 and 1.2 also pass but run ARAP on more charts; LSCM alone does not:
/// body_game max stretch 1.88 vs 1.69).
const ARAP_ABOVE: f64 = 1.3;
/// Lightmap automatic charts (Standard quality) from this many on use the
/// fast raster packer (a lightmap of a many-part model: 1449 charts, pack
/// 50.6% instead of 54.8%; Blender's Lightmap Pack 40.1%).
const AUTO_FAST_MIN_CHARTS: usize = 512;

/// Seam charts: SLIM refines a chart whose ARAP layout still has a
/// normalised worst-triangle stretch above this.
const SLIM_ABOVE: f64 = 2.0;

/// Cuts every interior edge whose two faces' normals differ by more than
/// 60 degrees ([`UvQuality::Standard`] auto charts). Developable segmentation
/// would otherwise keep straight folds inside a chart, and the unfolded box
/// nets pack poorly (`mechanical`: 69% vs Blender's 77%; 78% with the cuts).
/// Face normals are Newell normals (no libm), so the cuts are identical on
/// every target.
fn cut_sharp_edges(mesh: &Mesh, ctx: &mut Ctx) {
    let fidx: Vec<u32> = (0..mesh.face_slots() as u32).collect();
    let normal: Vec<V3> = par_map(&fidx, |&fi| {
        let f = crate::handles::FaceId::new(fi);
        if !mesh.is_face_alive(f) {
            return [0.0; 3];
        }
        let n = mesh.face_newell(f);
        [n[0] as f64, n[1] as f64, n[2] as f64]
    });
    for e in mesh.edges() {
        let h = e.halfedge(0);
        let (Some(f), Some(g)) = (mesh.face(h), mesh.face(h.twin())) else {
            continue;
        };
        let (a, b) = (normal[f.index()], normal[g.index()]);
        let (la, lb) = (geom::dot3(a, a), geom::dot3(b, b));
        if la <= 0.0 || lb <= 0.0 {
            continue;
        }
        // cos(angle) < cos(60°) = 1/2, without a square root:
        // dot < 0 or 4·dot² < |a|²·|b|².
        let d = geom::dot3(a, b);
        if d < 0.0 || 4.0 * d * d < la * lb {
            ctx.cut[e.index()] = true;
        }
    }
}

/// Packs the flattened charts and builds the corner values and the report.
fn finish(
    mesh: &Mesh,
    ctx: &Ctx,
    done: Vec<(ChartMesh, Vec<V2>)>,
    fixed: Vec<bool>,
    opts: &UnwrapOptions,
    mut report: UnwrapReport,
    lightmap: bool,
) -> (Vec<(u32, [f32; 2])>, UnwrapReport) {
    // Deterministic chart order: by smallest face id.
    let mut both: Vec<((ChartMesh, Vec<V2>), bool)> = done.into_iter().zip(fixed).collect();
    both.sort_by_key(|((cm, _), _)| cm.faces.iter().map(|f| f.raw()).min().unwrap_or(u32::MAX));
    let (mut done, fixed): (Vec<(ChartMesh, Vec<V2>)>, Vec<bool>) = both.into_iter().unzip();
    report.pinned_charts = fixed.iter().filter(|&&f| f).count();

    // The packer takes each free chart's UVs (replaced by `packed.uvs`) and
    // borrows its triangles and boundary; pinned charts stay where they are.
    let mut pcs: Vec<pack::PackChart> = done
        .iter_mut()
        .zip(&fixed)
        .filter(|(_, &f)| !f)
        .map(|((cm, uv), _)| pack::PackChart {
            uv: std::mem::take(uv),
            tris: &cm.tris,
            boundary: &cm.boundary,
            area3d: cm.area3d(),
        })
        .collect();
    let effort = if opts.charts == ChartMode::Project {
        pack::PackEffort::Fast
    } else if opts.quality == UvQuality::Standard
        && match opts.charts {
            ChartMode::Seams => pcs.len() >= pack::BOX_MIN_CHARTS,
            // Lightmaps only: other automatic unwraps keep the thorough
            // search (fewer automatic charts, e.g. 152 one-face charts,
            // also pack tighter with it and cost little either way).
            ChartMode::Auto => lightmap && pcs.len() >= AUTO_FAST_MIN_CHARTS,
            ChartMode::Project => false,
        }
    {
        // Many charts (an artist's seams on a multi-part model, or the
        // automatic charts of a lightmap): the fast raster search packs
        // them nearly as tightly as the thorough one at a fraction of the
        // cost (`uv_seams_*` rows, 814 charts: 54.1% vs 54.8%, Blender
        // 52.5%; `uv_lightmap_pack`, 1449 charts: 50.6% vs 54.8%, Blender
        // 40.1%).
        // Few charts keep the thorough search.
        pack::PackEffort::FastRaster
    } else if opts.quality == UvQuality::Standard && !ctx.ring_charts {
        pack::PackEffort::Thorough
    } else {
        // High and regular sectors: refine only the best initial
        // strategy on a finer raster. Sectors have similar dimensions
        // so trying all six refinement chains buys little.
        pack::PackEffort::Full
    };
    let n_free = pcs.len();
    let packed = if n_free == 0 {
        pack::PackOutput {
            uvs: Vec::new(),
            margin_reduced: false,
            margin: opts.margin as f64,
            work: 0,
        }
    } else {
        pack::pack(&mut pcs, opts.margin as f64, opts.rotation, effort)
    };
    drop(pcs);
    // Final UVs per chart: packed for free charts, as pinned otherwise.
    let mut free_uvs = packed.uvs.into_iter();
    let uvs: Vec<Vec<V2>> = done
        .iter_mut()
        .zip(&fixed)
        .map(|((_, uv), &f)| {
            if f {
                std::mem::take(uv)
            } else {
                free_uvs.next().expect("one packed layout per free chart")
            }
        })
        .collect();
    if packed.margin_reduced {
        let n = n_free;
        // Floored, so the printed margin is one the layout keeps.
        let kept = (packed.margin * 1e4).floor() / 1e4;
        report.warnings.push(format!(
            "margin {} is too wide for {n} charts (this packer cannot keep a margin of {:.3} or more between {n} charts); packed with margin {kept:.4} instead. A margin of {kept:.4} works; or make fewer charts",
            opts.margin,
            pack::max_margin(n),
        ));
    }
    let mut out: Vec<(u32, [f32; 2])> = Vec::with_capacity(mesh.halfedge_slots());
    for ((cm, _), uv) in done.iter().zip(&uvs) {
        for &(h, w) in &cm.corners {
            let p = uv[w as usize];
            // Store in the glTF convention (v down).
            out.push((h, [p[0] as f32, (1.0 - p[1]) as f32]));
        }
    }
    // Per chart (in parallel): flipped triangles on the stored (f32)
    // values, and UV area.
    let idx: Vec<usize> = (0..done.len()).collect();
    let per_chart: Vec<(usize, f64)> = par_map(&idx, |&i| {
        let cm = &done[i].0;
        let uv = &uvs[i];
        let mut flipped = 0;
        for t in &cm.tris {
            let q = t.map(|w| {
                let p = uv[w as usize];
                [p[0] as f32 as f64, (1.0 - (1.0 - p[1]) as f32 as f64)]
            });
            let e1 = geom::sub3(cm.pos[t[1] as usize], cm.pos[t[0] as usize]);
            let e2 = geom::sub3(cm.pos[t[2] as usize], cm.pos[t[0] as usize]);
            let a3 = geom::len3(geom::cross3(e1, e2));
            let scale = geom::dot3(e1, e1).max(geom::dot3(e2, e2));
            if a3 > 2e-12 * scale && geom::orient2(q[0], q[1], q[2]) < 0.0 {
                flipped += 1;
            }
        }
        let area = cm
            .tris
            .iter()
            .map(|t| {
                0.5 * geom::orient2(uv[t[0] as usize], uv[t[1] as usize], uv[t[2] as usize]).abs()
            })
            .sum::<f64>();
        (flipped, area)
    });
    for (f, a) in per_chart {
        report.flipped += f;
        report.pack_efficiency += a;
    }
    report.charts = done.len();
    report.margin = packed.margin;
    report.seam_edges = mesh
        .edges()
        .filter(|&e| !mesh.is_boundary_edge(e) && !ctx.joined(e.halfedge(0)))
        .count();
    if report.flipped > 0 {
        report
            .warnings
            .push(format!("{} triangles flipped", report.flipped));
    }
    (out, report)
}

#[cfg(feature = "rayon")]
pub(crate) fn par_map<T: Sync, R: Send>(v: &[T], f: impl Fn(&T) -> R + Sync + Send) -> Vec<R> {
    use rayon::prelude::*;
    v.par_iter().map(f).collect()
}
/// `par_map` with mutable access to each item.
#[cfg(feature = "rayon")]
pub(crate) fn par_map_mut<T: Send, R: Send>(
    v: &mut [T],
    f: impl Fn(&mut T) -> R + Sync + Send,
) -> Vec<R> {
    use rayon::prelude::*;
    v.par_iter_mut().map(f).collect()
}
#[cfg(not(feature = "rayon"))]
pub(crate) fn par_map_mut<T, R>(v: &mut [T], f: impl Fn(&mut T) -> R) -> Vec<R> {
    v.iter_mut().map(f).collect()
}
/// `par_map` over owned items.
#[cfg(feature = "rayon")]
fn par_map_owned<T: Send, R: Send>(v: Vec<T>, f: impl Fn(T) -> R + Sync + Send) -> Vec<R> {
    use rayon::prelude::*;
    v.into_par_iter().map(f).collect()
}
#[cfg(not(feature = "rayon"))]
fn par_map_owned<T, R>(v: Vec<T>, f: impl Fn(T) -> R) -> Vec<R> {
    v.into_iter().map(f).collect()
}
#[cfg(not(feature = "rayon"))]
pub(crate) fn par_map<T, R>(v: &[T], f: impl Fn(&T) -> R) -> Vec<R> {
    v.iter().map(f).collect()
}
/// `par_map` with one task per item (for few, uneven items: the pool
/// takes them in order instead of splitting the slice in halves).
#[cfg(feature = "rayon")]
fn par_map_each<T: Sync, R: Send>(v: &[T], f: impl Fn(&T) -> R + Sync + Send) -> Vec<R> {
    use rayon::prelude::*;
    v.par_iter().with_max_len(1).map(f).collect()
}
#[cfg(not(feature = "rayon"))]
fn par_map_each<T, R>(v: &[T], f: impl Fn(&T) -> R) -> Vec<R> {
    v.iter().map(f).collect()
}
