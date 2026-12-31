//! The numbers of each style, metres.

use super::layout::{Build, Rear, Style};
use super::wheel::Rim;

/// See [`Style::rows`]. The car's side bulges a little over the sill, runs
/// in, and comes out again under one crease (row 8) that passes over both
/// arches, from the top of the headlight to the top of the tail light. Row 2
/// is the sill line low on the doors. At the tail, row 4 to 5 is the ledge
/// on top of the bumper.
const CAR: [[f32; 4]; 12] = [
    [0.0, 0.085, 0.13, 0.095],
    [0.035, 0.038, 0.050, 0.030],
    [0.19, 0.0, 0.0, 0.004],
    [0.33, 0.022, 0.004, 0.0],
    [0.50, 0.017, 0.016, 0.0],
    [0.58, 0.015, 0.036, 0.046],
    [0.74, 0.010, 0.054, 0.050],
    [0.86, 0.006, 0.078, 0.050],
    [0.90, 0.0, 0.090, 0.044],
    [0.96, 0.042, 0.116, 0.056],
    [0.985, 0.068, 0.142, 0.074],
    [1.0, 0.100, 0.178, 0.115],
];

/// A low wedge: the nose slopes back from a splitter.
const SPORTS: [[f32; 4]; 12] = [
    [0.0, 0.060, 0.015, 0.150],
    [0.04, 0.030, 0.0, 0.085],
    [0.18, 0.0, 0.012, 0.030],
    [0.36, 0.030, 0.020, 0.0],
    [0.50, 0.024, 0.036, 0.0],
    [0.57, 0.020, 0.058, 0.040],
    [0.70, 0.013, 0.110, 0.046],
    [0.84, 0.006, 0.185, 0.050],
    [0.90, 0.0, 0.225, 0.046],
    [0.96, 0.045, 0.285, 0.030],
    [0.985, 0.080, 0.330, 0.024],
    [1.0, 0.130, 0.385, 0.040],
];

/// Upright, with a bumper that stands out.
const PICKUP: [[f32; 4]; 12] = [
    [0.0, 0.075, 0.110, 0.060],
    [0.035, 0.034, 0.030, 0.016],
    [0.15, 0.0, 0.0, 0.0],
    [0.29, 0.020, 0.0, 0.0],
    [0.36, 0.016, 0.014, 0.012],
    [0.42, 0.014, 0.060, 0.062],
    [0.64, 0.010, 0.064, 0.058],
    [0.83, 0.006, 0.076, 0.056],
    [0.90, 0.0, 0.086, 0.054],
    [0.955, 0.014, 0.108, 0.056],
    [0.985, 0.030, 0.136, 0.062],
    [1.0, 0.055, 0.175, 0.078],
];

/// A short sloping bonnet over a deep bumper.
const VAN: [[f32; 4]; 12] = [
    [0.0, 0.070, 0.110, 0.060],
    [0.035, 0.034, 0.036, 0.016],
    [0.15, 0.0, 0.0, 0.0],
    [0.28, 0.020, 0.004, 0.0],
    [0.40, 0.016, 0.022, 0.006],
    [0.47, 0.014, 0.050, 0.026],
    [0.63, 0.010, 0.082, 0.028],
    [0.79, 0.006, 0.122, 0.030],
    [0.88, 0.0, 0.150, 0.030],
    [0.95, 0.012, 0.185, 0.034],
    [0.985, 0.024, 0.215, 0.040],
    [1.0, 0.042, 0.250, 0.052],
];

/// Flat all round.
const BUS: [[f32; 4]; 12] = [
    [0.0, 0.050, 0.070, 0.050],
    [0.035, 0.018, 0.018, 0.012],
    [0.15, 0.0, 0.0, 0.0],
    [0.27, 0.008, 0.0, 0.0],
    [0.33, 0.006, 0.006, 0.006],
    [0.37, 0.006, 0.020, 0.012],
    [0.50, 0.005, 0.024, 0.013],
    [0.66, 0.003, 0.030, 0.015],
    [0.86, 0.0, 0.036, 0.016],
    [0.95, 0.006, 0.044, 0.020],
    [0.985, 0.014, 0.052, 0.026],
    [1.0, 0.030, 0.066, 0.036],
];

pub(super) fn car() -> Style {
    Style {
        build: Build::Car,
        length: 4.6,
        half: 0.92,
        height: 1.43,
        axle: [1.42, -1.33],
        wheel_r: 0.345,
        wheel_w: 0.235,
        rear_wheel: [1.0, 1.0],
        outer: [0.92, 0.92],
        rim: Rim::Alloy,
        twin: false,
        floor: 0.19,
        post: [0.19 + 0.08, 0.19 + 0.08],
        arches: 2,
        tail: -2.3,
        blunt: [2.7, 3.0],
        bend: [9.0, 9.0],
        rows: CAR,
        tail_cols: [4, 3],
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
        blank: vec![],
        upright: 0.0,
        seats: 2,
        chrome: true,
        mouth: false,
        doors: vec![0.86, -0.16, -1.08],
        door_y: 0.62,
        hatches: vec![],
        map: [1.08, 0.98],
        map_half: 1.0,
        map_end: [1.05, 1.0],
        dark: [0.052; 3],
        rear: Rear::Lid,
        slab: 0.0,
        foot: -0.16,
        mirror: 1.0,
        grain: 1.0,
    }
}

/// Long bonnet, low roof far back, wide wheels.
pub(super) fn sports() -> Style {
    Style {
        build: Build::Sports,
        grain: 0.9,
        length: 4.4,
        half: 0.96,
        height: 1.18,
        axle: [1.30, -1.26],
        wheel_r: 0.355,
        wheel_w: 0.27,
        outer: [0.96, 0.96],
        floor: 0.13,
        post: [0.21, 0.21],
        tail: -2.2,
        blunt: [2.5, 3.2],
        rows: SPORTS,
        shoulder: vec![
            [-2.2, 0.90],
            [-1.95, 0.905],
            [-1.25, 0.905],
            [-0.35, 0.825],
            [0.45, 0.815],
            [1.28, 0.850],
            [1.75, 0.735],
            [2.2, 0.53],
        ],
        crown: vec![
            [-2.2, 0.0],
            [-1.5, 0.01],
            [0.0, 0.02],
            [0.8, 0.0],
            [1.3, -0.055],
            [2.2, 0.02],
        ],
        belt_z: [-1.86, 0.80],
        roof_z: [-0.86, -0.06],
        belt_half: 0.735,
        roof_half: 0.53,
        glass: vec![
            [0.045, 0.07, 0.72],
            [0.110, 0.05, 0.86],
            [0.260, 0.05, 0.885],
            [0.430, 0.05, 0.888],
            [0.465, 0.05, 0.888],
            [0.560, 0.05, 0.86],
            [0.660, 0.06, 0.72],
            [0.740, 0.09, 0.46],
        ],
        glass_far: vec![0, 3, 4, 7],
        posts: vec![3],
        seats: 1,
        chrome: false,
        doors: vec![0.62, -0.60],
        door_y: 0.55,
        map: [0.98, 0.90],
        dark: [0.060, 0.052, 0.085],
        mouth: true,
        foot: -0.36,
        mirror: 0.85,
        ..car()
    }
}

/// Four doors and an open bed.
pub(super) fn pickup() -> Style {
    Style {
        build: Build::Pickup,
        length: 5.4,
        half: 0.97,
        height: 1.87,
        axle: [1.70, -1.62],
        wheel_r: 0.405,
        wheel_w: 0.27,
        outer: [0.97, 0.97],
        floor: 0.37,
        post: [0.45, 0.45],
        tail: -2.7,
        blunt: [3.6, 5.0],
        bend: [0.42, 0.26],
        rows: PICKUP,
        tail_cols: [2, 2],
        shoulder: vec![
            [-2.7, 1.215],
            [-1.0, 1.215],
            [0.6, 1.20],
            [1.2, 1.175],
            [2.2, 1.125],
            [2.7, 1.075],
        ],
        crown: vec![
            [-1.0, 0.0],
            [0.6, 0.03],
            [1.2, 0.06],
            [2.2, 0.055],
            [2.7, 0.03],
        ],
        belt_z: [-0.86, 1.30],
        roof_z: [-0.74, 0.52],
        belt_half: 0.87,
        roof_half: 0.70,
        glass: vec![
            [0.095, 0.06, 0.80],
            [0.160, 0.05, 0.880],
            [0.500, 0.05, 0.888],
            [0.545, 0.05, 0.888],
            [0.740, 0.05, 0.885],
            [0.910, 0.05, 0.880],
            [0.950, 0.05, 0.860],
        ],
        glass_far: vec![0, 2, 3, 6],
        posts: vec![2],
        upright: 0.5,
        chrome: false,
        doors: vec![1.13, 0.10, -0.83],
        door_y: 0.85,
        map: [1.30, 1.00],
        map_end: [1.16, 1.22],
        dark: [0.29, 0.28, 0.075],
        rear: Rear::Gate,
        mirror: 1.25,
        grain: 0.8,
        ..car()
    }
}

/// A delivery van: glass in front only, a sliding door, two rear doors.
pub(super) fn van() -> Style {
    Style {
        build: Build::Van,
        length: 5.2,
        half: 0.98,
        height: 2.22,
        axle: [1.70, -1.52],
        wheel_r: 0.355,
        wheel_w: 0.235,
        outer: [0.98, 0.98],
        floor: 0.25,
        post: [0.33, 0.33],
        tail: -2.6,
        blunt: [2.9, 5.0],
        bend: [9.0, 0.26],
        rows: VAN,
        tail_cols: [2, 2],
        shoulder: vec![
            [-2.6, 1.17],
            [1.0, 1.17],
            [1.6, 1.13],
            [2.1, 1.03],
            [2.6, 0.88],
        ],
        crown: vec![[-2.6, 0.0], [1.2, 0.03], [2.1, 0.07], [2.6, 0.04]],
        belt_z: [-2.51, 1.92],
        roof_z: [-2.44, 1.00],
        belt_half: 0.925,
        roof_half: 0.80,
        glass: vec![
            [0.030, 0.06, 0.66],
            [0.075, 0.05, 0.835],
            [0.150, 0.05, 0.850],
            [0.245, 0.05, 0.850],
            [0.262, 0.05, 0.875],
            [0.500, 0.05, 0.875],
            [0.750, 0.05, 0.875],
            [0.975, 0.05, 0.875],
        ],
        glass_far: vec![0, 3, 4, 7],
        posts: vec![3],
        blank: vec![4, 5, 6],
        upright: 0.262,
        chrome: false,
        doors: vec![1.36, 0.42],
        door_y: 0.85,
        hatches: vec![[-0.78, 0.36, 0.40, 1.98]],
        map: [2.30, 2.05],
        map_end: [1.27, 1.18],
        dark: [0.30, 0.24, 0.075],
        rear: Rear::Doors,
        mirror: 1.45,
        grain: 0.8,
        ..car()
    }
}

/// A city bus.
pub(super) fn bus() -> Style {
    let mut glass = vec![[0.012, 0.05, 0.84]];
    let mut posts = Vec::new();
    // Seven panes, a post between each two.
    for i in 1..7 {
        let q = 0.012 + 0.976 * i as f32 / 7.0;
        posts.push(glass.len());
        glass.push([q - 0.004, 0.05, 0.84]);
        glass.push([q + 0.004, 0.05, 0.84]);
    }
    glass.push([0.988, 0.05, 0.84]);
    Style {
        build: Build::Bus,
        length: 10.4,
        half: 1.25,
        height: 3.02,
        axle: [2.62, -2.55],
        wheel_r: 0.48,
        wheel_w: 0.29,
        outer: [1.25, 1.25],
        rim: Rim::Steel,
        floor: 0.34,
        post: [0.42, 0.42],
        tail: -5.2,
        blunt: [3.0, 4.0],
        bend: [0.46, 0.34],
        rows: BUS,
        tail_cols: [2, 2],
        shoulder: vec![[-5.2, 1.27], [5.2, 1.27]],
        crown: vec![[-5.2, 0.0], [5.2, 0.0]],
        belt_z: [-5.11, 5.09],
        roof_z: [-5.06, 4.96],
        belt_half: 1.205,
        roof_half: 1.165,
        // Two posts.
        glass_far: vec![0, 3, 4, 9, 10, 13],
        glass,
        posts,
        upright: 0.05,
        seats: 0,
        chrome: false,
        doors: vec![],
        hatches: vec![
            [3.32, 4.55, 0.44, 0.96],
            [0.10, 1.30, 0.44, 0.96],
            [-1.15, 0.05, 0.44, 0.96],
            [-4.70, -3.45, 0.44, 1.10],
        ],
        map: [1.36, 1.10],
        map_half: 1.28,
        map_end: [1.36, 1.34],
        dark: [0.24, 0.24, 0.07],
        rear: Rear::Plain,
        grain: 0.3,
        ..car()
    }
}

/// A box truck: a short cab over the front axle, a box on a frame.
pub(super) fn truck() -> Style {
    Style {
        build: Build::Truck,
        length: 7.0,
        half: 1.06,
        height: 2.46,
        axle: [2.50, -1.80],
        wheel_r: 0.44,
        wheel_w: 0.25,
        outer: [1.06, 1.14],
        rim: Rim::Steel,
        twin: true,
        floor: 0.46,
        post: [0.54, 0.84],
        arches: 1,
        tail: 1.56,
        blunt: [3.0, 6.0],
        bend: [0.32, 0.14],
        rows: BUS,
        tail_cols: [0, 0],
        shoulder: vec![[1.56, 1.42], [3.0, 1.40], [3.5, 1.33]],
        crown: vec![[1.56, 0.0], [3.0, 0.02], [3.5, 0.02]],
        belt_z: [1.60, 3.36],
        roof_z: [1.66, 2.98],
        belt_half: 1.025,
        roof_half: 0.90,
        glass: vec![
            [0.060, 0.06, 0.80],
            [0.160, 0.05, 0.86],
            [0.420, 0.05, 0.875],
            [0.700, 0.05, 0.875],
            [0.740, 0.05, 0.875],
        ],
        glass_far: vec![0, 3, 4],
        posts: vec![3],
        upright: 0.74,
        chrome: false,
        doors: vec![3.02, 1.86],
        door_y: 0.98,
        map: [1.50, 1.12],
        map_half: 1.1,
        map_end: [1.34, 1.44],
        dark: [0.29, 0.08, 0.08],
        rear: Rear::Plain,
        grain: 0.6,
        ..car()
    }
}

/// A farm tractor: small wheels in front, tall ones beside the cab.
pub(super) fn tractor() -> Style {
    Style {
        build: Build::Tractor,
        length: 4.0,
        half: 0.80,
        height: 2.60,
        axle: [1.25, -0.92],
        wheel_r: 0.50,
        wheel_w: 0.32,
        rear_wheel: [1.70, 1.38],
        outer: [0.90, 1.14],
        rim: Rim::Farm,
        floor: 0.56,
        post: [0.74, 0.80],
        arches: 0,
        tail: -2.0,
        shoulder: vec![[-2.0, 1.27], [2.0, 1.27]],
        crown: vec![[-2.0, 0.0], [2.0, 0.0]],
        belt_z: [-1.24, 0.40],
        roof_z: [-1.16, 0.26],
        belt_half: 0.665,
        roof_half: 0.63,
        glass: vec![
            [0.080, 0.05, 0.875],
            [0.300, 0.05, 0.875],
            [0.560, 0.05, 0.875],
            [0.620, 0.05, 0.875],
            [0.920, 0.05, 0.875],
        ],
        glass_far: vec![0, 2, 3, 4],
        posts: vec![2],
        upright: 0.3,
        seats: 1,
        chrome: false,
        doors: vec![],
        rear: Rear::Plain,
        slab: 0.045,
        grain: 0.8,
        ..car()
    }
}
