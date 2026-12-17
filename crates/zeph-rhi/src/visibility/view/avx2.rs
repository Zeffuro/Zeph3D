use std::{arch::x86_64::*, sync::OnceLock};

use super::{VisibilityInstance, VisibilityView};

pub(super) fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        is_x86_feature_detected!("avx2")
            && std::env::var_os("ZEPH_CPU_CULLING").is_none_or(|value| value != "scalar")
    })
}

#[target_feature(enable = "avx2")]
fn bounds(instances: &[VisibilityInstance; 8]) -> [__m256; 4] {
    let pairs: [__m256; 4] = std::array::from_fn(|i| {
        let row = |index: usize| {
            let [x, y, z, h] = instances[index].center_half_size;
            _mm_setr_ps(x, y, z, h)
        };
        _mm256_insertf128_ps::<1>(_mm256_castps128_ps256(row(i)), row(i + 4))
    });
    // Transpose two sets of four bounds in registers, keeping slot order in the lanes.
    let [a, b, c, d] = pairs;
    let ab = _mm256_unpacklo_ps(a, b);
    let cd = _mm256_unpacklo_ps(c, d);
    let ef = _mm256_unpackhi_ps(a, b);
    let gh = _mm256_unpackhi_ps(c, d);
    [
        _mm256_shuffle_ps::<0x44>(ab, cd),
        _mm256_shuffle_ps::<0xee>(ab, cd),
        _mm256_shuffle_ps::<0x44>(ef, gh),
        _mm256_shuffle_ps::<0xee>(ef, gh),
    ]
}

static LANES: [[u8; 8]; 256] = {
    let mut table = [[0; 8]; 256];
    let mut mask = 1usize;
    while mask < table.len() {
        let mut pending = mask;
        let mut i = 0;
        while pending != 0 {
            table[mask][i] = pending.trailing_zeros() as u8;
            pending &= pending - 1;
            i += 1;
        }
        mask += 1;
    }
    table
};

#[target_feature(enable = "avx2")]
pub(super) fn select(view: &VisibilityView, instances: &[VisibilityInstance], ids: &mut Vec<u32>) {
    append(view, instances, 0, ids);
}

#[target_feature(enable = "avx2")]
pub(super) fn select_patched(
    view: &VisibilityView,
    base: &[VisibilityInstance],
    mut updates: &[(usize, VisibilityInstance)],
    ids: &mut Vec<u32>,
) {
    use bytemuck::Zeroable;

    // Keep clean spans contiguous and patch only the 4 KiB blocks touched by sorted edits.
    const BLOCK: usize = 128;
    let mut scratch = [VisibilityInstance::zeroed(); BLOCK];
    let mut start = 0;
    while let Some(&(slot, _)) = updates.first() {
        let block = slot / BLOCK * BLOCK;
        if start < block {
            append(view, &base[start..block], start, ids);
        }
        let end = (block + BLOCK).min(base.len());
        let poses = &mut scratch[..end - block];
        poses.copy_from_slice(&base[block..end]);
        while let Some(&(slot, pose)) = updates.first() {
            if slot >= end {
                break;
            }
            poses[slot - block] = pose;
            updates = &updates[1..];
        }
        append(view, poses, block, ids);
        start = end;
    }
    if start < base.len() {
        append(view, &base[start..], start, ids);
    }
}

#[target_feature(enable = "avx2")]
fn append(
    view: &VisibilityView,
    instances: &[VisibilityInstance],
    offset: usize,
    ids: &mut Vec<u32>,
) {
    let first = packets(view, instances, |base, mask| {
        if mask == 0 {
            return;
        }
        let lanes = i64::from_ne_bytes(LANES[mask as usize]);
        let offsets = _mm256_cvtepu8_epi32(_mm_cvtsi64_si128(lanes));
        let slots = _mm256_add_epi32(_mm256_set1_epi32((offset + base) as i32), offsets);
        ids.reserve(8);
        let next = ids.len() + mask.count_ones() as usize;
        let spare = &mut ids.spare_capacity_mut()[..8];
        // The entire packet fits in spare capacity. Only its ordered prefix becomes visible.
        unsafe {
            _mm256_storeu_si256(spare.as_mut_ptr().cast(), slots);
            ids.set_len(next);
        }
    });
    view.visit_scalar(&instances[first..], |i| {
        ids.push((offset + first + i) as u32)
    });
}

#[target_feature(enable = "avx2")]
pub(super) fn visit(
    view: &VisibilityView,
    instances: &[VisibilityInstance],
    mut emit: impl FnMut(usize),
) {
    let first = packets(view, instances, |base, mut mask| {
        while mask != 0 {
            emit(base + mask.trailing_zeros() as usize);
            mask &= mask - 1;
        }
    });
    view.visit_scalar(&instances[first..], |i| emit(first + i));
}

#[target_feature(enable = "avx2")]
fn packets(
    view: &VisibilityView,
    instances: &[VisibilityInstance],
    mut emit: impl FnMut(usize, u32),
) -> usize {
    let (blocks, _) = instances.as_chunks::<8>();
    for (index, block) in blocks.iter().enumerate() {
        let [x, y, z, half_size] = bounds(block);
        let mut valid = _mm256_castsi256_ps(_mm256_set1_epi32(-1));
        for &[a, b, c, d] in &view.planes {
            let mul = |s, v| _mm256_mul_ps(_mm256_set1_ps(s), v);
            // Match contains() at touching planes, including the order of rounding.
            let xy = _mm256_add_ps(mul(a, x), mul(b, y));
            let distance = _mm256_add_ps(_mm256_add_ps(xy, mul(c, z)), _mm256_set1_ps(d));
            let reach = mul(a.abs() + b.abs() + c.abs(), half_size);
            let inside =
                _mm256_cmp_ps::<_CMP_GE_OQ>(_mm256_add_ps(distance, reach), _mm256_setzero_ps());
            valid = _mm256_and_ps(valid, inside);
        }
        emit(index * 8, _mm256_movemask_ps(valid) as u32);
    }
    blocks.len() * 8
}
