//! Selection studies. All distances are logical pixels, before output scaling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Finish {
    Rounded,
    Capsule,
    SoftEdge,
    Feather,
    Bloom,
    Mist,
    Full,
    Fine,
    Taper,
    Halo,
    Pill,
    Wide,
    Offset,
    #[default]
    Roomy,
    Cushion,
}

pub const DIRECTIONAL: [Finish; 3] = [Finish::Rounded, Finish::Capsule, Finish::SoftEdge];
pub const FEATHERED: [Finish; 3] = [Finish::Feather, Finish::Bloom, Finish::Mist];
pub const BANDS: [Finish; 3] = [Finish::Mist, Finish::Full, Finish::Fine];
pub const SHAPES: [Finish; 3] = [Finish::Taper, Finish::Halo, Finish::Pill];

pub const FULL_STUDIES: [Finish; 4] =
    [Finish::Wide, Finish::Offset, Finish::Roomy, Finish::Cushion];

impl Finish {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rounded => "A1   Rounded",
            Self::Capsule => "A2   Half circle",
            Self::SoftEdge => "A3   Soft edge",
            Self::Feather => "B1   Feather",
            Self::Bloom => "B2   Bloom",
            Self::Mist => "B3   Mist",
            Self::Full => "C1   Full",
            Self::Fine => "C2   Fine",
            Self::Taper => "C3   Taper",
            Self::Halo => "C4   Halo",
            Self::Pill => "C5   Soft pill",
            Self::Wide => "D1   Wide",
            Self::Offset => "D2   Offset",
            Self::Roomy => "D3   Roomy",
            Self::Cushion => "D4   Cushion",
        }
    }

    pub fn has_cap(self) -> bool {
        BANDS.contains(&self) || SHAPES.contains(&self) || FULL_STUDIES.contains(&self)
    }

    /// The pill needs room to round off just past the label.
    pub fn span(self, row: f64, content: f64, length: f64) -> f64 {
        let reach = if self == Self::Pill {
            16. + 0.8 * length
        } else {
            56. + 2.4 * length
        };
        extent(row, content, reach)
    }

    /// Extra space for the feather on the leading side of the icon. Keep this
    /// inside the 10 px paint allowance in Studio's CSS, even at large sizes.
    pub fn overhang(self, radius: f64) -> f64 {
        let fraction = match self {
            Self::Wide => 0.5,
            Self::Offset => 0.4,
            Self::Roomy => 0.3,
            Self::Cushion => 0.2,
            _ => 0.,
        };
        radius.min(20.) * fraction
    }

    /// Bands repeat the icon's center column. Other profiles vary along the row.
    pub fn mask_width(self, anchor: f64, span: f64) -> f64 {
        match self {
            Self::Taper | Self::Halo | Self::Pill => span,
            Self::Cushion => (anchor * 2. + self.overhang(anchor)).min(span),
            _ => anchor,
        }
    }

    /// dx starts at the icon. The fullness adjustment preserves the center
    /// and transparent edges, and is neutral at the midpoint.
    pub fn mask(self, dx: f64, dy: f64, radius: f64, length: f64, fullness: f64) -> f64 {
        let full = |a: f64| 1. - (1. - a).powi(3);
        let a = match self {
            Self::Mist => mist_mask(dx, dy, radius),
            Self::Full => full(mist_mask(dx, dy, radius)),
            Self::Wide => {
                let stretch = 1. + self.overhang(radius) / radius;
                full(mist_mask(dx / stretch, dy, radius))
            }
            Self::Offset => full(mist_mask(dx + self.overhang(radius), dy, radius)),
            Self::Roomy => {
                let a = full(mist_mask(dx + self.overhang(radius), dy, radius));
                a * (2. - a)
            }
            Self::Cushion => {
                // A round pool at the icon blends into a quieter full-width band.
                let cap = full(mist_mask(self.overhang(radius) - dx.abs(), dy, radius));
                let band = full(mist_mask(dx, dy, radius)) * 0.78;
                band + (1. - band) * cap * (2. - cap)
            }
            Self::Fine => mist_mask(dx, dy, radius * 0.74),
            Self::Taper => {
                let t = (dx / length).clamp(0., 1.);
                let width = 1. - 0.72 * t * t * (3. - 2. * t);
                let a = mist_mask(dx, dy, radius * width);
                a * (2. - a)
            }
            Self::Halo => {
                let glow = full(mist_mask(-dx.abs(), dy, radius));
                let trail = mist_mask(dx, dy, radius * 0.7);
                glow + (1. - glow) * trail * 0.6
            }
            Self::Pill => mist_mask(dx.min(length - radius - dx), dy, radius),
            _ => return 1.,
        };
        a + (fullness / 50. - 1.) * a * (1. - a)
    }

    pub fn fade(self, x: f64, span: f64) -> f64 {
        match self {
            Self::Pill => 1., // Both ends are part of the mask.
            _ if self.has_cap() => mist_tail(x, span),
            _ => self.opacity(x, span),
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

    /// Initial opacity and the horizontal stop where the trailing fade begins.
    fn stops(self, span: f64) -> (f64, f64) {
        let (rise, peak): (f64, f64) = match self {
            Self::Rounded | Self::Capsule => (0., 0.),
            Self::SoftEdge => (0.32, 16.),
            Self::Feather => (0., 36.),
            Self::Bloom => (0., 66.),
            _ => (0., 92.),
        };
        (rise, peak.min(span * 0.38))
    }

    // Roll in with a short, smooth shoulder and ease out over the remaining
    // span. A wide row should not spread this transition over the whole view.
    pub fn opacity(self, x: f64, span: f64) -> f64 {
        let (rise, peak) = self.stops(span);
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
            _ => 0.,
        }
    }
}

/// Mist has a round leading cap and a long trailing fade. Its cap replaces
/// the usual horizontal ramp so changing the fade cannot move the icon highlight.
pub fn mist_tail(x: f64, span: f64) -> f64 {
    let (_, peak) = Finish::Mist.stops(span);
    Finish::Mist.opacity(x.max(peak), span)
}

/// Distance from the pill's center line, which starts at the icon center.
/// Negative dx points back toward the leading edge, including in RTL layouts.
pub fn mist_mask(dx: f64, dy: f64, radius: f64) -> f64 {
    let distance = dx.min(0.).hypot(dy);
    let t = (distance / radius).min(1.);
    1. - t * t * (3. - 2. * t)
}

pub fn extent(row: f64, content: f64, reach: f64) -> f64 {
    row.min(content + reach)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feather_profiles_keep_the_icon_bright_and_edges_clear() {
        assert_eq!(Finish::default(), Finish::Roomy);
        for finish in BANDS.into_iter().chain(SHAPES).chain(FULL_STUDIES) {
            for fullness in [0., 50., 100.] {
                for length in [120., 320.] {
                    let mask = |x, y| finish.mask(x, y, 20., length, fullness);
                    assert_eq!(mask(0., 0.), 1.);
                    assert_eq!(mask(-20. - finish.overhang(20.), 0.), 0.);
                    assert_eq!(
                        mask(length, 0.) * finish.fade(length + 20., length + 20.),
                        0.
                    );
                    for x in [-12., 0., 60., 120.] {
                        assert_eq!(mask(x, 20.), 0.);
                        for y in 0..20 {
                            let y = f64::from(y);
                            assert_eq!(mask(x, y), mask(x, -y));
                            assert!((0.0..=1.0).contains(&mask(x, y)));
                            assert!(mask(x, y) >= mask(x, y + 1.));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn full_studies_pad_the_icon_without_moving_the_fade() {
        for radius in [16., 20., 26.] {
            let at = |f: Finish, x: f64, y: f64| f.mask(x * radius, y * radius, radius, 200., 50.);
            for finish in FULL_STUDIES {
                assert!(finish.overhang(radius) <= 10.);
                assert!(at(finish, -0.5, 0.4) > at(Finish::Full, -0.5, 0.4));
                assert_eq!(at(finish, 0., 0.), 1.);
                assert_eq!(finish.fade(180., 240.), Finish::Full.fade(180., 240.));
                assert_eq!(
                    finish.span(600., 120., 50.),
                    Finish::Full.span(600., 120., 50.)
                );
            }
            assert!(at(Finish::Wide, -1.3, 0.) > at(Finish::Offset, -1.3, 0.));
            assert!(at(Finish::Offset, -0.6, 0.) > at(Finish::Wide, -0.6, 0.));
            assert_eq!(at(Finish::Wide, 1., 0.6), at(Finish::Full, 1., 0.6));
            assert!(at(Finish::Roomy, 1., 0.6) > at(Finish::Full, 1., 0.6));
            assert!(at(Finish::Cushion, 0., 0.6) > at(Finish::Cushion, 2., 0.6));
        }
    }

    #[test]
    fn profiles_vary_body_width_and_endings() {
        let sample = |f: Finish, x, y| f.mask(x, y, 20., 200., 50.);
        assert_eq!(sample(Finish::Mist, 40., 10.), 0.5);
        assert!(Finish::Mist.mask(40., 10., 20., 200., 0.) < 0.5);
        assert!(Finish::Mist.mask(40., 10., 20., 200., 100.) > 0.5);
        assert!(sample(Finish::Full, 40., 10.) > 0.8);
        assert!(sample(Finish::Fine, 40., 10.) < 0.25);
        assert!(sample(Finish::Taper, 40., 10.) > sample(Finish::Taper, 140., 10.));
        assert!(sample(Finish::Halo, 40., 0.) < sample(Finish::Halo, 0., 0.));
        assert_eq!(
            sample(Finish::Pill, -10., 4.),
            sample(Finish::Pill, 190., 4.)
        );
    }

    #[test]
    fn mist_is_round_at_the_icon_and_continuous_into_the_body() {
        for radius in [16., 20., 26.] {
            assert_eq!(mist_mask(0., 0., radius), 1.);
            assert_eq!(mist_mask(-radius, 0., radius), 0.);
            assert_eq!(mist_mask(0., radius, radius), 0.);
            let mid = mist_mask(-radius * 0.5, 0., radius);
            assert_eq!(mid, 0.5);
            assert!((mist_mask(-0.3 * radius, 0.4 * radius, radius) - mid).abs() < 1e-6);
            assert_eq!(mist_mask(50., -radius * 0.5, radius), mid);
            assert_eq!(mist_mask(-radius * 0.8, radius * 0.8, radius), 0.);
        }
        for span in [140., 186., 340., 480.] {
            assert_eq!(mist_tail(20., span), 1.);
            assert_eq!(mist_tail(span, span), 0.);
        }
    }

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
