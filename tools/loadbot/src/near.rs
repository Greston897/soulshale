//! The wait for the chunks near a bot (`near_chunk_ms`): from a chunk coming within
//! [`NEAR_LAG`] of the bot's chunk (a square) until it arrived, 0 for a chunk that was there
//! already. Not for the chunks around the first position (the join).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

/// Chunks around the bot that count, in each direction.
const NEAR_LAG: i32 = 6;

#[derive(Default)]
pub struct NearWait {
    center: Option<(i32, i32)>,
    wanted: HashMap<(i32, i32), Instant>,
}

impl NearWait {
    /// The bot is in chunk `center`: the chunks that came near start waiting.
    pub fn moved(
        &mut self,
        center: (i32, i32),
        loaded: &HashMap<(i32, i32), Instant>,
        out: &Mutex<Vec<f64>>,
    ) {
        let Some(old) = self.center.replace(center) else {
            return;
        };
        if old == center {
            return;
        }
        let near = |c: (i32, i32), p: (i32, i32)| {
            (p.0 - c.0).abs() <= NEAR_LAG && (p.1 - c.1).abs() <= NEAR_LAG
        };
        self.wanted.retain(|&p, _| near(center, p));
        let now = Instant::now();
        let mut there = 0;
        for dz in -NEAR_LAG..=NEAR_LAG {
            for dx in -NEAR_LAG..=NEAR_LAG {
                let p = (center.0 + dx, center.1 + dz);
                if near(old, p) {
                    continue;
                }
                if loaded.contains_key(&p) {
                    there += 1;
                } else {
                    self.wanted.entry(p).or_insert(now);
                }
            }
        }
        if let Ok(mut v) = out.lock() {
            v.extend(std::iter::repeat_n(0.0, there));
        }
    }

    /// Chunk `pos` arrived.
    pub fn arrived(&mut self, pos: (i32, i32), out: &Mutex<Vec<f64>>) {
        if let Some(since) = self.wanted.remove(&pos)
            && let Ok(mut v) = out.lock()
        {
            v.push(since.elapsed().as_secs_f64() * 1e3);
        }
    }
}
