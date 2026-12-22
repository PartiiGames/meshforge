//! Deform-modifier cases (mod-deform track): one simple_deform, lattice or
//! wave modifier evaluated as a one-stage stack. The case's
//! `op_params.modifier` is the command API's modifier JSON; the Blender
//! side (`bench-blender/deform_bench.py`) maps the same JSON onto Simple
//! Deform, Lattice (a lattice object spanning the bounds) and Wave. The
//! `bar` generator mirrors `gen_bar` there.

use crate::{f, timed, u, Input, Runner};
use meshforge::modifiers::{Modifier, ModifierKind, ModifierStack};
use meshforge::Mesh;
use serde_json::{json, Value};
use std::sync::Arc;

/// Generators of this module (`None`: not ours).
pub fn gen(name: &str, p: &Value) -> Option<Result<Input, String>> {
    Some(match name {
        // `bar {segments, rings, length 4, half 0.25}`: a square bar along
        // z, rings k = 0..rings at z = -length/2 + length k / rings, each
        // 4 segments vertices counter-clockwise from (-half, -half) seen
        // from +z (sides along +x, +y, -x, -y); vertex (k, i) at
        // 4 segments k + i; side quads ring by ring, then the bottom cap
        // (reversed) and the top cap as n-gons.
        "bar" => (|| {
            let m = u(p, "segments")? as usize;
            let r = u(p, "rings")? as usize;
            let len = f(p, "length", 4.0);
            let h = f(p, "half", 0.25);
            let s = 4 * m;
            let mut ring: Vec<[f64; 2]> = Vec::with_capacity(s);
            for side in 0..4 {
                for i in 0..m {
                    let t = i as f64 / m as f64;
                    ring.push(match side {
                        0 => [-h + 2.0 * h * t, -h],
                        1 => [h, -h + 2.0 * h * t],
                        2 => [h - 2.0 * h * t, h],
                        _ => [-h, h - 2.0 * h * t],
                    });
                }
            }
            let mut g = Input::new();
            for k in 0..=r {
                let z = -len / 2.0 + len * k as f64 / r as f64;
                for q in &ring {
                    g.p(q[0], q[1], z);
                }
            }
            for k in 0..r {
                for i in 0..s {
                    let a = (k * s + i) as u32;
                    let b = (k * s + (i + 1) % s) as u32;
                    g.face(&[a, b, b + s as u32, a + s as u32]);
                }
            }
            let bottom: Vec<u32> = (0..s as u32).rev().collect();
            g.face(&bottom);
            let top: Vec<u32> = (0..s as u32).map(|i| (r * s) as u32 + i).collect();
            g.face(&top);
            Ok(g)
        })(),
        _ => return None,
    })
}

/// Ops of this module (`None`: not ours).
pub fn prepare(op: &str, p: &Value) -> Option<Result<(String, Runner), String>> {
    if op != "deform_modifier" {
        return None;
    }
    Some((|| {
        let kind: ModifierKind = serde_json::from_value(p["modifier"].clone())
            .map_err(|e| format!("op_params.modifier: {e}"))?;
        if !matches!(
            kind,
            ModifierKind::SimpleDeform(_) | ModifierKind::Lattice(_) | ModifierKind::Wave(_)
        ) {
            return Err("op_params.modifier: not a deform modifier".into());
        }
        kind.validate()
            .map_err(|e| format!("op_params.modifier.{}: {}", e.field, e.reason))?;
        Ok((
            "meshforge::modifiers::ModifierStack::evaluate of one deform modifier (simple_deform, lattice or wave; positions only, topology kept); fresh stack, no cache; base shared (Mesh::share) as a command session keeps it".into(),
            Box::new(move |mut m: Mesh| {
                // Untimed: the base as a command session holds it (shared
                // copy-on-write), so the stage copies positions only.
                m.share();
                let mut st = ModifierStack::new();
                st.push(kind.clone());
                let (t, ev) = timed(|| st.evaluate(&m));
                let s = &ev.stages[0];
                if let Some(e) = &s.error {
                    return Err(format!("stage failed: {e}"));
                }
                if !s.warnings.is_empty() {
                    return Err(format!("stage warned: {:?}", s.warnings));
                }
                let out: Mesh = Arc::try_unwrap(ev.mesh).unwrap_or_else(|a| (*a).clone());
                // Untimed breakdown of the stack's evaluation (median of 5
                // each): the base mesh's content hash (the cache key), the
                // copy of the base mesh, and the deform itself in place.
                let med = |f: &mut dyn FnMut()| {
                    let mut v: Vec<f64> = (0..5)
                        .map(|_| {
                            let t0 = std::time::Instant::now();
                            f();
                            t0.elapsed().as_secs_f64() * 1000.0
                        })
                        .collect();
                    v.sort_by(f64::total_cmp);
                    v[2]
                };
                let hash_ms = med(&mut || {
                    std::hint::black_box(meshforge::modifiers::mesh_content_hash(&m));
                });
                let clone_ms = med(&mut || {
                    std::hint::black_box(m.clone());
                });
                let mut copies: Vec<Mesh> = (0..5).map(|_| m.clone()).collect();
                let mut it = copies.iter_mut();
                let deform_ms = med(&mut || {
                    let c = it.next().expect("5 copies");
                    std::hint::black_box(kind.apply(c).ok());
                });
                eprintln!(
                    "DEFORM_BREAKDOWN {} total {t:.3} ms: content_hash {hash_ms:.3}, clone {clone_ms:.3}, deform_in_place {deform_ms:.3}",
                    s.type_name
                );
                Ok((
                    t,
                    out,
                    json!({"type": s.type_name, "breakdown_ms": {"content_hash": hash_ms, "clone": clone_ms, "deform_in_place": deform_ms}}),
                ))
            }) as Runner,
        ))
    })())
}
