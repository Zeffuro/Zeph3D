/// Runtime appearance of an entity's Outline component. RGB channels are linear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutlineStyle {
    pub enabled: bool,
    pub width: f32,
    pub color: [f32; 3],
    pub pixelated: bool,
    pub on_hover: bool,
}

impl OutlineStyle {
    pub const WIDTH_RANGE: std::ops::RangeInclusive<f32> = 1.0..=8.0;

    pub fn is_valid(self) -> bool {
        Self::WIDTH_RANGE.contains(&self.width)
            && self.color.iter().all(|v| (0.0..=1.0).contains(v))
    }

    pub fn rgba(self) -> [f32; 4] {
        let [r, g, b] = self.color;
        [r, g, b, 1.0]
    }
}
