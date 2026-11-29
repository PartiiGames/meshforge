# Hair cards H1: synthetic grooms

`meshforge hair-bench --repeat 5 --strands 3000 --res 256`, farm job e5beecda, z13flow
(AMD Ryzen AI MAX+ 395, x86_64, 4 CPUs reserved, single-threaded run), rustc 1.100.1,
commit faaa8ea. Synthetic data only (sphere head, procedural guides); no hlab data.

- `hair_bench.md` / `hair_bench.json`: per style and tier, the generation time (median of 5)
  next to every metric (coverage gaps, parting band, stray cards, crossings, overdraw, physics).
- `<style>_<tier>.png`: clay renders, front | back | top. Head in skin clay, shoulders in the
  clothed base-layer colour, guide cards dark hair clay, fill cards lighter.
