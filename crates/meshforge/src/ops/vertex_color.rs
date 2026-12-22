//! Vertex colours: paint the `color0` layer (linear RGBA per face corner,
//! exported as glTF `COLOR_0`) with a solid colour or a gradient, on the
//! whole mesh, some faces or the corners around some vertices.
//!
//! Colours live in the corner domain, so painting one face never bleeds into
//! its neighbours (the exporter splits vertices only where colours differ).
//! A vertex-domain `color0` layer is converted to corners first.

use crate::attr::{AttrData, AttrDomain, COLOR0};
use crate::{FaceId, HalfEdgeId, Mesh, Point3, VertId};

/// How corners are coloured.
#[derive(Clone, Debug, PartialEq)]
pub enum ColorFill {
    /// One colour.
    Solid([f32; 4]),
    /// Colour stops spread evenly from `from` (first stop) to `to` (last),
    /// by the projection of each corner's vertex onto that line; clamped
    /// past the ends.
    Linear {
        /// Where the first stop sits.
        from: Point3,
        /// Where the last stop sits.
        to: Point3,
        /// Two or more colours.
        stops: Vec<[f32; 4]>,
    },
    /// Colour stops spread by distance from `center` (first stop) out to
    /// `radius` (last stop); clamped past it.
    Radial {
        /// Centre.
        center: Point3,
        /// Distance of the last stop.
        radius: f32,
        /// Two or more colours.
        stops: Vec<[f32; 4]>,
    },
}

/// Which corners are painted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PaintRegion<'a> {
    /// Every corner.
    All,
    /// The corners of these faces.
    Faces(&'a [FaceId]),
    /// Every corner at these vertices (in all their faces).
    Vertices(&'a [VertId]),
}

/// Colour of `t` in 0..=1 along evenly spaced stops (linear blend).
fn ramp(stops: &[[f32; 4]], t: f32) -> [f32; 4] {
    match stops.len() {
        0 => [1.0; 4],
        1 => stops[0],
        n => {
            let x = t.clamp(0.0, 1.0) * (n - 1) as f32;
            let i = (x.floor() as usize).min(n - 2);
            let f = x - i as f32;
            std::array::from_fn(|k| stops[i][k] + (stops[i + 1][k] - stops[i][k]) * f)
        }
    }
}

impl ColorFill {
    /// The colour at position `p`.
    pub fn at(&self, p: Point3) -> [f32; 4] {
        match self {
            ColorFill::Solid(c) => *c,
            ColorFill::Linear { from, to, stops } => {
                let d: [f64; 3] = std::array::from_fn(|k| to[k] as f64 - from[k] as f64);
                let l2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
                let t = if l2 > 0.0 {
                    (0..3)
                        .map(|k| (p[k] as f64 - from[k] as f64) * d[k])
                        .sum::<f64>()
                        / l2
                } else {
                    0.0
                };
                ramp(stops, t as f32)
            }
            ColorFill::Radial {
                center,
                radius,
                stops,
            } => {
                let r2: f64 = (0..3)
                    .map(|k| {
                        let x = p[k] as f64 - center[k] as f64;
                        x * x
                    })
                    .sum();
                let t = if *radius > 0.0 {
                    r2.sqrt() / *radius as f64
                } else {
                    1.0
                };
                ramp(stops, t as f32)
            }
        }
    }
}

/// Makes sure `color0` is a corner `Vec4` layer of the right length (white
/// where unset; a vertex layer or an RGB corner layer is converted, a layer
/// of the wrong length or kind is replaced).
fn ensure_corner_layer(m: &mut Mesh) {
    let n = m.halfedge_slots();
    let rebuilt: Option<Vec<[f32; 4]>> = match m.attr(AttrDomain::Corner, COLOR0) {
        Some(AttrData::Vec4(v)) if v.len() == n => None,
        Some(AttrData::Vec3(v)) if v.len() == n => {
            Some(v.iter().map(|c| [c[0], c[1], c[2], 1.0]).collect())
        }
        _ => {
            // From a vertex layer, or fresh.
            let nv = m.vertex_slots();
            let vl: Option<Vec<[f32; 4]>> = match m.attr(AttrDomain::Vertex, COLOR0) {
                Some(AttrData::Vec4(v)) if v.len() == nv => Some(v.clone()),
                Some(AttrData::Vec3(v)) if v.len() == nv => {
                    Some(v.iter().map(|c| [c[0], c[1], c[2], 1.0]).collect())
                }
                _ => None,
            };
            let mut c = vec![[1.0f32; 4]; n];
            if let Some(vl) = vl {
                for (h, slot) in c.iter_mut().enumerate() {
                    let h = HalfEdgeId::new(h as u32);
                    if m.is_halfedge_alive(h) {
                        if let Some(&x) = vl.get(m.from_vertex(h).index()) {
                            *slot = x;
                        }
                    }
                }
            }
            Some(c)
        }
    };
    if let Some(c) = rebuilt {
        m.remove_attr(AttrDomain::Vertex, COLOR0);
        m.remove_attr(AttrDomain::Corner, COLOR0);
        // `c` has one value per corner slot, so this cannot fail.
        let _ = m.set_attr(AttrDomain::Corner, COLOR0, AttrData::Vec4(c));
    }
}

/// Paints `region` of `m`'s `color0` layer with `fill`. Returns the number
/// of corners painted. Ids must be live (callers check).
pub fn paint_vertex_colors(m: &mut Mesh, region: PaintRegion<'_>, fill: &ColorFill) -> usize {
    // Corners first (immutable walk), then write.
    let mut corners: Vec<HalfEdgeId> = Vec::new();
    match region {
        PaintRegion::All => {
            for f in m.faces() {
                corners.extend(m.face_halfedges(f));
            }
        }
        PaintRegion::Faces(fs) => {
            for &f in fs {
                if m.is_face_alive(f) {
                    corners.extend(m.face_halfedges(f));
                }
            }
        }
        PaintRegion::Vertices(vs) => {
            for &v in vs {
                if !m.is_vertex_alive(v) {
                    continue;
                }
                for h in m.vertex_outgoing(v) {
                    if m.face(h).is_some() {
                        corners.push(h);
                    }
                }
            }
        }
    }
    corners.sort_unstable();
    corners.dedup();
    let colors: Vec<[f32; 4]> = corners
        .iter()
        .map(|&h| fill.at(m.position(m.from_vertex(h))))
        .collect();
    ensure_corner_layer(m);
    let Some(AttrData::Vec4(layer)) = m.attr_mut(AttrDomain::Corner, COLOR0) else {
        return 0;
    };
    for (h, c) in corners.iter().zip(colors) {
        layer[h.index()] = c;
    }
    corners.len()
}

/// Removes the `color0` layer (corner and vertex). Returns true if there
/// was one.
pub fn clear_vertex_colors(m: &mut Mesh) -> bool {
    let a = m.remove_attr(AttrDomain::Corner, COLOR0).is_some();
    let b = m.remove_attr(AttrDomain::Vertex, COLOR0).is_some();
    a || b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solid_faces_and_gradient() {
        let mut m = Mesh::cube(1.0);
        let f0 = m.faces().next().unwrap();
        let n = paint_vertex_colors(
            &mut m,
            PaintRegion::Faces(&[f0]),
            &ColorFill::Solid([1.0, 0.0, 0.0, 1.0]),
        );
        assert_eq!(n, 4);
        let l = m
            .attr(AttrDomain::Corner, COLOR0)
            .unwrap()
            .as_vec4()
            .unwrap();
        let red = l.iter().filter(|c| **c == [1.0, 0.0, 0.0, 1.0]).count();
        assert_eq!(red, 4);
        assert!(m.validate().is_ok());

        // Linear gradient along X over the whole cube: x = -0.5 -> black, 0.5 -> white.
        let fill = ColorFill::Linear {
            from: [-0.5, 0.0, 0.0],
            to: [0.5, 0.0, 0.0],
            stops: vec![[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]],
        };
        assert_eq!(paint_vertex_colors(&mut m, PaintRegion::All, &fill), 24);
        let l = m
            .attr(AttrDomain::Corner, COLOR0)
            .unwrap()
            .as_vec4()
            .unwrap();
        for h in m.halfedges() {
            if m.face(h).is_none() {
                continue;
            }
            let x = m.position(m.from_vertex(h))[0];
            assert!((l[h.index()][0] - (x + 0.5)).abs() < 1e-6);
        }
        assert!(clear_vertex_colors(&mut m));
        assert!(!clear_vertex_colors(&mut m));
    }

    #[test]
    fn ramp_and_radial() {
        let stops = [[0.0; 4], [1.0; 4], [0.0; 4]];
        assert_eq!(ramp(&stops, 0.5), [1.0; 4]);
        assert_eq!(ramp(&stops, 2.0), [0.0; 4]);
        assert_eq!(ramp(&stops, 0.25), [0.5; 4]);
        let r = ColorFill::Radial {
            center: [0.0; 3],
            radius: 2.0,
            stops: vec![[0.0; 4], [1.0; 4]],
        };
        assert_eq!(r.at([1.0, 0.0, 0.0]), [0.5; 4]);
        assert_eq!(r.at([9.0, 0.0, 0.0]), [1.0; 4]);
    }

    #[test]
    fn stale_or_odd_layers_are_replaced() {
        for data in [
            AttrData::Vec3(vec![[0.0; 3]; 3]),
            AttrData::Vec4(vec![[0.0; 4]; 5]),
            AttrData::F32(vec![0.0; 24]),
        ] {
            let mut m = Mesh::cube(1.0);
            m.cattrs.layers.push((COLOR0.to_string(), data.into()));
            let n = paint_vertex_colors(
                &mut m,
                PaintRegion::All,
                &ColorFill::Solid([0.5, 0.5, 0.5, 1.0]),
            );
            assert_eq!(n, 24);
            let l = m
                .attr(AttrDomain::Corner, COLOR0)
                .unwrap()
                .as_vec4()
                .unwrap();
            assert_eq!(l.len(), m.halfedge_slots());
        }
    }

    #[test]
    fn vertex_layer_becomes_corners() {
        let mut m = Mesh::cube(1.0);
        let n = m.vertex_slots();
        let _ = m.set_attr(
            AttrDomain::Vertex,
            COLOR0,
            AttrData::Vec4(vec![[0.0, 1.0, 0.0, 1.0]; n]),
        );
        let v0 = m.vertices().next().unwrap();
        let painted = paint_vertex_colors(
            &mut m,
            PaintRegion::Vertices(&[v0]),
            &ColorFill::Solid([0.0, 0.0, 1.0, 1.0]),
        );
        assert_eq!(painted, 3);
        assert!(m.attr(AttrDomain::Vertex, COLOR0).is_none());
        let l = m
            .attr(AttrDomain::Corner, COLOR0)
            .unwrap()
            .as_vec4()
            .unwrap();
        let green = l.iter().filter(|c| **c == [0.0, 1.0, 0.0, 1.0]).count();
        assert_eq!(green, 24 - 3);
    }
}
