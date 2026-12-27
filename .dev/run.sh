DET=
T="timeout 1200 cargo test --profile loop -p meshforge --features rayon --lib"
$T --no-run > /tmp/b.log 2>&1 || { grep -E '^(error|warning)' -A9 /tmp/b.log | head -${EL:-140}; exit 1; }
grep -E '^warning' -A6 /tmp/b.log | head -40
timeout 300 cargo test --profile loop -p meshforge --features rayon --lib -- --test-threads=4 ${FILTER:-remesh skin_mesh command::schema command::tests_mod} > /tmp/t.log 2>&1; rc=$?
grep -E '^test .*(FAILED|has been running)|^test result' /tmp/t.log; grep -A9 'panicked' /tmp/t.log | head -130
if [ -n "$DET" ]; then MESHFORGE_PRINT_HASHES=1 timeout 900 cargo test --profile loop -p meshforge --features rayon --test determinism -- --nocapture > /tmp/d.log 2>&1; grep -E 'remesh|^error|FAILED|panicked|test result' -A3 /tmp/d.log | head -40; fi
bash .dev/bench.sh
exit $rc
