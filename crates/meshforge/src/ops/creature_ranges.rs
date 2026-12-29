//! Ranges of the `animal` numbers, (smallest, largest): what the op clamps
//! to and what the command schema says, from one place.

/// Shape dials (0.5 = average) and amounts (0 = none).
pub const DIAL: (f64, f64) = (0.0, 1.0);
/// Height at the withers, metres.
pub const HEIGHT: (f64, f64) = (0.08, 3.0);
/// Part scale: head.
pub const HEAD_SIZE: (f64, f64) = (0.6, 1.6);
/// Part scale: eyes.
pub const EYE_SIZE: (f64, f64) = (0.7, 1.5);
/// Part scale: ears.
pub const EAR_SIZE: (f64, f64) = (0.5, 1.8);
/// Part scale: tail length.
pub const TAIL_LENGTH: (f64, f64) = (0.3, 1.8);
