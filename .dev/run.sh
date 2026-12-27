set -o pipefail
cargo test --release -p meshforge --features rayon --lib -- --test-threads=4 ops::remesh ops::skin_mesh command::tests_remesh command::schema command::tests_modifiers 2>&1 | grep -E "^(error|warning: unused)|^ +-->|^test result|FAILED|panicked|^  left|^ right|assert" -A6 | head -150
