use std::{sync::mpsc, time::Duration};

use super::*;

impl Counted {
    pub(crate) fn check_commands(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source: &wgpu::Buffer,
    ) -> anyhow::Result<()> {
        let Some(compact) = &self.compact else {
            return Ok(());
        };
        let result = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Compacted command readback"),
            size: source.size() + compact.commands.size() + compact.counts.size(),
            usage: Usage::COPY_DST | Usage::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut offset = 0;
        for buf in [source, &compact.commands, &compact.counts] {
            encoder.copy_buffer_to_buffer(buf, 0, &result, offset, buf.size());
            offset += buf.size();
        }
        let submit = queue.submit([encoder.finish()]);
        let slice = result.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
        device.poll(wgpu::PollType::Wait {
            submission_index: Some(submit),
            timeout: Some(Duration::from_secs(5)),
        })?;
        rx.try_recv()??;
        let bytes = slice.get_mapped_range();
        let (input, rest) = bytes.split_at(source.size() as usize);
        let (output, counts) = rest.split_at(compact.commands.size() as usize);
        let input: &[[u32; 5]] = bytemuck::cast_slice(input);
        let output: &[[u32; 5]] = bytemuck::cast_slice(output);
        let counts: &[u32] = bytemuck::cast_slice(counts);
        assert_eq!(counts.len(), compact.jobs.len());
        for (i, &[first, end, slot, _]) in compact.jobs.iter().enumerate() {
            let expected: Vec<_> = input[first as usize..end as usize]
                .iter()
                .copied()
                .filter(|cmd| cmd[1] != 0)
                .collect();
            assert_eq!(
                counts[i] as usize,
                expected.len(),
                "run {i} ({first}..{end})"
            );
            assert_eq!(
                &output[slot as usize..slot as usize + expected.len()],
                expected,
                "commands for run {i}"
            );
        }
        Ok(())
    }
}
