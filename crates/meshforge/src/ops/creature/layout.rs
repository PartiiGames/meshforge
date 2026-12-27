//! Proportions: per species, where the joints are and which soft shapes
//! wrap them, after the dials. Body units: the withers of the average
//! animal are at y = 1; +Z is forward, +X the animal's left.

use super::face::{self, Face, FaceTable};
use super::field::{Field, Prim, Station};
use super::spec::{AnimalSpec, EarShape, Species};
use crate::math::{add, normalize, scale, sub, Vec3};

/// Foot style.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Foot {
    Paw,
    Hoof,
}

/// (z, top, bottom, half width).
type Torso = [f32; 4];
/// (x, y, z, half width across, half depth front to back).
type Limb = [f32; 5];

/// Numbers of one species, before the dials.
struct Table {
    height: f32,
    torso: &'static [Torso],
    /// Pelvis, then the spine joints: (y, z).
    pelvis: [f32; 2],
    spine: &'static [[f32; 2]],
    /// Neck stations: (y, z, half width, half depth); the first is inside
    /// the chest, the last is the head joint.
    neck: &'static [[f32; 4]],
    fore: &'static [Limb],
    /// shoulder, elbow, wrist, toes: (x, y, z).
    fore_joints: [Vec3; 4],
    scapula: Vec3,
    hind: &'static [Limb],
    /// hip, knee, ankle, toes.
    hind_joints: [Vec3; 4],
    /// Shoulder and thigh muscle: centre, radii, turn about X (degrees).
    fore_mass: (Vec3, Vec3, f32),
    hind_mass: (Vec3, Vec3, f32),
    foot: Foot,
    /// Width, height, length of the paw (half sizes) or hoof.
    foot_size: Vec3,
    head: Head,
    /// Tail root (y, z), length, radii at root, middle, tip; hang angle in
    /// degrees below the horizontal; curl default.
    tail: ([f32; 2], f32, [f32; 3], f32, f32),
    mane: bool,
    /// How far apart the legs stand and how wide they are below the elbow,
    /// times the numbers above; then their length.
    legs: [f32; 3],
    /// Length and girth of the trunk, times the numbers above.
    trunk: [f32; 2],
}

/// Head in its own frame: origin at the head joint, +Z along the face.
struct Head {
    /// Overall scale.
    size: f32,
    /// Face angle below the horizontal, degrees.
    pitch: f32,
    skull: (Vec3, Vec3),
    cheek: (Vec3, Vec3),
    brow: (Vec3, Vec3),
    /// Upper muzzle: (z, y, half width, half height).
    muzzle: &'static [[f32; 4]],
    jaw: &'static [[f32; 4]],
    /// Upper lips that hang over the jaw: centre and radii.
    flews: Option<(Vec3, Vec3)>,
    square: f32,
    nose: (Vec3, Vec3),
    eye: (Vec3, f32),
    /// Eye gaze: how far to the side, degrees.
    gaze: f32,
    /// Shaped lids and mouth; without one, a round socket and the crease
    /// between muzzle and jaw.
    face: Option<FaceTable>,
    ear: Vec3,
    ear_len: f32,
    ear_width: f32,
    ear_shape: EarShape,
}

const DOG: Table = Table {
    height: 0.55,
    torso: &[
        [-0.505, 0.875, 0.725, 0.070],
        [-0.44, 0.940, 0.645, 0.120],
        [-0.31, 0.962, 0.605, 0.142],
        [-0.12, 0.960, 0.555, 0.156],
        [0.08, 0.960, 0.490, 0.170],
        [0.25, 0.968, 0.445, 0.178],
        [0.37, 0.955, 0.460, 0.166],
        [0.46, 0.900, 0.525, 0.134],
        [0.515, 0.810, 0.625, 0.080],
    ],
    pelvis: [0.86, -0.36],
    spine: &[[0.87, -0.18], [0.86, 0.02], [0.87, 0.22]],
    neck: &[
        [0.80, 0.330, 0.125, 0.150],
        [0.905, 0.405, 0.124, 0.138],
        [0.985, 0.448, 0.120, 0.126],
        [1.035, 0.472, 0.116, 0.116],
    ],
    fore: &[
        [0.105, 0.700, 0.405, 0.058, 0.086],
        [0.112, 0.600, 0.365, 0.060, 0.086],
        [0.112, 0.515, 0.313, 0.050, 0.078],
        [0.108, 0.400, 0.336, 0.041, 0.054],
        [0.105, 0.270, 0.342, 0.037, 0.046],
        [0.104, 0.195, 0.348, 0.039, 0.049],
        [0.104, 0.125, 0.358, 0.038, 0.047],
        [0.104, 0.060, 0.372, 0.041, 0.050],
    ],
    fore_joints: [[0.105, 0.665, 0.43], [0.112, 0.515, 0.315], [0.104, 0.200, 0.348], [0.104, 0.045, 0.388]],
    scapula: [0.07, 0.90, 0.30],
    hind: &[
        [0.085, 0.800, -0.360, 0.070, 0.130],
        [0.108, 0.660, -0.335, 0.072, 0.120],
        [0.112, 0.530, -0.305, 0.058, 0.090],
        [0.108, 0.410, -0.345, 0.044, 0.068],
        [0.105, 0.310, -0.395, 0.037, 0.055],
        [0.104, 0.235, -0.425, 0.037, 0.052],
        [0.104, 0.150, -0.422, 0.037, 0.047],
        [0.104, 0.060, -0.405, 0.040, 0.049],
    ],
    hind_joints: [[0.085, 0.80, -0.37], [0.112, 0.530, -0.290], [0.102, 0.240, -0.438], [0.103, 0.045, -0.395]],
    fore_mass: ([0.112, 0.735, 0.360], [0.060, 0.165, 0.090], -14.0),
    hind_mass: ([0.098, 0.710, -0.350], [0.072, 0.175, 0.126], -8.0),
    foot: Foot::Paw,
    foot_size: [0.077, 0.054, 0.094],
    head: Head {
        size: 1.42,
        pitch: 9.0,
        skull: ([0.0, 0.062, 0.078], [0.112, 0.102, 0.122]),
        cheek: ([0.062, -0.004, 0.092], [0.050, 0.060, 0.076]),
        brow: ([0.047, 0.113, 0.150], [0.036, 0.018, 0.030]),
        muzzle: &[
            [0.115, -0.004, 0.076, 0.058],
            [0.170, -0.012, 0.072, 0.058],
            [0.210, -0.014, 0.068, 0.056],
            [0.240, -0.013, 0.060, 0.050],
        ],
        jaw: &[[0.08, -0.050, 0.060, 0.036], [0.165, -0.062, 0.050, 0.026], [0.219, -0.060, 0.040, 0.021]],
        flews: Some(([0.034, -0.040, 0.202], [0.036, 0.034, 0.050])),
        square: 0.40,
        nose: ([0.0, 0.013, 0.272], [0.034, 0.022, 0.022]),
        eye: ([0.058, 0.064, 0.160], 0.0345),
        gaze: 22.0,
        face: Some(FaceTable {
            open: [0.88, 0.68, 0.62],
            tilt: 20.0,
            lid: 1.15,
            line: [0.10, 0.035],
            iris: [0.76, 0.47],
            mouth: &[
                [0.000, -0.032, 0.284],
                [0.016, -0.043, 0.274],
                [0.036, -0.047, 0.250],
                [0.054, -0.044, 0.220],
                [0.064, -0.036, 0.192],
                [0.068, -0.023, 0.168],
            ],
        }),
        ear: [0.088, 0.126, 0.040],
        ear_len: 0.175,
        ear_width: 0.062,
        ear_shape: EarShape::Floppy,
    },
    tail: ([0.890, -0.475], 0.46, [0.043, 0.036, 0.018], 4.0, 0.42),
    mane: false,
    legs: [1.20, 1.55, 0.84],
    trunk: [0.90, 1.16],
};

const CAT: Table = Table {
    height: 0.28,
    torso: &[
        [-0.60, 0.84, 0.68, 0.070],
        [-0.52, 0.93, 0.60, 0.122],
        [-0.38, 0.97, 0.555, 0.148],
        [-0.14, 0.965, 0.54, 0.155],
        [0.10, 0.955, 0.52, 0.155],
        [0.30, 0.975, 0.51, 0.148],
        [0.42, 0.955, 0.54, 0.130],
        [0.51, 0.88, 0.60, 0.098],
        [0.56, 0.81, 0.67, 0.060],
    ],
    pelvis: [0.86, -0.44],
    spine: &[[0.87, -0.22], [0.86, 0.02], [0.87, 0.26]],
    neck: &[
        [0.80, 0.34, 0.115, 0.145],
        [0.90, 0.46, 0.105, 0.130],
        [0.99, 0.55, 0.095, 0.115],
        [1.07, 0.62, 0.092, 0.100],
    ],
    fore: &[
        [0.095, 0.70, 0.42, 0.050, 0.070],
        [0.100, 0.60, 0.40, 0.050, 0.070],
        [0.102, 0.49, 0.365, 0.046, 0.056],
        [0.100, 0.36, 0.37, 0.041, 0.045],
        [0.098, 0.25, 0.375, 0.037, 0.038],
        [0.098, 0.18, 0.38, 0.037, 0.038],
        [0.098, 0.12, 0.385, 0.036, 0.036],
        [0.099, 0.06, 0.400, 0.040, 0.040],
    ],
    fore_joints: [[0.095, 0.665, 0.455], [0.102, 0.505, 0.355], [0.098, 0.175, 0.38], [0.099, 0.045, 0.415]],
    scapula: [0.06, 0.90, 0.33],
    hind: &[
        [0.085, 0.78, -0.43, 0.065, 0.120],
        [0.108, 0.63, -0.39, 0.064, 0.115],
        [0.112, 0.48, -0.345, 0.052, 0.080],
        [0.106, 0.37, -0.41, 0.040, 0.058],
        [0.102, 0.27, -0.495, 0.033, 0.044],
        [0.100, 0.21, -0.54, 0.031, 0.038],
        [0.100, 0.13, -0.53, 0.032, 0.034],
        [0.101, 0.06, -0.505, 0.038, 0.039],
    ],
    hind_joints: [[0.085, 0.78, -0.45], [0.112, 0.485, -0.33], [0.100, 0.215, -0.54], [0.101, 0.045, -0.49]],
    fore_mass: ([0.095, 0.735, 0.385], [0.056, 0.165, 0.090], -14.0),
    hind_mass: ([0.098, 0.690, -0.425], [0.068, 0.180, 0.140], -10.0),
    foot: Foot::Paw,
    foot_size: [0.048, 0.036, 0.058],
    head: Head {
        size: 1.0,
        pitch: 6.0,
        skull: ([0.0, 0.070, 0.105], [0.150, 0.125, 0.140]),
        cheek: ([0.075, 0.015, 0.135], [0.066, 0.062, 0.080]),
        brow: ([0.055, 0.120, 0.185], [0.042, 0.026, 0.034]),
        muzzle: &[
            [0.15, 0.034, 0.078, 0.046],
            [0.215, 0.015, 0.062, 0.040],
            [0.262, 0.012, 0.047, 0.034],
        ],
        jaw: &[[0.10, -0.028, 0.060, 0.036], [0.18, -0.034, 0.044, 0.026], [0.236, -0.030, 0.030, 0.019]],
        flews: None,
        square: 0.1,
        nose: ([0.0, 0.034, 0.281], [0.017, 0.012, 0.012]),
        eye: ([0.070, 0.066, 0.204], 0.0360),
        gaze: 24.0,
        face: None,
        ear: [0.088, 0.160, 0.085],
        ear_len: 0.118,
        ear_width: 0.074,
        ear_shape: EarShape::Pointed,
    },
    tail: ([0.88, -0.575], 0.85, [0.040, 0.036, 0.026], 5.0, 0.55),
    mane: false,
    legs: [1.10, 1.14, 1.0],
    trunk: [1.0, 1.0],
};

const FOX: Table = Table {
    height: 0.38,
    torso: &[
        [-0.53, 0.85, 0.69, 0.065],
        [-0.46, 0.925, 0.63, 0.115],
        [-0.33, 0.955, 0.60, 0.138],
        [-0.12, 0.95, 0.59, 0.140],
        [0.08, 0.95, 0.55, 0.148],
        [0.25, 0.97, 0.51, 0.152],
        [0.38, 0.955, 0.53, 0.140],
        [0.47, 0.90, 0.58, 0.112],
        [0.53, 0.82, 0.66, 0.066],
    ],
    pelvis: [0.86, -0.38],
    spine: &[[0.87, -0.19], [0.86, 0.02], [0.87, 0.23]],
    neck: &[
        [0.80, 0.31, 0.118, 0.150],
        [0.91, 0.43, 0.120, 0.146],
        [1.02, 0.52, 0.120, 0.134],
        [1.11, 0.590, 0.118, 0.116],
    ],
    fore: &[
        [0.092, 0.70, 0.395, 0.046, 0.070],
        [0.098, 0.60, 0.370, 0.046, 0.068],
        [0.098, 0.49, 0.335, 0.038, 0.050],
        [0.095, 0.37, 0.335, 0.031, 0.037],
        [0.092, 0.25, 0.340, 0.027, 0.030],
        [0.091, 0.19, 0.345, 0.029, 0.031],
        [0.091, 0.12, 0.352, 0.027, 0.028],
        [0.092, 0.055, 0.368, 0.031, 0.032],
    ],
    fore_joints: [[0.092, 0.665, 0.42], [0.098, 0.505, 0.325], [0.092, 0.195, 0.345], [0.092, 0.040, 0.380]],
    scapula: [0.06, 0.90, 0.30],
    hind: &[
        [0.080, 0.79, -0.38, 0.058, 0.110],
        [0.100, 0.65, -0.345, 0.056, 0.100],
        [0.104, 0.52, -0.305, 0.045, 0.068],
        [0.099, 0.41, -0.365, 0.034, 0.050],
        [0.094, 0.31, -0.445, 0.026, 0.037],
        [0.092, 0.24, -0.495, 0.025, 0.033],
        [0.092, 0.15, -0.490, 0.025, 0.028],
        [0.093, 0.055, -0.465, 0.030, 0.031],
    ],
    hind_joints: [[0.080, 0.79, -0.39], [0.104, 0.525, -0.29], [0.092, 0.245, -0.495], [0.093, 0.040, -0.450]],
    fore_mass: ([0.095, 0.735, 0.350], [0.055, 0.165, 0.090], -14.0),
    hind_mass: ([0.092, 0.695, -0.365], [0.062, 0.170, 0.122], -8.0),
    foot: Foot::Paw,
    foot_size: [0.040, 0.031, 0.054],
    head: Head {
        size: 1.14,
        pitch: 8.0,
        skull: ([0.0, 0.054, 0.095], [0.134, 0.102, 0.130]),
        cheek: ([0.098, -0.006, 0.092], [0.074, 0.066, 0.088]),
        brow: ([0.044, 0.096, 0.172], [0.036, 0.022, 0.034]),
        muzzle: &[
            [0.13, 0.024, 0.096, 0.058],
            [0.20, 0.012, 0.070, 0.048],
            [0.27, 0.005, 0.048, 0.037],
            [0.33, 0.004, 0.035, 0.028],
        ],
        jaw: &[[0.09, -0.040, 0.066, 0.034], [0.19, -0.040, 0.046, 0.023], [0.285, -0.029, 0.029, 0.015]],
        flews: None,
        square: 0.1,
        nose: ([0.0, 0.021, 0.355], [0.023, 0.018, 0.017]),
        eye: ([0.061, 0.058, 0.182], 0.0280),
        gaze: 30.0,
        face: None,
        ear: [0.086, 0.130, 0.060],
        ear_len: 0.132,
        ear_width: 0.068,
        ear_shape: EarShape::Pointed,
    },
    tail: ([0.88, -0.50], 0.72, [0.046, 0.118, 0.030], 34.0, 0.16),
    mane: false,
    legs: [1.22, 1.32, 1.0],
    trunk: [1.0, 1.0],
};

const HORSE: Table = Table {
    height: 1.55,
    torso: &[
        [-0.545, 0.86, 0.70, 0.060],
        [-0.48, 0.955, 0.60, 0.125],
        [-0.34, 0.995, 0.545, 0.165],
        [-0.12, 0.955, 0.495, 0.172],
        [0.08, 0.935, 0.475, 0.172],
        [0.24, 0.985, 0.485, 0.158],
        [0.35, 0.985, 0.52, 0.142],
        [0.44, 0.90, 0.565, 0.118],
        [0.495, 0.82, 0.63, 0.070],
    ],
    pelvis: [0.88, -0.38],
    spine: &[[0.88, -0.19], [0.86, 0.01], [0.87, 0.22]],
    neck: &[
        [0.78, 0.30, 0.105, 0.185],
        [0.94, 0.44, 0.086, 0.158],
        [1.11, 0.55, 0.074, 0.130],
        [1.27, 0.635, 0.068, 0.110],
        [1.36, 0.685, 0.064, 0.094],
    ],
    fore: &[
        [0.095, 0.70, 0.375, 0.050, 0.085],
        [0.102, 0.60, 0.350, 0.052, 0.080],
        [0.100, 0.50, 0.325, 0.043, 0.056],
        [0.094, 0.39, 0.325, 0.032, 0.040],
        [0.090, 0.30, 0.328, 0.030, 0.034],
        [0.089, 0.24, 0.326, 0.021, 0.025],
        [0.089, 0.15, 0.324, 0.020, 0.024],
        [0.089, 0.095, 0.330, 0.024, 0.029],
        [0.089, 0.055, 0.350, 0.024, 0.026],
    ],
    fore_joints: [[0.095, 0.66, 0.41], [0.100, 0.535, 0.315], [0.090, 0.300, 0.328], [0.089, 0.085, 0.332]],
    scapula: [0.05, 0.93, 0.26],
    hind: &[
        [0.090, 0.82, -0.40, 0.066, 0.130],
        [0.108, 0.68, -0.375, 0.064, 0.118],
        [0.108, 0.56, -0.355, 0.050, 0.084],
        [0.100, 0.46, -0.400, 0.036, 0.058],
        [0.093, 0.375, -0.455, 0.028, 0.044],
        [0.090, 0.31, -0.475, 0.025, 0.034],
        [0.089, 0.20, -0.468, 0.021, 0.026],
        [0.089, 0.10, -0.460, 0.025, 0.031],
        [0.089, 0.055, -0.440, 0.025, 0.027],
    ],
    hind_joints: [[0.090, 0.80, -0.40], [0.108, 0.570, -0.325], [0.091, 0.365, -0.465], [0.089, 0.090, -0.458]],
    fore_mass: ([0.098, 0.720, 0.330], [0.058, 0.170, 0.100], -14.0),
    hind_mass: ([0.102, 0.745, -0.385], [0.074, 0.185, 0.145], -6.0),
    foot: Foot::Hoof,
    foot_size: [0.050, 0.066, 0.060],
    head: Head {
        size: 1.08,
        pitch: 48.0,
        skull: ([0.0, 0.020, 0.070], [0.068, 0.072, 0.105]),
        cheek: ([0.036, -0.038, 0.095], [0.036, 0.078, 0.088]),
        brow: ([0.044, 0.056, 0.135], [0.022, 0.018, 0.034]),
        muzzle: &[
            [0.09, 0.014, 0.062, 0.068],
            [0.19, 0.004, 0.052, 0.060],
            [0.29, -0.004, 0.044, 0.050],
            [0.36, -0.010, 0.047, 0.048],
            [0.395, -0.016, 0.042, 0.041],
        ],
        jaw: &[[0.10, -0.062, 0.038, 0.044], [0.23, -0.056, 0.031, 0.030], [0.365, -0.056, 0.032, 0.022]],
        flews: None,
        square: 0.25,
        nose: ([0.0, -0.002, 0.410], [0.028, 0.022, 0.016]),
        eye: ([0.058, 0.034, 0.138], 0.0215),
        gaze: 62.0,
        face: None,
        ear: [0.036, 0.074, 0.012],
        ear_len: 0.115,
        ear_width: 0.026,
        ear_shape: EarShape::Pointed,
    },
    tail: ([0.93, -0.52], 0.70, [0.034, 0.046, 0.020], 76.0, 0.0),
    mane: true,
    legs: [1.16, 1.36, 1.0],
    trunk: [1.0, 1.0],
};

/// Blend between locks of hair: wide enough for the extraction grid to
/// follow the crease (narrower ones fold).
const LOCK_BLEND: f32 = 0.016;

/// Indices of the parts the coat looks at.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Parts {
    pub nose: usize,
    pub ear: usize,
    /// First part of the ears; everything before it is body and face.
    pub ear_root: usize,
    /// First and one past the last part of the tail.
    pub tail: (usize, usize),
    /// The same for the mane and the forelock.
    pub mane: Option<(usize, usize)>,
    pub muzzle: usize,
    /// Shoulder and thigh muscle, front and hind leg.
    pub masses: [usize; 2],
    pub limbs: [usize; 2],
    /// First and one past the last paw or hoof part.
    pub feet: (usize, usize),
}

/// One joint: role, parent index, position.
#[derive(Clone, Debug)]
pub(super) struct Joint {
    pub role: String,
    pub parent: Option<usize>,
    pub pos: Vec3,
}

/// Head frame in body units.
#[derive(Clone, Copy, Debug)]
pub(super) struct Frame {
    pub o: Vec3,
    pub y: Vec3,
    pub z: Vec3,
    pub s: f32,
}

impl Frame {
    pub fn to_body(&self, p: Vec3) -> Vec3 {
        let q = scale(p, self.s);
        add(self.o, [q[0], q[1] * self.y[1] + q[2] * self.z[1], q[1] * self.y[2] + q[2] * self.z[2]])
    }
    pub fn dir(&self, d: Vec3) -> Vec3 {
        [d[0], d[1] * self.y[1] + d[2] * self.z[1], d[1] * self.y[2] + d[2] * self.z[2]]
    }
    pub fn to_head(&self, p: Vec3) -> Vec3 {
        let q = scale(sub(p, self.o), 1.0 / self.s);
        [q[0], q[1] * self.y[1] + q[2] * self.y[2], q[1] * self.z[1] + q[2] * self.z[2]]
    }
}

pub(super) struct Layout {
    pub species: Species,
    pub field: Field,
    pub parts: Parts,
    pub joints: Vec<Joint>,
    pub head: Frame,
    /// Left eye: centre (body units), radius, unit gaze.
    pub eye: (Vec3, f32, Vec3),
    /// Shaped lids and mouth, if the species has them.
    pub face: Option<Face>,
    pub ear_shape: EarShape,
    /// Metres per body unit.
    pub unit: f32,
    /// Withers height in body units.
    pub withers: f32,
    /// Height of the elbow, for coat patterns.
    pub elbow_y: f32,
    pub wrist_y: f32,
    pub ankle_y: f32,
    /// Lowest and highest torso points at mid body, for the belly line.
    pub mid: [f32; 2],
    /// Tail stations for the coat.
    pub tail: Vec<Vec3>,
    /// Muzzle: where it starts and ends along the face, head units.
    pub muzzle: [f32; 2],
    pub foot: Foot,
}

fn dial(v: f32, lo: f32, hi: f32) -> f32 {
    // 0.5 is exactly 1.
    if v < 0.5 {
        lo + (1.0 - lo) * (v * 2.0)
    } else {
        1.0 + (hi - 1.0) * (v * 2.0 - 1.0)
    }
}

fn rot_x(deg: f32) -> (f32, f32) {
    let r = deg.to_radians();
    (libm::sinf(r), libm::cosf(r))
}

fn table(s: Species) -> &'static Table {
    match s {
        Species::Dog => &DOG,
        Species::Cat => &CAT,
        Species::Horse => &HORSE,
        Species::Fox => &FOX,
    }
}

/// Builds the body of `spec` (already validated).
pub(super) fn layout(spec: &AnimalSpec) -> Layout {
    let t = table(spec.species);
    let [stance, bulk, leg0] = t.legs;
    let leg = leg0 * dial(spec.leg_length, 0.55, 1.35);
    let body = t.trunk[0] * dial(spec.body_length, 0.78, 1.35);
    let girth = t.trunk[1] * dial(spec.girth, 0.78, 1.35);
    let depth = dial(spec.chest_depth, 0.80, 1.22);
    let neck_l = dial(spec.neck_length, 0.62, 1.5);
    let muz = dial(spec.muzzle_length, 0.55, 1.45);

    // Dials as maps of the average animal's coordinates.
    let (floor, belt) = (0.075, 0.50);
    let my = |y: f32| {
        if y < floor {
            y
        } else if y < belt {
            floor + (y - floor) * leg
        } else {
            y + (belt - floor) * (leg - 1.0)
        }
    };
    let (zh, zf) = (-0.30, 0.28);
    let mz = |z: f32| {
        if z < zh {
            z + zh * (body - 1.0)
        } else if z > zf {
            z + zf * (body - 1.0)
        } else {
            z * body
        }
    };
    let width = 0.5 + 0.5 * girth;
    let limb_w = 0.8 + 0.2 * girth;
    let place = |p: Vec3| [p[0] * width * stance, my(p[1]), mz(p[2])];
    // Full width of the lower leg, none of it in the thigh.
    let bulk = |y: f32| 1.0 + (bulk - 1.0) * ((0.66 - y) / 0.20).clamp(0.0, 1.0);

    let mut prims: Vec<Prim> = Vec::new();
    let x = [1.0, 0.0, 0.0];

    // Torso.
    let torso: Vec<Station> = t
        .torso
        .iter()
        .map(|&[z, top, bot, w]| {
            let front = ((z + 0.05) / 0.25).clamp(0.0, 1.0);
            let h = top - bot;
            let bot = bot - h * ((depth - 1.0) * front + (girth - 1.0) * 0.35);
            Station {
                c: [0.0, 0.5 * (my(belt + top - belt) + my(belt) + bot - belt), mz(z)],
                ru: w * girth,
                rv: 0.5 * (top - bot),
            }
        })
        .collect();
    let mid_bot = t.torso[t.torso.len() / 2];
    let mid = [my(belt) + mid_bot[2] - belt, my(mid_bot[1])];
    prims.push(Prim::sweep(&torso, x, 0.12, 0.8, 0.01, false));

    // Neck.
    let base = t.neck[0];
    let base_c = [0.0, my(base[0]), mz(base[1])];
    let neck_at = |n: [f32; 4]| -> Vec3 {
        let d = [0.0, n[0] - base[0], n[1] - base[1]];
        add(base_c, scale(d, neck_l))
    };
    let neck: Vec<Station> = t
        .neck
        .iter()
        .map(|&n| Station { c: neck_at(n), ru: n[2] * (0.7 + 0.3 * girth), rv: n[3] * (0.8 + 0.2 * girth) })
        .collect();
    prims.push(Prim::sweep(&neck, x, 0.0, 0.7, 0.08, false));

    // Muscles.
    let mass = |m: &(Vec3, Vec3, f32), k: f32| {
        let r = [m.1[0] * limb_w * width, m.1[1], m.1[2]];
        Prim::blob(place(m.0), r, m.2.to_radians(), k, true)
    };
    prims.push(mass(&t.fore_mass, 0.065));
    prims.push(mass(&t.hind_mass, 0.070));

    // Legs.
    let limb = |s: &[Limb]| -> Prim {
        let st: Vec<Station> = s
            .iter()
            .map(|&[lx, y, z, ru, rv]| Station { c: place([lx, y, z]), ru: ru * limb_w * bulk(y), rv: rv * limb_w * (0.6 + 0.4 * bulk(y)) })
            .collect();
        Prim::sweep(&st, x, 0.0, 0.9, 0.055, true)
    };
    prims.push(limb(t.fore));
    prims.push(limb(t.hind));

    // Feet.
    let feet_from = prims.len();
    for (j, front) in [(&t.fore_joints, true), (&t.hind_joints, false)] {
        let toe = place(j[3]);
        let f = scale(t.foot_size, if front { 1.08 } else { 1.02 });
        match t.foot {
            Foot::Paw => {
                prims.push(Prim::blob([toe[0], f[1] * 0.85, toe[2] - 0.002], [f[0] * 0.86, f[1], f[2] * 0.80], 0.0, 0.022, true));
                for (u, fwd, r) in [(-0.68f32, 0.46f32, 0.86f32), (-0.24, 0.74, 1.0), (0.24, 0.74, 1.0), (0.68, 0.46, 0.86)] {
                    prims.push(Prim::blob(
                        [toe[0] + u * f[0], f[1] * 0.60, toe[2] + fwd * f[2]],
                        [f[0] * 0.29 * r, f[1] * 0.68 * r, f[2] * 0.40 * r],
                        0.12,
                        0.007,
                        true,
                    ));
                }
            }
            Foot::Hoof => {
                let st = [
                    Station { c: [toe[0], f[1] * 0.95, toe[2] + 0.014], ru: f[0] * 0.70, rv: f[2] * 0.68 },
                    Station { c: [toe[0], f[1] * 0.50, toe[2] + 0.026], ru: f[0] * 0.86, rv: f[2] * 0.86 },
                    Station { c: [toe[0], -0.004, toe[2] + 0.040], ru: f[0], rv: f[2] },
                ];
                prims.push(Prim::sweep(&st, x, 0.1, 0.25, 0.006, true));
            }
        }
    }
    let feet = (feet_from, prims.len());

    // Head.
    let h = &t.head;
    let (sp, cp) = rot_x(h.pitch);
    let o = neck_at(*t.neck.last().expect("neck"));
    let head = Frame { o, y: [0.0, cp, sp], z: [0.0, -sp, cp], s: h.size * spec.head_size };
    let hs = head.s;
    let pitch = h.pitch.to_radians();
    let blob = |c: Vec3, r: Vec3, k: f32, m: bool| Prim::blob(head.to_body(c), scale(r, hs), pitch, k * hs, m);
    prims.push(blob(h.skull.0, h.skull.1, 0.06, false));
    prims.push(blob(h.cheek.0, h.cheek.1, 0.05, true));
    let z0 = h.muzzle[0][0];
    let stretch = |z: f32| if z > z0 { z0 + (z - z0) * muz } else { z };
    let snout = |s: &[[f32; 4]], k: f32| {
        let st: Vec<Station> = s
            .iter()
            .map(|&[z, y, w, hh]| Station { c: head.to_body([0.0, y, stretch(z)]), ru: w * hs, rv: hh * hs })
            .collect();
        Prim::sweep(&st, x, h.square, 0.75, k * hs, false)
    };
    prims.push(snout(h.jaw, 0.030));
    let muzzle = prims.len();
    prims.push(snout(h.muzzle, if spec.species == Species::Cat { 0.040 } else if h.face.is_some() { 0.022 } else { 0.012 }));
    if let Some((c, r)) = h.flews {
        prims.push(blob([c[0], c[1], stretch(c[2])], r, 0.026, true));
    }
    prims.push(blob(h.brow.0, h.brow.1, 0.035, true));
    let nose = prims.len();
    let nc = [h.nose.0[0], h.nose.0[1], stretch(h.nose.0[2])];
    prims.push(blob(nc, h.nose.1, 0.010, false));

    // Eyes: a socket with a soft rim, the ball sits in it.
    let er = h.eye.1 * spec.eye_size;
    let (sg, cg) = rot_x(h.gaze);
    let gaze_h = normalize([sg, 0.06, cg]);
    // A small eye stays in front, a large one does not pop out.
    let grown = h.eye.1 * (1.0 - spec.eye_size) * if h.face.is_none() { 0.0 } else if spec.eye_size < 1.0 { 1.0 } else { 0.4 };
    let ec = add(h.eye.0, scale(gaze_h, grown));
    let gaze = head.dir(gaze_h);
    let rim_up = normalize([0.0, 1.0, 0.0]);
    let gx = normalize(crate::math::cross(head.dir(rim_up), gaze));
    let gy = crate::math::cross(gaze, gx);
    let ax = [gx, gy, gaze];
    let ecb = head.to_body(ec);
    let (socket, eye_ax, eye_r) = if let Some(f) = &h.face {
        // The lids lie on a ball a little larger than the eye; the skin is
        // opened behind them, a bit wider than they are.
        let (s, c) = rot_x(f.tilt);
        let ax = [sub(scale(gx, c), scale(gy, s)), add(scale(gy, c), scale(gx, s)), gaze];
        prims.push(Prim::blob_axes(ecb, [f.lid * er * hs; 3], ax, 0.030 * hs, true));
        let [a, up, down] = f.open;
        let at = add(scale(gaze, 0.80), scale(ax[1], 0.5 * (up - down)));
        let r = [a + 0.10, 0.5 * (up + down) + 0.10, 1.20];
        (Prim::blob_axes(add(ecb, scale(at, er * hs)), scale(r, er * hs), ax, 0.010 * hs, true), Some(ax), 1.0)
    } else {
        prims.push(Prim::blob_axes(ecb, scale([1.30, 1.18, 0.92], er * hs), ax, 0.030 * hs, true));
        let at = add(ecb, add(scale(gaze, er * 0.95 * hs), scale(gy, -0.05 * er * hs)));
        (Prim::blob_axes(at, scale([1.02, 0.84, 0.95], er * hs), ax, 0.006 * hs, true), None, 1.10)
    };
    prims.push(socket.cut());
    let eye = (add(ecb, scale(gaze, er * (1.0 - eye_r) * hs)), er * eye_r * hs, gaze);
    let face = h.face.as_ref().map(|t| Face {
        t,
        eye: (ecb, er * hs, eye_ax.expect("axes")),
        mouth: face::mouth(t, &head, &Field { prims: prims.clone() }, stretch),
    });

    // Ears.
    let shape = spec.ear_shape.unwrap_or(h.ear_shape);
    let el = h.ear_len * spec.ear_size;
    let ew = h.ear_width * (0.5 + 0.5 * spec.ear_size);
    let thick = if shape == EarShape::Floppy { 0.0150 } else { 0.0155 };
    let (ear_st, side, ear_tip): (Vec<Station>, Vec3, Vec3) = {
        let b = h.ear;
        // Points along the ear, its half width and thickness.
        let (pts, side): (Vec<(Vec3, f32, f32)>, Vec3) = match shape {
            EarShape::Floppy => (
                // Up out of the skull, over a round fold, and down beside
                // the cheek with air between.
                vec![
                    ([b[0] - 0.030, b[1] - 0.022, b[2] - 0.004], 0.52, 1.45),
                    ([b[0] + 0.000, b[1] + 0.012, b[2] - 0.002], 0.66, 1.40),
                    ([b[0] + 0.027, b[1] + 0.017, b[2]], 0.78, 1.32),
                    ([b[0] + 0.049, b[1] - 0.005 - 0.04 * el, b[2] + 0.003], 0.90, 1.18),
                    ([b[0] + 0.060, b[1] - 0.012 - 0.30 * el, b[2] + 0.009], 1.0, 1.05),
                    ([b[0] + 0.059, b[1] - 0.012 - 0.60 * el, b[2] + 0.017], 0.96, 1.0),
                    ([b[0] + 0.052, b[1] - 0.012 - 0.86 * el, b[2] + 0.024], 0.70, 1.0),
                    ([b[0] + 0.047, b[1] - 0.012 - 0.98 * el, b[2] + 0.028], 0.40, 0.95),
                ],
                // Turned so that its broad side shows from the front too.
                head.dir(normalize([-0.34, 0.08, 1.0])),
            ),
            EarShape::Pointed | EarShape::Round => {
                let out = if t.foot == Foot::Hoof { 0.12 } else { 0.30 };
                let up = normalize([out, 1.0, -0.12]);
                let w = if shape == EarShape::Pointed {
                    [1.0, 0.98, 0.72, 0.40, 0.10]
                } else {
                    [0.80, 1.0, 1.05, 0.92, 0.55]
                };
                let at = [-0.22f32, 0.10, 0.45, 0.75, 1.0];
                (
                    (0..5)
                        .map(|i| (add(b, scale(up, at[i] * el)), w[i], [1.5, 1.2, 1.0, 0.95, 0.8][i]))
                        .collect(),
                    // The opening faces forward and a little out.
                    head.dir(normalize([0.90, -0.27, -0.42])),
                )
            }
        };
        let tip = head.to_body(pts[1].0);
        (
            pts.iter()
                .map(|&(p, w, th)| Station { c: head.to_body(p), ru: ew * w * hs, rv: thick * th * hs })
                .collect(),
            side,
            tip,
        )
    };
    let ear_root = prims.len();
    if shape == EarShape::Floppy {
        let b = h.ear;
        let r = [0.030, 0.022, 0.72 * ew];
        prims.push(blob([b[0] - 0.012, b[1] - 0.012, b[2] - 0.002], r, 0.045, true));
    }
    let ear = prims.len();
    prims.push(Prim::sweep(&ear_st, side, if shape == EarShape::Floppy { 0.3 } else { 0.6 }, 0.8, 0.018 * hs, true));

    // Mane: a crest with locks that fall to both sides, and a forelock.
    // Uneven lengths give it a ragged edge.
    const UNEVEN: [f32; 11] = [0.35, 0.90, 0.10, 0.70, 0.45, 1.00, 0.20, 0.80, 0.55, 0.0, 0.65];
    let mane = t.mane.then(|| {
        let first = prims.len();
        let m = t.neck.len();
        let frame = |i: usize| -> (Vec3, Vec3) {
            let (a, b) = (neck_at(t.neck[i.max(1) - 1]), neck_at(t.neck[(i + 1).min(m - 1)]));
            let d = normalize(sub(b, a));
            // Along the neck, and across it towards its crest.
            (d, [0.0, d[2], -d[1]])
        };
        let crest: Vec<Station> = (0..m)
            .map(|i| {
                let c = add(neck[i].c, scale(frame(i).1, neck[i].rv * 0.97));
                Station { c, ru: 0.024, rv: if i == 0 { 0.016 } else { 0.034 } }
            })
            .collect();
        prims.push(Prim::sweep(&crest, x, 0.0, 0.8, 0.012, false));
        let n = UNEVEN.len();
        for (j, u) in UNEVEN.iter().enumerate() {
            let f = 0.55 + (m as f32 - 1.0 - 0.55) * j as f32 / (n - 1) as f32;
            let i = (f as usize).min(m - 2);
            let g = f - i as f32;
            let lerp = |a: f32, b: f32| a + (b - a) * g;
            let (a, b) = (&neck[i], &neck[i + 1]);
            let c: Vec3 = std::array::from_fn(|k| lerp(a.c[k], b.c[k]));
            let (ru, rv) = (lerp(a.ru, b.ru), lerp(a.rv, b.rv));
            let (d, up) = frame(if g < 0.5 { i } else { i + 1 });
            let reach = 1.15 + 0.60 * u;
            let st: Vec<Station> = [(0.10f32, 0.036, 0.020), (0.40, 0.040, 0.020), (0.75, 0.031, 0.017), (1.0, 0.010, 0.011)]
                .iter()
                .map(|&(h, w, th)| {
                    let (s, co) = (libm::sinf(h * reach), libm::cosf(h * reach));
                    let out = add([(ru + 0.012) * s, 0.0, 0.0], scale(up, (rv + 0.014) * co));
                    let drift = scale(d, -(0.030 + 0.045 * u) * h * h);
                    Station { c: add(c, add(out, drift)), ru: w, rv: th }
                })
                .collect();
            prims.push(Prim::sweep(&st, d, 0.0, 0.8, LOCK_BLEND, true));
        }
        for (lx, l, mirrored) in [(0.0f32, 1.0f32, false), (0.026, 0.72, true)] {
            let lock = [
                Station { c: head.to_body([lx * 0.5, 0.100, 0.004]), ru: 0.026 * hs, rv: 0.026 * hs },
                Station { c: head.to_body([lx, 0.098, 0.070 * l]), ru: 0.024 * hs, rv: 0.018 * hs },
                Station { c: head.to_body([lx * 1.15, 0.082, 0.125 * l]), ru: 0.018 * hs, rv: 0.014 * hs },
                Station { c: head.to_body([lx * 0.9, 0.070, 0.180 * l]), ru: 0.009 * hs, rv: 0.010 * hs },
            ];
            prims.push(Prim::sweep(&lock, x, 0.0, 0.8, LOCK_BLEND, mirrored));
        }
        (first, prims.len())
    });

    // Tail: a chain that turns up by `curl`.
    let (root, len, rad, hang, curl0) = &t.tail;
    let curl = spec.tail_curl.unwrap_or(*curl0);
    let len = len * spec.tail_length;
    let n = 8;
    let mut pts: Vec<Vec3> = vec![[0.0, my(root[0]), mz(root[1])]];
    let mut ang = -*hang;
    for i in 0..n {
        let f = (i as f32 + 0.5) / n as f32;
        let (s, c) = rot_x(ang + curl * 230.0 * f * f + curl * 45.0 * f);
        let last = pts[i];
        let step = len / n as f32;
        // A tail that would reach the ground trails along it.
        let floor = 0.06 + rad[1];
        let dy = (s * step).max(-0.6 * (last[1] - floor).max(0.0));
        let dz = if dy > s * step { -(step * step - dy * dy).max(0.0).sqrt() } else { -c * step };
        pts.push(add(last, [0.0, dy, dz]));
        if *hang > 60.0 {
            // A hair tail falls straighter towards the tip.
            ang = -(hang + (90.0 - hang) * f);
        }
    }
    let tail_st: Vec<Station> = pts
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let f = i as f32 / n as f32;
            let r = if f < 0.5 {
                let g = f * 2.0;
                let g = g * g * (3.0 - 2.0 * g);
                rad[0] + (rad[1] - rad[0]) * g
            } else {
                let g = f * 2.0 - 1.0;
                rad[1] + (rad[2] - rad[1]) * g * g
            };
            Station { c, ru: r, rv: r }
        })
        .collect();
    let tail = prims.len();
    prims.push(Prim::sweep(&tail_st, x, 0.0, 0.9, 0.035, false));
    if t.mane {
        // Locks fanned around the tail, of uneven length.
        for (fx, fz, end, mirrored) in [
            (0.0f32, -0.060f32, 0.98f32, false),
            (0.0, 0.034, 0.84, false),
            (0.046, -0.026, 0.90, true),
            (0.036, 0.020, 0.72, true),
        ] {
            let st: Vec<Station> = [(0.10f32, 0.30f32, 0.022), (0.40, 0.80, 0.034), (0.75, 1.0, 0.029), (1.0, 0.95, 0.010)]
                .iter()
                .map(|&(f, out, r)| {
                    let q = f * end * n as f32;
                    let i = (q as usize).min(n - 1);
                    let c = add(pts[i], scale(sub(pts[i + 1], pts[i]), q - i as f32));
                    Station { c: add(c, [fx * out, 0.0, fz * out]), ru: r, rv: r }
                })
                .collect();
            prims.push(Prim::sweep(&st, x, 0.0, 0.8, LOCK_BLEND, mirrored));
        }
    }
    let tail = (tail, prims.len());

    // Joints.
    let mut joints: Vec<Joint> = Vec::new();
    let mut put = |role: String, parent: Option<usize>, pos: Vec3| {
        joints.push(Joint { role, parent, pos });
        joints.len() - 1
    };
    let r = put("root".into(), None, [0.0; 3]);
    let pelvis = put("pelvis".into(), Some(r), [0.0, my(t.pelvis[0]), mz(t.pelvis[1])]);
    let mut p = pelvis;
    for (i, s) in t.spine.iter().enumerate() {
        p = put(format!("spine.{}", i + 1), Some(p), [0.0, my(s[0]), mz(s[1])]);
    }
    let chest = p;
    let nn = t.neck.len();
    for i in 1..nn - 1 {
        p = put(format!("neck.{i}"), Some(p), neck_at(t.neck[i]));
    }
    let headj = put("head".into(), Some(p), o);
    for (s, sx) in [("L", 1.0f32), ("R", -1.0)] {
        let m = |v: Vec3| [v[0] * sx, v[1], v[2]];
        put(format!("eye.{s}"), Some(headj), m(eye.0));
        put(format!("ear.{s}"), Some(headj), m(ear_tip));
    }
    for (s, sx) in [("L", 1.0f32), ("R", -1.0)] {
        let m = |v: Vec3| {
            let q = place(v);
            [q[0] * sx, q[1], q[2]]
        };
        let mut q = put(format!("scapula.{s}"), Some(chest), m(t.scapula));
        for (n, j) in ["shoulder", "elbow", "wrist", "fore_toes"].iter().zip(t.fore_joints) {
            q = put(format!("{n}.{s}"), Some(q), m(j));
        }
        let mut q = pelvis;
        for (n, j) in ["hip", "knee", "ankle", "hind_toes"].iter().zip(t.hind_joints) {
            q = put(format!("{n}.{s}"), Some(q), m(j));
        }
    }
    let mut q = pelvis;
    for i in 0..4 {
        q = put(format!("tail.{}", i + 1), Some(q), pts[i * 2]);
    }

    let withers = my(t.torso[5][1]);
    Layout {
        species: spec.species,
        field: Field { prims },
        parts: Parts { masses: [2, 3], limbs: [4, 5], nose, ear, ear_root, tail, mane, muzzle, feet },
        joints,
        head,
        eye,
        face,
        ear_shape: shape,
        unit: spec.height.unwrap_or(t.height) / withers,
        withers,
        elbow_y: my(t.fore_joints[1][1]),
        wrist_y: my(t.fore_joints[2][1]),
        ankle_y: my(t.hind_joints[2][1]),
        mid,
        tail: pts,
        muzzle: [z0, stretch(h.muzzle.last().expect("muzzle")[0])],
        foot: t.foot,
    }
}
