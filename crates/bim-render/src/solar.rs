//! Physical solar azimuth/elevation calculation (NOAA / Meeus simplified SPA, accurate to <0.1°).
//!
//! Converts an ISO-8601 timestamp with explicit UTC/numeric offset plus `Site.latitude`,
//! `Site.longitude` (degrees), and `Site.true_north_angle` (radians CCW from model `+y`) into
//! model-space solar `[azimuth_deg, elevation_deg]` suitable for [`crate::gpu::RenderOptions::sun`].

/// Parsed UTC calendar timestamp with fractional seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UtcDateTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: f64,
}

/// Solar position angles in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SolarAngles {
    /// Solar azimuth in degrees clockwise from True North (`[0, 360)`).
    pub azimuth_true_deg: f64,
    /// Solar azimuth in model space (`[0, 360)` CW from `+y`), rotated for `Site.true_north_angle`.
    pub azimuth_model_deg: f64,
    /// Geometric solar elevation above the horizon in degrees (negative at night).
    pub elevation_deg: f64,
    /// Apparent solar elevation including standard atmospheric refraction (degrees).
    pub apparent_elevation_deg: f64,
    /// Solar declination in degrees (`~[-23.44, +23.44]`).
    pub declination_deg: f64,
    /// Equation of time in minutes.
    pub equation_of_time_min: f64,
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Howard Hinnant's exact Gregorian civil date → days since Unix epoch (`1970-01-01`).
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let d = d as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Converts a UTC timestamp to Julian Day (JD).
pub fn julian_day_utc(dt: UtcDateTime) -> f64 {
    let days = days_from_civil(dt.year, dt.month, dt.day) as f64;
    let frac_day = ((dt.hour as f64) * 3600.0 + (dt.minute as f64) * 60.0 + dt.second) / 86400.0;
    2440587.5 + days + frac_day
}

fn parse_digits(bytes: &[u8]) -> Result<u32, String> {
    if bytes.is_empty() || !bytes.iter().all(|b| b.is_ascii_digit()) {
        return Err("expected ASCII digits".into());
    }
    let s = std::str::from_utf8(bytes).map_err(|_| "invalid UTF-8".to_string())?;
    s.parse::<u32>().map_err(|_| "integer overflow".into())
}

/// Parses an ISO-8601 timestamp with explicit timezone offset (`Z`/`z` or `±HH:MM` / `±HHMM` / `±HH`),
/// converting it to UTC seconds since Unix epoch and [`UtcDateTime`].
///
/// Examples: `"2026-06-21T12:00:00Z"`, `"2026-06-21T13:00:00+01:00"`, `"2026-03-20T12:07Z"`.
pub fn parse_iso8601_unix_secs(input: &str) -> Result<f64, String> {
    let s = input.trim();
    let bytes = s.as_bytes();
    if bytes.len() < 17 {
        return Err(format!("invalid ISO-8601 timestamp `{input}`"));
    }
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return Err(format!("invalid ISO-8601 date separator in `{input}`"));
    }
    let sep = bytes[10];
    if sep != b'T' && sep != b't' && sep != b' ' {
        return Err(format!("expected `T` separator in ISO-8601 timestamp `{input}`"));
    }
    let year = parse_digits(&bytes[0..4])
        .map_err(|_| format!("invalid year in `{input}`"))? as i32;
    let month = parse_digits(&bytes[5..7])
        .map_err(|_| format!("invalid month in `{input}`"))?;
    let day = parse_digits(&bytes[8..10])
        .map_err(|_| format!("invalid day in `{input}`"))?;
    if !(1900..=2200).contains(&year) {
        return Err(format!("year {year} out of supported range 1900..=2200"));
    }
    let dim = days_in_month(year, month);
    if dim == 0 || day == 0 || day > dim {
        return Err(format!("invalid calendar date {year:04}-{month:02}-{day:02}"));
    }

    let rest = &bytes[11..];
    if rest.len() < 6 || rest[2] != b':' {
        return Err(format!("invalid time component in `{input}`"));
    }
    let hour = parse_digits(&rest[0..2])
        .map_err(|_| format!("invalid hour in `{input}`"))?;
    let minute = parse_digits(&rest[3..5])
        .map_err(|_| format!("invalid minute in `{input}`"))?;
    if hour > 23 || minute > 59 {
        return Err(format!("invalid clock time {hour:02}:{minute:02} in `{input}`"));
    }

    let mut pos = 5;
    let mut second = 0.0f64;
    if pos < rest.len() && rest[pos] == b':' {
        if pos + 3 > rest.len() {
            return Err(format!("truncated seconds in `{input}`"));
        }
        let sec_int = parse_digits(&rest[pos + 1..pos + 3])
            .map_err(|_| format!("invalid seconds in `{input}`"))?;
        if sec_int > 59 {
            return Err(format!("invalid seconds {sec_int:02} in `{input}`"));
        }
        second = sec_int as f64;
        pos += 3;
        if pos < rest.len() && rest[pos] == b'.' {
            pos += 1;
            let frac_start = pos;
            while pos < rest.len() && rest[pos].is_ascii_digit() {
                pos += 1;
            }
            if pos == frac_start {
                return Err(format!("empty fractional seconds in `{input}`"));
            }
            let frac_str = std::str::from_utf8(&rest[frac_start - 1..pos])
                .map_err(|_| format!("invalid fractional seconds in `{input}`"))?;
            let frac: f64 = frac_str
                .parse()
                .map_err(|_| format!("invalid fractional seconds in `{input}`"))?;
            second += frac;
        }
    }

    let tz = &rest[pos..];
    let offset_secs: f64 = match tz {
        [b'Z'] | [b'z'] => 0.0,
        [sign @ (b'+' | b'-'), tail @ ..] => {
            let sgn = if *sign == b'+' { 1.0 } else { -1.0 };
            let (oh, om) = match tail.len() {
                2 => (
                    parse_digits(&tail[0..2])
                        .map_err(|_| format!("invalid timezone hour in `{input}`"))?,
                    0,
                ),
                4 => (
                    parse_digits(&tail[0..2])
                        .map_err(|_| format!("invalid timezone hour in `{input}`"))?,
                    parse_digits(&tail[2..4])
                        .map_err(|_| format!("invalid timezone minute in `{input}`"))?,
                ),
                5 if tail[2] == b':' => (
                    parse_digits(&tail[0..2])
                        .map_err(|_| format!("invalid timezone hour in `{input}`"))?,
                    parse_digits(&tail[3..5])
                        .map_err(|_| format!("invalid timezone minute in `{input}`"))?,
                ),
                _ => return Err(format!("invalid timezone offset in `{input}`")),
            };
            if oh > 14 || om > 59 || (oh == 14 && om > 0) {
                return Err(format!("timezone offset out of range in `{input}`"));
            }
            sgn * ((oh as f64) * 3600.0 + (om as f64) * 60.0)
        }
        _ => {
            return Err(format!(
                "ISO-8601 timestamp `{input}` must include `Z` or `±HH:MM` timezone offset"
            ));
        }
    };

    let local_days = days_from_civil(year, month, day) as f64;
    let local_secs = local_days * 86400.0 + (hour as f64) * 3600.0 + (minute as f64) * 60.0 + second;
    Ok(local_secs - offset_secs)
}

/// Computes physical solar angles for a Unix UTC timestamp (seconds since `1970-01-01T00:00:00Z`),
/// geographic `latitude_deg` (`[-90, 90]`, north positive), `longitude_deg` (`[-180, 180]`, east
/// positive), and `true_north_angle_rad` (radians CCW from model `+y`).
pub fn solar_position_at_unix(
    unix_secs: f64,
    latitude_deg: f64,
    longitude_deg: f64,
    true_north_angle_rad: f64,
) -> SolarAngles {
    let jd = 2440587.5 + unix_secs / 86400.0;
    let t = (jd - 2451545.0) / 36525.0;

    // Mean longitude & mean anomaly (degrees).
    let l0_deg = (280.46646 + t * (36000.76983 + t * 0.0003032)).rem_euclid(360.0);
    let m_deg = 357.52911 + t * (35999.05029 - 0.0001537 * t);
    let m_rad = m_deg.to_radians();
    let e = 0.016708634 - t * (0.000042037 + 0.0000001267 * t);

    // Equation of center & apparent ecliptic longitude.
    let c_deg = m_rad.sin() * (1.914602 - t * (0.004817 + 0.000014 * t))
        + (2.0 * m_rad).sin() * (0.019993 - 0.000101 * t)
        + (3.0 * m_rad).sin() * 0.000289;
    let true_lon_deg = l0_deg + c_deg;
    let omega_rad = (125.04 - 1934.136 * t).to_radians();
    let lambda_rad = (true_lon_deg - 0.00569 - 0.00478 * omega_rad.sin()).to_radians();

    // Mean & corrected obliquity of the ecliptic.
    let eps0_deg = 23.0
        + (26.0 + (21.448 - t * (46.8150 + t * (0.00059 - t * 0.001813))) / 60.0) / 60.0;
    let eps_rad = (eps0_deg + 0.00256 * omega_rad.cos()).to_radians();

    // Solar declination.
    let dec_rad = (eps_rad.sin() * lambda_rad.sin()).clamp(-1.0, 1.0).asin();

    // Equation of time (minutes).
    let l0_rad = l0_deg.to_radians();
    let y = (eps_rad * 0.5).tan().powi(2);
    let eot_min = 4.0
        * (y * (2.0 * l0_rad).sin() - 2.0 * e * m_rad.sin()
            + 4.0 * e * y * m_rad.sin() * (2.0 * l0_rad).cos()
            - 0.5 * y * y * (4.0 * l0_rad).sin()
            - 1.25 * e * e * (2.0 * m_rad).sin())
        .to_degrees();

    // True solar time & hour angle (degrees; 0 at solar noon, negative AM, positive PM).
    let utc_minutes = (unix_secs.rem_euclid(86400.0)) / 60.0;
    let tst_min = (utc_minutes + eot_min + 4.0 * longitude_deg).rem_euclid(1440.0);
    let ha_deg = if tst_min * 0.25 < 0.0 {
        tst_min * 0.25 + 180.0
    } else {
        tst_min * 0.25 - 180.0
    };
    let ha_rad = ha_deg.to_radians();
    let lat_rad = latitude_deg.clamp(-90.0, 90.0).to_radians();

    // ENU solar direction vector (exact quadrant via atan2).
    let east = -dec_rad.cos() * ha_rad.sin();
    let north = dec_rad.sin() * lat_rad.cos() - dec_rad.cos() * lat_rad.sin() * ha_rad.cos();
    let up = (dec_rad.sin() * lat_rad.sin() + dec_rad.cos() * lat_rad.cos() * ha_rad.cos())
        .clamp(-1.0, 1.0);

    let elevation_deg = up.asin().to_degrees();
    let refraction_deg = atmospheric_refraction_deg(elevation_deg);
    let apparent_elevation_deg = elevation_deg + refraction_deg;
    let azimuth_true_deg = east.atan2(north).to_degrees().rem_euclid(360.0);
    // True North is rotated CCW from model +y by `true_north_angle_rad`.
    let azimuth_model_deg =
        (azimuth_true_deg - true_north_angle_rad.to_degrees()).rem_euclid(360.0);

    SolarAngles {
        azimuth_true_deg,
        azimuth_model_deg,
        elevation_deg,
        apparent_elevation_deg,
        declination_deg: dec_rad.to_degrees(),
        equation_of_time_min: eot_min,
    }
}

/// NOAA standard approximate atmospheric refraction correction in degrees.
fn atmospheric_refraction_deg(elev_deg: f64) -> f64 {
    if elev_deg > 85.0 {
        0.0
    } else if elev_deg > 5.0 {
        let te = elev_deg.to_radians().tan();
        (58.1 / te - 0.07 / te.powi(3) + 0.000086 / te.powi(5)) / 3600.0
    } else if elev_deg > -0.575 {
        (1735.0
            + elev_deg
                * (-518.2 + elev_deg * (103.4 + elev_deg * (-12.79 + elev_deg * 0.711))))
            / 3600.0
    } else {
        (-20.772 / elev_deg.to_radians().tan()) / 3600.0
    }
}

/// Parses an ISO-8601 timestamp and computes [`SolarAngles`] for the given site geolocation.
pub fn solar_position_iso(
    datetime_iso: &str,
    latitude_deg: f64,
    longitude_deg: f64,
    true_north_angle_rad: f64,
) -> Result<SolarAngles, String> {
    if !latitude_deg.is_finite() || !(-90.0..=90.0).contains(&latitude_deg) {
        return Err(format!("invalid latitude {latitude_deg}"));
    }
    if !longitude_deg.is_finite() || !(-180.0..=180.0).contains(&longitude_deg) {
        return Err(format!("invalid longitude {longitude_deg}"));
    }
    let tn = if true_north_angle_rad.is_finite() {
        true_north_angle_rad
    } else {
        0.0
    };
    let unix_secs = parse_iso8601_unix_secs(datetime_iso)?;
    Ok(solar_position_at_unix(unix_secs, latitude_deg, longitude_deg, tn))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn j2000_julian_day_is_exact() {
        let jd = julian_day_utc(UtcDateTime {
            year: 2000,
            month: 1,
            day: 1,
            hour: 12,
            minute: 0,
            second: 0.0,
        });
        assert!((jd - 2451545.0).abs() < 1e-9, "got {jd}");
    }

    #[test]
    fn textbook_nrel_spa_reference_angles() {
        // London summer solstice solar noon (~12:02:18Z on 2026-06-21).
        let lon_sum = solar_position_iso("2026-06-21T12:02:18Z", 51.5074, -0.1278, 0.0).unwrap();
        assert!((lon_sum.azimuth_true_deg - 180.0).abs() < 0.5, "london summer az={}", lon_sum.azimuth_true_deg);
        assert!((lon_sum.elevation_deg - 61.93).abs() < 0.25, "london summer el={}", lon_sum.elevation_deg);
        assert!((lon_sum.declination_deg - 23.44).abs() < 0.15);

        // London winter solstice solar noon (~11:58:26Z on 2026-12-21).
        let lon_win = solar_position_iso("2026-12-21T11:58:26Z", 51.5074, -0.1278, 0.0).unwrap();
        assert!((lon_win.azimuth_true_deg - 180.0).abs() < 0.5, "london winter az={}", lon_win.azimuth_true_deg);
        assert!((lon_win.elevation_deg - 15.05).abs() < 0.25, "london winter el={}", lon_win.elevation_deg);
        assert!((lon_win.declination_deg + 23.44).abs() < 0.15);

        // Equator vernal equinox solar noon (2026-03-20T12:07:30Z).
        let eq = solar_position_iso("2026-03-20T12:07:30Z", 0.0, 0.0, 0.0).unwrap();
        assert!(eq.elevation_deg > 89.5, "equator equinox el={}", eq.elevation_deg);

        // NYC summer solstice with timezone offset (-04:00) near solar noon.
        let nyc = solar_position_iso("2026-06-21T12:57:45-04:00", 40.7128, -74.0060, 0.0).unwrap();
        assert!((nyc.azimuth_true_deg - 180.0).abs() < 0.5, "nyc az={}", nyc.azimuth_true_deg);
        assert!((nyc.elevation_deg - 72.73).abs() < 0.25, "nyc el={}", nyc.elevation_deg);

        // Sydney December solstice solar noon -> sun is due North (az ~ 0/360).
        let syd = solar_position_iso("2026-12-21T01:53:05Z", -33.8688, 151.2093, 0.0).unwrap();
        let dist_north = syd.azimuth_true_deg.min(360.0 - syd.azimuth_true_deg);
        assert!(dist_north < 0.6, "sydney az={}", syd.azimuth_true_deg);
        assert!((syd.elevation_deg - 79.57).abs() < 0.3, "sydney el={}", syd.elevation_deg);

        // True North rotated +90 deg CCW from +y shifts azimuth_model by -90 deg.
        let rot = solar_position_iso(
            "2026-06-21T12:02:18Z",
            51.5074,
            -0.1278,
            std::f64::consts::FRAC_PI_2,
        )
        .unwrap();
        assert!((rot.azimuth_model_deg - 90.0).abs() < 0.5, "rotated az={}", rot.azimuth_model_deg);

        // Morning sun is East (~90), afternoon sun is West (~270).
        let am = solar_position_iso("2026-06-21T07:00:00Z", 51.5074, -0.1278, 0.0).unwrap();
        let pm = solar_position_iso("2026-06-21T17:00:00Z", 51.5074, -0.1278, 0.0).unwrap();
        assert!(am.azimuth_true_deg > 60.0 && am.azimuth_true_deg < 120.0, "am az={}", am.azimuth_true_deg);
        assert!(pm.azimuth_true_deg > 240.0 && pm.azimuth_true_deg < 300.0, "pm az={}", pm.azimuth_true_deg);
    }

    #[test]
    fn rejects_malformed_iso8601_strings() {
        for bad in [
            "",
            "not-a-date",
            "2026-13-01T12:00:00Z",
            "2026-02-29T12:00:00Z", // 2026 is not a leap year
            "2026-06-21T25:00:00Z",
            "2026-06-21T12:60:00Z",
            "2026-06-21T12:00:60Z",
            "2026-06-21T12:00:00",   // missing offset
            "2026-06-21T12:00:00+25:00",
            "2026-06-21T12:00:00.",
            "2026/06/21T12:00:00Z",
        ] {
            assert!(
                parse_iso8601_unix_secs(bad).is_err(),
                "expected error for malformed ISO-8601 `{bad}`"
            );
        }
        // Leap day in leap year 2024 succeeds.
        assert!(parse_iso8601_unix_secs("2024-02-29T12:00:00Z").is_ok());
    }
}
