use eframe::egui;

#[derive(Default)]
pub(super) struct Brackets(Vec<u8>);

impl Brackets {
    pub(super) fn split(
        &mut self,
        ui: &egui::Ui,
        bytes: &[u8],
        start: usize,
        end: usize,
    ) -> (usize, Option<egui::Color32>) {
        let Some(offset) = bytes[start..end]
            .iter()
            .position(|&byte| matches!(byte, b'(' | b')' | b'[' | b']' | b'{' | b'}'))
        else {
            return (end, None);
        };
        if offset > 0 {
            return (start + offset, None);
        }
        let depth = match bytes[start] {
            opening @ (b'(' | b'[' | b'{') => {
                let depth = self.0.len();
                self.0.push(opening);
                depth
            }
            closing => {
                let expected = match closing {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                let Some(&top) = self.0.last() else {
                    return (start + 1, None);
                };
                if top != expected {
                    return (start + 1, None);
                }
                self.0.pop();
                self.0.len()
            }
        };
        (start + 1, Some(color(ui, depth)))
    }
}

fn color(ui: &egui::Ui, depth: usize) -> egui::Color32 {
    const DARK: [[u8; 3]; 3] = [[240, 197, 104], [197, 169, 250], [130, 212, 203]];
    const LIGHT: [[u8; 3]; 3] = [[143, 80, 18], [116, 56, 156], [16, 105, 94]];
    let palette = if ui.visuals().dark_mode { DARK } else { LIGHT };
    let [red, green, blue] = palette[depth % palette.len()];
    egui::Color32::from_rgb(red, green, blue)
}
