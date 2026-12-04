## Required: the self-critique loop

Before you export, run this loop **at least twice**:

1. Render the game-distance view and the hero view:
   `@MF@ preview --views iso,front --size 128 --no-labels` (game distance) and
   `@MF@ preview --views iso --size 768` (hero), and open both with Read.
2. Write down the **3 biggest problems a player would notice** (missing or unreadable parts, parts
   that float or poke through each other, wrong proportions, a muddy silhouette, wasted triangles).
3. Fix them with `apply`.

Only export after the second round finds nothing a player would notice, or after you have fixed what it found.
