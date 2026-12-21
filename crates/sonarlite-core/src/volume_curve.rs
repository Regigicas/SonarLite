//! Converts Sonar's channel volume (the scalar volume of its virtual endpoints) to dB.
//!
//! Sonar sets each channel with IAudioEndpointVolume::SetMasterVolumeLevelScalar, so the real
//! attenuation follows Windows' audio-taper curve for a software volume range of [-96, 0] dB,
//! which is not a plain 20·log10. The table was measured on Windows 11 (GetMasterVolumeLevel
//! at each 1 % step) and matches the readings of all Sonar virtual devices.

const DECIBELS_PER_PERCENT: [f32; 101] = [
    -96.00, -67.50, -58.17, -52.44, -48.28, -45.02, -42.34, -40.06, -38.08, -36.33,
    -34.75, -33.33, -32.03, -30.83, -29.72, -28.68, -27.71, -26.80, -25.94, -25.13,
    -24.35, -23.62, -22.92, -22.25, -21.61, -20.99, -20.40, -19.83, -19.28, -18.75,
    -18.24, -17.74, -17.26, -16.80, -16.34, -15.91, -15.48, -15.07, -14.66, -14.27,
    -13.89, -13.51, -13.15, -12.79, -12.44, -12.10, -11.77, -11.45, -11.13, -10.81,
    -10.51, -10.21, -9.91, -9.63, -9.34, -9.06, -8.79, -8.52, -8.26, -8.00,
    -7.75, -7.50, -7.25, -7.01, -6.77, -6.53, -6.30, -6.07, -5.85, -5.63,
    -5.41, -5.19, -4.98, -4.77, -4.57, -4.36, -4.16, -3.96, -3.77, -3.58,
    -3.38, -3.20, -3.01, -2.83, -2.64, -2.47, -2.29, -2.11, -1.94, -1.77,
    -1.60, -1.43, -1.27, -1.10, -0.94, -0.78, -0.62, -0.46, -0.31, -0.15,
    0.00,
];

/// `scalar` is a volume in 0..1. Returns the attenuation in dB, negative infinity for silence.
pub fn to_decibels(scalar: f64) -> f64 {
    if scalar <= 0.0 {
        return f64::NEG_INFINITY;
    }
    if scalar >= 1.0 {
        return 0.0;
    }
    let position = scalar * 100.0;
    let index = position as usize;
    let fraction = position - index as f64;
    let low = DECIBELS_PER_PERCENT[index] as f64;
    let high = DECIBELS_PER_PERCENT[index + 1] as f64;
    low + (high - low) * fraction
}

#[cfg(test)]
mod tests {
    use super::to_decibels;

    #[test]
    fn endpoints_and_interpolation() {
        assert_eq!(to_decibels(0.0), f64::NEG_INFINITY);
        assert_eq!(to_decibels(1.0), 0.0);
        assert!((to_decibels(0.5) - -10.51).abs() < 1e-4);
        assert!((to_decibels(0.505) - (-10.51 + -10.21) / 2.0).abs() < 1e-4);
    }
}
