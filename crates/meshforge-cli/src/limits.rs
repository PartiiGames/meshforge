//! The face budget (`--max-faces`). The check itself belongs to the core
//! (every op predicts its output size before allocating; error code
//! `budget_exceeded`); the CLI only sets the limit and stores it in the
//! session file. Until the core exposes a setter this is a no-op.

use meshforge::command::Session;

pub fn apply(_session: &mut Session, max_faces: u64) {
    // TODO(lindii-api): call the core's session limit setter once it lands,
    // e.g. `session.set_max_faces(max_faces)`.
    eprintln!(
        "note: --max-faces {max_faces} is stored but not enforced by this meshforge core build yet"
    );
}
