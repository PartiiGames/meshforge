//! What a vehicle's shape is made of: the numbers of each style, the
//! sliders applied to them, and the curves and texture places every part
//! reads. All in the style's own metres; the finished vehicle is scaled to
//! its `length` at the end, so no slider meets a tiny or huge number.

use super::shell::{lerp, smooth, Curve, P2, P3};
use super::wheel::Rim;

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

/// Which parts a style has besides body, cabin and wheels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Build {
    /// Exhausts, reflectors, an aerial.
    Car,
    Sports,
    /// An open bed.
    Pickup,
    Van,
    /// Doors, a sign, units on the roof.
    Bus,
    /// A frame with a box behind the cab.
    Truck,
    /// No lower body: a bonnet and an engine on their axles.
    Tractor,
}

/// How the tail opens (painted).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rear {
    /// A boot lid.
    Lid,
    /// A flap over the whole width.
    Gate,
    /// Two doors.
    Doors,
    Plain,
}

/// One style's numbers, metres. `z` runs forward, `y` up from the ground.
/// Pairs are front and rear unless they say otherwise.
#[derive(Clone, Debug)]
pub(super) struct Style {
    pub build: Build,
    pub length: f32,
    /// Half the body's width.
    pub half: f32,
    /// Top of the roof.
    pub height: f32,
    /// Axles, front and rear.
    pub axle: P2,
    pub wheel_r: f32,
    pub wheel_w: f32,
    /// The rear wheels' radius and width, as factors.
    pub rear_wheel: P2,
    /// How far out the wheels reach.
    pub outer: P2,
    pub rim: Rim,
    /// Two tyres side by side at the rear.
    pub twin: bool,
    /// Underside of the body.
    pub floor: f32,
    /// How high the posts over the axles reach.
    pub post: P2,
    /// Axles that stand in arches of the lower body, from the front.
    pub arches: usize,
    /// Rear end of the lower body, `z`.
    pub tail: f32,
    /// Exponent of nose and tail in plan: larger is squarer.
    pub blunt: P2,
    /// Length of the bent part of nose and tail; what is left to the wheels
    /// runs straight.
    pub bend: P2,
    /// Rows of the lower body: share of the height, and how far the skin
    /// lies inside the widest line on the side, at the nose and at the tail.
    pub rows: [[f32; 4]; 12],
    /// Columns of a tail light, near and far.
    pub tail_cols: [usize; 2],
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
    /// Entries of `glass` that start a closed, painted stretch.
    pub blank: Vec<usize>,
    /// Behind this share posts stand upright; 0: they lean with the ends.
    pub upright: f32,
    /// Side windows that show a seat.
    pub seats: usize,
    /// A bright line under the side glass.
    pub chrome: bool,
    /// One low, tall opening in the nose instead of a grille under the bonnet.
    pub mouth: bool,
    /// Front edges of the doors and the last door's rear edge, `z`.
    pub doors: Vec<f32>,
    /// Where the doors' edges bend in.
    pub door_y: f32,
    /// Painted flaps on the side: `z` from, to, `y` from, to.
    pub hatches: Vec<[f32; 4]>,
    /// The side view of the atlas: its top `y`, and the height it shows.
    pub map: P2,
    /// Half the width the top view shows.
    pub map_half: f32,
    /// Front and rear view: half the width, and the top `y`.
    pub map_end: P2,
    /// How far up the dark foot of the body goes: nose, tail, side.
    pub dark: [f32; 3],
    pub rear: Rear,
    /// Thickness of a slab on top of the cabin.
    pub slab: f32,
    /// How far the glass house reaches down into the body, a share of its
    /// height: deeper where the body's upper edge dips.
    pub foot: f32,
    /// Size of the door mirrors.
    pub mirror: f32,
    /// Pixels per metre of the plain patches of the atlas, as a factor: a
    /// large vehicle must fit them too.
    pub grain: f32,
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
/// Room between twin tyres.
pub(super) const TWIN: f32 = 0.03;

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
        let more = |a: f32, b: f32| (0.5 * (a - b)).max(0.0);
        // 0.345: the car's own.
        self.s.half - self.s.wheel_w - 0.17 - more(self.r, self.s.wheel_r) - more(self.s.wheel_r, 0.345)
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

    /// Radius of the front (0) or rear (1) wheels.
    pub fn radius(&self, i: usize) -> f32 {
        self.r * [1.0, self.s.rear_wheel[0]][i]
    }

    /// Height of an axle over the body's own zero.
    pub fn hub(&self, i: usize) -> f32 {
        self.radius(i) - self.lift
    }

    /// Width of one wheel, with both its tyres.
    pub fn wheel_wide(&self, i: usize) -> f32 {
        let w = self.s.wheel_w * [1.0, self.s.rear_wheel[1]][i];
        if self.s.twin && i == 1 {
            2.0 * w + TWIN
        } else {
            w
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

    /// Where things on the roof stand.
    pub fn top(&self) -> f32 {
        self.roof() + self.s.slab
    }

    /// Height at a share of the way from belt to roof.
    pub fn at_cabin(&self, t: f32) -> f32 {
        let belt = self.shoulder.at(0.0);
        lerp(belt, self.roof(), t)
    }

    // ---- Texture ----

    /// Pixels per metre of the side and top views.
    pub fn scale(&self) -> f32 {
        (at::SIDE[2] - 12.0) / self.s.length
    }

    pub fn side_px(&self, z: f32, y: f32) -> P2 {
        let k = self.scale();
        let [top, span] = self.s.map;
        let ky = k.min((at::SIDE[3] - 8.0) / span);
        [
            at::SIDE[0] + 6.0 + (self.nose() - z) * k,
            at::SIDE[1] + 4.0 + (top - y).clamp(0.0, span) * ky,
        ]
    }

    /// The `z` a column of pixels of the side view shows.
    pub fn side_z(&self, u: f32) -> f32 {
        self.nose() - (u - at::SIDE[0] - 6.0) / self.scale()
    }

    pub fn top_px(&self, x: f32, z: f32) -> P2 {
        let (k, w) = (self.scale(), self.s.map_half);
        [
            at::TOP[0] + 6.0 + (self.nose() - z) * k,
            at::TOP[1] + 4.0 + x.abs().min(w) * k.min((at::TOP[3] - 8.0) / w),
        ]
    }

    /// Pixels per metre of the front and rear views.
    pub fn end_scale(&self) -> f32 {
        (at::FRONT[2] - 8.0) / self.s.map_end[0]
    }

    fn end_px(&self, r: Rect, p: P3) -> P2 {
        let k = self.end_scale();
        let [half, top] = self.s.map_end;
        [
            r[0] + 4.0 + p[0].abs().min(half) * k,
            r[1] + 4.0 + ((top - p[1]) * k).clamp(0.0, r[3] - 8.0),
        ]
    }

    pub fn front_px(&self, p: P3) -> P2 {
        self.end_px(at::FRONT, p)
    }

    pub fn rear_px(&self, p: P3) -> P2 {
        self.end_px(at::REAR, p)
    }
}
