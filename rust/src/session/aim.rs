//! Where in a terminal cell a click lands.
//!
//! Neovim says which cell was clicked, not where in it. Zoomed in, a cell is
//! taller than many buttons, which its centre may then miss. So when a click
//! changes nothing on the screen, the next one on that cell tries another part.

use std::time::Duration;

use tokio::time::Instant;

/// Distance from the centre in cells, for one click after another.
const OFFSETS: [f64; 3] = [0.0, 1.0 / 3.0, -1.0 / 3.0];
/// Clicks closer together are a double tap, which must stay in one place.
const DOUBLE_TAP: Duration = Duration::from_millis(300);
/// Later clicks start over at the centre.
const MEMORY: Duration = Duration::from_secs(4);

#[derive(Default)]
pub struct Aim {
    /// The last click, while it seems to have missed.
    missed: Option<Click>,
}

struct Click {
    cell: (f64, f64),
    at: Instant,
    attempt: usize,
}

impl Aim {
    /// Vertical offset, in cells, for a click on `cell`.
    pub fn click(&mut self, cell: (f64, f64), now: Instant) -> f64 {
        let attempt = match &self.missed {
            Some(last) if last.cell == cell => match now - last.at {
                t if t < DOUBLE_TAP => last.attempt,
                t if t < MEMORY => (last.attempt + 1) % OFFSETS.len(),
                _ => 0,
            },
            _ => 0,
        };
        self.missed = Some(Click { cell, at: now, attempt });
        OFFSETS[attempt]
    }

    /// The last click did something, or was not a click after all.
    pub fn reset(&mut self) {
        self.missed = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: (f64, f64) = (0.5, 0.1);

    fn clicks(aim: &mut Aim, start: Instant, millis: &[u64]) -> Vec<f64> {
        millis.iter().map(|&ms| aim.click(CELL, start + Duration::from_millis(ms))).collect()
    }

    #[test]
    fn missed_clicks_try_the_rest_of_the_cell() {
        let got = clicks(&mut Aim::default(), Instant::now(), &[0, 500, 1000, 1500]);
        assert_eq!(got, [0.0, 1.0 / 3.0, -1.0 / 3.0, 0.0]);
    }

    #[test]
    fn double_taps_and_late_clicks_stay_at_the_centre() {
        assert_eq!(clicks(&mut Aim::default(), Instant::now(), &[0, 150, 4200]), [0.0; 3]);
    }

    #[test]
    fn a_change_or_another_cell_starts_over() {
        let (mut aim, now) = (Aim::default(), Instant::now());
        aim.click(CELL, now);
        aim.reset();
        assert_eq!(aim.click(CELL, now + Duration::from_secs(1)), 0.0);
        assert_eq!(aim.click((0.5, 0.2), now + Duration::from_secs(2)), 0.0);
    }
}
