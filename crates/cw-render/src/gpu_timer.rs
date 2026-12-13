//! Per-frame CPU and GPU timing of [`Renderer::render`](crate::Renderer::render).
//!
//! The CPU part is a list of `Instant` laps. The GPU part writes timestamps between the passes
//! with `CommandEncoder::write_timestamp` when the device has `TIMESTAMP_QUERY` and
//! `TIMESTAMP_QUERY_INSIDE_ENCODERS` (see [`crate::optional_features`]); the results are read
//! back without blocking a few frames later, so [`RenderTimings::gpu`] lags the CPU numbers by
//! one to three frames. Without the features the GPU list stays empty.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Instant;

use eframe::wgpu;

/// Most timestamps written per frame.
const MAX_MARKS: u32 = 16;
/// Readback buffers in flight.
const RING: usize = 3;

const IDLE: u8 = 0;
const MAPPING: u8 = 1;
const MAPPED: u8 = 2;

/// Timings of the last rendered frame, in milliseconds, as `(section, ms)` in pass order.
#[derive(Clone, Debug, Default)]
pub struct RenderTimings {
    /// CPU time of the sections of [`Renderer::render`](crate::Renderer::render): gathering and
    /// sorting the instances, preparing the shadow casters, preparing the other passes, recording
    /// each pass and submitting.
    pub cpu: Vec<(&'static str, f32)>,
    /// CPU time of the whole [`Renderer::render`](crate::Renderer::render) call.
    pub cpu_total: f32,
    /// GPU time of each pass of a recent frame (empty without timestamp queries).
    pub gpu: Vec<(&'static str, f32)>,
    /// GPU time from the first to the last timestamp of that frame.
    pub gpu_total: f32,
}

impl RenderTimings {
    /// The CPU time of a section (0 when it did not run).
    pub fn cpu_ms(&self, name: &str) -> f32 {
        self.cpu
            .iter()
            .filter(|(n, _)| *n == name)
            .map(|(_, v)| v)
            .sum()
    }

    /// The GPU time of a pass (0 when it did not run or is not measured).
    pub fn gpu_ms(&self, name: &str) -> f32 {
        self.gpu
            .iter()
            .filter(|(n, _)| *n == name)
            .map(|(_, v)| v)
            .sum()
    }
}

/// CPU laps of one frame.
pub(crate) struct CpuLaps {
    start: Instant,
    last: Instant,
    laps: Vec<(&'static str, f32)>,
}

impl CpuLaps {
    pub(crate) fn start() -> Self {
        let now = Instant::now();
        Self {
            start: now,
            last: now,
            laps: Vec::with_capacity(12),
        }
    }

    /// End the section `name` (time since the previous lap).
    pub(crate) fn lap(&mut self, name: &'static str) {
        let now = Instant::now();
        self.laps
            .push((name, now.duration_since(self.last).as_secs_f32() * 1000.0));
        self.last = now;
    }

    /// A section that ran in parallel with the laps (on a worker thread), in milliseconds; not
    /// part of the lap sequence.
    pub(crate) fn parallel(&mut self, name: &'static str, ms: f32) {
        self.laps.push((name, ms));
    }

    pub(crate) fn finish(self) -> (Vec<(&'static str, f32)>, f32) {
        (self.laps, self.start.elapsed().as_secs_f32() * 1000.0)
    }
}

struct Slot {
    buf: wgpu::Buffer,
    state: Arc<AtomicU8>,
    labels: Vec<&'static str>,
}

/// GPU timestamps between the passes of a frame.
pub(crate) struct GpuTimer {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    ring: Vec<Slot>,
    period_ns: f32,
    labels: Vec<&'static str>,
    /// Ring slot written by the frame being recorded (mapped after the submit).
    recorded: Option<usize>,
    /// Pass timings of the most recent frame read back.
    pub(crate) last: Vec<(&'static str, f32)>,
    pub(crate) last_total: f32,
}

impl GpuTimer {
    /// A timer when the device supports timestamps inside encoders.
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        let need =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        if !device.features().contains(need) {
            return None;
        }
        let set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("cw frame timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: MAX_MARKS,
        });
        let size = (MAX_MARKS * wgpu::QUERY_SIZE) as u64;
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cw timestamp resolve"),
            size,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let ring = (0..RING)
            .map(|_| Slot {
                buf: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("cw timestamp readback"),
                    size,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                }),
                state: Arc::new(AtomicU8::new(IDLE)),
                labels: Vec::new(),
            })
            .collect();
        Some(Self {
            set,
            resolve,
            ring,
            period_ns: queue.get_timestamp_period(),
            labels: Vec::with_capacity(MAX_MARKS as usize),
            recorded: None,
            last: Vec::new(),
            last_total: 0.0,
        })
    }

    /// Start a frame: read finished results, forget the marks of the last frame.
    pub(crate) fn begin(&mut self) {
        self.labels.clear();
        self.recorded = None;
        for s in &mut self.ring {
            if s.state.load(Ordering::Acquire) != MAPPED {
                continue;
            }
            let mut ticks: Vec<u64> = Vec::with_capacity(s.labels.len());
            if let Ok(view) = s.buf.slice(..).get_mapped_range() {
                let all: &[u64] = bytemuck::cast_slice(&view);
                ticks.extend_from_slice(&all[..s.labels.len().min(all.len())]);
            }
            s.buf.unmap();
            s.state.store(IDLE, Ordering::Release);
            if ticks.len() >= 2 {
                let ms = |a: u64, b: u64| b.saturating_sub(a) as f32 * self.period_ns / 1.0e6;
                self.last = (1..ticks.len())
                    .map(|i| (s.labels[i], ms(ticks[i - 1], ticks[i])))
                    .collect();
                self.last_total = ms(ticks[0], ticks[ticks.len() - 1]);
            }
        }
    }

    /// Write a timestamp: the GPU time from the previous mark to this one is reported as `label`
    /// (the label of the first mark is not used).
    pub(crate) fn mark(&mut self, enc: &mut wgpu::CommandEncoder, label: &'static str) {
        if self.labels.len() as u32 >= MAX_MARKS {
            return;
        }
        enc.write_timestamp(&self.set, self.labels.len() as u32);
        self.labels.push(label);
    }

    /// Resolve the marks of this frame into a free readback buffer (skipped when all are busy).
    pub(crate) fn resolve(&mut self, enc: &mut wgpu::CommandEncoder) {
        let n = self.labels.len() as u32;
        if n < 2 {
            return;
        }
        let Some(i) = self
            .ring
            .iter()
            .position(|s| s.state.load(Ordering::Acquire) == IDLE)
        else {
            return;
        };
        enc.resolve_query_set(&self.set, 0..n, &self.resolve, 0);
        let size = (n * wgpu::QUERY_SIZE) as u64;
        enc.copy_buffer_to_buffer(&self.resolve, 0, &self.ring[i].buf, 0, size);
        self.ring[i].labels.clone_from(&self.labels);
        self.ring[i].state.store(MAPPING, Ordering::Release);
        self.recorded = Some(i);
    }

    /// After the submit: start mapping the buffer written by this frame.
    pub(crate) fn after_submit(&mut self, device: &wgpu::Device) {
        if let Some(i) = self.recorded.take() {
            let state = self.ring[i].state.clone();
            self.ring[i]
                .buf
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |r| {
                    state.store(if r.is_ok() { MAPPED } else { IDLE }, Ordering::Release);
                });
        }
        // deliver finished map callbacks without blocking
        let _ = device.poll(wgpu::PollType::Poll);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn laps_add_up() {
        let mut l = CpuLaps::start();
        l.lap("a");
        l.lap("b");
        let (laps, total) = l.finish();
        assert_eq!(laps.len(), 2);
        assert!(laps.iter().map(|x| x.1).sum::<f32>() <= total + 1e-3);
    }

    #[test]
    fn timings_lookup() {
        let t = RenderTimings {
            cpu: vec![("a", 1.0), ("b", 2.0), ("a", 0.5)],
            gpu: vec![("scene", 3.0)],
            ..Default::default()
        };
        assert_eq!(t.cpu_ms("a"), 1.5);
        assert_eq!(t.gpu_ms("scene"), 3.0);
        assert_eq!(t.gpu_ms("post"), 0.0);
    }
}
