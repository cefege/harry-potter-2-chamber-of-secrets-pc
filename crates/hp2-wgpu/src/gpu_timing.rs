//! Opt-in GPU command-span timing. No waits; split submissions are identified, not called GPU busy time.
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

const IDLE: u8 = 0;
const RECORDING: u8 = 1;
const WAITING: u8 = 2;
const READY: u8 = 3;
const FAILED: u8 = 4;

struct Slot {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    state: Arc<AtomicU8>,
    frame: u64,
    flushes: u32,
}

pub(super) struct Sample {
    slot: usize,
    state: Arc<AtomicU8>,
    pub(super) flushes: u32,
}
impl Drop for Sample {
    fn drop(&mut self) {
        // An abandoned frame never submits its encoder or starts a mapping.
        let _ = self
            .state
            .compare_exchange(RECORDING, IDLE, Ordering::AcqRel, Ordering::Acquire);
    }
}

pub(super) struct GpuTiming {
    slots: [Slot; 3],
    period_ns: f64,
    frame: u64,
    failed: bool,
}

impl GpuTiming {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self {
            slots: std::array::from_fn(|_| Slot {
                queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("hp2 GPU timing queries"),
                    ty: wgpu::QueryType::Timestamp,
                    count: 2,
                }),
                resolve: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("hp2 GPU timing resolve"),
                    size: 16,
                    usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                }),
                readback: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("hp2 GPU timing readback"),
                    size: 16,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                }),
                state: Arc::new(AtomicU8::new(IDLE)),
                frame: 0,
                flushes: 0,
            }),
            period_ns: f64::from(queue.get_timestamp_period()),
            frame: 0,
            failed: false,
        }
    }

    pub(super) fn begin(&mut self, device: &wgpu::Device) -> Option<Sample> {
        if self.failed {
            return None;
        }
        if let Err(error) = device.poll(wgpu::PollType::Poll) {
            eprintln!("<HP2_GPU> error=poll detail={error}");
            self.failed = true;
            return None;
        }
        for slot in &mut self.slots {
            match slot.state.load(Ordering::Acquire) {
                READY => {
                    let data = match slot.readback.slice(..).get_mapped_range() {
                        Ok(data) => data,
                        Err(error) => {
                            eprintln!("<HP2_GPU> error=mapped-range detail={error}");
                            slot.readback.unmap();
                            self.failed = true;
                            return None;
                        }
                    };
                    let values: &[u64] = bytemuck::cast_slice(&data);
                    if let Some(ticks) = values[1].checked_sub(values[0]) {
                        eprintln!(
                            "<HP2_GPU> frame={} span_ms={:.6} flushes={}",
                            slot.frame,
                            ticks as f64 * self.period_ns / 1_000_000.,
                            slot.flushes
                        );
                    } else {
                        eprintln!(
                            "<HP2_GPU> error=nonmonotonic-timestamps frame={}",
                            slot.frame
                        );
                        self.failed = true;
                    }
                    drop(data);
                    slot.readback.unmap();
                    slot.state.store(IDLE, Ordering::Release);
                }
                FAILED => {
                    eprintln!("<HP2_GPU> error=readback frame={}", slot.frame);
                    self.failed = true;
                }
                _ => {}
            }
        }
        let frame = self.frame;
        self.frame += 1;
        if self.failed || !frame.is_multiple_of(8) {
            return None;
        }
        let index = self
            .slots
            .iter()
            .position(|slot| slot.state.load(Ordering::Acquire) == IDLE)?;
        let slot = &mut self.slots[index];
        slot.frame = frame;
        slot.state.store(RECORDING, Ordering::Release);
        Some(Sample {
            slot: index,
            state: Arc::clone(&slot.state),
            flushes: 0,
        })
    }

    pub(super) fn start_writes(&self, sample: &Sample) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            query_set: &self.slots[sample.slot].queries,
            beginning_of_pass_write_index: Some(0),
            end_of_pass_write_index: None,
        }
    }

    pub(super) fn end_writes(&self, sample: &Sample) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            query_set: &self.slots[sample.slot].queries,
            beginning_of_pass_write_index: None,
            end_of_pass_write_index: Some(1),
        }
    }

    pub(super) fn finish(&self, encoder: &mut wgpu::CommandEncoder, sample: &Sample) {
        let slot = &self.slots[sample.slot];
        encoder.resolve_query_set(&slot.queries, 0..2, &slot.resolve, 0);
        encoder.copy_buffer_to_buffer(&slot.resolve, 0, &slot.readback, 0, 16);
    }

    pub(super) fn submitted(&mut self, sample: &Sample) {
        let slot = &mut self.slots[sample.slot];
        slot.flushes = sample.flushes;
        slot.state.store(WAITING, Ordering::Release);
        let state = Arc::clone(&slot.state);
        slot.readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                state.store(
                    if result.is_ok() { READY } else { FAILED },
                    Ordering::Release,
                );
            });
    }
}
