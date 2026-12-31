//! `vehicle`: a ready-made vehicle (see [`crate::ops::vehicle`]) as five
//! objects, the body and four wheels parented to it, each wheel with its
//! origin at its hub, with its materials and pictures.

use super::types::{Command, CommandError, CommandResult, MaterialInfo, VehicleColor, VehicleStyleArg};
use super::{tags, ObjectNode, Saved, Session};
use crate::attr::{AttrData, AttrDomain, COLOR0, MATERIAL, NORMAL};
use crate::ops::{self, VehicleMat, VehicleObject, VehicleParams, VehicleStyle};
use crate::scene_graph::Affine;
use crate::Mesh;

/// Colour names a recipe may use, linear RGB. The first eight are what
/// `seed` picks from.
const COLORS: [(&str, [f32; 3]); 16] = [
    ("red", [0.48, 0.012, 0.012]),
    ("blue", [0.012, 0.075, 0.36]),
    ("white", [0.78, 0.78, 0.76]),
    ("green", [0.015, 0.16, 0.055]),
    ("orange", [0.72, 0.14, 0.008]),
    ("silver", [0.42, 0.44, 0.46]),
    ("yellow", [0.80, 0.44, 0.010]),
    ("teal", [0.010, 0.22, 0.24]),
    ("black", [0.012, 0.012, 0.014]),
    ("grey", [0.13, 0.135, 0.14]),
    ("gray", [0.13, 0.135, 0.14]),
    ("brown", [0.13, 0.05, 0.02]),
    ("purple", [0.13, 0.025, 0.28]),
    ("pink", [0.75, 0.16, 0.34]),
    ("gold", [0.55, 0.32, 0.06]),
    ("beige", [0.58, 0.46, 0.31]),
];

fn bad_color(got: &str) -> CommandError {
    let names: Vec<&str> = COLORS.iter().map(|c| c.0).collect();
    CommandError::invalid_with(
        "color",
        format!("'{got}' is not a colour this op knows"),
        "a name, \"#rrggbb\", or linear [r, g, b] with each 0..=1",
        format!("names: {}", names.join(", ")),
    )
}

fn color_of(c: Option<&VehicleColor>, seed: u32) -> Result<[f32; 3], CommandError> {
    match c {
        None => Ok(COLORS[(seed % 8) as usize].1),
        Some(VehicleColor::Rgb(c)) => {
            if c.iter().all(|x| x.is_finite() && (0.0..=1.0).contains(x)) {
                Ok(*c)
            } else {
                Err(CommandError::invalid_with(
                    "color",
                    format!("each value must be 0..=1, got {c:?}"),
                    "linear [r, g, b], 0 to 1",
                    "for 0..255 values write \"#rrggbb\"",
                ))
            }
        }
        Some(VehicleColor::Name(n)) => {
            let shown: String = n.chars().take(40).collect();
            let low = n.trim().to_ascii_lowercase();
            if let Some(c) = COLORS.iter().find(|c| c.0 == low) {
                return Ok(c.1);
            }
            let hex = low.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii());
            let v = hex.and_then(|h| u32::from_str_radix(h, 16).ok());
            let v = v.ok_or_else(|| bad_color(&shown))?;
            Ok([16, 8, 0].map(|s| {
                let x = ((v >> s) & 255) as f32 / 255.0;
                if x <= 0.04045 {
                    x / 12.92
                } else {
                    libm::powf((x + 0.055) / 1.055, 2.4)
                }
            }))
        }
    }
}

/// The kernel parameters of a `vehicle` command (`None` for any other).
pub(super) fn params_of(cmd: &Command) -> Option<VehicleParams> {
    let Command::Vehicle {
        style,
        length,
        center,
        wheel_size,
        cabin_height,
        ride_height,
        seed,
        roof_rack,
        spoiler,
        spare_wheel,
        far,
        ..
    } = cmd
    else {
        return None;
    };
    Some(VehicleParams {
        style: match style.unwrap_or_default() {
            VehicleStyleArg::Car => VehicleStyle::Car,
            VehicleStyleArg::Pickup => VehicleStyle::Pickup,
            VehicleStyleArg::Van => VehicleStyle::Van,
            VehicleStyleArg::Bus => VehicleStyle::Bus,
            VehicleStyleArg::Truck => VehicleStyle::Truck,
            VehicleStyleArg::Sports => VehicleStyle::Sports,
            VehicleStyleArg::Tractor => VehicleStyle::Tractor,
        },
        length: *length,
        center: center.unwrap_or([0.0; 3]),
        wheel_size: wheel_size.unwrap_or(1.0),
        cabin_height: cabin_height.unwrap_or(1.0),
        ride_height: ride_height.unwrap_or(1.0),
        seed: seed.unwrap_or(0),
        roof_rack: roof_rack.unwrap_or(false),
        spoiler: spoiler.unwrap_or(false),
        spare_wheel: spare_wheel.unwrap_or(false),
        far: far.unwrap_or(false),
    })
}

/// The mesh of one object, `materials[k]` its session material `k`.
fn mesh_of(o: &VehicleObject, materials: &[i32; 4]) -> Mesh {
    let mut mesh = Mesh::from_polygons(&o.positions, &o.faces).expect("vehicle shells are valid");
    let uvs: Vec<[f32; 2]> = o.uvs.iter().flatten().copied().collect();
    crate::primitives::assign_uvs(&mut mesh, &uvs);
    let corners: Vec<usize> = mesh
        .faces()
        .flat_map(|f| mesh.face_halfedges(f).map(|h| h.index()).collect::<Vec<_>>())
        .collect();
    let mut color = vec![[1.0f32; 4]; mesh.halfedge_slots()];
    let mut normal = vec![[0.0f32, 1.0, 0.0]; mesh.halfedge_slots()];
    let values = o.colors.iter().flatten().zip(o.normals.iter().flatten());
    for (&h, (c, n)) in corners.iter().zip(values) {
        color[h] = [c[0], c[1], c[2], 1.0];
        normal[h] = *n;
    }
    ops::ensure_shading(&mut mesh);
    let _ = mesh.set_attr(AttrDomain::Corner, COLOR0, AttrData::Vec4(color));
    let _ = mesh.set_attr(AttrDomain::Corner, NORMAL, AttrData::Vec3(normal));
    let layer = o.materials.iter().map(|&m| materials[m as usize]).collect();
    let _ = mesh.set_attr(AttrDomain::Face, MATERIAL, AttrData::I32(layer));
    for (i, t) in o.tags.iter().enumerate() {
        let faces: Vec<u32> = (0..o.face_tag.len() as u32)
            .filter(|&f| usize::from(o.face_tag[f as usize]) == i)
            .collect();
        tags::set(&mut mesh, &faces, t, true);
    }
    mesh
}

impl Session {
    #[inline(never)]
    pub(super) fn vehicle_cmd(
        &mut self,
        tx: &mut Vec<Saved>,
        op: &str,
        cmd: &Command,
    ) -> Result<CommandResult, CommandError> {
        let Command::Vehicle { name, color, .. } = cmd else {
            unreachable!("vehicle_cmd takes a vehicle command")
        };
        let params = params_of(cmd).expect("vehicle command");
        let color = color_of(color.as_ref(), params.seed)?;
        let built = ops::vehicle(&params)?;
        // `taxi` makes taxi_body, taxi_wheel_front_left, ...; without a
        // name the parts keep their plain names, made unique together.
        let full = |prefix: &str, part: &str| match prefix {
            "" => part.to_string(),
            p => format!("{p}_{part}"),
        };
        let prefix = match name {
            Some(n) => {
                for o in &built {
                    self.check_new_name(&full(n, o.name))?;
                }
                n.clone()
            }
            None => {
                let free = |p: &str| built.iter().all(|o| self.object(&full(p, o.name)).is_none());
                if free("") {
                    String::new()
                } else {
                    (2..)
                        .map(|i| format!("vehicle{i}"))
                        .find(|p| free(p))
                        .expect("unbounded")
                }
            }
        };
        let mut warnings: Vec<String> = Vec::new();
        let low = ops::lowest_vehicle_ride(&params);
        if params.ride_height < low {
            // Rounded up, so the value named here gives no warning.
            let low = libm::ceilf(low * 100.0) / 100.0;
            warnings.push(format!(
                "ride_height {} is lower than wheel_size {} allows: built as {low}, the lowest there (from wheel_size 0.92 on, 0.7 works)",
                params.ride_height, params.wheel_size
            ));
        }
        self.materials_snapshot(tx);
        #[cfg(feature = "texgen")]
        let maps = match self.vehicle_maps(&params) {
            Ok(m) => Some(m),
            Err(w) => {
                warnings.push(w);
                None
            }
        };
        let ids = VehicleMat::ALL.map(|m| {
            #[cfg_attr(not(feature = "texgen"), allow(unused_mut))]
            let mut info = material(m, color);
            #[cfg(feature = "texgen")]
            if let Some((base, metal)) = &maps {
                texture(&mut info, m, base, metal);
            }
            self.intern_material(info) as i32
        });
        let names: Vec<String> = built.iter().map(|o| full(&prefix, o.name)).collect();
        let first = self.objects.len();
        let mut new_tags: Vec<String> = Vec::new();
        for (k, (o, name)) in built.iter().zip(&names).enumerate() {
            self.insert_object(tx, name.clone(), mesh_of(o, &ids), None);
            let at = self.objects.len() - 1;
            let obj = self.obj_mut(at);
            obj.uv0_generated = true;
            // Wheels turn about their hubs and follow the body.
            obj.node = Some(Box::new(ObjectNode {
                parent: (k > 0).then(|| names[0].clone()),
                frame: Affine::translation(o.pivot.map(f64::from)),
                ..Default::default()
            }));
            for t in &o.tags {
                if !new_tags.iter().any(|x| x == t) {
                    new_tags.push(t.to_string());
                }
            }
        }
        let mut res = self.base_result(op, first);
        res.created_objects = names.clone();
        res.changed_objects = names;
        res.new_tags = new_tags;
        res.warnings = warnings;
        Ok(res)
    }
}

/// A material without its pictures.
fn material(m: VehicleMat, color: [f32; 3]) -> MaterialInfo {
    let [r, g, b] = color;
    // Without pictures glass and lamps need a colour of their own.
    let (color, metallic, roughness) = match m {
        VehicleMat::Paint => ([r, g, b, 1.0], 0.0, 0.28),
        VehicleMat::Glass => ([0.035, 0.045, 0.055, 1.0], 0.0, 0.06),
        VehicleMat::Trim => ([1.0; 4], 0.0, 0.7),
        VehicleMat::Lights => ([0.85, 0.80, 0.75, 1.0], 0.0, 0.18),
    };
    MaterialInfo {
        name: m.name().to_string(),
        color,
        metallic,
        roughness,
        ..Default::default()
    }
}

/// Gives a material its pictures.
#[cfg(feature = "texgen")]
fn texture(info: &mut MaterialInfo, m: VehicleMat, base: &str, metal: &str) {
    use super::texture_cmd::TextureSlot;
    let slot = |image: &str| {
        Some(TextureSlot {
            image: image.to_string(),
            ..Default::default()
        })
    };
    info.base_color_texture = slot(base);
    match m {
        VehicleMat::Paint => {}
        VehicleMat::Glass => info.color = [1.0; 4],
        VehicleMat::Trim => {
            info.metallic_roughness_texture = slot(metal);
            info.metallic = 1.0;
            info.roughness = 1.0;
        }
        VehicleMat::Lights => {
            info.color = [1.0; 4];
            info.emissive_texture = slot(base);
            info.emissive = Some([0.45; 3]);
        }
    }
}

#[cfg(feature = "texgen")]
impl Session {
    /// Paints the vehicle's two pictures into the session (one that is
    /// there already is shared) and returns their names; an error is the
    /// warning to give for a vehicle without them.
    fn vehicle_maps(&mut self, p: &VehicleParams) -> Result<(String, String), String> {
        use super::texture_cmd::{SessionImage, MAX_IMAGES, MAX_TOTAL_IMAGE_BYTES};
        use crate::io::{gltf, png_encode::encode_indexed};
        let flat = |why: &str| format!("vehicle: built with plain colours: {why}");
        let png = |side: u32, px: &[[u8; 4]], colors: usize| {
            let (palette, index) = crate::texture::quantize(px, colors);
            encode_indexed(side, side, &palette, &index).map_err(|e| flat(&e.0))
        };
        let paint = || -> Result<super::Painted, String> {
            let atlas = ops::vehicle_atlas(p).map_err(|e| flat(&e.reason))?;
            let atlas = png(ops::VEHICLE_ATLAS, &atlas, 128)?;
            let metal = png(ops::VEHICLE_METAL, &ops::vehicle_metal(), 4)?;
            Ok(vec![
                ("vehicle", ops::VEHICLE_ATLAS, ops::VEHICLE_ATLAS, atlas.into()),
                ("vehicle_metal", ops::VEHICLE_METAL, ops::VEHICLE_METAL, metal.into()),
            ])
        };
        // The version for far away wears the same pictures.
        let near = VehicleParams { far: false, ..p.clone() };
        let made = self.painted(|| format!("vehicle {near:?}"), paint)?;
        let mut names = Vec::new();
        let mut added: Vec<SessionImage> = Vec::new();
        for (base, side, _, png) in made {
            let same = |i: &&SessionImage| {
                i.image.data.as_ref().is_some_and(|d| d[..] == png[..])
                    && (i.name == base || i.name.starts_with(&format!("{base}.")))
            };
            if let Some(i) = self.images.iter().find(same) {
                names.push(i.name.clone());
                continue;
            }
            let taken = |n: &str| self.images.iter().any(|i| i.name == n);
            let name = std::iter::once(base.to_string())
                .chain((1..).map(|k| format!("{base}.{k}")))
                .find(|n| !taken(n))
                .expect("unbounded");
            names.push(name.clone());
            added.push(SessionImage {
                name: name.clone(),
                image: gltf::Image {
                    name,
                    mime_type: "image/png".into(),
                    data: Some(png),
                    uri: None,
                },
                width: side,
                height: side,
            });
        }
        let bytes: usize = added.iter().map(SessionImage::bytes).sum();
        if self.images.len() + added.len() > MAX_IMAGES
            || self.total_image_bytes() + bytes > MAX_TOTAL_IMAGE_BYTES
        {
            return Err(flat("the session's image limits are reached"));
        }
        self.images.append(&mut added);
        let metal = names.pop().expect("two names");
        Ok((names.pop().expect("two names"), metal))
    }
}
