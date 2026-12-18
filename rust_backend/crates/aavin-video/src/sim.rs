use std::time::{Duration, Instant};

use aavin_core::BgrImage;

/// Deterministic synthetic conveyor frame generator for hardware-free startup & testing.
pub struct SimulationSource {
    width: usize,
    height: usize,
    frame_id: u64,
    next_emit: Instant,
    interval: Duration,
}

impl SimulationSource {
    pub fn new(width: usize, height: usize, fps: f64) -> Self {
        Self {
            width,
            height,
            frame_id: 0,
            next_emit: Instant::now(),
            interval: Duration::from_secs_f64(1.0 / fps.max(1.0)),
        }
    }

    pub fn next_frame(&mut self) -> (BgrImage, u64) {
        let now = Instant::now();
        if self.next_emit > now {
            std::thread::sleep(self.next_emit - now);
        }
        self.next_emit = Instant::now().max(self.next_emit + self.interval);

        let mut img = BgrImage::new(self.width, self.height, 28);
        // Dark conveyor belt strip with moving tick bars
        let y0 = self.height / 5;
        let y1 = self.height * 4 / 5;
        let offset = (self.frame_id as usize * 8) % 80;
        for y in y0..y1 {
            let row = y * self.width * 3;
            for x in 0..self.width {
                let stripe = ((x + offset) % 80) < 4;
                let v = if stripe { 56u8 } else { 40u8 };
                let idx = row + x * 3;
                img.data[idx] = v + 8;
                img.data[idx + 1] = v + 2;
                img.data[idx + 2] = v;
            }
        }
        self.frame_id += 1;
        (img, self.frame_id)
    }
}
