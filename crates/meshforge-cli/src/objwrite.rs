//! Wavefront OBJ output. glTF stores triangles only, so a .glb round trip
//! turns quads into triangle pairs; OBJ keeps the polygons (and `uv0`), which
//! matters between editing steps (loop_cut needs quads). Skin weights,
//! skeletons and materials are not written.

use meshforge::attr::{AttrDomain, UV0};
use crate::error::{api_error, CliResult};
use meshforge::command::Session;
use std::fmt::Write;

/// The visible objects of `session` (their own meshes, the cages) as one
/// OBJ, an `o` block per object. Linked copies written out over the
/// session's budget are refused.
pub fn write_obj(session: &Session) -> CliResult<String> {
    let mut s = String::from("# written by meshforge\n");
    let (mut vbase, mut tbase) = (1usize, 1usize);
    // Hidden objects (set_visibility) are left out, as in export_glb.
    let shown: Vec<_> = session.objects().iter().filter(|o| !o.hidden && !o.is_node_only() && o.curve().is_none()).collect();
    let names: Vec<&str> = shown.iter().map(|o| o.name.as_str()).collect();
    session.check_copies("export_obj", &names).map_err(api_error)?;
    for o in shown {
        let m = &*o.world_mesh("export_obj", u64::MAX).map_err(api_error)?;
        let _ = writeln!(s, "o {}", o.name);
        let mut remap = vec![0usize; m.vertex_slots()];
        let mut n = 0;
        for v in m.vertices() {
            let p = m.position(v);
            let _ = writeln!(s, "v {} {} {}", p[0], p[1], p[2]);
            remap[v.index()] = vbase + n;
            n += 1;
        }
        vbase += n;
        let uv = m.attr(AttrDomain::Corner, UV0).and_then(|a| a.as_vec2());
        let mut t = 0;
        for f in m.faces() {
            let hs: Vec<_> = m.face_halfedges(f).collect();
            if let Some(uv) = uv {
                for h in &hs {
                    let c = uv.get(h.index()).copied().unwrap_or([0.0, 0.0]);
                    let _ = writeln!(s, "vt {} {}", c[0], 1.0 - c[1]);
                }
                s.push('f');
                for h in &hs {
                    let _ = write!(s, " {}/{}", remap[m.from_vertex(*h).index()], tbase + t);
                    t += 1;
                }
            } else {
                s.push('f');
                for h in &hs {
                    let _ = write!(s, " {}", remap[m.from_vertex(*h).index()]);
                }
            }
            s.push('\n');
        }
        tbase += t;
    }
    Ok(s)
}
