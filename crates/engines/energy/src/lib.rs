//! `bim-energy`: quasi-steady energy & thermal balance trade engine ([`EnergyEngine`], trade `energy`).
//!
//! Computes annual heating/cooling demand, peak heating/cooling loads, orientation-aware solar
//! gains, and EN ISO 14683 linear junction thermal bridges (`psi`-values) using:
//!
//! * Wall/roof/slab/opening U-values (`WallGeom.u_value`, `Material.conductivity`, `Opening.u_value`)
//! * Glazing `shgc` (default `0.55`), opaque `solar_absorptance` (default `0.60`)
//! * Outward surface azimuth rotated by `Site.true_north_angle` (radians CCW from model `+y`)
//! * Overhang shading factor from overlying `Roof`/`RoofPlane` eaves
//! * Latitude-dependent monthly climate curve from `Site.latitude`/`Site.longitude` (defaulting
//!   to London `51.5°N, -0.1°E` when unset)
//! * Monthly ISO 13790 gain/loss utilization factor thermal balance
//!
//! Also exports the pure Rust [`EnergyModel`] struct and [`build_energy_model`] helper so external
//! exporters (such as `gbXML` export) can reuse the exact analytical zone, surface, opening, and
//! construction data without duplicating geometry or thermal calculations.

#![forbid(unsafe_code)]

pub mod gbxml;

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

use bim_arch::arrangement::{bounded_faces, Segment};
use bim_arch::rooms::{self, RoomFaceEdge, WallSpan};
use bim_arch::ArchEngine;
use bim_doc::{Document, Entity, EntityId, Value};
use bim_model::{Model, JOIN_TOL};
use bim_plugin::{EngineContext, EngineError, Metric, TradeEngine};
use serde_json::{json, Value as Json};

/// Days in each calendar month (non-leap year, sum = 365).
pub const MONTH_DAYS: [f64; 12] = [31.0, 28.0, 31.0, 30.0, 31.0, 30.0, 31.0, 31.0, 30.0, 31.0, 30.0, 31.0];

/// Representative mid-month day-of-year (1..=365).
const MONTH_MID_DOY: [f64; 12] = [17.0, 47.0, 75.0, 105.0, 135.0, 162.0, 198.0, 228.0, 258.0, 288.0, 318.0, 344.0];

/// Default temperate reference latitude (London, degrees north).
pub const DEFAULT_LATITUDE_DEG: f64 = 51.5;
/// Default temperate reference longitude (London, degrees east).
pub const DEFAULT_LONGITUDE_DEG: f64 = -0.1;
/// Default glazing Solar Heat Gain Coefficient when unset on `Opening`, `Product`, and glass `Material`.
pub const DEFAULT_SHGC: f64 = 0.55;
/// Default opaque exterior surface solar absorptance when unset on `Material`.
pub const DEFAULT_SOLAR_ABSORPTANCE: f64 = 0.60;
/// Default exterior wall U-value (W/m²K) when conductivities are absent.
pub const DEFAULT_WALL_U: f64 = 0.35;
/// Default roof U-value (W/m²K) when conductivities are absent.
pub const DEFAULT_ROOF_U: f64 = 0.20;
/// Default ground floor slab U-value (W/m²K) when conductivities are absent.
pub const DEFAULT_GROUND_FLOOR_U: f64 = 0.22;
/// Default window U-value (W/m²K) when unset.
pub const DEFAULT_WINDOW_U: f64 = 1.40;
/// Default exterior door U-value (W/m²K) when unset.
pub const DEFAULT_DOOR_U: f64 = 1.80;
/// Ground thermal resistance added beneath ground-contact slabs (m²K/W).
pub const GROUND_RESISTANCE: f64 = 1.50;
/// Exterior surface heat transfer resistance (m²K/W).
pub const R_SE: f64 = 0.04;
/// Default air-change rate (h⁻¹) for natural/balanced ventilation and infiltration.
pub const DEFAULT_ACH: f64 = 0.5;
/// Volumetric heat capacity factor of air: `ρ·c_p / 3600` (W·h / (m³·K)).
pub const AIR_HEAT_CAP: f64 = 0.34;
/// Indoor heating setpoint (°C).
pub const T_HEAT_SETPOINT_C: f64 = 20.0;
/// Indoor cooling setpoint (°C).
pub const T_COOL_SETPOINT_C: f64 = 25.0;
/// Internal heat gain density for heating/cooling monthly balance (W/m²).
pub const INTERNAL_GAIN_W_M2: f64 = 4.0;
/// Peak internal heat gain density for peak cooling load (W/m²).
pub const PEAK_INTERNAL_GAIN_W_M2: f64 = 6.0;
/// ISO 13790 utilization-factor numerical parameter `a` (typical medium thermal mass).
pub const ISO_UTIL_A: f64 = 3.0;
/// Ground albedo for reflected solar irradiation on tilted/vertical surfaces.
pub const GROUND_ALBEDO: f64 = 0.20;
/// Linear thermal transmittance ψ for slab–wall junctions (W/m·K).
pub const PSI_SLAB_WALL: f64 = 0.08;
/// Linear thermal transmittance ψ for roof–wall junctions (W/m·K).
pub const PSI_ROOF_WALL: f64 = 0.06;
/// Linear thermal transmittance ψ for exterior wall corners (W/m·K).
pub const PSI_CORNER: f64 = 0.05;
/// Linear thermal transmittance ψ for exterior window/door perimeters (W/m·K).
pub const PSI_OPENING: f64 = 0.04;

/// The `energy` trade engine.
#[derive(Debug, Clone, Copy, Default)]
pub struct EnergyEngine;

impl EnergyEngine {
    pub fn new() -> Self {
        EnergyEngine
    }
}

impl TradeEngine for EnergyEngine {
    fn name(&self) -> &str {
        "energy"
    }

    fn solve(&self, ctx: &EngineContext<'_>) -> Result<Json, EngineError> {
        Ok(build_energy_model(ctx).solve_json())
    }

    fn metrics(&self, result: &Json) -> Vec<Metric> {
        let heating_kwh_m2 = result
            .get("heating_kwh_m2")
            .and_then(Json::as_f64)
            .filter(|x| x.is_finite())
            .unwrap_or(0.0);
        vec![Metric { key: "heating_kwh_m2".to_string(), value: heating_kwh_m2 }]
    }
}

/// Site location and synthesized monthly climate profile.
#[derive(Debug, Clone, PartialEq)]
pub struct SiteClimate {
    pub name: String,
    pub latitude_deg: f64,
    pub longitude_deg: f64,
    /// True North rotation CCW from model `+y` (radians).
    pub true_north_rad: f64,
    pub monthly_temp_c: [f64; 12],
    pub hdd_k_days: f64,
    pub cdd_k_days: f64,
    pub t_design_winter_c: f64,
    pub t_design_summer_c: f64,
    pub t_indoor_heat_c: f64,
    pub t_indoor_cool_c: f64,
}

impl SiteClimate {
    /// Builds a latitude-dependent quasi-steady climate profile anchored to temperate London at 51.5°N.
    pub fn from_location(name: String, latitude_deg: f64, longitude_deg: f64, true_north_rad: f64) -> Self {
        let lat = latitude_deg.clamp(-85.0, 85.0);
        let abs_lat = lat.abs();
        let abs_rad = abs_lat.to_radians();

        // Smooth annual mean outdoor temperature anchored at ~27°C equator, ~10.8°C at 51.5°N, ~-10°C arctic.
        let t_mean = 27.0 - 30.0 * abs_rad.sin().powf(1.65);
        // Smooth seasonal amplitude (~2°C equator, ~6.8°C maritime 51.5°N, ~12°C sub-polar).
        let amp = 1.5 + 10.5 * (abs_lat / 70.0).clamp(0.0, 1.0).powf(1.25);
        // Peak warmth occurs near mid-July (month index 6.0) in NH, mid-January (0.0) in SH.
        let peak_month = if lat >= 0.0 { 6.0 } else { 0.0 };

        let mut monthly_temp_c = [0.0; 12];
        let mut hdd = 0.0;
        let mut cdd = 0.0;
        let mut t_min = f64::INFINITY;
        let mut t_max = f64::NEG_INFINITY;
        for (m, slot) in monthly_temp_c.iter_mut().enumerate() {
            let t = t_mean + amp * (2.0 * PI * (m as f64 - peak_month) / 12.0).cos();
            *slot = t;
            t_min = t_min.min(t);
            t_max = t_max.max(t);
            hdd += (T_HEAT_SETPOINT_C - t).max(0.0) * MONTH_DAYS[m];
            cdd += (t - T_COOL_SETPOINT_C).max(0.0) * MONTH_DAYS[m];
        }

        SiteClimate {
            name,
            latitude_deg: lat,
            longitude_deg: longitude_deg.clamp(-180.0, 180.0),
            true_north_rad: if true_north_rad.is_finite() { true_north_rad } else { 0.0 },
            monthly_temp_c,
            hdd_k_days: hdd,
            cdd_k_days: cdd,
            t_design_winter_c: t_min - 7.0,
            t_design_summer_c: t_max + 10.0,
            t_indoor_heat_c: T_HEAT_SETPOINT_C,
            t_indoor_cool_c: T_COOL_SETPOINT_C,
        }
    }

    /// Converts a model-space outward azimuth (radians CW from model `+y`) to geographic azimuth
    /// (radians CW from True North).
    ///
    /// Per `spec/schema.md`, True North is rotated CCW from model `+y` by `true_north_angle`.
    /// Therefore model `+y` lies at geographic azimuth `+true_north_angle` CW from True North.
    pub fn to_true_azimuth(&self, model_azimuth_rad: f64) -> f64 {
        (model_azimuth_rad + self.true_north_rad).rem_euclid(2.0 * PI)
    }

    /// Monthly solar irradiation (kWh/m²) incident on a plane with geographic azimuth
    /// `azimuth_true_rad` (CW from True North) and tilt `tilt_rad` (`0` = horizontal, `π/2` = vertical).
    pub fn monthly_irradiation_kwh_m2(&self, azimuth_true_rad: f64, tilt_rad: f64) -> [f64; 12] {
        let lat_rad = self.latitude_deg.to_radians();
        let sin_lat = lat_rad.sin();
        let cos_lat = lat_rad.cos();
        let sin_tilt = tilt_rad.sin();
        let cos_tilt = tilt_rad.cos();
        // Atmospheric clearness adjustment matching UK/European annual GHI (~1000 kWh/m² at 51.5°N).
        let clearness = (0.58 - 0.14 * (self.latitude_deg.abs() / 60.0).clamp(0.0, 1.0)).clamp(0.38, 0.62);
        let diffuse_frac = (0.48 + 0.12 * (self.latitude_deg.abs() / 60.0).clamp(0.0, 1.0)).clamp(0.28, 0.62);

        let mut out = [0.0; 12];
        for m in 0..12 {
            let doy = MONTH_MID_DOY[m];
            let decl = (23.44_f64.to_radians()) * (2.0 * PI * (284.0 + doy) / 365.0).sin();
            let sin_d = decl.sin();
            let cos_d = decl.cos();
            // Extraterrestrial normal irradiance (W/m²) with orbital eccentricity.
            let i_ext = 1361.0 * (1.0 + 0.033 * (2.0 * PI * doy / 365.0).cos());

            let mut day_kwh_m2 = 0.0;
            // Integrate across 24 solar hours in 0.5 h steps for smooth low-latitude and polar curves.
            let dt_h = 0.5;
            let steps = 48usize;
            for step in 0..steps {
                let hour = (step as f64 + 0.5) * dt_h;
                let h_angle = ((hour - 12.0) * 15.0).to_radians();
                let sin_el = sin_lat * sin_d + cos_lat * cos_d * h_angle.cos();
                if sin_el <= 0.01 {
                    continue;
                }
                let el = sin_el.asin();
                let cos_el = el.cos().max(1e-6);

                // Standard solar azimuth CW from True North (0 = North, π/2 = East, π = South, 3π/2 = West).
                let sin_az = -cos_d * h_angle.sin() / cos_el;
                let cos_az = (sin_d - sin_lat * sin_el) / (cos_lat * cos_el);
                let sun_az = sin_az.atan2(cos_az).rem_euclid(2.0 * PI);

                // Kasten-Young air mass approximation (simple capped optical path).
                let am = (1.0 / (sin_el + 0.05)).clamp(1.0, 20.0);
                let tau_beam = 0.72_f64.powf(am.powf(0.678)) * (clearness / 0.46);
                let i_ghi = (i_ext * sin_el * tau_beam.clamp(0.05, 0.85)).max(0.0);
                let i_dhi = i_ghi * diffuse_frac;
                let i_bhi = (i_ghi - i_dhi).max(0.0);
                let i_dni = i_bhi / sin_el;

                // Incidence angle cosine on the receiving surface.
                let cos_inc = (sin_el * cos_tilt + cos_el * sin_tilt * (sun_az - azimuth_true_rad).cos()).max(0.0);
                let i_beam = i_dni * cos_inc;
                let i_diff = i_dhi * 0.5 * (1.0 + cos_tilt);
                let i_refl = i_ghi * GROUND_ALBEDO * 0.5 * (1.0 - cos_tilt);
                day_kwh_m2 += (i_beam + i_diff + i_refl) * dt_h / 1000.0;
            }
            out[m] = day_kwh_m2 * MONTH_DAYS[m];
        }
        out
    }

    /// Peak summer solar irradiance (W/m²) on a plane for peak cooling load estimation.
    pub fn peak_irradiance_w_m2(&self, azimuth_true_rad: f64, tilt_rad: f64) -> f64 {
        let lat_rad = self.latitude_deg.to_radians();
        let peak_doy = if self.latitude_deg >= 0.0 { 172.0 } else { 355.0 };
        let decl = (23.44_f64.to_radians()) * (2.0 * PI * (284.0 + peak_doy) / 365.0).sin();
        let (sin_lat, cos_lat, sin_d, cos_d) = (lat_rad.sin(), lat_rad.cos(), decl.sin(), decl.cos());
        let (sin_tilt, cos_tilt) = (tilt_rad.sin(), tilt_rad.cos());

        let mut best = 0.0_f64;
        for step in 0..48 {
            let hour = (step as f64 + 0.5) * 0.5;
            let h_angle = ((hour - 12.0) * 15.0).to_radians();
            let sin_el = sin_lat * sin_d + cos_lat * cos_d * h_angle.cos();
            if sin_el <= 0.02 {
                continue;
            }
            let el = sin_el.asin();
            let cos_el = el.cos().max(1e-6);
            let sin_az = -cos_d * h_angle.sin() / cos_el;
            let cos_az = (sin_d - sin_lat * sin_el) / (cos_lat * cos_el);
            let sun_az = sin_az.atan2(cos_az).rem_euclid(2.0 * PI);
            let am = (1.0 / (sin_el + 0.05)).clamp(1.0, 20.0);
            let i_dni = 980.0 * 0.72_f64.powf(am.powf(0.678));
            let i_dhi = 140.0 * sin_el;
            let i_ghi = i_dni * sin_el + i_dhi;
            let cos_inc = (sin_el * cos_tilt + cos_el * sin_tilt * (sun_az - azimuth_true_rad).cos()).max(0.0);
            let total = i_dni * cos_inc + i_dhi * 0.5 * (1.0 + cos_tilt) + i_ghi * GROUND_ALBEDO * 0.5 * (1.0 - cos_tilt);
            best = best.max(total);
        }
        best
    }
}

/// One layer in an opaque thermal construction (consumed by `gbXML` export).
#[derive(Debug, Clone, PartialEq)]
pub struct ThermalLayer {
    pub material: String,
    pub thickness_m: f64,
    pub conductivity: Option<f64>,
    pub density: Option<f64>,
}

/// One thermal opening (window or exterior door).
#[derive(Debug, Clone, PartialEq)]
pub struct ThermalOpening {
    pub id: String,
    pub tag: String,
    pub host_wall: String,
    pub host_wall_id: EntityId,
    pub zone_room: Option<String>,
    /// `"window"` or `"door"`.
    pub kind: String,
    pub width_m: f64,
    pub height_m: f64,
    pub sill_m: f64,
    pub area_m2: f64,
    pub u_value: f64,
    pub shgc: f64,
    pub shading_factor: f64,
    pub azimuth_model_rad: f64,
    pub azimuth_true_rad: f64,
    pub perimeter_m: f64,
    pub solar_gain_kwh: f64,
}

/// One thermal envelope surface (wall, roof plane, or ground slab).
#[derive(Debug, Clone, PartialEq)]
pub struct ThermalSurface {
    pub id: String,
    pub kind: String,
    pub zone_room: Option<String>,
    pub is_exterior: bool,
    pub gross_area_m2: f64,
    pub net_area_m2: f64,
    pub u_value: f64,
    pub solar_absorptance: f64,
    /// Outward azimuth in geographic frame (CW from True North, radians).
    pub azimuth_true_rad: f64,
    /// Tilt from horizontal (`0` = flat roof, `π/2` = vertical wall, `π` = ground floor).
    pub tilt_rad: f64,
    pub layers: Vec<ThermalLayer>,
}

/// Aggregated EN ISO 14683 linear thermal bridge lengths and heat-loss coefficient (W/K).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThermalBridges {
    pub slab_wall_length_m: f64,
    pub roof_wall_length_m: f64,
    pub corner_length_m: f64,
    pub opening_perimeter_m: f64,
    pub total_w_k: f64,
}

/// Thermal balance result for one room/zone.
#[derive(Debug, Clone, PartialEq)]
pub struct ZoneThermal {
    pub room: String,
    pub level: String,
    pub space: Option<String>,
    pub space_name: Option<String>,
    pub floor_area_m2: f64,
    pub volume_m3: f64,
    pub boundary: Vec<[f64; 2]>,
    pub ht_envelope_w_k: f64,
    pub ht_vent_w_k: f64,
    pub ht_bridges_w_k: f64,
    pub heating_kwh: f64,
    pub cooling_kwh: f64,
    pub heating_kwh_m2: f64,
    pub cooling_kwh_m2: f64,
    pub peak_heating_w: f64,
    pub peak_cooling_w: f64,
    pub solar_gain_kwh: f64,
}

/// Complete analytical building thermal model produced by [`build_energy_model`].
#[derive(Debug, Clone, PartialEq)]
pub struct EnergyModel {
    pub site: SiteClimate,
    pub surfaces: Vec<ThermalSurface>,
    pub openings: Vec<ThermalOpening>,
    pub zones: Vec<ZoneThermal>,
    pub thermal_bridges: ThermalBridges,
    pub total_floor_area_m2: f64,
    pub heating_kwh_m2: f64,
    pub cooling_kwh_m2: f64,
    pub peak_heating_w: f64,
    pub peak_cooling_w: f64,
    pub solar_gain_kwh: f64,
    pub thermal_bridges_w_k: f64,
}

impl EnergyModel {
    /// Serializes the model to the canonical `bim solve --trade energy --json` schema (`spec/cli.md`).
    pub fn solve_json(&self) -> Json {
        let zones: Vec<Json> = self
            .zones
            .iter()
            .map(|z| {
                json!({
                    "room": z.room,
                    "heating_kwh_m2": num(z.heating_kwh_m2),
                    "cooling_kwh_m2": num(z.cooling_kwh_m2),
                    "peak_heating_w": num(z.peak_heating_w),
                    "peak_cooling_w": num(z.peak_cooling_w),
                    "solar_gain_kwh": num(z.solar_gain_kwh),
                })
            })
            .collect();
        json!({
            "heating_kwh_m2": num(self.heating_kwh_m2),
            "cooling_kwh_m2": num(self.cooling_kwh_m2),
            "peak_heating_w": num(self.peak_heating_w),
            "peak_cooling_w": num(self.peak_cooling_w),
            "solar_gain_kwh": num(self.solar_gain_kwh),
            "thermal_bridges_w_k": num(self.thermal_bridges_w_k),
            "zones": zones,
        })
    }
}

/// Builds the analytical [`EnergyModel`] for the document in `ctx`.
pub fn build_energy_model(ctx: &EngineContext<'_>) -> EnergyModel {
    let doc = ctx.document();
    let model = ctx.model();
    let ents = ctx.entities();
    let names: BTreeMap<EntityId, &str> = ents.iter().map(|(n, e)| (e.id, n.as_str())).collect();
    let by_id: BTreeMap<EntityId, &Entity> = ents.iter().map(|(_, e)| (e.id, *e)).collect();

    let site = read_site_climate(&ents);
    let levels = read_levels(&ents, model);
    let min_level_z = levels.iter().map(|l| l.elevation).min_by(f64::total_cmp).unwrap_or(0.0);
    let max_level_z = levels.iter().map(|l| l.elevation).max_by(f64::total_cmp).unwrap_or(0.0);
    let level_z_map: BTreeMap<EntityId, f64> = levels.iter().map(|l| (l.id, l.elevation)).collect();

    // Build wall geometry + rooms using the exact same arrangement as bim-arch.
    let wall_geom_map: BTreeMap<EntityId, &bim_model::WallGeom> = model.walls.iter().map(|w| (w.id, w)).collect();
    let walls: Vec<WallRec> = ents
        .iter()
        .filter(|(_, e)| e.kind == "Wall")
        .filter_map(|(name, e)| {
            let wg = wall_geom_map.get(&e.id)?;
            let level = ref_id(doc, e, "level", "Level")?;
            let a = [resolved_num(model, e, "x1")?, resolved_num(model, e, "y1")?];
            let b = [resolved_num(model, e, "x2")?, resolved_num(model, e, "y2")?];
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            if len <= JOIN_TOL {
                return None;
            }
            let h = resolved_num(model, e, "height").unwrap_or_else(|| {
                if len > 0.0 {
                    wg.side_area / len
                } else {
                    2.7
                }
            });
            let (u_val, solar_abs, layers) = wall_thermal_props(doc, e, wg);
            Some(WallRec {
                id: e.id,
                name: name.clone(),
                level,
                a,
                b,
                len,
                height: h.max(0.0),
                thickness: wg.thickness,
                side_area: wg.side_area.max(0.0),
                u_value: u_val,
                solar_absorptance: solar_abs,
                layers,
                joins: wg.joins,
                base_z: level_z_map.get(&level).copied().unwrap_or(0.0) + get_num(e, "base_offset").unwrap_or(0.0),
            })
        })
        .collect();
    let wall_idx_by_id: BTreeMap<EntityId, usize> = walls.iter().enumerate().map(|(i, w)| (w.id, i)).collect();

    // Room extraction matching bim-arch's ordering (`<level>/<n>`).
    let arch_rooms = ArchEngine::new()
        .solve(ctx)
        .ok()
        .and_then(|v| v.get("rooms").cloned())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    let arch_room_map: BTreeMap<String, &Json> = arch_rooms
        .iter()
        .filter_map(|r| Some((r.get("id")?.as_str()?.to_string(), r)))
        .collect();

    let mut zone_recs: Vec<ZoneRec> = Vec::new();
    let mut internal_walls: BTreeSet<EntityId> = BTreeSet::new();
    let mut exterior_wall_normals: BTreeMap<EntityId, ([f64; 2], f64)> = BTreeMap::new(); // (normal, length)

    for level in &levels {
        let segs: Vec<Segment> = walls
            .iter()
            .enumerate()
            .filter(|(_, w)| w.level == level.id)
            .map(|(i, w)| Segment { a: w.a, b: w.b, owner: i })
            .collect();
        let mut raw_rooms: Vec<(Vec<[f64; 2]>, f64, [f64; 2])> = Vec::new();
        let mut face_edges: Vec<RoomFaceEdge> = Vec::new();
        for face in bounded_faces(&segs, JOIN_TOL) {
            let half: Vec<f64> = face.owners.iter().map(|&i| walls[i].thickness / 2.0).collect();
            let Some(boundary) = rooms::inner_polygon(&face.vertices, &half) else { continue };
            let area = rooms::area(&boundary);
            if !(area > 0.0 && area.is_finite()) {
                continue;
            }
            let r_idx = raw_rooms.len();
            let n = face.vertices.len();
            for k in 0..n {
                let va = face.vertices[k];
                let vb = face.vertices[(k + 1) % n];
                let w = &walls[face.owners[k]];
                let (start, end) = rooms::project_edge_onto_wall(w.a, w.b, va, vb).unwrap_or((0.0, 0.0));
                face_edges.push(RoomFaceEdge {
                    wall: w.id,
                    half: w.thickness / 2.0,
                    room: r_idx,
                    a: va,
                    b: vb,
                    start,
                    end,
                });
            }
            raw_rooms.push((boundary.clone(), area, rooms::centroid(&boundary)));
        }

        let boundaries: Vec<Vec<[f64; 2]>> = raw_rooms.iter().map(|(b, _, _)| b.clone()).collect();
        let (spans_per_room, lvl_internal) = rooms::classify_level_wall_spans(raw_rooms.len(), &boundaries, &face_edges, JOIN_TOL);
        internal_walls.extend(lvl_internal);

        // Compute outward normal per exterior face edge (right-hand normal of CCW room edge).
        for (r_idx, spans) in spans_per_room.iter().enumerate() {
            for sp in spans {
                if !sp.exterior {
                    continue;
                }
                if let Some(edge) = face_edges.iter().find(|fe| fe.room == r_idx && fe.wall == sp.wall) {
                    let dx = edge.b[0] - edge.a[0];
                    let dy = edge.b[1] - edge.a[1];
                    let l = dx.hypot(dy);
                    if l > JOIN_TOL {
                        let normal = [dy / l, -dx / l];
                        let span_len = (sp.end - sp.start).abs();
                        exterior_wall_normals
                            .entry(sp.wall)
                            .and_modify(|entry| {
                                if span_len > entry.1 {
                                    *entry = (normal, span_len);
                                }
                            })
                            .or_insert((normal, span_len));
                    }
                }
            }
        }

        // Order rooms identically to bim-arch (`x`, then `y` within 1e-6).
        let mut ordered: Vec<(Vec<[f64; 2]>, [f64; 2], Vec<WallSpan>)> = raw_rooms
            .into_iter()
            .zip(spans_per_room)
            .map(|((b, _, c), sp)| (b, c, sp))
            .collect();
        ordered.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]).then(a.1[1].total_cmp(&b.1[1])));
        let mut run_start = 0;
        for i in 1..=ordered.len() {
            if i == ordered.len() || ordered[i].1[0] - ordered[i - 1].1[0] > 1e-6 {
                ordered[run_start..i].sort_by(|a, b| a.1[1].total_cmp(&b.1[1]));
                run_start = i;
            }
        }

        for (idx, (boundary, _, wall_spans)) in ordered.into_iter().enumerate() {
            let room_id = format!("{}/{}", level.name, idx + 1);
            let arch_entry = arch_room_map.get(&room_id).copied();
            let area = arch_entry
                .and_then(|r| r.get("area").and_then(Json::as_f64))
                .unwrap_or_else(|| rooms::area(&boundary));
            let vol = arch_entry
                .and_then(|r| r.get("volume").and_then(Json::as_f64))
                .unwrap_or_else(|| area * default_room_height(&walls, &wall_spans));
            let space = arch_entry.and_then(|r| r.get("space").and_then(Json::as_str).map(str::to_string));
            let space_name = arch_entry.and_then(|r| r.get("space_name").and_then(Json::as_str).map(str::to_string));
            let is_ground = (level.elevation - min_level_z).abs() <= 0.5;
            let is_top = (level.elevation - max_level_z).abs() <= 0.5;

            zone_recs.push(ZoneRec {
                room: room_id,
                level_name: level.name.clone(),
                space,
                space_name,
                boundary,
                floor_area: area.max(0.0),
                volume: vol.max(0.0),
                wall_spans,
                is_ground,
                is_top,
                h_tr: 0.0,
                h_ve: AIR_HEAT_CAP * DEFAULT_ACH * vol.max(0.0),
                h_tb: 0.0,
                monthly_sol_kwh: [0.0; 12],
                peak_sol_w: 0.0,
                total_sol_kwh: 0.0,
            });
        }
    }

    // Opening tags & roof overhang bounds for shading estimation.
    let opening_tags = bim_arch::opening_tags(doc);
    let roof_planes = read_roof_planes(&ents, doc, &level_z_map);
    let ground_slab_u = read_ground_slab_u(&ents, doc, min_level_z);

    let mut surfaces: Vec<ThermalSurface> = Vec::new();
    let mut openings: Vec<ThermalOpening> = Vec::new();

    // Exterior openings indexed by host wall.
    let mut opening_area_by_wall: BTreeMap<EntityId, f64> = BTreeMap::new();
    let mut env_openings_perimeter_m = 0.0;
    let mut env_ht_openings = 0.0;
    let mut env_sol_kwh_monthly = [0.0; 12];
    let mut env_peak_sol_w = 0.0;

    // Build exterior openings first so wall net areas can subtract opening areas cleanly.
    for (op_name, e) in &ents {
        if e.kind != "Opening" {
            continue;
        }
        let Some(host_id) = ref_id(doc, e, "host", "Wall") else { continue };
        if internal_walls.contains(&host_id) {
            continue;
        }
        let Some(&wi) = wall_idx_by_id.get(&host_id) else { continue };
        let wall = &walls[wi];
        let kind = get_eff_text(doc, e, "kind").unwrap_or("door");
        let (Some(offset), Some(width), Some(height)) = (
            get_eff_num(doc, e, "offset"),
            get_eff_num(doc, e, "width"),
            get_eff_num(doc, e, "height"),
        ) else {
            continue;
        };
        if !(width > 0.0 && height > 0.0) {
            continue;
        }
        let sill = get_eff_num(doc, e, "sill").unwrap_or(0.0);
        let area = width * height;
        let perimeter = 2.0 * (width + height);

        let normal = exterior_normal(wall, &exterior_wall_normals);
        let az_model = normal[0].atan2(normal[1]).rem_euclid(2.0 * PI);
        let az_true = site.to_true_azimuth(az_model);

        let u_val = get_eff_num(doc, e, "u_value").unwrap_or(if kind == "window" {
            DEFAULT_WINDOW_U
        } else {
            DEFAULT_DOOR_U
        });
        let shgc = if kind == "window" {
            opening_shgc(doc, e).unwrap_or(DEFAULT_SHGC)
        } else {
            let glz_ratio = get_eff_num(doc, e, "glazing_ratio").unwrap_or(0.0).clamp(0.0, 1.0);
            if glz_ratio > 0.0 {
                glz_ratio * opening_shgc(doc, e).unwrap_or(DEFAULT_SHGC)
            } else {
                0.0
            }
        };

        // Compute opening centre in plan for roof overhang shading & zone matching.
        let along = (offset + 0.5 * width).clamp(0.0, wall.len);
        let ux = (wall.b[0] - wall.a[0]) / wall.len;
        let uy = (wall.b[1] - wall.a[1]) / wall.len;
        let op_xy = [wall.a[0] + along * ux, wall.a[1] + along * uy];
        let head_z = wall.base_z + sill + height;
        let shading = overhang_shading_factor(op_xy, normal, head_z, &roof_planes);

        // Find owning zone using host wall exterior span overlap.
        let zone_idx = find_zone_for_opening(&zone_recs, wall.id, offset, width);
        let zone_room = zone_idx.map(|i| zone_recs[i].room.clone());

        let irr = site.monthly_irradiation_kwh_m2(az_true, PI / 2.0);
        let mut op_sol_monthly = [0.0; 12];
        let mut op_sol_annual = 0.0;
        for m in 0..12 {
            let g = area * shgc * shading * irr[m];
            op_sol_monthly[m] = g;
            op_sol_annual += g;
            env_sol_kwh_monthly[m] += g;
        }
        let op_peak_sol = area * shgc * shading * site.peak_irradiance_w_m2(az_true, PI / 2.0);
        env_peak_sol_w += op_peak_sol;
        env_ht_openings += u_val * area;
        env_openings_perimeter_m += perimeter;
        *opening_area_by_wall.entry(wall.id).or_insert(0.0) += area;

        if let Some(zi) = zone_idx {
            let z = &mut zone_recs[zi];
            z.h_tr += u_val * area;
            z.h_tb += PSI_OPENING * perimeter;
            for m in 0..12 {
                z.monthly_sol_kwh[m] += op_sol_monthly[m];
            }
            z.peak_sol_w += op_peak_sol;
            z.total_sol_kwh += op_sol_annual;
        }

        openings.push(ThermalOpening {
            id: op_name.clone(),
            tag: opening_tags.get(&e.id).cloned().unwrap_or_default(),
            host_wall: wall.name.clone(),
            host_wall_id: wall.id,
            zone_room,
            kind: kind.to_string(),
            width_m: width,
            height_m: height,
            sill_m: sill,
            area_m2: area,
            u_value: u_val,
            shgc,
            shading_factor: shading,
            azimuth_model_rad: az_model,
            azimuth_true_rad: az_true,
            perimeter_m: perimeter,
            solar_gain_kwh: op_sol_annual,
        });
    }

    // Track thermal bridge lengths.
    let mut tb = ThermalBridges {
        opening_perimeter_m: env_openings_perimeter_m,
        ..ThermalBridges::default()
    };
    let mut env_ht_walls = 0.0;
    let mut corner_heights: BTreeMap<[i64; 3], f64> = BTreeMap::new(); // quantized endpoint -> max wall height

    // Exterior walls: surface emission, opaque heat loss, solar-air gains, and junction bridges.
    for wall in &walls {
        let is_ext = !internal_walls.contains(&wall.id);
        let normal = exterior_normal(wall, &exterior_wall_normals);
        let az_model = normal[0].atan2(normal[1]).rem_euclid(2.0 * PI);
        let az_true = site.to_true_azimuth(az_model);

        let gross_area = wall.len * wall.height;
        let op_area = opening_area_by_wall.get(&wall.id).copied().unwrap_or(0.0);
        // Compiled `side_area` already subtracts opening cutouts when openings compile cleanly.
        let net_area = wall.side_area.min((gross_area - op_area).max(0.0)).max(0.0);

        if is_ext {
            let irr = site.monthly_irradiation_kwh_m2(az_true, PI / 2.0);
            let mut wall_sol_monthly = [0.0; 12];
            let mut wall_sol_annual = 0.0;
            for m in 0..12 {
                // EN ISO 13790 opaque solar-air heat gain contribution: A · α · U · R_se · I
                let g = net_area * wall.solar_absorptance * wall.u_value * R_SE * irr[m];
                wall_sol_monthly[m] = g;
                wall_sol_annual += g;
                env_sol_kwh_monthly[m] += g;
            }
            let wall_peak_sol =
                net_area * wall.solar_absorptance * wall.u_value * R_SE * site.peak_irradiance_w_m2(az_true, PI / 2.0);
            env_peak_sol_w += wall_peak_sol;
            env_ht_walls += wall.u_value * net_area;

            let is_ground_wall = (wall.base_z - min_level_z).abs() <= 0.5;
            let is_top_wall = (wall.base_z - max_level_z).abs() <= 0.5 || !roof_planes.is_empty() && (wall.base_z + wall.height >= max_level_z - 0.5);
            if is_ground_wall {
                tb.slab_wall_length_m += wall.len;
            }
            if is_top_wall {
                tb.roof_wall_length_m += wall.len;
            }
            // Count vertical external corners at L-joins connecting two exterior walls.
            for (end_idx, join) in wall.joins.iter().enumerate() {
                if let Some(bim_model::Join::L(other)) = join {
                    if !internal_walls.contains(other) {
                        let p = if end_idx == 0 { wall.a } else { wall.b };
                        let key = [
                            (p[0] * 1000.0).round() as i64,
                            (p[1] * 1000.0).round() as i64,
                            (wall.base_z * 1000.0).round() as i64,
                        ];
                        corner_heights
                            .entry(key)
                            .and_modify(|h| *h = h.max(wall.height))
                            .or_insert(wall.height);
                    }
                }
            }

            // Allocate wall area & solar-air gain across zones bounding this exterior wall.
            let zone_shares = zone_wall_shares(&zone_recs, wall.id, wall.len);
            for (zi, frac) in &zone_shares {
                let z = &mut zone_recs[*zi];
                z.h_tr += wall.u_value * net_area * frac;
                if is_ground_wall {
                    z.h_tb += PSI_SLAB_WALL * wall.len * frac;
                }
                if is_top_wall {
                    z.h_tb += PSI_ROOF_WALL * wall.len * frac;
                }
                for m in 0..12 {
                    z.monthly_sol_kwh[m] += wall_sol_monthly[m] * frac;
                }
                z.peak_sol_w += wall_peak_sol * frac;
                z.total_sol_kwh += wall_sol_annual * frac;
            }

            surfaces.push(ThermalSurface {
                id: wall.name.clone(),
                kind: "ExteriorWall".to_string(),
                zone_room: zone_shares.first().map(|(zi, _)| zone_recs[*zi].room.clone()),
                is_exterior: true,
                gross_area_m2: gross_area,
                net_area_m2: net_area,
                u_value: wall.u_value,
                solar_absorptance: wall.solar_absorptance,
                azimuth_true_rad: az_true,
                tilt_rad: PI / 2.0,
                layers: wall.layers.clone(),
            });
        } else {
            surfaces.push(ThermalSurface {
                id: wall.name.clone(),
                kind: "InteriorWall".to_string(),
                zone_room: None,
                is_exterior: false,
                gross_area_m2: gross_area,
                net_area_m2: net_area,
                u_value: wall.u_value,
                solar_absorptance: wall.solar_absorptance,
                azimuth_true_rad: az_true,
                tilt_rad: PI / 2.0,
                layers: wall.layers.clone(),
            });
        }
    }
    tb.corner_length_m = corner_heights.values().sum();

    // Distribute corner bridge loss proportionally to ground/envelope zones.
    let total_corner_w_k = PSI_CORNER * tb.corner_length_m;
    let total_zone_area: f64 = zone_recs.iter().map(|z| z.floor_area).sum();
    if total_zone_area > 0.0 && total_corner_w_k > 0.0 {
        for z in &mut zone_recs {
            z.h_tb += total_corner_w_k * (z.floor_area / total_zone_area);
        }
    }

    // Roof planes: heat loss & solar-air gain.
    let mut env_ht_roofs = 0.0;
    for rp in &roof_planes {
        let az_true = site.to_true_azimuth(rp.azimuth_model_rad);
        let tilt = rp.slope.atan();
        let irr = site.monthly_irradiation_kwh_m2(az_true, tilt);
        let mut rp_sol_monthly = [0.0; 12];
        let mut rp_sol_annual = 0.0;
        for m in 0..12 {
            let g = rp.sloped_area * rp.solar_absorptance * rp.u_value * R_SE * irr[m];
            rp_sol_monthly[m] = g;
            rp_sol_annual += g;
            env_sol_kwh_monthly[m] += g;
        }
        let rp_peak_sol = rp.sloped_area * rp.solar_absorptance * rp.u_value * R_SE * site.peak_irradiance_w_m2(az_true, tilt);
        env_peak_sol_w += rp_peak_sol;
        env_ht_roofs += rp.u_value * rp.sloped_area;

        let top_area: f64 = zone_recs.iter().filter(|z| z.is_top).map(|z| z.floor_area).sum();
        if top_area > 0.0 {
            for z in zone_recs.iter_mut().filter(|z| z.is_top) {
                let frac = z.floor_area / top_area;
                z.h_tr += rp.u_value * rp.sloped_area * frac;
                for m in 0..12 {
                    z.monthly_sol_kwh[m] += rp_sol_monthly[m] * frac;
                }
                z.peak_sol_w += rp_peak_sol * frac;
                z.total_sol_kwh += rp_sol_annual * frac;
            }
        }
        surfaces.push(ThermalSurface {
            id: rp.name.clone(),
            kind: "Roof".to_string(),
            zone_room: None,
            is_exterior: true,
            gross_area_m2: rp.sloped_area,
            net_area_m2: rp.sloped_area,
            u_value: rp.u_value,
            solar_absorptance: rp.solar_absorptance,
            azimuth_true_rad: az_true,
            tilt_rad: tilt,
            layers: rp.layers.clone(),
        });
    }

    // Ground slabs.
    let mut env_ht_floors = 0.0;
    for (_, e) in &ents {
        if e.kind != "Slab" {
            continue;
        }
        let Some(lz) = ref_id(doc, e, "level", "Level").and_then(|l| level_z_map.get(&l).copied()) else {
            continue;
        };
        if (lz - min_level_z).abs() > 0.5 {
            continue;
        }
        let area = model.slabs.iter().find(|s| s.id == e.id).map(|s| s.area).unwrap_or(0.0);
        if area <= 0.0 {
            continue;
        }
        let u = ground_slab_u_for(doc, e).unwrap_or(ground_slab_u);
        env_ht_floors += u * area;
        surfaces.push(ThermalSurface {
            id: names.get(&e.id).copied().unwrap_or("slab").to_string(),
            kind: "SlabOnGrade".to_string(),
            zone_room: None,
            is_exterior: true,
            gross_area_m2: area,
            net_area_m2: area,
            u_value: u,
            solar_absorptance: 0.0,
            azimuth_true_rad: 0.0,
            tilt_rad: PI,
            layers: slab_layers(doc, e),
        });
    }
    let ground_area: f64 = zone_recs.iter().filter(|z| z.is_ground).map(|z| z.floor_area).sum();
    if ground_area > 0.0 && env_ht_floors > 0.0 {
        for z in zone_recs.iter_mut().filter(|z| z.is_ground) {
            z.h_tr += env_ht_floors * (z.floor_area / ground_area);
        }
    }

    tb.total_w_k = PSI_SLAB_WALL * tb.slab_wall_length_m
        + PSI_ROOF_WALL * tb.roof_wall_length_m
        + PSI_CORNER * tb.corner_length_m
        + PSI_OPENING * tb.opening_perimeter_m;

    // Solve monthly thermal balance per zone, and aggregate exact building totals.
    let mut zones_out: Vec<ZoneThermal> = Vec::with_capacity(zone_recs.len());
    let mut total_heating_kwh = 0.0;
    let mut total_cooling_kwh = 0.0;
    let mut total_peak_heat_w = 0.0;
    let mut total_peak_cool_w = 0.0;
    let mut total_sol_kwh = 0.0;

    if !zone_recs.is_empty() {
        for z in zone_recs {
            let h_total = z.h_tr + z.h_ve + z.h_tb;
            let (q_h, q_c, peak_h, peak_c) = monthly_balance(
                &site,
                h_total,
                z.floor_area,
                &z.monthly_sol_kwh,
                z.peak_sol_w,
            );
            total_heating_kwh += q_h;
            total_cooling_kwh += q_c;
            total_peak_heat_w += peak_h;
            total_peak_cool_w += peak_c;
            total_sol_kwh += z.total_sol_kwh;
            zones_out.push(ZoneThermal {
                room: z.room,
                level: z.level_name,
                space: z.space,
                space_name: z.space_name,
                floor_area_m2: z.floor_area,
                volume_m3: z.volume,
                boundary: z.boundary,
                ht_envelope_w_k: z.h_tr,
                ht_vent_w_k: z.h_ve,
                ht_bridges_w_k: z.h_tb,
                heating_kwh: q_h,
                cooling_kwh: q_c,
                heating_kwh_m2: if z.floor_area > 0.0 { q_h / z.floor_area } else { 0.0 },
                cooling_kwh_m2: if z.floor_area > 0.0 { q_c / z.floor_area } else { 0.0 },
                peak_heating_w: peak_h,
                peak_cooling_w: peak_c,
                solar_gain_kwh: z.total_sol_kwh,
            });
        }
    } else {
        // Envelope-only fallback (no closed rooms).
        let h_total = env_ht_walls + env_ht_openings + env_ht_roofs + env_ht_floors + tb.total_w_k;
        let (q_h, q_c, peak_h, peak_c) = monthly_balance(&site, h_total, 0.0, &env_sol_kwh_monthly, env_peak_sol_w);
        total_heating_kwh = q_h;
        total_cooling_kwh = q_c;
        total_peak_heat_w = peak_h;
        total_peak_cool_w = peak_c;
        total_sol_kwh = env_sol_kwh_monthly.iter().sum();
    }

    let _ = by_id;
    let heating_kwh_m2 = if total_zone_area > 0.0 {
        total_heating_kwh / total_zone_area
    } else {
        0.0
    };
    let cooling_kwh_m2 = if total_zone_area > 0.0 {
        total_cooling_kwh / total_zone_area
    } else {
        0.0
    };

    EnergyModel {
        site,
        surfaces,
        openings,
        zones: zones_out,
        thermal_bridges_w_k: tb.total_w_k,
        thermal_bridges: tb,
        total_floor_area_m2: total_zone_area,
        heating_kwh_m2,
        cooling_kwh_m2,
        peak_heating_w: total_peak_heat_w,
        peak_cooling_w: total_peak_cool_w,
        solar_gain_kwh: total_sol_kwh,
    }
}

/// Monthly ISO 13790 gain/loss utilization balance returning
/// `(heating_kwh, cooling_kwh, peak_heating_w, peak_cooling_w)`.
fn monthly_balance(
    site: &SiteClimate,
    h_total: f64,
    floor_area: f64,
    monthly_sol_kwh: &[f64; 12],
    peak_sol_w: f64,
) -> (f64, f64, f64, f64) {
    let mut heating_kwh = 0.0;
    let mut cooling_kwh = 0.0;
    for m in 0..12 {
        let hours = MONTH_DAYS[m] * 24.0;
        let t_ext = site.monthly_temp_c[m];
        let q_int = INTERNAL_GAIN_W_M2 * floor_area * hours / 1000.0;
        let q_gn = q_int + monthly_sol_kwh[m];

        // Heating demand.
        let dt_h = (site.t_indoor_heat_c - t_ext).max(0.0);
        let q_ht = h_total * dt_h * hours / 1000.0;
        if q_ht > 0.0 {
            let gamma = q_gn / q_ht;
            let eta_g = iso_utilization(gamma, ISO_UTIL_A);
            heating_kwh += (q_ht - eta_g * q_gn).max(0.0);
        }

        // Cooling demand.
        if t_ext < site.t_indoor_cool_c {
            let q_cl = h_total * (site.t_indoor_cool_c - t_ext) * hours / 1000.0;
            if q_cl > 0.0 {
                let gamma_c = q_gn / q_cl;
                let eta_l = if gamma_c > 1e-9 { iso_utilization(1.0 / gamma_c, ISO_UTIL_A) } else { 1.0 };
                cooling_kwh += (q_gn - eta_l * q_cl).max(0.0);
            }
        } else {
            let q_ext_gain = h_total * (t_ext - site.t_indoor_cool_c) * hours / 1000.0;
            cooling_kwh += (q_gn + q_ext_gain).max(0.0);
        }
    }

    let peak_heat_w = (h_total * (site.t_indoor_heat_c - site.t_design_winter_c)).max(0.0);
    let peak_cool_w = (peak_sol_w
        + PEAK_INTERNAL_GAIN_W_M2 * floor_area
        + h_total * (site.t_design_summer_c - site.t_indoor_cool_c))
        .max(0.0);
    (heating_kwh, cooling_kwh, peak_heat_w, peak_cool_w)
}

fn iso_utilization(gamma: f64, a: f64) -> f64 {
    if !gamma.is_finite() || gamma <= 0.0 {
        return 1.0;
    }
    if (gamma - 1.0).abs() < 1e-6 {
        a / (a + 1.0)
    } else if gamma > 100.0 {
        // Avoid overflow for huge gamma: (1 - g^a)/(1 - g^(a+1)) ~ 1/g.
        1.0 / gamma
    } else {
        (1.0 - gamma.powf(a)) / (1.0 - gamma.powf(a + 1.0))
    }
}

// ------------------------------------------------------------------ document helpers

struct LevelRec {
    id: EntityId,
    name: String,
    elevation: f64,
}

struct WallRec {
    id: EntityId,
    name: String,
    level: EntityId,
    a: [f64; 2],
    b: [f64; 2],
    len: f64,
    height: f64,
    thickness: f64,
    side_area: f64,
    u_value: f64,
    solar_absorptance: f64,
    layers: Vec<ThermalLayer>,
    joins: [Option<bim_model::Join>; 2],
    base_z: f64,
}

struct RoofPlaneRec {
    name: String,
    boundary: Vec<[f64; 2]>,
    eave_z: f64,
    slope: f64,
    azimuth_model_rad: f64,
    sloped_area: f64,
    u_value: f64,
    solar_absorptance: f64,
    layers: Vec<ThermalLayer>,
}

struct ZoneRec {
    room: String,
    level_name: String,
    space: Option<String>,
    space_name: Option<String>,
    boundary: Vec<[f64; 2]>,
    floor_area: f64,
    volume: f64,
    wall_spans: Vec<WallSpan>,
    is_ground: bool,
    is_top: bool,
    h_tr: f64,
    h_ve: f64,
    h_tb: f64,
    monthly_sol_kwh: [f64; 12],
    peak_sol_w: f64,
    total_sol_kwh: f64,
}

fn num(x: f64) -> Json {
    serde_json::Number::from_f64(x).map_or(Json::Null, Json::Number)
}

fn get_num(e: &Entity, key: &str) -> Option<f64> {
    match e.props.get(key) {
        Some(Value::Num(x)) if x.is_finite() => Some(*x),
        _ => None,
    }
}

fn resolved_num(model: &Model, e: &Entity, key: &str) -> Option<f64> {
    model.resolved_num(e.id, key).or_else(|| get_num(e, key))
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

fn ref_id(doc: &Document, e: &Entity, key: &str, kind: &str) -> Option<EntityId> {
    match e.props.get(key) {
        Some(Value::Ref(id)) if doc.get(*id).is_some_and(|t| t.kind == kind) => Some(*id),
        _ => None,
    }
}

fn read_site_climate(ents: &[(String, &Entity)]) -> SiteClimate {
    if let Some((id, site)) = ents.iter().find(|(_, e)| e.kind == "Site") {
        let name = match site.props.get("name") {
            Some(Value::Text(s)) if !s.is_empty() => s.clone(),
            _ => id.clone(),
        };
        let lat = get_num(site, "latitude").unwrap_or(DEFAULT_LATITUDE_DEG);
        let lon = get_num(site, "longitude").unwrap_or(DEFAULT_LONGITUDE_DEG);
        let tn = get_num(site, "true_north_angle").unwrap_or(0.0);
        SiteClimate::from_location(name, lat, lon, tn)
    } else {
        SiteClimate::from_location("Default Site".to_string(), DEFAULT_LATITUDE_DEG, DEFAULT_LONGITUDE_DEG, 0.0)
    }
}

fn read_levels(ents: &[(String, &Entity)], model: &Model) -> Vec<LevelRec> {
    let mut levels: Vec<LevelRec> = ents
        .iter()
        .filter(|(_, e)| e.kind == "Level")
        .filter_map(|(name, e)| {
            Some(LevelRec {
                id: e.id,
                name: name.clone(),
                elevation: resolved_num(model, e, "elevation")?,
            })
        })
        .collect();
    levels.sort_by(|a, b| a.elevation.total_cmp(&b.elevation).then(a.name.cmp(&b.name)));
    levels
}

fn wall_thermal_props(doc: &Document, wall: &Entity, wg: &bim_model::WallGeom) -> (f64, f64, Vec<ThermalLayer>) {
    let mut layers = Vec::new();
    let mut solar_abs = None;
    let mut resistance = 0.0;
    let mut all_cond = true;

    if let Some(wt_id) = ref_id(doc, wall, "type", "WallType") {
        if let Some(wt) = doc.get(wt_id) {
            let thicknesses = match wt.props.get("layer_thickness") {
                Some(Value::List(xs)) => xs.iter().filter_map(|v| match v {
                    Value::Num(x) if *x >= 0.0 && x.is_finite() => Some(*x),
                    _ => None,
                }).collect::<Vec<_>>(),
                _ => Vec::new(),
            };
            let mat_refs = match wt.props.get("layer_material") {
                Some(Value::List(xs)) => xs.iter().map(|v| match v {
                    Value::Ref(id) => doc.get(*id).filter(|m| m.kind == "Material"),
                    _ => None,
                }).collect::<Vec<_>>(),
                _ => Vec::new(),
            };
            for (i, &t) in thicknesses.iter().enumerate() {
                let mat = mat_refs.get(i).copied().flatten();
                let cond = mat.and_then(|m| get_num(m, "conductivity")).filter(|&c| c > 0.0);
                let dens = mat.and_then(|m| get_num(m, "density")).filter(|&d| d > 0.0);
                let mname = mat
                    .and_then(|m| match m.props.get("name").or_else(|| m.props.get("_name")) {
                        Some(Value::Text(s)) => Some(s.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| "Material".to_string());
                if i == 0 {
                    solar_abs = mat.and_then(|m| get_num(m, "solar_absorptance")).map(|a| a.clamp(0.0, 1.0));
                }
                if let Some(k) = cond {
                    resistance += t / k;
                } else {
                    all_cond = false;
                }
                layers.push(ThermalLayer {
                    material: mname,
                    thickness_m: t,
                    conductivity: cond,
                    density: dens,
                });
            }
        }
    }
    let u = wg.u_value.filter(|&u| u > 0.0 && u.is_finite()).unwrap_or_else(|| {
        if !layers.is_empty() && all_cond {
            1.0 / (0.13 + resistance + R_SE)
        } else {
            DEFAULT_WALL_U
        }
    });
    (u, solar_abs.unwrap_or(DEFAULT_SOLAR_ABSORPTANCE), layers)
}

fn opening_shgc(doc: &Document, e: &Entity) -> Option<f64> {
    if let Some(s) = get_eff_num(doc, e, "shgc") {
        return Some(s.clamp(0.0, 1.0));
    }
    if let Some(gm_id) = ref_id(doc, e, "glass_material", "Material") {
        if let Some(s) = doc.get(gm_id).and_then(|m| get_num(m, "shgc")) {
            return Some(s.clamp(0.0, 1.0));
        }
    }
    if let Some(prod_id) = ref_id(doc, e, "product", "Product") {
        if let Some(prod) = doc.get(prod_id) {
            if let Some(gm_id) = ref_id(doc, prod, "material", "Material") {
                if let Some(s) = doc.get(gm_id).and_then(|m| get_num(m, "shgc")) {
                    return Some(s.clamp(0.0, 1.0));
                }
            }
        }
    }
    None
}

fn exterior_normal(wall: &WallRec, normals: &BTreeMap<EntityId, ([f64; 2], f64)>) -> [f64; 2] {
    if let Some(&(n, _)) = normals.get(&wall.id) {
        return n;
    }
    let dx = wall.b[0] - wall.a[0];
    let dy = wall.b[1] - wall.a[1];
    let l = dx.hypot(dy).max(1e-9);
    [dy / l, -dx / l]
}

fn default_room_height(walls: &[WallRec], spans: &[WallSpan]) -> f64 {
    let mut sum = 0.0;
    let mut count = 0usize;
    for sp in spans {
        if let Some(w) = walls.iter().find(|w| w.id == sp.wall) {
            sum += w.height;
            count += 1;
        }
    }
    if count > 0 { sum / count as f64 } else { 2.7 }
}

fn parse_boundary(e: &Entity) -> Option<Vec<[f64; 2]>> {
    let Value::List(items) = e.props.get("boundary")? else { return None };
    let flat: Vec<f64> = items
        .iter()
        .map(|v| match v {
            Value::Num(x) if x.is_finite() => Some(*x),
            _ => None,
        })
        .collect::<Option<_>>()?;
    if flat.len() < 6 || flat.len() % 2 != 0 {
        return None;
    }
    Some(flat.chunks_exact(2).map(|c| [c[0], c[1]]).collect())
}

fn read_roof_planes(
    ents: &[(String, &Entity)],
    doc: &Document,
    level_z: &BTreeMap<EntityId, f64>,
) -> Vec<RoofPlaneRec> {
    let mut out = Vec::new();
    for (name, e) in ents {
        if e.kind != "RoofPlane" {
            continue;
        }
        let Some(boundary) = parse_boundary(e) else { continue };
        let plan_area = rooms::area(&boundary).abs();
        if plan_area <= 0.0 {
            continue;
        }
        let slope = get_num(e, "slope").unwrap_or(0.0).max(0.0);
        let rise_angle = get_num(e, "angle").unwrap_or(0.0);
        // Outward normal horizontal projection faces opposite the rise direction.
        let (nx, ny) = (-rise_angle.cos(), -rise_angle.sin());
        let az_model = if slope > 1e-6 { nx.atan2(ny).rem_euclid(2.0 * PI) } else { 0.0 };
        let thickness = get_num(e, "thickness").unwrap_or(0.25).max(0.0);
        let roof = ref_id(doc, e, "roof", "Roof").and_then(|id| doc.get(id));
        let eave_z = roof
            .and_then(|r| ref_id(doc, r, "level", "Level"))
            .and_then(|l| level_z.get(&l).copied())
            .unwrap_or(0.0)
            + get_num(e, "eave_elevation").unwrap_or(0.0);
        let mat = ref_id(doc, e, "material", "Material")
            .or_else(|| roof.and_then(|r| ref_id(doc, r, "material", "Material")))
            .and_then(|id| doc.get(id));
        let cond = mat.and_then(|m| get_num(m, "conductivity")).filter(|&c| c > 0.0);
        let dens = mat.and_then(|m| get_num(m, "density")).filter(|&d| d > 0.0);
        let solar_abs = mat
            .and_then(|m| get_num(m, "solar_absorptance"))
            .map(|a| a.clamp(0.0, 1.0))
            .unwrap_or(DEFAULT_SOLAR_ABSORPTANCE);
        let u_value = match cond {
            Some(k) => 1.0 / (0.10 + thickness / k + R_SE),
            None => DEFAULT_ROOF_U,
        };
        let mname = mat
            .and_then(|m| match m.props.get("name").or_else(|| m.props.get("_name")) {
                Some(Value::Text(s)) => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_else(|| "Roof".to_string());
        out.push(RoofPlaneRec {
            name: name.clone(),
            boundary,
            eave_z,
            slope,
            azimuth_model_rad: az_model,
            sloped_area: plan_area * (1.0 + slope * slope).sqrt(),
            u_value,
            solar_absorptance: solar_abs,
            layers: vec![ThermalLayer {
                material: mname,
                thickness_m: thickness,
                conductivity: cond,
                density: dens,
            }],
        });
    }
    out
}

fn read_ground_slab_u(ents: &[(String, &Entity)], doc: &Document, min_level_z: f64) -> f64 {
    for (_, e) in ents {
        if e.kind != "Slab" {
            continue;
        }
        let Some(lid) = ref_id(doc, e, "level", "Level") else { continue };
        let Some(lz) = doc.get(lid).and_then(|l| get_num(l, "elevation")) else { continue };
        if (lz - min_level_z).abs() <= 0.5 {
            if let Some(u) = ground_slab_u_for(doc, e) {
                return u;
            }
        }
    }
    DEFAULT_GROUND_FLOOR_U
}

fn ground_slab_u_for(doc: &Document, slab: &Entity) -> Option<f64> {
    let t = get_num(slab, "thickness").filter(|&t| t >= 0.0)?;
    let mat = ref_id(doc, slab, "material", "Material").and_then(|id| doc.get(id))?;
    let k = get_num(mat, "conductivity").filter(|&k| k > 0.0)?;
    Some(1.0 / (0.17 + t / k + R_SE + GROUND_RESISTANCE))
}

fn slab_layers(doc: &Document, slab: &Entity) -> Vec<ThermalLayer> {
    let t = get_num(slab, "thickness").unwrap_or(0.0).max(0.0);
    let mat = ref_id(doc, slab, "material", "Material").and_then(|id| doc.get(id));
    let mname = mat
        .and_then(|m| match m.props.get("name").or_else(|| m.props.get("_name")) {
            Some(Value::Text(s)) => Some(s.clone()),
            _ => None,
        })
        .unwrap_or_else(|| "Concrete".to_string());
    vec![ThermalLayer {
        material: mname,
        thickness_m: t,
        conductivity: mat.and_then(|m| get_num(m, "conductivity")).filter(|&c| c > 0.0),
        density: mat.and_then(|m| get_num(m, "density")).filter(|&d| d > 0.0),
    }]
}

/// Estimates simple horizontal roof-overhang shading factor (`[0.35, 1.0]`).
fn overhang_shading_factor(op_xy: [f64; 2], outward_n: [f64; 2], head_z: f64, roofs: &[RoofPlaneRec]) -> f64 {
    let mut best_overhang = 0.0_f64;
    let mut best_drop = f64::INFINITY;
    for rp in roofs {
        if rp.eave_z < head_z - 0.1 || rp.eave_z > head_z + 4.0 {
            continue;
        }
        // Probe along the outward normal to see how far the roof overhangs past the window.
        let mut max_d = 0.0_f64;
        for step in 1..=10 {
            let d = step as f64 * 0.15;
            let p = [op_xy[0] + outward_n[0] * d, op_xy[1] + outward_n[1] * d];
            if rooms::contains(&rp.boundary, p) {
                max_d = d;
            }
        }
        if max_d > 0.05 && (rp.eave_z - head_z) < best_drop {
            best_overhang = max_d;
            best_drop = (rp.eave_z - head_z).max(0.15);
        }
    }
    if best_overhang > 0.05 {
        let ratio = (best_overhang / best_drop).clamp(0.0, 2.0);
        (1.0 - 0.25 * ratio).clamp(0.35, 1.0)
    } else {
        1.0
    }
}

fn find_zone_for_opening(zones: &[ZoneRec], wall_id: EntityId, offset: f64, width: f64) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (zi, z) in zones.iter().enumerate() {
        let clipped = rooms::clipped_opening_width(&z.wall_spans, wall_id, offset, width, true);
        if clipped > 0.0 && best.is_none_or(|(_, b)| clipped > b) {
            best = Some((zi, clipped));
        }
    }
    best.map(|(zi, _)| zi)
}

fn zone_wall_shares(zones: &[ZoneRec], wall_id: EntityId, wall_len: f64) -> Vec<(usize, f64)> {
    let mut lengths: Vec<(usize, f64)> = Vec::new();
    let mut total = 0.0;
    for (zi, z) in zones.iter().enumerate() {
        let len: f64 = z
            .wall_spans
            .iter()
            .filter(|sp| sp.exterior && sp.wall == wall_id)
            .map(|sp| (sp.end - sp.start).abs())
            .sum();
        if len > JOIN_TOL {
            lengths.push((zi, len));
            total += len;
        }
    }
    if total > JOIN_TOL {
        lengths.into_iter().map(|(zi, l)| (zi, l / total)).collect()
    } else if !zones.is_empty() && wall_len > 0.0 {
        let tot_a: f64 = zones.iter().map(|z| z.floor_area).sum();
        if tot_a > 0.0 {
            zones.iter().enumerate().map(|(zi, z)| (zi, z.floor_area / tot_a)).collect()
        } else {
            vec![(0, 1.0)]
        }
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::{Op, Value};

    fn create(doc: &mut Document, name: &str, kind: &str, props: Vec<(&str, Value)>) {
        let id = EntityId::derive(name);
        doc.apply(Op::Create { id, kind: kind.into() }).unwrap();
        doc.apply(Op::Set { id, key: "_name".into(), value: Value::Text(name.into()) }).unwrap();
        for (k, v) in props {
            doc.apply(Op::Set { id, key: k.into(), value: v }).unwrap();
        }
    }

    fn r(name: &str) -> Value {
        Value::Ref(EntityId::derive(name))
    }

    fn n(x: f64) -> Value {
        Value::Num(x)
    }

    fn t(s: &str) -> Value {
        Value::Text(s.into())
    }

    fn box_house(true_north_angle: f64, south_window: bool, north_window: bool) -> Document {
        let mut doc = Document::new();
        create(
            &mut doc,
            "SITE",
            "Site",
            vec![("name", t("London")), ("latitude", n(51.5)), ("longitude", n(-0.1)), ("true_north_angle", n(true_north_angle))],
        );
        create(&mut doc, "L0", "Level", vec![("elevation", n(0.0))]);
        create(&mut doc, "L1", "Level", vec![("elevation", n(3.0))]);
        create(&mut doc, "MW", "Material", vec![("name", t("WallMat")), ("conductivity", n(0.05)), ("density", n(800.0)), ("solar_absorptance", n(0.5))]);
        create(&mut doc, "MS", "Material", vec![("name", t("SlabMat")), ("conductivity", n(0.10)), ("density", n(1200.0))]);
        create(&mut doc, "MR", "Material", vec![("name", t("RoofMat")), ("conductivity", n(0.04)), ("density", n(100.0))]);
        create(&mut doc, "WT", "WallType", vec![
            ("layer_thickness", Value::List(vec![n(0.20)])),
            ("layer_material", Value::List(vec![r("MW")])),
            ("layer_role", Value::List(vec![t("core")])),
        ]);
        // 10m x 6m room (CCW). South wall faces (0,-1). North wall faces (0,+1).
        create(&mut doc, "WS", "Wall", vec![("level", r("L0")), ("type", r("WT")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(10.0)), ("y2", n(0.0)), ("height", n(3.0))]);
        create(&mut doc, "WE", "Wall", vec![("level", r("L0")), ("type", r("WT")), ("x1", n(10.0)), ("y1", n(0.0)), ("x2", n(10.0)), ("y2", n(6.0)), ("height", n(3.0))]);
        create(&mut doc, "WN", "Wall", vec![("level", r("L0")), ("type", r("WT")), ("x1", n(10.0)), ("y1", n(6.0)), ("x2", n(0.0)), ("y2", n(6.0)), ("height", n(3.0))]);
        create(&mut doc, "WW", "Wall", vec![("level", r("L0")), ("type", r("WT")), ("x1", n(0.0)), ("y1", n(6.0)), ("x2", n(0.0)), ("y2", n(0.0)), ("height", n(3.0))]);
        create(&mut doc, "SG", "Slab", vec![("level", r("L0")), ("material", r("MS")), ("thickness", n(0.20)), ("boundary", Value::List(vec![n(0.0), n(0.0), n(10.0), n(0.0), n(10.0), n(6.0), n(0.0), n(6.0)]))]);
        create(&mut doc, "RF", "Roof", vec![("level", r("L1")), ("material", r("MR")), ("fascia_depth", n(0.0))]);
        create(&mut doc, "RP", "RoofPlane", vec![("roof", r("RF")), ("material", r("MR")), ("thickness", n(0.20)), ("slope", n(0.0)), ("angle", n(0.0)), ("boundary", Value::List(vec![n(0.0), n(0.0), n(10.0), n(0.0), n(10.0), n(6.0), n(0.0), n(6.0)]))]);
        if south_window {
            create(&mut doc, "WIN_S", "Opening", vec![("host", r("WS")), ("kind", t("window")), ("offset", n(2.0)), ("sill", n(0.9)), ("width", n(4.0)), ("height", n(1.5)), ("u_value", n(1.2))]);
        }
        if north_window {
            create(&mut doc, "WIN_N", "Opening", vec![("host", r("WN")), ("kind", t("window")), ("offset", n(2.0)), ("sill", n(0.9)), ("width", n(4.0)), ("height", n(1.5)), ("u_value", n(1.2))]);
        }
        doc
    }

    #[test]
    fn empty_document_returns_zero_metrics() {
        let doc = Document::new();
        let ctx = EngineContext::new(&doc);
        let engine = EnergyEngine::new();
        let out = engine.solve(&ctx).unwrap();
        assert_eq!(out["heating_kwh_m2"], json!(0.0));
        assert_eq!(out["cooling_kwh_m2"], json!(0.0));
        assert_eq!(out["peak_heating_w"], json!(0.0));
        assert_eq!(out["solar_gain_kwh"], json!(0.0));
        assert_eq!(out["thermal_bridges_w_k"], json!(0.0));
        assert_eq!(out["zones"], json!([]));
        assert_eq!(engine.metrics(&out), vec![Metric { key: "heating_kwh_m2".into(), value: 0.0 }]);
    }

    #[test]
    fn closed_form_peak_load_and_thermal_bridges() {
        let doc = box_house(0.0, false, false);
        let ctx = EngineContext::new(&doc);
        let em = build_energy_model(&ctx);
        assert_eq!(em.zones.len(), 1);
        let z = &em.zones[0];

        // Exact thermal bridge sum: slab-wall (32m) + roof-wall (32m) + 4 corners (12m) + 0 openings.
        let expected_tb = PSI_SLAB_WALL * 32.0 + PSI_ROOF_WALL * 32.0 + PSI_CORNER * 12.0;
        assert!((em.thermal_bridges_w_k - expected_tb).abs() < 1e-9, "{} vs {expected_tb}", em.thermal_bridges_w_k);

        // Exact steady-state design heat loss: (H_env + H_ve + H_tb) * (T_heat - T_des_w).
        let h_tot = z.ht_envelope_w_k + z.ht_vent_w_k + z.ht_bridges_w_k;
        let expected_peak = h_tot * (em.site.t_indoor_heat_c - em.site.t_design_winter_c);
        assert!((em.peak_heating_w - expected_peak).abs() < 1e-9, "{} vs {expected_peak}", em.peak_heating_w);
        assert!((em.heating_kwh_m2 - z.heating_kwh_m2).abs() < 1e-9);
    }

    #[test]
    fn solar_gain_is_sensitive_to_true_north_angle() {
        let doc_south = box_house(0.0, true, false);
        let doc_rotated_north = box_house(PI, true, false);
        let doc_north_win = box_house(0.0, false, true);

        let em_south = build_energy_model(&EngineContext::new(&doc_south));
        let em_rot = build_energy_model(&EngineContext::new(&doc_rotated_north));
        let em_north = build_energy_model(&EngineContext::new(&doc_north_win));

        // South-facing glazing in London (51.5°N) captures substantially more solar energy than north-facing
        // (diffuse sky fraction ~0.58 keeps annual north gains non-zero, while winter ratio is much higher).
        assert!(em_south.solar_gain_kwh > em_north.solar_gain_kwh * 1.5, "south={} north={}", em_south.solar_gain_kwh, em_north.solar_gain_kwh);
        let irr_s = em_south.site.monthly_irradiation_kwh_m2(PI, PI / 2.0);
        let irr_n = em_south.site.monthly_irradiation_kwh_m2(0.0, PI / 2.0);
        assert!(irr_s[0] > irr_n[0] * 2.5, "jan south={} north={}", irr_s[0], irr_n[0]);
        // Rotating true_north_angle by PI turns the south wall into a north wall.
        assert!((em_rot.solar_gain_kwh - em_north.solar_gain_kwh).abs() < 1.0, "rot={} north={}", em_rot.solar_gain_kwh, em_north.solar_gain_kwh);
        // Higher winter solar gain reduces annual heating demand.
        assert!(em_south.heating_kwh_m2 < em_rot.heating_kwh_m2);
    }
}
