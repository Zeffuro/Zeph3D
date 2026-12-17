use std::sync::OnceLock;

use zeph_rhi::Extent;

use super::AoShade;

pub(super) fn enabled(extent: Extent, samples: u32, ao: AoShade, compact_depth: bool) -> bool {
    static OVERRIDE: OnceLock<Option<bool>> = OnceLock::new();
    let preference =
        OVERRIDE.get_or_init(|| match std::env::var("ZEPH_DEPTH_PREPASS").as_deref() {
            Ok("1") => Some(true),
            Ok("0") => Some(false),
            _ => None,
        });
    preference.unwrap_or_else(|| automatic(extent, samples, ao, compact_depth))
}

fn automatic(extent: Extent, samples: u32, ao: AoShade, compact_depth: bool) -> bool {
    // At one sample, restrict the extra geometry pass to the cheaper static vertex stream.
    (samples == 4 || (samples == 1 && compact_depth))
        && ao == AoShade::Positions
        && u64::from(extent.width) * u64::from(extent.height) >= 1920 * 1080
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepass_follows_resolution_and_ao_mode_across_resizes() {
        let large = Extent {
            width: 1920,
            height: 1080,
        };
        let small = Extent {
            width: 1280,
            height: 720,
        };
        for compact in [false, true] {
            assert!(automatic(large, 4, AoShade::Positions, compact));
            assert_eq!(automatic(large, 1, AoShade::Positions, compact), compact);
            for samples in [1, 4] {
                assert!(!automatic(small, samples, AoShade::Positions, compact));
                assert!(!automatic(large, samples, AoShade::Off, compact));
                assert!(!automatic(large, samples, AoShade::OpaqueDepth, compact));
            }
        }
    }
}
