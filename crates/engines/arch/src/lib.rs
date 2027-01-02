//! `bim-arch`: the architectural trade engine ([`ArchEngine`], trade `arch`).
//!
//! Its result is the `bim solve --trade arch --json` document of spec/cli.md:
//! `{"rooms":[{"id","level","area","volume","boundary","space"}],"walls":[{"id","volume","side_area",
//! "layers":[{"material","volume"}]}],"slabs":[{"id","volume","area"}],"stairs":[{"id","riser","tread",
//! "risers"}],"curtain_walls":[{"id","panels","mullion_length"}]}`.
//!
//! * Walls, slabs, stairs and curtain walls are the quantities of the compiled geometry
//!   ([`bim_model::Model`]): wall and per-layer volumes after joins and openings (the material
//!   take-off), slab volume and net area; for a stair the riser height (top − base elevation) /
//!   `riser_count`, its `tread` and `risers` (= `riser_count`, an integer); for a curtain wall
//!   its `panels` (bays along × bays up, an integer) and total `mullion_length`. A stair or curtain
//!   wall whose props do not describe a valid one (the `bim-model` crate docs say what) is not
//!   listed, in name order otherwise. Ramps have no quantities.
//! * Rooms (spec/schema.md "Rooms") are computed per Level from the centrelines of its Walls (the
//!   walls the geometry compiler builds): the bounded faces of their planar arrangement
//!   ([`arrangement::bounded_faces`]: split at crossings and T-junctions within
//!   [`bim_model::JOIN_TOL`], dangling and cut edges ignored). A face's room boundary is its inner
//!   face polygon ([`rooms::inner_polygon`]), `area` its area; a face whose inner polygon turns
//!   over, crosses itself or has no positive area is no room. Collinear overlapping walls: the
//!   overlap belongs to the first wall by name. `volume` = area × (next level elevation − level elevation − slab
//!   thickness above), where the slab above is the thickest Slab on the next level (the Levels
//!   with the smallest elevation above) whose boundary contains the room centroid; `volume` is
//!   null on the top level. `space` is the first Space of the level by name whose `x y` lies
//!   inside the boundary, else null. A face nested in another face does not cut a hole in it.
//! * Rooms are listed by level (elevation, then name), each level's numbered `<level>/<n>` from 1
//!   by ascending centroid x, centroids within 1e-6 in x by ascending y.

pub mod arrangement;
pub mod rooms;

use bim_doc::{Document, Entity, EntityId, Value};
use bim_model::{Model, JOIN_TOL};
use bim_plugin::{EngineContext, EngineError, TradeEngine};
use serde_json::{json, Map, Value as Json};

use arrangement::{bounded_faces, Segment};

/// The `arch` trade engine.
#[derive(Debug, Clone, Copy, Default)]
pub struct ArchEngine;

impl ArchEngine {
    pub fn new() -> Self {
        ArchEngine
    }
}

impl TradeEngine for ArchEngine {
    fn name(&self) -> &str {
        "arch"
    }

    fn solve(&self, ctx: &EngineContext<'_>) -> Result<Json, EngineError> {
        for (name, e) in ctx.entities() {
            if e.kind == "WallType" {
                if let Some(v) = e.props.get("layer_material") {
                    let valid = match v {
                        Value::List(items) => items.iter().all(|item| match item {
                            Value::Ref(id) => ctx.document().get(*id).map_or(true, |t| t.kind == "Material"),
                            _ => false,
                        }),
                        _ => false,
                    };
                    if !valid {
                        return Err(EngineError::Input(format!(
                            "WallType `{name}`: `layer_material` must be List[Ref Material] in schema v2"
                        )));
                    }
                }
            }
        }
        let model = ctx.model();
        let mut out = Map::new();
        out.insert("rooms".into(), Json::Array(room_json(ctx, model)));
        out.insert("walls".into(), Json::Array(model.walls.iter().map(|w| {
            let layers: Vec<Json> =
                w.layers.iter().map(|l| json!({"material": l.material, "volume": num(l.volume)})).collect();
            json!({
                "id": w.name,
                "volume": num(w.volume),
                "side_area": num(w.side_area),
                "u_value": w.u_value.map_or(Json::Null, num),
                "layers": layers
            })
        }).collect()));
        out.insert("slabs".into(), Json::Array(model.slabs.iter().map(|s| {
            json!({"id": s.name, "volume": num(s.volume), "area": num(s.area)})
        }).collect()));
        out.insert("stairs".into(), Json::Array(model.stairs.iter().map(|s| {
            json!({"id": s.name, "riser": num(s.riser), "tread": num(s.tread), "risers": s.risers})
        }).collect()));
        out.insert("curtain_walls".into(), Json::Array(model.curtain_walls.iter().map(|c| {
            json!({"id": c.name, "panels": c.panels, "mullion_length": num(c.mullion_length)})
        }).collect()));
        out.insert("openings".into(), Json::Array(openings_json(ctx)));
        out.insert("boq".into(), Json::Array(boq_json(ctx, model)));
        let has_products = ctx.entities().iter().any(|(_, e)| e.kind == "Product");
        if has_products || !model.roofs.is_empty() {
            out.insert("products".into(), Json::Array(products_json(ctx, model)));
            out.insert("roofs".into(), Json::Array(model.roofs.iter().map(|r| {
                json!({"id": r.name, "area": num(r.area), "volume": num(r.volume)})
            }).collect()));
        }
        let has_site = ctx.entities().iter().any(|(_, e)| e.kind == "Site" || e.kind == "GradingPad");
        if has_site {
            out.insert(
                "site".into(),
                json!({
                    "cut_volume_m3": num(model.site.cut_volume_m3),
                    "fill_volume_m3": num(model.site.fill_volume_m3),
                }),
            );
        }
        Ok(Json::Object(out))
    }

    fn metrics(&self, result: &Json) -> Vec<bim_plugin::Metric> {
        let total_area = result
            .get("rooms")
            .and_then(Json::as_array)
            .map(|rooms| rooms.iter().filter_map(|r| r.get("area").and_then(Json::as_f64)).sum())
            .unwrap_or(0.0);
        vec![bim_plugin::Metric { key: "total_area".to_string(), value: total_area }]
    }
}

/// A finite number as JSON, else null.
fn num(x: f64) -> Json {
    serde_json::Number::from_f64(x).map_or(Json::Null, Json::Number)
}

fn get_num(e: &Entity, key: &str) -> Option<f64> {
    match e.props.get(key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

fn get_eff_prop<'a>(doc: &'a Document, e: &'a Entity, key: &str) -> Option<&'a Value> {
    e.props.get(key).or_else(|| match e.props.get("product") {
        Some(Value::Ref(p)) if *p != e.id => doc.get(*p).and_then(|prod| prod.props.get(key)),
        _ => None,
    })
}

fn get_eff_num(doc: &Document, e: &Entity, key: &str) -> Option<f64> {
    match get_eff_prop(doc, e, key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

fn get_eff_text<'a>(doc: &'a Document, e: &'a Entity, key: &str) -> Option<&'a str> {
    match get_eff_prop(doc, e, key) {
        Some(Value::Text(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn ent_name(e: &Entity) -> String {
    match e.props.get("_name") {
        Some(Value::Text(s)) => s.clone(),
        _ => e.id.to_string(),
    }
}

/// Resolve deterministic opening tags (`D01`, `D02`, … for doors; `W01`, `W02`, … for windows).
///
/// Honors any explicit non-empty `Opening.tag` authored directly on the entity (not inherited from
/// `Product`). Remaining openings are sorted deterministically by `(name, id)` and assigned the
/// lowest unused `{prefix}{n:02}` tag (`W` for `kind == "window"`, `D` otherwise). Shared by
/// `bim-arch`, `bim-query` (`opening_tag`), and `bim-draw`.
pub fn opening_tags(doc: &Document) -> std::collections::BTreeMap<EntityId, String> {
    use std::collections::{BTreeMap, BTreeSet};

    let mut openings: Vec<(String, EntityId, &Entity)> = doc
        .entities()
        .filter(|e| e.kind == "Opening")
        .map(|e| (ent_name(e), e.id, e))
        .collect();
    openings.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));

    let mut used = BTreeSet::new();
    let mut out = BTreeMap::new();
    for (_, id, e) in &openings {
        if let Some(Value::Text(t)) = e.props.get("tag") {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                used.insert(trimmed.to_string());
                out.insert(*id, trimmed.to_string());
            }
        }
    }

    let mut next_d: usize = 1;
    let mut next_w: usize = 1;
    for (_, id, e) in &openings {
        if out.contains_key(id) {
            continue;
        }
        let kind = get_eff_text(doc, e, "kind").unwrap_or("door");
        let (prefix, counter) = if kind == "window" { ("W", &mut next_w) } else { ("D", &mut next_d) };
        let tag = loop {
            let candidate = format!("{prefix}{:02}", *counter);
            *counter += 1;
            if used.insert(candidate.clone()) {
                break candidate;
            }
        };
        out.insert(*id, tag);
    }
    out
}

fn level_of(doc: &Document, e: &Entity) -> Option<EntityId> {
    match e.props.get("level") {
        Some(Value::Ref(id)) if doc.get(*id).is_some_and(|l| l.kind == "Level") => Some(*id),
        _ => None,
    }
}

struct Level {
    id: EntityId,
    name: String,
    elevation: f64,
}

struct SlabIn {
    id: EntityId,
    level: EntityId,
    boundary: Vec<[f64; 2]>,
    thickness: f64,
}

struct Room {
    boundary: Vec<[f64; 2]>,
    area: f64,
    centroid: [f64; 2],
    wall_spans: Vec<rooms::WallSpan>,
}

fn parse_boundary(e: &Entity) -> Option<Vec<[f64; 2]>> {
    let flat: Vec<f64> = match e.props.get("boundary") {
        Some(Value::List(items)) => items
            .iter()
            .map(|v| match v {
                Value::Num(x) if x.is_finite() => Some(*x),
                _ => None,
            })
            .collect::<Option<_>>()?,
        _ => return None,
    };
    if flat.len() < 6 || flat.len() % 2 != 0 {
        return None;
    }
    Some(flat.chunks(2).map(|c| [c[0], c[1]]).collect())
}

/// Every room of the document, as spec/cli.md `rooms[]` entries.
fn room_json(ctx: &EngineContext<'_>, model: &Model) -> Vec<Json> {
    use std::collections::BTreeMap;

    let doc = ctx.document();
    let ents = ctx.entities(); // sorted by name: every choice below is deterministic
    let resolved_num = |e: &Entity, key: &str| -> Option<f64> {
        model.resolved_num(e.id, key).or_else(|| get_num(e, key))
    };
    let mut levels: Vec<Level> = ents
        .iter()
        .filter(|(_, e)| e.kind == "Level")
        .filter_map(|(name, e)| Some(Level { id: e.id, name: name.clone(), elevation: resolved_num(e, "elevation")? }))
        .collect();
    levels.sort_by(|a, b| a.elevation.total_cmp(&b.elevation).then(a.name.cmp(&b.name)));

    // Wall centrelines with the half thickness of the compiled wall and entity id.
    let walls: Vec<(EntityId, EntityId, Segment, f64)> = ents
        .iter()
        .filter(|(_, e)| e.kind == "Wall")
        .filter_map(|(_, e)| {
            let t = model.walls.iter().find(|w| w.id == e.id)?.thickness;
            let level = level_of(doc, e)?;
            let a = [resolved_num(e, "x1")?, resolved_num(e, "y1")?];
            let b = [resolved_num(e, "x2")?, resolved_num(e, "y2")?];
            Some((level, e.id, Segment { a, b, owner: 0 }, t / 2.0))
        })
        .filter(|(_, _, s, _)| (s.b[0] - s.a[0]).hypot(s.b[1] - s.a[1]) > JOIN_TOL)
        .collect();
    let spaces: Vec<(String, Option<String>, EntityId, [f64; 2])> = ents
        .iter()
        .filter(|(_, e)| e.kind == "Space")
        .filter_map(|(name, e)| {
            let space_name = match e.props.get("name") {
                Some(Value::Text(s)) => Some(s.clone()),
                _ => None,
            };
            Some((name.clone(), space_name, level_of(doc, e)?, [resolved_num(e, "x")?, resolved_num(e, "y")?]))
        })
        .collect();
    let slabs: Vec<SlabIn> = ents
        .iter()
        .filter(|(_, e)| e.kind == "Slab")
        .filter_map(|(_, e)| {
            Some(SlabIn {
                id: e.id,
                level: level_of(doc, e)?,
                boundary: parse_boundary(e)?,
                thickness: get_num(e, "thickness")?,
            })
        })
        .collect();
    let slab_level: BTreeMap<EntityId, EntityId> = slabs.iter().map(|s| (s.id, s.level)).collect();
    let slab_openings: Vec<(EntityId, Vec<[f64; 2]>)> = ents
        .iter()
        .filter(|(_, e)| e.kind == "SlabOpening")
        .filter_map(|(_, e)| {
            let host = match e.props.get("host") {
                Some(Value::Ref(id)) => *id,
                _ => return None,
            };
            let level = *slab_level.get(&host)?;
            Some((level, parse_boundary(e)?))
        })
        .collect();

    // Window openings grouped by host wall id: `(offset, width, height)`.
    let mut windows_by_wall: BTreeMap<EntityId, Vec<(f64, f64, f64)>> = BTreeMap::new();
    for (_, e) in &ents {
        if e.kind != "Opening" {
            continue;
        }
        let is_window = get_eff_text(doc, e, "kind") == Some("window");
        if !is_window {
            continue;
        }
        if let (Some(Value::Ref(host)), Some(offset), Some(w), Some(h)) = (
            e.props.get("host"),
            get_eff_num(doc, e, "offset"),
            get_eff_num(doc, e, "width"),
            get_eff_num(doc, e, "height"),
        ) {
            if w > 0.0 && h > 0.0 {
                windows_by_wall.entry(*host).or_default().push((offset, w, h));
            }
        }
    }

    let mut out = Vec::new();
    for level in &levels {
        let segs: Vec<Segment> = walls
            .iter()
            .enumerate()
            .filter(|(_, (l, _, _, _))| *l == level.id)
            .map(|(i, (_, _, s, _))| Segment { owner: i, ..*s })
            .collect();
        let mut raw_rooms: Vec<(Vec<[f64; 2]>, f64, [f64; 2])> = Vec::new();
        let mut face_edges: Vec<rooms::RoomFaceEdge> = Vec::new();
        for face in bounded_faces(&segs, JOIN_TOL) {
            let half: Vec<f64> = face.owners.iter().map(|&i| walls[i].3).collect();
            let Some(boundary) = rooms::inner_polygon(&face.vertices, &half) else { continue };
            let area = rooms::area(&boundary);
            if !(area > 0.0 && area.is_finite()) {
                continue;
            }
            let room_idx = raw_rooms.len();
            let n = face.vertices.len();
            for k in 0..n {
                let va = face.vertices[k];
                let vb = face.vertices[(k + 1) % n];
                let (_, wall_id, wall_seg, wall_half) = walls[face.owners[k]];
                let (start, end) = rooms::project_edge_onto_wall(wall_seg.a, wall_seg.b, va, vb).unwrap_or((0.0, 0.0));
                face_edges.push(rooms::RoomFaceEdge {
                    wall: wall_id,
                    half: wall_half,
                    room: room_idx,
                    a: va,
                    b: vb,
                    start,
                    end,
                });
            }
            let centroid = rooms::centroid(&boundary);
            let void_area: f64 = slab_openings
                .iter()
                .filter(|(l, _)| *l == level.id)
                .map(|(_, ob)| rooms::intersection_area(&boundary, ob))
                .sum();
            let net_area = (area - void_area).max(0.0);
            raw_rooms.push((boundary, net_area, centroid));
        }

        let boundaries: Vec<Vec<[f64; 2]>> = raw_rooms.iter().map(|(b, _, _)| b.clone()).collect();
        let (spans_per_room, _) = rooms::classify_level_wall_spans(raw_rooms.len(), &boundaries, &face_edges, JOIN_TOL);

        let mut found: Vec<Room> = raw_rooms
            .into_iter()
            .zip(spans_per_room)
            .map(|((boundary, area, centroid), wall_spans)| Room { boundary, area, centroid, wall_spans })
            .collect();
        order(&mut found);

        // The next level up and the slabs on it.
        let next = levels.iter().map(|l| l.elevation).filter(|&e| e > level.elevation).min_by(f64::total_cmp);
        for (n, room) in found.iter().enumerate() {
            let volume = next.map(|top| {
                let slab = slabs
                    .iter()
                    .filter(|s| levels.iter().any(|l| l.id == s.level && l.elevation == top))
                    .filter(|s| rooms::contains(&s.boundary, room.centroid))
                    .map(|s| s.thickness)
                    .fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.max(t))))
                    .unwrap_or(0.0);
                room.area * (top - level.elevation - slab)
            });
            let (space, space_name) = spaces
                .iter()
                .find(|(_, _, l, p)| *l == level.id && rooms::contains(&room.boundary, *p))
                .map_or((Json::Null, Json::Null), |(id, name, _, _)| {
                    (Json::String(id.clone()), name.clone().map_or(Json::Null, Json::String))
                });
            // Exact per-room exterior window glazing via host-wall interval projection.
            let mut win_area = 0.0;
            let mut seen_walls = std::collections::BTreeSet::new();
            for sp in &room.wall_spans {
                if !sp.exterior || !seen_walls.insert(sp.wall) {
                    continue;
                }
                if let Some(wins) = windows_by_wall.get(&sp.wall) {
                    for &(offset, w, h) in wins {
                        let clipped = rooms::clipped_opening_width(&room.wall_spans, sp.wall, offset, w, true);
                        if clipped > 0.0 {
                            win_area += clipped * h;
                        }
                    }
                }
            }
            let glazing_ratio = if room.area > 0.0 { win_area / room.area } else { 0.0 };
            let boundary: Vec<Json> = room.boundary.iter().map(|p| json!([num(p[0]), num(p[1])])).collect();
            out.push(json!({
                "id": format!("{}/{}", level.name, n + 1),
                "level": level.name,
                "area": num(room.area),
                "volume": volume.map_or(Json::Null, num),
                "boundary": boundary,
                "space": space,
                "space_name": space_name,
                "glazing_ratio": num(glazing_ratio),
            }));
        }
    }
    out
}

/// Glazing/door opening schedule (spec/cli.md `openings[]`).
fn openings_json(ctx: &EngineContext<'_>) -> Vec<Json> {
    use std::collections::BTreeMap;

    let doc = ctx.document();
    let ents = ctx.entities();
    let names: BTreeMap<EntityId, &str> = ents.iter().map(|(n, e)| (e.id, n.as_str())).collect();
    let tags = opening_tags(doc);
    ents.iter()
        .filter(|(_, e)| e.kind == "Opening")
        .filter_map(|(id, e)| {
            let host = match e.props.get("host") {
                Some(Value::Ref(h)) => names.get(h).copied().map(str::to_owned),
                _ => None,
            }?;
            let kind = get_eff_text(doc, e, "kind")?.to_owned();
            let width = get_eff_num(doc, e, "width")?;
            let height = get_eff_num(doc, e, "height")?;
            let area = width * height;
            let sill = get_eff_num(doc, e, "sill").unwrap_or(0.0);
            let product = match e.props.get("product") {
                Some(Value::Ref(p)) => names.get(p).copied().map(|s| Json::String(s.to_owned())).unwrap_or(Json::Null),
                _ => Json::Null,
            };
            let u_value = get_eff_num(doc, e, "u_value").map_or(Json::Null, num);
            let tag = tags.get(&e.id).cloned().unwrap_or_default();
            Some(json!({
                "id": id,
                "tag": tag,
                "host": host,
                "kind": kind,
                "width": num(width),
                "height": num(height),
                "area": num(area),
                "sill": num(sill),
                "product": product,
                "u_value": u_value,
            }))
        })
        .collect()
}

/// Nominal round sizes matching `bim-mep` (`DN`, mm).
const MEP_DN: [u32; 14] = [15, 20, 25, 32, 40, 50, 65, 80, 100, 125, 150, 200, 250, 300];

fn format_mm(x: f64) -> String {
    if (x - x.round()).abs() < 1e-6 {
        format!("{}", x.round() as i64)
    } else {
        format!("{x}")
    }
}

fn segment_size_label(e: &Entity) -> String {
    match e.props.get("shape") {
        Some(Value::Text(s)) if s == "round" => {
            if let Some(d) = get_num(e, "diameter").filter(|&d| d > 0.0) {
                let mm_d = d * 1000.0;
                let dn = MEP_DN
                    .iter()
                    .copied()
                    .find(|&dn| f64::from(dn) + 1e-6 >= mm_d)
                    .unwrap_or_else(|| mm_d.round() as u32);
                format!("DN{dn}")
            } else {
                String::new()
            }
        }
        Some(Value::Text(s)) if s == "rect" => {
            if let (Some(w), Some(h)) = (get_num(e, "width").filter(|&x| x > 0.0), get_num(e, "height").filter(|&x| x > 0.0)) {
                format!("{}x{}", format_mm(w * 1000.0), format_mm(h * 1000.0))
            } else {
                String::new()
            }
        }
        _ => String::new(),
    }
}

fn segment_polyline_length(doc: &Document, e: &Entity) -> Option<f64> {
    let port_xyz = |key: &str| -> Option<[f64; 3]> {
        let Some(Value::Ref(pid)) = e.props.get(key) else { return None };
        let p = doc.get(*pid).filter(|p| p.kind == "Port")?;
        Some([get_num(p, "x")?, get_num(p, "y")?, get_num(p, "z")?])
    };
    let a = port_xyz("from")?;
    let b = port_xyz("to")?;
    let mut pts = Vec::new();
    pts.push(a);
    if let Some(Value::List(items)) = e.props.get("waypoints") {
        let flat: Option<Vec<f64>> = items
            .iter()
            .map(|v| match v {
                Value::Num(x) if x.is_finite() => Some(*x),
                _ => None,
            })
            .collect();
        if let Some(coords) = flat {
            if coords.len() % 3 == 0 {
                for c in coords.chunks_exact(3) {
                    pts.push([c[0], c[1], c[2]]);
                }
            }
        }
    }
    pts.push(b);
    let len: f64 = pts
        .windows(2)
        .map(|w| {
            let (dx, dy, dz) = (w[1][0] - w[0][0], w[1][1] - w[0][1], w[1][2] - w[0][2]);
            (dx * dx + dy * dy + dz * dz).sqrt()
        })
        .sum();
    (len > 0.0 && len.is_finite()).then_some(len)
}

fn railing_length(doc: &Document, ents: &[(String, &Entity)], e: &Entity) -> Option<f64> {
    if let Some(Value::List(items)) = e.props.get("path") {
        let flat: Vec<f64> = items
            .iter()
            .map(|v| match v {
                Value::Num(x) if x.is_finite() => Some(*x),
                _ => None,
            })
            .collect::<Option<_>>()?;
        if flat.len() < 6 || flat.len() % 3 != 0 {
            return None;
        }
        let mut pts: Vec<[f64; 3]> = Vec::with_capacity(flat.len() / 3);
        for c in flat.chunks_exact(3) {
            let p = [c[0], c[1], c[2]];
            if pts.last().map_or(true, |q| {
                let d = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt();
                d > 1e-6
            }) {
                pts.push(p);
            }
        }
        let len: f64 = pts
            .windows(2)
            .map(|w| ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2) + (w[1][2] - w[0][2]).powi(2)).sqrt())
            .sum();
        return (len > 0.0 && len.is_finite()).then_some(len);
    }
    if let Some(Value::Ref(stair_id)) = e.props.get("stair") {
        let stair = doc.get(*stair_id).filter(|s| s.kind == "Stair")?;
        let side_count = match e.props.get("side") {
            Some(Value::Text(s)) if s == "left" || s == "right" => 1.0,
            None | Some(Value::Text(_)) => {
                if matches!(e.props.get("side"), Some(Value::Text(s)) if s != "both") {
                    return None;
                }
                2.0
            }
            _ => return None,
        };
        let level_z = |ent: &Entity, key: &str| -> Option<f64> {
            match ent.props.get(key) {
                Some(Value::Ref(lid)) => doc.get(*lid).filter(|l| l.kind == "Level").and_then(|l| get_num(l, "elevation")),
                _ => None,
            }
        };
        let zb = level_z(stair, "base");
        let zt = level_z(stair, "top");
        let flights: Vec<&Entity> = ents
            .iter()
            .filter(|(_, f)| f.kind == "StairFlight")
            .filter(|(_, f)| matches!(f.props.get("stair"), Some(Value::Ref(sid)) if *sid == stair.id))
            .map(|(_, f)| *f)
            .collect();
        let total_risers: f64 = flights
            .iter()
            .filter_map(|f| get_num(f, "riser_count").filter(|&r| r > 0.0))
            .sum();
        if !flights.is_empty() {
            let mut len = 0.0;
            for f in flights {
                let (Some(rc), Some(tr)) = (get_num(f, "riser_count").filter(|&r| r > 0.0), get_num(f, "tread").filter(|&t| t > 0.0)) else {
                    continue;
                };
                let rh = get_num(f, "riser_height")
                    .filter(|&r| r > 0.0)
                    .or_else(|| match (zb, zt) {
                        (Some(b), Some(t)) if t > b && total_risers > 0.0 => Some((t - b) / total_risers),
                        _ => None,
                    })?;
                let run = rc * tr;
                let rise = rc * rh;
                len += run.hypot(rise);
            }
            let total = len * side_count;
            return (total > 0.0 && total.is_finite()).then_some(total);
        }
        if let (Some(rc), Some(tr), Some(b), Some(t)) = (
            get_num(stair, "riser_count").filter(|&r| r > 0.0),
            get_num(stair, "tread").filter(|&t| t > 0.0),
            zb,
            zt,
        ) {
            if t > b {
                let total = (rc * tr).hypot(t - b) * side_count;
                return (total > 0.0 && total.is_finite()).then_some(total);
            }
        }
    }
    None
}

/// Complete multi-element BOQ take-offs (spec/cli.md `boq[]`):
/// `{"material","category","unit","quantity"}` covering wall layers, slabs, roofs & coverings/eaves,
/// foundations, columns/beams, chimneys, stairs/railings/ramps, curtain walls, openings, glazing,
/// finishes, and MEP segments (including `"electrical"`).
fn boq_json(ctx: &EngineContext<'_>, model: &Model) -> Vec<Json> {
    use bim_model::PartRole;
    use std::collections::BTreeMap;

    let doc = ctx.document();
    let ents = ctx.entities();
    let names: BTreeMap<EntityId, &str> = ents.iter().map(|(n, e)| (e.id, n.as_str())).collect();
    let by_id: BTreeMap<EntityId, &Entity> = ents.iter().map(|(_, e)| (e.id, *e)).collect();

    let mut name_to_id: BTreeMap<&str, &str> = BTreeMap::new();
    for (id, e) in &ents {
        if e.kind == "Material" {
            if let Some(Value::Text(mname)) = e.props.get("name") {
                name_to_id.insert(mname.as_str(), id.as_str());
            }
        }
    }

    let mat_key_for_def = |mat_id: u32| -> String {
        if let Some(def) = model.materials.get(mat_id as usize) {
            if let Some(eid) = def.id {
                if let Some(&n) = names.get(&eid) {
                    return n.to_string();
                }
            }
            if !def.name.is_empty() {
                return def.name.clone();
            }
        }
        "default".to_string()
    };

    let ref_name = |e: &Entity, key: &str| -> Option<String> {
        match e.props.get(key) {
            Some(Value::Ref(id)) => names.get(id).map(|&s| s.to_string()),
            _ => None,
        }
    };

    // Keyed by (category, material, unit) for deterministic grouping.
    let mut rows: BTreeMap<(String, String, String), f64> = BTreeMap::new();
    let mut add = |category: &str, material: String, unit: &str, qty: f64| {
        if qty > 0.0 && qty.is_finite() {
            *rows.entry((category.to_string(), material, unit.to_string())).or_insert(0.0) += qty;
        }
    };

    // 1. Wall layers (m3) and wall finishes (m2).
    for w in &model.walls {
        for layer in &w.layers {
            let key = layer
                .material_id
                .and_then(|id| names.get(&id).copied())
                .or_else(|| name_to_id.get(layer.material.as_str()).copied())
                .unwrap_or(layer.material.as_str());
            add("wall", key.to_string(), "m3", layer.volume);
        }
        if let Some(&e) = by_id.get(&w.id) {
            for slot in ["finish_left", "finish_right"] {
                if let Some(prod) = ref_name(e, slot) {
                    add("finish", prod, "m2", w.side_area);
                }
            }
        }
    }

    // 2. Slabs (m3) and slab finishes (m2).
    for s in &model.slabs {
        if let Some(&e) = by_id.get(&s.id) {
            let mat = ref_name(e, "material").or_else(|| {
                model.element(s.id).and_then(|el| el.mesh.parts.first().map(|p| mat_key_for_def(p.material_id)))
            });
            if let Some(m) = mat {
                add("slab", m, "m3", s.volume);
            }
            for slot in ["finish_top", "finish_bottom"] {
                if let Some(prod) = ref_name(e, slot) {
                    add("finish", prod, "m2", s.area);
                }
            }
        } else {
            let mat = model
                .element(s.id)
                .and_then(|el| el.mesh.parts.first().map(|p| mat_key_for_def(p.material_id)))
                .unwrap_or_else(|| "default".to_string());
            add("slab", mat, "m3", s.volume);
        }
    }

    // 3. Roof coverings (m2) from model.roofs.
    for r in &model.roofs {
        let mat = by_id
            .get(&r.id)
            .and_then(|e| ref_name(e, "covering").or_else(|| ref_name(e, "material")))
            .unwrap_or_else(|| "roof_covering".to_string());
        add("roof_covering", mat, "m2", r.area);
    }

    // 4. Curtain walls: mullions (m) and glazing panels (m2).
    let cw_thickness: BTreeMap<EntityId, f64> = ents
        .iter()
        .filter(|(_, e)| e.kind == "CurtainWall")
        .filter_map(|(_, e)| Some((e.id, get_num(e, "panel_thickness").filter(|&t| t > 0.0)?)))
        .collect();
    for cw in &model.curtain_walls {
        let mat = by_id
            .get(&cw.id)
            .and_then(|e| ref_name(e, "mullion_material"))
            .unwrap_or_else(|| "builtin:mullion".to_string());
        add("curtain_wall", mat, "m", cw.mullion_length);
    }

    // 5. Compiled element solids: roofs/eaves, foundations, columns, beams, chimneys, stairs, ramps, curtain-wall glazing.
    for el in &model.elements {
        match el.kind.as_str() {
            "Roof" | "RoofPlane" => {
                let (fascia_depth, plane_thickness) = if let Some(&e) = by_id.get(&el.id) {
                    let pt = get_num(e, "thickness").unwrap_or(0.0);
                    let roof_ent = if el.kind == "RoofPlane" {
                        match e.props.get("roof") {
                            Some(Value::Ref(rid)) => by_id.get(rid).copied(),
                            _ => None,
                        }
                    } else {
                        Some(e)
                    };
                    let fd = roof_ent.and_then(|r| get_num(r, "fascia_depth")).unwrap_or(0.20).max(0.0);
                    (fd, pt)
                } else {
                    (0.20, 0.0)
                };
                for (k, part) in el.mesh.parts.iter().enumerate() {
                    let Some(pm) = el.mesh.part_mesh(k) else { continue };
                    let vol = pm.volume().abs();
                    let mat = mat_key_for_def(part.material_id);
                    match part.role {
                        PartRole::RoofCover | PartRole::Solid => add("roof", mat, "m3", vol),
                        PartRole::Fascia => {
                            let cs = 0.025 * (fascia_depth + plane_thickness);
                            if cs > 1e-9 && cs.is_finite() {
                                add("roof_eaves", mat, "m", vol / cs);
                            } else {
                                add("roof_eaves", mat, "m3", vol);
                            }
                        }
                        PartRole::Gutter => {
                            let cs = 0.10 * 0.08 - 0.08 * 0.07; // 0.0024 m2 U-channel
                            add("roof_eaves", mat, "m", vol / cs);
                        }
                        PartRole::Soffit => {
                            let ts = 0.02_f64.min(if fascia_depth > 1e-6 { fascia_depth } else { 0.02 });
                            if ts > 1e-9 && ts.is_finite() {
                                add("roof_eaves", mat, "m2", vol / ts);
                            } else {
                                add("roof_eaves", mat, "m3", vol);
                            }
                        }
                        _ => add("roof", mat, "m3", vol),
                    }
                }
            }
            "Foundation" => {
                let mat = el
                    .mesh
                    .parts
                    .first()
                    .map(|p| mat_key_for_def(p.material_id))
                    .unwrap_or_else(|| "default".to_string());
                add("foundation", mat, "m3", el.mesh.volume().abs());
            }
            "Column" => {
                let mat = el
                    .mesh
                    .parts
                    .first()
                    .map(|p| mat_key_for_def(p.material_id))
                    .unwrap_or_else(|| "default".to_string());
                add("column", mat, "m3", el.mesh.volume().abs());
            }
            "Beam" => {
                let mat = el
                    .mesh
                    .parts
                    .first()
                    .map(|p| mat_key_for_def(p.material_id))
                    .unwrap_or_else(|| "default".to_string());
                add("beam", mat, "m3", el.mesh.volume().abs());
            }
            "Chimney" => {
                for (k, part) in el.mesh.parts.iter().enumerate() {
                    if let Some(pm) = el.mesh.part_mesh(k) {
                        add("chimney", mat_key_for_def(part.material_id), "m3", pm.volume().abs());
                    }
                }
            }
            "Stair" | "StairFlight" | "StairLanding" => {
                for (k, part) in el.mesh.parts.iter().enumerate() {
                    if let Some(pm) = el.mesh.part_mesh(k) {
                        add("stair", mat_key_for_def(part.material_id), "m3", pm.volume().abs());
                    }
                }
            }
            "Ramp" => {
                let mat = el
                    .mesh
                    .parts
                    .first()
                    .map(|p| mat_key_for_def(p.material_id))
                    .unwrap_or_else(|| "default".to_string());
                add("ramp", mat, "m3", el.mesh.volume().abs());
            }
            "CurtainWall" => {
                if let Some(&pt) = cw_thickness.get(&el.id) {
                    for (k, part) in el.mesh.parts.iter().enumerate() {
                        if part.role == PartRole::Glazing {
                            if let Some(pm) = el.mesh.part_mesh(k) {
                                add("glazing", mat_key_for_def(part.material_id), "m2", pm.volume().abs() / pt);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // 6. Railings (m).
    for (_, e) in &ents {
        if e.kind != "Railing" {
            continue;
        }
        if let Some(len) = railing_length(doc, &ents, e) {
            let mat = ref_name(e, "material").unwrap_or_else(|| "builtin:railing".to_string());
            add("railing", mat, "m", len);
        }
    }

    // 7. Openings (count) and glazing (m2).
    let template_ids = bim_model::assembly::template_member_ids(doc);
    for (_, e) in &ents {
        if e.kind != "Opening" || template_ids.contains(&e.id) {
            continue;
        }
        let Some(kind) = get_eff_text(doc, e, "kind") else { continue };
        let (Some(w), Some(h)) = (get_eff_num(doc, e, "width"), get_eff_num(doc, e, "height")) else { continue };
        if !(w > 0.0 && h > 0.0) {
            continue;
        }
        let count_mat = ref_name(e, "product").unwrap_or_else(|| kind.to_string());
        add("opening", count_mat, "count", 1.0);

        let glass_area = if kind == "window" {
            w * h
        } else if kind == "door" {
            let ratio = get_eff_num(doc, e, "glazing_ratio").unwrap_or(0.0).clamp(0.0, 1.0);
            w * h * ratio
        } else {
            0.0
        };
        if glass_area > 0.0 {
            let glass_mat = ref_name(e, "glass_material")
                .or_else(|| ref_name(e, "product"))
                .unwrap_or_else(|| "glazing".to_string());
            add("glazing", glass_mat, "m2", glass_area);
        }
    }
    // Count derived Opening elements expanded from AssemblyInstances (not in host doc).
    for el in &model.elements {
        if el.kind == "Opening" && !by_id.contains_key(&el.id) {
            let has_glass = el.mesh.parts.iter().any(|p| p.role == PartRole::Glazing);
            let label = if has_glass { "window" } else { "door" };
            add("opening", label.to_string(), "count", 1.0);
        }
    }

    // 8. MEP segments (m), including "electrical", grouped by service, nominal size & optional material.
    for (_, e) in &ents {
        if e.kind != "Segment" {
            continue;
        }
        let Some(len) = segment_polyline_length(doc, e) else { continue };
        let service = match e.props.get("service") {
            Some(Value::Text(s)) if !s.is_empty() => s.clone(),
            _ => {
                let sys_service = match e.props.get("from") {
                    Some(Value::Ref(pid)) => doc
                        .get(*pid)
                        .and_then(|p| match p.props.get("system") {
                            Some(Value::Ref(sid)) => doc.get(*sid),
                            _ => None,
                        })
                        .and_then(|sys| match sys.props.get("service") {
                            Some(Value::Text(s)) if !s.is_empty() => Some(s.clone()),
                            _ => None,
                        }),
                    _ => None,
                };
                sys_service.unwrap_or_else(|| "mep".to_string())
            }
        };
        let size = segment_size_label(e);
        let seg_mat = ref_name(e, "material");
        let label = match (size.is_empty(), seg_mat) {
            (true, None) => service,
            (false, None) => format!("{service} {size}"),
            (true, Some(m)) => format!("{service} ({m})"),
            (false, Some(m)) => format!("{service} {size} ({m})"),
        };
        add("mep", label, "m", len);
    }

    rows.into_iter()
        .map(|((category, material, unit), qty)| {
            json!({
                "material": material,
                "category": category,
                "unit": unit,
                "quantity": num(qty),
            })
        })
        .collect()
}

/// Referenced products take-off (spec/catalogs.md): one entry per referenced `Product` entity,
/// sorted by id.
fn products_json(ctx: &EngineContext<'_>, model: &Model) -> Vec<Json> {
    use std::collections::BTreeMap;

    let ents = ctx.entities();
    let products: BTreeMap<EntityId, (&str, &str)> = ents
        .iter()
        .filter(|(_, e)| e.kind == "Product")
        .map(|(name, e)| {
            let category = match e.props.get("category") {
                Some(Value::Text(s)) => s.as_str(),
                _ => "",
            };
            (e.id, (name.as_str(), category))
        })
        .collect();
    if products.is_empty() {
        return Vec::new();
    }

    let wall_area: BTreeMap<EntityId, f64> = model.walls.iter().map(|w| (w.id, w.side_area)).collect();
    let slab_area: BTreeMap<EntityId, f64> = model.slabs.iter().map(|s| (s.id, s.area)).collect();
    let roof_area: BTreeMap<EntityId, f64> = model.roofs.iter().map(|r| (r.id, r.area)).collect();

    let mut counts: BTreeMap<&str, (&str, u64, f64)> = BTreeMap::new();
    for (_, e) in &ents {
        let slots: &[(&str, f64)] = match e.kind.as_str() {
            "Wall" => {
                let sa = wall_area.get(&e.id).copied().unwrap_or(0.0);
                &[("finish_left", sa), ("finish_right", sa)]
            }
            "Slab" => {
                let a = slab_area.get(&e.id).copied().unwrap_or(0.0);
                &[("finish_top", a), ("finish_bottom", a)]
            }
            "Roof" => {
                let a = roof_area.get(&e.id).copied().unwrap_or(0.0);
                &[("covering", a)]
            }
            "Opening" | "Furniture" => &[("product", 0.0)],
            _ => continue,
        };
        for &(key, contrib) in slots {
            if let Some(Value::Ref(target)) = e.props.get(key) {
                if let Some(&(pid, cat)) = products.get(target) {
                    let entry = counts.entry(pid).or_insert((cat, 0, 0.0));
                    entry.1 += 1;
                    entry.2 += contrib;
                }
            }
        }
    }

    counts
        .into_iter()
        .map(|(id, (category, count, area))| {
            json!({"id": id, "category": category, "count": count, "area": num(area)})
        })
        .collect()
}

/// Orders rooms by ascending centroid x; runs of centroids within 1e-6 of each other in x by
/// ascending y.
fn order(rooms: &mut [Room]) {
    rooms.sort_by(|a, b| a.centroid[0].total_cmp(&b.centroid[0]).then(a.centroid[1].total_cmp(&b.centroid[1])));
    let mut start = 0;
    for i in 1..=rooms.len() {
        if i == rooms.len() || rooms[i].centroid[0] - rooms[i - 1].centroid[0] > 1e-6 {
            rooms[start..i].sort_by(|a, b| a.centroid[1].total_cmp(&b.centroid[1]));
            start = i;
        }
    }
}

#[cfg(test)]
mod tests;
