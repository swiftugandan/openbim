//! Pure, `wasm32-unknown-unknown`-compatible auto-synthesizing orthogonal MEP router.
//!
//! When an `MepSystem` already has `Segment`s, [`route_document`] / [`route_document_with_model`]
//! re-routes their interior `waypoints` orthogonally along ceiling voids, wall cavities, and
//! optional vertical chases/risers while avoiding structural, room, opening, and cross-system
//! MEP collisions.
//!
//! When an `MepSystem` has `source` and `sink` (or electrical `panel`/`junction`) `Port`s without
//! connecting `Segment`s, the router automatically synthesizes an orthogonal trunk-and-branch
//! `Segment` tree with junction `Port`s and velocity-based nominal sizing (`DN15`..`DN300` for
//! round pipes/conduits, standard rectangular sizes for air ducts), returning the atomic
//! [`bim_doc::Op`]s alongside the JSON-compatible [`RouteOutput`].
//!
//! Zero filesystem or platform I/O is used anywhere in this module so `bim-cli`, `bim-mcp`, and
//! `bim-wasm` can all call the exact same implementation.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fmt;

use bim_doc::{Document, Entity, EntityId, Op, Value};
use bim_model::clash::{intersection_volume, HARD_MIN_VOLUME};
use bim_model::segment::{segment_mesh, segment_polyline_mesh, Section};
use bim_model::{Mesh, Model};
use serde_json::{json, Value as Json};

use crate::hydraulics::{self, Fluid};
use crate::{polyline_length_and_elbow_k, Medium, Shape, DN};

/// Options controlling MEP synthesis and orthogonal routing.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RouteOptions {
    /// Optional horizontal chase XY coordinate `[x, y]`.
    pub chase: Option<[f64; 2]>,
    /// Optional vertical riser XY coordinate `[x, y]`.
    pub riser: Option<[f64; 2]>,
    /// When true, compute synthesized entities and waypoints without returning mutating ops.
    pub dry_run: bool,
}

/// One routed (existing or newly synthesized) `Segment`.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutedSegment {
    pub id: String,
    pub from: String,
    pub to: String,
    pub shape: String,
    pub size: String,
    pub synthesized: bool,
    /// Flattened interior route vertices `[x0, y0, z0, x1, y1, z1, ...]`.
    pub waypoints: Vec<f64>,
    pub length: f64,
    pub elbows: usize,
    pub clashes: u64,
}

/// Structured output matching `bim route --json` and MCP `route_mep`.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteOutput {
    pub system: String,
    pub dry_run: bool,
    pub synthesized_ports: Vec<String>,
    pub synthesized_segments: Vec<String>,
    pub routed: Vec<RoutedSegment>,
    pub total_clashes: u64,
}

impl RouteOutput {
    /// Serializes this result into the canonical `bim route --json` shape.
    pub fn to_json(&self) -> Json {
        let routed: Vec<Json> = self
            .routed
            .iter()
            .map(|r| {
                json!({
                    "id": r.id,
                    "from": r.from,
                    "to": r.to,
                    "shape": r.shape,
                    "size": r.size,
                    "synthesized": r.synthesized,
                    "waypoints": r.waypoints,
                    "length": r.length,
                    "elbows": r.elbows,
                    "clashes": r.clashes,
                })
            })
            .collect();
        json!({
            "system": self.system,
            "dry_run": self.dry_run,
            "synthesized_ports": self.synthesized_ports,
            "synthesized_segments": self.synthesized_segments,
            "routed": routed,
            "total_clashes": self.total_clashes,
        })
    }
}

/// Result of routing a system: the structured summary plus atomic `bim-doc` ops to commit.
#[derive(Debug, Clone, PartialEq)]
pub struct RoutePlan {
    pub output: RouteOutput,
    /// Atomic ops to apply to the document (empty when `opts.dry_run` is `true`).
    pub ops: Vec<Op>,
}

/// Errors returned by [`route_document`] / [`route_document_with_model`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteError {
    /// The requested entity was not found or is not an `MepSystem`.
    Input(String),
}

impl fmt::Display for RouteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RouteError::Input(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for RouteError {}

/// Parses `"x,y"` into `[x, y]` of finite numbers.
pub fn parse_xy(s: &str) -> Result<[f64; 2], String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 2 {
        return Err(format!("expects `x,y`, got `{s}`"));
    }
    let x: f64 = parts[0]
        .trim()
        .parse()
        .map_err(|_| format!("invalid x coordinate `{}`", parts[0]))?;
    let y: f64 = parts[1]
        .trim()
        .parse()
        .map_err(|_| format!("invalid y coordinate `{}`", parts[1]))?;
    if !x.is_finite() || !y.is_finite() {
        return Err("coordinates must be finite".to_string());
    }
    Ok([x, y])
}

/// Routes (or auto-synthesizes and routes) `system` in `doc` by compiling `Model::compile(doc)`.
pub fn route_document(doc: &Document, system: &str, opts: RouteOptions) -> Result<RoutePlan, RouteError> {
    let model = Model::compile(doc);
    route_document_with_model(doc, &model, system, opts)
}

/// Routes (or auto-synthesizes and routes) `system` in `doc` using a pre-compiled `model`
/// (allowing callers with trade-package extension kinds to pass `Model::compile_with_kinds`).
pub fn route_document_with_model(
    doc: &Document,
    model: &Model,
    system: &str,
    opts: RouteOptions,
) -> Result<RoutePlan, RouteError> {
    let sys_id = EntityId::parse(system);
    let Some(sys_ent) = doc.get(sys_id) else {
        return Err(RouteError::Input(format!("system `{system}` not found")));
    };
    if sys_ent.kind != "MepSystem" {
        return Err(RouteError::Input(format!(
            "`{system}` is a {}, not an MepSystem",
            sys_ent.kind
        )));
    }
    let sys_name = entity_name(sys_ent);
    let service = opt_text(sys_ent, "service").map(str::to_string);
    let medium = parse_medium(sys_ent, service.as_deref());
    let fluid = default_fluid(sys_ent, medium);

    // Collect existing Segments belonging to this system.
    let mut existing_segs: Vec<(String, &Entity)> = doc
        .entities()
        .filter(|e| e.kind == "Segment")
        .filter(|e| segment_belongs_to(doc, e, sys_id))
        .map(|e| (entity_name(e), e))
        .collect();
    existing_segs.sort_by(|a, b| a.0.cmp(&b.0));
    let own_seg_ids: HashSet<EntityId> = existing_segs.iter().map(|(_, e)| e.id).collect();

    // Collect solid obstacles: closed non-Site elements, excluding this system's own segments
    // (other systems' segments remain obstacles to avoid cross-system hard clashes).
    let obstacles: Vec<Obstacle<'_>> = model
        .elements
        .iter()
        .filter(|el| {
            el.kind != "Site"
                && !(el.kind == "Segment" && own_seg_ids.contains(&el.id))
                && !el.mesh.triangles.is_empty()
                && el.mesh.is_closed()
        })
        .map(|el| {
            let (min, max) = mesh_aabb(&el.mesh);
            Obstacle { mesh: &el.mesh, min, max, is_segment: el.kind == "Segment" }
        })
        .collect();

    // Collect level elevations and slab soffit metadata.
    let levels = collect_levels(doc);
    let elevations: Vec<f64> = levels.iter().map(|l| l.elevation).collect();
    let slab_openings = collect_slab_opening_centroids(doc);
    let slab_soffits = collect_slab_soffits(doc, &levels);

    let mut ops: Vec<Op> = Vec::new();
    let mut synthesized_ports: Vec<String> = Vec::new();
    let mut synthesized_segments: Vec<String> = Vec::new();
    let mut routed: Vec<RoutedSegment> = Vec::new();
    let mut total_clashes: u64 = 0;

    let env = RouteEnv {
        obstacles: &obstacles,
        elevations: &elevations,
        slab_soffits: &slab_soffits,
        chase: opts.chase,
        riser: opts.riser,
    };

    if existing_segs.is_empty() {
        // Auto-synthesize an orthogonal trunk-and-branch Segment tree if ports exist.
        let plan = synthesize_tree(
            doc,
            sys_id,
            &sys_name,
            service.as_deref(),
            medium,
            fluid,
            &levels,
            &slab_soffits,
            &slab_openings,
            &env,
        );

        let mut port_xyz_map: HashMap<EntityId, [f64; 3]> = HashMap::new();
        for p in doc.entities().filter(|e| e.kind == "Port") {
            if let (Some(x), Some(y), Some(z)) = (num(p, "x"), num(p, "y"), num(p, "z")) {
                port_xyz_map.insert(p.id, [x, y, z]);
            }
        }
        for jp in &plan.new_ports {
            port_xyz_map.insert(jp.id, jp.xyz);
            synthesized_ports.push(jp.name.clone());
            if !opts.dry_run {
                ops.push(Op::Create { id: jp.id, kind: "Port".to_string() });
                ops.push(Op::Set { id: jp.id, key: "_name".to_string(), value: Value::Text(jp.name.clone()) });
                ops.push(Op::Set {
                    id: jp.id,
                    key: "_schema".to_string(),
                    value: Value::Num(f64::from(Document::SCHEMA_VERSION)),
                });
                ops.push(Op::Set { id: jp.id, key: "system".to_string(), value: Value::Ref(sys_id) });
                ops.push(Op::Set { id: jp.id, key: "x".to_string(), value: Value::Num(round6(jp.xyz[0])) });
                ops.push(Op::Set { id: jp.id, key: "y".to_string(), value: Value::Num(round6(jp.xyz[1])) });
                ops.push(Op::Set { id: jp.id, key: "z".to_string(), value: Value::Num(round6(jp.xyz[2])) });
                ops.push(Op::Set { id: jp.id, key: "kind".to_string(), value: Value::Text("junction".to_string()) });
            }
        }

        for seg in &plan.new_segments {
            let a = port_xyz_map[&seg.from_id];
            let b = port_xyz_map[&seg.to_id];
            let section = seg.shape.to_section();
            // Synthesized riser hubs already sit on `riser`/`chase`, so individual trunk/branch
            // segments must never detour back to `riser_xy` or `chase_xy`.
            let (pts, clashes) = env.route_pair(a, b, section, false);
            let (length, _) = polyline_length_and_elbow_k(&pts);
            let interior = &pts[1..pts.len().saturating_sub(1)];
            let flat_waypoints: Vec<f64> =
                interior.iter().flat_map(|p| [round6(p[0]), round6(p[1]), round6(p[2])]).collect();

            total_clashes += clashes;
            synthesized_segments.push(seg.name.clone());
            let (shape_str, size_str) = seg.shape.describe();
            routed.push(RoutedSegment {
                id: seg.name.clone(),
                from: seg.from_name.clone(),
                to: seg.to_name.clone(),
                shape: shape_str.to_string(),
                size: size_str,
                synthesized: true,
                waypoints: flat_waypoints.clone(),
                length,
                elbows: interior.len(),
                clashes,
            });

            if !opts.dry_run {
                ops.push(Op::Create { id: seg.id, kind: "Segment".to_string() });
                ops.push(Op::Set { id: seg.id, key: "_name".to_string(), value: Value::Text(seg.name.clone()) });
                ops.push(Op::Set {
                    id: seg.id,
                    key: "_schema".to_string(),
                    value: Value::Num(f64::from(Document::SCHEMA_VERSION)),
                });
                ops.push(Op::Set { id: seg.id, key: "from".to_string(), value: Value::Ref(seg.from_id) });
                ops.push(Op::Set { id: seg.id, key: "to".to_string(), value: Value::Ref(seg.to_id) });
                match seg.shape {
                    Shape::Round { diameter } => {
                        ops.push(Op::Set { id: seg.id, key: "shape".to_string(), value: Value::Text("round".to_string()) });
                        ops.push(Op::Set { id: seg.id, key: "diameter".to_string(), value: Value::Num(diameter) });
                    }
                    Shape::Rect { width, height } => {
                        ops.push(Op::Set { id: seg.id, key: "shape".to_string(), value: Value::Text("rect".to_string()) });
                        ops.push(Op::Set { id: seg.id, key: "width".to_string(), value: Value::Num(width) });
                        ops.push(Op::Set { id: seg.id, key: "height".to_string(), value: Value::Num(height) });
                    }
                }
                ops.push(Op::Set { id: seg.id, key: "roughness".to_string(), value: Value::Num(seg.roughness) });
                ops.push(Op::Set { id: seg.id, key: "minor_k".to_string(), value: Value::Num(0.0) });
                if let Some(svc) = &service {
                    ops.push(Op::Set { id: seg.id, key: "service".to_string(), value: Value::Text(svc.clone()) });
                }
                ops.push(Op::Set {
                    id: seg.id,
                    key: "waypoints".to_string(),
                    value: Value::List(flat_waypoints.into_iter().map(Value::Num).collect()),
                });
            }
        }
    } else {
        // Re-route existing Segments' waypoints orthogonally and collision-free.
        let single_seg = existing_segs.len() == 1;
        for (seg_name, seg) in &existing_segs {
            let Some((from_name, a)) = port_ref_xyz(doc, seg, "from") else { continue };
            let Some((to_name, b)) = port_ref_xyz(doc, seg, "to") else { continue };
            let Some(shape) = segment_shape(seg) else { continue };
            let section = shape.to_section();
            let crosses_storey = elevations
                .iter()
                .any(|&z| a[2].min(b[2]) + 0.05 < z && z < a[2].max(b[2]) - 0.05);
            let (pts, clashes) = env.route_pair(a, b, section, single_seg || crosses_storey);
            let (length, _) = polyline_length_and_elbow_k(&pts);
            let interior = &pts[1..pts.len().saturating_sub(1)];
            let flat_waypoints: Vec<f64> =
                interior.iter().flat_map(|p| [round6(p[0]), round6(p[1]), round6(p[2])]).collect();

            total_clashes += clashes;
            let (shape_str, size_str) = shape.describe();
            routed.push(RoutedSegment {
                id: seg_name.clone(),
                from: from_name,
                to: to_name,
                shape: shape_str.to_string(),
                size: size_str,
                synthesized: false,
                waypoints: flat_waypoints.clone(),
                length,
                elbows: interior.len(),
                clashes,
            });

            if !opts.dry_run {
                ops.push(Op::Set {
                    id: seg.id,
                    key: "waypoints".to_string(),
                    value: Value::List(flat_waypoints.into_iter().map(Value::Num).collect()),
                });
            }
        }
    }

    Ok(RoutePlan {
        output: RouteOutput {
            system: sys_name,
            dry_run: opts.dry_run,
            synthesized_ports,
            synthesized_segments,
            routed,
            total_clashes,
        },
        ops,
    })
}

// ------------------------------------------------------------------ internal types & helpers

struct Obstacle<'a> {
    mesh: &'a Mesh,
    min: [f64; 3],
    max: [f64; 3],
    is_segment: bool,
}

#[derive(Debug, Clone)]
struct LevelInfo {
    elevation: f64,
}

#[derive(Debug, Clone)]
struct SynthPort {
    id: EntityId,
    name: String,
    xyz: [f64; 3],
}

#[derive(Debug, Clone)]
struct SynthSegment {
    id: EntityId,
    name: String,
    from_id: EntityId,
    from_name: String,
    to_id: EntityId,
    to_name: String,
    shape: Shape,
    roughness: f64,
}

struct TreePlan {
    new_ports: Vec<SynthPort>,
    new_segments: Vec<SynthSegment>,
}

trait ShapeExt {
    fn to_section(self) -> Section;
    fn describe(self) -> (&'static str, String);
    fn half_extent_z(self) -> f64;
}

impl ShapeExt for Shape {
    fn to_section(self) -> Section {
        match self {
            Shape::Round { diameter } => Section::Round { diameter },
            Shape::Rect { width, height } => Section::Rect { width, height },
        }
    }

    fn describe(self) -> (&'static str, String) {
        match self {
            Shape::Round { diameter } => ("round", format!("DN{}", (diameter * 1000.0).round() as i64)),
            Shape::Rect { width, height } => {
                ("rect", format!("{}x{}", (width * 1000.0).round() as i64, (height * 1000.0).round() as i64))
            }
        }
    }

    fn half_extent_z(self) -> f64 {
        match self {
            Shape::Round { diameter } => diameter * 0.5,
            Shape::Rect { height, .. } => height * 0.5,
        }
    }
}

struct RouteEnv<'a> {
    obstacles: &'a [Obstacle<'a>],
    elevations: &'a [f64],
    slab_soffits: &'a [f64],
    chase: Option<[f64; 2]>,
    riser: Option<[f64; 2]>,
}

impl<'a> RouteEnv<'a> {
    /// Checks exact hard clashes against all obstacles for a polyline mesh.
    fn count_clashes(&self, mesh: &Mesh) -> u64 {
        let (cand_min, cand_max) = mesh_aabb(mesh);
        let mut clashes = 0u64;
        for obs in self.obstacles {
            if aabb_overlaps(cand_min, cand_max, obs.min, obs.max)
                && intersection_volume(mesh, obs.mesh) > HARD_MIN_VOLUME
            {
                clashes += 1;
            }
        }
        clashes
    }

    /// Returns whether a single axis-aligned edge `[p, q]` collides with any obstacle.
    fn edge_clashes(&self, p: [f64; 3], q: [f64; 3], section: Section, pad: f64) -> bool {
        if dist3(p, q) <= 1e-6 {
            return false;
        }
        let lo = [
            p[0].min(q[0]) - pad,
            p[1].min(q[1]) - pad,
            p[2].min(q[2]) - pad,
        ];
        let hi = [
            p[0].max(q[0]) + pad,
            p[1].max(q[1]) + pad,
            p[2].max(q[2]) + pad,
        ];
        // Fast check: collect only obstacles whose AABB overlaps the swept edge box.
        let hits: Vec<&Obstacle<'_>> = self
            .obstacles
            .iter()
            .filter(|obs| aabb_overlaps(lo, hi, obs.min, obs.max))
            .collect();
        if hits.is_empty() {
            return false;
        }
        // Verify with the actual segment mesh so pipes can thread SlabOpenings & doorway voids.
        let Some(mesh) = segment_mesh(p, q, section) else { return false };
        let (m_min, m_max) = mesh_aabb(&mesh);
        for obs in hits {
            if aabb_overlaps(m_min, m_max, obs.min, obs.max)
                && intersection_volume(&mesh, obs.mesh) > HARD_MIN_VOLUME
            {
                return true;
            }
        }
        false
    }

    /// Fast per-leg clash count using convex `segment_mesh` prisms, aborting early once `clashes`
    /// exceeds `limit`. Returns `None` when a candidate is strictly worse than `limit`.
    fn count_clashes_legs_bounded(&self, pts: &[[f64; 3]], section: Section, limit: u64) -> Option<u64> {
        let mut hit = vec![false; self.obstacles.len()];
        let mut clashes = 0u64;
        for w in pts.windows(2) {
            if dist3(w[0], w[1]) <= 1e-6 {
                continue;
            }
            let Some(leg) = segment_mesh(w[0], w[1], section) else { continue };
            let (l_min, l_max) = mesh_aabb(&leg);
            for (oi, obs) in self.obstacles.iter().enumerate() {
                if hit[oi] {
                    continue;
                }
                if aabb_overlaps(l_min, l_max, obs.min, obs.max)
                    && intersection_volume(&leg, obs.mesh) > HARD_MIN_VOLUME
                {
                    hit[oi] = true;
                    clashes += 1;
                    if clashes > limit {
                        return None;
                    }
                }
            }
        }
        Some(clashes)
    }

    /// Picks the best orthogonal collision-free polyline from `a` to `b`.
    fn route_pair(&self, a: [f64; 3], b: [f64; 3], section: Section, apply_hints: bool) -> (Vec<[f64; 3]>, u64) {
        if dist3(a, b) <= 1e-6 {
            return (vec![a, b], 0);
        }
        let radius = match section {
            Section::Round { diameter } => diameter * 0.5,
            Section::Rect { width, height } => width.max(height) * 0.5,
        };
        let seg_chase = if apply_hints { self.chase } else { None };
        let seg_riser = if apply_hints { self.riser } else { None };

        let candidates = self.generate_fast_candidates(a, b, radius, seg_chase, seg_riser);
        let mut best_pts: Option<Vec<[f64; 3]>> = None;
        let mut best_score: (u64, u8, f64) = (u64::MAX, u8::MAX, f64::INFINITY);

        let evaluate = |raw: Vec<[f64; 3]>,
                        best_score: &mut (u64, u8, f64),
                        best_pts: &mut Option<Vec<[f64; 3]>>| {
            let pts = simplify_polyline(&raw);
            if pts.len() < 2 {
                return;
            }
            let (len, _) = polyline_length_and_elbow_k(&pts);
            let elbows = pts.len().saturating_sub(2) as f64;
            let uses_hint = matches_hints(&pts, seg_chase, seg_riser);
            let hint_penalty: u8 = if uses_hint { 0 } else { 1 };
            let cost = len + 0.1 * elbows;
            // Branch-and-bound: skip meshing/clash checks if even 0 clashes could not beat best.
            if best_score.0 == 0
                && (hint_penalty > best_score.1
                    || (hint_penalty == best_score.1 && cost >= best_score.2))
            {
                return;
            }
            let limit = if best_score.0 == u64::MAX {
                u64::MAX
            } else if hint_penalty < best_score.1
                || (hint_penalty == best_score.1 && cost < best_score.2)
            {
                best_score.0
            } else {
                best_score.0.saturating_sub(1)
            };
            let Some(leg_clashes) = self.count_clashes_legs_bounded(&pts, section, limit) else {
                return;
            };
            let leg_score = (leg_clashes, hint_penalty, cost);
            let better = leg_score.0 < best_score.0
                || (leg_score.0 == best_score.0 && leg_score.1 < best_score.1)
                || (leg_score.0 == best_score.0
                    && leg_score.1 == best_score.1
                    && leg_score.2 < best_score.2);
            if !better {
                return;
            }
            let clashes = if let Some(mesh) = segment_polyline_mesh(&pts, section) {
                self.count_clashes(&mesh)
            } else {
                leg_clashes
            };
            let score = (clashes, hint_penalty, cost);
            if score.0 < best_score.0
                || (score.0 == best_score.0 && score.1 < best_score.1)
                || (score.0 == best_score.0 && score.1 == best_score.1 && score.2 < best_score.2)
            {
                *best_score = score;
                *best_pts = Some(pts);
            }
        };

        for cand in candidates {
            evaluate(cand, &mut best_score, &mut best_pts);
        }

        // If every fast-path candidate collides, run 3D sparse orthogonal Hanan-grid A*.
        if best_pts.is_none() || best_score.0 > 0 {
            for pad in [radius * 1.45 + 0.02, radius * 1.05 + 0.005] {
                if let Some(path) = self.hanan_astar(a, b, section, pad) {
                    evaluate(path, &mut best_score, &mut best_pts);
                    if best_pts.is_some() && best_score.0 == 0 {
                        break;
                    }
                }
            }
        }

        let clashes = if best_pts.is_some() { best_score.0 } else { 0 };
        let pts = best_pts.unwrap_or_else(|| simplify_polyline(&[a, [b[0], a[1], a[2]], [b[0], b[1], a[2]], b]));
        (pts, clashes)
    }

    fn void_elevations(&self, radius: f64) -> Vec<f64> {
        let mut zs: Vec<f64> = Vec::new();
        for i in 0..self.elevations.len() {
            let z0 = self.elevations[i];
            let z1 = self.elevations.get(i + 1).copied().unwrap_or(z0 + 3.0);
            zs.push(z0 + 0.15);
            zs.push(z1 - 0.15);
            zs.push(z1 - 0.30);
            zs.push(z1 - 0.45);
        }
        for &soffit in self.slab_soffits {
            zs.push(soffit - radius - 0.04);
            zs.push(soffit - radius - 0.12);
        }
        // Include clearance planes right above/below walls, beams, slabs, and other MEP segments.
        for obs in self.obstacles {
            let pad = radius + 0.03;
            zs.push(obs.min[2] - pad);
            zs.push(obs.max[2] + pad);
        }
        dedup_sorted(&mut zs, 0.01);
        zs
    }

    fn generate_fast_candidates(
        &self,
        a: [f64; 3],
        b: [f64; 3],
        radius: f64,
        chase: Option<[f64; 2]>,
        riser: Option<[f64; 2]>,
    ) -> Vec<Vec<[f64; 3]>> {
        let mut cands: Vec<Vec<[f64; 3]>> = Vec::new();

        // 1. Explicit chase + riser orthogonal routes.
        if let (Some(c), Some(r)) = (chase, riser) {
            for xf1 in [true, false] {
                for xf2 in [true, false] {
                    let mut p = vec![a];
                    push_ortho_xy(&mut p, c, xf1);
                    push_ortho_xy(&mut p, r, xf2);
                    p.push([r[0], r[1], b[2]]);
                    push_ortho_xy(&mut p, [b[0], b[1]], xf1);
                    cands.push(p);
                }
            }
        }

        // 2. Explicit riser-only orthogonal routes (vertical transition at riser XY).
        if let Some(r) = riser {
            for xf1 in [true, false] {
                for xf2 in [true, false] {
                    let mut p = vec![a];
                    push_ortho_xy(&mut p, r, xf1);
                    p.push([r[0], r[1], b[2]]);
                    push_ortho_xy(&mut p, [b[0], b[1]], xf2);
                    cands.push(p);
                }
            }
        }

        // 3. Explicit chase-only orthogonal routes.
        if let Some(c) = chase {
            for xf1 in [true, false] {
                for xf2 in [true, false] {
                    let mut p = vec![a];
                    push_ortho_xy(&mut p, c, xf1);
                    p.push([c[0], c[1], b[2]]);
                    push_ortho_xy(&mut p, [b[0], b[1]], xf2);
                    cands.push(p);
                }
            }
        }

        // 4. Standard 6-permutation Manhattan 3D routes (no diagonal runs).
        cands.push(vec![a, [b[0], a[1], a[2]], [b[0], b[1], a[2]], b]); // X -> Y -> Z
        cands.push(vec![a, [a[0], b[1], a[2]], [b[0], b[1], a[2]], b]); // Y -> X -> Z
        cands.push(vec![a, [b[0], a[1], a[2]], [b[0], a[1], b[2]], b]); // X -> Z -> Y
        cands.push(vec![a, [a[0], b[1], a[2]], [a[0], b[1], b[2]], b]); // Y -> Z -> X
        cands.push(vec![a, [a[0], a[1], b[2]], [b[0], a[1], b[2]], b]); // Z -> X -> Y
        cands.push(vec![a, [a[0], a[1], b[2]], [a[0], b[1], b[2]], b]); // Z -> Y -> X

        // 5. Ceiling-void, floor-zone, and obstacle-clearance horizontal elevations.
        let z_lo = a[2].min(b[2]) - 1.5;
        let z_hi = a[2].max(b[2]) + 3.5;
        let mut z_voids = self.void_elevations(radius);
        z_voids.retain(|&z| z >= z_lo && z <= z_hi);
        // Keep the list bounded for fast evaluation while prioritizing nearest elevations.
        if z_voids.len() > 24 {
            let mid = 0.5 * (a[2] + b[2]);
            z_voids.sort_by(|x, y| (x - mid).abs().total_cmp(&(y - mid).abs()));
            z_voids.truncate(24);
            z_voids.sort_by(f64::total_cmp);
        }
        for zv in z_voids {
            cands.push(vec![a, [a[0], a[1], zv], [b[0], a[1], zv], [b[0], b[1], zv], b]);
            cands.push(vec![a, [a[0], a[1], zv], [a[0], b[1], zv], [b[0], b[1], zv], b]);
        }

        // 6. Simple XY detour candidates around obstacles overlapping the straight bounding box.
        let mut box_min = [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])];
        let mut box_max = [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])];
        for k in 0..3 {
            box_min[k] -= radius + 0.05;
            box_max[k] += radius + 0.05;
        }
        let mut x_detours = Vec::new();
        let mut y_detours = Vec::new();
        for obs in self.obstacles {
            if !aabb_overlaps(box_min, box_max, obs.min, obs.max) {
                continue;
            }
            let pad = radius * 1.45 + 0.04;
            if obs.is_segment || (obs.max[0] - obs.min[0]) < 4.0 {
                x_detours.push(obs.min[0] - pad);
                x_detours.push(obs.max[0] + pad);
            }
            if obs.is_segment || (obs.max[1] - obs.min[1]) < 4.0 {
                y_detours.push(obs.min[1] - pad);
                y_detours.push(obs.max[1] + pad);
            }
        }
        dedup_sorted(&mut x_detours, 0.02);
        dedup_sorted(&mut y_detours, 0.02);
        for &xd in x_detours.iter().take(8) {
            cands.push(vec![a, [xd, a[1], a[2]], [xd, b[1], a[2]], [b[0], b[1], a[2]], b]);
            cands.push(vec![a, [a[0], a[1], b[2]], [xd, a[1], b[2]], [xd, b[1], b[2]], b]);
        }
        for &yd in y_detours.iter().take(8) {
            cands.push(vec![a, [a[0], yd, a[2]], [b[0], yd, a[2]], [b[0], b[1], a[2]], b]);
            cands.push(vec![a, [a[0], a[1], b[2]], [a[0], yd, b[2]], [b[0], yd, b[2]], b]);
        }

        cands
    }

    /// Sparse 3D orthogonal Hanan-grid A* pathfinder avoiding exact solid intersections.
    fn hanan_astar(&self, a: [f64; 3], b: [f64; 3], section: Section, pad: f64) -> Option<Vec<[f64; 3]>> {
        let mut xs = vec![a[0], b[0]];
        let mut ys = vec![a[1], b[1]];
        let mut zs = vec![a[2], b[2]];
        if let Some(c) = self.chase {
            xs.push(c[0]);
            ys.push(c[1]);
        }
        if let Some(r) = self.riser {
            xs.push(r[0]);
            ys.push(r[1]);
        }

        // Expand search envelope slightly past endpoints so detours can clear walls/slabs.
        let margin = 2.0 + pad;
        let env_min = [
            a[0].min(b[0]) - margin,
            a[1].min(b[1]) - margin,
            a[2].min(b[2]) - margin,
        ];
        let env_max = [
            a[0].max(b[0]) + margin,
            a[1].max(b[1]) + margin,
            a[2].max(b[2]) + margin,
        ];
        for obs in self.obstacles {
            if !aabb_overlaps(env_min, env_max, obs.min, obs.max) {
                continue;
            }
            xs.push(obs.min[0] - pad);
            xs.push(obs.max[0] + pad);
            ys.push(obs.min[1] - pad);
            ys.push(obs.max[1] + pad);
            zs.push(obs.min[2] - pad);
            zs.push(obs.max[2] + pad);
        }
        for &soffit in self.slab_soffits {
            if soffit >= env_min[2] && soffit <= env_max[2] {
                zs.push(soffit - pad - 0.02);
                zs.push(soffit - 0.15);
            }
        }

        let keep_near = |vals: &mut Vec<f64>, p0: f64, p1: f64, limit: usize| {
            dedup_sorted(vals, 0.01);
            if vals.len() <= limit {
                return;
            }
            let lo = p0.min(p1);
            let hi = p0.max(p1);
            let mut must: Vec<f64> = vec![p0, p1];
            let mut rest: Vec<f64> = vals
                .iter()
                .copied()
                .filter(|&v| (v - p0).abs() > 1e-4 && (v - p1).abs() > 1e-4)
                .collect();
            rest.sort_by(|&u, &v| {
                let du = if u < lo { lo - u } else if u > hi { u - hi } else { 0.0 };
                let dv = if v < lo { lo - v } else if v > hi { v - hi } else { 0.0 };
                du.total_cmp(&dv)
            });
            must.extend(rest.into_iter().take(limit.saturating_sub(2)));
            dedup_sorted(&mut must, 0.01);
            *vals = must;
        };
        keep_near(&mut xs, a[0], b[0], 18);
        keep_near(&mut ys, a[1], b[1], 18);
        keep_near(&mut zs, a[2], b[2], 18);

        let find_idx = |arr: &[f64], target: f64| -> usize {
            arr.iter()
                .enumerate()
                .min_by(|(_, u), (_, v)| (**u - target).abs().total_cmp(&(**v - target).abs()))
                .map(|(i, _)| i)
                .unwrap_or(0)
        };
        let start = (find_idx(&xs, a[0]), find_idx(&ys, a[1]), find_idx(&zs, a[2]));
        let goal = (find_idx(&xs, b[0]), find_idx(&ys, b[1]), find_idx(&zs, b[2]));
        if start == goal {
            return Some(vec![a, b]);
        }

        // Direction codes: 0..5 = ±x, ±y, ±z; 6 = start (no incoming direction).
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        struct State {
            ix: usize,
            iy: usize,
            iz: usize,
            dir: u8,
        }
        struct QueueItem {
            f: f64,
            g: f64,
            state: State,
        }
        impl PartialEq for QueueItem {
            fn eq(&self, other: &Self) -> bool {
                self.f.to_bits() == other.f.to_bits()
            }
        }
        impl Eq for QueueItem {}
        impl Ord for QueueItem {
            fn cmp(&self, other: &Self) -> Ordering {
                other.f.total_cmp(&self.f).then_with(|| other.g.total_cmp(&self.g))
            }
        }
        impl PartialOrd for QueueItem {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }

        let pos = |ix: usize, iy: usize, iz: usize| [xs[ix], ys[iy], zs[iz]];
        let heur = |ix: usize, iy: usize, iz: usize| {
            let p = pos(ix, iy, iz);
            (p[0] - b[0]).abs() + (p[1] - b[1]).abs() + (p[2] - b[2]).abs()
        };

        let start_state = State { ix: start.0, iy: start.1, iz: start.2, dir: 6 };
        let mut heap = BinaryHeap::new();
        let mut g_score: HashMap<State, f64> = HashMap::new();
        let mut parent: HashMap<State, State> = HashMap::new();
        let mut edge_cache: HashMap<((usize, usize, usize), (usize, usize, usize)), bool> = HashMap::new();

        g_score.insert(start_state, 0.0);
        heap.push(QueueItem { f: heur(start.0, start.1, start.2), g: 0.0, state: start_state });

        let dirs: [(isize, isize, isize, u8); 6] = [
            (1, 0, 0, 0),
            (-1, 0, 0, 1),
            (0, 1, 0, 2),
            (0, -1, 0, 3),
            (0, 0, 1, 4),
            (0, 0, -1, 5),
        ];

        let mut expansions = 0usize;
        const MAX_EXPANSIONS: usize = 3500;
        let mut goal_state: Option<State> = None;

        while let Some(item) = heap.pop() {
            let cur = item.state;
            if let Some(&best_g) = g_score.get(&cur) {
                if item.g > best_g + 1e-9 {
                    continue;
                }
            }
            if (cur.ix, cur.iy, cur.iz) == goal {
                goal_state = Some(cur);
                break;
            }
            expansions += 1;
            if expansions > MAX_EXPANSIONS {
                break;
            }

            let cur_pos = pos(cur.ix, cur.iy, cur.iz);
            for (dx, dy, dz, dcode) in dirs {
                let nx = cur.ix as isize + dx;
                let ny = cur.iy as isize + dy;
                let nz = cur.iz as isize + dz;
                if nx < 0 || ny < 0 || nz < 0 || nx >= xs.len() as isize || ny >= ys.len() as isize || nz >= zs.len() as isize {
                    continue;
                }
                let (nx, ny, nz) = (nx as usize, ny as usize, nz as usize);
                let next_pos = pos(nx, ny, nz);
                let step_len = (next_pos[0] - cur_pos[0]).abs()
                    + (next_pos[1] - cur_pos[1]).abs()
                    + (next_pos[2] - cur_pos[2]).abs();
                let elbow = if cur.dir == 6 || cur.dir == dcode { 0.0 } else { 0.15 };
                let tentative_g = item.g + step_len + elbow;
                let next_state = State { ix: nx, iy: ny, iz: nz, dir: dcode };
                if g_score.get(&next_state).is_some_and(|&prev| tentative_g >= prev - 1e-9) {
                    continue;
                }
                let n0 = (cur.ix, cur.iy, cur.iz);
                let n1 = (nx, ny, nz);
                let key = if n0 <= n1 { (n0, n1) } else { (n1, n0) };
                let blocked = *edge_cache
                    .entry(key)
                    .or_insert_with(|| self.edge_clashes(cur_pos, next_pos, section, pad * 0.5));
                if blocked {
                    continue;
                }
                g_score.insert(next_state, tentative_g);
                parent.insert(next_state, cur);
                heap.push(QueueItem {
                    f: tentative_g + heur(nx, ny, nz),
                    g: tentative_g,
                    state: next_state,
                });
            }
        }

        let mut cur = goal_state?;
        let mut path = vec![pos(cur.ix, cur.iy, cur.iz)];
        while let Some(&prev) = parent.get(&cur) {
            path.push(pos(prev.ix, prev.iy, prev.iz));
            cur = prev;
        }
        path.reverse();
        if let Some(first) = path.first_mut() {
            *first = a;
        }
        if let Some(last) = path.last_mut() {
            *last = b;
        }
        Some(simplify_polyline(&path))
    }
}

// ------------------------------------------------------------------ trunk-and-branch synthesis

struct PortRecord {
    id: EntityId,
    name: String,
    xyz: [f64; 3],
    kind: String,
    demand: f64,
    storey: usize,
}

#[allow(clippy::too_many_arguments)]
fn synthesize_tree(
    doc: &Document,
    sys_id: EntityId,
    sys_name: &str,
    service: Option<&str>,
    medium: Medium,
    fluid: Fluid,
    levels: &[LevelInfo],
    slab_soffits: &[f64],
    slab_openings: &[[f64; 2]],
    env: &RouteEnv<'_>,
) -> TreePlan {
    let mut new_ports = Vec::new();
    let mut new_segments = Vec::new();

    // Track used names and EntityIds to guarantee uniqueness.
    let mut used_ids: HashSet<EntityId> = doc.entities().map(|e| e.id).collect();

    // Collect Ports belonging to this system.
    let mut ports: Vec<PortRecord> = doc
        .entities()
        .filter(|e| e.kind == "Port")
        .filter(|e| matches!(e.props.get("system"), Some(Value::Ref(sid)) if *sid == sys_id))
        .filter_map(|e| {
            let xyz = [num(e, "x")?, num(e, "y")?, num(e, "z")?];
            let kind = opt_text(e, "kind").unwrap_or("junction").to_string();
            let demand = num(e, "flow").unwrap_or(0.0).max(0.0);
            let storey = storey_of(xyz[2], levels);
            Some(PortRecord { id: e.id, name: entity_name(e), xyz, kind, demand, storey })
        })
        .collect();
    ports.sort_by(|a, b| a.name.cmp(&b.name));
    if ports.len() < 2 {
        return TreePlan { new_ports, new_segments };
    }

    // Choose the root port: first `source` by name; for Electricity without a source, prefer a
    // `Circuit.panel` port belonging to this system, otherwise the first port.
    let root_idx = if let Some(i) = ports.iter().position(|p| p.kind == "source") {
        i
    } else if medium == Medium::Electricity {
        let panels: HashSet<EntityId> = doc
            .entities()
            .filter(|e| e.kind == "Circuit")
            .filter_map(|e| match e.props.get("panel") {
                Some(Value::Ref(pid)) => Some(*pid),
                _ => None,
            })
            .collect();
        ports.iter().position(|p| panels.contains(&p.id)).unwrap_or(0)
    } else {
        return TreePlan { new_ports, new_segments };
    };

    let root_id = ports[root_idx].id;
    let root_name = ports[root_idx].name.clone();
    let root_xyz = ports[root_idx].xyz;
    let root_storey = ports[root_idx].storey;

    let targets: Vec<usize> = (0..ports.len())
        .filter(|&i| i != root_idx && ports[i].kind != "source")
        .collect();
    if targets.is_empty() {
        return TreePlan { new_ports, new_segments };
    }

    // Group targets by storey.
    let mut by_storey: HashMap<usize, Vec<usize>> = HashMap::new();
    for &ti in &targets {
        by_storey.entry(ports[ti].storey).or_default().push(ti);
    }
    let mut active_storeys: Vec<usize> = by_storey.keys().copied().collect();
    active_storeys.sort_unstable();

    let is_multi_storey = active_storeys.iter().any(|&s| s != root_storey);
    let roughness = default_roughness(service, medium);
    let total_flow: f64 = targets.iter().map(|&i| ports[i].demand).sum();

    // Distribution elevation (ceiling void or floor zone) per storey.
    let mut dist_z_map: HashMap<usize, f64> = HashMap::new();
    for &k in &active_storeys {
        dist_z_map.insert(k, pick_storey_dist_z(k, levels, slab_soffits, service, medium, env, total_flow, fluid, roughness));
    }
    dist_z_map
        .entry(root_storey)
        .or_insert_with(|| pick_storey_dist_z(root_storey, levels, slab_soffits, service, medium, env, total_flow, fluid, roughness));

    // Determine vertical riser XY coordinate.
    let riser_xy = if let Some(r) = env.riser {
        r
    } else if let Some(c) = env.chase {
        c
    } else if is_multi_storey {
        pick_riser_xy(root_xyz, slab_openings, levels, env)
    } else {
        [root_xyz[0], root_xyz[1]]
    };

    let mut j_counter = 0usize;
    let mut s_counter = 0usize;
    let alloc_unique = |used_ids: &mut HashSet<EntityId>, prefix: &str, counter: &mut usize| -> (EntityId, String) {
        loop {
            let name = format!("{sys_name}_{prefix}_{}", *counter);
            *counter += 1;
            let id = EntityId::parse(&name);
            if used_ids.insert(id) {
                return (id, name);
            }
        }
    };

    let mut add_junction = |xyz: [f64; 3], new_ports: &mut Vec<SynthPort>, used_ids: &mut HashSet<EntityId>| -> (EntityId, String, [f64; 3]) {
        // Reuse existing root if it coincides within 1e-4.
        if dist3(xyz, root_xyz) < 1e-4 {
            return (root_id, root_name.clone(), root_xyz);
        }
        if let Some(prev) = new_ports.iter().find(|p| dist3(p.xyz, xyz) < 1e-4) {
            return (prev.id, prev.name.clone(), prev.xyz);
        }
        let (id, name) = alloc_unique(used_ids, "j", &mut j_counter);
        new_ports.push(SynthPort { id, name: name.clone(), xyz });
        (id, name, xyz)
    };

    let mut add_segment = |from: (EntityId, String),
                           to: (EntityId, String),
                           flow: f64,
                           is_main: bool,
                           new_segments: &mut Vec<SynthSegment>,
                           used_ids: &mut HashSet<EntityId>| {
        if from.0 == to.0 {
            return;
        }
        let shape = size_segment(service, medium, &fluid, flow, roughness, is_main);
        let (id, name) = alloc_unique(used_ids, "seg", &mut s_counter);
        new_segments.push(SynthSegment {
            id,
            name,
            from_id: from.0,
            from_name: from.1,
            to_id: to.0,
            to_name: to.1,
            shape,
            roughness,
        });
    };

    // Determine storey hubs connected by a vertical riser if multi-storey or explicit chase/riser.
    let need_riser = is_multi_storey || env.riser.is_some() || env.chase.is_some();
    let mut storey_hub: HashMap<usize, (EntityId, String, [f64; 3])> = HashMap::new();

    if need_riser {
        let mut riser_storeys: Vec<usize> = active_storeys.clone();
        if !riser_storeys.contains(&root_storey) {
            riser_storeys.push(root_storey);
        }
        riser_storeys.sort_unstable();

        // Create riser hub port at each storey's distribution elevation.
        let mut riser_nodes: HashMap<usize, (EntityId, String, [f64; 3])> = HashMap::new();
        for &k in &riser_storeys {
            let z = dist_z_map[&k];
            let node = add_junction([riser_xy[0], riser_xy[1], z], &mut new_ports, &mut used_ids);
            riser_nodes.insert(k, node);
        }

        // Connect root -> root_storey riser node carrying total system flow.
        let root_hub = riser_nodes[&root_storey].clone();
        add_segment(
            (root_id, root_name.clone()),
            (root_hub.0, root_hub.1.clone()),
            total_flow,
            true,
            &mut new_segments,
            &mut used_ids,
        );

        // Chain upward storeys from root_storey.
        let up: Vec<usize> = riser_storeys.iter().copied().filter(|&k| k > root_storey).collect();
        let mut prev_k = root_storey;
        for (idx, &k) in up.iter().enumerate() {
            let downstream_flow: f64 = up[idx..]
                .iter()
                .flat_map(|sk| by_storey.get(sk).into_iter().flatten())
                .map(|&ti| ports[ti].demand)
                .sum();
            let a = riser_nodes[&prev_k].clone();
            let b = riser_nodes[&k].clone();
            add_segment((a.0, a.1), (b.0, b.1), downstream_flow, true, &mut new_segments, &mut used_ids);
            prev_k = k;
        }

        // Chain downward storeys from root_storey.
        let mut down: Vec<usize> = riser_storeys.iter().copied().filter(|&k| k < root_storey).collect();
        down.reverse();
        let mut prev_k = root_storey;
        for (idx, &k) in down.iter().enumerate() {
            let downstream_flow: f64 = down[idx..]
                .iter()
                .flat_map(|sk| by_storey.get(sk).into_iter().flatten())
                .map(|&ti| ports[ti].demand)
                .sum();
            let a = riser_nodes[&prev_k].clone();
            let b = riser_nodes[&k].clone();
            add_segment((a.0, a.1), (b.0, b.1), downstream_flow, true, &mut new_segments, &mut used_ids);
            prev_k = k;
        }

        for &k in &active_storeys {
            storey_hub.insert(k, riser_nodes[&k].clone());
        }
    } else {
        storey_hub.insert(root_storey, (root_id, root_name.clone(), root_xyz));
    }

    // Build horizontal trunk-and-branch subtree on each active storey.
    for &k in &active_storeys {
        let Some(idxs) = by_storey.get(&k) else { continue };
        let hub = storey_hub[&k].clone();
        if idxs.len() == 1 {
            let p = &ports[idxs[0]];
            add_segment((hub.0, hub.1), (p.id, p.name.clone()), p.demand, false, &mut new_segments, &mut used_ids);
            continue;
        }

        let z_trunk = dist_z_map[&k];
        // Choose trunk axis along the longer horizontal span of target ports on this storey.
        let (mut min_x, mut max_x) = (hub.2[0], hub.2[0]);
        let (mut min_y, mut max_y) = (hub.2[1], hub.2[1]);
        for &ti in idxs {
            min_x = min_x.min(ports[ti].xyz[0]);
            max_x = max_x.max(ports[ti].xyz[0]);
            min_y = min_y.min(ports[ti].xyz[1]);
            max_y = max_y.max(ports[ti].xyz[1]);
        }
        let along_x = (max_x - min_x) >= (max_y - min_y);
        let hub_axis = if along_x { hub.2[0] } else { hub.2[1] };
        let trunk_cross = if along_x { hub.2[1] } else { hub.2[0] };

        // Group targets into stations along the trunk axis (within 1 cm tolerance).
        let mut stations: Vec<(f64, Vec<usize>)> = Vec::new();
        let mut sorted = idxs.clone();
        sorted.sort_by(|&a, &b| {
            let ca = if along_x { ports[a].xyz[0] } else { ports[a].xyz[1] };
            let cb = if along_x { ports[b].xyz[0] } else { ports[b].xyz[1] };
            ca.total_cmp(&cb).then_with(|| ports[a].name.cmp(&ports[b].name))
        });
        for ti in sorted {
            let coord = if along_x { ports[ti].xyz[0] } else { ports[ti].xyz[1] };
            if let Some((sc, group)) = stations.last_mut() {
                if (coord - *sc).abs() < 1e-2 {
                    group.push(ti);
                    continue;
                }
            }
            stations.push((coord, vec![ti]));
        }

        // Split stations into positive side (>= hub_axis) and negative side (< hub_axis).
        let mut pos: Vec<(f64, Vec<usize>)> = Vec::new();
        let mut neg: Vec<(f64, Vec<usize>)> = Vec::new();
        let mut at_hub: Vec<usize> = Vec::new();
        for (coord, group) in stations {
            if (coord - hub_axis).abs() < 1e-2 {
                at_hub.extend(group);
            } else if coord > hub_axis {
                pos.push((coord, group));
            } else {
                neg.push((coord, group));
            }
        }
        pos.sort_by(|a, b| a.0.total_cmp(&b.0));
        neg.sort_by(|a, b| b.0.total_cmp(&a.0));

        // Direct branches for targets aligned right on the hub's trunk coordinate.
        for ti in at_hub {
            let p = &ports[ti];
            add_segment((hub.0, hub.1.clone()), (p.id, p.name.clone()), p.demand, false, &mut new_segments, &mut used_ids);
        }

        // Chain a side of the trunk away from `hub`, connecting each station's branch(es).
        let mut emit_side = |side: &[(f64, Vec<usize>)]| {
            let mut prev = hub.clone();
            for (i, (coord, group)) in side.iter().enumerate() {
                let downstream_flow: f64 = side[i..]
                    .iter()
                    .flat_map(|(_, g)| g.iter())
                    .map(|&ti| ports[ti].demand)
                    .sum();
                let tee_xyz = if along_x {
                    [*coord, trunk_cross, z_trunk]
                } else {
                    [trunk_cross, *coord, z_trunk]
                };
                // If only one target remains at this exact station and it lies right at tee_xyz, connect directly.
                if group.len() == 1 && dist3(ports[group[0]].xyz, tee_xyz) < 1e-3 {
                    let p = &ports[group[0]];
                    let cur = (p.id, p.name.clone(), p.xyz);
                    add_segment((prev.0, prev.1), (cur.0, cur.1.clone()), downstream_flow, true, &mut new_segments, &mut used_ids);
                    prev = cur;
                    continue;
                }
                let tee = add_junction(tee_xyz, &mut new_ports, &mut used_ids);
                add_segment((prev.0, prev.1), (tee.0, tee.1.clone()), downstream_flow, true, &mut new_segments, &mut used_ids);
                for &ti in group {
                    let p = &ports[ti];
                    add_segment((tee.0, tee.1.clone()), (p.id, p.name.clone()), p.demand, false, &mut new_segments, &mut used_ids);
                }
                prev = tee;
            }
        };
        emit_side(&pos);
        emit_side(&neg);
    }

    TreePlan { new_ports, new_segments }
}

// ------------------------------------------------------------------ nominal sizing

fn parse_medium(sys_ent: &Entity, service: Option<&str>) -> Medium {
    match opt_text(sys_ent, "medium") {
        Some("air") => Medium::Air,
        Some("electricity") => Medium::Electricity,
        Some("water") => Medium::Water,
        _ => match service {
            Some("supply_air" | "return_air") => Medium::Air,
            Some("electrical") => Medium::Electricity,
            _ => Medium::Water,
        },
    }
}

fn default_fluid(sys_ent: &Entity, medium: Medium) -> Fluid {
    let (def_rho, def_mu) = match medium {
        Medium::Air => (1.2, 1.81e-5),
        Medium::Water | Medium::Electricity => (998.2, 1.002e-3),
    };
    Fluid {
        density: num(sys_ent, "density").filter(|&x| x > 0.0).unwrap_or(def_rho),
        viscosity: num(sys_ent, "viscosity").filter(|&x| x > 0.0).unwrap_or(def_mu),
    }
}

fn default_roughness(service: Option<&str>, medium: Medium) -> f64 {
    match (medium, service) {
        (Medium::Electricity, _) => 1.5e-5,
        (Medium::Air, _) => 1.5e-4,
        (Medium::Water, Some("drainage")) => 1.5e-4,
        (Medium::Water, _) => 4.5e-5,
    }
}

/// Sizes a synthesized `Segment` by target velocity and friction gradient into standard nominal
/// sizes (`DN15`..`DN300` for round pipes/conduits; standard rectangular duct sizes for air).
fn size_segment(
    service: Option<&str>,
    medium: Medium,
    fluid: &Fluid,
    flow: f64,
    roughness: f64,
    is_main: bool,
) -> Shape {
    let q = flow.abs();
    match medium {
        Medium::Electricity => {
            let d = if is_main { 0.025 } else { 0.020 };
            Shape::Round { diameter: d }
        }
        Medium::Water => {
            let is_drain = service == Some("drainage");
            let min_dn = if is_drain {
                if is_main { 100 } else { 50 }
            } else {
                15
            };
            let v_target = 1.5;
            let g_max = 400.0;
            let candidates: Vec<u32> = DN.iter().copied().filter(|&dn| dn >= min_dn).collect();
            let mut chosen = *candidates.last().unwrap_or(&DN[DN.len() - 1]);
            for (idx, &dn) in candidates.iter().enumerate() {
                let d = f64::from(dn) / 1000.0;
                let (area, dh) = Shape::Round { diameter: d }.area_dh();
                let v = q / area;
                let re = fluid.density * v * dh / fluid.viscosity;
                let (f, _) = hydraulics::friction_factor(re, roughness / dh);
                let grad = f / dh * fluid.density * v * v / 2.0;
                if v <= v_target && grad <= g_max {
                    // Step up one nominal size if right on the Re=2000 laminar/turbulent discontinuity.
                    if (1900.0..=2100.0).contains(&re) && idx + 1 < candidates.len() {
                        chosen = candidates[idx + 1];
                    } else {
                        chosen = dn;
                    }
                    break;
                }
            }
            Shape::Round { diameter: f64::from(chosen) / 1000.0 }
        }
        Medium::Air => {
            // Standard rectangular duct sizes (mm), keeping modest height so ducts fit ceiling voids.
            const RECT_SIZES: [(u32, u32); 16] = [
                (150, 100),
                (200, 100),
                (200, 150),
                (250, 150),
                (300, 150),
                (300, 200),
                (350, 200),
                (400, 200),
                (400, 250),
                (450, 250),
                (500, 250),
                (500, 300),
                (600, 300),
                (700, 350),
                (800, 400),
                (1000, 500),
            ];
            let v_target = 4.0;
            let g_max = 1.0;
            for (idx, &(w_mm, h_mm)) in RECT_SIZES.iter().enumerate() {
                let w = f64::from(w_mm) / 1000.0;
                let h = f64::from(h_mm) / 1000.0;
                let (area, dh) = Shape::Rect { width: w, height: h }.area_dh();
                let v = q / area;
                let re = fluid.density * v * dh / fluid.viscosity;
                let (f, _) = hydraulics::friction_factor(re, roughness / dh);
                let grad = f / dh * fluid.density * v * v / 2.0;
                if v <= v_target && grad <= g_max {
                    let (sw, sh) = if (1900.0..=2100.0).contains(&re) && idx + 1 < RECT_SIZES.len() {
                        RECT_SIZES[idx + 1]
                    } else {
                        (w_mm, h_mm)
                    };
                    return Shape::Rect { width: f64::from(sw) / 1000.0, height: f64::from(sh) / 1000.0 };
                }
            }
            Shape::Rect { width: 1.0, height: 0.5 }
        }
    }
}

// ------------------------------------------------------------------ storey / riser geometry

fn collect_levels(doc: &Document) -> Vec<LevelInfo> {
    let mut levels: Vec<LevelInfo> = doc
        .entities()
        .filter(|e| e.kind == "Level")
        .filter_map(|e| Some(LevelInfo { elevation: num(e, "elevation")? }))
        .collect();
    levels.sort_by(|a, b| a.elevation.total_cmp(&b.elevation));
    levels.dedup_by(|a, b| (a.elevation - b.elevation).abs() < 1e-6);
    levels
}

fn collect_slab_soffits(doc: &Document, levels: &[LevelInfo]) -> Vec<f64> {
    let mut soffits = Vec::new();
    for e in doc.entities().filter(|e| e.kind == "Slab") {
        let Some(Value::Ref(lid)) = e.props.get("level") else { continue };
        let Some(lvl) = doc.get(*lid) else { continue };
        let Some(top) = num(lvl, "elevation") else { continue };
        let thickness = num(e, "thickness").unwrap_or(0.2);
        soffits.push(top - thickness);
    }
    if soffits.is_empty() {
        for l in levels.iter().skip(1) {
            soffits.push(l.elevation - 0.2);
        }
    }
    dedup_sorted(&mut soffits, 1e-4);
    soffits
}

fn collect_slab_opening_centroids(doc: &Document) -> Vec<[f64; 2]> {
    let mut out = Vec::new();
    for e in doc.entities().filter(|e| e.kind == "SlabOpening") {
        let Some(Value::List(items)) = e.props.get("boundary") else { continue };
        if items.len() < 6 || items.len() % 2 != 0 {
            continue;
        }
        let mut sx = 0.0;
        let mut sy = 0.0;
        let mut n = 0usize;
        for chunk in items.chunks_exact(2) {
            if let (Value::Num(x), Value::Num(y)) = (&chunk[0], &chunk[1]) {
                if x.is_finite() && y.is_finite() {
                    sx += x;
                    sy += y;
                    n += 1;
                }
            }
        }
        if n >= 3 {
            out.push([sx / n as f64, sy / n as f64]);
        }
    }
    out
}

fn storey_of(z: f64, levels: &[LevelInfo]) -> usize {
    if levels.is_empty() {
        return 0;
    }
    levels
        .iter()
        .rposition(|l| l.elevation <= z + 0.05)
        .unwrap_or(0)
}

#[allow(clippy::too_many_arguments)]
fn pick_storey_dist_z(
    storey: usize,
    levels: &[LevelInfo],
    slab_soffits: &[f64],
    service: Option<&str>,
    medium: Medium,
    env: &RouteEnv<'_>,
    total_flow: f64,
    fluid: Fluid,
    roughness: f64,
) -> f64 {
    let z_floor = levels.get(storey).map_or(0.0, |l| l.elevation);
    let z_ceil_lvl = levels.get(storey + 1).map_or(z_floor + 3.0, |l| l.elevation);
    let soffit = slab_soffits
        .iter()
        .copied()
        .filter(|&s| s > z_floor + 0.5 && s <= z_ceil_lvl + 0.05)
        .min_by(f64::total_cmp)
        .unwrap_or(z_ceil_lvl - 0.2);

    let est_shape = size_segment(service, medium, &fluid, total_flow, roughness, true);
    let half_z = est_shape.half_extent_z();

    let preferred = match (medium, service) {
        (Medium::Water, Some("drainage")) => vec![
            z_floor + half_z + 0.14,
            z_floor + half_z + 0.28,
            soffit - half_z - 0.55,
        ],
        (Medium::Air, _) => vec![
            soffit - half_z - 0.05,
            soffit - half_z - 0.18,
            soffit - half_z - 0.32,
        ],
        (Medium::Electricity, _) => vec![
            soffit - half_z - 0.42,
            soffit - half_z - 0.52,
            z_floor + half_z + 0.30,
        ],
        (Medium::Water, Some("hot_water" | "heating")) => vec![
            soffit - half_z - 0.32,
            soffit - half_z - 0.44,
            z_floor + half_z + 0.36,
        ],
        _ => vec![
            soffit - half_z - 0.24,
            soffit - half_z - 0.36,
            soffit - half_z - 0.48,
            z_floor + half_z + 0.24,
        ],
    };

    // Pick the first candidate strictly within the storey band that does not cut through
    // another MEP system's horizontal segment band.
    let seg_band_free = |z: f64| {
        let z_lo = z - half_z - 0.02;
        let z_hi = z + half_z + 0.02;
        !env.obstacles
            .iter()
            .filter(|o| o.is_segment && (o.max[2] - o.min[2]) < 0.6)
            .any(|o| z_lo <= o.max[2] && z_hi >= o.min[2])
    };
    for &z in &preferred {
        if z > z_floor + half_z + 0.02 && z < soffit - half_z - 0.01 && seg_band_free(z) {
            return round6(z);
        }
    }
    for &z in &preferred {
        if z > z_floor + half_z + 0.02 && z < soffit - half_z - 0.01 {
            return round6(z);
        }
    }
    round6((0.5 * (z_floor + soffit)).clamp(z_floor + 0.1, soffit - 0.05))
}

fn pick_riser_xy(
    root_xyz: [f64; 3],
    slab_openings: &[[f64; 2]],
    levels: &[LevelInfo],
    env: &RouteEnv<'_>,
) -> [f64; 2] {
    let z_lo = levels.first().map_or(root_xyz[2], |l| l.elevation);
    let z_hi = levels.last().map_or(root_xyz[2] + 3.0, |l| l.elevation);
    let test_section = Section::Round { diameter: 0.08 };
    let root_xy = [root_xyz[0], root_xyz[1]];
    if !env.edge_clashes([root_xy[0], root_xy[1], z_lo], [root_xy[0], root_xy[1], z_hi], test_section, 0.04) {
        return root_xy;
    }
    // Check SlabOpening centroids nearest to root_xy.
    let mut openings = slab_openings.to_vec();
    openings.sort_by(|a, b| {
        let da = (a[0] - root_xy[0]).hypot(a[1] - root_xy[1]);
        let db = (b[0] - root_xy[0]).hypot(b[1] - root_xy[1]);
        da.total_cmp(&db)
    });
    for op_xy in openings {
        if !env.edge_clashes([op_xy[0], op_xy[1], z_lo], [op_xy[0], op_xy[1], z_hi], test_section, 0.04) {
            return op_xy;
        }
    }
    root_xy
}

// ------------------------------------------------------------------ small pure utilities

fn entity_name(e: &Entity) -> String {
    match e.props.get("_name") {
        Some(Value::Text(s)) => s.clone(),
        _ => e.id.to_string(),
    }
}

fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

fn num(e: &Entity, key: &str) -> Option<f64> {
    match e.props.get(key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

fn opt_text<'e>(e: &'e Entity, key: &str) -> Option<&'e str> {
    match e.props.get(key) {
        Some(Value::Text(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn segment_belongs_to(doc: &Document, seg: &Entity, sys_id: EntityId) -> bool {
    let port_sys = |key: &str| -> Option<EntityId> {
        let Value::Ref(pid) = seg.props.get(key)? else { return None };
        let port = doc.get(*pid)?;
        if port.kind != "Port" {
            return None;
        }
        match port.props.get("system") {
            Some(Value::Ref(sid)) => Some(*sid),
            _ => None,
        }
    };
    port_sys("from") == Some(sys_id) && port_sys("to") == Some(sys_id)
}

fn port_ref_xyz(doc: &Document, seg: &Entity, key: &str) -> Option<(String, [f64; 3])> {
    let Value::Ref(pid) = seg.props.get(key)? else { return None };
    let port = doc.get(*pid)?;
    Some((entity_name(port), [num(port, "x")?, num(port, "y")?, num(port, "z")?]))
}

fn segment_shape(seg: &Entity) -> Option<Shape> {
    match seg.props.get("shape") {
        Some(Value::Text(s)) if s == "round" => Some(Shape::Round { diameter: num(seg, "diameter")? }),
        Some(Value::Text(s)) if s == "rect" => Some(Shape::Rect { width: num(seg, "width")?, height: num(seg, "height")? }),
        _ => None,
    }
}

fn mesh_aabb(mesh: &Mesh) -> ([f64; 3], [f64; 3]) {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for p in &mesh.positions {
        min[0] = min[0].min(p.x);
        min[1] = min[1].min(p.y);
        min[2] = min[2].min(p.z);
        max[0] = max[0].max(p.x);
        max[1] = max[1].max(p.y);
        max[2] = max[2].max(p.z);
    }
    (min, max)
}

fn aabb_overlaps(a_min: [f64; 3], a_max: [f64; 3], b_min: [f64; 3], b_max: [f64; 3]) -> bool {
    a_min[0] <= b_max[0]
        && a_max[0] >= b_min[0]
        && a_min[1] <= b_max[1]
        && a_max[1] >= b_min[1]
        && a_min[2] <= b_max[2]
        && a_max[2] >= b_min[2]
}

fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn dedup_sorted(vals: &mut Vec<f64>, tol: f64) {
    vals.retain(|v| v.is_finite());
    vals.sort_by(f64::total_cmp);
    vals.dedup_by(|a, b| (*a - *b).abs() < tol);
}

fn simplify_polyline(pts: &[[f64; 3]]) -> Vec<[f64; 3]> {
    if pts.is_empty() {
        return Vec::new();
    }
    let mut dedup: Vec<[f64; 3]> = Vec::with_capacity(pts.len());
    dedup.push(pts[0]);
    for &p in &pts[1..] {
        if dist3(*dedup.last().unwrap(), p) > 1e-6 {
            dedup.push(p);
        }
    }
    if dedup.len() <= 2 {
        return dedup;
    }
    let mut out = Vec::with_capacity(dedup.len());
    out.push(dedup[0]);
    for i in 1..dedup.len() - 1 {
        let prev = *out.last().unwrap();
        let cur = dedup[i];
        let next = dedup[i + 1];
        let v1 = [cur[0] - prev[0], cur[1] - prev[1], cur[2] - prev[2]];
        let v2 = [next[0] - cur[0], next[1] - cur[1], next[2] - cur[2]];
        let l1 = (v1[0] * v1[0] + v1[1] * v1[1] + v1[2] * v1[2]).sqrt();
        let l2 = (v2[0] * v2[0] + v2[1] * v2[1] + v2[2] * v2[2]).sqrt();
        if l1 <= 1e-6 || l2 <= 1e-6 {
            continue;
        }
        let cos_a = (v1[0] * v2[0] + v1[1] * v2[1] + v1[2] * v2[2]) / (l1 * l2);
        if cos_a < 1.0 - 1e-9 {
            out.push(cur);
        }
    }
    out.push(*dedup.last().unwrap());
    out
}

fn push_ortho_xy(path: &mut Vec<[f64; 3]>, target_xy: [f64; 2], x_first: bool) {
    let cur = *path.last().unwrap();
    if x_first {
        path.push([target_xy[0], cur[1], cur[2]]);
        path.push([target_xy[0], target_xy[1], cur[2]]);
    } else {
        path.push([cur[0], target_xy[1], cur[2]]);
        path.push([target_xy[0], target_xy[1], cur[2]]);
    }
}

fn matches_hints(pts: &[[f64; 3]], chase: Option<[f64; 2]>, riser: Option<[f64; 2]>) -> bool {
    let has_xy = |xy: [f64; 2]| pts.iter().any(|p| (p[0] - xy[0]).hypot(p[1] - xy[1]) < 1e-3);
    chase.is_none_or(has_xy) && riser.is_none_or(has_xy)
}
