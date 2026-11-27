//! The face budget (`--max-faces`). The check itself belongs to the core
//! (every op predicts its output size from its arguments before allocating;
//! error code `budget_exceeded`); the CLI sets the limit on the session and
//! stores it in the session file. Same as `{"op":"set_limits","max_faces":N}`.

use meshforge::command::Session;

pub fn apply(session: &mut Session, max_faces: u64) {
    session.set_max_faces(max_faces);
}
