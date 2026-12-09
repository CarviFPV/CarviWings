//! International Standard Atmosphere. Mirrors `flight/atmosphere.ts`.

/// Sea-level density, kg/m³.
pub const SEA_LEVEL_DENSITY: f64 = 1.225;

/// ISA density at a geometric altitude in metres.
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
    fn thinner_up_high() {
        assert_eq!(air_density(-10.0), SEA_LEVEL_DENSITY);
        let alps = air_density(2500.0);
        assert!(alps < 1.0 && alps > 0.9);
        assert_eq!(air_density(30000.0), 0.088);
    }
}
