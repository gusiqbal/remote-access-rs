use std::collections::VecDeque;
use std::time::Instant;

/// Sliding-window stats tracker.
pub struct StatsTracker {
    window: std::time::Duration,
    frame_times: VecDeque<Instant>,
    latencies_us: VecDeque<(Instant, u64)>,
    bytes_sent: VecDeque<(Instant, u64)>,
    packets_lost: u64,
    packets_total: u64,
}

impl StatsTracker {
    pub fn new(window_secs: u64) -> Self {
        Self {
            window: std::time::Duration::from_secs(window_secs),
            frame_times: VecDeque::new(),
            latencies_us: VecDeque::new(),
            bytes_sent: VecDeque::new(),
            packets_lost: 0,
            packets_total: 0,
        }
    }

    pub fn record_frame(&mut self) {
        let now = Instant::now();
        self.frame_times.push_back(now);
        self.prune_frames(now);
    }

    pub fn record_latency_us(&mut self, us: u64) {
        let now = Instant::now();
        self.latencies_us.push_back((now, us));
        self.prune_latencies(now);
    }

    pub fn record_bytes(&mut self, n: u64) {
        let now = Instant::now();
        self.bytes_sent.push_back((now, n));
        self.prune_bytes(now);
    }

    pub fn record_packet(&mut self, lost: bool) {
        self.packets_total += 1;
        if lost {
            self.packets_lost += 1;
        }
    }

    pub fn fps(&self) -> f64 {
        if self.frame_times.len() < 2 {
            return 0.0;
        }
        let first = *self.frame_times.front().unwrap();
        let last = *self.frame_times.back().unwrap();
        let elapsed = last.duration_since(first).as_secs_f64();
        if elapsed < 0.001 {
            return 0.0;
        }
        (self.frame_times.len() - 1) as f64 / elapsed
    }

    pub fn avg_latency_ms(&self) -> f64 {
        if self.latencies_us.is_empty() {
            return 0.0;
        }
        let sum: u64 = self.latencies_us.iter().map(|(_, v)| v).sum();
        (sum as f64 / self.latencies_us.len() as f64) / 1000.0
    }

    pub fn bitrate_kbps(&self) -> u32 {
        if self.bytes_sent.len() < 2 {
            return 0;
        }
        let first = self.bytes_sent.front().unwrap().0;
        let last = self.bytes_sent.back().unwrap().0;
        let elapsed = last.duration_since(first).as_secs_f64();
        if elapsed < 0.001 {
            return 0;
        }
        let total_bytes: u64 = self.bytes_sent.iter().map(|(_, b)| b).sum();
        ((total_bytes as f64 * 8.0) / (elapsed * 1000.0)) as u32
    }

    pub fn packet_loss_pct(&self) -> f64 {
        if self.packets_total == 0 {
            return 0.0;
        }
        (self.packets_lost as f64 / self.packets_total as f64) * 100.0
    }

    fn prune_frames(&mut self, now: Instant) {
        while let Some(&t) = self.frame_times.front() {
            if now.duration_since(t) > self.window {
                self.frame_times.pop_front();
            } else {
                break;
            }
        }
    }

    fn prune_latencies(&mut self, now: Instant) {
        while let Some(&(t, _)) = self.latencies_us.front() {
            if now.duration_since(t) > self.window {
                self.latencies_us.pop_front();
            } else {
                break;
            }
        }
    }

    fn prune_bytes(&mut self, now: Instant) {
        while let Some(&(t, _)) = self.bytes_sent.front() {
            if now.duration_since(t) > self.window {
                self.bytes_sent.pop_front();
            } else {
                break;
            }
        }
    }
}
