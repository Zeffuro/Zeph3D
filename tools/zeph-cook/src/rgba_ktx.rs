use anyhow::{Result, ensure};
use image::RgbaImage;

const HEADER_BYTES: usize = 80;
const LEVEL_INDEX_BYTES: usize = 24;
const DFD_BYTES: usize = 92;

fn size(width: u32, height: u32) -> usize {
    let mips = mip_dimensions(width, height);
    HEADER_BYTES
        + mips.len() * LEVEL_INDEX_BYTES
        + DFD_BYTES
        + mips.map(|(w, h)| w * h * 4).sum::<usize>()
}

pub fn encode(image: &RgbaImage, srgb: bool) -> Vec<u8> {
    let (width, height) = image.dimensions();
    let dimensions: Vec<_> = mip_dimensions(width, height).collect();
    let dfd_offset = HEADER_BYTES + dimensions.len() * LEVEL_INDEX_BYTES;
    let total_bytes = size(width, height);
    let mut bytes = Vec::with_capacity(total_bytes);
    bytes.extend(b"\xabKTX 20\xbb\r\n\x1a\n");
    for field in [
        if srgb { 43 } else { 37 }, // VK_FORMAT_R8G8B8A8_SRGB / UNORM
        1,
        width,
        height,
        0,
        0,
        1,
        dimensions.len() as u32,
        0,
        dfd_offset as u32,
        DFD_BYTES as u32,
        0,
        0,
    ] {
        bytes.extend(field.to_le_bytes());
    }
    bytes.extend([0; 16]);

    // The index starts at the base mip, with image data stored smallest first.
    let mut offset = total_bytes;
    let mut ranges = Vec::with_capacity(dimensions.len());
    for &(w, h) in &dimensions {
        let length = w * h * 4;
        bytes.extend(((offset - length) as u64).to_le_bytes());
        bytes.extend((length as u64).to_le_bytes());
        bytes.extend((length as u64).to_le_bytes());
        ranges.push(offset - length..offset);
        offset -= length;
    }
    bytes.extend((DFD_BYTES as u32).to_le_bytes());
    bytes.extend(0_u32.to_le_bytes());
    bytes.extend(2_u16.to_le_bytes());
    bytes.extend(((DFD_BYTES - 4) as u16).to_le_bytes());
    bytes.extend([1, 1, if srgb { 2 } else { 1 }, 0]);
    bytes.extend([0; 4]);
    bytes.extend([4, 0, 0, 0, 0, 0, 0, 0]);
    let alpha = if srgb { 0x1f } else { 0x0f };
    for (index, channel) in [0, 1, 2, alpha].into_iter().enumerate() {
        bytes.extend((index as u16 * 8).to_le_bytes());
        bytes.extend([7, channel, 0, 0, 0, 0]);
        bytes.extend(0_u32.to_le_bytes());
        bytes.extend(255_u32.to_le_bytes());
    }
    debug_assert_eq!(bytes.len(), offset);
    bytes.resize(total_bytes, 0);
    bytes[ranges[0].clone()].copy_from_slice(image.as_raw());
    for mip in 1..ranges.len() {
        let (previous, current) = (&ranges[mip - 1], &ranges[mip]);
        let (tail_mips, base_mips) = bytes.split_at_mut(previous.start);
        reduce(
            &base_mips[..previous.len()],
            &mut tail_mips[current.clone()],
            dimensions[mip - 1],
            dimensions[mip],
            srgb,
        );
    }
    bytes
}

pub fn check_size(width: u32, height: u32, budget: usize) -> Result<()> {
    ensure!(width > 0 && height > 0, "glTF image has empty dimensions");
    ensure!(
        size(width, height) <= budget,
        "glTF image {}×{} mip chain exceeds the cooked mesh size limit",
        width,
        height
    );
    Ok(())
}

fn mip_dimensions(width: u32, height: u32) -> impl ExactSizeIterator<Item = (usize, usize)> {
    let levels = (u32::BITS - width.max(height).leading_zeros()) as usize;
    (0..levels).map(move |level| {
        (
            (width >> level).max(1) as usize,
            (height >> level).max(1) as usize,
        )
    })
}

fn reduce(
    source: &[u8],
    destination: &mut [u8],
    (width, height): (usize, usize),
    (next_width, next_height): (usize, usize),
    srgb: bool,
) {
    // Area weights include every texel at odd sizes and keep alpha linear.
    let total_weight = (width * height) as u64;
    for y in 0..next_height {
        let (top, bottom) = (y * height, (y + 1) * height);
        for x in 0..next_width {
            let (left, right) = (x * width, (x + 1) * width);
            let mut sum = [0; 4];
            for sy in top / next_height..bottom.div_ceil(next_height) {
                let dy = bottom.min((sy + 1) * next_height) - top.max(sy * next_height);
                for sx in left / next_width..right.div_ceil(next_width) {
                    let dx = right.min((sx + 1) * next_width) - left.max(sx * next_width);
                    let weight = (dx * dy) as u64;
                    let start = (sy * width + sx) * 4;
                    for channel in 0..4 {
                        let sample = source[start + channel];
                        let linear = if srgb && channel < 3 {
                            SRGB_TO_LINEAR[sample as usize]
                        } else {
                            u16::from(sample)
                        };
                        sum[channel] += u64::from(linear) * weight;
                    }
                }
            }
            let start = (y * next_width + x) * 4;
            for (channel, sample) in sum.into_iter().enumerate() {
                let average = ((sample + total_weight / 2) / total_weight) as u16;
                destination[start + channel] = if srgb && channel < 3 {
                    to_srgb(average)
                } else {
                    average as u8
                };
            }
        }
    }
}

fn to_srgb(linear: u16) -> u8 {
    match SRGB_TO_LINEAR.binary_search(&linear) {
        Ok(index) => index as u8,
        Err(index) => {
            let lower = SRGB_TO_LINEAR[index - 1];
            let upper = SRGB_TO_LINEAR[index];
            if linear - lower < upper - linear {
                (index - 1) as u8
            } else {
                index as u8
            }
        }
    }
}

// IEC sRGB EOTF rounded to 16-bit linear samples for deterministic mip filtering.
const SRGB_TO_LINEAR: [u16; 256] = [
    0, 20, 40, 60, 80, 99, 119, 139, 159, 179, 199, 219, 241, 264, 288, 313, 340, 367, 396, 427,
    458, 491, 526, 562, 599, 637, 677, 718, 761, 805, 851, 898, 947, 997, 1048, 1101, 1156, 1212,
    1270, 1330, 1391, 1453, 1517, 1583, 1651, 1720, 1790, 1863, 1937, 2013, 2090, 2170, 2250, 2333,
    2418, 2504, 2592, 2681, 2773, 2866, 2961, 3058, 3157, 3258, 3360, 3464, 3570, 3678, 3788, 3900,
    4014, 4129, 4247, 4366, 4488, 4611, 4736, 4864, 4993, 5124, 5257, 5392, 5530, 5669, 5810, 5953,
    6099, 6246, 6395, 6547, 6700, 6856, 7014, 7174, 7335, 7500, 7666, 7834, 8004, 8177, 8352, 8528,
    8708, 8889, 9072, 9258, 9445, 9635, 9828, 10022, 10219, 10417, 10619, 10822, 11028, 11235,
    11446, 11658, 11873, 12090, 12309, 12530, 12754, 12980, 13209, 13440, 13673, 13909, 14146,
    14387, 14629, 14874, 15122, 15371, 15623, 15878, 16135, 16394, 16656, 16920, 17187, 17456,
    17727, 18001, 18277, 18556, 18837, 19121, 19407, 19696, 19987, 20281, 20577, 20876, 21177,
    21481, 21787, 22096, 22407, 22721, 23038, 23357, 23678, 24002, 24329, 24658, 24990, 25325,
    25662, 26001, 26344, 26688, 27036, 27386, 27739, 28094, 28452, 28813, 29176, 29542, 29911,
    30282, 30656, 31033, 31412, 31794, 32179, 32567, 32957, 33350, 33745, 34143, 34544, 34948,
    35355, 35764, 36176, 36591, 37008, 37429, 37852, 38278, 38706, 39138, 39572, 40009, 40449,
    40891, 41337, 41785, 42236, 42690, 43147, 43606, 44069, 44534, 45002, 45473, 45947, 46423,
    46903, 47385, 47871, 48359, 48850, 49344, 49841, 50341, 50844, 51349, 51858, 52369, 52884,
    53401, 53921, 54445, 54971, 55500, 56032, 56567, 57105, 57646, 58190, 58737, 59287, 59840,
    60396, 60955, 61517, 62082, 62650, 63221, 63795, 64372, 64952, 65535,
];
