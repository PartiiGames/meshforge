//! The face budgets (`--max-faces`, `--max-total-faces`). The checks belong
//! to the core (every op predicts its output size from its arguments before
//! allocating; error code `budget_exceeded`, with `"limit_kind":"total"` for
//! the session-wide one); the CLI sets the limits on the session and stores
//! them in the session file. Same as
//! `{"op":"set_limits","max_faces":N,"max_total_faces":M}`.

use meshforge::command::Session;

pub fn apply(session: &mut Session, max_faces: Option<u64>, max_total_faces: Option<u64>) {
    if let Some(m) = max_faces {
        session.set_max_faces(m);
    }
    if let Some(m) = max_total_faces {
        session.set_max_total_faces(m);
    }
}
