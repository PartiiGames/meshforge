//! The result-curves file both benches write for hair cases (`.mfhc`),
//! read by `bench-quality`. Little endian:
//!
//! ```text
//! b"MFHC" u32 version (1) u32 curves u32 points
//! u32 offsets[curves + 1]      (strand i = points offsets[i]..offsets[i+1])
//! f32 positions[points * 3]
//! ```
//!
//! Blender writes it from `curves.curve_offset_data` and the `position`
//! attribute (bench-blender/blender_bench.py, `write_curvefile`).

use std::path::Path;

/// Strands as plain arrays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CurveFile {
    /// One more than the strand count, starting at 0.
    pub offsets: Vec<u32>,
    /// Points, strand after strand, root first.
    pub positions: Vec<[f32; 3]>,
}

impl CurveFile {
    /// Writes the file.
    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        let n = self.offsets.len().saturating_sub(1);
        let mut b = Vec::with_capacity(16 + self.offsets.len() * 4 + self.positions.len() * 12);
        b.extend_from_slice(b"MFHC");
        for x in [1u32, n as u32, self.positions.len() as u32] {
            b.extend_from_slice(&x.to_le_bytes());
        }
        for o in &self.offsets {
            b.extend_from_slice(&o.to_le_bytes());
        }
        for p in &self.positions {
            for x in p {
                b.extend_from_slice(&x.to_le_bytes());
            }
        }
        std::fs::write(path, b)
    }

    /// Reads and checks a file.
    pub fn read(path: &Path) -> Result<CurveFile, String> {
        let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let bad = |s: &str| format!("{}: {s}", path.display());
        if b.len() < 16 || &b[0..4] != b"MFHC" {
            return Err(bad("not an MFHC file"));
        }
        let u = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        if u(4) != 1 {
            return Err(bad("unknown version"));
        }
        let (n, np) = (u(8) as usize, u(12) as usize);
        if b.len() != 16 + (n + 1) * 4 + np * 12 {
            return Err(bad("size does not match the header"));
        }
        let offsets: Vec<u32> = (0..=n).map(|i| u(16 + i * 4)).collect();
        let base = 16 + (n + 1) * 4;
        let fl = |i: usize| f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let positions = (0..np)
            .map(|i| [fl(base + i * 12), fl(base + i * 12 + 4), fl(base + i * 12 + 8)])
            .collect();
        if offsets[0] != 0
            || offsets.windows(2).any(|w| w[1] < w[0] + 1)
            || offsets[n] as usize != np
        {
            return Err(bad("bad offsets"));
        }
        Ok(CurveFile { offsets, positions })
    }

    /// As `meshforge::strands::Curves` (positions and offsets only).
    pub fn to_curves(&self) -> meshforge::strands::Curves {
        meshforge::strands::Curves {
            offsets: self.offsets.clone(),
            positions: self.positions.clone(),
            ..Default::default()
        }
    }
}
