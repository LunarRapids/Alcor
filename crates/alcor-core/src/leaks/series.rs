use std::collections::VecDeque;

use super::{MIN_SPAN_MS, RETAIN_MS};

#[derive(Default)]
pub(super) struct Series {
    origin: i64,
    points: VecDeque<Point>,
}

struct Point {
    ms: u32,
    count: u32,
}

impl Series {
    pub fn record(&mut self, now: i64, count: u32) {
        // Guard against clock rollbacks or massive forward jumps (> u32::MAX ms) that would
        // invert or truncate `ms` offsets and panic in downstream span/trend math.
        if let Some(last) = self.points.back() {
            let last_ts = self.origin.saturating_add(i64::from(last.ms));
            if now < last_ts || now.saturating_sub(last_ts) > RETAIN_MS {
                self.points.clear();
            }
        }
        let cutoff = now.saturating_sub(RETAIN_MS);
        while self
            .points
            .front()
            .is_some_and(|p| self.origin.saturating_add(i64::from(p.ms)) < cutoff)
        {
            self.points.pop_front();
        }
        let reserve = self.points.len() + 16;
        if self.points.capacity() > reserve * 2 {
            self.points.shrink_to(reserve);
        }
        if let Some(first) = self.points.front() {
            // Rebase long-lived series before their millisecond offsets overflow.
            if now.saturating_sub(self.origin) > i64::from(u32::MAX) - RETAIN_MS {
                let shift = first.ms;
                self.origin = self.origin.saturating_add(i64::from(shift));
                for p in &mut self.points {
                    p.ms = p.ms.saturating_sub(shift);
                }
            }
        } else {
            self.origin = now;
        }
        let delta = now.saturating_sub(self.origin);
        if delta < 0 || delta > i64::from(u32::MAX) {
            self.points.clear();
            self.origin = now;
        }
        let ms = now.saturating_sub(self.origin).clamp(0, i64::from(u32::MAX)) as u32;
        self.points.push_back(Point { ms, count });
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    #[cfg(test)]
    pub(super) fn point_bytes(&self) -> usize {
        self.points.capacity() * size_of::<Point>()
    }

    pub fn start(&self) -> i64 {
        self.origin + i64::from(self.points[0].ms)
    }

    pub fn span(&self) -> i64 {
        let Some(first) = self.points.front() else {
            return 0;
        };
        let Some(last) = self.points.back() else {
            return 0;
        };
        i64::from(last.ms.saturating_sub(first.ms))
    }

    pub fn growing(&self, required_rise: impl FnOnce(u32) -> u32) -> Option<u32> {
        self.growing_with_min_span(MIN_SPAN_MS, required_rise)
    }

    pub fn growing_with_min_span(
        &self,
        min_span_ms: i64,
        required_rise: impl FnOnce(u32) -> u32,
    ) -> Option<u32> {
        if self.points.is_empty() {
            return None;
        }
        let span = self.span();
        if span < min_span_ms {
            return None;
        }
        let first = &self.points[0];
        let span_u64 = span as u64;
        let boundary = |segment: u32| {
            self.points.partition_point(|p| {
                u64::from(p.ms.saturating_sub(first.ms)) * 5 < span_u64 * u64::from(segment)
            })
        };
        let floor = |start, end| self.points.range(start..end).map(|p| p.count).min();
        let mut start = boundary(1);
        let first_floor = floor(0, start)?;
        let minimum = required_rise(first_floor);
        // The latest count bounds the last floor. Small fluctuations need no further scan.
        if self.points.back()?.count.checked_sub(first_floor)? < minimum {
            return None;
        }
        let mut previous = first_floor;
        for segment in 2..=5 {
            let end = if segment == 5 {
                self.points.len()
            } else {
                boundary(segment)
            };
            let next = floor(start, end)?;
            if next < previous {
                return None;
            }
            previous = next;
            start = end;
        }
        let rise = previous - first_floor;
        if rise < minimum {
            return None;
        }

        // Use offsets on both axes to keep large absolute counts out of the fit.
        let (mut sx, mut sy, mut sxx, mut syy, mut sxy) = (0., 0., 0., 0., 0.);
        for p in &self.points {
            let x = f64::from(p.ms - first.ms);
            let y = f64::from(p.count) - f64::from(first.count);
            sx += x;
            sy += y;
            sxx += x * x;
            syy += y * y;
            sxy += x * y;
        }
        let n = self.points.len() as f64;
        let covariance = n * sxy - sx * sy;
        let variance_product = (n * sxx - sx * sx) * (n * syy - sy * sy);
        (covariance > 0.
            && variance_product > 0.
            && covariance * covariance >= 0.8 * variance_product)
            .then_some(rise)
    }

    pub fn trend(&self) -> Vec<u64> {
        let first = &self.points[0];
        let slots = self.points.len().min(48);
        if slots == 1 {
            return vec![u64::from(first.count)];
        }
        // Pick the nearest observation to each equally spaced time, including both ends.
        let mut index = 0;
        (0..slots)
            .map(|i| {
                let target = first.ms + (self.span() * i as i64 / (slots - 1) as i64) as u32;
                while let Some(next) = self.points.get(index + 1) {
                    if next.ms.abs_diff(target) >= self.points[index].ms.abs_diff(target) {
                        break;
                    }
                    index += 1;
                }
                u64::from(self.points[index].count)
            })
            .collect()
    }
}
