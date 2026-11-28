use zeph_ui::{NineSlice, Rect};

pub(super) fn patches(
    slice: NineSlice,
    rect: Rect,
    dimensions: [u32; 2],
    scale: f32,
) -> impl Iterator<Item = (Rect, Rect)> {
    let [left, top, right, bottom] = slice.margins.map(f32::from);
    let x = boundary(rect.min[0], rect.max[0], left * scale, right * scale);
    let y = boundary(rect.min[1], rect.max[1], top * scale, bottom * scale);
    let [width, height] = dimensions.map(|size| size as f32);
    let u = [0.0, left / width, 1.0 - right / width, 1.0];
    let v = [0.0, top / height, 1.0 - bottom / height, 1.0];
    (0..3).flat_map(move |row| {
        (0..3)
            .filter(move |&col| slice.draw_center || row != 1 || col != 1)
            .map(move |col| {
                let area = Rect {
                    min: [x[col], y[row]],
                    max: [x[col + 1], y[row + 1]],
                };
                let uv = Rect {
                    min: [u[col], v[row]],
                    max: [u[col + 1], v[row + 1]],
                };
                (area, uv)
            })
    })
}

fn boundary(start: f32, end: f32, near: f32, far: f32) -> [f32; 4] {
    let total = near + far;
    if total > end - start {
        let split = start + (end - start) * (near / total);
        [start, split, split, end]
    } else {
        [start, start + near, (end - far).max(start + near), end]
    }
}
