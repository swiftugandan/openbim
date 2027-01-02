//! Stratum 2 [`HostInterfaceGraph`] and Stratum 1 raw footprint extractors (`spec/schema.md`).
//!
//! Strict 3-stratum acyclic `bim-incr` DAG:
//! - **Stratum 1 (`ResolvedParams` + Raw Footprints):** zero cross-element booleans.
//!   Extracts [`WallOuterLeafFootprint`](crate::query::WallOuterLeafFootprint),
//!   [`SlabRawFootprint`](crate::query::SlabRawFootprint),
//!   [`RoofPlaneRawFootprint`](crate::query::RoofPlaneRawFootprint),
//!   [`ChimneyFootprint`](crate::query::ChimneyFootprint),
//!   [`StairVoidFootprint`](crate::query::StairVoidFootprint),
//!   [`RampFootprint`](crate::query::RampFootprint),
//!   [`MepRiserFootprint`](crate::query::MepRiserFootprint),
//!   [`FoundationFootprint`](crate::query::FoundationFootprint), and
//!   [`SiteTerrainSurface`](crate::query::SiteTerrainSurface).
//! - **Stratum 2 ([`HostInterfaceGraph`]):** pure 2D/Z-interval intersections over Stratum 1
//!   only (zero polygon booleans). Produces per-host auto-void 2D polygons and intentional
//!   contact/penetration edges consulted directly by `bim clash`, Stratum 3 solid compilers,
//!   and downstream engines/Datalog (`penetrates(Penetrator, Host)`).
//! - **Stratum 3 (`ElementSolid`, `WallLayers`):** reads Stratum 1 + Stratum 2 only, carving
//!   penetrating footprints in 2D prior to host extrusion.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use bim_doc::{EntityId, Value};
use bim_geom::{orient2d, Point2, Polygon};
use bim_spatial::{Aabb as SpatialAabb, RStarTree};

use crate::build::{elevation, num, num_or, prop, ring, target, Cx, WallIn};
use crate::poly2d::{self, P2};
use crate::query::{
    ChimneyFootprint, FoundationFootprint, IntersectingWallsInput, KindList, MepRiserFootprint,
    OpeningsOfInput, PenetratorIndex, RampFootprint, RoofPlaneRawFootprint, SiteTerrainSurface,
    SlabRawFootprint, StairVoidFootprint, WallInput, WallJoinsOfInput,
};
use crate::segment::ROUND_SIDES;
use crate::JOIN_TOL;

/// Classification of an intentional interface edge in [`HostInterfaceGraph`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InterfaceKind {
    /// `(Opening, host Wall)` — Opening void is cut from Wall; Opening solid sits inside it.
    OpeningHost,
    /// `(Penetrator, Host)` — `Chimney`, `Stair`/`StairFlight`/`StairLanding`, `Ramp`, or
    /// vertical MEP riser `Segment` penetrating a `Slab`, `RoofPlane`/`Roof`, or `Wall`.
    Penetration,
    /// `(Chimney, Wall)` — flush exterior/interior face contact (within 2 mm, not deeply piercing).
    FlushContact,
    /// `(Wall, Wall)` — L-join or T-join (including cross junctions).
    WallJoin,
    /// `(Foundation, Foundation)` — strip foundations whose host walls share a `WallJoin`.
    FoundationJoin,
    /// `(Wall, Slab)` — priority-trimmed wall–slab interface.
    WallSlabTrim,
    /// `(Column, Slab)` — column whose top or base terminates on/supports a slab.
    ColumnSlabJoin,
    /// `(Substructure, Site)` — embedded `Foundation` or below-grade `Wall` inside `Site` earth.
    SiteEarthContact,
    /// `(Segment, Segment)` — two MEP `Segment`s sharing a `from`/`to` `Port`.
    SharedPort,
}

/// One intentional contact or penetration edge in [`HostInterfaceGraph`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct HostInterfaceEdge {
    /// Canonical unordered pair: `a <= b`.
    pub a: EntityId,
    pub b: EntityId,
    /// Directed source (`Opening` / penetrator / substructure; `min(a, b)` for symmetric edges).
    pub source: EntityId,
    /// Directed target (host `Wall` / `Slab` / `RoofPlane` / `Roof` / `Site`; `max(a, b)` for symmetric edges).
    pub target: EntityId,
    pub kind: InterfaceKind,
}

impl HostInterfaceEdge {
    fn directed(source: EntityId, target: EntityId, kind: InterfaceKind) -> Self {
        let (a, b) = (source.min(target), source.max(target));
        Self { a, b, source, target, kind }
    }

    fn symmetric(e1: EntityId, e2: EntityId, kind: InterfaceKind) -> Self {
        let (a, b) = (e1.min(e2), e1.max(e2));
        Self { a, b, source: a, target: b, kind }
    }
}

/// One auto-void 2D footprint carved out of a `Slab`, `RoofPlane`, or standalone `Roof`.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoVoid {
    pub penetrator: EntityId,
    /// Counter-clockwise 2D polygon in world XY coordinates.
    pub polygon: Vec<P2>,
    /// Axis-aligned 2D bounding box `[min_x, min_y, max_x, max_y]`.
    pub bbox: [f64; 4],
}

/// Stratum 2 relational graph of intentional host–penetrator and contact interfaces.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostInterfaceGraph {
    /// Sorted, deduplicated intentional contact / penetration edges.
    pub edges: Vec<HostInterfaceEdge>,
    /// Fast lookup set of canonical unordered pairs `(min(a, b), max(a, b))` excluded from clash.
    excluded_pairs: BTreeSet<(EntityId, EntityId)>,
    /// Per-host auto-void 2D polygons (`Slab`, `RoofPlane`, standalone `Roof`), sorted deterministically.
    pub auto_voids: BTreeMap<EntityId, Vec<AutoVoid>>,
    /// Directed `(penetrator, host)` pairs for downstream queries (e.g. Datalog `penetrates/2`).
    pub penetrations: Vec<(EntityId, EntityId)>,
}

impl HostInterfaceGraph {
    /// True iff `(a, b)` shares an intentional contact/penetration edge and is excluded from clash.
    #[inline]
    pub fn excludes(&self, a: EntityId, b: EntityId) -> bool {
        let key = (a.min(b), a.max(b));
        self.excluded_pairs.contains(&key)
    }

    /// Canonical unordered pairs excluded from clash detection.
    pub fn excluded_pairs(&self) -> &BTreeSet<(EntityId, EntityId)> {
        &self.excluded_pairs
    }

    /// Auto-voids carved from `host` (`Slab`, `RoofPlane`, or standalone `Roof`).
    pub fn auto_voids_for(&self, host: EntityId) -> &[AutoVoid] {
        self.auto_voids.get(&host).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Auto-void 2D polygon rings carved from `host`.
    pub fn auto_void_polygons_for(&self, host: EntityId) -> Vec<Vec<P2>> {
        self.auto_voids_for(host).iter().map(|v| v.polygon.clone()).collect()
    }

    /// All edges touching `entity`.
    pub fn edges_of(&self, entity: EntityId) -> impl Iterator<Item = &HostInterfaceEdge> {
        self.edges.iter().filter(move |e| e.a == entity || e.b == entity)
    }

    /// All penetrators of `host`.
    pub fn penetrations_of_host(&self, host: EntityId) -> impl Iterator<Item = EntityId> + '_ {
        self.penetrations.iter().filter_map(move |&(p, h)| (h == host).then_some(p))
    }

    /// Merges intentional contact/penetration edges from `other` into `self`, remapping entity ids
    /// through `remap` (keeping only edges whose endpoints both exist in `remap`).
    pub fn merge_edges_remapped(
        &mut self,
        other: &HostInterfaceGraph,
        remap: &std::collections::BTreeMap<EntityId, EntityId>,
    ) {
        if other.edges.is_empty() {
            return;
        }
        let mut added = false;
        for edge in &other.edges {
            let (Some(&ra), Some(&rb)) = (remap.get(&edge.a), remap.get(&edge.b)) else {
                continue;
            };
            let (Some(&rs), Some(&rt)) = (remap.get(&edge.source), remap.get(&edge.target)) else {
                continue;
            };
            let (na, nb) = (ra.min(rb), ra.max(rb));
            if self.excluded_pairs.insert((na, nb)) {
                added = true;
            }
            self.edges.push(HostInterfaceEdge {
                a: na,
                b: nb,
                source: rs,
                target: rt,
                kind: edge.kind,
            });
        }
        if added || !other.edges.is_empty() {
            self.edges.sort();
            self.edges.dedup();
        }
    }

    /// Merges intentional contact/penetration edges from `other` directly into `self`.
    pub fn merge_edges(&mut self, other: &HostInterfaceGraph) {
        if other.edges.is_empty() {
            return;
        }
        self.excluded_pairs.extend(other.excluded_pairs.iter().copied());
        self.edges.extend(other.edges.iter().cloned());
        self.edges.sort();
        self.edges.dedup();
    }

    /// True iff `penetrator` has a directed `Penetration` edge into `host`.
    pub fn penetrates(&self, penetrator: EntityId, host: EntityId) -> bool {
        self.penetrations.binary_search(&(penetrator, host)).is_ok()
    }

    /// True iff the graph contains no edges and no auto-voids.
    pub fn is_empty(&self) -> bool {
        self.edges.is_empty() && self.auto_voids.is_empty()
    }
}

// ------------------------------------------------------------------ Stratum 1 raw footprint types

#[derive(Debug, Clone, PartialEq)]
pub struct RoofPlaneRawFootprintData {
    pub id: EntityId,
    pub roof_id: EntityId,
    pub is_standalone: bool,
    pub rings: Vec<Vec<P2>>,
    pub bbox: [f64; 4],
    pub z_bottom: f64,
    pub z_top: f64,
    pub thickness: f64,
    pub x0: f64,
    pub y0: f64,
    pub gx: f64,
    pub gy: f64,
    pub z_base: f64,
}

impl RoofPlaneRawFootprintData {
    #[inline]
    pub fn eval(&self, x: f64, y: f64) -> f64 {
        self.z_base + self.gx * (x - self.x0) + self.gy * (y - self.y0)
    }

    /// Exact `[z_lo, z_hi]` envelope of this roof plane restricted to XY box `bb` (intersected with `self.bbox`).
    pub fn z_span_in_bbox(&self, bb: [f64; 4]) -> (f64, f64) {
        let x0 = bb[0].max(self.bbox[0]);
        let x1 = bb[2].min(self.bbox[2]);
        let y0 = bb[1].max(self.bbox[1]);
        let y1 = bb[3].min(self.bbox[3]);
        if x0 > x1 || y0 > y1 {
            return (self.z_bottom, self.z_top);
        }
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for (x, y) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1)] {
            let z = self.eval(x, y);
            lo = lo.min(z);
            hi = hi.max(z + self.thickness);
        }
        (lo, hi)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChimneyFootprintData {
    pub id: EntityId,
    pub cx: f64,
    pub cy: f64,
    pub width: f64,
    pub depth: f64,
    pub polygon: Vec<P2>,
    pub bbox: [f64; 4],
    pub z_bottom: f64,
    pub z_top: f64,
    pub flashing: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StairVoidFootprintData {
    pub id: EntityId,
    pub stair_id: EntityId,
    pub polygon: Vec<P2>,
    pub bbox: [f64; 4],
    pub z_bottom: f64,
    pub z_top: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RampFootprintData {
    pub id: EntityId,
    pub polygon: Vec<P2>,
    pub bbox: [f64; 4],
    pub z_bottom: f64,
    pub z_top: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MepRiserLeg {
    pub polygon: Vec<P2>,
    pub bbox: [f64; 4],
    pub z_bottom: f64,
    pub z_top: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MepRiserFootprintData {
    pub id: EntityId,
    pub from_port: EntityId,
    pub to_port: EntityId,
    pub legs: Vec<MepRiserLeg>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FoundationFootprintData {
    pub id: EntityId,
    pub host: EntityId,
    pub bbox: [f64; 4],
    pub z_bottom: f64,
    pub z_top: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SiteTerrainSurfaceData {
    pub id: EntityId,
    pub bbox: [f64; 4],
    pub z_min: f64,
    pub z_max: f64,
    pub earth_depth: f64,
    pub z_bottom: f64,
}

// ------------------------------------------------------------------ Stratum 1 extractors

fn rect_ccw(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<P2> {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

fn convex_hull_ccw(mut pts: Vec<P2>) -> Option<Vec<P2>> {
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    pts.dedup_by(|a, b| (a[0] - b[0]).abs() <= 1e-12 && (a[1] - b[1]).abs() <= 1e-12);
    if pts.len() < 3 {
        return None;
    }
    let cross = |o: P2, a: P2, b: P2| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
    let mut lower = Vec::with_capacity(pts.len());
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper = Vec::with_capacity(pts.len());
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    poly2d::normalize_ccw(lower)
}

/// Stratum 1: `Chimney` raw 2D footprint and Z interval.
pub(crate) fn chimney_footprint(cx: &Cx, id: EntityId) -> Option<ChimneyFootprintData> {
    let e = cx.get(id).filter(|e| e.kind == "Chimney")?;
    let z0 = elevation(cx, &e, "level")?;
    let z1 = match e.props.get("top") {
        Some(Value::Ref(_)) => elevation(cx, &e, "top").or_else(|| num(cx, &e, "height").map(|h| z0 + h))?,
        _ => z0 + num(cx, &e, "height")?,
    };
    let x = num(cx, &e, "x")?;
    let y = num(cx, &e, "y")?;
    let width = num(cx, &e, "width")?;
    let depth = num(cx, &e, "depth")?;
    if !(z1 > z0 && width > 0.0 && depth > 0.0 && x.is_finite() && y.is_finite()) {
        return None;
    }
    let (x0, x1) = (x - width / 2.0, x + width / 2.0);
    let (y0, y1) = (y - depth / 2.0, y + depth / 2.0);
    let polygon = rect_ccw(x0, y0, x1, y1);
    let bbox = [x0, y0, x1, y1];
    let flashing = !matches!(prop(cx, &e, "flashing"), Some(Value::Bool(false)));
    Some(ChimneyFootprintData { id, cx: x, cy: y, width, depth, polygon, bbox, z_bottom: z0, z_top: z1, flashing })
}

/// Stratum 1: `Stair` (standalone), `StairFlight`, or `StairLanding` raw 2D footprint and Z span.
pub(crate) fn stair_void_footprint(cx: &Cx, id: EntityId) -> Option<StairVoidFootprintData> {
    let e = cx.get(id)?;
    match e.kind.as_str() {
        "Stair" => {
            // Aggregated stairs expose child StairFlight / StairLanding footprints instead.
            let has_flights = cx.db.input::<crate::query::StairFlightsOfInput>(&id).is_some_and(|v| !v.is_empty());
            let has_landings = cx.db.input::<crate::query::StairLandingsOfInput>(&id).is_some_and(|v| !v.is_empty());
            if has_flights || has_landings {
                return None;
            }
            let (x, y, angle) = (num(cx, &e, "x")?, num(cx, &e, "y")?, num(cx, &e, "angle")?);
            let (width, tread, count) = (num(cx, &e, "width")?, num(cx, &e, "tread")?, num(cx, &e, "riser_count")?);
            let (zb, zt) = (elevation(cx, &e, "base")?, elevation(cx, &e, "top")?);
            if !(width > 0.0 && tread > 0.0 && zt > zb) || count.fract() != 0.0 || !(1.0..=1000.0).contains(&count) {
                return None;
            }
            let run = count * tread;
            let hw = width / 2.0;
            let (ca, sa) = (angle.cos(), angle.sin());
            let place = |s: f64, l: f64| [x + s * ca - l * sa, y + s * sa + l * ca];
            let polygon = poly2d::normalize_ccw(vec![place(0.0, -hw), place(run, -hw), place(run, hw), place(0.0, hw)])?;
            let bbox = poly2d::poly_bbox(&polygon);
            Some(StairVoidFootprintData { id, stair_id: id, polygon, bbox, z_bottom: zb, z_top: zt })
        }
        "StairFlight" => {
            let stair_ent = target(cx, &e, "stair", "Stair")?;
            let fp = crate::roof_stair::stair_flight_footprint(cx, &stair_ent, id)?;
            Some(fp)
        }
        "StairLanding" => {
            let stair_ent = target(cx, &e, "stair", "Stair")?;
            let outer = ring(prop(cx, &e, "boundary").as_ref())?;
            let elev = num(cx, &e, "elevation")?;
            let thickness = num(cx, &e, "thickness")?;
            if !(thickness > 0.0 && elev.is_finite()) {
                return None;
            }
            let polygon = poly2d::normalize_ccw(outer)?;
            let bbox = poly2d::poly_bbox(&polygon);
            Some(StairVoidFootprintData {
                id,
                stair_id: stair_ent.id,
                polygon,
                bbox,
                z_bottom: elev - thickness,
                z_top: elev,
            })
        }
        _ => None,
    }
}

/// Stratum 1: `Ramp` raw 2D footprint and Z interval.
pub(crate) fn ramp_footprint(cx: &Cx, id: EntityId) -> Option<RampFootprintData> {
    let e = cx.get(id).filter(|e| e.kind == "Ramp")?;
    let (x, y, angle) = (num(cx, &e, "x")?, num(cx, &e, "y")?, num(cx, &e, "angle")?);
    let (width, length) = (num(cx, &e, "width")?, num(cx, &e, "length")?);
    let (zb, zt) = (elevation(cx, &e, "base")?, elevation(cx, &e, "top")?);
    if !(width > 0.0 && length > 0.0 && zt > zb) {
        return None;
    }
    let hw = width / 2.0;
    let (ca, sa) = (angle.cos(), angle.sin());
    let place = |s: f64, l: f64| [x + s * ca - l * sa, y + s * sa + l * ca];
    let polygon = poly2d::normalize_ccw(vec![place(0.0, -hw), place(length, -hw), place(length, hw), place(0.0, hw)])?;
    let bbox = poly2d::poly_bbox(&polygon);
    Some(RampFootprintData { id, polygon, bbox, z_bottom: zb, z_top: zt })
}

/// Stratum 1: vertical MEP riser footprint legs for a `Segment` with significant Z span.
pub(crate) fn mep_riser_footprint(cx: &Cx, id: EntityId) -> Option<MepRiserFootprintData> {
    let e = cx.get(id).filter(|e| e.kind == "Segment")?;
    let from_port = target(cx, &e, "from", "Port")?;
    let to_port = target(cx, &e, "to", "Port")?;
    let p_from = [num(cx, &from_port, "x")?, num(cx, &from_port, "y")?, num(cx, &from_port, "z")?];
    let p_to = [num(cx, &to_port, "x")?, num(cx, &to_port, "y")?, num(cx, &to_port, "z")?];
    let section_profile: Vec<P2> = match e.props.get("shape") {
        Some(Value::Text(s)) if s == "round" => {
            let d = num(cx, &e, "diameter")?;
            if !(d > 0.0 && d.is_finite()) {
                return None;
            }
            let r = d / 2.0;
            // Matches `segment.rs` exact 16-gon ring for a vertical axis (u = +x, v = +y).
            (0..ROUND_SIDES)
                .map(|k| {
                    let th = 2.0 * std::f64::consts::PI * k as f64 / ROUND_SIDES as f64;
                    [r * th.cos(), r * th.sin()]
                })
                .collect()
        }
        Some(Value::Text(s)) if s == "rect" => {
            let w = num(cx, &e, "width")?;
            let h = num(cx, &e, "height")?;
            if !(w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite()) {
                return None;
            }
            // Matches `segment.rs` exact vertical rect (width along x, height along y).
            rect_ccw(-w / 2.0, -h / 2.0, w / 2.0, h / 2.0)
        }
        _ => return None,
    };
    let mut pts: Vec<[f64; 3]> = vec![p_from];
    match e.props.get("waypoints") {
        None => {}
        Some(Value::List(items)) if items.len() % 3 == 0 => {
            for ch in items.chunks_exact(3) {
                let (Value::Num(x), Value::Num(y), Value::Num(z)) = (&ch[0], &ch[1], &ch[2]) else {
                    return None;
                };
                if !(x.is_finite() && y.is_finite() && z.is_finite()) {
                    return None;
                }
                pts.push([*x, *y, *z]);
            }
        }
        Some(_) => return None,
    }
    pts.push(p_to);

    let mut legs = Vec::new();
    for win in pts.windows(2) {
        let (a, b) = (win[0], win[1]);
        let dz = (b[2] - a[2]).abs();
        let dxy = (b[0] - a[0]).hypot(b[1] - a[1]);
        // Vertical / steeply vertical riser leg (significant Z span dominating XY run).
        if !(dz > 0.05 && dz > dxy) {
            continue;
        }
        let polygon = if dxy <= 1e-4 {
            let poly: Vec<P2> = section_profile.iter().map(|&[ox, oy]| [a[0] + ox, a[1] + oy]).collect();
            poly2d::normalize_ccw(poly)
        } else {
            let mut cloud = Vec::with_capacity(section_profile.len() * 2);
            for &[ox, oy] in &section_profile {
                cloud.push([a[0] + ox, a[1] + oy]);
                cloud.push([b[0] + ox, b[1] + oy]);
            }
            convex_hull_ccw(cloud)
        };
        if let Some(poly) = polygon {
            let bbox = poly2d::poly_bbox(&poly);
            legs.push(MepRiserLeg { polygon: poly, bbox, z_bottom: a[2].min(b[2]), z_top: a[2].max(b[2]) });
        }
    }
    if legs.is_empty() {
        return None;
    }
    Some(MepRiserFootprintData { id, from_port: from_port.id, to_port: to_port.id, legs })
}

/// Stratum 1: `Foundation` raw XY bbox and Z interval.
pub(crate) fn foundation_footprint(cx: &Cx, id: EntityId) -> Option<FoundationFootprintData> {
    let e = cx.get(id).filter(|e| e.kind == "Foundation")?;
    let width = num(cx, &e, "width").filter(|&x| x > 0.0)?;
    let thickness = num(cx, &e, "thickness").filter(|&x| x > 0.0)?;
    let depth = num_or(cx, &e, "depth", 0.0)?;
    let stepped = matches!(e.props.get("stepped"), Some(Value::Bool(true)));
    match e.props.get("kind") {
        Some(Value::Text(k)) if k == "strip" => {
            let wall = target(cx, &e, "host", "Wall")?;
            let w = cx.db.get::<WallInput>(&wall.id).as_ref().clone()?;
            let pad = width * 2.0 + 0.1;
            let bbox = match &w.arc {
                Some(arc) => arc.bbox(pad),
                None => [
                    w.a[0].min(w.b[0]) - pad,
                    w.a[1].min(w.b[1]) - pad,
                    w.a[0].max(w.b[0]) + pad,
                    w.a[1].max(w.b[1]) + pad,
                ],
            };
            let mut z_top = w.z0 - depth;
            let mut z_bottom = z_top - thickness;
            if stepped {
                let n = ((w.len / 0.5).ceil() as usize).clamp(4, 32);
                for k in 0..=n {
                    let s = w.len * (k as f64 / n as f64);
                    let p = w.place(s, 0.0);
                    if let Some(zt) = crate::site::sample_any_site_z(cx, p[0], p[1]) {
                        let top_k = ((zt - depth) / crate::struct_geom::FOUNDATION_STEP_H).floor()
                            * crate::struct_geom::FOUNDATION_STEP_H;
                        z_top = z_top.max(top_k);
                        z_bottom = z_bottom.min(top_k - thickness);
                    }
                }
            }
            Some(FoundationFootprintData { id, host: wall.id, bbox, z_bottom, z_top })
        }
        Some(Value::Text(k)) if k == "pad" => {
            let col = target(cx, &e, "host", "Column")?;
            let (x, y) = (num(cx, &col, "x")?, num(cx, &col, "y")?);
            let zb = elevation(cx, &col, "base")?;
            let h = width / 2.0;
            let bbox = [x - h, y - h, x + h, y + h];
            let top = zb - depth;
            Some(FoundationFootprintData { id, host: col.id, bbox, z_bottom: top - thickness, z_top: top })
        }
        _ => None,
    }
}

/// Stratum 1: `Site` terrain surface bounds and solid skirt Z span (reflecting `GradingPad`s).
pub(crate) fn site_terrain_surface(cx: &Cx, id: EntityId) -> Option<SiteTerrainSurfaceData> {
    let gs = cx.db.get::<crate::query::GradedSite>(&id);
    let data = gs.as_ref().as_ref()?;
    Some(SiteTerrainSurfaceData {
        id,
        bbox: data.bbox,
        z_min: data.z_min,
        z_max: data.z_max,
        earth_depth: data.earth_depth,
        z_bottom: data.z_bot,
    })
}

// ------------------------------------------------------------------ Stratum 2 penetrator index

#[derive(Debug, Clone, PartialEq)]
pub struct PenetratorEntry {
    pub id: EntityId,
    pub kind: &'static str,
    pub polygon: Vec<P2>,
    pub bbox: [f64; 4],
    pub z_bottom: f64,
    pub z_top: f64,
    pub has_flashing: bool,
}

#[derive(Debug, Clone)]
pub struct PenetratorIndexData {
    pub entries: Vec<PenetratorEntry>,
    tree: RStarTree<usize>,
}

impl Default for PenetratorIndexData {
    fn default() -> Self {
        Self { entries: Vec::new(), tree: RStarTree::bulk_load(Vec::new()) }
    }
}

impl PartialEq for PenetratorIndexData {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

fn box2d(bb: [f64; 4]) -> SpatialAabb {
    SpatialAabb::new([bb[0], bb[1], 0.0], [bb[2], bb[3], 0.0])
}

/// Body of [`crate::query::PenetratorIndex`]: collects Stratum 1 footprints of all penetrating
/// kinds (`Chimney`, `Stair`, `StairFlight`, `StairLanding`, `Ramp`, vertical `Segment` risers)
/// into a deterministic R*-tree. Zero dependency on walls, slabs, or roofs.
pub(crate) fn build_penetrator_index(cx: &Cx) -> PenetratorIndexData {
    let mut entries: Vec<PenetratorEntry> = Vec::new();
    for (_, id) in cx.db.get::<KindList>(&"Chimney".to_string()).iter() {
        if let Some(fp) = cx.db.get::<ChimneyFootprint>(id).as_ref() {
            entries.push(PenetratorEntry {
                id: fp.id,
                kind: "Chimney",
                polygon: fp.polygon.clone(),
                bbox: fp.bbox,
                z_bottom: fp.z_bottom,
                z_top: fp.z_top,
                has_flashing: fp.flashing,
            });
        }
    }
    for (kind_str, kind_static) in [
        ("Stair", "Stair"),
        ("StairFlight", "StairFlight"),
        ("StairLanding", "StairLanding"),
    ] {
        for (_, id) in cx.db.get::<KindList>(&kind_str.to_string()).iter() {
            if let Some(fp) = cx.db.get::<StairVoidFootprint>(id).as_ref() {
                entries.push(PenetratorEntry {
                    id: fp.id,
                    kind: kind_static,
                    polygon: fp.polygon.clone(),
                    bbox: fp.bbox,
                    z_bottom: fp.z_bottom,
                    z_top: fp.z_top,
                    has_flashing: false,
                });
            }
        }
    }
    for (_, id) in cx.db.get::<KindList>(&"Ramp".to_string()).iter() {
        if let Some(fp) = cx.db.get::<RampFootprint>(id).as_ref() {
            entries.push(PenetratorEntry {
                id: fp.id,
                kind: "Ramp",
                polygon: fp.polygon.clone(),
                bbox: fp.bbox,
                z_bottom: fp.z_bottom,
                z_top: fp.z_top,
                has_flashing: false,
            });
        }
    }
    for (_, id) in cx.db.get::<KindList>(&"Segment".to_string()).iter() {
        if let Some(fp) = cx.db.get::<MepRiserFootprint>(id).as_ref() {
            for leg in &fp.legs {
                entries.push(PenetratorEntry {
                    id: fp.id,
                    kind: "Segment",
                    polygon: leg.polygon.clone(),
                    bbox: leg.bbox,
                    z_bottom: leg.z_bottom,
                    z_top: leg.z_top,
                    has_flashing: false,
                });
            }
        }
    }
    entries.sort_by(|a, b| {
        a.id.cmp(&b.id)
            .then_with(|| a.z_bottom.total_cmp(&b.z_bottom))
            .then_with(|| a.z_top.total_cmp(&b.z_top))
            .then_with(|| a.bbox[0].total_cmp(&b.bbox[0]))
            .then_with(|| a.bbox[1].total_cmp(&b.bbox[1]))
    });
    let tree_items: Vec<(SpatialAabb, usize)> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (box2d(e.bbox), i))
        .collect();
    PenetratorIndexData { entries, tree: RStarTree::bulk_load(tree_items) }
}

// ------------------------------------------------------------------ Exact 2D overlap predicates

/// True iff the interiors of two simple polygons `a` and `b` overlap (pure predicates, zero booleans).
fn polygons_overlap_interior(a: &[P2], b: &[P2]) -> bool {
    if a.len() < 3 || b.len() < 3 {
        return false;
    }
    if !poly2d::bbox_overlaps(poly2d::poly_bbox(a), poly2d::poly_bbox(b), -JOIN_TOL) {
        return false;
    }
    let pa = Polygon::new(a.iter().map(|&[x, y]| Point2::new(x, y)).collect());
    let pb = Polygon::new(b.iter().map(|&[x, y]| Point2::new(x, y)).collect());
    // 1. Check any proper crossing between edges.
    for i in 0..a.len() {
        let (a0, a1) = (Point2::new(a[i][0], a[i][1]), Point2::new(a[(i + 1) % a.len()][0], a[(i + 1) % a.len()][1]));
        for j in 0..b.len() {
            let (b0, b1) = (Point2::new(b[j][0], b[j][1]), Point2::new(b[(j + 1) % b.len()][0], b[(j + 1) % b.len()][1]));
            let (o1, o2) = (orient2d(a0, a1, b0), orient2d(a0, a1, b1));
            let (o3, o4) = (orient2d(b0, b1, a0), orient2d(b0, b1, a1));
            if ((o1 > 0.0 && o2 < 0.0) || (o1 < 0.0 && o2 > 0.0))
                && ((o3 > 0.0 && o4 < 0.0) || (o3 < 0.0 && o4 > 0.0))
            {
                return true;
            }
        }
    }
    // 2. Check vertex/centroid containment (handles one polygon strictly inside or coinciding).
    let centroid = |r: &[P2]| -> Point2 {
        let n = r.len() as f64;
        Point2::new(r.iter().map(|p| p[0]).sum::<f64>() / n, r.iter().map(|p| p[1]).sum::<f64>() / n)
    };
    if pb.contains(centroid(a)) || pa.contains(centroid(b)) {
        return true;
    }
    let strictly_in = |poly: &Polygon, ring: &[P2], pt: P2| -> bool {
        if !poly.contains(Point2::new(pt[0], pt[1])) {
            return false;
        }
        // Ensure point isn't merely touching `ring` boundary within JOIN_TOL.
        for i in 0..ring.len() {
            let (u, v) = (ring[i], ring[(i + 1) % ring.len()]);
            let (dx, dy) = (v[0] - u[0], v[1] - u[1]);
            let l2 = dx * dx + dy * dy;
            if l2 > 1e-18 {
                let t = (((pt[0] - u[0]) * dx + (pt[1] - u[1]) * dy) / l2).clamp(0.0, 1.0);
                if (pt[0] - (u[0] + t * dx)).hypot(pt[1] - (u[1] + t * dy)) <= JOIN_TOL {
                    return false;
                }
            }
        }
        true
    };
    a.iter().any(|&p| strictly_in(&pb, b, p)) || b.iter().any(|&p| strictly_in(&pa, a, p))
}

fn regions_overlap_poly(rings: &[Vec<P2>], poly: &[P2]) -> bool {
    rings.iter().any(|r| polygons_overlap_interior(r, poly))
}

fn z_overlaps(a0: f64, a1: f64, b0: f64, b1: f64) -> bool {
    a0 < b1 - JOIN_TOL && a1 > b0 + JOIN_TOL
}

/// Computes auto-voids for a `Slab` directly from `PenetratorIndex` + `SlabRawFootprint`
/// (shared between [`crate::query::SlabAutoVoids2D`] and [`build_host_interface_graph`]).
pub(crate) fn auto_voids_for_slab(index: &PenetratorIndexData, slab: &SlabRawFootprintDataLike<'_>) -> Vec<AutoVoid> {
    let q = box2d([slab.bbox[0] - JOIN_TOL, slab.bbox[1] - JOIN_TOL, slab.bbox[2] + JOIN_TOL, slab.bbox[3] + JOIN_TOL]);
    let mut hits: Vec<usize> = index.tree.query_intersects(&q).into_iter().copied().collect();
    hits.sort_unstable();
    let mut out = Vec::new();
    for hi in hits {
        let p = &index.entries[hi];
        if !z_overlaps(p.z_bottom, p.z_top, slab.z_bottom, slab.z_top) {
            continue;
        }
        if !poly2d::bbox_overlaps(p.bbox, slab.bbox, -JOIN_TOL) {
            continue;
        }
        if !regions_overlap_poly(slab.outers, &p.polygon) {
            continue;
        }
        out.push(AutoVoid { penetrator: p.id, polygon: p.polygon.clone(), bbox: p.bbox });
    }
    out
}

pub(crate) struct SlabRawFootprintDataLike<'a> {
    pub bbox: [f64; 4],
    pub outers: &'a [Vec<P2>],
    pub z_bottom: f64,
    pub z_top: f64,
}

/// Computes auto-voids for a `RoofPlane` (or standalone `Roof`) using exact local sloped Z bounds.
pub(crate) fn auto_voids_for_roof_plane(
    index: &PenetratorIndexData,
    rp: &RoofPlaneRawFootprintData,
) -> Vec<AutoVoid> {
    let q = box2d([rp.bbox[0] - JOIN_TOL, rp.bbox[1] - JOIN_TOL, rp.bbox[2] + JOIN_TOL, rp.bbox[3] + JOIN_TOL]);
    let mut hits: Vec<usize> = index.tree.query_intersects(&q).into_iter().copied().collect();
    hits.sort_unstable();
    let mut out = Vec::new();
    for hi in hits {
        let p = &index.entries[hi];
        let (rz0, rz1) = rp.z_span_in_bbox(p.bbox);
        if !z_overlaps(p.z_bottom, p.z_top, rz0, rz1) {
            continue;
        }
        if !poly2d::bbox_overlaps(p.bbox, rp.bbox, -JOIN_TOL) {
            continue;
        }
        if !regions_overlap_poly(&rp.rings, &p.polygon) {
            continue;
        }
        out.push(AutoVoid { penetrator: p.id, polygon: p.polygon.clone(), bbox: p.bbox });
    }
    out
}

/// True iff `ch` sits flush against a face/end of `w` (touching within 2 mm, not deeply piercing)
/// and overlaps `w` vertically.
fn is_flush_chimney_wall(ch: &ChimneyFootprintData, w: &WallIn) -> bool {
    if !z_overlaps(ch.z_bottom, ch.z_top, w.z0, w.z0 + w.h) {
        return false;
    }
    let corners = [
        [ch.cx - ch.width / 2.0, ch.cy - ch.depth / 2.0],
        [ch.cx + ch.width / 2.0, ch.cy - ch.depth / 2.0],
        [ch.cx + ch.width / 2.0, ch.cy + ch.depth / 2.0],
        [ch.cx - ch.width / 2.0, ch.cy + ch.depth / 2.0],
    ];
    let (mut lmin, mut lmax) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut smin, mut smax) = (f64::INFINITY, f64::NEG_INFINITY);
    for c in corners {
        let d = [c[0] - w.a[0], c[1] - w.a[1]];
        let s = d[0] * w.u[0] + d[1] * w.u[1];
        let l = d[0] * w.left[0] + d[1] * w.left[1];
        smin = smin.min(s);
        smax = smax.max(s);
        lmin = lmin.min(l);
        lmax = lmax.max(l);
    }
    const FLUSH_TOL: f64 = 2e-3;
    let half = w.t / 2.0;
    let spans_wall = smax >= -FLUSH_TOL && smin <= w.len + FLUSH_TOL;
    let flush_left = lmin >= half - FLUSH_TOL && lmin <= half + FLUSH_TOL;
    let flush_right = lmax <= -half + FLUSH_TOL && lmax >= -half - FLUSH_TOL;
    let flush_end0 = smax <= FLUSH_TOL && smax >= -FLUSH_TOL && lmax >= -half - FLUSH_TOL && lmin <= half + FLUSH_TOL;
    let flush_end1 = smin >= w.len - FLUSH_TOL && smin <= w.len + FLUSH_TOL && lmax >= -half - FLUSH_TOL && lmin <= half + FLUSH_TOL;
    (spans_wall && (flush_left || flush_right)) || flush_end0 || flush_end1
}

/// Exact world-XY wall strip polygon for checking vertical riser penetration and Site overlap.
fn wall_world_polygon(w: &WallIn) -> Vec<P2> {
    let hw = w.t / 2.0;
    if let Some(arc) = &w.arc {
        let mut pts = Vec::with_capacity((arc.segs + 1) * 2);
        for k in 0..=arc.segs {
            pts.push(arc.eval_s_l(arc.arc_len * (k as f64 / arc.segs as f64), -hw));
        }
        for k in (0..=arc.segs).rev() {
            pts.push(arc.eval_s_l(arc.arc_len * (k as f64 / arc.segs as f64), hw));
        }
        return poly2d::normalize_ccw(pts).unwrap_or_default();
    }
    vec![w.place(0.0, -hw), w.place(w.len, -hw), w.place(w.len, hw), w.place(0.0, hw)]
}

/// Body of [`crate::query::HostInterfaceGraphQuery`]: builds the complete Stratum 2 graph from
/// Stratum 1 queries and [`PenetratorIndex`] only (zero Stratum 3 dependencies, zero booleans).
pub(crate) fn build_host_interface_graph(cx: &Cx) -> HostInterfaceGraph {
    let db = cx.db;
    let mut edges: Vec<HostInterfaceEdge> = Vec::new();
    let mut auto_voids: BTreeMap<EntityId, Vec<AutoVoid>> = BTreeMap::new();
    let pen_index = db.get::<PenetratorIndex>(&());

    // 1. Walls: collect Stratum 1 WallInput, OpeningHost, WallJoin, and index for Chimney/Riser/Site.
    let wall_ids = db.get::<KindList>(&"Wall".to_string());
    let mut wall_inputs: Vec<Arc<WallIn>> = Vec::with_capacity(wall_ids.len());
    let mut wall_boxes: Vec<(SpatialAabb, usize)> = Vec::with_capacity(wall_ids.len());
    for (_, wid) in wall_ids.iter() {
        // Opening–Wall edges.
        if let Some(ops) = db.input::<OpeningsOfInput>(wid) {
            for &op_id in ops.iter() {
                if op_id != *wid {
                    edges.push(HostInterfaceEdge::directed(op_id, *wid, InterfaceKind::OpeningHost));
                }
            }
        }
        // Wall–Wall joins (L/T/cross).
        if let Some(joins) = db.input::<WallJoinsOfInput>(wid) {
            for (t, l) in &joins.ends {
                for other in l.iter().map(|&(oi, _)| oi).chain(*t) {
                    if other != *wid {
                        edges.push(HostInterfaceEdge::symmetric(*wid, other, InterfaceKind::WallJoin));
                    }
                }
            }
        }
        if let Some(w) = db.get::<WallInput>(wid).as_ref().clone() {
            let idx = wall_inputs.len();
            let top_h = w.max_h();
            let pad = w.t + top_h * w.slant_angle.tan().abs();
            let bb = if let Some(arc) = &w.arc {
                let ab = arc.bbox(pad);
                SpatialAabb::new([ab[0], ab[1], w.z0], [ab[2], ab[3], w.z0 + top_h])
            } else {
                SpatialAabb::new(
                    [w.a[0].min(w.b[0]) - pad, w.a[1].min(w.b[1]) - pad, w.z0],
                    [w.a[0].max(w.b[0]) + pad, w.a[1].max(w.b[1]) + pad, w.z0 + top_h],
                )
            };
            wall_boxes.push((bb, idx));
            wall_inputs.push(w);
        }
    }
    let wall_tree = RStarTree::bulk_load(wall_boxes);

    // 2. Slabs: WallSlabTrim + auto-voids from PenetratorIndex + cached outers for ColumnSlabJoin.
    let slab_ids = db.get::<KindList>(&"Slab".to_string());
    let mut slab_records: Vec<(EntityId, f64, f64, [f64; 4], Vec<Vec<P2>>)> = Vec::new();
    for (_, sid) in slab_ids.iter() {
        if let Some(ws) = db.input::<IntersectingWallsInput>(sid) {
            for &wid in ws.iter() {
                edges.push(HostInterfaceEdge::symmetric(wid, *sid, InterfaceKind::WallSlabTrim));
            }
        }
        if let Some(sr) = db.get::<SlabRawFootprint>(sid).as_ref() {
            let outers: Vec<Vec<P2>> = if sr.regions.is_empty() {
                vec![sr.outer.clone()]
            } else {
                sr.regions.iter().map(|r| r.outer.clone()).collect()
            };
            let voids = auto_voids_for_slab(
                &pen_index,
                &SlabRawFootprintDataLike {
                    bbox: sr.bbox,
                    outers: &outers,
                    z_bottom: sr.z_bottom,
                    z_top: sr.z_top,
                },
            );
            if !voids.is_empty() {
                for v in &voids {
                    edges.push(HostInterfaceEdge::directed(v.penetrator, *sid, InterfaceKind::Penetration));
                }
                auto_voids.insert(*sid, voids);
            }
            slab_records.push((*sid, sr.z_bottom, sr.z_top, sr.bbox, outers));
        }
    }

    // 2b. Column–Slab intentional joins via 3D RStarTree (O(|C| log |S|)): emit ColumnSlabJoin
    // when column z_top or z_base terminates within [slab.z_bottom - JOIN_TOL, slab.z_top + JOIN_TOL]
    // and its 2D footprint overlaps the slab's outers.
    let col_ids = db.get::<KindList>(&"Column".to_string());
    if !col_ids.is_empty() && !slab_records.is_empty() {
        let slab_boxes: Vec<(SpatialAabb, usize)> = slab_records
            .iter()
            .enumerate()
            .map(|(idx, &(_, s_bot, s_top, s_bbox, _))| {
                (
                    SpatialAabb::new(
                        [s_bbox[0] - JOIN_TOL, s_bbox[1] - JOIN_TOL, s_bot - JOIN_TOL],
                        [s_bbox[2] + JOIN_TOL, s_bbox[3] + JOIN_TOL, s_top + JOIN_TOL],
                    ),
                    idx,
                )
            })
            .collect();
        let slab_tree = RStarTree::bulk_load(slab_boxes);
        for (_, col_id) in col_ids.iter() {
            let Some(col) = cx.get(*col_id) else { continue };
            let (Some(x), Some(y)) = (num(cx, &col, "x"), num(cx, &col, "y")) else { continue };
            let (Some(sb), Some(sh)) = (num(cx, &col, "section_b"), num(cx, &col, "section_h")) else { continue };
            if sb <= 0.0 || sh <= 0.0 {
                continue;
            }
            let (Some(zb), Some(zt)) = (elevation(cx, &col, "base"), elevation(cx, &col, "top")) else { continue };
            let (z_lo, z_hi) = (zb.min(zt), zb.max(zt));
            let (hb, hh) = (sb * 0.5, sh * 0.5);
            let cbox = [x - hb, y - hh, x + hb, y + hh];
            let q_lo = SpatialAabb::new([cbox[0], cbox[1], z_lo - JOIN_TOL], [cbox[2], cbox[3], z_lo + JOIN_TOL]);
            let q_hi = SpatialAabb::new([cbox[0], cbox[1], z_hi - JOIN_TOL], [cbox[2], cbox[3], z_hi + JOIN_TOL]);
            let mut hits = slab_tree.query_intersects(&q_lo);
            hits.extend(slab_tree.query_intersects(&q_hi));
            if hits.is_empty() {
                continue;
            }
            hits.sort_unstable();
            hits.dedup();
            let cpoly = [
                [cbox[0], cbox[1]],
                [cbox[2], cbox[1]],
                [cbox[2], cbox[3]],
                [cbox[0], cbox[3]],
            ];
            for &&idx in &hits {
                let (sid, s_bot, s_top, s_bbox, ref s_outers) = slab_records[idx];
                let z_lo_hits = z_lo >= s_bot - JOIN_TOL && z_lo <= s_top + JOIN_TOL;
                let z_hi_hits = z_hi >= s_bot - JOIN_TOL && z_hi <= s_top + JOIN_TOL;
                if !(z_lo_hits || z_hi_hits) {
                    continue;
                }
                if !poly2d::bbox_overlaps(cbox, s_bbox, -JOIN_TOL) {
                    continue;
                }
                if regions_overlap_poly(s_outers, &cpoly) {
                    edges.push(HostInterfaceEdge::symmetric(*col_id, sid, InterfaceKind::ColumnSlabJoin));
                }
            }
        }
    }

    // 2c. Stair-hosted Railing flush contacts against Slabs penetrated by that stair or its flights/landings.
    let stair_railings: Vec<(EntityId, EntityId)> = db
        .get::<KindList>(&"Railing".to_string())
        .iter()
        .filter_map(|(_, rail_id)| {
            let rail = cx.get(*rail_id)?;
            match rail.props.get("stair") {
                Some(Value::Ref(stair_id)) => Some((*rail_id, *stair_id)),
                _ => None,
            }
        })
        .collect();
    if !stair_railings.is_empty() {
        let mut stair_slab_pens: HashMap<EntityId, BTreeSet<EntityId>> = HashMap::new();
        let slab_id_set: BTreeSet<EntityId> = slab_records.iter().map(|r| r.0).collect();
        for edge in &edges {
            if edge.kind != InterfaceKind::Penetration || !slab_id_set.contains(&edge.target) {
                continue;
            }
            let Some(pen) = cx.get(edge.source) else { continue };
            match pen.kind.as_str() {
                "Stair" => {
                    stair_slab_pens.entry(pen.id).or_default().insert(edge.target);
                }
                "StairFlight" | "StairLanding" => {
                    if let Some(Value::Ref(stair_id)) = pen.props.get("stair") {
                        stair_slab_pens.entry(*stair_id).or_default().insert(edge.target);
                    }
                }
                _ => {}
            }
        }
        for (rail_id, stair_id) in stair_railings {
            if let Some(sids) = stair_slab_pens.get(&stair_id) {
                for &sid in sids {
                    edges.push(HostInterfaceEdge::directed(rail_id, sid, InterfaceKind::FlushContact));
                }
            }
        }
    }

    // 3. RoofPlanes & standalone Roofs: auto-voids from PenetratorIndex.
    for (_, rpid) in db.get::<KindList>(&"RoofPlane".to_string()).iter() {
        if let Some(rp) = db.get::<RoofPlaneRawFootprint>(rpid).as_ref() {
            let voids = auto_voids_for_roof_plane(&pen_index, rp);
            if !voids.is_empty() {
                for v in &voids {
                    edges.push(HostInterfaceEdge::directed(v.penetrator, *rpid, InterfaceKind::Penetration));
                    edges.push(HostInterfaceEdge::directed(v.penetrator, rp.roof_id, InterfaceKind::Penetration));
                }
                auto_voids.insert(*rpid, voids);
            }
        }
    }
    for (_, rid) in db.get::<KindList>(&"Roof".to_string()).iter() {
        if let Some(rp) = db.get::<RoofPlaneRawFootprint>(rid).as_ref() {
            if rp.is_standalone {
                let voids = auto_voids_for_roof_plane(&pen_index, rp);
                if !voids.is_empty() {
                    for v in &voids {
                        edges.push(HostInterfaceEdge::directed(v.penetrator, *rid, InterfaceKind::Penetration));
                    }
                    auto_voids.insert(*rid, voids);
                }
            }
        }
    }

    // 4. Flush Chimney–Wall contacts (touching within 2 mm, NOT deeply piercing).
    for (_, cid) in db.get::<KindList>(&"Chimney".to_string()).iter() {
        let ch_arc = db.get::<ChimneyFootprint>(cid);
        let Some(ch) = ch_arc.as_ref() else { continue };
        let q = SpatialAabb::new(
            [ch.bbox[0] - 0.01, ch.bbox[1] - 0.01, ch.z_bottom],
            [ch.bbox[2] + 0.01, ch.bbox[3] + 0.01, ch.z_top],
        );
        for &wi in wall_tree.query_intersects(&q) {
            let w = &wall_inputs[wi];
            if is_flush_chimney_wall(ch, w) {
                edges.push(HostInterfaceEdge::directed(ch.id, w.id, InterfaceKind::FlushContact));
            }
        }
    }

    // 5. Vertical MEP risers penetrating Walls.
    for p in &pen_index.entries {
        if p.kind != "Segment" {
            continue;
        }
        let q = SpatialAabb::new([p.bbox[0], p.bbox[1], p.z_bottom], [p.bbox[2], p.bbox[3], p.z_top]);
        for &wi in wall_tree.query_intersects(&q) {
            let w = &wall_inputs[wi];
            if z_overlaps(p.z_bottom, p.z_top, w.z0, w.z0 + w.h)
                && polygons_overlap_interior(&p.polygon, &wall_world_polygon(w))
            {
                edges.push(HostInterfaceEdge::directed(p.id, w.id, InterfaceKind::Penetration));
            }
        }
    }

    // 6. Embedded Foundation / below-grade Wall contacts against Site earth volume.
    let fnd_ids = db.get::<KindList>(&"Foundation".to_string());
    let fnds: Vec<Arc<FoundationFootprintData>> = fnd_ids
        .iter()
        .filter_map(|(_, fid)| db.get::<FoundationFootprint>(fid).as_ref().clone())
        .collect();
    // 6a. Joined strip Foundations: if two strip foundations host walls sharing a WallJoin,
    //     their corner/T-junction overlap is intentional rather than a hard clash.
    let mut strip_by_wall: HashMap<EntityId, Vec<EntityId>> = HashMap::new();
    for f in &fnds {
        if let Some(fe) = cx.get(f.id) {
            if matches!(fe.props.get("kind"), Some(Value::Text(k)) if k == "strip") {
                strip_by_wall.entry(f.host).or_default().push(f.id);
            }
        }
    }
    let wall_joins: Vec<(EntityId, EntityId)> = edges
        .iter()
        .filter(|e| e.kind == InterfaceKind::WallJoin)
        .map(|e| (e.a, e.b))
        .collect();
    for (wa, wb) in wall_joins {
        if let (Some(fa_list), Some(fb_list)) = (strip_by_wall.get(&wa), strip_by_wall.get(&wb)) {
            for &fa in fa_list {
                for &fb in fb_list {
                    if fa != fb {
                        edges.push(HostInterfaceEdge::symmetric(fa, fb, InterfaceKind::FoundationJoin));
                    }
                }
            }
        }
    }
    for (_, site_id) in db.get::<KindList>(&"Site".to_string()).iter() {
        let site_arc = db.get::<SiteTerrainSurface>(site_id);
        let Some(site) = site_arc.as_ref() else { continue };
        if site.earth_depth <= 1e-6 {
            continue;
        }
        let sbox = SpatialAabb::new(
            [site.bbox[0], site.bbox[1], site.z_bottom],
            [site.bbox[2], site.bbox[3], site.z_max],
        );
        for f in &fnds {
            let fbox = SpatialAabb::new([f.bbox[0], f.bbox[1], f.z_bottom], [f.bbox[2], f.bbox[3], f.z_top]);
            if sbox.intersects(&fbox) {
                edges.push(HostInterfaceEdge::directed(f.id, site.id, InterfaceKind::SiteEarthContact));
            }
        }
        for &wi in wall_tree.query_intersects(&sbox) {
            let w = &wall_inputs[wi];
            if w.z0 < site.z_max - JOIN_TOL {
                edges.push(HostInterfaceEdge::directed(w.id, site.id, InterfaceKind::SiteEarthContact));
            }
        }
    }

    // 7. Shared-Port MEP Segment pairs (legitimate tee/elbow joint volumes).
    let mut by_port: HashMap<EntityId, Vec<EntityId>> = HashMap::new();
    for (_, seg_id) in db.get::<KindList>(&"Segment".to_string()).iter() {
        let Some(e) = cx.get(*seg_id) else { continue };
        let from = match e.props.get("from") {
            Some(Value::Ref(p)) => Some(*p),
            _ => None,
        };
        let to = match e.props.get("to") {
            Some(Value::Ref(p)) => Some(*p),
            _ => None,
        };
        if let Some(p) = from {
            by_port.entry(p).or_default().push(*seg_id);
        }
        if let Some(p) = to.filter(|p| Some(*p) != from) {
            by_port.entry(p).or_default().push(*seg_id);
        }
    }
    for segs in by_port.into_values() {
        for i in 0..segs.len() {
            for j in (i + 1)..segs.len() {
                if segs[i] != segs[j] {
                    edges.push(HostInterfaceEdge::symmetric(segs[i], segs[j], InterfaceKind::SharedPort));
                }
            }
        }
    }

    edges.sort();
    edges.dedup();
    let excluded_pairs: BTreeSet<(EntityId, EntityId)> = edges.iter().map(|e| (e.a, e.b)).collect();
    let mut penetrations: Vec<(EntityId, EntityId)> = edges
        .iter()
        .filter(|e| e.kind == InterfaceKind::Penetration)
        .map(|e| (e.source, e.target))
        .collect();
    penetrations.sort_unstable();
    penetrations.dedup();

    HostInterfaceGraph { edges, excluded_pairs, auto_voids, penetrations }
}
