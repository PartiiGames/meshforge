//! `<case>.tail.f32`: the last frames of a cloth run, written by both
//! benchmark sides for bench-quality's mean crossing count.

use meshforge::Point3;

/// `<case>.tail.f32`: `MFXT`, frame count and vertex count (u32 LE), then
/// every frame's positions as f32 LE (x, y, z per vertex).
pub fn write(path: &std::path::Path, frames: &[Vec<Point3>]) -> std::io::Result<()> {
    let nv = frames.first().map_or(0, |f| f.len());
    let mut b = Vec::with_capacity(12 + frames.len() * nv * 12);
    b.extend_from_slice(b"MFXT");
    b.extend_from_slice(&(frames.len() as u32).to_le_bytes());
    b.extend_from_slice(&(nv as u32).to_le_bytes());
    for fr in frames {
        assert_eq!(fr.len(), nv, "every tail frame has the same vertices");
        for q in fr {
            for c in q {
                b.extend_from_slice(&c.to_le_bytes());
            }
        }
    }
    std::fs::write(path, b)
}

/// Reads a [`write`] file.
pub fn read(path: &std::path::Path) -> Result<Vec<Vec<Point3>>, String> {
    let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bad = || format!("{}: not a tail file", path.display());
    if b.len() < 12 || &b[..4] != b"MFXT" {
        return Err(bad());
    }
    let u = |k: usize| u32::from_le_bytes(b[k..k + 4].try_into().unwrap()) as usize;
    let (nf, nv) = (u(4), u(8));
    if nf == 0 || nv == 0 {
        return Err(format!("{}: no frames or no vertices", path.display()));
    }
    let size = nf.checked_mul(nv).and_then(|x| x.checked_mul(12)).and_then(|x| x.checked_add(12));
    if size != Some(b.len()) {
        return Err(bad());
    }
    let fl = |k: usize| f32::from_le_bytes(b[k..k + 4].try_into().unwrap());
    Ok((0..nf)
        .map(|fr| {
            (0..nv)
                .map(|v| {
                    let at = 12 + (fr * nv + v) * 12;
                    [fl(at), fl(at + 4), fl(at + 8)]
                })
                .collect()
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_file_round_trips() {
        let dir = std::env::temp_dir().join(format!("mf-tail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.tail.f32");
        let frames = vec![vec![[1.0, 2.0, 3.0], [4.0, 5.0, -6.5]], vec![[0.0; 3], [1e-3, 2e-3, 3e-3]]];
        write(&p, &frames).unwrap();
        assert_eq!(read(&p).unwrap(), frames);
        std::fs::write(&p, b"MFXT\x01\0\0\0\x02\0\0\0").unwrap();
        assert!(read(&p).is_err());
        // No frames, no vertices, and counts whose size overflows.
        std::fs::write(&p, b"MFXT\0\0\0\0\x02\0\0\0").unwrap();
        assert!(read(&p).is_err());
        std::fs::write(&p, b"MFXT\x01\0\0\0\0\0\0\0").unwrap();
        assert!(read(&p).is_err());
        std::fs::write(&p, b"MFXT\xff\xff\xff\xff\xff\xff\xff\xff").unwrap();
        assert!(read(&p).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
