//! The same promise as in `sessions_060.rs` for the files meshforge 0.7.0
//! saved: `data/sessions-0.7.0` (`make.py` there makes them) covers what
//! 0.7.0 added or changed, and files of 0.6.0 that it went on with.

mod session_files;

use session_files::{expected, open_all, open_all_again};

/// Files in the corpus.
const CASES: usize = 42;

#[test]
fn sessions_of_070_open_and_are_what_they_were() {
    let bad = open_all("0.7.0", expected("0.7.0", CASES));
    assert!(bad.is_empty(), "{bad}");
}

/// Added to and saved by this version: `log_060` stays what 0.7.0 wrote, how
/// many of the commands 0.6.0 ran.
#[test]
fn sessions_of_070_open_again_after_this_version_saved_them() {
    let bad = open_all_again("0.7.0", expected("0.7.0", CASES), |log_060, _| {
        assert!(log_060.is_u64(), "0.7.0 always wrote it");
        log_060.clone()
    });
    assert!(bad.is_empty(), "{bad}");
}
