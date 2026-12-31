//! Ready-made vehicles: a car with a shaped body, sunk windows, lamps and
//! four separate wheels, from a few sliders.
//!
//! [`vehicle`] returns five objects: `body` and `wheel_front_left`,
//! `wheel_front_right`, `wheel_rear_left`, `wheel_rear_right`. The vehicle
//! stands on `y = 0` and faces `+Z` (glTF's front), so its left is `+X`;
//! each wheel turns about the `X` axis through the middle of its bounds.
//!
//! * Closed parts only, outward facing, UVs on every face, corner normals
//!   and vertex colours included.
//! * Four materials ([`VehicleMat`]) over one picture ([`vehicle_atlas`]),
//!   whose paintwork is white: the paint's colour is the vehicle's colour.
//! * Everything is worked out in the style's own metres and scaled to
//!   `length` at the end; the sliders are factors with narrow ranges.
//! * Deterministic: plain `f32` arithmetic and `libm`, no threads.

mod cabin;
mod extra;
mod layout;
mod paint;
mod parts;
mod shell;
mod styles;
mod tub;
mod wheel;

use super::ShapeError;
use layout::{Build, Lay, Sliders, ATLAS};
use shell::{add, smooth, Shell, Uv, P2, P3};

pub use shell::Mat as VehicleMat;

/// Which vehicle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VehicleStyle {
    /// A saloon car (default).
    #[default]
    Car,
    /// Four doors and an open bed.
    Pickup,
    /// A delivery van.
    Van,
    /// A city bus.
    Bus,
    /// A box truck.
    Truck,
    /// A low sports car.
    Sports,
    /// A farm tractor.
    Tractor,
}

impl VehicleStyle {
    /// Every style.
    pub const ALL: [VehicleStyle; 7] = [
        VehicleStyle::Car,
        VehicleStyle::Pickup,
        VehicleStyle::Van,
        VehicleStyle::Bus,
        VehicleStyle::Truck,
        VehicleStyle::Sports,
        VehicleStyle::Tractor,
    ];

    /// Its name in commands.
    pub fn name(self) -> &'static str {
        match self {
            VehicleStyle::Car => "car",
            VehicleStyle::Pickup => "pickup",
            VehicleStyle::Van => "van",
            VehicleStyle::Bus => "bus",
            VehicleStyle::Truck => "truck",
            VehicleStyle::Sports => "sports",
            VehicleStyle::Tractor => "tractor",
        }
    }

    fn numbers(self) -> layout::Style {
        match self {
            VehicleStyle::Car => styles::car(),
            VehicleStyle::Pickup => styles::pickup(),
            VehicleStyle::Van => styles::van(),
            VehicleStyle::Bus => styles::bus(),
            VehicleStyle::Truck => styles::truck(),
            VehicleStyle::Sports => styles::sports(),
            VehicleStyle::Tractor => styles::tractor(),
        }
    }

    /// Default length, metres.
    pub fn length(self) -> f32 {
        self.numbers().length
    }
}

/// Parameters of [`vehicle`].
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleParams {
    /// Which vehicle.
    pub style: VehicleStyle,
    /// Bumper to bumper, metres, 0.05..=100 (default: the style's); width
    /// and height follow.
    pub length: Option<f32>,
    /// Where the middle of the ground contact goes (default origin).
    pub center: P3,
    /// Wheel radius as a factor, 0.75..=1.35 (default 1).
    pub wheel_size: f32,
    /// Height of the glass house as a factor, 0.7..=1.4 (default 1).
    pub cabin_height: f32,
    /// Room under the body as a factor, 0.7..=2.5 (default 1).
    pub ride_height: f32,
    /// Picks the wheel design (and, in the command, the default colour).
    pub seed: u32,
    /// Rails and bars on the roof.
    pub roof_rack: bool,
    /// A wing on the boot.
    pub spoiler: bool,
    /// A fifth wheel lying on the roof.
    pub spare_wheel: bool,
    /// The version for far away: about a quarter of the triangles.
    pub far: bool,
}

impl Default for VehicleParams {
    fn default() -> Self {
        VehicleParams {
            style: VehicleStyle::Car,
            length: None,
            center: [0.0; 3],
            wheel_size: 1.0,
            cabin_height: 1.0,
            ride_height: 1.0,
            seed: 0,
            roof_rack: false,
            spoiler: false,
            spare_wheel: false,
            far: false,
        }
    }
}

/// One object of a vehicle. Per-corner lists follow the faces.
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleObject {
    /// `body`, `wheel_front_left`, ...
    pub name: &'static str,
    /// The point it turns about: a wheel's hub, for the body the middle of
    /// the vehicle's place on the ground. The same near and far.
    pub pivot: P3,
    /// Vertices, placed.
    pub positions: Vec<P3>,
    /// Faces, counter-clockwise from outside.
    pub faces: Vec<Vec<u32>>,
    /// Corner normals.
    pub normals: Vec<Vec<P3>>,
    /// Corner UVs (`v` down, as in glTF).
    pub uvs: Vec<Vec<P2>>,
    /// Corner colours, linear: the colour of plastic, rubber and metal,
    /// and soft shading on the paintwork.
    pub colors: Vec<Vec<P3>>,
    /// Material of each face.
    pub materials: Vec<VehicleMat>,
    /// Part names.
    pub tags: Vec<&'static str>,
    /// Per face: index into `tags`.
    pub face_tag: Vec<u8>,
}

/// Smallest and largest `length`, metres.
pub const VEHICLE_LENGTH: [f32; 2] = [0.05, 100.0];
/// Range of `wheel_size`.
pub const VEHICLE_WHEEL: [f32; 2] = [0.75, 1.35];
/// Range of `cabin_height`.
pub const VEHICLE_CABIN: [f32; 2] = [0.7, 1.4];
/// Range of `ride_height`.
pub const VEHICLE_RIDE: [f32; 2] = [0.7, 2.5];

fn check(p: &VehicleParams) -> Result<f32, ShapeError> {
    let range = |field: &str, x: f32, [lo, hi]: [f32; 2], unit: &str, hint: &str| {
        if x.is_finite() && (lo..=hi).contains(&x) {
            return Ok(());
        }
        Err(ShapeError::new(
            field,
            format!("must be {lo}..={hi}, got {x}"),
            format!("{unit}, {lo} to {hi}"),
            hint,
        ))
    };
    let length = p.length.unwrap_or(p.style.length());
    range("length", length, VEHICLE_LENGTH, "metres", "leave it out for a life-size vehicle")?;
    let k = "a factor: 1 is the style's own";
    range("wheel_size", p.wheel_size, VEHICLE_WHEEL, "a factor", k)?;
    range("cabin_height", p.cabin_height, VEHICLE_CABIN, "a factor", k)?;
    range("ride_height", p.ride_height, VEHICLE_RIDE, "a factor", k)?;
    // Beyond this small parts would round away.
    let far = 500.0 * length;
    for (i, &c) in p.center.iter().enumerate() {
        if !c.is_finite() || c.abs() > far {
            return Err(ShapeError::new(
                format!("center[{i}]"),
                format!("must be within {far} m (500 lengths) of the origin, got {c}"),
                "[x, y, z] in metres",
                "build it near the origin and place it in the game",
            ));
        }
    }
    Ok(length)
}

fn lay(p: &VehicleParams) -> Lay {
    let k = Sliders {
        wheel: p.wheel_size,
        cabin: p.cabin_height,
        ride: p.ride_height,
    };
    Lay::new(p.style.numbers(), k, p.far)
}

/// The lowest `ride_height` that changes anything at this `wheel_size`: the
/// body never comes nearer to the ground, so a smaller value builds the same
/// vehicle. At most 0.82, and 0.7 (the start of the range) from a
/// `wheel_size` of about 0.91.
pub fn lowest_vehicle_ride(p: &VehicleParams) -> f32 {
    Lay::lowest_ride(&p.style.numbers(), p.wheel_size).max(VEHICLE_RIDE[0])
}

/// Builds a vehicle: `body` first, then its wheels.
pub fn vehicle(p: &VehicleParams) -> Result<Vec<VehicleObject>, ShapeError> {
    let length = check(p)?;
    let l = lay(p);
    let k = length / l.s.length;
    let mut b = Shell::default();
    if l.s.arches > 0 {
        let t = tub::tub(&mut b, &l);
        let c = cabin::cabin(&mut b, &l);
        parts::parts(&mut b, &l, &t, &c);
    }
    match l.s.build {
        Build::Car => {}
        Build::Sports => extra::sports(&mut b, &l),
        Build::Van => extra::van(&mut b, &l),
        Build::Pickup => extra::pickup(&mut b, &l),
        Build::Bus => extra::bus(&mut b, &l),
        Build::Truck => extra::truck(&mut b, &l),
        Build::Tractor => extra::tractor(&mut b, &l),
    }
    if p.roof_rack {
        parts::rack(&mut b, &l);
    }
    if p.spoiler {
        parts::spoiler(&mut b, &l);
    }
    if p.spare_wheel {
        parts::spare(&mut b, &l, p.seed, p.roof_rack);
    }
    let floor = l.s.floor;
    let shade = |p: P3| 0.66 + 0.34 * smooth(floor - 0.05, floor + 0.36, p[1]);
    let put = |q: P3| add(p.center, q, k);
    let mut out = vec![surface("body", &b, &l, shade, |q| {
        put([q[0], q[1] + l.lift, q[2]])
    })];
    out[0].pivot = p.center;
    let detail = if p.far {
        wheel::Detail::Far
    } else {
        wheel::Detail::Near
    };
    let spec = |i: usize| wheel::Spec {
        r: l.radius(i),
        w: l.s.wheel_w * [1.0, l.s.rear_wheel[1]][i],
        rim: l.s.rim,
        twin: l.s.twin && i == 1,
        pale: l.s.build != Build::Car,
    };
    let turned = |i: usize| {
        let mut w = Shell::default();
        wheel::wheel(&mut w, spec(i), p.seed, detail);
        w
    };
    let mut w = turned(0);
    let names = [
        "wheel_front_left",
        "wheel_front_right",
        "wheel_rear_left",
        "wheel_rear_right",
    ];
    for (i, name) in names.into_iter().enumerate() {
        let (right, axle) = (i % 2 == 1, i / 2);
        if i == 2 && spec(1) != spec(0) {
            w = turned(1);
        }
        let x = l.s.outer[axle] - 0.5 * l.wheel_wide(axle) - 0.012;
        let mut one = w.clone();
        if right {
            one.map_since(0, |p| [-p[0], p[1], p[2]]);
            one.flip_since(0);
        }
        let c = [if right { -x } else { x }, l.radius(axle), l.s.axle[axle]];
        let mut o = surface(name, &one, &l, |_| 1.0, |q| put(add(q, c, 1.0)));
        o.pivot = put(c);
        out.push(o);
    }
    Ok(out)
}

/// Faces [`vehicle`] would make. It builds the vehicle: no parameter
/// changes its size by more than the optional parts, a few thousand faces
/// at most. `None` when the parameters are invalid.
pub fn predict_vehicle_faces(p: &VehicleParams) -> Option<u64> {
    let v = vehicle(p).ok()?;
    Some(v.iter().map(|o| o.faces.len() as u64).sum())
}

/// Side of the picture [`vehicle_atlas`] paints, pixels.
pub const VEHICLE_ATLAS: u32 = ATLAS as u32;

/// The vehicle's base colour picture, sRGB RGBA, row by row from the top.
/// The far version shares the near one's.
pub fn vehicle_atlas(p: &VehicleParams) -> Result<Vec<[u8; 4]>, ShapeError> {
    check(p)?;
    Ok(paint::atlas(&lay(p)))
}

/// Side of the picture [`vehicle_metal`] paints, pixels.
pub const VEHICLE_METAL: u32 = 256;

/// The trim's metallic-roughness picture (roughness in G, metallic in B):
/// bright metal where the atlas has its metal patch, rough elsewhere.
pub fn vehicle_metal() -> Vec<[u8; 4]> {
    let n = VEHICLE_METAL as usize;
    let k = ATLAS / VEHICLE_METAL as f32;
    let r = layout::at::DISC;
    (0..n * n)
        .map(|i| {
            let (x, y) = (((i % n) as f32 + 0.5) * k, ((i / n) as f32 + 0.5) * k);
            let on = x > r[0] && x < r[0] + r[2] && y > r[1] && y < r[1] + r[3];
            if on {
                [255, 82, 235, 255]
            } else {
                [255, 190, 0, 255]
            }
        })
        .collect()
}

/// Works out a shell's normals, UVs and vertex colours; `place` moves it
/// (scaled and shifted only, so normals stay).
fn surface(
    name: &'static str,
    b: &Shell,
    l: &Lay,
    shade: impl Fn(P3) -> f32,
    place: impl Fn(P3) -> P3,
) -> VehicleObject {
    let normals = b.normals();
    let mut uvs = Vec::new();
    let mut colors = Vec::new();
    for f in &b.faces {
        let n = b.area(f);
        uvs.push(
            f.v.iter()
                .enumerate()
                .map(|(i, &v)| {
                    let p = b.pos[v as usize];
                    let q = match f.look.uv {
                        Uv::Side => l.side_px(p[2], p[1]),
                        Uv::Top => l.top_px(p[0], p[2]),
                        Uv::Front => l.front_px(p),
                        Uv::Rear => l.rear_px(p),
                        Uv::Given => f.px[i],
                        Uv::Flat(r, s) => {
                            let s = s * l.s.grain;
                            let a = n.map(f32::abs);
                            let x = p[0];
                            let q = if a[1] >= a[0] && a[1] >= a[2] {
                                [x, -p[2]]
                            } else if a[0] >= a[2] {
                                [p[2], -p[1]]
                            } else {
                                [x, -p[1]]
                            };
                            [
                                (r[0] + 0.5 * r[2] + q[0] * s).clamp(r[0] + 3.0, r[0] + r[2] - 3.0),
                                (r[1] + 0.5 * r[3] + (q[1] + 0.6) * s)
                                    .clamp(r[1] + 3.0, r[1] + r[3] - 3.0),
                            ]
                        }
                    };
                    [q[0] / ATLAS, q[1] / ATLAS]
                })
                .collect(),
        );
        colors.push(
            f.v.iter()
                .map(|&v| {
                    let s = shade(b.pos[v as usize]);
                    f.look.color.map(|c| c * s)
                })
                .collect(),
        );
    }
    let mut tags: Vec<&'static str> = Vec::new();
    let face_tag = b
        .faces
        .iter()
        .map(|f| {
            let t = f.look.tag;
            tags.iter().position(|x| *x == t).unwrap_or_else(|| {
                tags.push(t);
                tags.len() - 1
            }) as u8
        })
        .collect();
    VehicleObject {
        name,
        pivot: [0.0; 3],
        positions: b.pos.iter().map(|&p| place(p)).collect(),
        faces: b.faces.iter().map(|f| f.v.clone()).collect(),
        normals,
        uvs,
        colors,
        materials: b.faces.iter().map(|f| f.look.mat).collect(),
        tags,
        face_tag,
    }
}

#[cfg(test)]
mod tests;
