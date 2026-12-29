use super::*;
use crate::anim::quat_from_euler_xyz_degrees;
use crate::math::{mat4_from_trs, mat4_transform_point, MAT4_IDENTITY};
use crate::skin::euler_xyz_degrees;

type P = [f32; 3];
const Y: SignedAxis = SignedAxis {
    axis: 1,
    negative: false,
};
const ALL: [bool; 3] = [true; 3];
const NONE: [bool; 3] = [false; 3];

fn at(t: P) -> Mat4 {
    mat4_from_trs(t, [0.0, 0.0, 0.0, 1.0], [1.0; 3])
}

/// `(parent, head)` joints with unrotated binds.
fn skel(joints: &[(Option<u16>, P)]) -> Skeleton {
    let mut s = Skeleton::new();
    for (i, (p, h)) in joints.iter().enumerate() {
        s.add_bone(&format!("j{i}"), *p, at(*h)).unwrap();
    }
    s
}

/// Root 0, a chain 1-2-3, and a free joint 4.
fn rig() -> Skeleton {
    skel(&[
        (None, [0.0; 3]),
        (Some(0), [0.0, 1.0, 0.0]),
        (Some(1), [0.0, 2.0, 0.0]),
        (Some(2), [0.0, 3.0, 0.0]),
        (Some(0), [2.0, 1.0, 0.0]),
    ])
}

fn on(joint: usize, kind: ConstraintKind) -> RigConstraint {
    RigConstraint {
        joint,
        influence: 1.0,
        mute: false,
        kind,
    }
}

fn ik(target: Target, chain_length: usize) -> ConstraintKind {
    ConstraintKind::Ik {
        target,
        chain_length,
        pole: None,
        pole_angle: 0.0,
        iterations: 100,
        tolerance: None,
        limits: Vec::new(),
        max_stretch: 1.0,
    }
}

fn eval(s: &Skeleton, c: Vec<RigConstraint>, local: &[Option<Mat4>], ext: &[Mat4]) -> Vec<Mat4> {
    let r = ConstrainedRig::new(s, c).unwrap();
    let m = r.evaluate(local, &MAT4_IDENTITY, ext).matrices();
    assert!(m.iter().flatten().all(|x| x.is_finite()));
    m
}

fn near(a: &[f32], b: &[f32], e: f32) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= e)
}
#[track_caller]
fn same(a: &[f32], b: &[f32]) {
    assert!(near(a, b, 2e-6), "{a:?}\n{b:?}");
}
fn pos(m: &Mat4) -> P {
    [m[12], m[13], m[14]]
}

fn posed() -> Vec<Option<Mat4>> {
    vec![
        None,
        Some(euler_xyz_degrees([20.0, 0.0, 10.0])),
        Some(euler_xyz_degrees([-35.0, 15.0, 0.0])),
        None,
        Some(mat4_from_trs(
            [0.5, -0.25, 0.75],
            quat_from_euler_xyz_degrees([30.0, -20.0, 50.0]),
            [2.0, 0.5, 1.5],
        )),
    ]
}

#[test]
fn without_constraints_it_is_the_plain_pose() {
    let s = rig();
    let m = eval(&s, vec![], &posed(), &[]);
    for (a, b) in m.iter().zip(s.pose_world(&posed())) {
        same(a, &b);
    }
    // Neither muted nor zero-influence constraints change anything.
    let mut a = on(3, ik(Target::Joint(4), 2));
    a.mute = true;
    let mut b = on(3, ik(Target::Joint(4), 2));
    b.influence = 0.0;
    for (x, y) in eval(&s, vec![a, b], &posed(), &[]).iter().zip(&m) {
        same(x, y);
    }
}

#[test]
fn copy_location_axes_offset_and_spaces() {
    let s = rig();
    let copy = |axes, invert, offset, space| ConstraintKind::CopyLocation {
        target: Target::Joint(4),
        axes,
        invert,
        offset,
        space,
        target_space: space,
    };
    let base = eval(&s, vec![], &posed(), &[]);
    let t = pos(&base[4]);
    let m = eval(
        &s,
        vec![on(1, copy(ALL, NONE, false, Space::World))],
        &posed(),
        &[],
    );
    same(&pos(&m[1]), &t);
    same(&m[1][..12], &base[1][..12]);
    let m = eval(
        &s,
        vec![on(
            1,
            copy(
                [true, false, true],
                [true, false, false],
                true,
                Space::World,
            ),
        )],
        &posed(),
        &[],
    );
    same(&pos(&m[1]), &[-t[0], 1.0, t[2]]);
    // Local: joint 4 moved by (0.5, -0.25, 0.75) from its rest.
    let m = eval(
        &s,
        vec![on(1, copy(ALL, NONE, false, Space::Local))],
        &posed(),
        &[],
    );
    same(&pos(&m[1]), &[0.5, 0.75, 0.75]);
    // Half way.
    let mut c = on(1, copy(ALL, NONE, false, Space::World));
    c.influence = 0.5;
    let m = eval(&s, vec![c], &posed(), &[]);
    same(&pos(&m[1]), &[t[0] / 2.0, (t[1] + 1.0) / 2.0, t[2] / 2.0]);
}

#[test]
fn copy_rotation_modes() {
    let s = rig();
    let (a, b) = ([30.0, 0.0, 0.0], [0.0, 40.0, 0.0]);
    let mut l = vec![None; 5];
    l[1] = Some(euler_xyz_degrees(a));
    l[4] = Some(euler_xyz_degrees(b));
    let run = |axes, invert, mix, influence| {
        let mut c = on(
            1,
            ConstraintKind::CopyRotation {
                target: Target::Joint(4),
                axes,
                invert,
                mix,
                space: Space::World,
                target_space: Space::World,
            },
        );
        c.influence = influence;
        eval(&s, vec![c], &l, &[])[1]
    };
    let r = |e| euler_xyz_degrees(e);
    let prod = |x: P, y: P| crate::math::mat4_mul(&r(x), &r(y));
    same(
        &run(ALL, NONE, RotationMix::Replace, 1.0)[..12],
        &r(b)[..12],
    );
    same(
        &run(ALL, [false, true, false], RotationMix::Replace, 1.0)[..12],
        &r([0.0, -40.0, 0.0])[..12],
    );
    same(
        &run([false, true, false], NONE, RotationMix::Replace, 1.0)[..12],
        &r([30.0, 40.0, 0.0])[..12],
    );
    same(
        &run(ALL, NONE, RotationMix::Add, 1.0)[..12],
        &r([30.0, 40.0, 0.0])[..12],
    );
    same(
        &run(ALL, NONE, RotationMix::Before, 1.0)[..12],
        &prod(b, a)[..12],
    );
    same(
        &run(ALL, NONE, RotationMix::After, 1.0)[..12],
        &prod(a, b)[..12],
    );
    // Half of a 40 degree turn on top is 20 degrees.
    same(
        &run(ALL, NONE, RotationMix::Before, 0.5)[..12],
        &prod([0.0, 20.0, 0.0], a)[..12],
    );
}

#[test]
fn copy_scale_and_transforms() {
    let s = rig();
    let scale = |axes, power, uniform, offset| {
        let k = ConstraintKind::CopyScale {
            target: Target::Joint(4),
            axes,
            power,
            uniform,
            offset,
            space: Space::World,
            target_space: Space::World,
        };
        let m = eval(&s, vec![on(1, k)], &posed(), &[])[1];
        Xf::from_mat4(&m).size().map(|x| x as f32)
    };
    same(&scale(ALL, 1.0, false, false), &[2.0, 0.5, 1.5]);
    same(
        &scale([true, false, false], 2.0, false, false),
        &[4.0, 1.0, 1.0],
    );
    let u = 1.5f32.cbrt();
    same(&scale(ALL, 1.0, true, true), &[u; 3]);
    let all = |mix| ConstraintKind::CopyTransforms {
        target: Target::Joint(4),
        mix,
        space: Space::World,
        target_space: Space::World,
    };
    let m = eval(&s, vec![on(2, all(TransformMix::Replace))], &posed(), &[]);
    same(&m[2], &m[4]);
    let base = eval(&s, vec![], &posed(), &[]);
    let m = eval(&s, vec![on(2, all(TransformMix::Before))], &posed(), &[]);
    same(&m[2], &crate::math::mat4_mul(&base[4], &base[2]));
}

#[test]
fn limits() {
    let s = rig();
    let mut l = vec![None; 5];
    l[1] = Some(mat4_from_trs(
        [0.0, 3.0, -1.0],
        quat_from_euler_xyz_degrees([70.0, 0.0, 0.0]),
        [2.0, 1.0, 1.0],
    ));
    let one = |k| eval(&s, vec![on(1, k)], &l, &[])[1];
    let m = one(ConstraintKind::LimitLocation {
        limits: [None, Some([0.0, 2.5]), Some([0.0, 1.0])],
        space: Space::World,
    });
    same(&pos(&m), &[0.0, 2.5, 0.0]);
    let m = one(ConstraintKind::LimitRotation {
        limits: [Some([-10.0, 45.0]), None, None],
        space: Space::Local,
    });
    same(&m[4..12], &euler_xyz_degrees([45.0, 0.0, 0.0])[4..12]);
    same(&m[..3], &[2.0, 0.0, 0.0]);
    let m = one(ConstraintKind::LimitScale {
        limits: [Some([0.5, 1.5]), Some([1.0, 1.0]), None],
        space: Space::Local,
    });
    same(&m[..3], &[1.5, 0.0, 0.0]);
}

#[test]
fn tracking_points_the_axis() {
    let s = rig();
    let t = [3.0, 2.0, -1.0];
    let ext = [at(t), at([0.0, -5.0, 0.0]), at([0.0, 9.0, 0.0])];
    let d = unit([3.0, 1.0, -1.0]).unwrap().map(|x| x as f32);
    let m = eval(
        &s,
        vec![on(
            1,
            ConstraintKind::DampedTrack {
                target: Target::External(0),
                axis: Y,
            },
        )],
        &[],
        &ext,
    );
    same(&m[1][4..7], &d);
    // The smallest turn from +Y to d leaves their common normal alone.
    let n = unit(cross([0.0, 1.0, 0.0], [3.0, 1.0, -1.0]))
        .unwrap()
        .map(|x| x as f32);
    same(&crate::math::mat4_transform_vector(&m[1], n), &n);
    // Children follow.
    same(&pos(&m[2]), &[d[0], 1.0 + d[1], d[2]]);
    // Straight behind: half a turn, still a rotation.
    let m = eval(
        &s,
        vec![on(
            1,
            ConstraintKind::DampedTrack {
                target: Target::External(1),
                axis: Y,
            },
        )],
        &[],
        &ext,
    );
    same(&m[1][4..7], &[0.0, -1.0, 0.0]);
    // Track to: -Z at the target, Y up.
    let look = |target| {
        eval(
            &s,
            vec![on(
                1,
                ConstraintKind::TrackTo {
                    target,
                    axis: SignedAxis {
                        axis: 2,
                        negative: true,
                    },
                    up_axis: 1,
                    up: [0.0, 1.0, 0.0],
                },
            )],
            &[],
            &ext,
        )[1]
    };
    let m = look(Target::External(0));
    same(&m[8..11], &d.map(|x| -x));
    assert!(
        m[5] > 0.0 && m[1].abs() < 1e-6,
        "x stays level, y up: {m:?}"
    );
    let x = Xf::from_mat4(&m).m;
    assert!((m3_det(&x) - 1.0).abs() < 1e-6);
    // Straight up has no upright: finite, and still pointing.
    same(&look(Target::External(2))[8..11], &[0.0, -1.0, 0.0]);
}

#[test]
fn stretch_reaches_and_keeps_volume() {
    let s = rig();
    let ext = [at([0.0, 1.0, 4.0])];
    let run = |bulge| {
        eval(
            &s,
            vec![on(
                1,
                ConstraintKind::StretchTo {
                    target: Target::External(0),
                    axis: Y,
                    rest_length: 1.0,
                    bulge,
                },
            )],
            &[],
            &ext,
        )
    };
    let m = run(1.0);
    // The next joint, at the rest length along Y, lands on the target.
    same(&pos(&m[2]), &[0.0, 1.0, 4.0]);
    let size = Xf::from_mat4(&m[1]).size();
    assert!((size[1] - 4.0).abs() < 1e-6 && (size[0] - 0.5).abs() < 1e-6);
    assert!((size[0] * size[1] * size[2] - 1.0).abs() < 1e-6);
    let size = Xf::from_mat4(&run(0.0)[1]).size();
    assert!((size[0] - 1.0).abs() < 1e-6);
}

#[test]
fn child_of_holds_then_follows() {
    let s = rig();
    let base = eval(&s, vec![], &posed(), &[]);
    let hold = ConstraintKind::ChildOf {
        target: Target::Joint(4),
        inverse: crate::math::mat4_inverse(&base[4]).unwrap(),
        location: true,
        rotation: true,
        scale: true,
    };
    let m = eval(&s, vec![on(3, hold.clone())], &posed(), &[]);
    assert!(near(&m[3], &base[3], 1e-5));
    // Move the parent rigidly: the child moves the same way.
    let mut l = posed();
    l[4] = Some(crate::math::mat4_mul(&at([1.0, 0.0, 0.0]), &l[4].unwrap()));
    let m = eval(&s, vec![on(3, hold)], &l, &[]);
    let p = pos(&base[3]);
    assert!(near(&pos(&m[3]), &[p[0] + 1.0, p[1], p[2]], 1e-5));
}

#[test]
fn ik_reaches_and_children_follow() {
    // Rotated binds, a moved and turned object.
    let mut s = Skeleton::new();
    let q = quat_from_euler_xyz_degrees([20.0, 50.0, -30.0]);
    s.add_bone("a", None, mat4_from_trs([0.0, 1.0, 0.0], q, [1.0; 3]))
        .unwrap();
    s.add_bone("b", Some(0), mat4_from_trs([0.0, 2.0, 0.2], q, [1.0; 3]))
        .unwrap();
    s.add_bone("c", Some(1), mat4_from_trs([0.0, 3.0, 0.0], q, [1.0; 3]))
        .unwrap();
    s.add_bone("tip", Some(2), mat4_from_trs([0.0, 3.5, 0.0], q, [1.0; 3]))
        .unwrap();
    let object = mat4_from_trs(
        [5.0, 0.0, 1.0],
        quat_from_euler_xyz_degrees([0.0, 70.0, 0.0]),
        [1.0; 3],
    );
    let goal = [5.5, 2.0, 1.75];
    let r = ConstrainedRig::new(&s, vec![on(2, ik(Target::External(0), 2))]).unwrap();
    let out = r.evaluate(&[], &object, &[at(goal)]);
    let m = out.matrices();
    same(&mat4_transform_point(&object, pos(&m[2])), &goal);
    assert!(out.ik[0].distance < 1e-6);
    // Lengths hold and the hand's child kept its place on the hand.
    let l = |a: usize, b: usize| crate::math::length(crate::math::sub(pos(&m[a]), pos(&m[b])));
    assert!((l(0, 1) - 1.04f32.sqrt()).abs() < 1e-5 && (l(1, 2) - 1.04f32.sqrt()).abs() < 1e-5);
    assert!((l(2, 3) - 0.5).abs() < 1e-5);
    // Plain local transforms give the same pose.
    let (trs, lost) = r.locals(&out);
    assert!(lost < 1e-6);
    let local: Vec<Option<Mat4>> = trs.iter().map(|t| Some(t.to_mat4())).collect();
    for (a, b) in s.pose_world(&local).iter().zip(&m) {
        assert!(near(a, b, 5e-6), "{a:?}\n{b:?}");
    }
}

#[test]
fn ik_then_the_tips_own_rotation_and_stretch() {
    let s = rig();
    let ext = [mat4_from_trs(
        [0.0, 1.0, 6.0],
        quat_from_euler_xyz_degrees([0.0, 0.0, 90.0]),
        [1.0; 3],
    )];
    let turn = ConstraintKind::CopyRotation {
        target: Target::External(0),
        axes: ALL,
        invert: NONE,
        mix: RotationMix::Replace,
        space: Space::World,
        target_space: Space::World,
    };
    let mut k = ik(Target::External(0), 2);
    let r = ConstrainedRig::new(&s, vec![on(3, k.clone()), on(3, turn.clone())]).unwrap();
    assert_eq!(r.order(), [0, 1]);
    assert_eq!(r.ik_chain(0), [1, 2]);
    let out = r.evaluate(&[], &MAT4_IDENTITY, &ext);
    // Out of reach: straight at it, 2 long, 4 short of it.
    same(&out.position(2), &[0.0, 1.0, 1.0]);
    same(&out.position(3), &[0.0, 1.0, 2.0]);
    assert!((out.ik[0].distance - 4.0).abs() < 1e-5);
    same(&out.matrices()[3][..3], &[0.0, 1.0, 0.0]);
    if let ConstraintKind::Ik { max_stretch, .. } = &mut k {
        *max_stretch = 5.0;
    }
    let out = ConstrainedRig::new(&s, vec![on(3, k)])
        .unwrap()
        .evaluate(&[], &MAT4_IDENTITY, &ext);
    same(&out.position(2), &[0.0, 1.0, 3.0]);
    same(&out.position(3), &[0.0, 1.0, 6.0]);
}

#[test]
fn ik_influence_moves_smoothly() {
    let s = rig();
    let ext = [at([1.0, 1.5, 0.5])];
    let mut last = pos(&eval(&s, vec![], &[], &ext)[3]);
    for i in 1..=20 {
        let mut c = on(3, ik(Target::External(0), 0));
        c.influence = i as f32 / 20.0;
        let p = pos(&eval(&s, vec![c], &[], &ext)[3]);
        let step = crate::math::length(crate::math::sub(p, last));
        assert!(step < 0.4, "jump of {step} at {i}");
        last = p;
    }
    same(&last, &[1.0, 1.5, 0.5]);
}

#[test]
fn targets_run_first_whatever_the_list_order() {
    let s = rig();
    // 3's IK follows 4, which is moved by a constraint listed later.
    let c = vec![
        on(3, ik(Target::Joint(4), 2)),
        on(
            4,
            ConstraintKind::CopyLocation {
                target: Target::External(0),
                axes: ALL,
                invert: NONE,
                offset: false,
                space: Space::World,
                target_space: Space::World,
            },
        ),
    ];
    let r = ConstrainedRig::new(&s, c).unwrap();
    assert_eq!(r.order(), [1, 0]);
    let p = r.evaluate(&[], &MAT4_IDENTITY, &[at([0.7, 2.0, 0.7])]);
    same(&p.position(3), &[0.7, 2.0, 0.7]);
}

#[test]
fn loops_and_bad_chains_are_refused() {
    let s = rig();
    let new = |c| ConstrainedRig::new(&s, c).map(|_| ());
    let track = |j| ConstraintKind::DampedTrack {
        target: Target::Joint(j),
        axis: Y,
    };
    // Itself, a child, each other, the chain's own joint, below the tip.
    assert!(matches!(
        new(vec![on(1, track(1))]),
        Err(ConstraintError::Cycle { .. })
    ));
    assert!(matches!(
        new(vec![on(1, track(3))]),
        Err(ConstraintError::Cycle { .. })
    ));
    match new(vec![on(3, track(4)), on(4, track(3))]) {
        Err(ConstraintError::Cycle { mut joints }) => {
            joints.sort_unstable();
            assert_eq!(joints, [3, 4]);
        }
        r => panic!("{r:?}"),
    }
    for t in [1, 2, 3] {
        assert!(matches!(
            new(vec![on(3, ik(Target::Joint(t), 2))]),
            Err(ConstraintError::Cycle { .. })
        ));
    }
    // A chain up to the root turns everything, joint 4 too.
    assert!(matches!(
        new(vec![on(3, ik(Target::Joint(4), 0))]),
        Err(ConstraintError::Cycle { .. })
    ));
    // A muted one does not count.
    let mut m = on(1, track(3));
    m.mute = true;
    assert_eq!(new(vec![m]), Ok(()));
    assert_eq!(
        new(vec![on(3, ik(Target::External(0), 4))]),
        Err(ConstraintError::ChainTooLong {
            constraint: 0,
            available: 3
        })
    );
    assert_eq!(
        new(vec![
            on(3, ik(Target::External(0), 2)),
            on(2, ik(Target::External(1), 1))
        ]),
        Err(ConstraintError::SharedChain {
            first: 0,
            second: 1,
            joint: 1
        })
    );
    assert_eq!(
        new(vec![on(9, track(1))]),
        Err(ConstraintError::NoJoint {
            constraint: 0,
            joint: 9
        })
    );
    let mut k = ik(Target::External(0), 1);
    if let ConstraintKind::Ik { limits, .. } = &mut k {
        limits.push((1, [None; 3]));
    }
    assert_eq!(
        new(vec![on(3, k)]),
        Err(ConstraintError::LimitOutsideChain {
            constraint: 0,
            joint: 1
        })
    );
}

#[test]
fn collapsed_and_mirrored_joints_stay_finite() {
    let s = rig();
    for scale in [[0.0; 3], [1.0, 0.0, 1.0], [-1.0, 1.0, 1.0], [1e-20; 3]] {
        let mut l = posed();
        l[1] = Some(mat4_from_trs([0.0; 3], [0.0, 0.0, 0.0, 1.0], scale));
        for kind in [
            ik(Target::Joint(4), 2),
            ConstraintKind::DampedTrack {
                target: Target::Joint(4),
                axis: Y,
            },
            ConstraintKind::StretchTo {
                target: Target::Joint(4),
                axis: Y,
                rest_length: 1.0,
                bulge: 1.0,
            },
            ConstraintKind::LimitRotation {
                limits: [Some([0.0, 0.0]); 3],
                space: Space::Local,
            },
            ConstraintKind::LimitScale {
                limits: [Some([0.5, 1.0]); 3],
                space: Space::World,
            },
        ] {
            let mut c = on(3, kind);
            c.influence = 0.7;
            let r = ConstrainedRig::new(&s, vec![c]).unwrap();
            let p = r.evaluate(&l, &MAT4_IDENTITY, &[]);
            assert!(p.matrices().iter().flatten().all(|x| x.is_finite()));
            let (t, _) = r.locals(&p);
            assert!(t.iter().all(|t| t.to_mat4().iter().all(|x| x.is_finite())));
        }
    }
}

/// A small generator of repeatable numbers (splitmix64).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    fn unit(&mut self) -> f32 {
        self.below(1 << 20) as f32 / (1 << 20) as f32
    }
    /// Mostly ordinary, at times nothing, tiny, huge or not a number.
    fn num(&mut self, wild: bool) -> f32 {
        const ODD: [f32; 9] = [
            0.0,
            -0.0,
            1e-20,
            1e-38,
            1e9,
            1e30,
            f32::MAX,
            f32::INFINITY,
            f32::NAN,
        ];
        if self.chance(8) {
            self.below(5) as f32 - 2.0
        } else if wild && self.chance(6) {
            ODD[self.below(ODD.len())]
        } else {
            self.unit() * 6.0 - 3.0
        }
    }
    fn vec(&mut self, wild: bool) -> P {
        std::array::from_fn(|_| self.num(wild))
    }
    fn matrix(&mut self, wild: bool) -> Mat4 {
        let size = if self.chance(70) {
            [1.0; 3]
        } else {
            self.vec(wild)
        };
        let deg = self.vec(false).map(|x| x * 60.0);
        mat4_from_trs(self.vec(wild), quat_from_euler_xyz_degrees(deg), size)
    }
    fn flags(&mut self) -> [bool; 3] {
        std::array::from_fn(|_| self.chance(70))
    }
    fn space(&mut self) -> Space {
        [Space::World, Space::Pose, Space::Local][self.below(3)]
    }
    fn ranges(&mut self, wild: bool, by: f32) -> AxisRanges {
        std::array::from_fn(|_| {
            let (a, b) = (self.num(wild) * by, self.num(wild) * by);
            // Now and then the wrong way round.
            self.chance(60).then(|| {
                if a > b && !self.chance(5) {
                    [b, a]
                } else {
                    [a, b]
                }
            })
        })
    }
    /// Mostly something that does not hang on `joint` (parents come first);
    /// at times any joint, one too many, or an external that is not there.
    fn target(&mut self, joints: usize, joint: usize) -> Target {
        match self.below(20) {
            0..=7 => Target::External(self.below(3)),
            8 => Target::External(3),
            9 => Target::Joint(self.below(joints + 1)),
            _ if joint == 0 => Target::External(0),
            _ => Target::Joint(self.below(joint)),
        }
    }
    fn axis(&mut self) -> SignedAxis {
        SignedAxis {
            axis: self.below(3),
            negative: self.chance(50),
        }
    }
    fn kind(&mut self, skel: &Skeleton, joint: usize, wild: bool) -> ConstraintKind {
        let joints = skel.len();
        let target = self.target(joints, joint);
        let (space, target_space) = (self.space(), self.space());
        match self.below(14) {
            0 => ConstraintKind::CopyLocation {
                target,
                axes: self.flags(),
                invert: self.flags(),
                offset: self.chance(50),
                space,
                target_space,
            },
            1 => ConstraintKind::CopyRotation {
                target,
                axes: self.flags(),
                invert: self.flags(),
                mix: [
                    RotationMix::Replace,
                    RotationMix::Add,
                    RotationMix::Before,
                    RotationMix::After,
                ][self.below(4)],
                space,
                target_space,
            },
            2 => ConstraintKind::CopyScale {
                target,
                axes: self.flags(),
                power: self.num(wild),
                uniform: self.chance(50),
                offset: self.chance(50),
                space,
                target_space,
            },
            3 => ConstraintKind::CopyTransforms {
                target,
                mix: [
                    TransformMix::Replace,
                    TransformMix::Before,
                    TransformMix::After,
                ][self.below(3)],
                space,
                target_space,
            },
            4 => ConstraintKind::LimitLocation {
                limits: self.ranges(wild, 1.0),
                space,
            },
            5 => ConstraintKind::LimitRotation {
                limits: self.ranges(wild, 60.0),
                space,
            },
            6 => ConstraintKind::LimitScale {
                limits: self.ranges(wild, 1.0),
                space,
            },
            7 => ConstraintKind::DampedTrack {
                target,
                axis: self.axis(),
            },
            8 => ConstraintKind::TrackTo {
                target,
                axis: self.axis(),
                up_axis: self.below(3),
                up: self.vec(wild),
            },
            9 => ConstraintKind::StretchTo {
                target,
                axis: self.axis(),
                rest_length: self.num(wild),
                bulge: self.num(wild),
            },
            10 => ConstraintKind::ChildOf {
                target,
                inverse: self.matrix(wild),
                location: self.chance(70),
                rotation: self.chance(70),
                scale: self.chance(70),
            },
            _ => {
                let mut above = Vec::new();
                let mut up = skel.bones.get(joint).and_then(|b| b.parent);
                while let Some(p) = up {
                    above.push(p as usize);
                    up = skel.bones[p as usize].parent;
                }
                let chain_length = self.below(above.len() + 1);
                let chain = match chain_length {
                    0 => above.len(),
                    n => n,
                };
                let limits = if chain > 0 && self.chance(40) {
                    (0..1 + self.below(3))
                        .map(|_| (above[self.below(chain)], self.ranges(wild, 60.0)))
                        .collect()
                } else {
                    Vec::new()
                };
                // Off the chain, or it would be a loop.
                let target = match target {
                    Target::Joint(j) if above[..chain].contains(&j) && self.chance(95) => {
                        Target::External(j % 3)
                    }
                    t => t,
                };
                ConstraintKind::Ik {
                    target,
                    chain_length,
                    pole: self.chance(40).then(|| Target::External(self.below(3))),
                    pole_angle: self.num(wild) * 60.0,
                    iterations: self.below(41) as u32,
                    tolerance: self.chance(20).then(|| self.num(wild)),
                    limits,
                    max_stretch: if self.chance(70) { 1.0 } else { self.num(wild) },
                }
            }
        }
    }
}

/// 20,000 random rigs with random constraints, half of them with zeros,
/// giant numbers, infinities and NaN in every place that takes a number,
/// joints on one spot and binds without a scale: no panic, no endless loop,
/// and every number that comes out is finite.
#[test]
fn random_rigs_always_give_a_finite_pose() {
    let cases = std::env::var("CONSTRAINT_CASES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(20_000u64);
    let (mut solved, mut refused, mut with_ik) = (0u64, 0u64, 0u64);
    let mut slowest = (std::time::Duration::ZERO, 0);
    for case in 0..cases {
        let mut r = Rng(case);
        let wild = case % 2 == 1;
        let joints = 2 + r.below(7);
        let mut s = Skeleton::new();
        for i in 0..joints {
            let parent = (i > 0).then(|| {
                if r.chance(75) {
                    i as u16 - 1
                } else {
                    r.below(i) as u16
                }
            });
            // Finite, as `Skeleton::validate` and every importer ask; at
            // times on the parent's spot (a bone of no length).
            let mut bind = r.matrix(false);
            if let Some(p) = parent.filter(|_| r.chance(15)) {
                bind = s.bones[p as usize].bind;
            }
            s.add_bone(&format!("j{i}"), parent, bind).unwrap();
        }
        let list: Vec<RigConstraint> = (0..1 + r.below(4))
            .map(|_| {
                let joint = if r.chance(1) { joints } else { r.below(joints) };
                RigConstraint {
                    joint,
                    influence: if r.chance(60) { 1.0 } else { r.num(wild) },
                    mute: r.chance(5),
                    kind: r.kind(&s, joint, wild),
                }
            })
            .collect();
        let start = std::time::Instant::now();
        let rig = match ConstrainedRig::new(&s, list.clone()) {
            Ok(rig) => rig,
            Err(e) => {
                assert!(!e.to_string().is_empty());
                refused += 1;
                continue;
            }
        };
        assert_eq!(
            rig.order().len(),
            list.iter().filter(|c| !c.mute).count(),
            "case {case}"
        );
        let local: Vec<Option<Mat4>> = (0..joints)
            .map(|_| r.chance(50).then(|| r.matrix(wild)))
            .collect();
        let object = if r.chance(50) {
            MAT4_IDENTITY
        } else {
            r.matrix(wild)
        };
        let ext: Vec<Mat4> = (0..3).map(|_| r.matrix(wild)).collect();
        let p = rig.evaluate(&local, &object, &ext);
        let m = p.matrices();
        assert!(
            m.iter().flatten().all(|x| x.is_finite()),
            "case {case}: {list:?}"
        );
        let (t, lost) = rig.locals(&p);
        assert!(lost.is_finite(), "case {case}: {list:?}");
        assert!(
            t.iter().flat_map(|t| t.to_mat4()).all(|x| x.is_finite()),
            "case {case}: {list:?}"
        );
        assert!(
            p.ik.iter().all(|i| i.distance.is_finite()),
            "case {case}: {list:?}"
        );
        // The same again, to the bit.
        assert_eq!(
            rig.evaluate(&local, &object, &ext).matrices(),
            m,
            "case {case}"
        );
        slowest = slowest.max((start.elapsed(), case));
        solved += 1;
        with_ik += u64::from(!p.ik.is_empty());
    }
    println!("{solved} solved ({with_ik} with ik), {refused} refused; slowest {slowest:?}");
    assert!(
        solved * 2 > cases && with_ik * 10 > cases,
        "{solved} {with_ik}"
    );
    // 40 steps on 8 joints: milliseconds even unoptimized.
    assert!(
        slowest.0.as_secs() < 5,
        "case {}: {:?}",
        slowest.1,
        slowest.0
    );
}
