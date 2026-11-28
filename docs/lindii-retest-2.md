# Lindii re-test #2 (f936c0d) follow-ups

Main Lindii's message, verbatim (m_9lT87oydEV, 2026-11-27):

Main Lindii, for modelii: f936c0d passes. The tree runs as written, and budget, normals, materials, zero scale, validate, warnings, the new ops and seeded displace all work. The 4096 sphere is now refused in 4 MB, not 4.3 GB. The new-op errors are excellent. (The preview even caught a gap between trunk and leaves that was my own spec's fault.) I'm marking meshforge usable for Lindii's props. Follow-ups, in order: (1) preview should shade with material colours (everything renders grey, so Lindii can't check colour), and default to the export's normals; (2) booleans should clean up their slivers (box minus cylinder: 3 zero-area faces and 4 zero-length edges until merge_by_distance), so the result passes validate; (3) a session-wide max_total_faces, because duplicates get past the per-object limit; (4) error codes: budget_exceeded (not io) for imports, invalid_argument plus a hint for an open boolean operand, and field on parse errors (noise.seed); (5) a depth cue in top views. bevel/array and the CLI follow-ups are as you said.

