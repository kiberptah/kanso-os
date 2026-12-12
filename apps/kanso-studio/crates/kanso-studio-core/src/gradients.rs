//! Selection studies. All distances are logical pixels, before output scaling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Finish {
    Rounded,
    Capsule,
    SoftEdge,
    Feather,
    #[default]
    Bloom,
    Mist,
}

pub const DIRECTIONAL: [Finish; 3] = [Finish::Rounded, Finish::Capsule, Finish::SoftEdge];
pub const FEATHERED: [Finish; 3] = [Finish::Feather, Finish::Bloom, Finish::Mist];

impl Finish {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rounded => "A1   Rounded",
            Self::Capsule => "A2   Half circle",
            Self::SoftEdge => "A3   Soft edge",
            Self::Feather => "B1   Feather",
            Self::Bloom => "B2   Bloom",
            Self::Mist => "B3   Mist",
        }
    }

    pub fn radius(self, height: f64) -> f64 {
        let half = height / 2.;
        match self {
            Self::Rounded => half.min(8.),
            Self::Capsule => half,
            Self::SoftEdge => half.min(14.),
            _ => 0.,
        }
    }

    // Roll in with a short, smooth shoulder and ease out over the remaining
    // span. A wide row should not spread this transition over the whole view.
    pub fn opacity(self, x: f64, span: f64) -> f64 {
        let (rise, peak): (f64, f64) = match self {
            Self::Rounded | Self::Capsule => (0., 0.),
            Self::SoftEdge => (0.32, 16.),
            Self::Feather => (0., 36.),
            Self::Bloom => (0., 66.),
            Self::Mist => (0., 92.),
        };
        let peak = peak.min(span * 0.38);
        if x < peak {
            let t = x / peak;
            rise + (1. - rise) * (t * std::f64::consts::FRAC_PI_2).sin()
        } else {
            let t = ((x - peak) / (span - peak)).clamp(0., 1.);
            1. - t * t * (3. - 2. * t)
        }
    }

    /// Fraction of the row softened at each horizontal edge.
    pub fn softness(self) -> f64 {
        match self {
            Self::SoftEdge => 0.16,
            Self::Bloom => 0.24,
            Self::Mist => 0.5,
            _ => 0.,
        }
    }
}

pub fn extent(row: f64, content: f64, reach: f64) -> f64 {
    row.min(content + reach)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_at_sidebar_and_window_widths() {
        for width in [140., 186., 340., 1920.] {
            let span = extent(width, 152., 176.);
            assert_eq!(span, width.min(328.));
            for finish in DIRECTIONAL.into_iter().chain(FEATHERED) {
                let samples = (0..=100)
                    .map(|n| finish.opacity(span * f64::from(n) / 100., span))
                    .collect::<Vec<_>>();
                assert!(samples.iter().all(|v| (0.0..=1.0).contains(v)));
                assert!(samples[100] < 1e-6);
                let (peak, max) = samples
                    .iter()
                    .enumerate()
                    .max_by(|a, b| a.1.total_cmp(b.1))
                    .unwrap();
                assert!(*max >= 0.999);
                assert!(samples[..=peak].windows(2).all(|s| s[0] <= s[1]));
                assert!(samples[peak..].windows(2).all(|s| s[0] >= s[1]));
                if FEATHERED.contains(&finish) {
                    assert_eq!(samples[0], 0.);
                    assert!(finish.opacity(50., span) > 0.7);
                }
            }
        }
    }
}
