//! Pure-Rust Mindlin–Reissner 2D slab plate FEM (MITC4), slab–column punching shear
//! (EN 1992-1-1 §6.4), and rigid-diaphragm lateral shear-wall distribution.
//!
//! # Plate formulation (MITC4)
//!
//! Each active quadrilateral element has 4 CCW nodes with 3 DOFs per node: `[w, θx, θy]`
//! in the slab's local right-handed frame `(u, v, z)`:
//! * `w` is vertical deflection (`+z` upward; downward gravity load is `-q`).
//! * `θx, θy` follow the right-hand rule about `+x, +y`, so normal slopes are
//!   `βx = θy` and `βy = -θx`.
//! * Bending curvatures: `κ = [∂θy/∂x, -∂θx/∂y, ∂θy/∂y - ∂θx/∂x]ᵀ`.
//! * Transverse shear strains use Bathe–Dvorkin (1985) Mixed Interpolation of Tensorial
//!   Components (MITC4) tying at the four edge midpoints to eliminate shear locking in
//!   the thin-plate limit while preserving full rank (zero spurious hourglass modes).
//! * Both bending and shear stiffness matrices are integrated with full 2×2 Gauss
//!   quadrature, and moments `(Mx, My, Mxy)` are recovered at the superconvergent
//!   2×2 Gauss points and rotated back to global `(x, y)`.
//!
//! # Punching shear (EN 1992-1-1 §6.4)
//!
//! * Effective depth `d = 0.85 · t`.
//! * Basic control perimeter `u_1` lies at `2d` from the rectangular column face
//!   (`c1 × c2`), clipped against the slab net polygon (outer boundary minus holes):
//!   for an interior column this yields `u_1 = 2(c1 + c2) + 4πd`; for edge, corner,
//!   inset, or opening-adjacent columns it yields the exact in-slab arc length.
//! * Nominal punching shear stress: `v_Ed = V_Ed / (u_1 · d)` (Pa, `β = 1.0`).
//! * Unreinforced concrete punching resistance (EN 1992-1-1 Eq. 6.47, `γ_c = 1.5`,
//!   assumed nominal reinforcement ratio `ρ_l = 0.01`):
//!   `k = min(1 + √(0.2 / d), 2.0)`, `v_min = 0.035 · k^(3/2) · √f_ck_MPa`,
//!   `v_Rd,c = max(0.12 · k · (100 · ρ_l · f_ck_MPa)^(1/3), v_min) · 1e6` Pa.
//!
//! # Lateral shear-wall distribution
//!
//! * Each shear wall has cantilever in-plane lateral stiffness combining flexural and
//!   Timoshenko shear flexibility: `k_i = 1 / (H³ / (3 E I) + 1.2 H / (G A))`.
//! * Canonicalized wall unit vectors ensure parallel walls authored in opposite
//!   directions report consistent signs.
//! * A 3-DOF rigid-diaphragm system `(Δx, Δy, θz)` centered at the wall stiffness
//!   centroid couples translation and torsional eccentricity, guaranteeing exact
//!   horizontal force and moment equilibrium (`Σ V_i u_i = V_total`).

use std::f64::consts::PI;

use crate::linalg::{BandedCholesky, Cholesky};

/// Standard shear correction factor for a homogeneous rectangular plate cross-section.
const SHEAR_FACTOR: f64 = 5.0 / 6.0;
/// 2×2 Gauss quadrature coordinate `1 / √3`.
const GAUSS_PT: f64 = 0.577_350_269_189_625_8;
/// Assumed longitudinal tension reinforcement ratio `ρ_l` for EN 1992-1-1 Eq. 6.47.
const NOMINAL_RHO_L: f64 = 0.01;
/// Hard cap on subdivisions per axis to keep memory and solve time bounded.
const MAX_DIVS_PER_AXIS: usize = 24;
/// Target divisions along the longest slab span for simple polygons.
const TARGET_DIVS_LONG: usize = 16;

/// 2D point in metres.
pub(crate) type P2 = [f64; 2];

/// A vertical line support segment (`w = 0`) from an underlying `Wall` or `Beam`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LineSupport {
    pub a: P2,
    pub b: P2,
}

/// A vertical point support (`w = 0`) from an underlying `Column`, `Chimney`, or `Support`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PointSupport {
    /// Index into caller's support list (used to return column vertical reactions `V_Ed`).
    pub tag: usize,
    pub p: P2,
    pub rx: bool,
    pub ry: bool,
}

/// One factored load scenario evaluated on a slab.
#[derive(Debug, Clone)]
pub(crate) struct SlabLoadCase {
    /// Total uniform downward pressure (Pa, positive acts in `-z`).
    pub uniform_pressure: f64,
    /// Concentrated vertical forces `(x, y, fz)` in N (`fz < 0` acts downward in `-z`).
    pub point_loads: Vec<(f64, f64, f64)>,
}

/// Input specification for one Mindlin–Reissner slab plate solve.
#[derive(Debug, Clone)]
pub(crate) struct SlabPlateInput<'a> {
    pub outer: &'a [P2],
    pub holes: &'a [Vec<P2>],
    pub thickness: f64,
    pub e: f64,
    pub nu: f64,
    pub g: f64,
    pub fc: f64,
    pub line_supports: &'a [LineSupport],
    pub point_supports: &'a [PointSupport],
}

/// Envelope output for one slab and per-point-support vertical reactions across scenarios.
#[derive(Debug, Clone)]
pub(crate) struct SlabPlateResult {
    pub mx_max: f64,
    pub my_max: f64,
    pub mxy_max: f64,
    pub deflection_max: f64,
    pub utilization: f64,
    /// Max downward shear force transferred to each tagged `PointSupport` (`tag -> V_Ed` in N).
    pub point_reactions: Vec<(usize, f64)>,
    /// True when the plate mesh was solved (false when unsupported or degenerate).
    pub solved: bool,
}

impl SlabPlateResult {
    pub(crate) fn zero() -> Self {
        Self {
            mx_max: 0.0,
            my_max: 0.0,
            mxy_max: 0.0,
            deflection_max: 0.0,
            utilization: 0.0,
            point_reactions: Vec::new(),
            solved: false,
        }
    }
}

/// Computes isotropic Poisson's ratio `ν` and consistent shear modulus `G` for a slab.
///
/// If `Material.G` is present and implies an isotropic `ν = E / (2G) - 1 ∈ [0.0, 0.45]`,
/// that `ν` and `G` are preserved directly; otherwise `default_nu` (0.20 concrete / 0.30
/// steel) is used and `G = E / (2 (1 + ν))`.
pub(crate) fn isotropic_nu_g(e: f64, g_opt: Option<f64>, default_nu: f64) -> (f64, f64) {
    if let Some(g) = g_opt {
        if g.is_finite() && g > 0.0 {
            let nu_cand = e / (2.0 * g) - 1.0;
            if (0.0..=0.45).contains(&nu_cand) {
                return (nu_cand, g);
            }
        }
    }
    let nu = default_nu.clamp(0.0, 0.45);
    (nu, e / (2.0 * (1.0 + nu)))
}

/// Signed shoelace area of a 2D polygon (positive for CCW).
pub(crate) fn polygon_area_signed(poly: &[P2]) -> f64 {
    let n = poly.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * sum
}

/// Even–odd point-in-polygon test.
pub(crate) fn point_in_poly(p: P2, poly: &[P2]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let pi = poly[i];
        let pj = poly[j];
        let intersects = ((pi[1] > p[1]) != (pj[1] > p[1]))
            && (p[0] < (pj[0] - pi[0]) * (p[1] - pi[1]) / (pj[1] - pi[1]) + pi[0]);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Distance from point `p` to segment `a..b`.
pub(crate) fn point_to_segment_dist(p: P2, a: P2, b: P2) -> (f64, f64) {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let l2 = ab[0] * ab[0] + ab[1] * ab[1];
    if l2 <= 1e-24 {
        let d = (p[0] - a[0]).hypot(p[1] - a[1]);
        return (d, 0.0);
    }
    let t = ((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / l2;
    let tc = t.clamp(0.0, 1.0);
    let q = [a[0] + tc * ab[0], a[1] + tc * ab[1]];
    ((p[0] - q[0]).hypot(p[1] - q[1]), t)
}

/// Minimum distance from `p` to the boundary edges of `poly`.
fn point_to_poly_boundary_dist(p: P2, poly: &[P2]) -> f64 {
    let n = poly.len();
    if n < 2 {
        return f64::INFINITY;
    }
    (0..n).map(|i| point_to_segment_dist(p, poly[i], poly[(i + 1) % n]).0).fold(f64::INFINITY, f64::min)
}

/// True iff `p` lies inside `outer` (or within `tol` of its boundary) and not strictly inside any hole.
pub(crate) fn point_in_slab_region(p: P2, outer: &[P2], holes: &[Vec<P2>], tol: f64) -> bool {
    let in_outer = point_in_poly(p, outer) || point_to_poly_boundary_dist(p, outer) <= tol;
    if !in_outer {
        return false;
    }
    !holes.iter().any(|h| point_in_poly(p, h) && point_to_poly_boundary_dist(p, h) > tol)
}

/// Local right-handed 2D orthonormal frame `(origin, u, v)`.
#[derive(Clone, Copy)]
struct LocalFrame {
    origin: P2,
    u: P2,
    v: P2,
}

impl LocalFrame {
    fn from_outer(outer: &[P2]) -> Self {
        let mut best_len = 0.0;
        let mut best_dir = [1.0, 0.0];
        let n = outer.len();
        for i in 0..n {
            let a = outer[i];
            let b = outer[(i + 1) % n];
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len = dx.hypot(dy);
            if len > best_len {
                best_len = len;
                best_dir = [dx / len, dy / len];
            }
        }
        // Keep exact global axes when the longest edge is already within 1° of X or Y.
        let sin_1deg = (PI / 180.0).sin();
        let u = if best_dir[0].abs() <= sin_1deg || best_dir[1].abs() <= sin_1deg {
            [1.0, 0.0]
        } else {
            best_dir
        };
        let v = [-u[1], u[0]];
        let origin = outer.first().copied().unwrap_or([0.0, 0.0]);
        Self { origin, u, v }
    }

    fn to_local(&self, p: P2) -> P2 {
        let d = [p[0] - self.origin[0], p[1] - self.origin[1]];
        [d[0] * self.u[0] + d[1] * self.u[1], d[0] * self.v[0] + d[1] * self.v[1]]
    }
}

/// Deduplicates and sorts coordinates, never removing `must_keep` values.
fn merge_coords(raw: &[(f64, bool)], tol: f64, lo: f64, hi: f64) -> Vec<f64> {
    let mut pts: Vec<(f64, bool)> = raw
        .iter()
        .copied()
        .filter(|&(x, _)| x.is_finite() && x >= lo - tol && x <= hi + tol)
        .map(|(x, keep)| (x.clamp(lo, hi), keep))
        .collect();
    pts.push((lo, true));
    pts.push((hi, true));
    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| b.1.cmp(&a.1)));

    let mut out: Vec<(f64, bool)> = Vec::new();
    for (x, keep) in pts {
        if let Some(last) = out.last_mut() {
            if (x - last.0).abs() <= tol {
                if keep && !last.1 {
                    *last = (x, true);
                }
                continue;
            }
        }
        out.push((x, keep));
    }
    if let Some(first) = out.first_mut() {
        first.0 = lo;
    }
    if let Some(last) = out.last_mut() {
        last.0 = hi;
    }
    out.into_iter().map(|(x, _)| x).collect()
}

/// Trims optional breakpoints when there are too many seeded lines along an axis.
fn cap_breakpoints(mut xs: Vec<f64>, protected: &[f64], max_intervals: usize, tol: f64) -> Vec<f64> {
    let is_protected = |x: f64, lo: f64, hi: f64| -> bool {
        (x - lo).abs() <= tol
            || (x - hi).abs() <= tol
            || protected.iter().any(|&p| (x - p).abs() <= tol)
    };
    while xs.len() > max_intervals + 1 {
        let lo = xs[0];
        let hi = *xs.last().unwrap();
        let mut best_idx = None;
        let mut best_gap = f64::INFINITY;
        for i in 1..xs.len() - 1 {
            if is_protected(xs[i], lo, hi) {
                continue;
            }
            let gap = (xs[i] - xs[i - 1]).min(xs[i + 1] - xs[i]);
            if gap < best_gap {
                best_gap = gap;
                best_idx = Some(i);
            }
        }
        if let Some(idx) = best_idx {
            xs.remove(idx);
        } else {
            break;
        }
    }
    xs
}

/// Subdivides sorted breakpoints targeting `h_target` while staying within `max_divs`.
fn subdivide_axis(breaks: &[f64], h_target: f64, min_divs: usize, max_divs: usize) -> Vec<f64> {
    if breaks.len() < 2 {
        return breaks.to_vec();
    }
    let span = breaks.last().unwrap() - breaks[0];
    let mut h = h_target.max(span / max_divs as f64);

    // Increase resolution if a simple rectangle produces fewer than `min_divs`.
    let total_with = |step: f64| -> usize {
        breaks
            .windows(2)
            .map(|w| (((w[1] - w[0]) / step).ceil() as usize).max(1))
            .sum()
    };
    let mut total = total_with(h);
    if total < min_divs {
        // Aim for an even number of subdivisions when `breaks` has 2 points so center loads land on a node.
        let target = if min_divs % 2 == 1 { min_divs + 1 } else { min_divs };
        h = span / target as f64;
        total = total_with(h);
    }
    while total > max_divs {
        h *= 1.15;
        let next = total_with(h);
        if next >= total {
            break;
        }
        total = next;
    }

    let mut out = vec![breaks[0]];
    for w in breaks.windows(2) {
        let len = w[1] - w[0];
        let mut n = ((len / h).ceil() as usize).max(1);
        // For symmetric two-point spans with even total budget, keep intervals even.
        if breaks.len() == 2 && n % 2 == 1 && n + 1 <= max_divs {
            n += 1;
        }
        for k in 1..=n {
            out.push(w[0] + len * (k as f64 / n as f64));
        }
    }
    out
}

/// Bilinear Q4 shape functions and natural derivatives at `(xi, eta)`.
fn q4_shapes(xi: f64, eta: f64) -> ([f64; 4], [f64; 4], [f64; 4]) {
    let xm = 1.0 - xi;
    let xp = 1.0 + xi;
    let em = 1.0 - eta;
    let ep = 1.0 + eta;
    let n = [0.25 * xm * em, 0.25 * xp * em, 0.25 * xp * ep, 0.25 * xm * ep];
    let dn_dxi = [-0.25 * em, 0.25 * em, 0.25 * ep, -0.25 * ep];
    let dn_deta = [-0.25 * xm, -0.25 * xp, 0.25 * xp, 0.25 * xm];
    (n, dn_dxi, dn_deta)
}

/// Computes `det(J)`, Cartesian derivatives `(dN/dx, dN/dy)`, bending matrix `B_b` (3×12),
/// and MITC4 shear matrix `B_s` (2×12) at natural coordinates `(xi, eta)`.
fn mitc4_b(coords: &[P2; 4], xi: f64, eta: f64) -> Option<(f64, [[f64; 12]; 3], [[f64; 12]; 2])> {
    let (_, dn_dxi, dn_deta) = q4_shapes(xi, eta);
    let (mut j00, mut j01, mut j10, mut j11) = (0.0, 0.0, 0.0, 0.0);
    for a in 0..4 {
        j00 += dn_dxi[a] * coords[a][0];
        j01 += dn_dxi[a] * coords[a][1];
        j10 += dn_deta[a] * coords[a][0];
        j11 += dn_deta[a] * coords[a][1];
    }
    let det = j00 * j11 - j01 * j10;
    if !det.is_finite() || det <= 1e-18 {
        return None;
    }
    let inv = 1.0 / det;
    let ji00 = j11 * inv;
    let ji01 = -j01 * inv;
    let ji10 = -j10 * inv;
    let ji11 = j00 * inv;

    let mut bb = [[0.0; 12]; 3];
    for a in 0..4 {
        let dnx = ji00 * dn_dxi[a] + ji01 * dn_deta[a];
        let dny = ji10 * dn_dxi[a] + ji11 * dn_deta[a];
        let col = 3 * a;
        // κ_xx = ∂θy/∂x, κ_yy = -∂θx/∂y, κ_xy = ∂θy/∂y - ∂θx/∂x
        bb[0][col + 2] = dnx;
        bb[1][col + 1] = -dny;
        bb[2][col + 1] = -dnx;
        bb[2][col + 2] = dny;
    }

    // Covariant transverse shear strains at edge tying midpoints A(0->1), C(3->2), D(0->3), B(1->2).
    let edge_row = |p: usize, q: usize| -> [f64; 12] {
        let dx = coords[q][0] - coords[p][0];
        let dy = coords[q][1] - coords[p][1];
        let mut row = [0.0; 12];
        row[3 * p] = -0.5;
        row[3 * p + 1] = -0.25 * dy;
        row[3 * p + 2] = 0.25 * dx;
        row[3 * q] = 0.5;
        row[3 * q + 1] = -0.25 * dy;
        row[3 * q + 2] = 0.25 * dx;
        row
    };
    let ga = edge_row(0, 1);
    let gc = edge_row(3, 2);
    let gd = edge_row(0, 3);
    let gb = edge_row(1, 2);

    let wm = 0.5 * (1.0 - eta);
    let wp = 0.5 * (1.0 + eta);
    let vm = 0.5 * (1.0 - xi);
    let vp = 0.5 * (1.0 + xi);

    let mut bs = [[0.0; 12]; 2];
    for k in 0..12 {
        let g_xi = wm * ga[k] + wp * gc[k];
        let g_eta = vm * gd[k] + vp * gb[k];
        bs[0][k] = ji00 * g_xi + ji01 * g_eta;
        bs[1][k] = ji10 * g_xi + ji11 * g_eta;
    }
    Some((det, bb, bs))
}

/// Bending constitutive matrix `D_b` (`[M_x, M_y, M_xy] = D_b κ`).
fn bending_d(e: f64, nu: f64, t: f64) -> [[f64; 3]; 3] {
    let d0 = e * t * t * t / (12.0 * (1.0 - nu * nu));
    [
        [d0, d0 * nu, 0.0],
        [d0 * nu, d0, 0.0],
        [0.0, 0.0, d0 * 0.5 * (1.0 - nu)],
    ]
}

/// Element stiffness matrix `K_e` (12×12) and uniform-pressure unit load vector `f_unit` (4 node `w` entries).
fn mitc4_element_stiffness(
    coords: &[P2; 4],
    db: &[[f64; 3]; 3],
    ds: f64,
) -> Option<([[f64; 12]; 12], [f64; 4])> {
    let mut ke = [[0.0; 12]; 12];
    let mut fw = [0.0; 4];
    for xi in [-GAUSS_PT, GAUSS_PT] {
        for eta in [-GAUSS_PT, GAUSS_PT] {
            let (det, bb, bs) = mitc4_b(coords, xi, eta)?;
            let (n, _, _) = q4_shapes(xi, eta);
            for a in 0..4 {
                fw[a] += n[a] * det;
            }
            // Bending contribution B_bᵀ D_b B_b * det
            let mut db_bb = [[0.0; 12]; 3];
            for r in 0..3 {
                for c in 0..12 {
                    db_bb[r][c] = db[r][0] * bb[0][c] + db[r][1] * bb[1][c] + db[r][2] * bb[2][c];
                }
            }
            for i in 0..12 {
                for j in 0..=i {
                    let bend = bb[0][i] * db_bb[0][j] + bb[1][i] * db_bb[1][j] + bb[2][i] * db_bb[2][j];
                    let shear = ds * (bs[0][i] * bs[0][j] + bs[1][i] * bs[1][j]);
                    ke[i][j] += (bend + shear) * det;
                }
            }
        }
    }
    for i in 0..12 {
        for j in (i + 1)..12 {
            ke[i][j] = ke[j][i];
        }
    }
    Some((ke, fw))
}

/// Maps local `(x, y)` inside an axis-aligned rectangular quad `coords` to natural `(xi, eta) ∈ [-1, 1]²`.
fn point_in_rect_quad(coords: &[P2; 4], p: P2) -> Option<(f64, f64)> {
    let x0 = coords[0][0];
    let x1 = coords[1][0];
    let y0 = coords[0][1];
    let y1 = coords[2][1];
    let dx = x1 - x0;
    let dy = y1 - y0;
    if dx <= 0.0 || dy <= 0.0 {
        return None;
    }
    let eps_x = 1e-9 * dx;
    let eps_y = 1e-9 * dy;
    if p[0] >= x0 - eps_x && p[0] <= x1 + eps_x && p[1] >= y0 - eps_y && p[1] <= y1 + eps_y {
        let xi = (2.0 * (p[0] - x0) / dx - 1.0).clamp(-1.0, 1.0);
        let eta = (2.0 * (p[1] - y0) / dy - 1.0).clamp(-1.0, 1.0);
        Some((xi, eta))
    } else {
        None
    }
}

/// Solves a Mindlin–Reissner slab plate across all factored load scenarios.
pub(crate) fn solve_slab_plate(input: &SlabPlateInput<'_>, scenarios: &[SlabLoadCase]) -> SlabPlateResult {
    if input.outer.len() < 3
        || !input.thickness.is_finite()
        || input.thickness <= 0.0
        || !input.e.is_finite()
        || input.e <= 0.0
        || !input.g.is_finite()
        || input.g <= 0.0
        || scenarios.is_empty()
    {
        return SlabPlateResult::zero();
    }
    if input.line_supports.is_empty() && input.point_supports.is_empty() {
        return SlabPlateResult::zero();
    }

    let frame = LocalFrame::from_outer(input.outer);
    let outer_l: Vec<P2> = input.outer.iter().map(|&p| frame.to_local(p)).collect();
    let holes_l: Vec<Vec<P2>> = input
        .holes
        .iter()
        .filter(|h| h.len() >= 3)
        .map(|h| h.iter().map(|&p| frame.to_local(p)).collect())
        .collect();

    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in &outer_l {
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    let lx = max_x - min_x;
    let ly = max_y - min_y;
    let max_span = lx.max(ly);
    let min_span = lx.min(ly);
    if max_span <= 1e-6 || min_span <= 1e-6 {
        return SlabPlateResult::zero();
    }

    let merge_tol = 1e-4 * min_span;
    let mut raw_x = vec![(min_x, true), (max_x, true)];
    let mut raw_y = vec![(min_y, true), (max_y, true)];
    let mut prot_x = vec![min_x, max_x];
    let mut prot_y = vec![min_y, max_y];

    for p in &outer_l {
        raw_x.push((p[0], false));
        raw_y.push((p[1], false));
    }
    for h in &holes_l {
        for p in h {
            raw_x.push((p[0], false));
            raw_y.push((p[1], false));
        }
    }

    let lines_l: Vec<(P2, P2)> = input.line_supports.iter().map(|s| (frame.to_local(s.a), frame.to_local(s.b))).collect();
    for &(a, b) in &lines_l {
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        if len <= 1e-9 {
            continue;
        }
        let dx = (b[0] - a[0]).abs();
        let dy = (b[1] - a[1]).abs();
        if dy <= 1e-3 * len {
            raw_y.push((0.5 * (a[1] + b[1]), false));
            raw_x.push((a[0], false));
            raw_x.push((b[0], false));
        } else if dx <= 1e-3 * len {
            raw_x.push((0.5 * (a[0] + b[0]), false));
            raw_y.push((a[1], false));
            raw_y.push((b[1], false));
        }
    }

    let pts_l: Vec<(usize, P2, bool, bool)> = input
        .point_supports
        .iter()
        .map(|s| (s.tag, frame.to_local(s.p), s.rx, s.ry))
        .collect();
    for &(_, p, _, _) in &pts_l {
        if p[0] >= min_x - merge_tol && p[0] <= max_x + merge_tol && p[1] >= min_y - merge_tol && p[1] <= max_y + merge_tol {
            raw_x.push((p[0], true));
            raw_y.push((p[1], true));
            prot_x.push(p[0].clamp(min_x, max_x));
            prot_y.push(p[1].clamp(min_y, max_y));
        }
    }

    let mut scenario_pl_local: Vec<Vec<(P2, f64)>> = Vec::with_capacity(scenarios.len());
    for sc in scenarios {
        let mut pls = Vec::with_capacity(sc.point_loads.len());
        for &(x, y, fz) in &sc.point_loads {
            let pl = frame.to_local([x, y]);
            raw_x.push((pl[0], true));
            raw_y.push((pl[1], true));
            prot_x.push(pl[0].clamp(min_x, max_x));
            prot_y.push(pl[1].clamp(min_y, max_y));
            pls.push((pl, fz));
        }
        scenario_pl_local.push(pls);
    }

    let bx = cap_breakpoints(merge_coords(&raw_x, merge_tol, min_x, max_x), &prot_x, MAX_DIVS_PER_AXIS, merge_tol);
    let by = cap_breakpoints(merge_coords(&raw_y, merge_tol, min_y, max_y), &prot_y, MAX_DIVS_PER_AXIS, merge_tol);

    let h_target = max_span / TARGET_DIVS_LONG as f64;
    let min_dx = if lx >= ly { 12 } else { ((12.0 * lx / ly).round() as usize).clamp(4, 12) };
    let min_dy = if ly >= lx { 12 } else { ((12.0 * ly / lx).round() as usize).clamp(4, 12) };
    let xs = subdivide_axis(&bx, h_target, min_dx, MAX_DIVS_PER_AXIS);
    let ys = subdivide_axis(&by, h_target, min_dy, MAX_DIVS_PER_AXIS);
    let nx = xs.len().saturating_sub(1);
    let ny = ys.len().saturating_sub(1);
    if nx == 0 || ny == 0 {
        return SlabPlateResult::zero();
    }

    let gx_nodes = xs.len();
    let gy_nodes = ys.len();
    let total_grid_nodes = gx_nodes * gy_nodes;
    // Number nodes along the shorter axis to minimize matrix half-bandwidth.
    let node_idx = |ix: usize, iy: usize| -> usize {
        if gx_nodes <= gy_nodes {
            iy * gx_nodes + ix
        } else {
            ix * gy_nodes + iy
        }
    };
    let mut node_coords = vec![[0.0; 2]; total_grid_nodes];
    for (ix, &x) in xs.iter().enumerate() {
        for (iy, &y) in ys.iter().enumerate() {
            node_coords[node_idx(ix, iy)] = [x, y];
        }
    }

    // Active quads: centroid inside outer polygon and outside all holes.
    let mut active_quads: Vec<([usize; 4], [P2; 4])> = Vec::new();
    let mut node_active = vec![false; total_grid_nodes];
    for ix in 0..nx {
        for iy in 0..ny {
            let xc = 0.5 * (xs[ix] + xs[ix + 1]);
            let yc = 0.5 * (ys[iy] + ys[iy + 1]);
            let c = [xc, yc];
            if point_in_poly(c, &outer_l) && !holes_l.iter().any(|h| point_in_poly(c, h)) {
                let n0 = node_idx(ix, iy);
                let n1 = node_idx(ix + 1, iy);
                let n2 = node_idx(ix + 1, iy + 1);
                let n3 = node_idx(ix, iy + 1);
                for nid in [n0, n1, n2, n3] {
                    node_active[nid] = true;
                }
                let coords = [
                    [xs[ix], ys[iy]],
                    [xs[ix + 1], ys[iy]],
                    [xs[ix + 1], ys[iy + 1]],
                    [xs[ix], ys[iy + 1]],
                ];
                active_quads.push(([n0, n1, n2, n3], coords));
            }
        }
    }
    if active_quads.is_empty() {
        return SlabPlateResult::zero();
    }

    // Identify vertical & rotational restraints on active nodes.
    let mut restrained = vec![[false; 3]; total_grid_nodes];
    let avg_h = 0.5 * (lx / nx as f64 + ly / ny as f64);
    let line_tol_aligned = (1e-3 * min_span).max(1e-5);
    let line_tol_oblique = 0.55 * avg_h;
    for &(a, b) in &lines_l {
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        if len <= 1e-9 {
            continue;
        }
        let dx_seg = (b[0] - a[0]).abs();
        let dy_seg = (b[1] - a[1]).abs();
        let along_u = dy_seg <= 1e-3 * len;
        let along_v = dx_seg <= 1e-3 * len;
        let aligned = along_u || along_v;
        let tol_perp = if aligned { line_tol_aligned } else { line_tol_oblique };
        let t_pad = tol_perp / len;
        for nid in 0..total_grid_nodes {
            if !node_active[nid] {
                continue;
            }
            let p = node_coords[nid];
            let (d, t) = point_to_segment_dist(p, a, b);
            if d <= tol_perp && t >= -t_pad && t <= 1.0 + t_pad {
                restrained[nid][0] = true;
                // SS-2 (hard simply supported): restrain tangential slope along aligned line
                // supports (`θy = 0` along `u`, `θx = 0` along `v`) on interior points or points
                // meeting the slab boundary so Mindlin–Reissner matches Navier series cleanly.
                let on_bound = (p[0] - min_x).abs() <= line_tol_aligned
                    || (p[0] - max_x).abs() <= line_tol_aligned
                    || (p[1] - min_y).abs() <= line_tol_aligned
                    || (p[1] - max_y).abs() <= line_tol_aligned;
                if aligned && ((t > 1e-4 && t < 1.0 - 1e-4) || on_bound) {
                    if along_u {
                        restrained[nid][2] = true;
                    }
                    if along_v {
                        restrained[nid][1] = true;
                    }
                }
            }
        }
    }

    // Snap each point support to the nearest active node within a reasonable distance.
    let mut tagged_nodes: Vec<(usize, usize)> = Vec::new();
    let max_snap_dist = max_span;
    for &(tag, p, rx, ry) in &pts_l {
        let best = (0..total_grid_nodes)
            .filter(|&nid| node_active[nid])
            .map(|nid| (nid, (node_coords[nid][0] - p[0]).hypot(node_coords[nid][1] - p[1])))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((nid, d)) = best {
            if d <= max_snap_dist {
                restrained[nid][0] = true;
                restrained[nid][1] |= rx;
                restrained[nid][2] |= ry;
                tagged_nodes.push((tag, nid));
            }
        }
    }

    // Prune disconnected islands that lack enough non-collinear vertical supports.
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); total_grid_nodes];
    for &(qnodes, _) in &active_quads {
        for i in 0..4 {
            for j in (i + 1)..4 {
                adj[qnodes[i]].push(qnodes[j]);
                adj[qnodes[j]].push(qnodes[i]);
            }
        }
    }
    let mut visited = vec![false; total_grid_nodes];
    let mut keep_node = vec![false; total_grid_nodes];
    for start in 0..total_grid_nodes {
        if !node_active[start] || visited[start] {
            continue;
        }
        let mut stack = vec![start];
        let mut comp = Vec::new();
        visited[start] = true;
        while let Some(u) = stack.pop() {
            comp.push(u);
            for &v in &adj[u] {
                if !visited[v] {
                    visited[v] = true;
                    stack.push(v);
                }
            }
        }
        let sup_pts: Vec<P2> = comp.iter().copied().filter(|&u| restrained[u][0]).map(|u| node_coords[u]).collect();
        if has_non_collinear_supports(&sup_pts, min_span) {
            for u in comp {
                keep_node[u] = true;
            }
        }
    }

    let kept_quads: Vec<([usize; 4], [P2; 4])> = active_quads
        .into_iter()
        .filter(|(qn, _)| qn.iter().all(|&u| keep_node[u]))
        .collect();
    if kept_quads.is_empty() {
        return SlabPlateResult::zero();
    }

    // Map free DOFs compactly and determine exact half-bandwidth.
    let mut dof_map = vec![[None; 3]; total_grid_nodes];
    let mut n_free = 0usize;
    for nid in 0..total_grid_nodes {
        if !keep_node[nid] {
            continue;
        }
        for k in 0..3 {
            if !restrained[nid][k] {
                dof_map[nid][k] = Some(n_free);
                n_free += 1;
            }
        }
    }
    if n_free == 0 {
        return SlabPlateResult::zero();
    }

    let mut bw = 0usize;
    for &(qn, _) in &kept_quads {
        let mut eqs = [0usize; 12];
        let mut count = 0usize;
        for &nid in &qn {
            for &eq in &dof_map[nid] {
                if let Some(e) = eq {
                    eqs[count] = e;
                    count += 1;
                }
            }
        }
        for i in 0..count {
            for j in (i + 1)..count {
                bw = bw.max(eqs[i].abs_diff(eqs[j]));
            }
        }
    }

    let stride = bw + 1;
    let mut band = vec![0.0; n_free * stride];
    let db = bending_d(input.e, input.nu, input.thickness);
    let ds = SHEAR_FACTOR * input.g * input.thickness;

    let mut elem_data: Vec<([usize; 4], [P2; 4], [[f64; 12]; 12], [f64; 4])> = Vec::with_capacity(kept_quads.len());
    for (qn, coords) in kept_quads {
        let Some((ke, fw)) = mitc4_element_stiffness(&coords, &db, ds) else {
            return SlabPlateResult::zero();
        };
        let mut eqs = [None; 12];
        for a in 0..4 {
            for k in 0..3 {
                eqs[3 * a + k] = dof_map[qn[a]][k];
            }
        }
        for i in 0..12 {
            let Some(ei) = eqs[i] else { continue };
            for j in 0..12 {
                let Some(ej) = eqs[j] else { continue };
                if ej <= ei {
                    band[ei * stride + (ej + bw - ei)] += ke[i][j];
                }
            }
        }
        elem_data.push((qn, coords, ke, fw));
    }

    let Ok(chol) = BandedCholesky::factor(band, n_free, bw) else {
        return SlabPlateResult::zero();
    };

    // Precompute local->global moment rotation factors for `u = (cos α, sin α)`.
    let (ca, sa) = (frame.u[0], frame.u[1]);
    let (c2, s2, cs) = (ca * ca, sa * sa, ca * sa);

    let mut mx_max = 0.0f64;
    let mut my_max = 0.0f64;
    let mut mxy_max = 0.0f64;
    let mut deflection_max = 0.0f64;
    let mut reaction_max = vec![0.0f64; tagged_nodes.len()];

    for (sc, pls) in scenarios.iter().zip(&scenario_pl_local) {
        let mut f_full = vec![0.0; total_grid_nodes * 3];
        if sc.uniform_pressure != 0.0 {
            let q = -sc.uniform_pressure;
            for (qn, _, _, fw) in &elem_data {
                for a in 0..4 {
                    f_full[qn[a] * 3] += q * fw[a];
                }
            }
        }
        for &(pl, fz) in pls {
            if fz == 0.0 {
                continue;
            }
            for (qn, coords, _, _) in &elem_data {
                if let Some((xi, eta)) = point_in_rect_quad(coords, pl) {
                    let (n, _, _) = q4_shapes(xi, eta);
                    for a in 0..4 {
                        f_full[qn[a] * 3] += fz * n[a];
                    }
                    break;
                }
            }
        }

        let mut rhs = vec![0.0; n_free];
        for nid in 0..total_grid_nodes {
            for k in 0..3 {
                if let Some(eq) = dof_map[nid][k] {
                    rhs[eq] = f_full[nid * 3 + k];
                }
            }
        }
        let Ok(sol) = chol.solve(&rhs) else {
            return SlabPlateResult::zero();
        };

        let mut u_full = vec![0.0; total_grid_nodes * 3];
        for nid in 0..total_grid_nodes {
            for k in 0..3 {
                if let Some(eq) = dof_map[nid][k] {
                    u_full[nid * 3 + k] = sol[eq];
                }
            }
            deflection_max = deflection_max.max(u_full[nid * 3].abs());
        }

        // Recover superconvergent bending moments at 2×2 Gauss points & nodal vertical reactions.
        let mut rz_nodes = vec![0.0; total_grid_nodes];
        for (qn, coords, ke, _) in &elem_data {
            let mut ue = [0.0; 12];
            for a in 0..4 {
                ue[3 * a] = u_full[qn[a] * 3];
                ue[3 * a + 1] = u_full[qn[a] * 3 + 1];
                ue[3 * a + 2] = u_full[qn[a] * 3 + 2];
            }
            for a in 0..4 {
                let row = 3 * a;
                let mut ku_w = 0.0;
                for j in 0..12 {
                    ku_w += ke[row][j] * ue[j];
                }
                rz_nodes[qn[a]] += ku_w;
            }
            for xi in [-GAUSS_PT, GAUSS_PT] {
                for eta in [-GAUSS_PT, GAUSS_PT] {
                    let Some((_, bb, _)) = mitc4_b(coords, xi, eta) else { continue };
                    let mut kappa = [0.0; 3];
                    for r in 0..3 {
                        for c in 0..12 {
                            kappa[r] += bb[r][c] * ue[c];
                        }
                    }
                    let mx = db[0][0] * kappa[0] + db[0][1] * kappa[1];
                    let my = db[1][0] * kappa[0] + db[1][1] * kappa[1];
                    let mxy = db[2][2] * kappa[2];
                    // Rotate moment tensor from slab local `(u, v)` back to global `(x, y)`.
                    let mx_g = c2 * mx + s2 * my - 2.0 * cs * mxy;
                    let my_g = s2 * mx + c2 * my + 2.0 * cs * mxy;
                    let mxy_g = cs * (mx - my) + (c2 - s2) * mxy;
                    mx_max = mx_max.max(mx_g.abs());
                    my_max = my_max.max(my_g.abs());
                    mxy_max = mxy_max.max(mxy_g.abs());
                }
            }
        }
        for (idx, &(_, nid)) in tagged_nodes.iter().enumerate() {
            let r_z = rz_nodes[nid] - f_full[nid * 3];
            reaction_max[idx] = reaction_max[idx].max(r_z.abs());
        }
    }

    // Serviceability (L/250) and Eurocode 2 flexural utilization (`M_Rd = 0.15 · f_cd · d²`).
    let d_eff = 0.85 * input.thickness;
    let f_cd = input.fc.max(1e3) / 1.5;
    let m_rd = 0.15 * f_cd * d_eff * d_eff;
    let defl_limit = min_span / 250.0;
    let util_defl = if defl_limit > 0.0 { deflection_max / defl_limit } else { 0.0 };
    let util_moment = if m_rd > 0.0 { mx_max.max(my_max) / m_rd } else { 0.0 };
    let utilization = util_defl.max(util_moment);

    let point_reactions = tagged_nodes
        .into_iter()
        .enumerate()
        .map(|(idx, (tag, _))| (tag, reaction_max[idx]))
        .collect();

    SlabPlateResult {
        mx_max,
        my_max,
        mxy_max,
        deflection_max,
        utilization,
        point_reactions,
        solved: true,
    }
}

/// True iff `pts` contains at least 3 non-collinear vertical support positions.
fn has_non_collinear_supports(pts: &[P2], scale: f64) -> bool {
    if pts.len() < 3 {
        return false;
    }
    let p0 = pts[0];
    let tol2 = (1e-4 * scale) * (1e-4 * scale);
    let mut dir: Option<(f64, f64)> = None;
    for &p in &pts[1..] {
        let dx = p[0] - p0[0];
        let dy = p[1] - p0[1];
        let d2 = dx * dx + dy * dy;
        if d2 <= tol2 {
            continue;
        }
        if let Some((ux, uy)) = dir {
            let area = (dx * uy - dy * ux).abs();
            if area > 1e-4 * scale * d2.sqrt() {
                return true;
            }
        } else {
            let l = d2.sqrt();
            dir = Some((dx / l, dy / l));
        }
    }
    false
}

/// Computes the Eurocode 2 (EN 1992-1-1 §6.4.2) basic control perimeter `u_1` at distance
/// `2d` from a rectangular column `(cx, cy, c1, c2)`, clipped to the slab net region.
///
/// For an interior column strictly farther than `2d` from all outer and hole boundaries,
/// this returns the exact analytical value `2(c1 + c2) + 4πd`. For edge, corner, inset,
/// or opening-adjacent columns, it integrates the arc length lying inside `outer \ holes`.
pub(crate) fn punching_control_perimeter(
    cx: f64,
    cy: f64,
    c1: f64,
    c2: f64,
    d: f64,
    outer: &[P2],
    holes: &[Vec<P2>],
) -> f64 {
    let r = 2.0 * d;
    let hx = 0.5 * c1;
    let hy = 0.5 * c2;
    let full = 2.0 * (c1 + c2) + 2.0 * PI * r;

    let min_bdist = point_to_poly_boundary_dist([cx, cy], outer);
    let min_hdist = holes.iter().map(|h| point_to_poly_boundary_dist([cx, cy], h)).fold(f64::INFINITY, f64::min);
    let clear_needed = hx.hypot(hy) + r;
    if point_in_poly([cx, cy], outer)
        && !holes.iter().any(|h| point_in_poly([cx, cy], h))
        && min_bdist >= clear_needed + 1e-9
        && min_hdist >= clear_needed + 1e-9
    {
        return full;
    }

    let in_net = |x: f64, y: f64| -> bool {
        point_in_poly([x, y], outer) && !holes.iter().any(|h| point_in_poly([x, y], h))
    };

    const SEG_SAMPLES: usize = 128;
    let mut u1 = 0.0;

    let integrate_line = |x0: f64, y0: f64, x1: f64, y1: f64| -> f64 {
        let len = (x1 - x0).hypot(y1 - y0);
        if len <= 0.0 {
            return 0.0;
        }
        let mut inside_cnt = 0usize;
        for k in 0..SEG_SAMPLES {
            let t = (k as f64 + 0.5) / SEG_SAMPLES as f64;
            if in_net(x0 + t * (x1 - x0), y0 + t * (y1 - y0)) {
                inside_cnt += 1;
            }
        }
        len * (inside_cnt as f64 / SEG_SAMPLES as f64)
    };
    let integrate_arc = |ox: f64, oy: f64, a0: f64, a1: f64| -> f64 {
        let arc_len = r * (a1 - a0).abs();
        let mut inside_cnt = 0usize;
        for k in 0..SEG_SAMPLES {
            let t = (k as f64 + 0.5) / SEG_SAMPLES as f64;
            let ang = a0 + t * (a1 - a0);
            if in_net(ox + r * ang.cos(), oy + r * ang.sin()) {
                inside_cnt += 1;
            }
        }
        arc_len * (inside_cnt as f64 / SEG_SAMPLES as f64)
    };

    // Four straight offset sides.
    u1 += integrate_line(cx - hx, cy - hy - r, cx + hx, cy - hy - r);
    u1 += integrate_line(cx + hx + r, cy - hy, cx + hx + r, cy + hy);
    u1 += integrate_line(cx + hx, cy + hy + r, cx - hx, cy + hy + r);
    u1 += integrate_line(cx - hx - r, cy + hy, cx - hx - r, cy - hy);
    // Four corner quarter-circle arcs of radius 2d.
    u1 += integrate_arc(cx + hx, cy - hy, -0.5 * PI, 0.0);
    u1 += integrate_arc(cx + hx, cy + hy, 0.0, 0.5 * PI);
    u1 += integrate_arc(cx - hx, cy + hy, 0.5 * PI, PI);
    u1 += integrate_arc(cx - hx, cy - hy, PI, 1.5 * PI);

    u1.max(0.5 * d)
}

/// Evaluates Eurocode 2 (EN 1992-1-1 §6.4.4 Eq. 6.47) punching shear check.
///
/// Returns `(shear_pa, allowable_pa, utilization)`.
pub(crate) fn punching_shear_check(
    v_ed: f64,
    cx: f64,
    cy: f64,
    c1: f64,
    c2: f64,
    thickness: f64,
    fc_pa: f64,
    outer: &[P2],
    holes: &[Vec<P2>],
) -> (f64, f64, f64) {
    let d = 0.85 * thickness.max(1e-6);
    let u1 = punching_control_perimeter(cx, cy, c1, c2, d, outer, holes);
    let shear_pa = v_ed.abs() / (u1 * d);
    let fck_mpa = (fc_pa.max(1e3)) / 1e6;
    let k = (1.0 + (0.2 / d).sqrt()).min(2.0);
    let c_rd_c = 0.18 / 1.5;
    let v_rd_c_mpa = c_rd_c * k * (100.0 * NOMINAL_RHO_L * fck_mpa).cbrt();
    let v_min_mpa = 0.035 * k.powf(1.5) * fck_mpa.sqrt();
    let allowable_pa = v_rd_c_mpa.max(v_min_mpa) * 1e6;
    let utilization = if allowable_pa > 0.0 { shear_pa / allowable_pa } else { 0.0 };
    (shear_pa, allowable_pa, utilization)
}

/// Shear-wall input descriptor for rigid-diaphragm lateral distribution.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShearWallInput {
    pub mid: P2,
    pub len: f64,
    pub height: f64,
    pub thickness: f64,
    pub e: f64,
    pub g: f64,
    /// Unit vector along wall axis `(ux, uy)`, canonicalized to positive dominant direction.
    pub dir: P2,
}

impl ShearWallInput {
    /// Canonicalizes `(dx, dy)` to a unit vector with positive dominant axis so parallel walls
    /// authored in opposite directions share a consistent positive shear sign.
    pub(crate) fn canonical_dir(a: P2, b: P2) -> P2 {
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = dx.hypot(dy);
        if len <= 1e-12 {
            return [1.0, 0.0];
        }
        let (ux, uy) = (dx / len, dy / len);
        if ux < -1e-9 || (ux.abs() <= 1e-9 && uy < 0.0) {
            [-ux, -uy]
        } else {
            [ux, uy]
        }
    }

    /// Cantilever bending + shear lateral stiffness `k = 1 / (H³ / (3 E I) + 1.2 H / (G A))`.
    pub(crate) fn stiffness(&self) -> f64 {
        let a = self.thickness * self.len;
        let i = self.thickness * self.len.powi(3) / 12.0;
        if a <= 0.0 || i <= 0.0 || self.e <= 0.0 || self.g <= 0.0 || self.height <= 0.0 {
            return 0.0;
        }
        let flex_bend = self.height.powi(3) / (3.0 * self.e * i);
        let flex_shear = 1.2 * self.height / (self.g * a);
        let flex = flex_bend + flex_shear;
        if flex.is_finite() && flex > 0.0 { 1.0 / flex } else { 0.0 }
    }
}

/// Distributes story lateral loads `(fx, fy)` at plan points `(px, py)` across `walls`
/// using a 3-DOF rigid-diaphragm stiffness formulation `(Δx, Δy, θz)` about the wall
/// stiffness centroid.
///
/// Returns signed in-plane shear force `V_i` (N) along each wall's canonical `dir`.
pub(crate) fn distribute_shear_walls(
    walls: &[ShearWallInput],
    loads: &[(f64, f64, f64, f64)], // (x, y, fx, fy)
) -> Vec<f64> {
    let m = walls.len();
    if m == 0 || loads.is_empty() {
        return vec![0.0; m];
    }
    let ks: Vec<f64> = walls.iter().map(ShearWallInput::stiffness).collect();
    let k_sum: f64 = ks.iter().sum();
    if k_sum <= 0.0 {
        return vec![0.0; m];
    }

    // Center diaphragm DOFs at the stiffness-weighted centroid for optimal conditioning.
    let x0 = walls.iter().zip(&ks).map(|(w, k)| w.mid[0] * k).sum::<f64>() / k_sum;
    let y0 = walls.iter().zip(&ks).map(|(w, k)| w.mid[1] * k).sum::<f64>() / k_sum;

    let mut vx = 0.0;
    let mut vy = 0.0;
    let mut mz0 = 0.0;
    for &(px, py, fx, fy) in loads {
        vx += fx;
        vy += fy;
        mz0 += (px - x0) * fy - (py - y0) * fx;
    }
    if vx == 0.0 && vy == 0.0 && mz0 == 0.0 {
        return vec![0.0; m];
    }

    let b_rows: Vec<[f64; 3]> = walls
        .iter()
        .map(|w| {
            let rx = w.mid[0] - x0;
            let ry = w.mid[1] - y0;
            [w.dir[0], w.dir[1], rx * w.dir[1] - ry * w.dir[0]]
        })
        .collect();

    let mut k3 = [[0.0f64; 3]; 3];
    for (b, &k) in b_rows.iter().zip(&ks) {
        if k <= 0.0 {
            continue;
        }
        for r in 0..3 {
            for c in 0..3 {
                k3[r][c] += k * b[r] * b[c];
            }
        }
    }
    let f3 = [vx, vy, mz0];

    // Pick active diaphragm DOFs (`Δx`, `Δy`, `θz`); drop pure-torsion if walls are collinear.
    let k_trans_max = k3[0][0].max(k3[1][1]);
    if k_trans_max <= 0.0 {
        return vec![0.0; m];
    }
    let mut active = Vec::with_capacity(3);
    if k3[0][0] > 1e-12 * k_trans_max {
        active.push(0);
    }
    if k3[1][1] > 1e-12 * k_trans_max {
        active.push(1);
    }
    let active_with_rot = {
        let mut a = active.clone();
        if k3[2][2] > 1e-12 * k_trans_max {
            a.push(2);
        }
        a
    };

    let solve_sub = |idxs: &[usize]| -> Option<[f64; 3]> {
        let n = idxs.len();
        if n == 0 {
            return None;
        }
        let mut mat = vec![0.0; n * n];
        let mut rhs = vec![0.0; n];
        for (ri, &r) in idxs.iter().enumerate() {
            rhs[ri] = f3[r];
            for (ci, &c) in idxs.iter().enumerate() {
                mat[ri * n + ci] = k3[r][c];
            }
        }
        let x = Cholesky::factor(mat, n).ok()?.solve(&rhs).ok()?;
        let mut full = [0.0; 3];
        for (ri, &r) in idxs.iter().enumerate() {
            full[r] = x[ri];
        }
        Some(full)
    };

    let disp = solve_sub(&active_with_rot).or_else(|| solve_sub(&active)).unwrap_or([0.0; 3]);
    b_rows
        .iter()
        .zip(&ks)
        .map(|(b, &k)| k * (b[0] * disp[0] + b[1] * disp[1] + b[2] * disp[2]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exact Timoshenko/Mindlin–Reissner Navier series for a simply supported rectangular plate
    /// under uniform pressure `q` (`a × b`, thickness `t`).
    fn navier_udl(a: f64, b: f64, t: f64, e: f64, nu: f64, q: f64) -> (f64, f64, f64) {
        let d = e * t.powi(3) / (12.0 * (1.0 - nu * nu));
        let g = e / (2.0 * (1.0 + nu));
        let ds = SHEAR_FACTOR * g * t;
        let (xc, yc) = (0.5 * a, 0.5 * b);
        let (mut w, mut mx, mut my) = (0.0, 0.0, 0.0);
        for m in (1..=49).step_by(2) {
            let am = m as f64 * PI / a;
            let sm = (am * xc).sin();
            for n in (1..=49).step_by(2) {
                let bn = n as f64 * PI / b;
                let sn = (bn * yc).sin();
                let qmn = 16.0 * q / (PI * PI * m as f64 * n as f64);
                let l2 = am * am + bn * bn;
                let wmn = qmn * (1.0 / (d * l2 * l2) + 1.0 / (ds * l2));
                // Mindlin–Reissner bending moment is unaffected by constant shear correction for SS-2 UDL.
                let w_bend = qmn / (d * l2 * l2);
                w += wmn * sm * sn;
                mx += d * (am * am + nu * bn * bn) * w_bend * sm * sn;
                my += d * (bn * bn + nu * am * am) * w_bend * sm * sn;
            }
        }
        (w, mx, my)
    }

    /// Exact Navier series deflection for a simply supported rectangular plate with center point load `P`.
    fn navier_point_defl(a: f64, b: f64, t: f64, e: f64, nu: f64, p: f64) -> f64 {
        let d = e * t.powi(3) / (12.0 * (1.0 - nu * nu));
        let g = e / (2.0 * (1.0 + nu));
        let ds = SHEAR_FACTOR * g * t;
        let mut w = 0.0;
        for m in (1..=69).step_by(2) {
            let am = m as f64 * PI / a;
            let sm = (am * 0.5 * a).sin();
            for n in (1..=69).step_by(2) {
                let bn = n as f64 * PI / b;
                let sn = (bn * 0.5 * b).sin();
                let pmn = 4.0 * p / (a * b) * sm * sn;
                let l2 = am * am + bn * bn;
                w += pmn * (1.0 / (d * l2 * l2) + 1.0 / (ds * l2)) * sm * sn;
            }
        }
        w
    }

    fn rect_supports(a: f64, b: f64) -> Vec<LineSupport> {
        vec![
            LineSupport { a: [0.0, 0.0], b: [a, 0.0] },
            LineSupport { a: [a, 0.0], b: [a, b] },
            LineSupport { a: [a, b], b: [0.0, b] },
            LineSupport { a: [0.0, b], b: [0.0, 0.0] },
        ]
    }

    fn rect_poly(a: f64, b: f64) -> Vec<P2> {
        vec![[0.0, 0.0], [a, 0.0], [a, b], [0.0, b]]
    }

    #[test]
    fn mitc4_square_and_rect_plates_match_timoshenko_navier() {
        let (e, nu) = (30e9, 0.2);
        let g = e / (2.0 * (1.0 + nu));
        for &(a, b, t, q) in &[
            (6.0, 6.0, 0.15, 10_000.0),
            (8.0, 5.0, 0.20, 12_000.0),
            (6.0, 6.0, 0.03, 1_000.0), // ultra-thin t/a = 0.005 (shear-locking test)
        ] {
            let outer = rect_poly(a, b);
            let sups = rect_supports(a, b);
            let inp = SlabPlateInput {
                outer: &outer,
                holes: &[],
                thickness: t,
                e,
                nu,
                g,
                fc: 30e6,
                line_supports: &sups,
                point_supports: &[],
            };
            let res = solve_slab_plate(&inp, &[SlabLoadCase { uniform_pressure: q, point_loads: Vec::new() }]);
            assert!(res.solved);
            let (w_ref, mx_ref, my_ref) = navier_udl(a, b, t, e, nu, q);
            let dw = (res.deflection_max - w_ref).abs() / w_ref;
            let dmx = (res.mx_max - mx_ref).abs() / mx_ref;
            let dmy = (res.my_max - my_ref).abs() / my_ref;
            assert!(dw < 0.01, "{a}x{b} t={t}: w got={} ref={w_ref} (err={dw:.4})", res.deflection_max);
            assert!(dmx < 0.02, "{a}x{b} t={t}: mx got={} ref={mx_ref} (err={dmx:.4})", res.mx_max);
            assert!(dmy < 0.02, "{a}x{b} t={t}: my got={} ref={my_ref} (err={dmy:.4})", res.my_max);
        }
    }

    #[test]
    fn mitc4_point_loaded_plate_matches_navier_deflection() {
        let (a, b, t, e, nu, p) = (6.0, 4.0, 0.15, 30e9, 0.25, 50_000.0);
        let g = e / (2.0 * (1.0 + nu));
        let outer = rect_poly(a, b);
        let sups = rect_supports(a, b);
        let inp = SlabPlateInput {
            outer: &outer,
            holes: &[],
            thickness: t,
            e,
            nu,
            g,
            fc: 30e6,
            line_supports: &sups,
            point_supports: &[],
        };
        let res = solve_slab_plate(
            &inp,
            &[SlabLoadCase { uniform_pressure: 0.0, point_loads: vec![(0.5 * a, 0.5 * b, -p)] }],
        );
        assert!(res.solved);
        let w_ref = navier_point_defl(a, b, t, e, nu, p);
        let dw = (res.deflection_max - w_ref).abs() / w_ref;
        assert!(dw < 0.02, "point load w got={} ref={w_ref} (err={dw:.4})", res.deflection_max);
        assert!(res.mx_max > 0.0 && res.my_max > 0.0);
    }

    #[test]
    fn mitc4_rotated_plate_matches_axis_aligned() {
        let (a, b, t, e, nu, q) = (6.0, 4.0, 0.20, 30e9, 0.2, 10_000.0);
        let g = e / (2.0 * (1.0 + nu));
        let ang = 37.0_f64.to_radians();
        let rot = |p: P2| -> P2 { [p[0] * ang.cos() - p[1] * ang.sin(), p[0] * ang.sin() + p[1] * ang.cos()] };
        let outer: Vec<P2> = rect_poly(a, b).into_iter().map(rot).collect();
        let sups: Vec<LineSupport> = rect_supports(a, b)
            .into_iter()
            .map(|s| LineSupport { a: rot(s.a), b: rot(s.b) })
            .collect();
        let inp = SlabPlateInput {
            outer: &outer,
            holes: &[],
            thickness: t,
            e,
            nu,
            g,
            fc: 30e6,
            line_supports: &sups,
            point_supports: &[],
        };
        let res = solve_slab_plate(&inp, &[SlabLoadCase { uniform_pressure: q, point_loads: Vec::new() }]);
        assert!(res.solved);
        let (w_ref, _, _) = navier_udl(a, b, t, e, nu, q);
        let dw = (res.deflection_max - w_ref).abs() / w_ref;
        assert!(dw < 0.01, "rotated w got={} ref={w_ref} (err={dw:.4})", res.deflection_max);
    }

    #[test]
    fn punching_shear_perimeters_match_hand_calculation() {
        let outer = rect_poly(10.0, 10.0);
        let (c1, c2, t) = (0.30, 0.40, 0.25);
        let d = 0.85 * t;

        // Interior column: exact 2(c1 + c2) + 4πd.
        let u_int = punching_control_perimeter(5.0, 5.0, c1, c2, d, &outer, &[]);
        let want_int = 2.0 * (c1 + c2) + 4.0 * PI * d;
        assert!((u_int - want_int).abs() < 1e-9, "interior u1={u_int} want={want_int}");

        // Edge column with face flush at y = 0 (center at y = c2/2): c1 + 2*c2 + 2πd.
        let u_edge = punching_control_perimeter(5.0, 0.5 * c2, c1, c2, d, &outer, &[]);
        let want_edge = c1 + 2.0 * c2 + 2.0 * PI * d;
        assert!((u_edge - want_edge).abs() / want_edge < 0.01, "edge u1={u_edge} want={want_edge}");

        // Corner column with faces flush at x = 0, y = 0: c1 + c2 + πd.
        let u_cor = punching_control_perimeter(0.5 * c1, 0.5 * c2, c1, c2, d, &outer, &[]);
        let want_cor = c1 + c2 + PI * d;
        assert!((u_cor - want_cor).abs() / want_cor < 0.01, "corner u1={u_cor} want={want_cor}");

        // Punching shear stress and EC2 allowable for C30 concrete.
        let (v_ed, allow, util) = punching_shear_check(400_000.0, 5.0, 5.0, 0.30, 0.30, 0.20, 30e6, &outer, &[]);
        let d2 = 0.85 * 0.20;
        let u2 = 2.0 * (0.30 + 0.30) + 4.0 * PI * d2;
        assert!((v_ed - 400_000.0 / (u2 * d2)).abs() < 1.0);
        let k = (1.0 + (0.2 / d2).sqrt()).min(2.0);
        let want_allow = 0.12 * k * (30.0_f64).cbrt() * 1e6;
        assert!((allow - want_allow).abs() < 1.0);
        assert!((util - v_ed / allow).abs() < 1e-9);
    }

    #[test]
    fn shear_wall_distribution_preserves_equilibrium_and_torsion() {
        let e = 30e9;
        let g = e / 2.4;
        let w_short = ShearWallInput {
            mid: [1.0, 0.0],
            len: 2.0,
            height: 3.0,
            thickness: 0.2,
            e,
            g,
            dir: [1.0, 0.0],
        };
        let w_long = ShearWallInput {
            mid: [2.0, 6.0],
            len: 4.0,
            height: 3.0,
            thickness: 0.2,
            e,
            g,
            dir: [1.0, 0.0],
        };
        let w_y1 = ShearWallInput {
            mid: [0.0, 3.0],
            len: 3.0,
            height: 3.0,
            thickness: 0.2,
            e,
            g,
            dir: [0.0, 1.0],
        };
        let w_y2 = ShearWallInput {
            mid: [8.0, 3.0],
            len: 3.0,
            height: 3.0,
            thickness: 0.2,
            e,
            g,
            dir: [0.0, 1.0],
        };
        let walls = [w_short, w_long, w_y1, w_y2];
        let fx = 100_000.0;
        let fy = 40_000.0;
        let px = 3.0;
        let py = 4.0;
        let v = distribute_shear_walls(&walls, &[(px, py, fx, fy)]);
        let sum_x: f64 = v.iter().zip(&walls).map(|(vi, w)| vi * w.dir[0]).sum();
        let sum_y: f64 = v.iter().zip(&walls).map(|(vi, w)| vi * w.dir[1]).sum();
        let sum_m: f64 = v
            .iter()
            .zip(&walls)
            .map(|(vi, w)| w.mid[0] * vi * w.dir[1] - w.mid[1] * vi * w.dir[0])
            .sum();
        let want_m = px * fy - py * fx;
        assert!((sum_x - fx).abs() < 1e-6, "sum_x={sum_x} want={fx}");
        assert!((sum_y - fy).abs() < 1e-6, "sum_y={sum_y} want={fy}");
        assert!((sum_m - want_m).abs() < 1e-5, "sum_m={sum_m} want={want_m}");
        assert!(v[1] > v[0], "stiffer longer wall must take more shear: {:?}", v);

        // Parallel symmetric walls authored in opposite directions get identical canonical sign.
        let dir1 = ShearWallInput::canonical_dir([0.0, 0.0], [4.0, 0.0]);
        let dir2 = ShearWallInput::canonical_dir([4.0, 6.0], [0.0, 6.0]);
        assert_eq!(dir1, [1.0, 0.0]);
        assert_eq!(dir2, [1.0, 0.0]);
    }

    #[test]
    fn mitc4_flat_slab_on_columns_transfers_exact_total_reaction() {
        let (a, b, t, e, nu, q) = (6.0, 6.0, 0.25, 30e9, 0.2, 10_000.0);
        let g = e / (2.0 * (1.0 + nu));
        let outer = rect_poly(a, b);
        let cols = [
            PointSupport { tag: 0, p: [0.0, 0.0], rx: false, ry: false },
            PointSupport { tag: 1, p: [a, 0.0], rx: false, ry: false },
            PointSupport { tag: 2, p: [a, b], rx: false, ry: false },
            PointSupport { tag: 3, p: [0.0, b], rx: false, ry: false },
            PointSupport { tag: 4, p: [0.5 * a, 0.5 * b], rx: false, ry: false },
        ];
        let inp = SlabPlateInput {
            outer: &outer,
            holes: &[],
            thickness: t,
            e,
            nu,
            g,
            fc: 30e6,
            line_supports: &[],
            point_supports: &cols,
        };
        let res = solve_slab_plate(&inp, &[SlabLoadCase { uniform_pressure: q, point_loads: Vec::new() }]);
        assert!(res.solved);
        let total_r: f64 = res.point_reactions.iter().map(|&(_, r)| r).sum();
        let want_total = q * a * b;
        assert!((total_r - want_total).abs() / want_total < 1e-9, "sum R={total_r} want={want_total}");
        // Interior column carries significantly more load than each corner column.
        let r_int = res.point_reactions.iter().find(|&&(tag, _)| tag == 4).unwrap().1;
        let r_cor = res.point_reactions.iter().find(|&&(tag, _)| tag == 0).unwrap().1;
        assert!(r_int > 3.0 * r_cor, "r_int={r_int}, r_cor={r_cor}");
    }
}
