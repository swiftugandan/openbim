//! Electrical circuits (spec/schema.md `Circuit`): a panel feeding loads through a conductor.
//!
//! * current `I = Σ load_watts / voltage`,
//! * voltage drop `ΔV = I · 2 · ρ · L / A` (out and back through the conductor of resistivity `ρ`,
//!   length `L` and cross-section `A`),
//! * `voltage_drop_pct = 100 · ΔV / voltage`.
//!
//! The formulas are evaluated in exactly this order (left to right), so the results are the
//! correctly rounded closed forms to a few ulps.

/// A solved circuit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CircuitResult {
    /// Total current drawn by the loads (A).
    pub current: f64,
    /// Voltage lost in the conductor (V).
    pub voltage_drop: f64,
    /// `voltage_drop` as a percentage of the supply voltage.
    pub voltage_drop_pct: f64,
}

/// The circuit feeding loads of `watts` (W, summed in order) at `voltage` (V) through a conductor
/// of cross-section `conductor_area` (m²), resistivity `resistivity` (Ω·m) and length `length` (m).
/// `voltage` and `conductor_area` must be non-zero for a finite result.
pub fn circuit(watts: &[f64], voltage: f64, conductor_area: f64, resistivity: f64, length: f64) -> CircuitResult {
    let current = watts.iter().sum::<f64>() / voltage;
    let voltage_drop = current * 2.0 * resistivity * length / conductor_area;
    CircuitResult { current, voltage_drop, voltage_drop_pct: 100.0 * voltage_drop / voltage }
}

/// Default demand factor applied to a `Panelboard`'s connected load when unset.
pub const DEFAULT_DEMAND_FACTOR: f64 = 0.8;

/// Standard IEC/NEC overcurrent protective device (breaker) ratings (A).
pub const STANDARD_BREAKER_AMPS: [u32; 18] = [
    6, 10, 16, 20, 25, 32, 40, 50, 63, 80, 100, 125, 160, 200, 250, 400, 630, 800,
];

/// A solved `Panelboard` load schedule entry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanelboardResult {
    /// Total connected load across all circuits referencing this panel (W).
    pub connected_watts: f64,
    /// Demand load `connected_watts * demand_factor` (W).
    pub demand_watts: f64,
    /// Demand current (A): `P / V` (1-phase) or `P / (√3 · V)` (3-phase).
    pub demand_amps: f64,
    /// Next standard IEC/NEC breaker rating (A) meeting `demand_amps`.
    pub breaker_amps: u32,
    /// Busbar utilization ratio `demand_amps / max_amps` (> 1.0 indicates overload).
    pub utilization: f64,
}

/// Selects the smallest standard rating in [`STANDARD_BREAKER_AMPS`] that is at least `amps`
/// (with a tiny 1e-9 A rounding tolerance), or the largest rating (800 A) if `amps` exceeds it.
pub fn next_standard_breaker(amps: f64) -> u32 {
    STANDARD_BREAKER_AMPS
        .iter()
        .copied()
        .find(|&r| f64::from(r) + 1e-9 >= amps)
        .unwrap_or(STANDARD_BREAKER_AMPS[STANDARD_BREAKER_AMPS.len() - 1])
}

/// Evaluates a `Panelboard` load schedule from its aggregated connected wattage.
pub fn panelboard(
    connected_watts: f64,
    voltage: f64,
    max_amps: f64,
    demand_factor: f64,
    phases: u8,
) -> PanelboardResult {
    let demand_watts = connected_watts * demand_factor;
    let demand_amps = if phases == 3 {
        demand_watts / (3.0_f64.sqrt() * voltage)
    } else {
        demand_watts / voltage
    };
    let breaker_amps = next_standard_breaker(demand_amps);
    let utilization = demand_amps / max_amps;
    PanelboardResult {
        connected_watts,
        demand_watts,
        demand_amps,
        breaker_amps,
        utilization,
    }
}

