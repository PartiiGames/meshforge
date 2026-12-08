# SPDX-License-Identifier: MIT OR Apache-2.0
"""Which cases a full run (no --case) includes. Shared by blender_bench.py;
meshforge-bench and bench-quality apply the same rule in Rust."""

# "planned": not built yet. "reference": converged references (hours of path
# tracing), run only when named with --case.
SKIP_IN_FULL_RUN = ("planned", "reference")


def full_run_cases(spec):
    """The cases a run without --case includes, in file order."""
    return [c for c in spec["cases"] if c.get("status", "active") not in SKIP_IN_FULL_RUN]
