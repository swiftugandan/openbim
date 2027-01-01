//! The rooms of the document, built exactly as the `arch` trade builds them (spec/schema.md
//! "Rooms"), but keeping, for each room, the walls that bound it and the Level it is on, which
//! `bim solve --trade arch` does not report and the checks need.
//!
//! This repeats the room loop of `bim_arch` (whose `room_json` is private) on its public pieces: per
//! Level, the bounded faces of the arrangement of the centrelines of the Walls the geometry
//! compiler built ([`bim_arch::arrangement::bounded_faces`], vertices merged within
//! [`bim_model::JOIN_TOL`], walls in name order so a collinear overlap belongs to the first wall by
//! name), each face's inner polygon ([`bim_arch::rooms::inner_polygon`]: every edge offset by half
//! the thickness of the wall carrying it) and its area; a face with no inner polygon or no positive
//! area is no room. As in the arch engine, a wall's `level` and centreline are its own props and its
//! thickness is the compiled wall's.

use std::collections::{HashMap, HashSet};

use bim_arch::arrangement::{bounded_faces, Segment};
use bim_arch::rooms::{area, centroid, contains, inner_polygon};
use bim_doc::{Document, Entity, EntityId, Value};
use bim_model::JOIN_TOL;
use bim_plugin::EngineContext;

/// One room.
#[derive(Debug, Clone)]
pub(crate) struct Room {
    /// The Level it is on.
    pub level: EntityId,
    /// Its inner-face polygon, counter-clockwise.
    pub boundary: Vec<[f64; 2]>,
    /// The polygon's area.
    pub area: f64,
    /// The polygon's area centroid.
    pub centroid: [f64; 2],
    /// The distinct Walls carrying its edges, in order of first appearance along the boundary.
    pub walls: Vec<EntityId>,
}

/// All rooms in the document together with walls classified as internal partitions.
#[derive(Debug, Clone)]
pub(crate) struct RoomLayout {
    pub rooms: Vec<Room>,
    /// Walls that own at least one valid room boundary edge and have a valid room on the opposite
    /// side of every such edge (either via a twin directed half-edge or, for nested island rooms,
    /// via a probe just outside the opposite wall face). Standalone walls (0 rooms), dangling stubs,
    /// exterior walls, and partly-internal/partly-external walls are excluded.
    pub internal_walls: HashSet<EntityId>,
}

/// Canonical bit key for an arrangement vertex (normalizing `-0.0` to `+0.0`).
fn pt_key(p: [f64; 2]) -> [u64; 2] {
    let bits = |x: f64| if x == 0.0 { 0.0_f64.to_bits() } else { x.to_bits() };
    [bits(p[0]), bits(p[1])]
}

/// A finite number prop of `e` (its own, as the arch engine reads it).
fn own_num(e: &Entity, key: &str) -> Option<f64> {
    match e.props.get(key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

/// The id of the live Level that `e.level` refers to.
fn level_of(doc: &Document, e: &Entity) -> Option<EntityId> {
    match e.props.get("level") {
        Some(Value::Ref(id)) if doc.get(*id).is_some_and(|l| l.kind == "Level") => Some(*id),
        _ => None,
    }
}

/// Every room of every Level, level by level (elevation, then name), and the internal partition walls.
pub(crate) fn layout(ctx: &EngineContext<'_>, ents: &[(String, &Entity)]) -> RoomLayout {
    let doc = ctx.document();
    let thickness: HashMap<EntityId, f64> = ctx.model().walls.iter().map(|w| (w.id, w.thickness)).collect();

    struct Wall {
        id: EntityId,
        level: EntityId,
        segment: Segment,
        half: f64,
    }
    let walls: Vec<Wall> = ents
        .iter()
        .filter(|(_, e)| e.kind == "Wall")
        .filter_map(|(_, e)| {
            let half = *thickness.get(&e.id)? / 2.0;
            let level = level_of(doc, e)?;
            let a = [own_num(e, "x1")?, own_num(e, "y1")?];
            let b = [own_num(e, "x2")?, own_num(e, "y2")?];
            Some(Wall { id: e.id, level, segment: Segment { a, b, owner: 0 }, half })
        })
        .filter(|w| (w.segment.b[0] - w.segment.a[0]).hypot(w.segment.b[1] - w.segment.a[1]) > JOIN_TOL)
        .collect();

    let mut levels: Vec<(EntityId, f64)> =
        ents.iter().filter(|(_, e)| e.kind == "Level").filter_map(|(_, e)| Some((e.id, own_num(e, "elevation")?))).collect();
    levels.sort_by(|a, b| a.1.total_cmp(&b.1)); // stable: equal elevations stay in name order

    struct RoomEdge {
        wall: EntityId,
        half: f64,
        room: usize,
        a: [f64; 2],
        b: [f64; 2],
    }

    let mut out = Vec::new();
    let mut internal_walls = HashSet::new();
    for (level, _) in levels {
        let segments: Vec<Segment> = walls
            .iter()
            .enumerate()
            .filter(|(_, w)| w.level == level)
            .map(|(i, w)| Segment { owner: i, ..w.segment })
            .collect();
        let level_start = out.len();
        let mut edges: Vec<RoomEdge> = Vec::new();
        let mut directed: HashSet<([u64; 2], [u64; 2])> = HashSet::new();
        for face in bounded_faces(&segments, JOIN_TOL) {
            let half: Vec<f64> = face.owners.iter().map(|&i| walls[i].half).collect();
            let Some(boundary) = inner_polygon(&face.vertices, &half) else { continue };
            let room_area = area(&boundary);
            if !(room_area > 0.0 && room_area.is_finite()) {
                continue;
            }
            let room_idx = out.len();
            let n = face.vertices.len();
            for k in 0..n {
                let a = face.vertices[k];
                let b = face.vertices[(k + 1) % n];
                let w = &walls[face.owners[k]];
                edges.push(RoomEdge { wall: w.id, half: w.half, room: room_idx, a, b });
                directed.insert((pt_key(a), pt_key(b)));
            }
            let mut carriers: Vec<EntityId> = Vec::new();
            for &i in &face.owners {
                if !carriers.contains(&walls[i].id) {
                    carriers.push(walls[i].id);
                }
            }
            out.push(Room { level, centroid: centroid(&boundary), boundary, area: room_area, walls: carriers });
        }

        let level_rooms = &out[level_start..];
        let mut wall_state: HashMap<EntityId, bool> = HashMap::new();
        for edge in edges {
            let dx = edge.b[0] - edge.a[0];
            let dy = edge.b[1] - edge.a[1];
            let len = dx.hypot(dy);
            if !(len > 0.0) {
                continue;
            }
            let entry = wall_state.entry(edge.wall).or_insert(true);
            if !*entry {
                continue;
            }
            // Opposite half-edge exists in another valid room on this level.
            if directed.contains(&(pt_key(edge.b), pt_key(edge.a))) {
                continue;
            }
            // Bounded faces are CCW, so the room lies on the left of a -> b; probe just past the
            // opposite (right) wall face to catch nested island rooms whose CW outer cycle is dropped.
            let offset = edge.half + JOIN_TOL;
            let probe = [
                (edge.a[0] + edge.b[0]) * 0.5 + (dy / len) * offset,
                (edge.a[1] + edge.b[1]) * 0.5 - (dx / len) * offset,
            ];
            let other_room = level_rooms
                .iter()
                .enumerate()
                .any(|(i, r)| level_start + i != edge.room && contains(&r.boundary, probe));
            if !other_room {
                *entry = false;
            }
        }
        for (wall_id, all_shared) in wall_state {
            if all_shared {
                internal_walls.insert(wall_id);
            }
        }
    }
    RoomLayout { rooms: out, internal_walls }
}

/// Every room of every Level, level by level (elevation, then name).
#[cfg(test)]
pub(crate) fn rooms(ctx: &EngineContext<'_>, ents: &[(String, &Entity)]) -> Vec<Room> {
    layout(ctx, ents).rooms
}

/// The room on `level` that the point `p` lies in: of several nested ones (a face inside another
/// face does not cut a hole in it) the smallest, and of equal ones the first.
pub(crate) fn room_at(rooms: &[Room], level: EntityId, p: [f64; 2]) -> Option<&Room> {
    rooms.iter().filter(|r| r.level == level && contains(&r.boundary, p)).min_by(|a, b| a.area.total_cmp(&b.area))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdoc::{base_doc, id, rect_room};
    use bim_doc::{Op, Value};

    #[test]
    fn a_rectangle_is_one_room_bounded_by_its_four_walls() {
        let mut doc = base_doc();
        rect_room(&mut doc, "a", "L0", 0.0, 0.0, 5.0, 3.0);
        let ctx = EngineContext::new(&doc);
        let ents = ctx.entities();
        let found = rooms(&ctx, &ents);
        assert_eq!(found.len(), 1);
        let room = &found[0];
        assert!((room.area - 4.8 * 2.8).abs() <= 1e-12, "{}", room.area);
        assert!((room.centroid[0] - 2.5).abs() <= 1e-12 && (room.centroid[1] - 1.5).abs() <= 1e-12);
        assert_eq!(room.walls.len(), 4);
        assert_eq!(room.level, id("L0"));
        assert!(room_at(&found, id("L0"), [2.5, 1.5]).is_some());
        assert!(room_at(&found, id("L0"), [2.5, 3.5]).is_none());
        assert!(room_at(&found, id("T"), [2.5, 1.5]).is_none());
    }

    #[test]
    fn nested_rooms_pick_the_smallest_and_levels_are_separate() {
        let mut doc = base_doc();
        crate::testdoc::create(&mut doc, "L1", "Level", vec![("elevation", Value::Num(3.0))]);
        rect_room(&mut doc, "outer", "L0", 0.0, 0.0, 10.0, 10.0);
        rect_room(&mut doc, "inner", "L0", 4.0, 4.0, 6.0, 6.0);
        rect_room(&mut doc, "up", "L1", 0.0, 0.0, 10.0, 10.0);
        let ctx = EngineContext::new(&doc);
        let ents = ctx.entities();
        let found = rooms(&ctx, &ents);
        assert_eq!(found.len(), 3);
        let at = |level: &str, p: [f64; 2]| room_at(&found, id(level), p).map(|r| r.area);
        assert!((at("L0", [5.0, 5.0]).unwrap() - 1.8 * 1.8).abs() <= 1e-9);
        assert!((at("L0", [1.0, 1.0]).unwrap() - 9.8 * 9.8).abs() <= 1e-9);
        assert!((at("L1", [5.0, 5.0]).unwrap() - 9.8 * 9.8).abs() <= 1e-9);
    }

    #[test]
    fn walls_without_a_compiled_geometry_make_no_room() {
        // a wall whose type is not a WallType is left out of the model, and so out of the rooms
        let mut doc = base_doc();
        rect_room(&mut doc, "a", "L0", 0.0, 0.0, 5.0, 3.0);
        doc.apply(Op::Set { id: id("a-w2"), key: "type".to_string(), value: Value::Text("none".to_string()) }).unwrap();
        let ctx = EngineContext::new(&doc);
        let ents = ctx.entities();
        assert!(rooms(&ctx, &ents).is_empty());
    }

    fn wall(doc: &mut Document, name: &str, level: &str, a: [f64; 2], b: [f64; 2]) {
        crate::testdoc::create(
            doc,
            name,
            "Wall",
            vec![
                ("level", crate::testdoc::reference(level)),
                ("x1", Value::Num(a[0])),
                ("y1", Value::Num(a[1])),
                ("x2", Value::Num(b[0])),
                ("y2", Value::Num(b[1])),
                ("height", Value::Num(3.0)),
                ("type", crate::testdoc::reference("T")),
            ],
        );
    }

    #[test]
    fn internal_partition_detection_handles_t_joins_partial_walls_and_islands() {
        // Rectangle with internal partition WP and a second T-joined partition WP2 splitting the east half.
        let mut doc = base_doc();
        wall(&mut doc, "WS", "L0", [0.0, 0.0], [8.0, 0.0]);
        wall(&mut doc, "WE", "L0", [8.0, 0.0], [8.0, 6.0]);
        wall(&mut doc, "WN", "L0", [8.0, 6.0], [0.0, 6.0]);
        wall(&mut doc, "WW", "L0", [0.0, 6.0], [0.0, 0.0]);
        wall(&mut doc, "WP", "L0", [4.0, 0.0], [4.0, 6.0]);
        wall(&mut doc, "WP2", "L0", [4.0, 3.0], [8.0, 3.0]);
        let ctx = EngineContext::new(&doc);
        let found = layout(&ctx, &ctx.entities());
        assert_eq!(found.rooms.len(), 3);
        assert_eq!(found.internal_walls, HashSet::from([id("WP"), id("WP2")]));

        // Stepped wing: shared wall WM is internal on [0, 3] and external on [3, 6], so it stays external.
        let mut doc = base_doc();
        wall(&mut doc, "A-S", "L0", [0.0, 0.0], [6.0, 0.0]);
        wall(&mut doc, "A-N", "L0", [6.0, 6.0], [0.0, 6.0]);
        wall(&mut doc, "A-W", "L0", [0.0, 6.0], [0.0, 0.0]);
        wall(&mut doc, "WM", "L0", [6.0, 0.0], [6.0, 6.0]);
        wall(&mut doc, "B-S", "L0", [6.0, 0.0], [10.0, 0.0]);
        wall(&mut doc, "B-E", "L0", [10.0, 0.0], [10.0, 3.0]);
        wall(&mut doc, "B-N", "L0", [10.0, 3.0], [6.0, 3.0]);
        let ctx = EngineContext::new(&doc);
        let found = layout(&ctx, &ctx.entities());
        assert_eq!(found.rooms.len(), 2);
        assert!(found.internal_walls.is_empty(), "{:?}", found.internal_walls);

        // Nested island room inside an outer room: outer walls stay external, inner walls are internal.
        let mut doc = base_doc();
        crate::testdoc::create(&mut doc, "L1", "Level", vec![("elevation", Value::Num(3.0))]);
        rect_room(&mut doc, "outer", "L0", 0.0, 0.0, 10.0, 10.0);
        rect_room(&mut doc, "inner", "L0", 4.0, 4.0, 6.0, 6.0);
        // Same inner coordinates on L1 only: must not affect L0 exterior walls.
        rect_room(&mut doc, "up", "L1", 0.0, 0.0, 10.0, 10.0);
        let ctx = EngineContext::new(&doc);
        let found = layout(&ctx, &ctx.entities());
        assert_eq!(found.internal_walls, HashSet::from([id("inner-w0"), id("inner-w1"), id("inner-w2"), id("inner-w3")]));

        // Sliver face narrower than wall thickness produces no room, so the shared wall stays external.
        let mut doc = base_doc();
        wall(&mut doc, "S-S", "L0", [0.0, 0.0], [4.0, 0.0]);
        wall(&mut doc, "S-E", "L0", [4.0, 0.0], [4.0, 4.0]);
        wall(&mut doc, "S-N", "L0", [4.0, 4.0], [0.0, 4.0]);
        wall(&mut doc, "S-W", "L0", [0.0, 4.0], [0.0, 0.0]);
        wall(&mut doc, "SL-S", "L0", [4.0, 0.0], [4.05, 0.0]);
        wall(&mut doc, "SL-E", "L0", [4.05, 0.0], [4.05, 4.0]);
        wall(&mut doc, "SL-N", "L0", [4.05, 4.0], [4.0, 4.0]);
        let ctx = EngineContext::new(&doc);
        let found = layout(&ctx, &ctx.entities());
        assert_eq!(found.rooms.len(), 1);
        assert!(found.internal_walls.is_empty(), "{:?}", found.internal_walls);
    }
}
