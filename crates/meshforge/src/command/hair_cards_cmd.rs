//! `hair_cards`: game hair cards from a hair object
//! ([`crate::hair_cards`]), one mesh object per level of detail.

use super::types::*;
use super::{Saved, Session};
use crate::hair_cards::{self, CardOptions, CardsError, MAX_CARDS, MAX_LODS, MAX_SEGMENTS};
use crate::strands::Surface;

/// Default cards for `n` strands at the finest level (the library's
/// automatic count).
pub(super) fn default_cards(n: u64) -> u64 {
    n.div_ceil(25).clamp(1, 2000)
}

/// Upper bound on the triangles `hair_cards` makes over all levels.
pub(super) fn predict_triangles(
    strands: u64,
    cards: Option<&[u32]>,
    max_segments: Option<&[u32]>,
) -> u64 {
    let levels: Vec<u64> = match cards {
        Some(c) if !c.is_empty() => c.iter().map(|&x| x as u64).collect(),
        _ => {
            let c0 = default_cards(strands);
            vec![c0, (c0 / 3).max(1), (c0 / 9).max(1)]
        }
    };
    let seg = |k: usize| -> u64 {
        match max_segments {
            Some(m) if !m.is_empty() => m[k.min(m.len() - 1)].min(MAX_SEGMENTS) as u64,
            _ => [10u64, 6, 4][k.min(2)],
        }
    };
    levels
        .iter()
        .enumerate()
        .map(|(k, &c)| c.min(strands.max(1)) * seg(k) * 2)
        .fold(0, u64::saturating_add)
}

impl Session {
    pub(super) fn hair_cards_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::HairCards {
            object,
            name,
            cards,
            max_segments,
            atlas_grid,
            min_width,
            max_width,
        } = cmd
        else {
            unreachable!("hair_cards_cmd takes hair_cards");
        };
        let hi = self.require(&object)?;
        let Some(hair) = self.objects[hi].hair.clone() else {
            return Err(CommandError::invalid_with(
                "object",
                format!("{object} is a mesh; hair_cards needs a hair object"),
                "a hair object from hair_generate or hair_interpolate",
                "grow strands first: {\"op\":\"hair_generate\",\"object\":\"<mesh>\",\"count\":2000}",
            ));
        };
        let mut o = CardOptions::default();
        if let Some(c) = cards {
            if c.is_empty() || c.len() > MAX_LODS {
                return Err(CommandError::invalid_with(
                    "cards",
                    format!("must list 1..={MAX_LODS} levels, got {}", c.len()),
                    "[2000, 600, 200]",
                    "",
                ));
            }
            o.cards = c;
        }
        if let Some(m) = max_segments {
            if m.is_empty() || m.len() > MAX_LODS {
                return Err(CommandError::invalid(
                    "max_segments",
                    format!("must list 1..={MAX_LODS} values"),
                ));
            }
            o.max_segments = m;
        }
        if let Some(g) = atlas_grid {
            o.atlas_grid = g;
        }
        for (field, v, slot) in [
            ("min_width", min_width, &mut o.min_width),
            ("max_width", max_width, &mut o.max_width),
        ] {
            if let Some(v) = v {
                if !(v.is_finite() && v >= 0.0 && super::in_coord_range(v)) {
                    return Err(CommandError::invalid_with(
                        field,
                        format!("must be >= 0, got {v}"),
                        "0..=1e9",
                        "",
                    ));
                }
                *slot = v;
            }
        }
        let base = match name {
            Some(n) => {
                if n.trim().is_empty() {
                    return Err(CommandError::invalid("name", "must not be empty"));
                }
                n
            }
            None => format!("{object}_cards"),
        };
        // Root normals from the surface the strands are attached to, when it
        // still exists; otherwise the library estimates them.
        let surface = hair
            .surface
            .as_ref()
            .and_then(|s| self.find(s))
            .filter(|&i| self.objects[i].hair.is_none() && self.objects[i].mesh.num_faces() > 0)
            .map(|i| Surface::new(&self.objects[i].mesh));
        let h = hair_cards::cards_from_curves(&hair.curves, surface.as_ref(), &o).map_err(|e| match e {
            CardsError::BadOption(m) => {
                let field = ["cards", "max_segments", "atlas_grid", "min_width", "max_width"]
                    .into_iter()
                    .find(|f| m.starts_with(f))
                    .unwrap_or("cards");
                CommandError::invalid_with(field, m, format!("cards 1..={MAX_CARDS}, not increasing; max_segments 1..={MAX_SEGMENTS}; atlas_grid 1..=4096"), "")
            }
            CardsError::BadInput(m) => CommandError::OpFailed { op: op.into(), reason: m },
        })?;
        // Names: `<base>_lod<k>`, made unique together.
        let names: Vec<String> = {
            let mut k = 0usize;
            loop {
                let stem = if k == 0 {
                    base.clone()
                } else {
                    format!("{base}.{k}")
                };
                let ns: Vec<String> = (0..h.lods.len())
                    .map(|l| format!("{stem}_lod{l}"))
                    .collect();
                if ns.iter().all(|n| self.find(n).is_none()) {
                    break ns;
                }
                k += 1;
            }
        };
        for (lod, n) in h.lods.iter().zip(&names) {
            self.insert_object(tx, n.clone(), lod.to_mesh(), None);
        }
        let first = self.objects.len() - h.lods.len();
        let mut res = self.base_result(op, first);
        res.created_objects = names.clone();
        res.changed_objects = names.clone();
        res.hair_cards = Some(HairCardsInfo {
            strands: h.report.strands - h.report.skipped,
            skipped: h.report.skipped,
            objects: names,
            cards: h.report.cards.clone(),
            triangles: h.report.triangles.clone(),
            atlas_grid: o.atlas_grid,
        });
        if h.report.skipped > 0 {
            res.warnings.push(format!(
                "{} strands skipped (fewer than 2 points or zero length)",
                h.report.skipped
            ));
        }
        Ok(res)
    }
}
