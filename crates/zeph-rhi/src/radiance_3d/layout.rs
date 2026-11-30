use std::collections::BTreeMap;

use anyhow::{Result, ensure};

use super::{
    DISTANCES, GRIDS, LEVELS, Plan, SCALE, SPACING, WORKLOAD_LIMIT, geometry::Receiver, materials,
};

const ABSENT: u32 = u32::MAX;
const BIN_WORDS: u32 = 9;
const RECEIVER_TAPS: u32 = 8;
const ANGULAR_TAPS: u32 = 4;
const RAY_BYTES: u64 = 32;
const PROBE_BYTES: u64 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Orientation {
    normal: [i16; 3],
    x_reference: bool,
}

type Cells = BTreeMap<[i32; 3], u32>;
type SiteSlots = [BTreeMap<Orientation, Cells>; LEVELS];

struct Sites {
    maps: SiteSlots,
    descriptors: Vec<u32>,
    dense: u32,
    packed: u32,
    max_donors: u32,
}

impl Orientation {
    fn of(receiver: &Receiver) -> Self {
        Self {
            normal: receiver.orientation,
            // Angular bins are local to the tangent frame chosen by the tracer.
            x_reference: receiver.normal[0].abs() < 0.9,
        }
    }
}

fn cell_at(receiver: &Receiver, spacing: f32) -> [i32; 3] {
    receiver
        .position
        .map(|coordinate| (coordinate / spacing).floor() as i32)
}

fn receiver_seed(receiver: &Receiver) -> [u32; 2] {
    let input = receiver.position.into_iter().chain(receiver.normal);
    let hash = input.fold(2_166_136_261_u32, |state, value| {
        (state ^ value.to_bits()).wrapping_mul(16_777_619)
    });
    [hash, hash.wrapping_mul(0x9e3779b9).rotate_left(11)]
        .map(|seed| ((seed >> 8) as f32 * (1.0 / 16_777_216.0)).to_bits())
}

fn weights(coordinate: f32) -> [(i32, f32); 2] {
    let floor = coordinate.floor();
    let upper = coordinate - floor;
    [(floor as i32, 1.0 - upper), (floor as i32 + 1, upper)]
}

fn build_sites(receivers: &[Receiver], rays_per_receiver: u32) -> Sites {
    let mut dense = 0;
    let mut packed = 0;
    let mut max_donors = 0;
    let mut descriptors = Vec::new();
    let maps = std::array::from_fn(|level| {
        let bins = GRIDS[level][0] * GRIDS[level][1];
        let mut orientations = BTreeMap::<_, Cells>::new();
        for receiver in receivers {
            let cells = orientations.entry(Orientation::of(receiver)).or_default();
            *cells.entry(cell_at(receiver, SPACING[level])).or_default() += 1;
        }
        // Keep the packet ordered by orientation and cell when replacing counts with slots.
        for slot in orientations.values_mut().flat_map(BTreeMap::values_mut) {
            max_donors = max_donors.max(*slot);
            // Each donor ray can occupy at most one bin at this cascade level.
            packed += bins.min(*slot * rays_per_receiver);
            *slot = (descriptors.len() / 2) as u32;
            descriptors.extend([dense, bins]);
            dense += bins;
        }
        orientations
    });
    Sites {
        maps,
        descriptors,
        dense,
        packed,
        max_donors,
    }
}

fn append_spatial_taps(packet: &mut Vec<u32>, receiver: &Receiver, maps: &SiteSlots) {
    let orientation = Orientation::of(receiver);
    for (map, spacing) in maps.iter().zip(SPACING) {
        let cells = &map[&orientation];
        let [xs, ys, zs] = receiver.position.map(|p| weights(p / spacing - 0.5));
        for (x, wx) in xs {
            for (y, wy) in ys {
                for (z, wz) in zs {
                    let id = cells.get(&[x, y, z]).copied().unwrap_or(ABSENT);
                    let weight = if id == ABSENT { 0.0 } else { wx * wy * wz };
                    packet.extend([id, weight.to_bits()]);
                }
            }
        }
    }
}

fn append_angles(packet: &mut Vec<u32>, count: u32) {
    let [columns, rows] = GRIDS[LEVELS - 1];
    for row in 0..rows {
        let cosine = (row as f32 + 0.5) / rows as f32;
        for column in 0..columns {
            let azimuth = (column as f32 + 0.5) / columns as f32;
            for [width, height] in GRIDS {
                let xs = weights(azimuth * width as f32 - 0.5);
                let ys = weights((cosine * height as f32 - 0.5).clamp(0.0, (height - 1) as f32));
                for (x, wx) in xs {
                    for (y, wy) in ys {
                        let ind =
                            (y as u32).min(height - 1) * width + x.rem_euclid(width as i32) as u32;
                        packet.extend([ind, (wx * wy).to_bits()]);
                    }
                }
            }
        }
    }
    for row in 0..rows {
        let cosine = (row as f32 + 0.5) / rows as f32;
        packet.extend(std::iter::repeat_n(
            (2.0 * cosine / count as f32).to_bits(),
            columns as usize,
        ));
    }
}

pub(super) fn build(
    receivers: &[Receiver],
    receiver_map: Vec<u32>,
    geometry: Vec<u32>,
    materials: Option<materials::Packet<'_>>,
    indexed_lookup: Vec<u32>,
    rays_per_receiver: u32,
    max_emission: f32,
) -> Result<Plan> {
    let counts = GRIDS.map(|[width, height]| width * height);
    let bases: [u32; LEVELS] = std::array::from_fn(|index| counts[..index].iter().sum());
    let entries = counts.iter().sum::<u32>();
    let directions = counts[LEVELS - 1];
    let bytes_per_receiver =
        u64::from(rays_per_receiver) * RAY_BYTES + (u64::from(entries) + 1) * PROBE_BYTES;
    let minimum_bytes = (receivers.len() as u64).saturating_mul(bytes_per_receiver);
    ensure!(
        minimum_bytes <= WORKLOAD_LIMIT,
        "3D radiance buffer budget exceeded for {} receivers: at least {minimum_bytes} bytes required, limit {WORKLOAD_LIMIT} bytes",
        receivers.len()
    );
    let num_receivers = receivers.len() as u32;
    let Sites {
        maps,
        descriptors,
        dense,
        packed,
        max_donors,
    } = build_sites(receivers, rays_per_receiver);
    let per_ray = (f64::from(max_emission) * f64::from(SCALE) * 1.000_001 + 1.0).ceil();
    ensure!(
        per_ray * f64::from(max_donors * rays_per_receiver) <= f64::from(u32::MAX),
        "3D radiance emission exceeds the interval accumulation range"
    );
    let sites = (descriptors.len() / 2) as u32;
    let rays = num_receivers * rays_per_receiver;
    let tallies = dense * 5;
    let spatial_entries = num_receivers * entries;
    let packet_taps = 16 + 2 * sites + BIN_WORDS * packed;
    let angles = packet_taps + num_receivers * LEVELS as u32 * RECEIVER_TAPS * 2;
    let cosine = angles + directions * LEVELS as u32 * ANGULAR_TAPS * 2;
    let packet_tail_len = cosine + directions - packet_taps;

    let donors = 24u32;
    let emitters = donors + 12 * num_receivers;
    let scene_sites = emitters + 16 * 3;
    let geometry_start = scene_sites + descriptors.len() as u32;
    let sizes = [
        (u64::from(geometry_start)
            + geometry.len() as u64
            + u64::from(materials.as_ref().map_or(0, materials::Packet::word_count)))
            * 4,
        u64::from(rays) * RAY_BYTES,
        u64::from(tallies) * 4,
        u64::from(cosine + directions) * 4,
        u64::from(spatial_entries) * PROBE_BYTES,
        u64::from(num_receivers) * PROBE_BYTES,
    ];
    let workload_bytes = sizes.into_iter().sum::<u64>()
        + receiver_map.len() as u64 * 20
        + indexed_lookup.len() as u64 * 4;
    ensure!(
        workload_bytes <= WORKLOAD_LIMIT,
        "3D radiance buffer budget exceeded for {num_receivers} receivers: {workload_bytes} bytes required, limit {WORKLOAD_LIMIT} bytes"
    );

    let mut scene = Vec::with_capacity(sizes[0] as usize / 4);
    scene.extend([
        num_receivers,
        rays_per_receiver,
        sites,
        dense,
        0,
        3,
        donors,
        emitters,
        emitters,
        scene_sites,
    ]);
    scene.extend(GRIDS.map(|grid| grid[0]));
    scene.extend(GRIDS.map(|grid| grid[1]));
    scene.extend(DISTANCES.map(f32::to_bits));
    scene.extend([geometry_start, SCALE]);
    for receiver in receivers {
        scene.extend(receiver.position.map(f32::to_bits));
        scene.extend(receiver.normal.map(f32::to_bits));
        scene.extend(receiver_seed(receiver));
        let orientation = Orientation::of(receiver);
        for (map, spacing) in maps.iter().zip(SPACING) {
            scene.push(map[&orientation][&cell_at(receiver, spacing)]);
        }
    }
    scene.resize(scene_sites as usize, 0);
    scene.extend(descriptors);
    scene.extend(&geometry);
    if let Some(materials) = materials {
        materials.append(&mut scene, &geometry);
    }
    debug_assert_eq!(scene.len() as u64 * 4, sizes[0]);

    let packet_header = [
        num_receivers,
        directions,
        entries,
        16,
        16 + 2 * sites,
        packet_taps,
        angles,
        cosine,
        bases[0],
        bases[1],
        bases[2],
        bases[3],
        counts[0],
        counts[1],
        counts[2],
        counts[3],
    ];
    let mut packet_tail = Vec::with_capacity(packet_tail_len as usize);
    for receiver in receivers {
        append_spatial_taps(&mut packet_tail, receiver, &maps);
    }
    append_angles(&mut packet_tail, directions);
    debug_assert_eq!(packet_tail.len(), packet_tail_len as usize);
    Ok(Plan {
        scene,
        packet_header,
        packet_tail,
        receiver_map,
        flat_vertex_count: 0,
        material_vertex_count: 0,
        indexed_lookup,
        sizes,
        receivers: num_receivers,
        rays,
        sites,
        dense_bins: dense,
        spatial_entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::radiance_3d::{Buffer, MAX_RAYS_PER_RECEIVER, MIN_RAYS_PER_RECEIVER};

    #[test]
    fn receiver_capacity_tracks_allocated_bytes_and_ray_count() -> Result<()> {
        let receivers: Vec<_> = (0..2_550)
            .map(|i| Receiver {
                position: [i as f32 * 2.0, 0.0, 0.0],
                normal: [0.0, 1.0, 0.0],
                orientation: [0, 8, 0],
            })
            .collect();
        let plan = |rays| build(&receivers, vec![], vec![], None, vec![], rays, 1.0);
        let low = plan(MIN_RAYS_PER_RECEIVER)?;
        let packed_bins = 2_550 * (8 + 32 + 64 + 64);
        let packet_start = low.packet_uploads()[1].0;
        assert_eq!(packet_start / 4, 16 + 2 * (4 * 2_550) + 9 * packed_bins);
        assert_eq!(low.buffer_size(Buffer::Lighting), 2_550 * PROBE_BYTES);
        assert!(low.sizes.into_iter().sum::<u64>() < WORKLOAD_LIMIT);
        let Err(error) = plan(MAX_RAYS_PER_RECEIVER) else {
            panic!("the dispersed high-ray workload must exceed the byte budget");
        };
        assert!(error.to_string().contains("for 2550 receivers:"));
        Ok(())
    }

    #[test]
    fn site_slots_follow_sorted_cells_and_levels() {
        let receiver = |x| Receiver {
            position: [x, 0.0, 0.0],
            normal: [0.0, 1.0, 0.0],
            orientation: [0, 8, 0],
        };
        let donors = [receiver(2.0), receiver(-2.0), receiver(-2.0)];
        let Sites {
            maps,
            descriptors,
            dense,
            packed,
            max_donors,
        } = build_sites(&donors, 64);
        assert_eq!(max_donors, 2);
        assert_eq!(packed, 8 * 2 + 32 * 2 + 2 * (64 + 128));
        let mut base = 0;
        for (level, map) in maps.iter().enumerate() {
            let capacity = GRIDS[level][0] * GRIDS[level][1];
            for (offset, donor) in [&donors[1], &donors[0]].into_iter().enumerate() {
                let slot = 2 * level + offset;
                assert_eq!(
                    map[&Orientation::of(donor)][&cell_at(donor, SPACING[level])],
                    slot as u32
                );
                assert_eq!(descriptors[2 * slot..2 * slot + 2], [base, capacity]);
                base += capacity;
            }
        }
        assert_eq!(dense, base);
    }

    #[test]
    fn angular_lookup_separates_different_tangent_reference_axes() {
        let receiver = |x: f32| {
            let component = ((1.0 - x * x) / 2.0).sqrt();
            Receiver {
                position: [0.0; 3],
                normal: [x, component, component],
                orientation: [7, 2, 2],
            }
        };
        let donors = [receiver(0.899), receiver(0.901)];
        let Sites {
            maps, max_donors, ..
        } = build_sites(&donors, 64);
        assert_eq!(max_donors, 1);
        for (level, map) in maps.iter().enumerate() {
            let ids = donors
                .each_ref()
                .map(|donor| map[&Orientation::of(donor)][&cell_at(donor, SPACING[level])]);
            assert_eq!(map.len(), 2);
            assert_ne!(ids[0], ids[1]);
        }
        for (i, donor) in donors.iter().enumerate() {
            let mut taps = Vec::new();
            append_spatial_taps(&mut taps, donor, &maps);
            for (level, map) in maps.iter().enumerate() {
                let allowed_id = map[&Orientation::of(&donors[i])][&[0; 3]];
                let active = taps[level * 16..(level + 1) * 16]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .filter(|tap| tap[1] != 0)
                    .collect::<Vec<_>>();
                assert_eq!(active.len(), 1);
                assert_eq!(active[0][0], allowed_id);
            }
        }
    }
}
