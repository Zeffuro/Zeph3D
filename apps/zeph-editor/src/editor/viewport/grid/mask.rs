use eframe::egui::{Pos2, Rect};

#[derive(Default)]
pub(super) struct GridMask {
    rects: Vec<Rect>,
    covered: Vec<[f64; 2]>,
}

impl GridMask {
    pub(super) fn new(items: impl Iterator<Item = Rect>) -> Self {
        Self {
            // Leave room for the line width and antialiasing on either side.
            rects: items.map(|rect| rect.expand(1.5)).collect(),
            covered: Vec::new(),
        }
    }

    pub(super) fn visible(&mut self, line: [Pos2; 2]) -> impl Iterator<Item = [f64; 2]> + '_ {
        self.covered.clear();
        let bounds = Rect::from_two_pos(line[0], line[1]);
        for &rect in &self.rects {
            if rect.intersects(bounds)
                && let Some(range) = intersection(line, rect)
            {
                self.covered.push(range);
            }
        }
        self.covered.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
        let mut start = 0.0_f64;
        self.covered
            .iter()
            .copied()
            .chain([[1.0, 1.0]])
            .filter_map(move |[lo, hi]| {
                let gap = (lo > start).then_some([start, lo]);
                start = start.max(hi);
                gap
            })
    }
}

fn intersection([from, to]: [Pos2; 2], rect: Rect) -> Option<[f64; 2]> {
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for axis in 0..2 {
        let start = f64::from(from[axis]);
        let delta = f64::from(to[axis]) - start;
        if delta == 0.0 {
            if !(rect.min[axis]..=rect.max[axis]).contains(&from[axis]) {
                return None;
            }
            continue;
        }
        let a = (f64::from(rect.min[axis]) - start) / delta;
        let b = (f64::from(rect.max[axis]) - start) / delta;
        lo = lo.max(a.min(b));
        hi = hi.min(a.max(b));
    }
    (lo < hi).then_some([lo, hi])
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn grid_resumes_after_overlapping_and_clipped_hud_items() {
        let block = |start, end| Rect::from_min_max(pos2(start, start), pos2(end, end));
        let mut mask =
            GridMask::new([block(26.5, 48.5), block(11.5, 28.5), block(76.5, 102.0)].into_iter());
        let points = |a, b| [pos2(a, a), pos2(b, b)];
        let mut visible = |line| mask.visible(line).collect::<Vec<_>>();
        assert_eq!(visible(points(0.0, 100.0)), [[0.0, 0.1], [0.5, 0.75]]);
        assert_eq!(visible(points(100.0, 0.0)), [[0.25, 0.5], [0.9, 1.0]]);
        assert_eq!(
            visible([pos2(0.0, 24.0), pos2(100.0, 24.0)]),
            [[0.0, 0.1], [0.3, 1.0]]
        );
        assert_eq!(
            visible([pos2(25.0, 0.0), pos2(25.0, 100.0)]),
            [[0.0, 0.1], [0.5, 1.0]]
        );
        assert!(visible(points(10.0, 49.0)).is_empty());
        assert_eq!(visible([pos2(0.0, 4.0), pos2(100.0, 4.0)]), [[0.0, 1.0]]);
    }

    #[test]
    fn dense_hud_reuses_one_gap_for_nested_items() {
        let rects = (0..zeph_ui::MAX_NODES).map(|i| {
            Rect::from_center_size(pos2(500.0, 20.0), eframe::egui::vec2(i as f32 + 1.0, 40.0))
        });
        let mut mask = GridMask::new(rects);
        let line = [pos2(0.0, 20.0), pos2(1000.0, 20.0)];
        let gaps = mask.visible(line).collect::<Vec<_>>();
        assert_eq!(gaps.len(), 2);
        assert!(gaps[0][1] < 0.25 && gaps[1][0] > 0.75);
    }
}
