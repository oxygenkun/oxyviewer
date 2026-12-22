//! Match the camera crop and full-sensor expansion rules in focusArea.ts.
use oxy_core::contracts::FocusInfo;

#[derive(Debug)]
pub struct Region {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub synthetic: bool,
}
pub fn regions(focus: &FocusInfo, display: (u32, u32), full: Option<(u32, u32)>) -> Vec<Region> {
    let (sw, sh) = (
        focus.coordinate_width as f32,
        focus.coordinate_height as f32,
    );
    if sw == 0. || sh == 0. || display.0 == 0 || display.1 == 0 {
        return Vec::new();
    }
    let aspect = display.0 as f32 / display.1 as f32;
    let mut w = sw;
    let mut h = sh;
    if ((sw / sh) / aspect - 1.).abs() > 0.005 {
        let expand = full
            .map(|size| super::geometry::oriented(size, display))
            .is_some_and(|(w, h)| {
                w > 0 && h > 0 && (aspect / (w as f32 / h as f32) - 1.).abs() <= 0.005
            });
        if (sw / sh > aspect) == expand {
            h = sw / aspect;
        } else {
            w = sh * aspect;
        }
    }
    focus
        .regions
        .iter()
        .filter_map(|region| {
            let x = (region.center_x as f32 - (sw - w) * 0.5) / w;
            let y = (region.center_y as f32 - (sh - h) * 0.5) / h;
            if !(0.0..=1.).contains(&x) || !(0.0..=1.).contains(&y) {
                return None;
            }
            let hw = region.width.map_or(sw * 0.04, |v| v as f32) / (2. * w);
            let hh = region.height.map_or(sh * 0.06, |v| v as f32) / (2. * h);
            let left = (x - hw).max(0.);
            let top = (y - hh).max(0.);
            Some(Region {
                x: left,
                y: top,
                w: (x + hw).min(1.) - left,
                h: (y + hh).min(1.) - top,
                synthetic: region.width.is_none() || region.height.is_none(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portrait_crop_expands_in_upright_sensor_coordinates() {
        let f = FocusInfo {
            coordinate_width: 3375,
            coordinate_height: 6000,
            regions: vec![oxy_media::types::FocusRegion {
                center_x: 0,
                center_y: 3000,
                width: Some(40),
                height: Some(40),
            }],
        };
        for full in [(6000, 4000), (4000, 6000)] {
            let r = regions(&f, (4000, 6000), Some(full));
            assert!((r[0].x + r[0].w / 2. - 0.078125).abs() < 0.0001);
            assert!((r[0].y + r[0].h / 2. - 0.5).abs() < 0.0001);
        }
    }

    #[test]
    fn cropped_preview_hides_outer_points_and_full_sensor_restores_them() {
        let f = FocusInfo {
            coordinate_width: 6000,
            coordinate_height: 4000,
            regions: vec![oxy_media::types::FocusRegion {
                center_x: 50,
                center_y: 2000,
                width: None,
                height: None,
            }],
        };
        assert!(regions(&f, (500, 500), None).is_empty());
        let r = regions(&f, (500, 500), Some((8000, 8000)));
        assert_eq!(r[0].x, 0.);
        assert!(r[0].synthetic);
        assert!((r[0].y - 0.48).abs() < 0.0001);
    }
}
