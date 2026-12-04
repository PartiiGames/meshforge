## Rigging and the bent pose

Rig the creature in the session: `create_skeleton` (joints `{name, parent?, head, tail?}`, parents
first, Y up, the animal facing +Z) and `auto_weights` on its mesh objects (`mf ops create_skeleton
auto_weights`). Join the body parts into as few objects as makes sense before weighting.

Check the rig with a bent pose: `@MF@ pose <<'EOF_J'` `{"<joint>": [rx, ry, rz], ...}` `EOF_J`
(degrees, local rotation at each named joint, children follow). It exports the session, poses a
copy (the session itself stays in bind pose), renders it, and prints the PNG path. The last pose
you send is the one shown to the judges next to the bind pose: bend all four legs (a walking
stride) and the tail clearly, and make sure nothing tears, collapses or pulls along a part it
should not.
