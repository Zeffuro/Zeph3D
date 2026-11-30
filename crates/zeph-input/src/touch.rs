use serde::{Deserialize, Serialize};

const DEAD_ZONE: f64 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchControl {
    Left,
    Right,
    Up,
    Down,
    Reset,
    Confirm,
    Cancel,
    Tap,
}

impl TouchControl {
    pub(crate) const COUNT: usize = Self::Tap as usize + 1;
    pub const DRAG_DIRECTIONS: [Self; 4] = [Self::Left, Self::Right, Self::Up, Self::Down];

    pub fn is_recordable(self) -> bool {
        matches!(
            self,
            Self::Left | Self::Right | Self::Up | Self::Down | Self::Tap
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Drag left",
            Self::Right => "Drag right",
            Self::Up => "Drag up",
            Self::Down => "Drag down",
            Self::Reset => "Reset (API)",
            Self::Confirm => "Confirm (API)",
            Self::Cancel => "Cancel (API)",
            Self::Tap => "Tap",
        }
    }
}

#[derive(Debug)]
pub struct TouchGesture {
    origin: [f64; 2],
    first_direction: Option<TouchControl>,
    valid: bool,
}

impl TouchGesture {
    pub fn new(origin: [f64; 2]) -> Self {
        Self {
            origin,
            first_direction: None,
            valid: origin.into_iter().all(f64::is_finite),
        }
    }

    fn distances(&self, position: [f64; 2], scale: f64) -> Option<([f64; 4], f64)> {
        let threshold = DEAD_ZONE * scale;
        let [dx, dy] = [position[0] - self.origin[0], position[1] - self.origin[1]];
        (self.valid && threshold.is_finite() && threshold > 0.0 && dx.is_finite() && dy.is_finite())
            .then_some(([-dx, dx, -dy, dy], threshold))
    }

    pub fn moved(&mut self, position: [f64; 2], scale: f64) -> [bool; 4] {
        let Some((distance, threshold)) = self.distances(position, scale) else {
            self.valid = false;
            return [false; 4];
        };
        let directions = distance.map(|value| value >= threshold);
        if self.first_direction.is_none() {
            let mut best = threshold;
            for (index, value) in distance.into_iter().enumerate() {
                if value >= threshold && (self.first_direction.is_none() || value > best) {
                    self.first_direction = Some(TouchControl::DRAG_DIRECTIONS[index]);
                    best = value;
                }
            }
        }
        directions
    }

    pub fn finish(self, position: [f64; 2], scale: f64) -> Option<TouchControl> {
        let (distance, threshold) = self.distances(position, scale)?;
        self.first_direction.or_else(|| {
            distance
                .into_iter()
                .all(|value| value < threshold)
                .then_some(TouchControl::Tap)
        })
    }

    pub fn finish_menu(mut self, position: [f64; 2], scale: f64) -> Option<TouchControl> {
        self.moved(position, scale);
        self.finish(position, scale)
    }
}
