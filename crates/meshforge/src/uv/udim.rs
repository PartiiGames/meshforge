//! UDIM tile layout: the islands of a UV layer packed over several unit
//! tiles, each island inside one tile. Tile `1001 + k` covers
//! `u ∈ [k % 10, k % 10 + 1]`, `v ∈ [k / 10, k / 10 + 1]` with v up (the
//! UDIM convention); layers store v down (glTF), so tile row `r` holds
//! stored `v ∈ [-r, 1 - r]`.
//!
//! Islands keep their shape and their relative sizes: every island in
//! every tile is scaled by the same factor (each tile is packed, then all
//! are brought to the smallest tile's scale), so the layer keeps one texel
//! density wherever it had one (run [`super::set_texel_density`] first to
//! even it out, as Blender's Average Islands Scale before Pack Islands).
//! Islands get rotation and a guaranteed margin inside their tile. Pins are not kept: every island is packed
//! ([`UdimReport::pinned_corners`]). NaN or infinite UVs are an error.
//! Islands go to tiles either by balancing UV area (largest first into the
//! emptiest tile) or by keeping the tile each island's centre is in now
//! (Blender's Pack Islands with "closest UDIM").

use super::chart::{ChartMesh, Ctx};
use super::geom::*;
use super::{pack, seams_from_layer, segment, PackRotation, UvError};
use crate::attr::AttrDomain;
use crate::mesh::Mesh;

/// How islands are assigned to tiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UdimAssign {
    /// Spread the islands over `tiles` tiles, balancing UV area.
    #[default]
    Balance,
    /// Keep each island in the tile its UV centre (the mean of its distinct
    /// UV points) is in now.
    Keep,
}

/// Options for [`pack_udim`].
#[derive(Clone, Debug, PartialEq)]
pub struct UdimOptions {
    /// UV layer (`Vec2`, must exist). Default `uv0`.
    pub layer: String,
    /// Tiles to fill with [`UdimAssign::Balance`] (1 ..= 100), in UDIM
    /// order 1001, 1002, ... (ten per row). Default 4.
    pub tiles: u32,
    /// Assignment. Default [`UdimAssign::Balance`].
    pub assign: UdimAssign,
    /// Gap between islands and to the tile border, in tile units
    /// (0 ..= 0.2). Default 0.005.
    pub margin: f32,
    /// Rotation freedom. Default arbitrary.
    pub rotation: PackRotation,
}

impl Default for UdimOptions {
    fn default() -> Self {
        UdimOptions {
            layer: crate::attr::UV0.into(),
            tiles: 4,
            assign: UdimAssign::Balance,
            margin: 0.005,
            rotation: PackRotation::Arbitrary,
        }
    }
}

/// What [`pack_udim`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UdimReport {
    /// Per used tile: (UDIM number, islands, UV area / tile area).
    pub tiles: Vec<(u32, usize, f64)>,
    /// Islands packed.
    pub islands: usize,
    /// Margin kept (may be less than asked for a crowded tile).
    pub margin: f64,
    /// The one scale every island got (its UV size after over before; the
    /// same in every tile, so texel densities keep their ratios).
    pub scale: f64,
    /// Pinned corners ([`super::pin_layer`]) of the layer: packing moves
    /// every island, pinned UVs included (a warning says so).
    pub pinned_corners: usize,
    /// Notes.
    pub warnings: Vec<String>,
}

/// UDIM number of tile index `k` (0-based).
pub fn udim_number(k: u32) -> u32 {
    1001 + k
}

/// Packs the islands of `opts.layer` into UDIM tiles. See the module docs.
pub fn pack_udim(mesh: &mut Mesh, opts: &UdimOptions) -> Result<UdimReport, UvError> {
    if !(1..=100).contains(&opts.tiles) {
        return Err(UvError::InvalidOption("tiles must be in 1 ..= 100".into()));
    }
    if !(opts.margin.is_finite() && (0.0..=0.2).contains(&opts.margin)) {
        return Err(UvError::InvalidOption("margin must be in 0 ..= 0.2".into()));
    }
    let uv: Vec<[f32; 2]> = match mesh.attr(AttrDomain::Corner, &opts.layer) {
        None => return Err(UvError::MissingLayer(opts.layer.clone())),
        Some(a) => a
            .as_vec2()
            .ok_or_else(|| UvError::LayerKind(opts.layer.clone()))?
            .to_vec(),
    };
    super::check_finite(mesh, &opts.layer, &uv)?;
    let pinned_corners = super::num_pinned(mesh, &opts.layer);
    let (writes, mut report) = {
        let m: &Mesh = mesh;
        let mut ctx = Ctx::new(m);
        for e in seams_from_layer(m, &opts.layer) {
            ctx.cut[e.index()] = true;
        }
        let islands = segment::seam_charts(&mut ctx);
        let charts: Vec<ChartMesh> = islands.into_iter().map(|fs| ctx.build(fs)).collect();
        // Per island: wedge UVs (v up) from any corner, UV area, centre.
        let mut wuv: Vec<Vec<V2>> = Vec::with_capacity(charts.len());
        for cm in &charts {
            let mut w = vec![[0.0; 2]; cm.pos.len()];
            for &(h, k) in &cm.corners {
                let p = uv[h as usize];
                w[k as usize] = [p[0] as f64, 1.0 - p[1] as f64];
            }
            wuv.push(w);
        }
        // Tile per island.
        let tile: Vec<u32> = match opts.assign {
            UdimAssign::Balance => {
                let mut order: Vec<usize> = (0..charts.len()).collect();
                // Largest 3D area first (what the packer scales by).
                let a3: Vec<f64> = charts.iter().map(|c| c.area3d()).collect();
                order.sort_by(|&a, &b| a3[b].total_cmp(&a3[a]).then(a.cmp(&b)));
                let mut fill = vec![0.0f64; opts.tiles as usize];
                let mut t = vec![0u32; charts.len()];
                for i in order {
                    let k = (0..fill.len())
                        .min_by(|&x, &y| fill[x].total_cmp(&fill[y]).then(x.cmp(&y)))
                        .expect("tiles >= 1");
                    fill[k] += a3[i];
                    t[i] = k as u32;
                }
                t
            }
            UdimAssign::Keep => wuv
                .iter()
                .map(|w| {
                    let n = w.len().max(1) as f64;
                    let c = w
                        .iter()
                        .fold([0.0; 2], |a, p| [a[0] + p[0] / n, a[1] + p[1] / n]);
                    let (col, row) = (c[0].floor().clamp(0.0, 9.0), c[1].floor().clamp(0.0, 99.0));
                    (row * 10.0 + col) as u32
                })
                .collect(),
        };
        let mut report = UdimReport {
            islands: charts.len(),
            margin: opts.margin as f64,
            ..Default::default()
        };
        let mut writes: Vec<(u32, [f32; 2])> = Vec::with_capacity(uv.len());
        let mut used: Vec<u32> = tile.clone();
        used.sort_unstable();
        used.dedup();
        let members_of: Vec<Vec<usize>> = used
            .iter()
            .map(|&k| (0..charts.len()).filter(|&i| tile[i] == k).collect())
            .collect();
        // Islands keep their relative UV sizes (the packer scales each
        // chart by `area3d / UV area`: give it the UV area), and every tile
        // gets the same scale.
        let a_uv: Vec<f64> = charts
            .iter()
            .zip(&wuv)
            .map(|(c, w)| {
                c.tris
                    .iter()
                    .map(|t| {
                        0.5 * orient2(w[t[0] as usize], w[t[1] as usize], w[t[2] as usize]).abs()
                    })
                    .sum()
            })
            .collect();
        // A packed tile: what `pack` reports and the members' packed UVs.
        struct Tile {
            margin_reduced: bool,
            margin: f64,
            uvs: Vec<Vec<V2>>,
        }
        let run = |members: &[usize], margin: f64| -> Tile {
            let mut uvs: Vec<Vec<V2>> = members.iter().map(|&i| wuv[i].clone()).collect();
            let mut pcs: Vec<pack::PackChart> = members
                .iter()
                .zip(&mut uvs)
                .map(|(&i, uv)| pack::PackChart {
                    uv,
                    tris: &charts[i].tris,
                    boundary: &charts[i].boundary,
                    area3d: a_uv[i],
                })
                .collect();
            let effort = if pcs.len() >= pack::BOX_MIN_CHARTS {
                pack::PackEffort::FastRaster
            } else {
                pack::PackEffort::Thorough
            };
            let out = pack::pack(&mut pcs, margin, opts.rotation, effort);
            drop(pcs);
            Tile {
                margin_reduced: out.margin_reduced,
                margin: out.margin,
                uvs,
            }
        };
        // UV area of a packed tile, and its scale (packed UV size over the
        // islands' size before; infinite when there is no area to measure).
        let uv_area = |members: &[usize], out: &Tile| -> f64 {
            members
                .iter()
                .zip(&out.uvs)
                .map(|(&i, puv)| {
                    charts[i]
                        .tris
                        .iter()
                        .map(|t| {
                            0.5 * orient2(
                                puv[t[0] as usize],
                                puv[t[1] as usize],
                                puv[t[2] as usize],
                            )
                            .abs()
                        })
                        .sum::<f64>()
                })
                .sum()
        };
        let density = |members: &[usize], out: &Tile| -> f64 {
            let a0: f64 = members.iter().map(|&i| a_uv[i]).sum();
            let auv = uv_area(members, out);
            if a0 > 0.0 && auv > 0.0 {
                (auv / a0).sqrt()
            } else {
                f64::INFINITY
            }
        };
        // Each tile packed to fill itself, then every tile brought to the
        // smallest tile scale, so the whole layer keeps one texel density
        // ratio between islands and tiles.
        // A tile scaled down by f keeps margins of f times its own: it is
        // repacked with the margin divided by f first, and that layout is
        // used when it still reaches the shared density.
        let margin = opts.margin as f64;
        let first: Vec<Tile> = members_of.iter().map(|ms| run(ms, margin)).collect();
        let dens: Vec<f64> = members_of
            .iter()
            .zip(&first)
            .map(|(ms, o)| density(ms, o))
            .collect();
        let d = dens.iter().copied().fold(f64::INFINITY, f64::min);
        for (((&k, members), out), &dk) in used.iter().zip(&members_of).zip(first).zip(&dens) {
            let (mut out, mut f) = (out, 1.0);
            if d.is_finite() && dk.is_finite() && dk > d {
                f = d / dk;
                if margin > 0.0 {
                    let again = run(members, (margin / f).min(0.25));
                    let d2 = density(members, &again);
                    if d2.is_finite() && d2 >= d {
                        f = d / d2;
                        out = again;
                    }
                }
            }
            let kept = out.margin * f;
            if out.margin_reduced || kept < margin * (1.0 - 1e-9) {
                report.warnings.push(format!(
                    "tile {}: margin narrowed to {:.4} for its {} islands",
                    udim_number(k),
                    kept,
                    members.len()
                ));
                report.margin = report.margin.min(kept);
            }
            let (col, row) = ((k % 10) as f64, (k / 10) as f64);
            for (&i, puv) in members.iter().zip(&out.uvs) {
                for &(h, w) in &charts[i].corners {
                    let p = puv[w as usize];
                    writes.push((
                        h,
                        [(f * p[0] + col) as f32, (1.0 - (f * p[1] + row)) as f32],
                    ));
                }
            }
            let area = f * f * uv_area(members, &out);
            report.tiles.push((udim_number(k), members.len(), area));
        }
        report.scale = if d.is_finite() { d } else { 1.0 };
        (writes, report)
    };
    let data = mesh
        .attr_mut(AttrDomain::Corner, &opts.layer)
        .and_then(|a| a.as_vec2_mut())
        .expect("checked");
    for (h, p) in writes {
        data[h as usize] = p;
    }
    if pinned_corners > 0 {
        report.pinned_corners = pinned_corners;
        report.warnings.push(format!(
            "{pinned_corners} pinned UV corners moved: uv_udim packs every island and does not keep pins"
        ));
    }
    Ok(report)
}
