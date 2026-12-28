//! What a four-legged animal is described by: species, dials, colours.
//!
//! Three kinds of number, each named on its field:
//! * **shape dials**, 0..=1 with 0.5 = the species' average;
//! * **amounts**, 0..=1 with 0 = none;
//! * **part scales**, multipliers with 1 = unchanged.
//!
//! Lengths are metres, angles degrees. Numbers outside their range are
//! clamped and reported; unknown names, bad colours, a wrong version and
//! non-finite numbers are errors.

use crate::ops::asset::err;
use crate::ops::creature_ranges::{DIAL, EAR_SIZE, EYE_SIZE, HEAD_SIZE, HEIGHT, TAIL_LENGTH};
use crate::ops::ShapeError;

/// The newest version of [`AnimalSpec`]. The fields are those of version 1;
/// the animals look better. This build reads both: version 1 draws the
/// animals of meshforge 0.7.0, to the bit.
pub const ANIMAL_SPEC_VERSION: u32 = 2;

macro_rules! names {
    ($(#[$m:meta])* $t:ident { $($(#[$vm:meta])* $v:ident = $n:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $t { $($(#[$vm])* $v),+ }
        impl $t {
            /// Every value, in documentation order.
            pub const ALL: &'static [$t] = &[$($t::$v),+];
            /// Every wire name, in the same order.
            pub const NAMES: &'static [&'static str] = &[$($n),+];
            /// The wire name.
            pub fn name(self) -> &'static str {
                match self { $($t::$v => $n),+ }
            }
            /// The value called `s`; the error names `field` and lists the
            /// allowed names.
            pub fn parse(field: &str, s: &str) -> Result<$t, ShapeError> {
                match s {
                    $($n => Ok($t::$v),)+
                    _ => Err(err(
                        field,
                        format!("unknown name \"{s}\""),
                        format!("one of: {}", Self::NAMES.join(", ")),
                        format!("e.g. \"{}\"", Self::NAMES[0]),
                    )),
                }
            }
        }
    };
}

/// Which animal: proportions, feet, ears, tail and coat defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Species {
    /// A medium, short-haired dog.
    Dog,
    /// A house cat.
    Cat,
    /// A fox with a bushy tail.
    Fox,
    /// Not finished: [`super::animal`] refuses it.
    #[doc(hidden)]
    Horse,
}

impl Species {
    /// Every value on offer, in documentation order.
    pub const ALL: &'static [Species] = &[Species::Dog, Species::Cat, Species::Fox];
    /// Every wire name, in the same order.
    pub const NAMES: &'static [&'static str] = &["dog", "cat", "fox"];

    /// The wire name.
    pub fn name(self) -> &'static str {
        match self {
            Species::Dog => "dog",
            Species::Cat => "cat",
            Species::Fox => "fox",
            Species::Horse => "horse",
        }
    }

    /// The species called `s`; the error names `field` and lists the
    /// allowed names.
    pub fn parse(field: &str, s: &str) -> Result<Species, ShapeError> {
        match s {
            "dog" => Ok(Species::Dog),
            "cat" => Ok(Species::Cat),
            "fox" => Ok(Species::Fox),
            _ => Err(refuse(field, s)),
        }
    }
}

/// The error for a species that is not on offer.
pub(super) fn refuse(field: &str, s: &str) -> ShapeError {
    let what = if s == "horse" { "\"horse\" is not available yet".into() } else { format!("unknown name \"{s}\"") };
    err(field, what, format!("one of: {}", Species::NAMES.join(", ")), "e.g. \"dog\"")
}

names! {
    /// Ear shape.
    EarShape {
        /// Upright, pointed.
        Pointed = "pointed",
        /// Upright, round tipped.
        Round = "round",
        /// Hanging beside the cheek.
        Floppy = "floppy",
    }
}

names! {
    /// Coat pattern, in the second colour.
    CoatPattern {
        /// One colour.
        Solid = "solid",
        /// Pale belly, chest, muzzle and paws.
        Belly = "belly",
        /// Dark back over the main colour.
        Saddle = "saddle",
        /// Large irregular patches.
        Patches = "patches",
        /// Small spots.
        Spots = "spots",
        /// Stripes across back and legs.
        Stripes = "stripes",
        /// Coloured lower legs, with a blaze on the face.
        Socks = "socks",
    }
}

/// A four-legged animal. `None` = the species' own value.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimalSpec {
    /// 1 or 2, see [`ANIMAL_SPEC_VERSION`].
    pub version: u32,
    /// Which animal.
    pub species: Species,
    /// Drives every random choice (coat pattern).
    pub seed: u32,
    /// Height at the withers, metres, 0.08..=3.
    pub height: Option<f32>,
    /// Shape dial: leg length.
    pub leg_length: f32,
    /// Shape dial: body length.
    pub body_length: f32,
    /// Shape dial: how round the body is.
    pub girth: f32,
    /// Shape dial: chest depth.
    pub chest_depth: f32,
    /// Shape dial: neck length.
    pub neck_length: f32,
    /// Shape dial: muzzle length.
    pub muzzle_length: f32,
    /// Part scale: head, 0.6..=1.6.
    pub head_size: f32,
    /// Part scale: ears, 0.5..=1.8.
    pub ear_size: f32,
    /// Part scale: tail length, 0.3..=1.8.
    pub tail_length: f32,
    /// Part scale: eyes, 0.7..=1.5.
    pub eye_size: f32,
    /// Ear shape.
    pub ear_shape: Option<EarShape>,
    /// Amount: how far the tail curls up over the back.
    pub tail_curl: Option<f32>,
    /// Main coat colour, sRGB.
    pub coat: Option<[u8; 3]>,
    /// Second coat colour, sRGB.
    pub coat2: Option<[u8; 3]>,
    /// Coat pattern.
    pub pattern: Option<CoatPattern>,
    /// Amount: strength of the pattern.
    pub pattern_amount: f32,
    /// Iris colour, sRGB.
    pub eye_color: Option<[u8; 3]>,
}

impl AnimalSpec {
    /// The average animal of a species.
    pub fn new(species: Species) -> AnimalSpec {
        AnimalSpec {
            version: ANIMAL_SPEC_VERSION,
            species,
            seed: 0,
            height: None,
            leg_length: 0.5,
            body_length: 0.5,
            girth: 0.5,
            chest_depth: 0.5,
            neck_length: 0.5,
            muzzle_length: 0.5,
            head_size: 1.0,
            ear_size: 1.0,
            tail_length: 1.0,
            eye_size: 1.0,
            ear_shape: None,
            tail_curl: None,
            coat: None,
            coat2: None,
            pattern: None,
            pattern_amount: 1.0,
            eye_color: None,
        }
    }

    /// Drawn as in version 1? The horse has no other look yet.
    pub(super) fn is_old(&self) -> bool {
        self.version == 1 || self.species == Species::Horse
    }

    /// The spec with every number in its range, and a note per number that
    /// was moved.
    pub fn validated(&self) -> Result<(AnimalSpec, Vec<String>), ShapeError> {
        let mut s = self.clone();
        let mut notes = Vec::new();
        if !(1..=ANIMAL_SPEC_VERSION).contains(&s.version) {
            return Err(err(
                "version",
                format!("this build does not read version {}", s.version),
                "1 (as meshforge 0.7.0 drew them) or 2",
                format!("use \"version\":{ANIMAL_SPEC_VERSION} or leave it out"),
            ));
        }
        let mut clamp = |name: &str, v: &mut f32, range: (f64, f64)| -> Result<(), ShapeError> {
            let (lo, hi) = (range.0 as f32, range.1 as f32);
            if !v.is_finite() {
                return Err(err(
                    name,
                    "must be a finite number",
                    format!("{lo}..{hi}"),
                    "drop it for the average",
                ));
            }
            let c = v.clamp(lo, hi);
            if c != *v {
                notes.push(format!("{name} {v} is outside {lo}..{hi}: used {c}"));
                *v = c;
            }
            Ok(())
        };
        if let Some(h) = &mut s.height {
            clamp("height", h, HEIGHT)?;
        }
        clamp("leg_length", &mut s.leg_length, DIAL)?;
        clamp("body_length", &mut s.body_length, DIAL)?;
        clamp("girth", &mut s.girth, DIAL)?;
        clamp("chest_depth", &mut s.chest_depth, DIAL)?;
        clamp("neck_length", &mut s.neck_length, DIAL)?;
        clamp("muzzle_length", &mut s.muzzle_length, DIAL)?;
        clamp("head_size", &mut s.head_size, HEAD_SIZE)?;
        clamp("ear_size", &mut s.ear_size, EAR_SIZE)?;
        clamp("tail_length", &mut s.tail_length, TAIL_LENGTH)?;
        clamp("eye_size", &mut s.eye_size, EYE_SIZE)?;
        if let Some(c) = &mut s.tail_curl {
            clamp("tail_curl", c, DIAL)?;
        }
        clamp("pattern_amount", &mut s.pattern_amount, DIAL)?;
        Ok((s, notes))
    }
}

/// `#rrggbb` (or `rrggbb`) as sRGB bytes.
pub fn parse_hex_color(field: &str, s: &str) -> Result<[u8; 3], ShapeError> {
    let h = s.strip_prefix('#').unwrap_or(s);
    if h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
        let b = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).expect("hex digits");
        return Ok([b(0), b(2), b(4)]);
    }
    Err(err(
        field,
        format!("\"{s}\" is not a colour"),
        "\"#rrggbb\" (sRGB hex)",
        "e.g. \"#c98d4b\"",
    ))
}
