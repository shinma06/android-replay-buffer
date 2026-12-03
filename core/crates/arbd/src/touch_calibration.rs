//! Convert evdev absolute-axis values into physical display pixels before gesture classification.

use std::collections::BTreeMap;

use arb_adb::wire::TouchEventPayload;

#[derive(Debug)]
struct Axis {
    min: i32,
    max: i32,
    pixels: i32,
}

impl Axis {
    fn project(&self, value: i32) -> Option<i32> {
        arb_verified::axis::project(self.min, self.max, self.pixels, value)
    }
}

#[derive(Debug, Default)]
pub(super) struct TouchCalibration {
    devices: BTreeMap<String, BTreeMap<u16, Axis>>,
}

impl TouchCalibration {
    pub(super) fn from_getevent(output: &str, width: u32, height: u32) -> Self {
        let mut calibration = Self::default();
        let mut device = None;
        for line in output.lines().map(str::trim) {
            if line.starts_with("add device ") {
                device = line.split_once(": ").map(|(_, path)| path.trim());
                continue;
            }
            let Some(device) = device else { continue };
            // getevent -lp prefixes the first absolute axis with "ABS (0003):".
            let axis_line = line.strip_prefix("ABS (0003):").unwrap_or(line).trim();
            let Some((label, fields)) = axis_line.split_once(':') else {
                continue;
            };
            let (code, pixels) = match label.trim() {
                "ABS_X" => (0x00, width),
                "ABS_Y" => (0x01, height),
                "ABS_MT_POSITION_X" => (0x35, width),
                "ABS_MT_POSITION_Y" => (0x36, height),
                _ => continue,
            };
            let field = |prefix| {
                fields
                    .split(',')
                    .find_map(|f| f.trim().strip_prefix(prefix)?.trim().parse::<i32>().ok())
            };
            if let (Some(min), Some(max), Ok(pixels)) =
                (field("min "), field("max "), i32::try_from(pixels))
                && min < max
                && pixels > 0
            {
                calibration
                    .devices
                    .entry(device.to_owned())
                    .or_default()
                    .insert(code, Axis { min, max, pixels });
            }
        }
        calibration
    }

    pub(super) fn display_value(&self, event: &TouchEventPayload) -> Option<i32> {
        if event.ev_type != 3 {
            return None;
        }
        let axis = self.devices.get(&event.device_path)?.get(&event.ev_code)?;
        // Emulator console injections can exceed the advertised evdev range. Keep known axes
        // in display space even then; None is reserved for axes with no calibration.
        axis.project(event.ev_value.clamp(axis.min, axis.max))
    }
}

/// X1 cross-check of the verified projection on five real evdev axis ranges.
#[cfg(kani)]
mod kani_proofs {
    use super::Axis;

    fn any_pixels() -> i32 {
        i32::from(kani::any::<u16>() % (1 << 13)) + 1
    }

    /// Display dimensions used by the monotonicity harnesses. With up to 2^13 symbolic
    /// pixels the two products `offset * (pixels - 1)` are symbolic by symbolic, and even a
    /// fixed `0..=4095` axis did not finish within 10 minutes (up to 2^8 pixels: 23 seconds).
    /// 1080 hits the `max == pixels` and `max == pixels - 1` quirks of the fixed axes below.
    const DISPLAY_PIXELS: [i32; 6] = [720, 1080, 1440, 2400, 3120, 4096];

    fn any_display_pixels() -> i32 {
        DISPLAY_PIXELS[usize::from(kani::any::<u8>() % 6)]
    }

    fn check_range_and_endpoints(axis: &Axis) {
        let v: i32 = kani::any();
        let r = axis.project(v);
        assert_eq!(
            r.is_some(),
            axis.min <= v && v <= axis.max,
            "Some iff value in [min,max]"
        );
        if let Some(p) = r {
            assert!(0 <= p && p <= axis.pixels - 1);
        }
        assert_eq!(axis.project(axis.min), Some(0), "min maps to first pixel");
        assert_eq!(
            axis.project(axis.max),
            Some(axis.pixels - 1),
            "max maps to last pixel"
        );
    }

    /// Monotonicity over adjacent values (all pairs follow by induction).
    fn check_monotonic(axis: &Axis) {
        let v: i32 = kani::any();
        kani::assume(axis.min <= v && v < axis.max);
        let (Some(p1), Some(p2)) = (axis.project(v), axis.project(v + 1)) else {
            panic!("values inside [min, max] always project");
        };
        assert!(p1 <= p2, "projection is non-decreasing");
    }

    /// Real touchscreen axis ranges: 15-bit HID digitizers, 12-bit controllers, drivers that
    /// report the last pixel index or the dimension itself as `max`, and a centred axis.
    const FIXED_AXES: [(i32, i32); 5] =
        [(0, 32767), (0, 4095), (0, 1079), (0, 1080), (-1000, 1000)];

    macro_rules! fixed_axis_harnesses {
        ($($idx:literal => $range:ident, $mono:ident;)*) => {$(
            #[kani::proof]
            fn $range() {
                let (min, max) = FIXED_AXES[$idx];
                check_range_and_endpoints(&Axis { min, max, pixels: any_pixels() });
            }

            #[kani::proof]
            fn $mono() {
                let (min, max) = FIXED_AXES[$idx];
                check_monotonic(&Axis { min, max, pixels: any_display_pixels() });
            }
        )*};
    }

    fixed_axis_harnesses! {
        0 => k6_axis_project_range_and_endpoints_span_0_32767, k6_axis_project_monotonic_span_0_32767_display_pixels;
        1 => k6_axis_project_range_and_endpoints_span_0_4095, k6_axis_project_monotonic_span_0_4095_display_pixels;
        2 => k6_axis_project_range_and_endpoints_span_0_1079, k6_axis_project_monotonic_span_0_1079_display_pixels;
        3 => k6_axis_project_range_and_endpoints_span_0_1080, k6_axis_project_monotonic_span_0_1080_display_pixels;
        4 => k6_axis_project_range_and_endpoints_span_m1000_1000, k6_axis_project_monotonic_span_m1000_1000_display_pixels;
    }
}
