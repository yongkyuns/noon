use super::create_buffer_with_data;
use bytemuck::{Pod, Zeroable};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(super) struct LightUniform {
    pub(super) position_enabled: [f32; 4],
    pub(super) color_intensity: [f32; 4],
}
// A compact uniform array also works on the WebGL2 backend. Entries are
// ordered by scene row; a zero enabled flag terminates the active prefix.
pub(super) const MAX_POINT_LIGHTS: usize = 8;
type LightBlock = [LightUniform; MAX_POINT_LIGHTS];

#[derive(Debug)]
pub(super) struct LightBuffer {
    pub(super) buffer: wgpu::Buffer,
    sent: LightBlock,
}

impl LightBuffer {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let sent = LightBlock::default();
        let buffer = create_buffer_with_data(
            device,
            queue,
            Some("Noon retained scene lights"),
            bytemuck::bytes_of(&sent),
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        Self { buffer, sent }
    }

    pub(super) fn upload(
        &mut self,
        queue: &wgpu::Queue,
        lights: impl Iterator<Item = LightUniform>,
    ) -> usize {
        let mut next = LightBlock::default();
        for (slot, light) in next.iter_mut().zip(lights) {
            *slot = light;
        }
        let mut changed = next
            .iter()
            .zip(&self.sent)
            .enumerate()
            .filter_map(|(i, (a, b))| (a != b).then_some(i));
        let Some(first) = changed.next() else {
            return 0;
        };
        let last = changed.next_back().unwrap_or(first);
        let bytes = bytemuck::cast_slice(&next[first..=last]);
        queue.write_buffer(
            &self.buffer,
            (first * size_of::<LightUniform>()) as u64,
            bytes,
        );
        self.sent = next;
        bytes.len()
    }
}
