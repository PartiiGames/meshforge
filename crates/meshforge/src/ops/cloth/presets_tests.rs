//! The presets against Blender's measured behaviour: the same tests as
//! bench-blender/cantilever.py and membrane.py, on our solver.

use super::super::{ClothSim, MAX_FRAMES};
use super::*;
use crate::math::{length, sub, Point3};
use crate::Mesh;

/// A grid of `na` x `nb` quads with corner `(i, j)` at `at(i, j)`.
fn grid(na: u32, nb: u32, at: impl Fn(u32, u32) -> Point3) -> Mesh {
    let w = na + 1;
    let mut p = Vec::new();
    for j in 0..=nb {
        for i in 0..=na {
            p.push(at(i, j));
        }
    }
    let mut f = Vec::new();
    for j in 0..nb {
        for i in 0..na {
            let q = j * w + i;
            f.push([q, q + w, q + w + 1, q + 1]);
        }
    }
    Mesh::from_polygons(&p, &f).unwrap()
}

/// Runs to rest (RMS speed under `rest` m/s) or `frames`.
fn settle(m: &Mesh, pins: &[u32], o: &ClothOptions, frames: u32, rest: f32) -> Vec<Point3> {
    let o = ClothOptions {
        rest_speed: rest,
        ..o.clone()
    };
    let mut s = ClothSim::new(m, pins, &o).unwrap();
    s.run(frames.min(MAX_FRAMES), true, &[]).unwrap();
    s.positions().to_vec()
}

/// Peirce cantilever (cantilever.py): a horizontal strip 4 cm wide with
/// edge `h`, clamped over 2 cm at x <= 0, free overhang `l` along +x.
/// Returns the tip chord angle (degrees) at rest.
fn cantilever(o: &ClothOptions, h: f32, l: f32) -> f32 {
    let nx = ((l + 0.02) / h).round() as u32;
    let ny = ((0.04 / h).round() as u32).max(2);
    let x0 = -0.02f32;
    let m = grid(nx, ny, |i, j| [x0 + i as f32 * h, 0.0, -0.02 + j as f32 * h]);
    let w = nx + 1;
    let pins: Vec<u32> = (0..m.num_vertices() as u32)
        .filter(|&k| x0 + (k % w) as f32 * h <= 1e-6)
        .collect();
    let x = settle(&m, &pins, o, 4000, 1e-4);
    let tips: Vec<Point3> = (0..=ny).map(|j| x[(j * w + nx) as usize]).collect();
    let (tx, ty) = (
        tips.iter().map(|p| p[0]).sum::<f32>() / tips.len() as f32,
        tips.iter().map(|p| p[1]).sum::<f32>() / tips.len() as f32,
    );
    (-ty).atan2(tx).to_degrees()
}

/// Tensile strip (membrane.py tensile): W 4 cm x L 30 cm, edge 1 cm,
/// hanging from its top row. Returns the mean strain of the middle column.
fn tensile(o: &ClothOptions) -> f32 {
    let (h, na, nb) = (0.01f32, 4u32, 30u32);
    let m = grid(na, nb, |i, j| [i as f32 * h, -(j as f32) * h, 0.0]);
    let pins: Vec<u32> = (0..=na).collect();
    let x = settle(&m, &pins, o, 480, 1e-4);
    let w = na + 1;
    let c = na / 2;
    let sum: f32 = (0..nb)
        .map(|j| length(sub(x[((j + 1) * w + c) as usize], x[(j * w + c) as usize])))
        .sum();
    sum / (nb as f32 * h) - 1.0
}

/// In-plane shear panel (membrane.py shear): L 10 cm x H 30 cm, edge 1 cm,
/// its left column pinned. Returns the mean drop (m) of the free end.
fn shear_drop(o: &ClothOptions) -> f32 {
    let (h, na, nb) = (0.01f32, 10u32, 30u32);
    let m = grid(na, nb, |i, j| [i as f32 * h, -(j as f32) * h, 0.0]);
    let w = na + 1;
    let pins: Vec<u32> = (0..=nb).map(|j| j * w).collect();
    let x = settle(&m, &pins, o, 480, 1e-4);
    (0..=nb)
        .map(|j| -(x[(j * w + na) as usize][1] + j as f32 * h))
        .sum::<f32>()
        / (nb + 1) as f32
}

/// Free fall (membrane.py fall): the damping rate (1/s) of the fall speed,
/// `v' = g - d·v`, from the speed after one second.
fn fall_rate(o: &ClothOptions) -> f32 {
    let m = grid(10, 10, |i, j| [i as f32 * 0.01, -(j as f32) * 0.01, 0.0]);
    let mut s = ClothSim::new(&m, &[], o).unwrap();
    let mean_y = |s: &ClothSim| s.positions().iter().map(|p| p[1]).sum::<f32>() / s.positions().len() as f32;
    s.run(23, false, &[]).unwrap();
    let a = mean_y(&s);
    s.run(1, false, &[]).unwrap();
    let v = (a - mean_y(&s)) * o.fps;
    // v(t) = g/d (1 - exp(-d t)) at t = 1 - 1/48 s, solved for d.
    let (t, g) = (1.0 - 0.5 / o.fps, 9.81f32);
    let (mut lo, mut hi) = (1e-6f32, 1e3f32);
    for _ in 0..100 {
        let d = 0.5 * (lo + hi);
        if g / d * (1.0 - (-d * t).exp()) > v {
            lo = d;
        } else {
            hi = d;
        }
    }
    0.5 * (lo + hi)
}

/// Blender's results (bench-blender/README.md, "Cloth presets"), Blender
/// 5.0.1, each preset at its own quality, 1 cm edges.
struct BlenderRef {
    name: &'static str,
    /// The preset's vertex mass (kg).
    mass: f32,
    /// Cantilever (10 cm overhang) at two light test masses: (mass, θ°),
    /// the mean of frames 1920, 2880 and 3841. None for silk: with no
    /// spring damping Blender's strip never comes to rest.
    cant: Option<[(f32, f32); 2]>,
    /// Tensile mean strain at the preset's mass.
    strain: f32,
    /// Shear panel's end drop (m) at the preset's mass.
    drop: f32,
    /// Fall speed damping rate (1/s) at the preset's mass.
    rate: f32,
}

/// Substeps of our cantilevers ([`our_cantilevers`]).
const CANTILEVER_SUBSTEPS: u32 = 256;

/// Our density for a Blender vertex mass (kg/m² per kg; see the module).
const DENSITY_PER_VERTEX_MASS: f32 = 0.5;

const BLENDER: [BlenderRef; 6] = [
    BlenderRef {
        name: "silk",
        mass: 0.15,
        cant: None,
        strain: 0.003216,
        drop: 0.0006406,
        rate: 1.604,
    },
    BlenderRef {
        name: "cotton",
        mass: 0.3,
        cant: Some([(0.00012, 50.6), (0.0003, 68.9)]),
        strain: 0.002145,
        drop: 0.000427,
        rate: 0.804,
    },
    BlenderRef {
        name: "denim",
        mass: 1.0,
        cant: Some([(0.0024, 45.1), (0.006, 64.7)]),
        strain: 0.002681,
        drop: 0.0005338,
        rate: 0.262,
    },
    BlenderRef {
        name: "leather",
        mass: 0.4,
        cant: Some([(0.036, 45.2), (0.09, 63.6)]),
        strain: 0.000537,
        drop: 0.0001067,
        rate: 0.602,
    },
    BlenderRef {
        name: "rubber",
        mass: 3.0,
        cant: Some([(0.006, 47.1), (0.015, 64.3)]),
        strain: 0.02119,
        drop: 0.0042926,
        rate: 0.082,
    },
    BlenderRef {
        name: "wool",
        mass: 0.55,
        cant: Some([(0.000528, 46.5), (0.00132, 64.5)]),
        strain: 0.002359,
        drop: 0.0004697,
        rate: 0.439,
    },
];

/// Our tip angles for the two cantilevers of `r`: the preset with the
/// density of Blender's test mass (at rest the shape depends only on
/// weight over stiffness), at 256 substeps. The test masses make the strip
/// about 1000 times stiffer for its weight than the preset is, past what
/// the default 32 substeps resolve on a 1 cm strip (it reads 44° to 52°
/// whatever the bending), so it is solved to convergence.
fn our_cantilevers(o: &ClothOptions, cant: [(f32, f32); 2]) -> [f32; 2] {
    cant.map(|(m, _)| {
        let mut o = o.clone();
        o.density = DENSITY_PER_VERTEX_MASS * m;
        o.substeps = CANTILEVER_SUBSTEPS;
        cantilever(&o, 0.01, 0.1)
    })
}

/// Prints our side of every calibration test for every preset, and for
/// `PRESET_CFG="name,density,stretch,shear,bend,damping;..."` if set (its
/// cantilevers use the Blender preset `name`'s test masses).
/// `PRESET_ONLY=a,b` limits the list, `PRESET_SUBSTEPS=n` sets substeps:
/// `cargo test -p meshforge --release preset_calibration -- --ignored --nocapture`.
#[test]
#[ignore]
fn preset_calibration() {
    let mut list: Vec<FabricPreset> = FABRIC_PRESETS.to_vec();
    if let Ok(cfg) = std::env::var("PRESET_CFG") {
        for run in cfg.split(';') {
            let (name, rest) = run.split_once(',').unwrap();
            let name: &'static str = Box::leak(name.trim().to_string().into_boxed_str());
            let v: Vec<f32> = rest.split(',').map(|x| x.trim().parse().unwrap()).collect();
            list.push(FabricPreset {
                name,
                density: v[0],
                stretch: v[1],
                shear: v[2],
                bend: v[3],
                damping: v[4],
            });
        }
    }
    let only = std::env::var("PRESET_ONLY").ok();
    for p in list {
        if only.as_deref().is_some_and(|o| !o.split(',').any(|n| n == p.name)) {
            continue;
        }
        let mut o = p.options();
        if let Ok(n) = std::env::var("PRESET_SUBSTEPS") {
            o.substeps = n.parse().unwrap();
        }
        let cant = BLENDER
            .iter()
            .find(|r| r.name == p.name)
            .and_then(|r| r.cant)
            .map(|c| our_cantilevers(&o, c));
        println!(
            "PRESET {} {:?} tensile {:.6} shear_drop {:.7} fall_rate {:.3} cantilever {:?}",
            p.name,
            p,
            tensile(&o),
            shear_drop(&o),
            fall_rate(&o),
            cant
        );
    }
}

/// Tolerances of [`presets_match_blender`] (bench-blender/README.md,
/// "Cloth presets").
const TOL_CANTILEVER_DEG: f32 = 3.0;
const TOL_STRAIN: f32 = 0.15;
const TOL_DROP: f32 = 0.10;
const TOL_RATE: f32 = 0.02;
/// The presets whose Blender strain is below what our 30 cm strip reaches
/// at the default 32 substeps and 8 stretch sweeps (any `stretch` from
/// 20000 up): they are held to that floor, [`STRAIN_FLOOR`], instead of
/// [`TOL_STRAIN`] (README "Cloth presets"). Every other preset, denim
/// included, gets the 15 % check.
const AT_STRAIN_FLOOR: [&str; 3] = ["cotton", "wool", "leather"];
/// The highest of those floors (wool 0.263 %, cotton 0.259 %, leather
/// 0.226 %), with headroom.
const STRAIN_FLOOR: f32 = 0.0027;
/// Leather's in-plane shear at the default substeps is capped the same
/// way: its drop stays at about 1.39x Blender's (0.1488 mm vs 0.1067 mm).
const LEATHER_DROP_MAX: f32 = 0.00015;

/// Every preset against Blender's measurements, within the stated
/// tolerances (the known gaps held to their measured size).
#[test]
#[ignore = "minutes in release (256-substep cantilevers); the calibration proof, run in the cloth gate"]
fn presets_match_blender() {
    let rel = |a: f32, b: f32| (a - b).abs() / b;
    for r in &BLENDER {
        let p = fabric_preset(r.name).unwrap();
        let o = p.options();
        assert!(
            (DENSITY_PER_VERTEX_MASS * r.mass - p.density).abs() < 1e-6,
            "{}: density {} for Blender's {} kg",
            r.name,
            p.density,
            r.mass
        );
        if let Some(cant) = r.cant {
            let ours = our_cantilevers(&o, cant);
            eprintln!("{}: cantilevers {ours:?} vs Blender {cant:?}", r.name);
            for (k, &(_, theta)) in cant.iter().enumerate() {
                assert!(
                    (ours[k] - theta).abs() <= TOL_CANTILEVER_DEG,
                    "{}: cantilever {k} {}° vs Blender {theta}°",
                    r.name,
                    ours[k]
                );
            }
        }
        let strain = tensile(&o);
        eprintln!("{}: tensile strain {:.4} % (Blender {:.4} %)", r.name, strain * 100.0, r.strain * 100.0);
        if AT_STRAIN_FLOOR.contains(&r.name) {
            assert!(strain <= STRAIN_FLOOR, "{}: strain {strain} above the floor", r.name);
        } else {
            assert!(rel(strain, r.strain) <= TOL_STRAIN, "{}: strain {strain} vs {}", r.name, r.strain);
        }
        let drop = shear_drop(&o);
        eprintln!("{}: shear drop {:.4} mm (Blender {:.4} mm)", r.name, drop * 1e3, r.drop * 1e3);
        if r.name == "leather" {
            assert!(drop <= LEATHER_DROP_MAX, "leather: drop {drop}");
        } else {
            assert!(rel(drop, r.drop) <= TOL_DROP, "{}: drop {drop} vs {}", r.name, r.drop);
        }
        let rate = fall_rate(&o);
        eprintln!("{}: fall damping {rate:.4} /s (Blender {:.4} /s)", r.name, r.rate);
        assert!(rel(rate, r.rate) <= TOL_RATE, "{}: fall rate {rate} vs {}", r.name, r.rate);
    }
}

/// The benchmark's bending at its own operating point (`cloth::blender_material`
/// in meshforge-bench, before its `bend_correction`: `bend = ρ·|g|·0.022·s·h³/m`, Blender's default
/// bending 0.5 at its 0.3 kg vertex mass, our density 0.15) on the
/// cantilever strip of edge `h`, with gravity lowered so the strip bends
/// measurably: `g' = 9.81·(c_bench / c)³` for a nominal bending length `c`.
/// Gravity does not change the stiffness per substep, so this is the
/// bench's stiffness-to-mass ratio at its substeps.
/// `BF_CFG="h,l,c,substeps;..."`, `BF_FRAMES`, `BF_DIVIDE` (bend divided
/// by it), `BF_STIFF`; prints the tip angle every 960 frames.
#[test]
#[ignore]
fn bench_bend_factor_debug() {
    let cfg = std::env::var("BF_CFG").unwrap_or("0.01,0.1,0.045,32".into());
    let frames: u32 = std::env::var("BF_FRAMES").map_or(3840, |f| f.parse().unwrap());
    let factor: f32 = std::env::var("BF_DIVIDE").map_or(1.0, |f| f.parse().unwrap());
    // BF_STIFF r: r times the bench's bend over density (and r times the
    // gravity, so the same nominal c): r = 1 is the bench, where gravity
    // moves a vertex about 7e-9 m per substep, about one float step of its
    // position; r = 10 or 100 checks the result is not float-limited.
    let r: f32 = std::env::var("BF_STIFF").map_or(1.0, |f| f.parse().unwrap());
    for run in cfg.split(';') {
        let v: Vec<f32> = run.split(',').map(|x| x.trim().parse().unwrap()).collect();
        let (h, l, c, substeps) = (v[0], v[1], v[2], v[3] as u32);
        let (rho, s, m) = (0.15f32, 0.5f32, 0.3f32);
        let bend = r * rho * 9.81 * 0.022 * s * h.powi(3) / m / factor;
        let c_bench3 = 0.022 * s * h.powi(3) / m;
        let g = r * 9.81 * c_bench3 / c.powi(3);
        let nx = ((l + 0.02) / h).round() as u32;
        let ny = ((0.04 / h).round() as u32).max(2);
        let x0 = -0.02f32;
        let mesh = grid(nx, ny, |i, j| [x0 + i as f32 * h, 0.0, -0.02 + j as f32 * h]);
        let w = nx + 1;
        let pins: Vec<u32> = (0..mesh.num_vertices() as u32)
            .filter(|&k| x0 + (k % w) as f32 * h <= 1e-6)
            .collect();
        let o = ClothOptions {
            density: rho,
            bend,
            substeps,
            gravity: [0.0, -g, 0.0],
            ..ClothOptions::default()
        };
        let mut sim = ClothSim::new(&mesh, &pins, &o).unwrap();
        let lo = x0 + nx as f32 * h;
        for k in 1..=frames / 960 {
            sim.run(960, false, &[]).unwrap();
            let x = sim.positions();
            let (mut tx, mut ty) = (0.0f32, 0.0f32);
            for j in 0..=ny {
                let p = x[(j * w + nx) as usize];
                tx += p[0];
                ty += p[1];
            }
            let th = (-ty).atan2(tx);
            let cm = lo * ((th / 2.0).cos() / (8.0 * th.tan())).powf(1.0 / 3.0);
            println!(
                "BF h {h} l {lo:.4} c_nom {c} stiff {r} g {g:.3e} bend {bend:.3e} substeps {substeps} divide {factor} frame {} theta {:.2} c_meas {cm:.5} factor {:.3}",
                k * 960,
                th.to_degrees(),
                (cm / c).powi(3)
            );
        }
    }
}

/// A small sheet's sag (a figure for solver-order changes, not a check):
/// 1 m, 30 x 30 quads (3,660 stretch constraints, the small-cloth sweep),
/// horizontal, pinned at the two ends of one edge, default material, run
/// to rest (RMS 0.01 m/s) or 240 frames; prints the middle of the pinned
/// edge's drop as a percentage of the pins' distance.
/// `cargo test --release -p meshforge --lib small_sheet_sag_debug -- --ignored --nocapture`.
#[test]
#[ignore]
fn small_sheet_sag_debug() {
    let n = 30u32;
    let m = grid(n, n, |i, j| [-0.5 + i as f32 / n as f32, -0.5 + j as f32 / n as f32, 1.0]);
    let o = ClothOptions {
        gravity: [0.0, 0.0, -9.81],
        ..ClothOptions::default()
    };
    let x = settle(&m, &[0, n], &o, 240, 0.01);
    let mid = x[(n / 2) as usize];
    let sag = (x[0][2] - mid[2]) / length(sub(x[n as usize], x[0]));
    eprintln!("small sheet sag {:.3} % (middle of the pinned edge at z {:.5})", sag * 100.0, mid[2]);
    assert!(sag.is_finite());
}
