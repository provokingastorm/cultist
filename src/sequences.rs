//! Sequences on the single timeline: each one is a start marker and an end marker.
//!
//! Rules (see MECHANICS.md):
//! * a sequence's end must be after its start, by at least one frame;
//! * sequences never overlap (they may touch: one's end can equal the next one's start);
//! * everything stays inside the video, 0 ..= duration.

#[derive(Clone, Debug, PartialEq)]
pub struct Sequence {
    pub id: u64,
    pub start: f64,
    pub end: f64,
    /// Exported when Export is pressed.
    pub enabled: bool,
}

impl Sequence {
    pub fn len(&self) -> f64 {
        self.end - self.start
    }
}

#[derive(Default)]
pub struct Sequences {
    items: Vec<Sequence>,
    next_id: u64,
}

/// Largest number of sequences (the original caps markers at 100000).
pub const MAX_SEQUENCES: usize = 100_000;

impl Sequences {
    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Sorted by start time.
    pub fn items(&self) -> &[Sequence] {
        &self.items
    }

    pub fn get(&self, id: u64) -> Option<&Sequence> {
        self.items.iter().find(|s| s.id == id)
    }

    pub fn set_enabled(&mut self, id: u64, enabled: bool) {
        if let Some(s) = self.items.iter_mut().find(|s| s.id == id) {
            s.enabled = enabled;
        }
    }

    /// The sequence that covers time `t` (start inclusive, end exclusive).
    pub fn at(&self, t: f64) -> Option<&Sequence> {
        self.items.iter().find(|s| t >= s.start && t < s.end)
    }

    /// Number shown to the person (1-based, in timeline order).
    pub fn number_of(&self, id: u64) -> Option<usize> {
        self.items.iter().position(|s| s.id == id).map(|i| i + 1)
    }

    /// The free stretch of timeline around `t`, ignoring sequence `except`.
    /// `None` when `t` is inside another sequence.
    pub fn free_gap(&self, t: f64, duration: f64, except: Option<u64>) -> Option<(f64, f64)> {
        let mut lo = 0.0f64;
        let mut hi = duration;
        for s in self.items.iter().filter(|s| Some(s.id) != except) {
            if t > s.start && t < s.end {
                return None;
            }
            if s.end <= t {
                lo = lo.max(s.end);
            } else if s.start >= t {
                hi = hi.min(s.start);
            }
        }
        // `t` exactly on a boundary: pick the side that is free.
        if hi < lo {
            return None;
        }
        Some((lo, hi))
    }

    /// Whether `start..end` would overlap a sequence other than `except`.
    pub fn overlaps(&self, start: f64, end: f64, except: Option<u64>) -> bool {
        self.items
            .iter()
            .filter(|s| Some(s.id) != except)
            .any(|s| start < s.end && s.start < end)
    }

    /// Add a sequence. The two marker times may come in either order.
    pub fn add(&mut self, a: f64, b: f64, min_len: f64, duration: f64) -> Result<u64, String> {
        let start = a.min(b).clamp(0.0, duration);
        let end = a.max(b).clamp(0.0, duration);
        if end - start < min_len - 1e-9 {
            return Err("A sequence needs its end marker after its start marker.".into());
        }
        if self.overlaps(start, end, None) {
            return Err("Sequences can't overlap. Move or shorten the other one first.".into());
        }
        if self.items.len() >= MAX_SEQUENCES {
            return Err(format!("Too many sequences (maximum {MAX_SEQUENCES})."));
        }
        let id = self.next_id;
        self.next_id += 1;
        self.items.push(Sequence { id, start, end, enabled: true });
        self.sort();
        Ok(id)
    }

    pub fn remove(&mut self, id: u64) {
        self.items.retain(|s| s.id != id);
    }

    /// Move the start marker, kept between the previous sequence and one frame before the end.
    pub fn set_start(&mut self, id: u64, t: f64, min_len: f64, duration: f64) {
        let Some(s) = self.get(id).cloned() else { return };
        let lo = self.limit_before(&s);
        let new = t.clamp(lo, (s.end - min_len).max(lo));
        self.update(id, new, s.end, duration);
    }

    /// Move the end marker, kept between one frame after the start and the next sequence.
    pub fn set_end(&mut self, id: u64, t: f64, min_len: f64, duration: f64) {
        let Some(s) = self.get(id).cloned() else { return };
        let hi = self.limit_after(&s, duration);
        let new = t.clamp((s.start + min_len).min(hi), hi);
        self.update(id, s.start, new, duration);
    }

    /// Slide a whole sequence so it starts at `new_start`, stopping at its neighbours.
    pub fn move_to(&mut self, id: u64, new_start: f64, duration: f64) {
        let Some(s) = self.get(id).cloned() else { return };
        let len = s.len();
        let lo = self.limit_before(&s);
        let hi = self.limit_after(&s, duration);
        let start = new_start.clamp(lo, (hi - len).max(lo));
        self.update(id, start, start + len, duration);
    }

    fn limit_before(&self, s: &Sequence) -> f64 {
        self.items
            .iter()
            .filter(|o| o.id != s.id && o.end <= s.start + 1e-9)
            .map(|o| o.end)
            .fold(0.0, f64::max)
    }

    fn limit_after(&self, s: &Sequence, duration: f64) -> f64 {
        self.items
            .iter()
            .filter(|o| o.id != s.id && o.start >= s.end - 1e-9)
            .map(|o| o.start)
            .fold(duration, f64::min)
    }

    fn update(&mut self, id: u64, start: f64, end: f64, duration: f64) {
        let start = start.clamp(0.0, duration);
        let end = end.clamp(0.0, duration);
        if self.overlaps(start, end, Some(id)) || end <= start {
            return;
        }
        if let Some(s) = self.items.iter_mut().find(|s| s.id == id) {
            s.start = start;
            s.end = end;
        }
        self.sort();
    }

    fn sort(&mut self) {
        self.items.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const F: f64 = 1.0 / 30.0;

    #[test]
    fn refuses_overlap_allows_touching() {
        let mut s = Sequences::default();
        s.add(1.0, 3.0, F, 10.0).unwrap();
        assert!(s.add(2.0, 4.0, F, 10.0).is_err());
        assert!(s.add(0.5, 1.5, F, 10.0).is_err());
        assert!(s.add(0.0, 10.0, F, 10.0).is_err());
        s.add(3.0, 5.0, F, 10.0).unwrap();
        s.add(1.0, 0.0, F, 10.0).unwrap();
        assert_eq!(s.items().len(), 3);
    }

    #[test]
    fn editing_stops_at_neighbours() {
        let mut s = Sequences::default();
        let a = s.add(1.0, 3.0, F, 10.0).unwrap();
        let b = s.add(5.0, 6.0, F, 10.0).unwrap();
        s.set_end(a, 8.0, F, 10.0);
        assert_eq!(s.get(a).unwrap().end, 5.0);
        s.set_start(b, 0.0, F, 10.0);
        assert_eq!(s.get(b).unwrap().start, 5.0);
        s.move_to(b, 9.5, 10.0);
        assert_eq!(s.get(b).unwrap().start, 9.0);
        s.set_start(a, 2.99, F, 10.0);
        assert!(s.get(a).unwrap().len() >= F - 1e-9);
    }

    #[test]
    fn free_gap_finds_space() {
        let mut s = Sequences::default();
        s.add(2.0, 4.0, F, 10.0).unwrap();
        assert_eq!(s.free_gap(1.0, 10.0, None), Some((0.0, 2.0)));
        assert_eq!(s.free_gap(3.0, 10.0, None), None);
        assert_eq!(s.free_gap(6.0, 10.0, None), Some((4.0, 10.0)));
    }
}
