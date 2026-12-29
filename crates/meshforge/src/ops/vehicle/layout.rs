//! What a vehicle's shape is made of: the numbers of each style, the
//! sliders applied to them, and the curves and texture places every part
//! reads. All in the style's own metres; the finished vehicle is scaled to
//! its `length` at the end, so no slider meets a tiny or huge number.

use super::shell::{lerp, smooth, Curve, P2, P3};

/// A rectangle of the texture atlas, pixels: x, y, width, height.
pub(super) type Rect = [f32; 4];

/// Side of the square atlas, pixels.
pub(super) const ATLAS: f32 = 1024.0;

/// Places in the atlas.
pub(super) mod at {
    use super::Rect;
    pub const SIDE: Rect = [0.0, 0.0, 1024.0, 236.0];
    pub const TOP: Rect = [0.0, 240.0, 1024.0, 236.0];
    pub const FRONT: Rect = [0.0, 480.0, 304.0, 228.0];
    pub const REAR: Rect = [308.0, 480.0, 304.0, 228.0];
    pub const HEAD: Rect = [616.0, 480.0, 200.0, 112.0];
    pub const TAIL: Rect = [820.0, 480.0, 200.0, 112.0];
    pub const PLATE: Rect = [616.0, 596.0, 200.0, 52.0];
    pub const VENT: Rect = [820.0, 596.0, 200.0, 112.0];
    pub const DISC: Rect = [616.0, 652.0, 200.0, 56.0];
    pub const TREAD: Rect = [0.0, 716.0, 1024.0, 88.0];
    pub const WALL: Rect = [0.0, 808.0, 1024.0, 64.0];
    /// Plain white, with room for the smallest maps.
    pub const PLAIN: Rect = [0.0, 880.0, 440.0, 144.0];
    /// Windscreen (one half), rear window (one half), a side window.
    pub const PANES: [Rect; 3] = [
        [444.0, 880.0, 160.0, 144.0],
        [608.0, 880.0, 160.0, 144.0],
        [772.0, 880.0, 160.0, 144.0],
    ];
    pub const GLASS: Rect = [936.0, 880.0, 88.0, 96.0];
    /// A headlight's lens.
    pub const LENS: Rect = [936.0, 980.0, 88.0, 44.0];
}

/// One style's numbers, metres. `z` runs forward, `y` up from the ground.
#[derive(Clone, Debug)]
pub(super) struct Style {
    pub length: f32,
    /// Half the body's width.
    pub half: f32,
    /// Top of the roof.
    pub height: f32,
    /// Axles, front and rear.
    pub axle: P2,
    pub wheel_r: f32,
    pub wheel_w: f32,
    /// Underside of the body.
    pub floor: f32,
    /// Shoulder line `(z, y)`, rear to front.
    pub shoulder: Vec<P2>,
    /// How much the middle of the deck rises over the shoulder `(z, y)`.
    pub crown: Vec<P2>,
    /// Glass house: rear and front `z` at the belt and at the roof.
    pub belt_z: P2,
    pub roof_z: P2,
    /// Its half widths at the belt and at the roof.
    pub belt_half: f32,
    pub roof_half: f32,
    /// The side glass along the side, `(share, bottom, top)`, bottom and
    /// top as shares of the height from belt to roof edge: one outline over
    /// all panes. Every entry is a column of the near version.
    pub glass: Vec<P3>,
    /// Entries of `glass` the far version keeps.
    pub glass_far: Vec<usize>,
    /// Posts between the panes: the entry of `glass` each starts at.
    pub posts: Vec<usize>,
    /// Front edges of the doors and the last door's rear edge, `z`.
    pub doors: Vec<f32>,
}

pub(super) fn car() -> Style {
    Style {
        length: 4.6,
        half: 0.92,
        height: 1.43,
        axle: [1.42, -1.33],
        wheel_r: 0.345,
        wheel_w: 0.235,
        floor: 0.19,
        shoulder: vec![
            [-2.3, 0.90],
            [-1.95, 0.925],
            [-1.2, 0.93],
            [0.2, 0.905],
            [1.0, 0.87],
            [1.7, 0.80],
            [2.12, 0.70],
            [2.3, 0.655],
        ],
        crown: vec![
            [-2.3, 0.02],
            [-1.8, 0.045],
            [0.0, 0.05],
            [0.95, 0.075],
            [1.7, 0.07],
            [2.3, 0.035],
        ],
        belt_z: [-1.76, 1.0],
        roof_z: [-1.02, 0.10],
        belt_half: 0.785,
        roof_half: 0.60,
        glass: vec![
            [0.045, 0.06, 0.80],
            [0.095, 0.05, 0.875],
            [0.240, 0.05, 0.888],
            [0.395, 0.05, 0.893],
            [0.437, 0.05, 0.893],
            [0.600, 0.05, 0.890],
            [0.730, 0.05, 0.880],
            [0.748, 0.05, 0.878],
            [0.840, 0.05, 0.835],
            [0.900, 0.05, 0.720],
            [0.940, 0.07, 0.500],
        ],
        glass_far: vec![0, 3, 4, 8, 10],
        posts: vec![3, 6],
        doors: vec![0.86, -0.16, -1.08],
    }
}

/// The sliders, already checked.
#[derive(Clone, Copy, Debug)]
pub(super) struct Sliders {
    pub wheel: f32,
    pub cabin: f32,
    pub ride: f32,
}

/// A style with its sliders applied.
#[derive(Clone, Debug)]
pub(super) struct Lay {
    pub s: Style,
    /// Wheel radius.
    pub r: f32,
    /// Height of the axles above the ground.
    pub hub_y: f32,
    /// Body metres to the ground: `y` of the finished body is `y + lift`.
    pub lift: f32,
    /// Wheel arch: height of its centre in the body, and radius.
    pub arch_y: f32,
    pub arch_r: f32,
    /// Half width of the block of the side the arch sits in.
    pub block: f32,
    pub shoulder: Curve,
    pub crown: Curve,
    /// Roof height over the belt times the slider.
    pub cabin: f32,
    /// Far version: fewer steps everywhere.
    pub far: bool,
}

/// Room between tyre and arch.
const GAP: f32 = 0.055;

/// How much of the body's height over the ground `ride_height` scales, and
/// how far the body may come down, both as shares of that height.
const RIDE: f32 = 0.85;
const LOWEST: f32 = -0.58;

impl Lay {
    /// How far a wheel size alone lifts the body.
    fn grow(s: &Style, wheel: f32) -> f32 {
        (2.0 * (s.wheel_r * wheel - s.wheel_r)).max(-0.42 * s.floor)
    }

    /// The ride height below which the body comes no lower.
    pub fn lowest_ride(s: &Style, wheel: f32) -> f32 {
        1.0 + (LOWEST - Lay::grow(s, wheel) / s.floor) / RIDE
    }

    /// Inner wall of the wheel wells, `x`: larger wheels need more room to
    /// steer.
    pub fn well(&self) -> f32 {
        self.s.half - self.s.wheel_w - 0.17 - (0.5 * (self.r - self.s.wheel_r)).max(0.0)
    }

    pub fn new(s: Style, k: Sliders, far: bool) -> Lay {
        let r = s.wheel_r * k.wheel;
        // A larger wheel lifts the body so the arch top stays where it is;
        // a smaller one lowers it a little and the arch comes down too.
        let grow = Lay::grow(&s, k.wheel);
        let lift = (grow + (k.ride - 1.0) * s.floor * RIDE).max(LOWEST * s.floor);
        Lay {
            r,
            hub_y: r,
            lift,
            arch_y: r - grow,
            arch_r: r + GAP,
            block: r + GAP + 0.085,
            shoulder: Curve::new(&s.shoulder),
            crown: Curve::new(&s.crown),
            cabin: k.cabin,
            s,
            far,
        }
    }

    pub fn n(&self, near: usize, far: usize) -> usize {
        if self.far {
            far
        } else {
            near
        }
    }

    pub fn nose(&self) -> f32 {
        0.5 * self.s.length
    }

    /// Half width at `z`, before the nose and tail turn in: slightly
    /// barrelled.
    pub fn width(&self, z: f32) -> f32 {
        let t = z / self.nose();
        self.s.half * (1.0 - 0.035 * t * t)
    }

    /// Lower edge of the body: rises towards both ends.
    pub fn sill(&self, z: f32) -> f32 {
        let f = self.s.axle[0] + self.block;
        let r = self.s.axle[1] - self.block;
        self.s.floor
            + 0.045 * smooth(f, f + 0.25, z)
            + 0.07 * smooth(-r, 0.35 - r, -z)
    }

    /// Height of the deck (bonnet, boot) at `(x, z)`, `w` its half width.
    pub fn deck(&self, x: f32, z: f32, w: f32) -> f32 {
        let a = (x / w.max(1e-3)).abs().min(1.0);
        let l = self.nose();
        let end = smooth(0.0, 0.22, l - z) * smooth(0.0, 0.18, z + l);
        self.shoulder.at(z) + self.crown.at(z) * (1.0 - a * a) * lerp(0.35, 1.0, end)
    }

    /// Roof height (its middle).
    pub fn roof(&self) -> f32 {
        let belt = self.shoulder.at(0.0);
        belt + (self.s.height - belt) * self.cabin
    }

    // ---- Texture ----

    /// Pixels per metre of the side and top views.
    pub fn scale(&self) -> f32 {
        (at::SIDE[2] - 12.0) / self.s.length
    }

    pub fn side_px(&self, z: f32, y: f32) -> P2 {
        let k = self.scale();
        let ky = k.min((at::SIDE[3] - 8.0) / 0.98);
        [
            at::SIDE[0] + 6.0 + (self.nose() - z) * k,
            at::SIDE[1] + 4.0 + (1.08 - y).clamp(0.0, 0.98) * ky,
        ]
    }

    /// The `z` a column of pixels of the side view shows.
    pub fn side_z(&self, u: f32) -> f32 {
        self.nose() - (u - at::SIDE[0] - 6.0) / self.scale()
    }

    pub fn top_px(&self, x: f32, z: f32) -> P2 {
        let k = self.scale();
        [
            at::TOP[0] + 6.0 + (self.nose() - z) * k,
            at::TOP[1] + 4.0 + x.abs().min(1.0) * k.min((at::TOP[3] - 8.0) / 1.0),
        ]
    }

    fn end_px(&self, r: Rect, p: P3) -> P2 {
        let k = (r[2] - 8.0) / 1.05;
        [
            r[0] + 4.0 + p[0].abs().min(1.05) * k,
            r[1] + 4.0 + ((1.0 - p[1]) * k).clamp(0.0, r[3] - 8.0),
        ]
    }

    pub fn front_px(&self, p: P3) -> P2 {
        self.end_px(at::FRONT, p)
    }

    pub fn rear_px(&self, p: P3) -> P2 {
        self.end_px(at::REAR, p)
    }
}
