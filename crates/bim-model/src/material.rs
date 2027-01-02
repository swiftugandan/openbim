//! Unified materials (spec/schema.md, "Derived geometry & material rules").
//!
//! * [`MaterialDef`]: the resolved physical + optical (PBR) + drafting description of one part of
//!   an element, read from a `Material` entity ([`MaterialDef::from_entity`]), a `Product`, or a
//!   deterministic built-in default ([`builtin`]).
//! * [`parse_color`]: CSS `#rrggbb` / `#rgb` / CSS named colours (sRGB, converted to linear) and
//!   `[r, g, b]` / `[r, g, b, a]` lists (already linear).
//! * [`PartRole`] / [`PartRange`]: the sub-ranges of an element's one combined indexed mesh.
//! * [`resolve`]: the single resolution order, per part:
//!   1. an explicit `Material` entity referenced directly (`material`, `frame_material`,
//!      `WallType.layer_material[i]`, …);
//!   2. the linked `Product`'s `material` Ref, else its optical props (`colour`, `roughness`,
//!      `metallic`, `transmission`), else a finish product's;
//!   3. the built-in default by kind / [`PartRole`] / `MepSystem.service`.
//! * [`MaterialTable`]: interns definitions into dense `u32` ids in first-seen order (id 0 is always
//!   the built-in `default`), so a model compiled twice gets identical ids.

use std::collections::HashMap;

use bim_doc::{Entity, EntityId, Value};

use crate::build::{target, Cx};

/// Zero-asset procedural PBR texture family (spec/schema.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum TextureKind {
    #[default]
    None = 0,
    Brick = 1,
    Slate = 2,
    Wood = 3,
    Concrete = 4,
    Plaster = 5,
    Grass = 6,
    Tile = 7,
}

impl TextureKind {
    pub const ALL: [&'static str; 8] = ["none", "brick", "slate", "wood", "concrete", "plaster", "grass", "tile"];

    pub fn id(self) -> u32 {
        self as u32
    }

    pub fn as_str(self) -> &'static str {
        match self {
            TextureKind::None => "none",
            TextureKind::Brick => "brick",
            TextureKind::Slate => "slate",
            TextureKind::Wood => "wood",
            TextureKind::Concrete => "concrete",
            TextureKind::Plaster => "plaster",
            TextureKind::Grass => "grass",
            TextureKind::Tile => "tile",
        }
    }

    pub fn parse(s: &str) -> Option<TextureKind> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "none" | "" => TextureKind::None,
            "brick" => TextureKind::Brick,
            "slate" => TextureKind::Slate,
            "wood" | "timber" => TextureKind::Wood,
            "concrete" => TextureKind::Concrete,
            "plaster" | "stucco" | "render" | "gypsum" => TextureKind::Plaster,
            "grass" | "turf" | "lawn" => TextureKind::Grass,
            "tile" | "ceramic" | "roof_tile" => TextureKind::Tile,
            _ => return None,
        })
    }

    /// Infer a procedural texture from material `name` and `hatch_pattern` when `texture` is unset.
    pub fn infer(name: &str, hatch_pattern: &str) -> TextureKind {
        let lower = name.to_ascii_lowercase();
        if lower.contains("glass") || lower.contains("glaz") || hatch_pattern == "glass" {
            return TextureKind::None;
        }
        if lower.contains("steel") || lower.contains("alum") || lower.contains("chrome") || lower.contains("metal") || lower.contains("iron") || hatch_pattern == "steel" {
            return TextureKind::None;
        }
        if lower.contains("brick") || hatch_pattern == "brick" {
            return TextureKind::Brick;
        }
        if lower.contains("slate") || lower.contains("shingle") {
            return TextureKind::Slate;
        }
        if lower.contains("grass") || lower.contains("turf") || lower.contains("lawn") {
            return TextureKind::Grass;
        }
        if lower.contains("wood") || lower.contains("timber") || lower.contains("oak") || lower.contains("pine") || lower.contains("cedar") || hatch_pattern == "wood" {
            return TextureKind::Wood;
        }
        if lower.contains("concrete") || lower.contains("screed") || lower.contains("block") || lower.contains("foundation") || hatch_pattern == "concrete" {
            return TextureKind::Concrete;
        }
        if lower.contains("tile") || lower.contains("terracotta") || lower.contains("ceramic") {
            return TextureKind::Tile;
        }
        if lower.contains("plaster") || lower.contains("gypsum") || lower.contains("stucco") || lower.contains("render") || lower.contains("drywall") || lower.contains("paint") || lower.contains("emulsion") {
            return TextureKind::Plaster;
        }
        TextureKind::None
    }

    /// Sensible repeat scale in metres per UV tile for each procedural texture.
    pub fn default_scale(self) -> f64 {
        match self {
            TextureKind::Brick => 0.85,
            TextureKind::Slate => 0.90,
            TextureKind::Wood => 1.20,
            TextureKind::Concrete => 2.00,
            TextureKind::Plaster => 1.50,
            TextureKind::Grass => 2.50,
            TextureKind::Tile => 0.60,
            TextureKind::None => 1.00,
        }
    }
}

/// Default join priority ladder from `spec/schema.md`:
/// steel/concrete `800`, cladding/facing brick `750`, insulation/cavity `700`,
/// floor slabs `600`, masonry/blockwork core `500`, interior finishes/gypsum `200`, earth `100`.
pub fn default_join_priority(name: &str, hatch_pattern: &str) -> f64 {
    let lower = name.to_ascii_lowercase();
    if lower.contains("earth") || lower.contains("soil") || lower.contains("ground") || lower.contains("grass") {
        return 100.0;
    }
    if lower.contains("plaster") || lower.contains("gypsum") || lower.contains("drywall") || lower.contains("finish") || lower.contains("paint") || lower.contains("emulsion") {
        return 200.0;
    }
    if lower.contains("block") {
        return 500.0;
    }
    if lower.contains("steel") || lower.contains("alum") || lower.contains("concrete") || lower.contains("slab") || hatch_pattern == "steel" || hatch_pattern == "concrete" {
        if lower.contains("slab") {
            return 600.0;
        }
        return 800.0;
    }
    if lower.contains("brick") || lower.contains("cladding") || lower.contains("facing") || hatch_pattern == "brick" {
        return 750.0;
    }
    if lower.contains("insul") || lower.contains("cavity") || lower.contains("wool") || lower.contains("pir") || lower.contains("eps") || hatch_pattern == "insulation" {
        return 700.0;
    }
    if lower.contains("masonry") || lower.contains("stone") || lower.contains("timber") || lower.contains("wood") {
        return 500.0;
    }
    500.0
}

/// The resolved material of one part.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialDef {
    /// The `Material` entity it was read from (`None` for product-derived and built-in materials).
    pub id: Option<EntityId>,
    /// `Material.name` (built-ins are named `builtin:<name>`).
    pub name: String,
    /// Linear RGBA.
    pub base_color: [f32; 4],
    /// 0..1 (default 0.75).
    pub roughness: f32,
    /// 0..1 (default 0).
    pub metallic: f32,
    /// 0..1 (default 0).
    pub transmission: f32,
    /// Thermal conductivity, W/m·K.
    pub conductivity: Option<f64>,
    /// Density, kg/m³.
    pub density: Option<f64>,
    /// Compressive strength, Pa (v3).
    pub fc: Option<f64>,
    /// Allowable soil bearing capacity, Pa (v3).
    pub bearing_capacity: Option<f64>,
    /// Wall–slab layer join priority `0..1000` (v3).
    pub join_priority: f64,
    /// Procedural PBR texture family (v3).
    pub texture: TextureKind,
    /// Procedural texture scale in metres per repeat (v3).
    pub texture_scale: f64,
    /// Drafting hatch (`ansi31`, `brick`, `concrete`, `insulation`, `wood`, `glass`, `steel`, `solid`).
    pub hatch_pattern: String,
    /// Linear RGBA of cut faces in drawings and section caps.
    pub cut_color: [f32; 4],
}

impl Default for MaterialDef {
    fn default() -> Self {
        MaterialDef {
            id: None,
            name: "builtin:default".into(),
            base_color: [0.8, 0.8, 0.8, 1.0],
            roughness: 0.75,
            metallic: 0.0,
            transmission: 0.0,
            conductivity: None,
            density: None,
            fc: None,
            bearing_capacity: None,
            join_priority: 500.0,
            texture: TextureKind::None,
            texture_scale: 1.0,
            hatch_pattern: "ansi31".into(),
            cut_color: [0.0, 0.0, 0.0, 1.0],
        }
    }
}

/// The hatch patterns spec/schema.md allows.
pub const HATCH_PATTERNS: [&str; 8] = ["ansi31", "brick", "concrete", "insulation", "wood", "glass", "steel", "solid"];

fn unit(v: Option<&Value>) -> Option<f32> {
    match v {
        Some(Value::Num(x)) if x.is_finite() => Some(x.clamp(0.0, 1.0) as f32),
        _ => None,
    }
}

fn positive(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Num(x)) if x.is_finite() && *x >= 0.0 => Some(*x),
        _ => None,
    }
}

fn strictly_positive(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Num(x)) if x.is_finite() && *x > 0.0 => Some(*x),
        _ => None,
    }
}

impl MaterialDef {
    /// The material a `Material` entity describes; unset props fall back to `fallback`'s (so a
    /// `Material` with only a `name` and `conductivity` still renders like its part's default).
    pub fn from_entity(e: &Entity, fallback: &MaterialDef) -> MaterialDef {
        let p = &e.props;
        let name = match p.get("name") {
            Some(Value::Text(s)) => s.clone(),
            _ => match p.get("_name") {
                Some(Value::Text(s)) => s.clone(),
                _ => e.id.to_string(),
            },
        };
        let hatch = match p.get("hatch_pattern") {
            Some(Value::Text(s)) if HATCH_PATTERNS.contains(&s.as_str()) => s.clone(),
            _ => fallback.hatch_pattern.clone(),
        };
        let join_priority = match p.get("join_priority") {
            Some(Value::Num(x)) if x.is_finite() => x.clamp(0.0, 1000.0),
            _ => {
                if p.get("name").is_some() || p.get("hatch_pattern").is_some() {
                    default_join_priority(&name, &hatch)
                } else {
                    fallback.join_priority
                }
            }
        };
        let texture = match p.get("texture") {
            Some(Value::Text(s)) => TextureKind::parse(s).unwrap_or_else(|| TextureKind::infer(&name, &hatch)),
            _ => {
                if fallback.texture != TextureKind::None {
                    let inferred = TextureKind::infer(&name, &hatch);
                    if inferred != TextureKind::None { inferred } else { fallback.texture }
                } else {
                    TextureKind::infer(&name, &hatch)
                }
            }
        };
        let texture_scale = strictly_positive(p.get("texture_scale")).unwrap_or_else(|| {
            if texture != TextureKind::None { texture.default_scale() } else { fallback.texture_scale }
        });
        MaterialDef {
            id: Some(e.id),
            name,
            base_color: p.get("base_color").and_then(parse_color).unwrap_or(fallback.base_color),
            roughness: unit(p.get("roughness")).unwrap_or(0.75),
            metallic: unit(p.get("metallic")).unwrap_or(0.0),
            transmission: unit(p.get("transmission")).unwrap_or(0.0),
            conductivity: positive(p.get("conductivity")),
            density: positive(p.get("density")),
            fc: positive(p.get("fc")),
            bearing_capacity: positive(p.get("bearing_capacity")),
            join_priority,
            texture,
            texture_scale,
            hatch_pattern: hatch,
            cut_color: p.get("cut_color").and_then(parse_color).unwrap_or(fallback.cut_color),
        }
    }

    /// The material a `Product` carries through its optical props (`colour`, `roughness`, `metallic`,
    /// `transmission`, `texture`, `texture_scale`, `hatch_pattern`), named after the product;
    /// `None` when it has none of them.
    pub fn from_product_optics(p: &Entity, fallback: &MaterialDef) -> Option<MaterialDef> {
        let props = &p.props;
        let colour = props.get("colour").or_else(|| props.get("color")).and_then(parse_color);
        let (r, m, t) = (unit(props.get("roughness")), unit(props.get("metallic")), unit(props.get("transmission")));
        let tex = match props.get("texture") {
            Some(Value::Text(s)) => TextureKind::parse(s),
            _ => None,
        };
        let tex_scale = strictly_positive(props.get("texture_scale"));
        let hatch = match props.get("hatch_pattern") {
            Some(Value::Text(s)) if HATCH_PATTERNS.contains(&s.as_str()) => Some(s.clone()),
            _ => None,
        };
        if colour.is_none() && r.is_none() && m.is_none() && t.is_none() && tex.is_none() && tex_scale.is_none() && hatch.is_none() {
            return None;
        }
        let name = match props.get("name") {
            Some(Value::Text(s)) => s.clone(),
            _ => crate::entity_name(p),
        };
        let hatch_pattern = hatch.unwrap_or_else(|| fallback.hatch_pattern.clone());
        let texture = tex.unwrap_or_else(|| {
            let inferred = TextureKind::infer(&name, &hatch_pattern);
            if inferred != TextureKind::None { inferred } else { fallback.texture }
        });
        let texture_scale = tex_scale.unwrap_or_else(|| {
            if texture != TextureKind::None { texture.default_scale() } else { fallback.texture_scale }
        });
        Some(MaterialDef {
            id: None,
            name,
            base_color: colour.unwrap_or(fallback.base_color),
            roughness: r.unwrap_or(fallback.roughness),
            metallic: m.unwrap_or(fallback.metallic),
            transmission: t.unwrap_or(fallback.transmission),
            texture,
            texture_scale,
            hatch_pattern,
            ..fallback.clone()
        })
    }

    /// Whether the material needs the transparent pass (`transmission > 0` or alpha < 1).
    pub fn is_transmissive(&self) -> bool {
        self.transmission > 0.0 || self.base_color[3] < 1.0
    }

    /// A bit-exact key used for interning without string formatting.
    fn key(&self) -> MaterialKey {
        MaterialKey {
            id: self.id.map(|i| i.0),
            name: self.name.clone(),
            base_color: self.base_color.map(f32::to_bits),
            roughness: self.roughness.to_bits(),
            metallic: self.metallic.to_bits(),
            transmission: self.transmission.to_bits(),
            conductivity: self.conductivity.map(f64::to_bits),
            density: self.density.map(f64::to_bits),
            fc: self.fc.map(f64::to_bits),
            bearing_capacity: self.bearing_capacity.map(f64::to_bits),
            join_priority: self.join_priority.to_bits(),
            texture: self.texture.id(),
            texture_scale: self.texture_scale.to_bits(),
            hatch_pattern: self.hatch_pattern.clone(),
            cut_color: self.cut_color.map(f32::to_bits),
        }
    }

    /// Zero-allocation equality matching [`MaterialDef::key`] bit-for-bit.
    fn eq_key(&self, o: &MaterialDef) -> bool {
        self.id == o.id
            && self.name == o.name
            && self.base_color.map(f32::to_bits) == o.base_color.map(f32::to_bits)
            && self.roughness.to_bits() == o.roughness.to_bits()
            && self.metallic.to_bits() == o.metallic.to_bits()
            && self.transmission.to_bits() == o.transmission.to_bits()
            && self.conductivity.map(f64::to_bits) == o.conductivity.map(f64::to_bits)
            && self.density.map(f64::to_bits) == o.density.map(f64::to_bits)
            && self.fc.map(f64::to_bits) == o.fc.map(f64::to_bits)
            && self.bearing_capacity.map(f64::to_bits) == o.bearing_capacity.map(f64::to_bits)
            && self.join_priority.to_bits() == o.join_priority.to_bits()
            && self.texture.id() == o.texture.id()
            && self.texture_scale.to_bits() == o.texture_scale.to_bits()
            && self.hatch_pattern == o.hatch_pattern
            && self.cut_color.map(f32::to_bits) == o.cut_color.map(f32::to_bits)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct MaterialKey {
    id: Option<u128>,
    name: String,
    base_color: [u32; 4],
    roughness: u32,
    metallic: u32,
    transmission: u32,
    conductivity: Option<u64>,
    density: Option<u64>,
    fc: Option<u64>,
    bearing_capacity: Option<u64>,
    join_priority: u64,
    texture: u32,
    texture_scale: u64,
    hatch_pattern: String,
    cut_color: [u32; 4],
}

// ------------------------------------------------------------------ parts

/// The role of a sub-range of an element's combined mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PartRole {
    /// The whole solid of a single-part element.
    Solid,
    /// Wall layer `i` (WallType order, left first).
    WallLayer(usize),
    Frame,
    Leaf,
    Threshold,
    Handle,
    Glazing,
    Mullion,
    RoofCover,
    Fascia,
    Soffit,
    Gutter,
    Tread,
    Waist,
    Railing,
    Footing,
    Terrain,
    /// Part `k` of a product template / embedded catalogue mesh.
    FixturePart(u16),
}

impl PartRole {
    /// A stable lower-case name (`solid`, `wall_layer_0`, `glazing`, `fixture_part_3`, …).
    pub fn name(&self) -> String {
        match self {
            PartRole::Solid => "solid".into(),
            PartRole::WallLayer(i) => format!("wall_layer_{i}"),
            PartRole::Frame => "frame".into(),
            PartRole::Leaf => "leaf".into(),
            PartRole::Threshold => "threshold".into(),
            PartRole::Handle => "handle".into(),
            PartRole::Glazing => "glazing".into(),
            PartRole::Mullion => "mullion".into(),
            PartRole::RoofCover => "roof_cover".into(),
            PartRole::Fascia => "fascia".into(),
            PartRole::Soffit => "soffit".into(),
            PartRole::Gutter => "gutter".into(),
            PartRole::Tread => "tread".into(),
            PartRole::Waist => "waist".into(),
            PartRole::Railing => "railing".into(),
            PartRole::Footing => "footing".into(),
            PartRole::Terrain => "terrain".into(),
            PartRole::FixturePart(k) => format!("fixture_part_{k}"),
        }
    }
}

/// Triangles `tri_start..tri_end` of a mesh form one part with one material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartRange {
    pub role: PartRole,
    /// Index into the owning palette ([`crate::Model::materials`] for a compiled element).
    pub material_id: u32,
    pub tri_start: u32,
    pub tri_end: u32,
}

// ------------------------------------------------------------------ colours

/// sRGB-encoded component (0..1) to linear.
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// A colour value: a CSS string (`#rrggbb`, `#rgb`, a CSS named colour; sRGB, returned linear) or
/// a list `[r, g, b]` / `[r, g, b, a]` of linear components in 0..1. `None` for anything else.
pub fn parse_color(v: &Value) -> Option<[f32; 4]> {
    match v {
        Value::Text(s) => parse_css_color(s),
        Value::List(items) if items.len() == 3 || items.len() == 4 => {
            let mut out = [1.0f32; 4];
            for (k, it) in items.iter().enumerate() {
                match it {
                    Value::Num(x) if x.is_finite() => out[k] = x.clamp(0.0, 1.0) as f32,
                    _ => return None,
                }
            }
            Some(out)
        }
        _ => None,
    }
}

/// A CSS colour string (`#rrggbb`, `#rgb`, or a CSS named colour, case-insensitive) as linear RGBA.
pub fn parse_css_color(s: &str) -> Option<[f32; 4]> {
    let s = s.trim();
    let rgb: [u8; 3] = if let Some(hex) = s.strip_prefix('#') {
        let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        let b = hex.as_bytes();
        match b.len() {
            6 => {
                let mut out = [0u8; 3];
                for k in 0..3 {
                    out[k] = digit(b[2 * k])? * 16 + digit(b[2 * k + 1])?;
                }
                out
            }
            3 => {
                let mut out = [0u8; 3];
                for k in 0..3 {
                    out[k] = digit(b[k])? * 17;
                }
                out
            }
            _ => return None,
        }
    } else {
        let lower = s.to_ascii_lowercase();
        let (_, hex) = CSS_NAMED.iter().find(|(n, _)| *n == lower)?;
        [(hex >> 16) as u8, (hex >> 8) as u8, *hex as u8]
    };
    Some([srgb_to_linear(rgb[0] as f32 / 255.0), srgb_to_linear(rgb[1] as f32 / 255.0), srgb_to_linear(rgb[2] as f32 / 255.0), 1.0])
}

/// The CSS Color Module Level 4 named colours (`transparent` excluded).
const CSS_NAMED: [(&str, u32); 148] = [
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff), ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000),
    ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e),
    ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c),
    ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9), ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f), ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700),
    ("goldenrod", 0xdaa520), ("gray", 0x808080), ("green", 0x008000), ("greenyellow", 0xadff2f),
    ("grey", 0x808080), ("honeydew", 0xf0fff0), ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082), ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5), ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6), ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3), ("mediumpurple", 0x9370db), ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc), ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6), ("olive", 0x808000),
    ("olivedrab", 0x6b8e23), ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9), ("peru", 0xcd853f), ("pink", 0xffc0cb),
    ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0x800080), ("rebeccapurple", 0x663399),
    ("red", 0xff0000), ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072), ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb), ("slateblue", 0x6a5acd),
    ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa), ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347), ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3),
    ("white", 0xffffff), ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

// ------------------------------------------------------------------ built-in defaults

fn def(name: &str, rgb: [f32; 3], roughness: f32, metallic: f32, transmission: f32, hatch: &str) -> MaterialDef {
    let texture = TextureKind::infer(name, hatch);
    let texture_scale = if texture != TextureKind::None { texture.default_scale() } else { 1.0 };
    MaterialDef {
        id: None,
        name: format!("builtin:{name}"),
        base_color: [rgb[0], rgb[1], rgb[2], 1.0],
        roughness,
        metallic,
        transmission,
        conductivity: None,
        density: None,
        fc: None,
        bearing_capacity: None,
        join_priority: default_join_priority(name, hatch),
        texture,
        texture_scale,
        hatch_pattern: hatch.into(),
        cut_color: [0.0, 0.0, 0.0, 1.0],
    }
}

/// The built-in default material (resolution step 3) for a part of `role` of an element of `kind`;
/// `service` is the `MepSystem.service` of an MEP segment. Pure and deterministic.
pub fn builtin(kind: &str, role: PartRole, service: Option<&str>) -> MaterialDef {
    match role {
        PartRole::Glazing => return def("glass", [0.80, 0.90, 0.95], 0.08, 0.0, 0.75, "glass"),
        PartRole::Frame | PartRole::Mullion => return def("aluminium", [0.60, 0.61, 0.63], 0.40, 1.0, 0.0, "steel"),
        PartRole::Handle | PartRole::Railing => return def("steel", [0.55, 0.56, 0.58], 0.35, 1.0, 0.0, "steel"),
        PartRole::Leaf | PartRole::Threshold | PartRole::Tread => return def("timber", [0.42, 0.26, 0.13], 0.60, 0.0, 0.0, "wood"),
        PartRole::RoofCover => return def("roof_tile", [0.35, 0.12, 0.08], 0.80, 0.0, 0.0, "ansi31"),
        PartRole::Fascia | PartRole::Soffit => return def("painted_timber", [0.85, 0.85, 0.82], 0.60, 0.0, 0.0, "wood"),
        PartRole::Gutter => return def("gutter", [0.25, 0.26, 0.28], 0.50, 0.3, 0.0, "steel"),
        PartRole::Terrain => return def("grass", [0.10, 0.25, 0.05], 0.95, 0.0, 0.0, "solid"),
        PartRole::Footing | PartRole::Waist => return def("concrete", [0.50, 0.50, 0.48], 0.85, 0.0, 0.0, "concrete"),
        PartRole::WallLayer(_) => return def("masonry", [0.70, 0.66, 0.60], 0.85, 0.0, 0.0, "ansi31"),
        PartRole::Solid | PartRole::FixturePart(_) => {}
    }
    match kind {
        "Wall" => def("masonry", [0.70, 0.66, 0.60], 0.85, 0.0, 0.0, "ansi31"),
        "Chimney" => def("brick", [0.45, 0.19, 0.12], 0.85, 0.0, 0.0, "brick"),
        "Slab" | "Column" | "Beam" | "Foundation" | "Stair" | "StairFlight" | "StairLanding" | "Ramp" => {
            let mut m = def("concrete", [0.50, 0.50, 0.48], 0.85, 0.0, 0.0, "concrete");
            if kind == "Slab" {
                m.join_priority = 600.0;
            }
            m
        }
        "Roof" | "RoofPlane" => def("roof_tile", [0.35, 0.12, 0.08], 0.80, 0.0, 0.0, "ansi31"),
        "CurtainWall" => def("aluminium", [0.60, 0.61, 0.63], 0.40, 1.0, 0.0, "steel"),
        "Railing" => def("steel", [0.55, 0.56, 0.58], 0.35, 1.0, 0.0, "steel"),
        "Furniture" => def("furniture", [0.60, 0.55, 0.48], 0.70, 0.0, 0.0, "solid"),
        "Site" => def("grass", [0.10, 0.25, 0.05], 0.95, 0.0, 0.0, "solid"),
        "Segment" => match service.unwrap_or("") {
            "cold_water" => def("cold_water", [0.05, 0.20, 0.85], 0.40, 0.2, 0.0, "solid"),
            "hot_water" => def("hot_water", [0.80, 0.05, 0.05], 0.40, 0.2, 0.0, "solid"),
            "drainage" => def("drainage", [0.22, 0.25, 0.30], 0.60, 0.0, 0.0, "solid"),
            "supply_air" => def("supply_air", [0.00, 0.60, 0.75], 0.45, 0.5, 0.0, "solid"),
            "return_air" => def("return_air", [0.55, 0.25, 0.65], 0.45, 0.5, 0.0, "solid"),
            "heating" => def("heating", [0.90, 0.40, 0.05], 0.40, 0.2, 0.0, "solid"),
            "electrical" => def("electrical", [0.85, 0.55, 0.05], 0.45, 0.3, 0.0, "solid"),
            _ => def("pipe", [0.55, 0.56, 0.58], 0.40, 0.8, 0.0, "solid"),
        },
        _ => MaterialDef::default(),
    }
}

/// Built-in stone coping material for `Chimney` when `coping_material` is unset.
pub fn chimney_coping_builtin() -> MaterialDef {
    def("stone_coping", [0.68, 0.66, 0.61], 0.80, 0.0, 0.0, "concrete")
}

/// Built-in terracotta clay material for `Chimney` flue pots.
pub fn chimney_flue_builtin() -> MaterialDef {
    let mut m = def("clay_flue", [0.62, 0.24, 0.12], 0.78, 0.0, 0.0, "brick");
    m.texture = TextureKind::Tile;
    m.texture_scale = TextureKind::Tile.default_scale();
    m
}

/// Built-in lead flashing material for `Chimney` roof step-flashing collars.
pub fn chimney_flashing_builtin() -> MaterialDef {
    let mut m = def("lead_flashing", [0.26, 0.28, 0.31], 0.45, 0.85, 0.0, "steel");
    m.join_priority = 800.0;
    m
}

/// Built-in structural softwood timber material for `Roof` attic framing (`rafters` / `trusses`).
pub fn roof_framing_builtin() -> MaterialDef {
    def("timber_framing", [0.55, 0.36, 0.18], 0.78, 0.0, 0.0, "wood")
}

/// Built-in cast stone / limestone material for exterior window sills when `sill_material` is unset.
pub fn window_sill_builtin() -> MaterialDef {
    def("stone_sill", [0.64, 0.62, 0.57], 0.82, 0.0, 0.0, "concrete")
}

/// Built-in painted timber material for interior window boards.
pub fn window_board_builtin() -> MaterialDef {
    def("window_board", [0.80, 0.78, 0.74], 0.55, 0.0, 0.0, "wood")
}

/// Built-in precast stone/concrete material for opening head lintels when `lintel_material` is unset.
pub fn window_lintel_builtin() -> MaterialDef {
    def("stone_lintel", [0.56, 0.53, 0.49], 0.84, 0.0, 0.0, "concrete")
}

/// Built-in earth soil material for `Site` solid-skirt side walls and base cap.
pub fn site_earth_builtin() -> MaterialDef {
    let mut m = def("earth_soil", [0.22, 0.14, 0.08], 0.96, 0.0, 0.0, "ansi31");
    m.join_priority = 100.0;
    m.cut_color = [0.22, 0.14, 0.08, 1.0];
    m.texture = TextureKind::None;
    m
}

/// Built-in masonry blockwork material for `StairLanding` `"wall_enclosure"` supports.
pub fn stair_landing_wall_builtin() -> MaterialDef {
    def("masonry_enclosure", [0.62, 0.60, 0.56], 0.85, 0.0, 0.0, "brick")
}

// ------------------------------------------------------------------ resolution

/// The `Material` entity a Ref value names, if it is live and of kind `Material`.
pub(crate) fn material_entity(cx: &Cx, v: Option<&Value>) -> Option<std::rc::Rc<Entity>> {
    match v {
        Some(Value::Ref(id)) => cx.get(*id).filter(|m| m.kind == "Material"),
        _ => None,
    }
}

/// Step 2 for one product: its `material` Ref, else its optical props.
fn from_product(cx: &Cx, product: &Entity, fallback: &MaterialDef) -> Option<MaterialDef> {
    if let Some(m) = material_entity(cx, product.props.get("material")) {
        return Some(MaterialDef::from_entity(&m, fallback));
    }
    MaterialDef::from_product_optics(product, fallback)
}

/// The resolved material of the part of `e` in `role` (spec/schema.md order):
/// 1. the Material `e.explicit_key` refers to (for [`PartRole::WallLayer`] pass the Ref value via
///    [`resolve_value`] instead);
/// 2. `e.product`'s material (Ref, then optical props), then each finish product in `finish_keys`;
/// 3. [`builtin`] for `e.kind`, `role` and the MEP service.
pub(crate) fn resolve(cx: &Cx, e: &Entity, explicit_key: &str, finish_keys: &[&str], role: PartRole) -> MaterialDef {
    resolve_value(cx, e, e.props.get(explicit_key), finish_keys, role)
}

/// Like [`resolve`] with the explicit Ref given as a value.
pub(crate) fn resolve_value(cx: &Cx, e: &Entity, explicit: Option<&Value>, finish_keys: &[&str], role: PartRole) -> MaterialDef {
    let service = if e.kind == "Segment" { segment_service(cx, e) } else { None };
    let fallback = builtin(&e.kind, role, service.as_deref());
    if let Some(m) = material_entity(cx, explicit) {
        return MaterialDef::from_entity(&m, &fallback);
    }
    let products = std::iter::once("product").chain(finish_keys.iter().copied());
    for key in products {
        if let Some(p) = target(cx, e, key, "Product") {
            if let Some(def) = from_product(cx, &p, &fallback) {
                return def;
            }
        }
    }
    fallback
}

/// The default single material of an element: its `material` Ref, product, or built-in
/// (finish products per kind: `Slab.finish_top`, `Roof.covering`).
pub(crate) fn element_material(cx: &Cx, e: &Entity) -> MaterialDef {
    let (finishes, role): (&[&str], PartRole) = match e.kind.as_str() {
        "Slab" => (&["finish_top", "finish_bottom"], PartRole::Solid),
        "Roof" => (&["covering"], PartRole::Solid),
        "Site" => (&[], PartRole::Terrain),
        "Foundation" => (&[], PartRole::Footing),
        "CurtainWall" => return resolve(cx, e, "mullion_material", &[], PartRole::Mullion),
        _ => (&[], PartRole::Solid),
    };
    resolve(cx, e, "material", finishes, role)
}

/// `e.service`, else `e.from` Port's system's `service`.
fn segment_service(cx: &Cx, e: &Entity) -> Option<String> {
    if let Some(Value::Text(s)) = e.props.get("service") {
        return Some(s.clone());
    }
    let port = target(cx, e, "from", "Port")?;
    let system = target(cx, &port, "system", "MepSystem")?;
    match system.props.get("service") {
        Some(Value::Text(s)) => Some(s.clone()),
        _ => None,
    }
}

// ------------------------------------------------------------------ interning

/// Dense deterministic material ids: id 0 is [`MaterialDef::default`], later ids in first-seen order.
#[derive(Debug, Clone)]
pub struct MaterialTable {
    defs: Vec<MaterialDef>,
    index: HashMap<MaterialKey, u32>,
}

impl Default for MaterialTable {
    fn default() -> Self {
        let d = MaterialDef::default();
        let mut index = HashMap::new();
        index.insert(d.key(), 0);
        MaterialTable { defs: vec![d], index }
    }
}

impl MaterialTable {
    pub fn new() -> MaterialTable {
        MaterialTable::default()
    }

    /// Looks up the existing id of `def` without inserting it.
    pub fn lookup(&self, def: &MaterialDef) -> Option<u32> {
        if self.defs.len() <= 64 {
            return self.defs.iter().position(|d| d.eq_key(def)).map(|i| i as u32);
        }
        self.index.get(&def.key()).copied()
    }

    /// The id of `def`, adding it when new.
    pub fn intern(&mut self, def: &MaterialDef) -> u32 {
        if let Some(i) = self.lookup(def) {
            return i;
        }
        let key = def.key();
        let i = self.defs.len() as u32;
        self.defs.push(def.clone());
        self.index.insert(key, i);
        i
    }

    /// The definitions, by id.
    pub fn defs(&self) -> &[MaterialDef] {
        &self.defs
    }

    pub fn into_defs(self) -> Vec<MaterialDef> {
        self.defs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_colours_parse_to_linear() {
        assert_eq!(parse_css_color("#ffffff"), Some([1.0, 1.0, 1.0, 1.0]));
        assert_eq!(parse_css_color("#000"), Some([0.0, 0.0, 0.0, 1.0]));
        assert_eq!(parse_css_color("#f00"), parse_css_color("#FF0000"));
        assert_eq!(parse_css_color("Red"), parse_css_color("#ff0000"));
        let grey = parse_css_color("gray").unwrap();
        assert!((grey[0] - srgb_to_linear(128.0 / 255.0)).abs() < 1e-7 && (grey[0] - 0.2158605).abs() < 1e-5);
        assert_eq!(parse_css_color("#12345"), None);
        assert_eq!(parse_css_color("notacolour"), None);
        assert_eq!(parse_color(&Value::List(vec![Value::Num(0.5), Value::Num(0.25), Value::Num(1.0)])), Some([0.5, 0.25, 1.0, 1.0]));
        assert_eq!(parse_color(&Value::List(vec![Value::Num(0.5), Value::Num(0.25), Value::Num(1.0), Value::Num(0.5)])), Some([0.5, 0.25, 1.0, 0.5]));
        assert_eq!(parse_color(&Value::List(vec![Value::Num(0.5)])), None);
        assert!(CSS_NAMED.windows(2).all(|w| w[0].0 < w[1].0), "sorted, distinct");
    }

    #[test]
    fn builtins_are_deterministic() {
        assert_eq!(builtin("Opening", PartRole::Glazing, None).transmission, 0.75);
        assert_eq!(builtin("Opening", PartRole::Glazing, None).roughness, 0.08);
        assert_ne!(builtin("Segment", PartRole::Solid, Some("cold_water")), builtin("Segment", PartRole::Solid, Some("hot_water")));
        assert_eq!(builtin("Wall", PartRole::WallLayer(2), None), builtin("Wall", PartRole::WallLayer(2), None));
    }

    #[test]
    fn table_interns_in_first_seen_order() {
        let mut t = MaterialTable::new();
        let a = builtin("Slab", PartRole::Solid, None);
        let b = builtin("Opening", PartRole::Glazing, None);
        assert_eq!(t.intern(&MaterialDef::default()), 0);
        assert_eq!(t.intern(&a), 1);
        assert_eq!(t.intern(&b), 2);
        assert_eq!(t.intern(&a), 1);
        assert_eq!(t.defs().len(), 3);
    }
}
