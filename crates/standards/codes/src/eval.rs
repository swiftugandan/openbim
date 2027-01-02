//! Rule evaluation: what each check measures and when a measurement is a violation.
//!
//! For each rule of a pack, in pack order, and for each live entity of the rule's `applies_to` kind
//! in name order (`EngineContext::entities`), that satisfies the rule's `where`:
//!
//! 1. The check *measures* the entity. A quantity that cannot be measured (a missing, non-finite or
//!    ill-typed prop, a Ref that does not lead to the right kind, a Space that lies in no room, a
//!    room with no door, no level or slab above) is no measurement and no violation, and a
//!    non-finite result is none either.
//! 2. The measurement is compared with the limit. Every comparison is strict and exact, with no
//!    tolerance: `measured < limit` for `min_width`, `min_area`, `min_clear_height`, `riser_min` and
//!    `tread_min`; `measured > limit` for `riser_max`, `u_value_max`, `slope_max` and
//!    `egress_distance_max`; for `blondel`, `measured < lo` or `measured > hi`, the reported limit
//!    being the bound crossed.
//!
//! All props are *effective* props (spec/catalogs.md): where an entity has a `product` Ref, a prop
//! it lacks itself is the product's, and its own value always wins. `where` compares the JSON
//! encoding of that prop (`EngineContext::value_json`, Refs as `{"ref": "<name>"}`) with the pack's
//! value: numbers by value (`1` equals `1.0`), arrays element by element, objects as key sets; a
//! missing prop or a different JSON type does not match.
//!
//! Rooms are those of the `arch` trade ([`crate::rooms`]). A Space's room is the room on the
//! Space's `level` that contains its `x y` (the smallest if rooms are nested), and is computed once
//! per run, only if a rule needs it.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use bim_arch::rooms::{area as poly_area, centroid as poly_centroid, contains};
use bim_doc::{Document, Entity, EntityId, Value};
use bim_mep::{solve_best_effort, MepSolution, Method};
use bim_plugin::{EngineContext, TradeEngine, Violation};
use serde_json::Value as Json;

use crate::geom;
use crate::pack::{Check, Limit, Pack, Rule};
use crate::rooms::{self, Room, RoomLayout};

/// Every violation of `pack` in the document of `ctx`: by rule in pack order, within a rule by
/// entity name (byte-wise).
pub(crate) fn run(pack: &Pack, ctx: &EngineContext<'_>) -> Vec<Violation> {
    let mut run = Run {
        ctx,
        doc: ctx.document(),
        ents: ctx.entities(),
        levels: Vec::new(),
        layout: OnceCell::new(),
        struct_utils: OnceCell::new(),
        mep_data: OnceCell::new(),
        mep_graph: OnceCell::new(),
        nav_egress: OnceCell::new(),
        carbon_kgco2e_per_m2: OnceCell::new(),
        energy_heating_kwh_m2: OnceCell::new(),
    };
    let levels: Vec<(EntityId, f64)> =
        run.ents.iter().filter(|(_, e)| e.kind == "Level").filter_map(|(_, e)| Some((e.id, run.num(e, "elevation")?))).collect();
    run.levels = levels;

    let mut out = Vec::new();
    for rule in &pack.rules {
        for &(ref name, entity) in &run.ents {
            if entity.kind != rule.applies_to || !run.matches(entity, &rule.where_) {
                continue;
            }
            let Some(measured) = run.measure(rule.check, rule.limit, name, entity).filter(|m| m.is_finite()) else {
                continue;
            };
            if let Some((bound, below)) = breach(rule.check, rule.limit, measured) {
                out.push(violation(rule, name, measured, bound, below));
            }
        }
    }
    out
}

/// The bound that `measured` crosses, and whether it falls below it, if it breaks `limit`.
fn breach(check: Check, limit: Limit, measured: f64) -> Option<(f64, bool)> {
    match (check, limit) {
        (Check::Blondel, Limit::Range(lo, hi)) => {
            if measured < lo {
                Some((lo, true))
            } else if measured > hi {
                Some((hi, false))
            } else {
                None
            }
        }
        (
            Check::MinWidth
            | Check::MinArea
            | Check::MinClearHeight
            | Check::RiserMin
            | Check::TreadMin
            | Check::StairWidthMin
            | Check::HeadroomMin
            | Check::GuardHeightMin
            | Check::EgressClearAreaMin
            | Check::DaylightRatioMin
            | Check::TurningCircleMin
            | Check::FireCompartmentIntegrity
            | Check::MepPressureMin,
            Limit::Value(x),
        ) => (measured < x).then_some((x, true)),
        (Check::DrainageSlopeMin, Limit::Value(x)) => (measured + 1e-12 < x).then_some((x, true)),
        (
            Check::RiserMax
            | Check::EgressSillMax
            | Check::UValueMax
            | Check::OpeningUValueMax
            | Check::RoofUValueMax
            | Check::SlopeMax
            | Check::EgressDistanceMax
            | Check::NavigableEgressMax
            | Check::UtilizationMax
            | Check::PunchingShearMax
            | Check::WallBearingMax
            | Check::FoundationBearingMax
            | Check::MepDisconnectedPort
            | Check::MepContinuityMax
            | Check::MepVelocityMax
            | Check::CircuitVoltageDropMax
            | Check::EmbodiedCarbonMax
            | Check::HeatingDemandMax,
            Limit::Value(x),
        ) => (measured > x).then_some((x, false)),
        _ => None, // a limit of the wrong shape for its check: Pack::parse never makes one
    }
}

fn violation(rule: &Rule, entity: &str, measured: f64, bound: f64, below: bool) -> Violation {
    let message = format!(
        "{} {entity}: {} {measured} {} limit {bound}",
        rule.applies_to,
        rule.check.name(),
        if below { "<" } else { ">" }
    );
    Violation { rule: rule.id.clone(), entity: entity.to_string(), message, measured, limit: bound }
}

/// JSON equality for `where`: numbers by value (so `1` equals `1.0`), arrays element by element,
/// objects as key sets with equal values, everything else by value; different types differ.
pub(crate) fn json_eq(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Null, Json::Null) => true,
        (Json::Bool(x), Json::Bool(y)) => x == y,
        (Json::Number(x), Json::Number(y)) => x.as_f64().zip(y.as_f64()).is_some_and(|(x, y)| x == y),
        (Json::String(x), Json::String(y)) => x == y,
        (Json::Array(x), Json::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| json_eq(p, q)),
        (Json::Object(x), Json::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(key, p)| y.get(key).is_some_and(|q| json_eq(p, q)))
        }
        _ => false,
    }
}

#[derive(Default)]
struct StructUtils {
    members_and_lintels: HashMap<String, f64>,
    walls: HashMap<String, f64>,
    foundations: HashMap<String, f64>,
    punching_slabs: HashMap<String, f64>,
    punching_columns: HashMap<String, f64>,
}

struct MepGraph {
    connected_ports: HashSet<EntityId>,
    circuit_ports: HashSet<EntityId>,
}

struct NavEgress {
    /// Per room index in `layout().rooms`, the max over its boundary vertices of the shortest
    /// navigable path to any ground-level exterior exit door (`None` if unreachable).
    by_room: Vec<Option<f64>>,
}

struct Run<'c, 'a> {
    ctx: &'c EngineContext<'a>,
    doc: &'a Document,
    /// Every live entity with its name, sorted by name.
    ents: Vec<(String, &'a Entity)>,
    /// Every Level with a finite elevation.
    levels: Vec<(EntityId, f64)>,
    layout: OnceCell<RoomLayout>,
    struct_utils: OnceCell<StructUtils>,
    mep_data: OnceCell<MepSolution>,
    mep_graph: OnceCell<MepGraph>,
    nav_egress: OnceCell<NavEgress>,
    carbon_kgco2e_per_m2: OnceCell<Option<f64>>,
    energy_heating_kwh_m2: OnceCell<Option<f64>>,
}

impl<'a> Run<'_, 'a> {
    // ---------------------------------------------------------------- effective props

    /// `key` of `e`, else of its `product` (spec/catalogs.md "Effective props").
    fn prop(&self, e: &'a Entity, key: &str) -> Option<&'a Value> {
        e.props.get(key).or_else(|| match e.props.get("product") {
            Some(Value::Ref(p)) if *p != e.id => self.doc.get(*p).and_then(|p| p.props.get(key)),
            _ => None,
        })
    }

    /// A finite number prop.
    fn num(&self, e: &'a Entity, key: &str) -> Option<f64> {
        match self.prop(e, key) {
            Some(Value::Num(x)) if x.is_finite() => Some(*x),
            _ => None,
        }
    }

    /// A list prop of finite numbers.
    fn num_list(&self, e: &'a Entity, key: &str) -> Option<Vec<f64>> {
        let Some(Value::List(items)) = self.prop(e, key) else { return None };
        items
            .iter()
            .map(|v| match v {
                Value::Num(x) if x.is_finite() => Some(*x),
                _ => None,
            })
            .collect()
    }

    /// The finite `conductivity` of each `Material` a WallType's `layer_material` references
    /// (`List[Ref Material]`); `None` if the list is absent or any entry is not a live Material
    /// with a finite `conductivity`.
    fn layer_conductivities(&self, wall_type: &'a Entity) -> Option<Vec<f64>> {
        let Some(Value::List(items)) = self.prop(wall_type, "layer_material") else { return None };
        items
            .iter()
            .map(|v| match v {
                Value::Ref(id) => self.doc.get(*id).filter(|m| m.kind == "Material").and_then(|m| self.num(m, "conductivity")),
                _ => None,
            })
            .collect()
    }

    /// The live entity of `kind` that the Ref prop `key` leads to.
    fn target(&self, e: &'a Entity, key: &str, kind: &str) -> Option<&'a Entity> {
        match self.prop(e, key) {
            Some(Value::Ref(id)) => self.doc.get(*id).filter(|t| t.kind == kind),
            _ => None,
        }
    }

    /// The elevation of the Level that the Ref prop `key` leads to.
    fn level_elevation(&self, e: &'a Entity, key: &str) -> Option<f64> {
        self.num(self.target(e, key, "Level")?, "elevation")
    }

    /// A polygon prop (`x0, y0, x1, y1, …`): at least three finite points.
    fn polygon(&self, e: &'a Entity, key: &str) -> Option<Vec<[f64; 2]>> {
        let flat = self.num_list(e, key)?;
        (flat.len() >= 6 && flat.len() % 2 == 0).then(|| flat.chunks(2).map(|c| [c[0], c[1]]).collect())
    }

    /// Whether every `where` entry equals the entity's (effective) prop.
    fn matches(&self, e: &'a Entity, filter: &[(String, Json)]) -> bool {
        filter.iter().all(|(key, want)| self.prop(e, key).is_some_and(|v| json_eq(&self.ctx.value_json(v), want)))
    }

    // ---------------------------------------------------------------- rooms

    fn layout(&self) -> &RoomLayout {
        self.layout.get_or_init(|| rooms::layout(self.ctx, &self.ents))
    }

    fn rooms(&self) -> &[Room] {
        &self.layout().rooms
    }

    /// Whether `wall` is an internal partition (bounds valid rooms on both sides of every
    /// room-bounding edge; standalone walls and partly external walls return `false`).
    fn is_internal_partition(&self, wall: &'a Entity) -> bool {
        self.layout().internal_walls.contains(&wall.id)
    }

    /// The room a Space labels.
    fn room_of(&self, space: &'a Entity) -> Option<&Room> {
        let level = self.target(space, "level", "Level")?.id;
        let at = [self.num(space, "x")?, self.num(space, "y")?];
        rooms::room_at(self.rooms(), level, at)
    }

    // ---------------------------------------------------------------- checks

    fn measure(&self, check: Check, limit: Limit, name: &str, e: &'a Entity) -> Option<f64> {
        match check {
            // Opening: its `width`. Space: the shorter side of the minimum-area bounding rectangle
            // of its room polygon (the rectangle of a hull edge direction of least area).
            Check::MinWidth => match e.kind.as_str() {
                "Opening" => self.num(e, "width"),
                "Space" => geom::min_rect_short_side(&self.room_of(e)?.boundary),
                _ => None,
            },
            // The net floor area of the room polygon (after SlabOpening subtraction).
            Check::MinArea => Some(self.room_net_area(self.room_of(e)?)),
            Check::MinClearHeight => self.clear_height(e),
            Check::RiserMax => self.riser_for(e, true),
            Check::RiserMin => self.riser_for(e, false),
            Check::TreadMin => self.tread_min(e),
            Check::StairWidthMin => self.stair_width_min(e),
            Check::HeadroomMin => self.headroom_min(e),
            Check::GuardHeightMin => self.guard_height(e),
            // 2 · riser + tread, in that order of operations.
            Check::Blondel => self.blondel(e, limit),
            Check::EgressClearAreaMin => self.egress_clear_area(e),
            Check::EgressSillMax => self.egress_sill(e),
            Check::DaylightRatioMin => self.daylight_ratio(e),
            // Internal partition walls (rooms on both sides) are excluded from envelope U-value
            // checks; standalone walls with no adjacent rooms and exterior walls are still checked.
            Check::UValueMax => {
                let u = self.u_value(e)?;
                (!self.is_internal_partition(e)).then_some(u)
            }
            Check::OpeningUValueMax => self.num(e, "u_value"),
            Check::RoofUValueMax => self.roof_u_value(e),
            Check::SlopeMax => self.slope(e),
            Check::EgressDistanceMax => self.egress(e),
            Check::NavigableEgressMax => self.navigable_egress(e),
            Check::TurningCircleMin => self.turning_circle(e),
            Check::FireCompartmentIntegrity => self.fire_compartment_integrity(e),
            Check::UtilizationMax => self.struct_utils().members_and_lintels.get(name).copied(),
            Check::PunchingShearMax => match e.kind.as_str() {
                "Slab" => self.struct_utils().punching_slabs.get(name).copied(),
                "Column" => self.struct_utils().punching_columns.get(name).copied(),
                _ => None,
            },
            Check::WallBearingMax => self.struct_utils().walls.get(name).copied(),
            Check::FoundationBearingMax => self.struct_utils().foundations.get(name).copied(),
            Check::MepDisconnectedPort => self.mep_disconnected_port(e),
            Check::MepContinuityMax => self.mep_continuity_max(name, e),
            Check::MepVelocityMax => self.mep_velocity_max(name),
            Check::MepPressureMin => self.mep_pressure_min(name, e),
            Check::DrainageSlopeMin => self.drainage_slope(e),
            Check::CircuitVoltageDropMax => self.circuit_voltage_drop_max(name),
            Check::EmbodiedCarbonMax => self.embodied_carbon_per_m2(),
            Check::HeatingDemandMax => self.heating_demand_kwh_m2(),
        }
    }

    /// True if `pt` falls inside any manual `SlabOpening` hosted by `slab_id` OR any
    /// `HostInterfaceGraph` auto-void polygon carved out of `slab_id`.
    fn slab_void_contains(&self, slab_id: EntityId, pt: [f64; 2]) -> bool {
        let in_manual = self.ents.iter().any(|&(_, op)| {
            op.kind == "SlabOpening"
                && self.target(op, "host", "Slab").is_some_and(|h| h.id == slab_id)
                && self.polygon(op, "boundary").is_some_and(|b| contains(&b, pt))
        });
        if in_manual {
            return true;
        }
        self.ctx
            .model()
            .host_interface_graph
            .auto_voids_for(slab_id)
            .iter()
            .any(|v| contains(&v.polygon, pt))
    }

    /// Returns all manual `SlabOpening` boundaries hosted by `slab_id` plus any
    /// `HostInterfaceGraph` auto-void polygons whose centroid is not already covered
    /// by a manual `SlabOpening` (preventing double-subtraction).
    fn slab_void_polygons(&self, slab_id: EntityId) -> Vec<Vec<[f64; 2]>> {
        let mut polys: Vec<Vec<[f64; 2]>> = Vec::new();
        for &(_, op) in &self.ents {
            if op.kind == "SlabOpening"
                && self.target(op, "host", "Slab").is_some_and(|h| h.id == slab_id)
            {
                if let Some(poly) = self.polygon(op, "boundary") {
                    polys.push(poly);
                }
            }
        }
        let manual_count = polys.len();
        for v in self.ctx.model().host_interface_graph.auto_voids_for(slab_id) {
            let c = poly_centroid(&v.polygon);
            let covered_by_manual = polys[..manual_count].iter().any(|mp| contains(mp, c));
            if !covered_by_manual {
                polys.push(v.polygon.clone());
            }
        }
        polys
    }

    /// Net room floor area after subtracting manual `SlabOpening` and `HostInterfaceGraph`
    /// auto-void polygons on the room's own level whose centroid lies inside the room.
    fn room_net_area(&self, room: &Room) -> f64 {
        let mut void_area = 0.0;
        for &(_, slab) in &self.ents {
            if slab.kind != "Slab" {
                continue;
            }
            let Some(slab_level) = self.target(slab, "level", "Level") else { continue };
            if slab_level.id != room.level {
                continue;
            }
            for poly in self.slab_void_polygons(slab.id) {
                let a = poly_area(&poly).abs();
                if a > 0.0 && a.is_finite() && contains(&room.boundary, poly_centroid(&poly)) {
                    void_area += a;
                }
            }
        }
        (room.area - void_area).max(0.0)
    }

    /// All `StairFlight` entities referencing `stair`.
    fn flights_of(&self, stair: &'a Entity) -> Vec<&'a Entity> {
        self.ents
            .iter()
            .filter(|(_, e)| e.kind == "StairFlight")
            .filter(|(_, e)| self.target(e, "stair", "Stair").is_some_and(|s| s.id == stair.id))
            .map(|&(_, e)| e)
            .collect()
    }

    /// Riser height of a single `StairFlight`.
    fn flight_riser(&self, flight: &'a Entity) -> Option<f64> {
        if let Some(rh) = self.num(flight, "riser_height").filter(|n| *n > 0.0) {
            return Some(rh);
        }
        let stair = self.target(flight, "stair", "Stair")?;
        let (top, base) = (self.level_elevation(stair, "top")?, self.level_elevation(stair, "base")?);
        let total: f64 = self
            .flights_of(stair)
            .iter()
            .filter_map(|f| self.num(f, "riser_count").filter(|n| *n > 0.0))
            .sum();
        if !(total > 0.0) {
            return None;
        }
        Some((top - base) / total)
    }

    /// Stair or StairFlight riser height. For a `Stair` with flights, returns max (when `want_max`)
    /// or min (when `!want_max`) across its flights.
    fn riser_for(&self, e: &'a Entity, want_max: bool) -> Option<f64> {
        if e.kind == "StairFlight" {
            return self.flight_riser(e);
        }
        if let Some(count) = self.num(e, "riser_count").filter(|n| *n > 0.0) {
            let (top, base) = (self.level_elevation(e, "top")?, self.level_elevation(e, "base")?);
            return Some((top - base) / count);
        }
        let iter = self.flights_of(e).into_iter().filter_map(|f| self.flight_riser(f));
        if want_max {
            iter.max_by(f64::total_cmp)
        } else {
            iter.min_by(f64::total_cmp)
        }
    }

    /// Stair or StairFlight minimum tread depth.
    fn tread_min(&self, e: &'a Entity) -> Option<f64> {
        if let Some(t) = self.num(e, "tread") {
            return Some(t);
        }
        if e.kind == "Stair" {
            return self.flights_of(e).into_iter().filter_map(|f| self.num(f, "tread")).min_by(f64::total_cmp);
        }
        None
    }

    /// Stair or StairFlight minimum clear width.
    fn stair_width_min(&self, e: &'a Entity) -> Option<f64> {
        if let Some(w) = self.num(e, "width") {
            return Some(w);
        }
        if e.kind == "Stair" {
            return self.flights_of(e).into_iter().filter_map(|f| self.num(f, "width")).min_by(f64::total_cmp);
        }
        None
    }

    /// Stair or StairFlight Blondel value `2·riser + tread`. For a `Stair` with multiple flights,
    /// picks the flight value furthest outside `[lo, hi]` (or the first flight if all are inside).
    fn blondel(&self, e: &'a Entity, limit: Limit) -> Option<f64> {
        if e.kind == "StairFlight" {
            return Some(2.0 * self.flight_riser(e)? + self.num(e, "tread")?);
        }
        if let (Some(r), Some(t)) = (
            self.num(e, "riser_count")
                .filter(|n| *n > 0.0)
                .and_then(|c| Some((self.level_elevation(e, "top")? - self.level_elevation(e, "base")?) / c)),
            self.num(e, "tread"),
        ) {
            return Some(2.0 * r + t);
        }
        let (lo, hi) = match limit {
            Limit::Range(lo, hi) => (lo, hi),
            Limit::Value(v) => (v, v),
        };
        let excess = |v: f64| if v < lo { lo - v } else if v > hi { v - hi } else { 0.0 };
        self.flights_of(e)
            .into_iter()
            .filter_map(|f| Some(2.0 * self.flight_riser(f)? + self.num(f, "tread")?))
            .max_by(|a, b| excess(*a).total_cmp(&excess(*b)))
    }

    /// Minimum vertical headroom above the pitch line of every tread nosing of a `StairFlight` (or
    /// across all flights of a `Stair`) to any overlying `Slab` (minus `SlabOpening`s), `Beam`, or
    /// `RoofPlane`. Returns `None` if no overlying obstruction exists above the stair.
    fn headroom_min(&self, e: &'a Entity) -> Option<f64> {
        if e.kind == "StairFlight" {
            return self.flight_headroom(e);
        }
        let flights = self.flights_of(e);
        if !flights.is_empty() {
            return flights.into_iter().filter_map(|f| self.flight_headroom(f)).min_by(f64::total_cmp);
        }
        self.flight_headroom(e)
    }

    fn flight_headroom(&self, flight: &'a Entity) -> Option<f64> {
        let riser = self.flight_riser(flight).or_else(|| {
            let count = self.num(flight, "riser_count").filter(|n| *n > 0.0)?;
            Some((self.level_elevation(flight, "top")? - self.level_elevation(flight, "base")?) / count)
        })?;
        let riser_count = self.num(flight, "riser_count").filter(|n| (1.0..=10_000.0).contains(n))?.round() as usize;
        let tread = self.num(flight, "tread").filter(|t| *t > 0.0)?;
        let width = self.num(flight, "width").filter(|w| *w > 0.0).unwrap_or(0.0);
        let x0 = self.num(flight, "x")?;
        let y0 = self.num(flight, "y")?;
        let angle = self.num(flight, "angle").unwrap_or(0.0);
        let z0 = self.num(flight, "z").or_else(|| {
            if flight.kind == "StairFlight" {
                let stair = self.target(flight, "stair", "Stair")?;
                self.level_elevation(stair, "base")
            } else {
                self.level_elevation(flight, "base")
            }
        })?;

        let (ca, sa) = (angle.cos(), angle.sin());
        let (px_dir, py_dir) = (-sa, ca);
        let half_w = (width * 0.5 - 1e-3).max(0.0);
        let lat_offsets: &[f64] = if half_w > 0.0 { &[-half_w, 0.0, half_w] } else { &[0.0] };

        let mut min_clear: Option<f64> = None;
        let mut consider = |c: f64| {
            if c.is_finite() {
                min_clear = Some(match min_clear {
                    Some(prev) => prev.min(c),
                    None => c,
                });
            }
        };

        let total_s = riser_count as f64 * tread;
        let eps_s = (1e-3_f64).min(total_s * 0.5);
        for step in 0..=riser_count {
            let s = (step as f64 * tread).clamp(eps_s, (total_s - eps_s).max(eps_s));
            let z_pitch = z0 + step as f64 * riser;
            for &lat in lat_offsets {
                let pt = [x0 + s * ca + lat * px_dir, y0 + s * sa + lat * py_dir];
                if let Some(ceiling_z) = self.lowest_obstruction_above(pt, z0) {
                    consider(ceiling_z - z_pitch);
                }
            }
        }
        min_clear
    }

    /// Lowest underside elevation of any `Slab` (minus `SlabOpening`), `Beam`, or `RoofPlane`
    /// covering plan point `pt` whose top is strictly above `z_floor`.
    fn lowest_obstruction_above(&self, pt: [f64; 2], z_floor: f64) -> Option<f64> {
        let mut lowest: Option<f64> = None;
        let mut consider = |z: f64| {
            if z.is_finite() {
                lowest = Some(match lowest {
                    Some(prev) => prev.min(z),
                    None => z,
                });
            }
        };

        // 1. Slabs minus SlabOpenings
        for &(_, slab) in &self.ents {
            if slab.kind != "Slab" {
                continue;
            }
            let Some(z_top) = self.level_elevation(slab, "level") else { continue };
            if z_top <= z_floor + 1e-6 {
                continue;
            }
            let Some(thickness) = self.num(slab, "thickness") else { continue };
            let Some(boundary) = self.polygon(slab, "boundary") else { continue };
            if !contains(&boundary, pt) {
                continue;
            }
            if !self.slab_void_contains(slab.id, pt) {
                consider(z_top - thickness);
            }
        }

        // 2. RoofPlanes
        for &(_, rp) in &self.ents {
            if rp.kind != "RoofPlane" {
                continue;
            }
            let Some(z_under) = self.roof_plane_underside_at(rp, pt) else { continue };
            let thickness = self.num(rp, "thickness").unwrap_or(0.0);
            if z_under + thickness <= z_floor + 1e-6 {
                continue;
            }
            consider(z_under);
        }

        // 3. Beams
        for &(_, beam) in &self.ents {
            if beam.kind != "Beam" {
                continue;
            }
            let Some(z_top) = self.level_elevation(beam, "level").or_else(|| self.num(beam, "z")) else { continue };
            if z_top <= z_floor + 1e-6 {
                continue;
            }
            let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                (self.num(beam, "x1"), self.num(beam, "y1"), self.num(beam, "x2"), self.num(beam, "y2"))
            else {
                continue;
            };
            let width = self.num(beam, "width").or_else(|| self.num(beam, "b")).unwrap_or(0.2);
            let depth = self.num(beam, "depth").or_else(|| self.num(beam, "h")).unwrap_or(0.3);
            let (dx, dy) = (x2 - x1, y2 - y1);
            let l2 = dx * dx + dy * dy;
            if !(l2 > 0.0) {
                continue;
            }
            let t = ((pt[0] - x1) * dx + (pt[1] - y1) * dy) / l2;
            if !(-1e-6..=1.0 + 1e-6).contains(&t) {
                continue;
            }
            let proj = [x1 + t.clamp(0.0, 1.0) * dx, y1 + t.clamp(0.0, 1.0) * dy];
            let dist = (pt[0] - proj[0]).hypot(pt[1] - proj[1]);
            if dist <= width * 0.5 + 1e-6 {
                consider(z_top - depth);
            }
        }

        lowest
    }

    /// Underside elevation of a `RoofPlane` at plan point `pt`, if `pt` lies inside its boundary.
    fn roof_plane_underside_at(&self, rp: &'a Entity, pt: [f64; 2]) -> Option<f64> {
        let roof = self.target(rp, "roof", "Roof")?;
        let level_z = self.level_elevation(roof, "level")?;
        let boundary = self.polygon(rp, "boundary")?;
        if !contains(&boundary, pt) {
            return None;
        }
        let eave_elev = self.num(rp, "eave_elevation").unwrap_or(0.0);
        let slope = self.num(rp, "slope").unwrap_or(0.0);
        let angle = self.num(rp, "angle").unwrap_or(0.0);
        let origin = boundary[0];
        let run = (pt[0] - origin[0]) * angle.cos() + (pt[1] - origin[1]) * angle.sin();
        Some(level_z + eave_elev + slope * run)
    }

    /// Railing: effective `height` prop (defaults to 1.0 per spec/schema.md when omitted).
    fn guard_height(&self, railing: &'a Entity) -> Option<f64> {
        match self.prop(railing, "height") {
            None => Some(1.0),
            Some(Value::Num(x)) if x.is_finite() => Some(*x),
            Some(_) => None,
        }
    }

    /// Exterior windows whose host-wall interval overlaps `room`'s exterior boundary edges:
    /// `(opening, clipped_area, sill)`.
    fn exterior_windows(&self, room: &Room) -> Vec<(&'a Entity, f64, Option<f64>)> {
        let mut out = Vec::new();
        for &(_, opening) in &self.ents {
            if opening.kind != "Opening" || !matches!(self.prop(opening, "kind"), Some(Value::Text(k)) if k == "window") {
                continue;
            }
            let Some(host) = self.target(opening, "host", "Wall").filter(|h| room.walls.contains(&h.id)) else { continue };
            let (Some(offset), Some(w), Some(h)) =
                (self.num(opening, "offset"), self.num(opening, "width"), self.num(opening, "height"))
            else {
                continue;
            };
            if !(w > 0.0 && h > 0.0) {
                continue;
            }
            let clipped_w = bim_arch::rooms::clipped_opening_width(&room.wall_spans, host.id, offset, w, true);
            if clipped_w > 0.0 {
                out.push((opening, clipped_w * h, self.num(opening, "sill")));
            }
        }
        out
    }

    /// Space: max clear opening area (`width × height`) of an exterior window bounding the room.
    fn egress_clear_area(&self, space: &'a Entity) -> Option<f64> {
        let room = self.room_of(space)?;
        let max_area = self
            .exterior_windows(room)
            .into_iter()
            .map(|(_, a, _)| a)
            .max_by(f64::total_cmp)
            .unwrap_or(0.0);
        Some(max_area)
    }

    /// Space: sill height of the qualifying (largest clear area) exterior egress window above room floor.
    fn egress_sill(&self, space: &'a Entity) -> Option<f64> {
        let room = self.room_of(space)?;
        self.exterior_windows(room)
            .into_iter()
            .filter_map(|(_, a, sill)| Some((a, sill?)))
            .max_by(|x, y| x.0.total_cmp(&y.0))
            .map(|(_, sill)| sill)
    }

    /// Space: total exterior window glazing area bounding the room / net room floor area.
    fn daylight_ratio(&self, space: &'a Entity) -> Option<f64> {
        let room = self.room_of(space)?;
        let net_area = self.room_net_area(room);
        if !(net_area > 0.0) {
            return None;
        }
        let glazing: f64 = self.exterior_windows(room).into_iter().map(|(_, a, _)| a).sum();
        Some(glazing / net_area)
    }

    /// RoofPlane or Roof: effective U-value `1 / (0.10 + thickness / conductivity + 0.04)` W/m²K.
    fn roof_u_value(&self, e: &'a Entity) -> Option<f64> {
        if e.kind == "RoofPlane" {
            return self.roof_plane_u_value(e);
        }
        let planes: Vec<&'a Entity> = self
            .ents
            .iter()
            .filter(|(_, rp)| rp.kind == "RoofPlane")
            .filter(|(_, rp)| self.target(rp, "roof", "Roof").is_some_and(|r| r.id == e.id))
            .map(|&(_, rp)| rp)
            .collect();
        if !planes.is_empty() {
            return planes.into_iter().filter_map(|rp| self.roof_plane_u_value(rp)).max_by(f64::total_cmp);
        }
        let thickness = self.num(e, "thickness").filter(|t| *t >= 0.0)?;
        let mat = self.target(e, "material", "Material")?;
        let lambda = self.num(mat, "conductivity").filter(|l| *l > 0.0)?;
        Some(1.0 / (0.10 + thickness / lambda + 0.04))
    }

    fn roof_plane_u_value(&self, rp: &'a Entity) -> Option<f64> {
        let thickness = self.num(rp, "thickness").filter(|t| *t >= 0.0)?;
        let mat = self
            .target(rp, "material", "Material")
            .or_else(|| self.target(rp, "roof", "Roof").and_then(|r| self.target(r, "material", "Material")))?;
        let lambda = self.num(mat, "conductivity").filter(|l| *l > 0.0)?;
        Some(1.0 / (0.10 + thickness / lambda + 0.04))
    }

    /// Structural envelope, lintel, wall bearing, and foundation bearing utilizations from `bim-struct`.
    fn struct_utils(&self) -> &StructUtils {
        self.struct_utils.get_or_init(|| {
            let mut out = StructUtils::default();
            let has_structural = self.ents.iter().any(|(_, e)| {
                matches!(e.kind.as_str(), "Column" | "Beam" | "Chimney" | "Wall" | "Foundation")
                    || (e.kind == "Opening" && self.num(e, "height").is_some_and(|h| h > 0.0))
            });
            if !has_structural {
                return out;
            }
            let engine = bim_struct::StructEngine;
            let Ok(res) = engine.solve(self.ctx) else { return out };
            let insert_from = |key: &str, id_key: &str, dst: &mut HashMap<String, f64>| {
                if let Some(rows) = res.get(key).and_then(Json::as_array) {
                    for row in rows {
                        if let (Some(id), Some(u)) = (
                            row.get(id_key).and_then(Json::as_str),
                            row.get("utilization").and_then(Json::as_f64).filter(|x| x.is_finite()),
                        ) {
                            dst.insert(id.to_string(), u);
                        }
                    }
                }
            };
            insert_from("members", "id", &mut out.members_and_lintels);
            insert_from("lintels", "opening", &mut out.members_and_lintels);
            insert_from("walls", "id", &mut out.walls);
            insert_from("foundations", "id", &mut out.foundations);
            if let Some(rows) = res.get("punching_shear").and_then(Json::as_array) {
                for row in rows {
                    let Some(u) = row.get("utilization").and_then(Json::as_f64).filter(|x| x.is_finite()) else {
                        continue;
                    };
                    if let Some(slab_id) = row.get("slab").and_then(Json::as_str) {
                        out.punching_slabs
                            .entry(slab_id.to_string())
                            .and_modify(|prev| *prev = prev.max(u))
                            .or_insert(u);
                    }
                    if let Some(col_id) = row.get("column").and_then(Json::as_str) {
                        out.punching_columns
                            .entry(col_id.to_string())
                            .and_modify(|prev| *prev = prev.max(u))
                            .or_insert(u);
                    }
                }
            }
            out
        })
    }

    // ---------------------------------------------------------------- MEP & electrical checks

    fn mep_graph(&self) -> &MepGraph {
        self.mep_graph.get_or_init(|| {
            let mut connected_ports = HashSet::new();
            for &(_, seg) in &self.ents {
                if seg.kind != "Segment" {
                    continue;
                }
                let (Some(p_from), Some(p_to)) = (self.target(seg, "from", "Port"), self.target(seg, "to", "Port"))
                else {
                    continue;
                };
                if p_from.id == p_to.id {
                    continue;
                }
                let sys_a = self.target(p_from, "system", "MepSystem").map(|s| s.id);
                let sys_b = self.target(p_to, "system", "MepSystem").map(|s| s.id);
                if let (Some(sa), Some(sb)) = (sys_a, sys_b) {
                    if sa == sb {
                        connected_ports.insert(p_from.id);
                        connected_ports.insert(p_to.id);
                    }
                }
            }
            let mut circuit_ports = HashSet::new();
            for &(_, c) in &self.ents {
                if c.kind != "Circuit" {
                    continue;
                }
                if let Some(Value::Ref(pid)) = self.prop(c, "panel") {
                    circuit_ports.insert(*pid);
                }
                if let Some(Value::List(loads)) = self.prop(c, "loads") {
                    for v in loads {
                        if let Value::Ref(pid) = v {
                            circuit_ports.insert(*pid);
                        }
                    }
                }
            }
            MepGraph { connected_ports, circuit_ports }
        })
    }

    fn mep_data(&self) -> &MepSolution {
        self.mep_data.get_or_init(|| solve_best_effort(self.ctx, Method::Newton))
    }

    fn is_electricity_system(&self, sys: &'a Entity) -> bool {
        matches!(self.prop(sys, "medium"), Some(Value::Text(m)) if m == "electricity")
    }

    /// `Port` (skipping `MepSystem`s with `medium == "electricity"` and electrical-only `Circuit`
    /// ports): `1.0` if unconnected to any `Segment` in its `MepSystem`, else `0.0`.
    fn mep_disconnected_port(&self, port: &'a Entity) -> Option<f64> {
        let sys = self.target(port, "system", "MepSystem")?;
        if self.is_electricity_system(sys) {
            return None;
        }
        let g = self.mep_graph();
        if g.connected_ports.contains(&port.id) {
            return Some(0.0);
        }
        // Match bim-mep: ports referenced solely by electrical Circuits are not hydraulic nodes.
        if g.circuit_ports.contains(&port.id) {
            return None;
        }
        Some(1.0)
    }

    /// `MepSystem` (skipping `medium == "electricity"`): max absolute continuity residual from `bim-mep`.
    fn mep_continuity_max(&self, name: &str, sys: &'a Entity) -> Option<f64> {
        if self.is_electricity_system(sys) {
            return None;
        }
        self.mep_data().system_continuity_residuals.get(name).copied()
    }

    /// `Segment`: solved fluid/air speed `|velocity|` (m/s).
    fn mep_velocity_max(&self, name: &str) -> Option<f64> {
        self.mep_data()
            .segments
            .iter()
            .find(|s| s.id == name)
            .map(|s| s.velocity.abs())
    }

    /// `Port` (`kind: "sink"` on hydronic/air systems): solved gauge/operating pressure (Pa).
    fn mep_pressure_min(&self, name: &str, port: &'a Entity) -> Option<f64> {
        if !matches!(self.prop(port, "kind"), Some(Value::Text(k)) if k == "sink") {
            return None;
        }
        let sys = self.target(port, "system", "MepSystem")?;
        if self.is_electricity_system(sys) {
            return None;
        }
        self.mep_data()
            .ports
            .iter()
            .find(|p| p.id == name)
            .map(|p| p.pressure)
    }

    /// `Circuit`: solved `voltage_drop_pct` (%).
    fn circuit_voltage_drop_max(&self, name: &str) -> Option<f64> {
        self.mep_data()
            .circuits
            .iter()
            .find(|c| c.id == name)
            .map(|c| c.voltage_drop_pct)
    }

    /// Ramp: (top − base elevation) / `length`, the length being positive.
    fn slope(&self, ramp: &'a Entity) -> Option<f64> {
        let (top, base) = (self.level_elevation(ramp, "top")?, self.level_elevation(ramp, "base")?);
        let length = self.num(ramp, "length").filter(|l| *l > 0.0)?;
        Some((top - base) / length)
    }

    /// Wall: U = 1 / (0.13 + Σ tᵢ/λᵢ + 0.04) over the layers of its WallType (`layer_thickness`
    /// tᵢ ≥ 0, λᵢ > 0 the `conductivity` of the `Material` that `layer_material[i]` references,
    /// equally many, at least one). `bim-model` ignores the conductivities, so they are read here.
    fn u_value(&self, wall: &'a Entity) -> Option<f64> {
        let wall_type = self.target(wall, "type", "WallType")?;
        let thickness = self.num_list(wall_type, "layer_thickness")?;
        let conductivity = self.layer_conductivities(wall_type)?;
        if thickness.is_empty()
            || thickness.len() != conductivity.len()
            || thickness.iter().any(|t| !(*t >= 0.0))
            || conductivity.iter().any(|l| !(*l > 0.0))
        {
            return None;
        }
        let mut resistance = 0.0;
        for (t, lambda) in thickness.iter().zip(&conductivity) {
            resistance += t / lambda;
        }
        Some(1.0 / (0.13 + resistance + 0.04))
    }

    /// Space: floor-to-underside of the slab or roof plane above.
    fn clear_height(&self, space: &'a Entity) -> Option<f64> {
        let room = self.room_of(space)?;
        let floor = self.level_elevation(space, "level")?;
        let mut ceiling_z: Option<f64> = None;
        let mut consider = |z: f64| {
            if z.is_finite() {
                ceiling_z = Some(match ceiling_z {
                    Some(prev) => prev.min(z),
                    None => z,
                });
            }
        };
        if let Some(next) = self.levels.iter().map(|l| l.1).filter(|&z| z > floor).min_by(f64::total_cmp) {
            if let Some(thickest) = self
                .ents
                .iter()
                .filter(|(_, e)| e.kind == "Slab")
                .filter_map(|&(_, slab)| {
                    if self.level_elevation(slab, "level")? != next {
                        return None;
                    }
                    let thickness = self.num(slab, "thickness")?;
                    contains(&self.polygon(slab, "boundary")?, room.centroid).then_some(thickness)
                })
                .max_by(f64::total_cmp)
            {
                consider(next - thickest);
            }
        }
        for &(_, rp) in &self.ents {
            if rp.kind != "RoofPlane" {
                continue;
            }
            if let Some(z_under) = self.roof_plane_underside_at(rp, room.centroid) {
                if z_under > floor {
                    consider(z_under);
                }
            }
        }
        ceiling_z.map(|z| z - floor)
    }

    /// Space: the longest, over the vertices of its room polygon, of the shortest path inside the
    /// polygon to the nearest door. A door is an Opening of `kind` `door` hosted by one of the
    /// walls bounding the room; its point is the one at `offset + width / 2` along the host
    /// centreline from (x1, y1), moved to the nearest point of the room boundary.
    fn egress(&self, space: &'a Entity) -> Option<f64> {
        let room = self.room_of(space)?;
        let mut doors = Vec::new();
        for &(_, opening) in &self.ents {
            if opening.kind != "Opening" || !matches!(self.prop(opening, "kind"), Some(Value::Text(k)) if k == "door") {
                continue;
            }
            let Some(host) = self.target(opening, "host", "Wall").filter(|h| room.walls.contains(&h.id)) else { continue };
            let (Some(offset), Some(width)) = (self.num(opening, "offset"), self.num(opening, "width")) else { continue };
            let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                (self.num(host, "x1"), self.num(host, "y1"), self.num(host, "x2"), self.num(host, "y2"))
            else {
                continue;
            };
            let (dx, dy) = (x2 - x1, y2 - y1);
            let length = dx.hypot(dy);
            if !(length > 0.0) {
                continue;
            }
            let along = offset + width / 2.0;
            let midpoint = [x1 + along * (dx / length), y1 + along * (dy / length)];
            if let Some((point, _)) = geom::nearest_on_boundary(&room.boundary, midpoint) {
                doors.push(point);
            }
        }
        geom::egress_distance(&room.boundary, &doors)
    }

    // ---------------------------------------------------------------- spatial & performance checks

    fn room_index_of(&self, space: &'a Entity) -> Option<usize> {
        let level = self.target(space, "level", "Level")?.id;
        let at = [self.num(space, "x")?, self.num(space, "y")?];
        self.rooms()
            .iter()
            .enumerate()
            .filter(|(_, r)| r.level == level && contains(&r.boundary, at))
            .min_by(|a, b| a.1.area.total_cmp(&b.1.area))
            .map(|(i, _)| i)
    }

    fn level_z_of(&self, level_id: EntityId) -> Option<f64> {
        self.levels.iter().find(|(id, _)| *id == level_id).map(|(_, z)| *z)
    }

    /// Multi-room navigable shortest-path egress across doors, corridors, landings, and stairs
    /// to any ground-level exterior exit door.
    fn navigable_egress(&self, space: &'a Entity) -> Option<f64> {
        let ri = self.room_index_of(space)?;
        self.nav_egress_graph().by_room.get(ri).copied().flatten()
    }

    fn nav_egress_graph(&self) -> &NavEgress {
        self.nav_egress.get_or_init(|| {
            let rooms = self.rooms();
            let nr = rooms.len();
            if nr == 0 {
                return NavEgress { by_room: Vec::new() };
            }
            let min_z = self.levels.iter().map(|(_, z)| *z).min_by(f64::total_cmp).unwrap_or(0.0);

            // Graph portals: each portal belongs to one room and sits at a boundary point.
            struct Portal {
                point: [f64; 2],
                is_exit: bool,
            }
            let mut portals: Vec<Portal> = Vec::new();
            let mut room_portals: Vec<Vec<usize>> = vec![Vec::new(); nr];
            let mut edges: Vec<Vec<(usize, f64)>> = Vec::new();
            let add_portal = |portals: &mut Vec<Portal>, room_portals: &mut [Vec<usize>], edges: &mut Vec<Vec<(usize, f64)>>, room: usize, point: [f64; 2], is_exit: bool| -> usize {
                let idx = portals.len();
                portals.push(Portal { point, is_exit });
                room_portals[room].push(idx);
                edges.push(Vec::new());
                idx
            };

            // 1. Doors: attach each door to every room whose wall span overlaps the door midpoint.
            for &(_, opening) in &self.ents {
                if opening.kind != "Opening" || !matches!(self.prop(opening, "kind"), Some(Value::Text(k)) if k == "door") {
                    continue;
                }
                let Some(host) = self.target(opening, "host", "Wall") else { continue };
                let Some(host_lvl) = self.target(host, "level", "Level") else { continue };
                let (Some(offset), Some(width)) = (self.num(opening, "offset"), self.num(opening, "width")) else { continue };
                let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                    (self.num(host, "x1"), self.num(host, "y1"), self.num(host, "x2"), self.num(host, "y2"))
                else {
                    continue;
                };
                let (dx, dy) = (x2 - x1, y2 - y1);
                let len = dx.hypot(dy);
                if !(len > 0.0) {
                    continue;
                }
                let along = offset + width * 0.5;
                let mid = [x1 + along * (dx / len), y1 + along * (dy / len)];
                let is_ground = self.level_z_of(host_lvl.id).is_some_and(|z| (z - min_z).abs() <= 0.5);

                let mut attached: Vec<(usize, [f64; 2], bool)> = Vec::new();
                for (ri, room) in rooms.iter().enumerate() {
                    if room.level != host_lvl.id {
                        continue;
                    }
                    let matching_span = room.wall_spans.iter().find(|sp| {
                        sp.wall == host.id && along >= sp.start.min(sp.end) - 0.15 && along <= sp.start.max(sp.end) + 0.15
                    });
                    let Some(sp) = matching_span else { continue };
                    if let Some((pt, _)) = geom::nearest_on_boundary(&room.boundary, mid) {
                        attached.push((ri, pt, sp.exterior && is_ground));
                    }
                }
                if attached.is_empty() {
                    continue;
                }
                let mut p_ids = Vec::with_capacity(attached.len());
                for (ri, pt, is_exit) in attached {
                    p_ids.push(add_portal(&mut portals, &mut room_portals, &mut edges, ri, pt, is_exit));
                }
                // Connect opposite sides of interior doors.
                for i in 0..p_ids.len() {
                    for j in (i + 1)..p_ids.len() {
                        let a = p_ids[i];
                        let b = p_ids[j];
                        let d = (portals[a].point[0] - portals[b].point[0])
                            .hypot(portals[a].point[1] - portals[b].point[1]);
                        edges[a].push((b, d));
                        edges[b].push((a, d));
                    }
                }
            }

            // 2. Stairs: connect base-level room to top-level room along flight/landing travel length.
            let nearest_room_on_level = |level_id: EntityId, pt: [f64; 2]| -> Option<(usize, [f64; 2])> {
                if let Some((ri, _)) = rooms
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.level == level_id && contains(&r.boundary, pt))
                    .min_by(|a, b| a.1.area.total_cmp(&b.1.area))
                {
                    return Some((ri, pt));
                }
                rooms
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.level == level_id)
                    .filter_map(|(ri, r)| {
                        let (q, d) = geom::nearest_on_boundary(&r.boundary, pt)?;
                        Some((ri, q, d))
                    })
                    .min_by(|a, b| a.2.total_cmp(&b.2))
                    .map(|(ri, q, _)| (ri, q))
            };

            for &(_, stair) in &self.ents {
                if stair.kind != "Stair" {
                    continue;
                }
                let (Some(base_lvl), Some(top_lvl)) =
                    (self.target(stair, "base", "Level"), self.target(stair, "top", "Level"))
                else {
                    continue;
                };
                let (Some(base_z), Some(top_z)) = (self.level_z_of(base_lvl.id), self.level_z_of(top_lvl.id)) else {
                    continue;
                };
                let flights = self.flights_of(stair);
                let (start_xy, end_xy, travel_len) = if !flights.is_empty() {
                    let mut ordered: Vec<(f64, [f64; 2], [f64; 2], f64)> = Vec::new();
                    for f in flights {
                        let (Some(rc), Some(tread), Some(x), Some(y)) = (
                            self.num(f, "riser_count").filter(|&r| r > 0.0),
                            self.num(f, "tread").filter(|&t| t > 0.0),
                            self.num(f, "x"),
                            self.num(f, "y"),
                        ) else {
                            continue;
                        };
                        let rh = self.flight_riser(f).unwrap_or((top_z - base_z).abs() / rc);
                        let ang = self.num(f, "angle").unwrap_or(0.0);
                        let run = rc * tread;
                        let rise = rc * rh;
                        let fz = self.num(f, "z").unwrap_or(base_z);
                        let end = [x + run * ang.cos(), y + run * ang.sin()];
                        ordered.push((fz, [x, y], end, run.hypot(rise)));
                    }
                    if ordered.is_empty() {
                        continue;
                    }
                    ordered.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let mut total = ordered.iter().map(|o| o.3).sum::<f64>();
                    for w in ordered.windows(2) {
                        total += (w[1].1[0] - w[0].2[0]).hypot(w[1].1[1] - w[0].2[1]);
                    }
                    (ordered.first().unwrap().1, ordered.last().unwrap().2, total)
                } else {
                    let (Some(rc), Some(tread), Some(x), Some(y)) = (
                        self.num(stair, "riser_count").filter(|&r| r > 0.0),
                        self.num(stair, "tread").filter(|&t| t > 0.0),
                        self.num(stair, "x"),
                        self.num(stair, "y"),
                    ) else {
                        continue;
                    };
                    let ang = self.num(stair, "angle").unwrap_or(0.0);
                    let run = rc * tread;
                    let rise = (top_z - base_z).abs();
                    ([x, y], [x + run * ang.cos(), y + run * ang.sin()], run.hypot(rise))
                };

                if let (Some((br, bp)), Some((tr, tp))) =
                    (nearest_room_on_level(base_lvl.id, start_xy), nearest_room_on_level(top_lvl.id, end_xy))
                {
                    let pa = add_portal(&mut portals, &mut room_portals, &mut edges, br, bp, false);
                    let pb = add_portal(&mut portals, &mut room_portals, &mut edges, tr, tp, false);
                    edges[pa].push((pb, travel_len));
                    edges[pb].push((pa, travel_len));
                }
            }

            // 3. Intra-room geodesic edges between portals and from room vertices to portals.
            let mut vertex_to_portals: Vec<Vec<Vec<f64>>> = vec![Vec::new(); nr];
            for ri in 0..nr {
                if room_portals[ri].is_empty() {
                    continue;
                }
                let pts: Vec<[f64; 2]> = room_portals[ri].iter().map(|&pi| portals[pi].point).collect();
                let (p2p, v2p) = geom::portal_distances(&rooms[ri].boundary, &pts);
                for (i, &pa) in room_portals[ri].iter().enumerate() {
                    for (j, &pb) in room_portals[ri].iter().enumerate() {
                        if i != j && p2p[i][j].is_finite() {
                            edges[pa].push((pb, p2p[i][j]));
                        }
                    }
                }
                vertex_to_portals[ri] = v2p;
            }

            // 4. Multi-source Dijkstra backward from all ground-level exterior exit doors.
            let np = portals.len();
            let mut dist_to_exit = vec![f64::INFINITY; np];
            let mut done = vec![false; np];
            for (i, p) in portals.iter().enumerate() {
                if p.is_exit {
                    dist_to_exit[i] = 0.0;
                }
            }
            while let Some(u) =
                (0..np).filter(|&i| !done[i] && dist_to_exit[i].is_finite()).min_by(|&i, &j| dist_to_exit[i].total_cmp(&dist_to_exit[j]))
            {
                done[u] = true;
                for &(v, w) in &edges[u] {
                    let cand = dist_to_exit[u] + w;
                    if cand < dist_to_exit[v] {
                        dist_to_exit[v] = cand;
                    }
                }
            }

            // 5. For each room, find the farthest reachable vertex distance to an exit.
            let mut by_room = Vec::with_capacity(nr);
            for ri in 0..nr {
                if room_portals[ri].is_empty() || vertex_to_portals[ri].is_empty() {
                    by_room.push(None);
                    continue;
                }
                let mut worst: Option<f64> = None;
                for v_dists in &vertex_to_portals[ri] {
                    let best_v = room_portals[ri]
                        .iter()
                        .enumerate()
                        .filter_map(|(j, &pi)| {
                            let d = v_dists[j] + dist_to_exit[pi];
                            d.is_finite().then_some(d)
                        })
                        .min_by(f64::total_cmp);
                    if let Some(bv) = best_v {
                        worst = Some(worst.map_or(bv, |prev| prev.max(bv)));
                    }
                }
                by_room.push(worst);
            }
            NavEgress { by_room }
        })
    }

    /// Maximum inscribed unobstructed horizontal circle diameter inside the net room polygon,
    /// excluding floor-level fixed furniture footprints and `SlabOpening` voids.
    fn turning_circle(&self, space: &'a Entity) -> Option<f64> {
        let room = self.room_of(space)?;
        let (mut rmin_x, mut rmin_y) = (f64::INFINITY, f64::INFINITY);
        let (mut rmax_x, mut rmax_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for &p in &room.boundary {
            rmin_x = rmin_x.min(p[0]);
            rmin_y = rmin_y.min(p[1]);
            rmax_x = rmax_x.max(p[0]);
            rmax_y = rmax_y.max(p[1]);
        }

        let mut obstacles: Vec<Vec<[f64; 2]>> = Vec::new();
        for &(_, e) in &self.ents {
            match e.kind.as_str() {
                "Furniture" => {
                    let Some(lvl) = self.target(e, "level", "Level") else { continue };
                    if lvl.id != room.level {
                        continue;
                    }
                    // Ignore ceiling-mounted fixtures/luminaires above wheelchair head height.
                    let z_off = self.num(e, "z_offset").unwrap_or(0.0);
                    if z_off > 1.8 {
                        continue;
                    }
                    let (Some(cx), Some(cy)) = (self.num(e, "x"), self.num(e, "y")) else { continue };
                    let (w, d) = match self.num_list(e, "size") {
                        Some(sz) if sz.len() >= 2 && sz[0] > 0.0 && sz[1] > 0.0 => (sz[0], sz[1]),
                        _ => (0.6, 0.6),
                    };
                    let ang = self.num(e, "angle").unwrap_or(0.0);
                    let (ca, sa) = (ang.cos(), ang.sin());
                    let (hw, hd) = (w * 0.5, d * 0.5);
                    let poly: Vec<[f64; 2]> = [[-hw, -hd], [hw, -hd], [hw, hd], [-hw, hd]]
                        .iter()
                        .map(|&[lx, ly]| [cx + lx * ca - ly * sa, cy + lx * sa + ly * ca])
                        .collect();
                    let overlaps = poly.iter().any(|p| p[0] >= rmin_x && p[0] <= rmax_x && p[1] >= rmin_y && p[1] <= rmax_y);
                    if overlaps {
                        obstacles.push(poly);
                    }
                }
                "Slab" => {
                    let Some(slab_lvl) = self.target(e, "level", "Level") else { continue };
                    if slab_lvl.id != room.level {
                        continue;
                    }
                    for poly in self.slab_void_polygons(e.id) {
                        if contains(&room.boundary, poly_centroid(&poly)) {
                            obstacles.push(poly);
                        }
                    }
                }
                _ => {}
            }
        }
        geom::max_inscribed_circle_diameter(&room.boundary, &obstacles)
    }

    /// Parse fire-resistance minutes from text such as `"REI60"`, `"EI30"`, `"FD30"`, `"FD60S"`.
    fn parse_fire_minutes(&self, e: &'a Entity) -> Option<u32> {
        let Some(Value::Text(s)) = self.prop(e, "fire_rating") else { return None };
        let trimmed = s.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
            return None;
        }
        let start = trimmed.find(|c: char| c.is_ascii_digit())?;
        let digits: String = trimmed[start..].chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse::<u32>().ok().filter(|&m| m > 0)
    }

    fn host_fire_intact(&self, host_id: EntityId, req_mins: u32) -> bool {
        // 1. All Openings hosted by this wall must carry a fire_rating >= req_mins.
        for &(_, op) in &self.ents {
            if op.kind != "Opening" {
                continue;
            }
            if !self.target(op, "host", "Wall").is_some_and(|w| w.id == host_id) {
                continue;
            }
            match self.parse_fire_minutes(op) {
                Some(m) if m >= req_mins => {}
                _ => return false,
            }
        }
        // 2. All penetrations recorded in HostInterfaceGraph into this host must be fire-stopped >= req_mins.
        let hig = &self.ctx.model().host_interface_graph;
        for pen_id in hig.penetrations_of_host(host_id) {
            let rated_ok = self
                .doc
                .get(pen_id)
                .and_then(|pen| self.parse_fire_minutes(pen))
                .is_some_and(|m| m >= req_mins);
            if !rated_ok {
                return false;
            }
        }
        true
    }

    /// Continuity of `fire_rating` across bounding walls, slabs, doors, and unsealed penetrations
    /// recorded in `HostInterfaceGraph`. Returns `None` when no fire rating is declared (so normal
    /// unrated residential buildings are never falsely flagged), `1.0` when intact, `0.0` on breach.
    fn fire_compartment_integrity(&self, e: &'a Entity) -> Option<f64> {
        match e.kind.as_str() {
            "Wall" => {
                let req = self.parse_fire_minutes(e)?;
                Some(if self.host_fire_intact(e.id, req) { 1.0 } else { 0.0 })
            }
            "Space" => {
                let room = self.room_of(e)?;
                let mut any_rated = false;
                for &wid in &room.walls {
                    if let Some(wall) = self.doc.get(wid) {
                        if let Some(req) = self.parse_fire_minutes(wall) {
                            any_rated = true;
                            if !self.host_fire_intact(wall.id, req) {
                                return Some(0.0);
                            }
                        }
                    }
                }
                // Also inspect any rated Slab covering the room centroid on its level or next level above.
                let floor_z = self.level_elevation(e, "level");
                let next_z = floor_z.and_then(|fz| self.levels.iter().map(|l| l.1).filter(|&z| z > fz).min_by(f64::total_cmp));
                for &(_, slab) in &self.ents {
                    if slab.kind != "Slab" {
                        continue;
                    }
                    let Some(req) = self.parse_fire_minutes(slab) else { continue };
                    let Some(sz) = self.level_elevation(slab, "level") else { continue };
                    let relevant_level = floor_z.is_some_and(|fz| (sz - fz).abs() <= 0.5)
                        || next_z.is_some_and(|nz| (sz - nz).abs() <= 0.5);
                    if !relevant_level {
                        continue;
                    }
                    if let Some(poly) = self.polygon(slab, "boundary") {
                        if contains(&poly, room.centroid) {
                            any_rated = true;
                            if !self.host_fire_intact(slab.id, req) {
                                return Some(0.0);
                            }
                        }
                    }
                }
                any_rated.then_some(1.0)
            }
            _ => None,
        }
    }

    /// Actual downward fall slope on a `Segment` whose effective service is `"drainage"`.
    fn drainage_slope(&self, seg: &'a Entity) -> Option<f64> {
        let service = match self.prop(seg, "service") {
            Some(Value::Text(s)) if !s.is_empty() => Some(s.as_str()),
            _ => self
                .target(seg, "from", "Port")
                .and_then(|p| self.target(p, "system", "MepSystem"))
                .and_then(|s| match self.prop(s, "service") {
                    Some(Value::Text(sv)) if !sv.is_empty() => Some(sv.as_str()),
                    _ => None,
                }),
        };
        if service != Some("drainage") {
            return None;
        }
        let port_xyz = |key: &str| -> Option<[f64; 3]> {
            let p = self.target(seg, key, "Port")?;
            Some([self.num(p, "x")?, self.num(p, "y")?, self.num(p, "z")?])
        };
        let a = port_xyz("from")?;
        let b = port_xyz("to")?;
        let mut pts = vec![a];
        if let Some(coords) = self.num_list(seg, "waypoints") {
            if coords.len() % 3 == 0 {
                for c in coords.chunks_exact(3) {
                    pts.push([c[0], c[1], c[2]]);
                }
            }
        }
        pts.push(b);
        let req_slope = self.num(seg, "slope");
        let inv_start = self.num(seg, "invert_start");
        let inv_end = self.num(seg, "invert_end");
        let (slope, invert_ok) = bim_mep::evaluate_drainage_slope(&pts, service, req_slope, inv_start, inv_end);
        let mut measured = slope?;
        // If any interior waypoint rises uphill (backfall/trap), report the worst leg slope so the rule catches it.
        if !invert_ok && pts.len() > 2 && !(inv_start.is_some() && inv_end.is_some()) {
            for w in pts.windows(2) {
                let h = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
                if h > 1e-6 {
                    measured = measured.min((w[0][2] - w[1][2]) / h);
                }
            }
        }
        Some(measured)
    }

    /// Building A1–A3 embodied carbon intensity (`kgco2e_per_m2`) from `bim-carbon`.
    fn embodied_carbon_per_m2(&self) -> Option<f64> {
        *self.carbon_kgco2e_per_m2.get_or_init(|| {
            bim_carbon::CarbonEngine::new()
                .solve(self.ctx)
                .ok()
                .and_then(|v| v.get("kgco2e_per_m2").and_then(Json::as_f64))
                .filter(|x| x.is_finite())
        })
    }

    /// Annual heating demand (`heating_kwh_m2`) from `bim-energy`.
    fn heating_demand_kwh_m2(&self) -> Option<f64> {
        *self.energy_heating_kwh_m2.get_or_init(|| {
            bim_energy::EnergyEngine::new()
                .solve(self.ctx)
                .ok()
                .and_then(|v| v.get("heating_kwh_m2").and_then(Json::as_f64))
                .filter(|x| x.is_finite())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdoc::{base_doc, create, id, nums, num, rect_room, reference, text};
    use serde_json::json;

    fn check(doc: &Document, pack: Json) -> Vec<Violation> {
        let pack = Pack::parse(&pack.to_string()).unwrap();
        run(&pack, &EngineContext::new(doc))
    }

    fn rule(id: &str, applies_to: &str, check: &str, limit: Json) -> Json {
        json!({"id": id, "applies_to": applies_to, "check": check, "limit": limit})
    }

    fn pack(rules: Vec<Json>) -> Json {
        json!({"pack": "t", "rules": rules})
    }

    fn keys(violations: &[Violation]) -> Vec<(&str, &str)> {
        violations.iter().map(|v| (v.rule.as_str(), v.entity.as_str())).collect()
    }

    #[test]
    fn json_equality() {
        assert!(json_eq(&json!(1), &json!(1.0)));
        assert!(json_eq(&json!(1.5), &json!(1.5)));
        assert!(!json_eq(&json!(1), &json!(2)));
        assert!(json_eq(&json!("a"), &json!("a")));
        assert!(!json_eq(&json!("a"), &json!({"ref": "a"})));
        assert!(!json_eq(&json!("1"), &json!(1)));
        assert!(!json_eq(&json!(true), &json!(1)));
        assert!(json_eq(&json!(null), &json!(null)));
        assert!(!json_eq(&json!(null), &json!(false)));
        assert!(json_eq(&json!([1, "a", [true]]), &json!([1.0, "a", [true]])));
        assert!(!json_eq(&json!([1, 2]), &json!([2, 1])));
        assert!(!json_eq(&json!([1]), &json!([1, 2])));
        assert!(json_eq(&json!({"a": 1, "b": [2]}), &json!({"b": [2.0], "a": 1})));
        assert!(!json_eq(&json!({"a": 1}), &json!({"a": 1, "b": 2})));
        assert!(!json_eq(&json!({"a": 1, "c": 2}), &json!({"a": 1, "b": 2})));
    }

    #[test]
    fn where_filters_on_props_and_a_missing_prop_does_not_match() {
        let mut doc = base_doc();
        create(&mut doc, "w0", "Wall", vec![("level", reference("L0")), ("type", reference("T"))]);
        for (name, kind, width) in [("d1", "door", 0.7), ("d2", "window", 0.7), ("d3", "door", 1.0)] {
            create(&mut doc, name, "Opening", vec![("host", reference("w0")), ("kind", text(kind)), ("width", num(width))]);
        }
        create(&mut doc, "d4", "Opening", vec![("host", reference("w0")), ("width", num(0.1))]); // no kind
        let with_where = json!({"id": "R", "applies_to": "Opening", "where": {"kind": "door"}, "check": "min_width", "limit": 0.9});
        assert_eq!(keys(&check(&doc, pack(vec![with_where]))), [("R", "d1")]);
        let any = rule("R", "Opening", "min_width", json!(0.9));
        assert_eq!(keys(&check(&doc, pack(vec![any]))), [("R", "d1"), ("R", "d2"), ("R", "d4")]);
        // several keys all must match; a Ref prop compares as {"ref": name}
        let both = json!({"id": "R", "applies_to": "Opening", "check": "min_width", "limit": 0.9,
                          "where": {"kind": "window", "host": {"ref": "w0"}}});
        assert_eq!(keys(&check(&doc, pack(vec![both]))), [("R", "d2")]);
        let wrong_type = json!({"id": "R", "applies_to": "Opening", "where": {"kind": 1}, "check": "min_width", "limit": 0.9});
        assert!(check(&doc, pack(vec![wrong_type])).is_empty());
        let numeric = json!({"id": "R", "applies_to": "Opening", "where": {"width": 1}, "check": "min_width", "limit": 2});
        assert_eq!(keys(&check(&doc, pack(vec![numeric]))), [("R", "d3")]);
    }

    #[test]
    fn comparisons_are_strict_and_report_the_pack_limit() {
        let mut doc = base_doc();
        create(&mut doc, "w0", "Wall", vec![]);
        for (name, width) in [("below", 0.9 - 1e-12), ("equal", 0.9), ("above", 0.9 + 1e-12)] {
            create(&mut doc, name, "Opening", vec![("host", reference("w0")), ("kind", text("door")), ("width", num(width))]);
        }
        let found = check(&doc, pack(vec![rule("R", "Opening", "min_width", json!(0.9))]));
        assert_eq!(keys(&found), [("R", "below")]);
        assert_eq!(found[0].limit, 0.9);
        assert_eq!(found[0].measured, 0.9 - 1e-12);
        assert_eq!(found[0].message, format!("Opening below: min_width {} < limit 0.9", 0.9 - 1e-12));
    }

    /// Stairs from level 0 up `rise` in `count` risers with `tread`.
    fn stair(doc: &mut Document, name: &str, rise: f64, count: f64, tread: f64) {
        let top = format!("{name}-top");
        create(doc, &top, "Level", vec![("elevation", num(rise))]);
        create(
            doc,
            name,
            "Stair",
            vec![("base", reference("L0")), ("top", reference(&top)), ("riser_count", num(count)), ("tread", num(tread))],
        );
    }

    #[test]
    fn stair_checks() {
        let mut doc = base_doc();
        stair(&mut doc, "ok", 3.0, 17.0, 0.28); // riser 0.17647
        stair(&mut doc, "tall", 3.2, 17.0, 0.28); // riser 0.18823
        stair(&mut doc, "shallow", 3.0, 17.0, 0.27);
        let found = check(
            &doc,
            pack(vec![
                rule("max", "Stair", "riser_max", json!(0.1778)),
                rule("min", "Stair", "riser_min", json!(0.18)),
                rule("tread", "Stair", "tread_min", json!(0.2794)),
            ]),
        );
        assert_eq!(keys(&found), [("max", "tall"), ("min", "ok"), ("min", "shallow"), ("tread", "shallow")]);
        assert_eq!(found[0].measured, 3.2 / 17.0);
        assert_eq!(found[3].measured, 0.27);
        assert_eq!(found[3].limit, 0.2794);
    }

    #[test]
    fn navigable_egress_multi_room_and_stair() {
        let mut doc = base_doc();
        create(&mut doc, "L1", "Level", vec![("elevation", num(3.0))]);
        // Ground: Room A (0..4, 0..4) connected by door on x=4 to Corridor B (4..8, 0..4), exterior exit on y=0 in B.
        let wall = |doc: &mut Document, id: &str, lvl: &str, a: [f64; 2], b: [f64; 2]| {
            create(doc, id, "Wall", vec![
                ("level", reference(lvl)), ("type", reference("T")),
                ("x1", num(a[0])), ("y1", num(a[1])), ("x2", num(b[0])), ("y2", num(b[1])), ("height", num(3.0)),
            ]);
        };
        wall(&mut doc, "WS", "L0", [0.0, 0.0], [8.0, 0.0]);
        wall(&mut doc, "WE", "L0", [8.0, 0.0], [8.0, 4.0]);
        wall(&mut doc, "WN", "L0", [8.0, 4.0], [0.0, 4.0]);
        wall(&mut doc, "WW", "L0", [0.0, 4.0], [0.0, 0.0]);
        wall(&mut doc, "WM", "L0", [4.0, 0.0], [4.0, 4.0]);
        create(&mut doc, "D_INT", "Opening", vec![("host", reference("WM")), ("kind", text("door")), ("offset", num(1.5)), ("width", num(1.0)), ("height", num(2.1)), ("sill", num(0.0))]);
        create(&mut doc, "D_EXT", "Opening", vec![("host", reference("WS")), ("kind", text("door")), ("offset", num(5.5)), ("width", num(1.0)), ("height", num(2.1)), ("sill", num(0.0))]);
        create(&mut doc, "SP_A", "Space", vec![("level", reference("L0")), ("x", num(2.0)), ("y", num(2.0)), ("name", text("A"))]);
        create(&mut doc, "SP_B", "Space", vec![("level", reference("L0")), ("x", num(6.0)), ("y", num(2.0)), ("name", text("B"))]);

        // Loose limit passes; tight limit flags SP_A (must traverse through D_INT + B to D_EXT).
        assert!(check(&doc, pack(vec![rule("NE", "Space", "navigable_egress_max", json!(20.0))])).is_empty());
        let viols = check(&doc, pack(vec![rule("NE", "Space", "navigable_egress_max", json!(6.0))]));
        assert!(viols.iter().any(|v| v.entity == "SP_A" && v.measured > 6.0), "{viols:?}");
    }

    #[test]
    fn turning_circle_excludes_floor_furniture_and_ignores_ceiling_lights() {
        let mut doc = base_doc();
        rect_room(&mut doc, "r", "L0", 0.0, 0.0, 4.0, 4.0); // inner 3.8 x 3.8
        create(&mut doc, "SP", "Space", vec![("level", reference("L0")), ("x", num(2.0)), ("y", num(2.0)), ("name", text("R"))]);
        // Ceiling luminaire above 1.8m must NOT shrink turning circle.
        create(&mut doc, "LUM", "Furniture", vec![
            ("level", reference("L0")), ("x", num(2.0)), ("y", num(2.0)), ("angle", num(0.0)), ("z_offset", num(2.4)),
            ("size", nums(&[0.6, 0.6, 0.2])),
        ]);
        assert!(check(&doc, pack(vec![rule("TC", "Space", "turning_circle_min", json!(3.5))])).is_empty());

        // Floor obstacle placed right in the centre shrinks corner max clear diameter to ~1.406 m < 1.5 m.
        create(&mut doc, "TBL", "Furniture", vec![
            ("level", reference("L0")), ("x", num(2.0)), ("y", num(2.0)), ("angle", num(0.0)), ("z_offset", num(0.0)),
            ("size", nums(&[1.4, 1.4, 0.75])),
        ]);
        let viols = check(&doc, pack(vec![rule("TC", "Space", "turning_circle_min", json!(1.5))]));
        assert_eq!(keys(&viols), [("TC", "SP")]);
        assert!(viols[0].measured < 1.5, "{}", viols[0].measured);
    }

    #[test]
    fn fire_compartment_integrity_checks_ratings_and_skips_unrated_walls() {
        let mut doc = base_doc();
        rect_room(&mut doc, "r", "L0", 0.0, 0.0, 5.0, 4.0);
        create(&mut doc, "SP", "Space", vec![("level", reference("L0")), ("x", num(2.5)), ("y", num(2.0)), ("name", text("R"))]);
        // Unrated room produces no violation.
        assert!(check(&doc, pack(vec![rule("F", "Space", "fire_compartment_integrity", json!(1.0))])).is_empty());
        assert!(check(&doc, pack(vec![rule("FW", "Wall", "fire_compartment_integrity", json!(1.0))])).is_empty());

        // Mark r-w0 as REI60 and place an unrated door in it -> breach!
        doc.apply(bim_doc::Op::Set { id: id("r-w0"), key: "fire_rating".into(), value: text("REI60") }).unwrap();
        create(&mut doc, "D1", "Opening", vec![("host", reference("r-w0")), ("kind", text("door")), ("offset", num(1.0)), ("width", num(0.9)), ("height", num(2.1))]);
        assert_eq!(keys(&check(&doc, pack(vec![rule("FW", "Wall", "fire_compartment_integrity", json!(1.0))]))), [("FW", "r-w0")]);
        assert_eq!(keys(&check(&doc, pack(vec![rule("FS", "Space", "fire_compartment_integrity", json!(1.0))]))), [("FS", "SP")]);

        // Upgrade door to FD60 -> passes!
        doc.apply(bim_doc::Op::Set { id: id("D1"), key: "fire_rating".into(), value: text("FD60") }).unwrap();
        assert!(check(&doc, pack(vec![rule("FW", "Wall", "fire_compartment_integrity", json!(1.0))])).is_empty());
        assert!(check(&doc, pack(vec![rule("FS", "Space", "fire_compartment_integrity", json!(1.0))])).is_empty());
    }

    #[test]
    fn drainage_slope_min_handles_exact_rounding_and_catches_flat_or_uphill() {
        let mut doc = base_doc();
        create(&mut doc, "DR", "MepSystem", vec![("name", text("DR")), ("service", text("drainage")), ("medium", text("water")), ("density", num(1000.0)), ("viscosity", num(0.001))]);
        create(&mut doc, "P1", "Port", vec![("system", reference("DR")), ("x", num(0.0)), ("y", num(0.0)), ("z", num(1.0)), ("kind", text("source")), ("pressure", num(101325.0))]);
        create(&mut doc, "P2", "Port", vec![("system", reference("DR")), ("x", num(10.0)), ("y", num(0.0)), ("z", num(1.0)), ("kind", text("sink")), ("flow", num(0.001))]);
        // Exact 0.0125 fall via inverts (IEEE-754 rounding tolerance).
        create(&mut doc, "S_OK", "Segment", vec![
            ("from", reference("P1")), ("to", reference("P2")), ("service", text("drainage")), ("shape", text("round")), ("diameter", num(0.1)), ("roughness", num(0.00015)),
            ("invert_start", num(0.1)), ("invert_end", num(0.09375)), ("waypoints", nums(&[0.5, 0.0, 1.0])),
        ]);
        // Replace with shorter exact segment and a flat segment.
        create(&mut doc, "P3", "Port", vec![("system", reference("DR")), ("x", num(0.5)), ("y", num(0.0)), ("z", num(0.1)), ("kind", text("sink")), ("flow", num(0.001))]);
        doc.apply(bim_doc::Op::Set { id: id("S_OK"), key: "to".into(), value: reference("P3") }).unwrap();
        doc.apply(bim_doc::Op::Set { id: id("S_OK"), key: "waypoints".into(), value: nums(&[]) }).unwrap();
        create(&mut doc, "S_FLAT", "Segment", vec![
            ("from", reference("P1")), ("to", reference("P2")), ("service", text("drainage")), ("shape", text("round")), ("diameter", num(0.1)), ("roughness", num(0.00015)),
        ]);
        let found = check(&doc, pack(vec![rule("DS", "Segment", "drainage_slope_min", json!(0.0125))]));
        assert_eq!(keys(&found), [("DS", "S_FLAT")]);
        assert_eq!(found[0].measured, 0.0);
    }

    #[test]
    fn site_carbon_and_energy_checks() {
        let mut doc = base_doc();
        create(&mut doc, "SITE", "Site", vec![("name", text("Site")), ("latitude", num(51.5)), ("longitude", num(-0.1))]);
        create(&mut doc, "MC", "Material", vec![("name", text("Concrete")), ("density", num(2400.0)), ("embodied_carbon", num(0.15)), ("conductivity", num(0.05))]);
        create(&mut doc, "S1", "Slab", vec![
            ("level", reference("L0")), ("material", reference("MC")), ("thickness", num(0.2)),
            ("boundary", nums(&[0.0, 0.0, 5.0, 0.0, 5.0, 4.0, 0.0, 4.0])),
        ]);
        // Slab: 4m3 * 2400 * 0.15 = 1440 kgCO2e / 20 m2 = 72 kgCO2e/m2
        assert!(check(&doc, pack(vec![rule("EC", "Site", "embodied_carbon_max", json!(80.0))])).is_empty());
        let cv = check(&doc, pack(vec![rule("EC", "Site", "embodied_carbon_max", json!(50.0))]));
        assert_eq!(keys(&cv), [("EC", "SITE")]);
        assert!((cv[0].measured - 72.0).abs() < 1e-6);

        // Add enclosed room so heating_demand_max > 0.
        rect_room(&mut doc, "rm", "L0", 0.0, 0.0, 5.0, 4.0);
        let hv = check(&doc, pack(vec![rule("HD", "Site", "heating_demand_max", json!(1.0))]));
        assert_eq!(keys(&hv), [("HD", "SITE")]);
        assert!(hv[0].measured > 1.0);
        assert!(check(&doc, pack(vec![rule("HD", "Site", "heating_demand_max", json!(5000.0))])).is_empty());
    }

    #[test]
    fn blondel_reports_the_bound_it_crosses() {
        let mut doc = base_doc();
        // riser 0.17 -> 2r = 0.34; tread 0.25 -> 0.59 (low), 0.27 -> 0.61 (in), 0.32 -> 0.66 (high)
        for (name, tread) in [("low", 0.25), ("in", 0.27), ("high", 0.32)] {
            stair(&mut doc, name, 3.4, 20.0, tread);
        }
        let found = check(&doc, pack(vec![rule("B", "Stair", "blondel", json!([0.6, 0.65]))]));
        assert_eq!(keys(&found), [("B", "high"), ("B", "low")]);
        assert_eq!((found[0].limit, found[1].limit), (0.65, 0.6));
        assert_eq!(found[0].measured, 2.0 * (3.4 / 20.0) + 0.32);
        assert_eq!(found[1].measured, 2.0 * (3.4 / 20.0) + 0.25);
        assert!(found[0].message.contains('>') && found[1].message.contains('<'), "{:?}", found);
        // exactly on a bound is inside
        let mut doc = base_doc();
        stair(&mut doc, "edge", 2.0, 10.0, 0.25); // 2 * 0.2 + 0.25 = 0.65 exactly
        assert!(check(&doc, pack(vec![rule("B", "Stair", "blondel", json!([0.6, 0.65]))])).is_empty());
    }

    #[test]
    fn unmeasurable_stairs_ramps_and_walls_are_skipped() {
        let mut doc = base_doc();
        create(&mut doc, "no-count", "Stair", vec![("base", reference("L0")), ("top", reference("L0")), ("tread", num(0.1))]);
        create(&mut doc, "zero-count", "Stair", vec![("base", reference("L0")), ("top", reference("L0")), ("riser_count", num(0.0))]);
        create(&mut doc, "no-top", "Stair", vec![("base", reference("L0")), ("riser_count", num(10.0))]);
        create(&mut doc, "top-not-level", "Stair", vec![("base", reference("L0")), ("top", reference("T")), ("riser_count", num(10.0))]);
        create(&mut doc, "ramp0", "Ramp", vec![("base", reference("L0")), ("top", reference("L0")), ("length", num(0.0))]);
        create(&mut doc, "wall0", "Wall", vec![("type", reference("T"))]);
        let all = pack(vec![
            rule("a", "Stair", "riser_max", json!(0.0)),
            rule("b", "Stair", "riser_min", json!(1.0)),
            rule("c", "Stair", "blondel", json!([1.0, 2.0])),
            rule("d", "Ramp", "slope_max", json!(-1.0)),
            rule("e", "Wall", "u_value_max", json!(0.0)),
        ]);
        assert!(check(&doc, all).is_empty());
    }

    /// A WallType with `t` layers; with `lambda`, one `Material` per conductivity (`{name}-m{i}`)
    /// referenced from `layer_material`.
    fn wall_type(doc: &mut Document, name: &str, t: &[f64], lambda: Option<&[f64]>) {
        let mut props = vec![("layer_thickness", nums(t))];
        if let Some(l) = lambda {
            let mut refs = Vec::new();
            for (i, &c) in l.iter().enumerate() {
                let m = format!("{name}-m{i}");
                create(doc, &m, "Material", vec![("name", text(&m)), ("conductivity", num(c))]);
                refs.push(reference(&m));
            }
            props.push(("layer_material", Value::List(refs)));
        }
        create(doc, name, "WallType", props);
    }

    #[test]
    fn u_value_is_one_over_the_resistances() {
        let mut doc = base_doc();
        wall_type(&mut doc, "poor", &[0.2, 0.05], Some(&[2.0, 0.035]));
        wall_type(&mut doc, "good", &[0.2, 0.3], Some(&[2.0, 0.035]));
        wall_type(&mut doc, "no-lambda", &[0.2], None);
        wall_type(&mut doc, "short-lambda", &[0.2, 0.1], Some(&[2.0]));
        wall_type(&mut doc, "zero-lambda", &[0.2], Some(&[0.0]));
        wall_type(&mut doc, "negative", &[-0.2], Some(&[1.0]));
        wall_type(&mut doc, "empty", &[], Some(&[]));
        for t in ["poor", "good", "no-lambda", "short-lambda", "zero-lambda", "negative", "empty"] {
            create(&mut doc, &format!("wall-{t}"), "Wall", vec![("type", reference(t))]);
        }
        create(&mut doc, "wall-untyped", "Wall", vec![]);
        // Only the walls with a complete, valid WallType are measured; only the poor one is over 0.35.
        let found = check(&doc, pack(vec![rule("U", "Wall", "u_value_max", json!(0.35))]));
        assert_eq!(keys(&found), [("U", "wall-poor")]);
        let expect = |layers: &[(f64, f64)]| 1.0 / (0.13 + layers.iter().map(|(t, l)| t / l).sum::<f64>() + 0.04);
        assert_eq!(found[0].measured, expect(&[(0.2, 2.0), (0.05, 0.035)]));
        assert_eq!(found[0].limit, 0.35);
        let all = check(&doc, pack(vec![rule("U", "Wall", "u_value_max", json!(0.0))]));
        assert_eq!(keys(&all), [("U", "wall-good"), ("U", "wall-poor")]);
        assert_eq!(all[0].measured, expect(&[(0.2, 2.0), (0.3, 0.035)]));
        assert!(all[0].measured < 0.35, "{}", all[0].measured);
    }

    #[test]
    fn u_value_skips_internal_partitions_but_flags_outer_and_partial_walls() {
        let mut doc = base_doc();
        wall_type(&mut doc, "concrete", &[0.2], Some(&[1.7]));
        let add_wall = |doc: &mut Document, name: &str, a: [f64; 2], b: [f64; 2]| {
            create(
                doc,
                name,
                "Wall",
                vec![
                    ("level", reference("L0")),
                    ("x1", num(a[0])),
                    ("y1", num(a[1])),
                    ("x2", num(b[0])),
                    ("y2", num(b[1])),
                    ("height", num(3.0)),
                    ("type", reference("concrete")),
                ],
            );
        };
        // Issue #50 layout: 4 outer walls + internal partition WP.
        add_wall(&mut doc, "WS", [0.0, 0.0], [8.0, 0.0]);
        add_wall(&mut doc, "WE", [8.0, 0.0], [8.0, 6.0]);
        add_wall(&mut doc, "WN", [8.0, 6.0], [0.0, 6.0]);
        add_wall(&mut doc, "WW", [0.0, 6.0], [0.0, 0.0]);
        add_wall(&mut doc, "WP", [4.0, 0.0], [4.0, 6.0]);

        let expected_u = 1.0 / (0.13 + 0.2 / 1.7 + 0.04);
        let found = check(&doc, pack(vec![rule("EC-wall-u-value", "Wall", "u_value_max", json!(0.35))]));
        assert_eq!(
            keys(&found),
            [
                ("EC-wall-u-value", "WE"),
                ("EC-wall-u-value", "WN"),
                ("EC-wall-u-value", "WS"),
                ("EC-wall-u-value", "WW"),
            ]
        );
        assert!(found.iter().all(|v| (v.measured - expected_u).abs() <= 1e-12 && v.limit == 0.35));

        // Add a second partition dividing the east room; both partitions are skipped.
        add_wall(&mut doc, "WP2", [4.0, 3.0], [8.0, 3.0]);
        let found = check(&doc, pack(vec![rule("EC-wall-u-value", "Wall", "u_value_max", json!(0.35))]));
        assert_eq!(
            keys(&found),
            [
                ("EC-wall-u-value", "WE"),
                ("EC-wall-u-value", "WN"),
                ("EC-wall-u-value", "WS"),
                ("EC-wall-u-value", "WW"),
            ]
        );

        // Stepped wing sharing wall WM (internal on y=[0,3], external on y=[3,6]): WM must still be flagged.
        add_wall(&mut doc, "W2-S", [20.0, 0.0], [26.0, 0.0]);
        add_wall(&mut doc, "W2-N", [26.0, 6.0], [20.0, 6.0]);
        add_wall(&mut doc, "W2-W", [20.0, 6.0], [20.0, 0.0]);
        add_wall(&mut doc, "WM", [26.0, 0.0], [26.0, 6.0]);
        add_wall(&mut doc, "W2-BS", [26.0, 0.0], [30.0, 0.0]);
        add_wall(&mut doc, "W2-BE", [30.0, 0.0], [30.0, 3.0]);
        add_wall(&mut doc, "W2-BN", [30.0, 3.0], [26.0, 3.0]);
        let found = check(&doc, pack(vec![rule("EC-wall-u-value", "Wall", "u_value_max", json!(0.35))]));
        assert!(found.iter().any(|v| v.entity == "WM"));
        assert!(!found.iter().any(|v| v.entity == "WP" || v.entity == "WP2"));
    }

    #[test]
    fn ramp_slope() {
        let mut doc = base_doc();
        create(&mut doc, "top", "Level", vec![("elevation", num(0.5))]);
        for (name, length) in [("steep", 5.0), ("ok", 6.0), ("flat", 60.0)] {
            create(&mut doc, name, "Ramp", vec![("base", reference("L0")), ("top", reference("top")), ("length", num(length))]);
        }
        let found = check(&doc, pack(vec![rule("S", "Ramp", "slope_max", json!(1.0 / 12.0))]));
        assert_eq!(keys(&found), [("S", "steep")]);
        assert_eq!(found[0].measured, 0.1);
        // exactly 1:12 passes
        let mut doc = base_doc();
        create(&mut doc, "top", "Level", vec![("elevation", num(1.0))]);
        create(&mut doc, "r", "Ramp", vec![("base", reference("L0")), ("top", reference("top")), ("length", num(12.0))]);
        assert!(check(&doc, pack(vec![rule("S", "Ramp", "slope_max", json!(1.0 / 12.0))])).is_empty());
    }

    fn space(doc: &mut Document, name: &str, x: f64, y: f64, level: &str, usage: &str) {
        create(doc, name, "Space", vec![("level", reference(level)), ("x", num(x)), ("y", num(y)), ("use", text(usage))]);
    }

    #[test]
    fn room_checks_measure_the_inner_polygon_of_the_spaces_room() {
        let mut doc = base_doc();
        // inner 1.8 x 7.8 (corridor) and 4.8 x 2.8 (office); the corridor is rotated nowhere here
        rect_room(&mut doc, "c", "L0", 0.0, 0.0, 8.0, 2.0);
        space(&mut doc, "corr", 4.0, 1.0, "L0", "corridor");
        rect_room(&mut doc, "o", "L0", 20.0, 0.0, 25.0, 3.0);
        space(&mut doc, "off", 22.0, 1.0, "L0", "office");
        space(&mut doc, "outside", 100.0, 100.0, "L0", "corridor"); // in no room
        create(&mut doc, "lost", "Space", vec![("x", num(4.0)), ("y", num(1.0))]); // no level
        let found = check(
            &doc,
            pack(vec![
                json!({"id": "W", "applies_to": "Space", "check": "min_width", "limit": 2.0}),
                json!({"id": "A", "applies_to": "Space", "where": {"use": "office"}, "check": "min_area", "limit": 14.0}),
                json!({"id": "A2", "applies_to": "Space", "check": "min_area", "limit": 1000.0}),
            ]),
        );
        assert_eq!(keys(&found), [("W", "corr"), ("A", "off"), ("A2", "corr"), ("A2", "off")]);
        assert!((found[0].measured - 1.8).abs() <= 1e-12, "{}", found[0].measured);
        assert!((found[1].measured - 4.8 * 2.8).abs() <= 1e-12);
        assert_eq!(found[1].limit, 14.0);
    }

    /// A slab on `level` between x = `xs[0]` and `xs[1]` (and y = -1 .. 5).
    fn slab(doc: &mut Document, name: &str, level: &str, thickness: f64, xs: [f64; 2]) {
        let boundary = nums(&[xs[0], -1.0, xs[1], -1.0, xs[1], 5.0, xs[0], 5.0]);
        create(doc, name, "Slab", vec![("level", reference(level)), ("thickness", num(thickness)), ("boundary", boundary)]);
    }

    #[test]
    fn clear_height_is_the_next_level_minus_the_slab_above() {
        let mut doc = base_doc();
        create(&mut doc, "L1", "Level", vec![("elevation", num(3.0))]);
        create(&mut doc, "L2", "Level", vec![("elevation", num(6.0))]);
        for (name, x0, thickness) in [("thin", 0.0, 0.25), ("thick", 20.0, 0.35), ("bare", 40.0, 0.0)] {
            rect_room(&mut doc, name, "L0", x0, 0.0, x0 + 5.0, 4.0);
            space(&mut doc, name, x0 + 2.5, 2.0, "L0", "lab");
            if name != "bare" {
                // Over each room: the slab under test, a thinner one (the thickest wins), one over
                // another place and one on the wrong level.
                slab(&mut doc, &format!("{name}-slab"), "L1", thickness, [x0 - 1.0, x0 + 6.0]);
                slab(&mut doc, &format!("{name}-thin"), "L1", 0.1, [x0 - 1.0, x0 + 6.0]);
                slab(&mut doc, &format!("{name}-away"), "L1", 0.9, [x0 + 50.0, x0 + 60.0]);
                slab(&mut doc, &format!("{name}-high"), "L2", 0.9, [x0 - 1.0, x0 + 6.0]);
            }
        }
        // a room on the top level has no level above
        rect_room(&mut doc, "top", "L2", 0.0, 0.0, 5.0, 4.0);
        space(&mut doc, "top", 2.5, 2.0, "L2", "lab");
        let found = check(&doc, pack(vec![rule("H", "Space", "min_clear_height", json!(2.7))]));
        assert_eq!(keys(&found), [("H", "thick")]);
        assert_eq!(found[0].measured, 3.0 - 0.0 - 0.35);
        let found = check(&doc, pack(vec![rule("H", "Space", "min_clear_height", json!(2.9))]));
        assert_eq!(keys(&found), [("H", "thick"), ("H", "thin")]);
        assert_eq!(found[1].measured, 3.0 - 0.25);
    }

    #[test]
    fn egress_goes_around_a_reflex_corner_to_the_nearest_door() {
        let mut doc = base_doc();
        let centreline = [(50.0, 0.0), (56.0, 0.0), (56.0, 3.0), (53.0, 3.0), (53.0, 6.0), (50.0, 6.0)];
        for k in 0..6 {
            let ((x1, y1), (x2, y2)) = (centreline[k], centreline[(k + 1) % 6]);
            let coordinates = [("x1", x1), ("y1", y1), ("x2", x2), ("y2", y2), ("height", 2.8)];
            let mut props: Vec<(&str, Value)> = coordinates.iter().map(|&(key, v)| (key, num(v))).collect();
            props.extend([("level", reference("L0")), ("type", reference("T"))]);
            create(&mut doc, &format!("L-w{k}"), "Wall", props);
        }
        space(&mut doc, "L", 51.0, 1.0, "L0", "hall");
        let door = |doc: &mut Document, name: &str, host: &str, kind: &str, offset: f64, width: f64| {
            create(doc, name, "Opening", vec![("host", reference(host)), ("kind", text(kind)), ("offset", num(offset)), ("width", num(width))]);
        };
        let egress = |doc: &Document, limit: f64| check(doc, pack(vec![rule("E", "Space", "egress_distance_max", json!(limit))]));
        // no door: nothing to measure
        assert!(egress(&doc, 0.0).is_empty());
        // a window is no exit
        door(&mut doc, "win", "L-w1", "window", 1.0, 1.0);
        assert!(egress(&doc, 0.0).is_empty());
        door(&mut doc, "door", "L-w1", "door", 1.0, 1.0); // midpoint (56, 1.5), target (55.9, 1.5)
        let found = egress(&doc, 7.0);
        assert_eq!(keys(&found), [("E", "L")]);
        assert!((found[0].measured - 7.414245977186006).abs() <= 1e-12, "{}", found[0].measured);
        assert!(egress(&doc, 7.42).is_empty());
        // a second door on the first wall: (50.1, 5.9) is now served by a door on the last wall
        door(&mut doc, "door2", "L-w5", "door", 2.0, 1.0); // wall (50,6)->(50,0)? centreline (50,6)->(50,0): midpoint (50, 3.5)
        let found = egress(&doc, 0.0);
        assert_eq!(found.len(), 1);
        assert!(found[0].measured < 7.414245977186006 - 1.0, "{}", found[0].measured);
    }

    #[test]
    fn effective_props_come_from_the_product_and_own_values_win() {
        let mut doc = base_doc();
        create(&mut doc, "P", "Product", vec![("width", num(0.7)), ("kind", text("door"))]);
        create(&mut doc, "w0", "Wall", vec![]);
        create(&mut doc, "from-product", "Opening", vec![("host", reference("w0")), ("product", reference("P"))]);
        create(&mut doc, "own-wins", "Opening", vec![("host", reference("w0")), ("product", reference("P")), ("width", num(1.0))]);
        create(&mut doc, "self-ref", "Opening", vec![("host", reference("w0"))]);
        doc.apply(bim_doc::Op::Set { id: id("self-ref"), key: "product".to_string(), value: reference("self-ref") }).unwrap();
        create(&mut doc, "dangling", "Opening", vec![("host", reference("w0")), ("product", reference("gone")), ("width", num(0.1))]);
        let filtered = json!({"id": "R", "applies_to": "Opening", "where": {"kind": "door"}, "check": "min_width", "limit": 0.9});
        assert_eq!(keys(&check(&doc, pack(vec![filtered]))), [("R", "from-product")]);
        let found = check(&doc, pack(vec![rule("R", "Opening", "min_width", json!(0.9))]));
        assert_eq!(keys(&found), [("R", "dangling"), ("R", "from-product")]);
        assert_eq!(found[1].measured, 0.7);
    }

    /// A pack with one rule per (check, kind) pair of the vocabulary, limits that nearly everything breaks.
    fn every_check() -> Json {
        let mut rules = Vec::new();
        for check in Check::ALL {
            for kind in check.applies_to() {
                let limit = if check == Check::Blondel { json!([0.0, 0.0]) } else { json!(0.5) };
                rules.push(rule(&format!("{}-{kind}", check.name()), kind, check.name(), limit));
            }
        }
        pack(rules)
    }

    #[test]
    fn garbage_props_never_panic() {
        // Every prop of every kind a check reads gets, in turn, numbers that are not finite, text, bools,
        // lists of the wrong length or element type, refs to nothing and refs to the wrong kind.
        let mut doc = base_doc();
        let junk = [
            num(f64::NAN),
            num(f64::INFINITY),
            num(-1.0),
            num(0.0),
            num(1e300),
            text("x"),
            Value::Bool(true),
            Value::List(vec![]),
            nums(&[1.0]),
            nums(&[f64::NAN, 1.0, 2.0]),
            Value::List(vec![text("a"), num(1.0)]),
            reference("gone"),
            reference("T"),
        ];
        let kinds: [(&str, &[&str]); 9] = [
            ("Space", &["level", "x", "y", "use"]),
            ("Opening", &["host", "kind", "offset", "width"]),
            ("Stair", &["base", "top", "riser_count", "tread"]),
            ("Ramp", &["base", "top", "length"]),
            ("Wall", &["level", "type", "x1", "y1", "x2", "y2", "height"]),
            ("Slab", &["level", "thickness", "boundary"]),
            ("Level", &["elevation"]),
            ("WallType", &["layer_thickness", "layer_material"]),
            ("Material", &["conductivity", "name"]),
        ];
        for (kind, keys) in kinds {
            for (a, first) in junk.iter().enumerate() {
                for (b, second) in junk.iter().enumerate() {
                    let props = keys.iter().enumerate().map(|(i, k)| (*k, if i % 2 == 0 { first } else { second }.clone())).collect();
                    create(&mut doc, &format!("{kind}-{a}-{b}"), kind, props);
                }
            }
        }
        let _ = check(&doc, every_check());
    }

    #[test]
    fn random_wall_soups_never_panic() {
        // Walls on a coarse grid overlap, cross, touch and double back on each other; spaces sit on the grid.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n) as f64
        };
        let mut seen = std::collections::BTreeMap::new();
        for round in 0..300 {
            let mut doc = base_doc();
            for k in 0..14 {
                let (x1, y1, x2, y2) = (next(5), next(5), next(5), next(5));
                let props = vec![
                    ("level", reference("L0")),
                    ("type", reference("T")),
                    ("x1", num(x1)),
                    ("y1", num(y1)),
                    ("x2", num(x2)),
                    ("y2", num(y2)),
                    ("height", num(3.0)),
                ];
                create(&mut doc, &format!("w{round}-{k}"), "Wall", props);
            }
            create(&mut doc, "up", "Level", vec![("elevation", num(3.0))]);
            slab(&mut doc, "roof", "up", 0.3, [-1.0, 6.0]);
            for k in 0..6 {
                space(&mut doc, &format!("s{k}"), next(5) + 0.5, next(5) + 0.5, "L0", "hall");
            }
            for k in 0..5 {
                let host = format!("w{round}-{}", next(14));
                let props = vec![("host", reference(&host)), ("kind", text("door")), ("offset", num(next(4) - 1.0)), ("width", num(next(3) * 0.5))];
                create(&mut doc, &format!("d{k}"), "Opening", props);
            }
            let found = check(&doc, every_check());
            assert!(found.iter().all(|v| v.measured.is_finite() && v.limit.is_finite() && !v.message.is_empty()));
            for v in &found {
                *seen.entry(v.rule.clone()).or_insert(0usize) += 1;
            }
        }
        // The soups do reach rooms and egress paths, not just the empty cases.
        for rule in ["min_area-Space", "min_width-Space", "egress_distance_max-Space", "min_width-Opening"] {
            assert!(seen.contains_key(rule), "no {rule} violation in {seen:?}");
        }
    }

    #[test]
    fn output_order_is_rules_in_pack_order_then_entities_by_name() {
        let mut doc = base_doc();
        create(&mut doc, "w0", "Wall", vec![]);
        for name in ["b", "a", "c"] {
            create(&mut doc, name, "Opening", vec![("host", reference("w0")), ("kind", text("door")), ("width", num(0.1))]);
        }
        let found = check(&doc, pack(vec![rule("Z", "Opening", "min_width", json!(1.0)), rule("A", "Opening", "min_width", json!(1.0))]));
        assert_eq!(keys(&found), [("Z", "a"), ("Z", "b"), ("Z", "c"), ("A", "a"), ("A", "b"), ("A", "c")]);
        // and a rule of another kind finds nothing
        assert!(check(&doc, pack(vec![rule("S", "Stair", "tread_min", json!(1.0))])).is_empty());
    }

    #[test]
    fn headroom_net_area_and_turning_circle_respect_auto_voids_without_manual_openings() {
        let mut doc = base_doc();
        create(&mut doc, "L1", "Level", vec![("elevation", num(3.0))]);
        create(&mut doc, "MC", "Material", vec![("name", text("Concrete"))]);
        // Upper enclosed room on L1 (inner 3.8 x 3.8 = 14.44 m^2) with slab covering it.
        rect_room(&mut doc, "u", "L1", 0.0, 0.0, 4.0, 4.0);
        create(&mut doc, "S1", "Slab", vec![
            ("level", reference("L1")),
            ("boundary", nums(&[0.0, 0.0, 4.0, 0.0, 4.0, 4.0, 0.0, 4.0])),
            ("thickness", num(0.25)),
            ("material", reference("MC")),
        ]);
        create(&mut doc, "SP1", "Space", vec![
            ("level", reference("L1")), ("x", num(3.2)), ("y", num(2.0)), ("name", text("Landing")),
        ]);
        // Stair rising from L0 to L1 inside [1.0..2.0] x [0.2..3.6] with ZERO manual SlabOpening.
        create(&mut doc, "ST", "Stair", vec![("base", reference("L0")), ("top", reference("L1"))]);
        create(&mut doc, "SF", "StairFlight", vec![
            ("stair", reference("ST")),
            ("x", num(1.5)), ("y", num(0.3)), ("z", num(0.0)),
            ("angle", num(std::f64::consts::FRAC_PI_2)),
            ("width", num(1.0)),
            ("riser_count", num(15.0)),
            ("tread", num(0.22)),
        ]);

        // 1. headroom_min must NOT report -0.25 (auto-void carves S1 around ST).
        assert!(
            check(&doc, pack(vec![rule("HR", "Stair", "headroom_min", json!(2.0))])).is_empty(),
            "headroom_min must ignore Slab underside inside HostInterfaceGraph auto-void"
        );
        // 2. room_net_area subtracts the auto-void (~3.3 m^2): 14.44 - ~3.3 = ~11.14 m^2 < 13.0 m^2.
        let area_viols = check(&doc, pack(vec![rule("MA", "Space", "min_area", json!(13.0))]));
        assert_eq!(keys(&area_viols), [("MA", "SP1")]);
        assert!(area_viols[0].measured < 12.0, "expected auto-void subtracted from area, got {}", area_viols[0].measured);
        // 3. turning_circle excludes the auto-void obstacle (~1.9 m clear east of stair, < 3.0 m).
        let tc_viols = check(&doc, pack(vec![rule("TC", "Space", "turning_circle_min", json!(3.0))]));
        assert_eq!(keys(&tc_viols), [("TC", "SP1")]);
        assert!(tc_viols[0].measured < 2.2, "expected auto-void to shrink turning circle, got {}", tc_viols[0].measured);
    }
}
