//! Deterministic, `wasm32`-clean camera framing presets over an axis-aligned building bounding box.

use std::str::FromStr;

/// Named camera presets shared by `bim render --preset` and MCP `render_view`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraPreset {
    Sw,
    Se,
    Ne,
    Nw,
    Aerial,
    Front,
    Rear,
    Left,
    Right,
    Fit,
}

impl CameraPreset {
    /// Lowercase canonical names for help text and schema validation.
    pub const ALL_NAMES: &'static [&'static str] = &[
        "sw", "se", "ne", "nw", "aerial", "front", "rear", "left", "right", "fit",
    ];

    /// Unit direction vector pointing from the target toward the camera eye (z-up model frame).
    pub fn direction(self) -> [f64; 3] {
        let raw: [f64; 3] = match self {
            Self::Sw | Self::Fit => [-1.0, -1.0, 0.58],
            Self::Se => [1.0, -1.0, 0.58],
            Self::Ne => [1.0, 1.0, 0.58],
            Self::Nw => [-1.0, 1.0, 0.58],
            Self::Aerial => [-0.45, -0.75, 1.35],
            Self::Front => [0.0, -1.0, 0.14],
            Self::Rear => [0.0, 1.0, 0.14],
            Self::Left => [-1.0, 0.0, 0.14],
            Self::Right => [1.0, 0.0, 0.14],
        };
        let len = (raw[0] * raw[0] + raw[1] * raw[1] + raw[2] * raw[2]).sqrt();
        [raw[0] / len, raw[1] / len, raw[2] / len]
    }
}

impl FromStr for CameraPreset {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sw" => Ok(Self::Sw),
            "se" => Ok(Self::Se),
            "ne" => Ok(Self::Ne),
            "nw" => Ok(Self::Nw),
            "aerial" => Ok(Self::Aerial),
            "front" => Ok(Self::Front),
            "rear" => Ok(Self::Rear),
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            "fit" => Ok(Self::Fit),
            other => Err(format!(
                "unknown camera preset `{other}` (known: {})",
                Self::ALL_NAMES.join(", ")
            )),
        }
    }
}

/// Computes `(eye, target)` framing `[min, max]` with ~18% breathing margin around the projected
/// extents for a perspective camera with vertical field-of-view `fov_deg` and `aspect = width/height`.
pub fn camera_for_bounds(
    preset: CameraPreset,
    min: [f64; 3],
    max: [f64; 3],
    aspect: f64,
    fov_deg: f64,
) -> ([f64; 3], [f64; 3]) {
    let target = [
        0.5 * (min[0] + max[0]),
        0.5 * (min[1] + max[1]),
        0.5 * (min[2] + max[2]),
    ];
    let hx = (0.5 * (max[0] - min[0])).max(0.5);
    let hy = (0.5 * (max[1] - min[1])).max(0.5);
    let hz = (0.5 * (max[2] - min[2])).max(0.5);

    let dir = preset.direction();
    // Build orthonormal camera basis (right, up, forward=dir).
    let world_up = [0.0, 0.0, 1.0];
    let mut right = [
        world_up[1] * dir[2] - world_up[2] * dir[1],
        world_up[2] * dir[0] - world_up[0] * dir[2],
        world_up[0] * dir[1] - world_up[1] * dir[0],
    ];
    let rlen = (right[0] * right[0] + right[1] * right[1] + right[2] * right[2]).sqrt();
    if rlen > 1e-6 {
        right = [right[0] / rlen, right[1] / rlen, right[2] / rlen];
    } else {
        right = [1.0, 0.0, 0.0];
    }
    let up = [
        dir[1] * right[2] - dir[2] * right[1],
        dir[2] * right[0] - dir[0] * right[2],
        dir[0] * right[1] - dir[1] * right[0],
    ];

    // Projected half-extents of the AABB along right, up, and view direction.
    let proj_r = hx * right[0].abs() + hy * right[1].abs() + hz * right[2].abs();
    let proj_u = hx * up[0].abs() + hy * up[1].abs() + hz * up[2].abs();
    let proj_d = hx * dir[0].abs() + hy * dir[1].abs() + hz * dir[2].abs();

    let vfov = fov_deg.clamp(10.0, 120.0).to_radians();
    let tan_v = (0.5 * vfov).tan().max(1e-3);
    let tan_h = (tan_v * aspect.max(0.2)).max(1e-3);
    let margin = 1.18;
    let dist = ((proj_u * margin) / tan_v).max((proj_r * margin) / tan_h) + proj_d * 0.9;
    let dist = dist.max(1.5);

    let eye = [
        target[0] + dir[0] * dist,
        target[1] + dir[1] * dist,
        target[2] + dir[2] * dist,
    ];
    (eye, target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_presets_parse_and_frame_bounds() {
        for name in CameraPreset::ALL_NAMES {
            let p = CameraPreset::from_str(name).unwrap();
            let (eye, target) = camera_for_bounds(p, [0.0, 0.0, 0.0], [10.0, 8.0, 6.0], 16.0 / 9.0, 45.0);
            assert_eq!(target, [5.0, 4.0, 3.0]);
            let d = ((eye[0] - target[0]).powi(2) + (eye[1] - target[1]).powi(2) + (eye[2] - target[2]).powi(2)).sqrt();
            assert!(d > 10.0 && d < 60.0, "preset {name} unreasonable dist {d}");
        }
        assert!(CameraPreset::from_str("SW").is_ok());
        assert!(CameraPreset::from_str("invalid").is_err());
    }
}
