use nalgebra::{Matrix4, Matrix4x6, Matrix6, Vector4, Vector6};

/// Exact port of `web_dashboard/app.py:KalmanBoxTracker`.
/// 6-state constant-velocity Kalman filter `[cx, cy, w, h, vx, vy]`.
#[derive(Debug, Clone)]
pub struct KalmanBoxTracker {
    pub x: Vector6<f32>,
    f: Matrix6<f32>,
    h: Matrix4x6<f32>,
    p: Matrix6<f32>,
    q: Matrix6<f32>,
    r: Matrix4<f32>,
}

impl KalmanBoxTracker {
    #[inline]
    fn bbox_measurement(bbox: [i32; 4]) -> Vector4<f32> {
        let x1 = bbox[0] as f64;
        let y1 = bbox[1] as f64;
        let x2 = bbox[2] as f64;
        let y2 = bbox[3] as f64;
        let w = (x2 - x1).clamp(10.0, 1e6);
        let h = (y2 - y1).clamp(10.0, 1e6);
        let cx = (x1 + (x2 - x1) * 0.5).clamp(-1e6, 1e6);
        let cy = (y1 + (y2 - y1) * 0.5).clamp(-1e6, 1e6);
        Vector4::new(cx as f32, cy as f32, w as f32, h as f32)
    }

    pub fn new(bbox: [i32; 4]) -> Self {
        let z = Self::bbox_measurement(bbox);

        let mut f = Matrix6::identity();
        f[(0, 4)] = 1.0;
        f[(1, 5)] = 1.0;

        let mut hm = Matrix4x6::zeros();
        hm[(0, 0)] = 1.0;
        hm[(1, 1)] = 1.0;
        hm[(2, 2)] = 1.0;
        hm[(3, 3)] = 1.0;

        let p = Matrix6::from_diagonal(&Vector6::new(10.0, 10.0, 25.0, 25.0, 50.0, 50.0));
        let q = Matrix6::from_diagonal(&Vector6::new(1.0, 1.0, 2.0, 2.0, 0.5, 0.5));
        let r = Matrix4::from_diagonal(&Vector4::new(4.0, 4.0, 9.0, 9.0));

        Self {
            x: Vector6::new(z[0], z[1], z[2], z[3], 0.0, 0.0),
            f,
            h: hm,
            p,
            q,
            r,
        }
    }

    pub fn predict(&mut self) -> [i32; 4] {
        self.x = self.f * self.x;
        self.p = self.f * self.p * self.f.transpose() + self.q;
        if !self.x.iter().all(|v| v.is_finite()) || !self.p.iter().all(|v| v.is_finite()) {
            *self = Self::new([0, 0, 10, 10]);
        } else {
            self.x[2] = self.x[2].clamp(10.0, 1e6);
            self.x[3] = self.x[3].clamp(10.0, 1e6);
        }
        self.get_bbox()
    }

    pub fn update(&mut self, bbox: [i32; 4]) {
        let z = Self::bbox_measurement(bbox);
        let y = z - (self.h * self.x);
        let s = self.h * self.p * self.h.transpose() + self.r;
        if !s.iter().all(|v| v.is_finite()) {
            *self = Self::new(bbox);
            return;
        }
        let s_inv = s.try_inverse().unwrap_or_else(Matrix4::identity);
        let k = self.p * self.h.transpose() * s_inv;
        let next_x = self.x + k * y;
        let next_p = (Matrix6::identity() - k * self.h) * self.p;
        if next_x.iter().all(|v| v.is_finite()) && next_p.iter().all(|v| v.is_finite()) {
            self.x = next_x;
            self.p = next_p;
        } else {
            *self = Self::new(bbox);
        }
    }

    #[inline]
    pub fn get_bbox(&self) -> [i32; 4] {
        let cx = if self.x[0].is_finite() {
            self.x[0].clamp(-1e6, 1e6)
        } else {
            0.0
        };
        let cy = if self.x[1].is_finite() {
            self.x[1].clamp(-1e6, 1e6)
        } else {
            0.0
        };
        let w = if self.x[2].is_finite() {
            self.x[2].clamp(2.0, 1e6)
        } else {
            10.0
        };
        let h = if self.x[3].is_finite() {
            self.x[3].clamp(2.0, 1e6)
        } else {
            10.0
        };
        let x1 = (cx - w / 2.0) as i32;
        let y1 = (cy - h / 2.0) as i32;
        let x2 = ((cx + w / 2.0) as i32).max(x1.saturating_add(1));
        let y2 = ((cy + h / 2.0) as i32).max(y1.saturating_add(1));
        [x1, y1, x2, y2]
    }

    #[inline]
    pub fn center(&self) -> (f64, f64) {
        (self.x[0] as f64, self.x[1] as f64)
    }

    #[inline]
    pub fn velocity(&self) -> (f64, f64) {
        (self.x[4] as f64, self.x[5] as f64)
    }
}
