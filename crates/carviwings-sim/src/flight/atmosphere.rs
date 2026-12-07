//! International Standard Atmosphere helpers.
//!
//! Ported from `src/sim/flight/atmosphere.ts`.

/// Sea-level density, kg/m^3.
pub const SEA_LEVEL_DENSITY: f64 = 1.225;

/// ISA air density at a geometric altitude in metres.
///
/// This matters for gameplay, not just realism: the Swiss Alps and Rocky
/// Mountains presets start above 2000 m, where a wing needs noticeably more
/// airspeed for the same lift.
pub fn air_density(altitude_metres: f64) -> f64 {
    if altitude_metres <= 0.0 {
        return SEA_LEVEL_DENSITY;
    }
    if altitude_metres > 20000.0 {
        return 0.088;
    }
    SEA_LEVEL_DENSITY * (1.0 - 2.25577e-5 * altitude_metres).powf(4.25588)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn density_falls_with_altitude() {
        assert_eq!(air_density(0.0), SEA_LEVEL_DENSITY);
        assert_eq!(air_density(-500.0), SEA_LEVEL_DENSITY, "below the field");
        let at_2000 = air_density(2000.0);
        assert!(at_2000 < SEA_LEVEL_DENSITY * 0.85 && at_2000 > SEA_LEVEL_DENSITY * 0.8);
        // The model floors out at the 20 km mark rather than continuing down.
        assert_eq!(air_density(20001.0), 0.088);
        assert_eq!(air_density(50000.0), 0.088);
    }
}
