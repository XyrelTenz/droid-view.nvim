//! Pure geometry: how the device image sits inside the Neovim window, and how
//! window coordinates map back to device pixels. No I/O, so it is unit-tested.

/// Size of one terminal cell in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rotation {
    #[default]
    Portrait,
    Landscape,
    ReversePortrait,
    ReverseLandscape,
}

impl Rotation {
    pub fn from_proto(value: i32) -> Self {
        match value {
            1 => Self::Landscape,
            2 => Self::ReversePortrait,
            3 => Self::ReverseLandscape,
            _ => Self::Portrait,
        }
    }

    /// Map a point on the upright image (0..1) to the panel's natural
    /// orientation (0..1), which is what touch injection expects.
    pub fn to_panel(self, (u, v): (f64, f64)) -> (f64, f64) {
        match self {
            Self::Portrait => (u, v),
            Self::Landscape => (1.0 - v, u),
            Self::ReversePortrait => (1.0 - u, 1.0 - v),
            Self::ReverseLandscape => (v, 1.0 - u),
        }
    }
}

/// Placement of the image grid, in cells, inside the window's text area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub win_cols: u32,
    pub win_rows: u32,
    pub cols: u32,
    pub rows: u32,
    pub col: u32,
    pub row: u32,
    /// Image rectangle in window pixels. The terminal fits the image into the
    /// cell grid and centres it, so this can be up to a cell smaller.
    rect: (f64, f64, f64, f64),
    cell: Cell,
}

impl Layout {
    /// Fit an `iw`x`ih` image into a window, keeping its aspect ratio.
    pub fn fit(win_cols: u32, win_rows: u32, cell: Cell, iw: u32, ih: u32) -> Option<Self> {
        if win_cols == 0 || win_rows == 0 || iw == 0 || ih == 0 {
            return None;
        }
        let (box_w, box_h) = (win_cols as f64 * cell.w, win_rows as f64 * cell.h);
        let scale = (box_w / iw as f64).min(box_h / ih as f64);
        let (w, h) = (iw as f64 * scale, ih as f64 * scale);
        // Tolerate sub-pixel excess so 40.001 cells does not become 41.
        let cells = |px: f64, cell: f64, max: u32| {
            (((px - 0.5) / cell).ceil().max(1.0) as u32).min(max)
        };
        let (cols, rows) = (cells(w, cell.w, win_cols), cells(h, cell.h, win_rows));
        let (col, row) = ((win_cols - cols) / 2, (win_rows - rows) / 2);
        let x = col as f64 * cell.w + (cols as f64 * cell.w - w) / 2.0;
        let y = row as f64 * cell.h + (rows as f64 * cell.h - h) / 2.0;
        Some(Self { win_cols, win_rows, cols, rows, col, row, rect: (x, y, w, h), cell })
    }

    /// Map window-normalised coordinates to image-normalised ones. Points
    /// outside the image give `None`, or stick to its edge when `clamp` is set
    /// (used while dragging, so a swipe may leave the image).
    pub fn to_image(self, nx: f64, ny: f64, clamp: bool) -> Option<(f64, f64)> {
        if !nx.is_finite() || !ny.is_finite() {
            return None;
        }
        let (x, y, w, h) = self.rect;
        let u = (nx * self.win_cols as f64 * self.cell.w - x) / w;
        let v = (ny * self.win_rows as f64 * self.cell.h - y) / h;
        let inside = (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v);
        (inside || clamp).then(|| (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)))
    }
}

/// Convert a panel-normalised point to a pixel index on the device.
pub fn to_pixel((u, v): (f64, f64), (w, h): (u32, u32)) -> (i32, i32) {
    let px = |t: f64, n: u32| ((t * n as f64) as i64).clamp(0, n.max(1) as i64 - 1) as i32;
    (px(u, w), px(v, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: Cell = Cell { w: 10.0, h: 20.0 };

    #[test]
    fn portrait_is_height_limited_and_centred() {
        // 1000x800 px window, 720x1280 image -> 450x800 px -> 45x40 cells.
        let l = Layout::fit(100, 40, CELL, 720, 1280).unwrap();
        assert_eq!((l.cols, l.rows, l.col, l.row), (45, 40, 27, 0));
    }

    #[test]
    fn landscape_is_width_limited_and_centred() {
        let l = Layout::fit(40, 40, CELL, 1280, 720).unwrap();
        assert_eq!((l.cols, l.rows, l.col, l.row), (40, 12, 0, 14));
    }

    #[test]
    fn exact_fit_does_not_spill_into_an_extra_cell() {
        let l = Layout::fit(45, 40, CELL, 449, 800).unwrap();
        assert_eq!((l.cols, l.rows), (45, 40));
    }

    #[test]
    fn empty_inputs_have_no_layout() {
        assert!(Layout::fit(0, 10, CELL, 1, 1).is_none());
        assert!(Layout::fit(10, 10, CELL, 0, 0).is_none());
    }

    #[test]
    fn window_centre_is_image_centre() {
        let l = Layout::fit(45, 41, CELL, 720, 1280).unwrap();
        let (u, v) = l.to_image(0.5, 0.5, false).unwrap();
        assert!((u - 0.5).abs() < 1e-9 && (v - 0.5).abs() < 0.02, "{u} {v}");
    }

    #[test]
    fn letterbox_is_rejected_unless_clamped() {
        let l = Layout::fit(100, 40, CELL, 720, 1280).unwrap();
        assert_eq!(l.to_image(0.0, 0.5, false), None);
        assert_eq!(l.to_image(0.0, 0.5, true), Some((0.0, 0.5)));
        assert_eq!(l.to_image(f64::NAN, 0.5, true), None);
    }

    #[test]
    fn rotations_are_consistent() {
        let p = (0.25, 0.1);
        assert_eq!(Rotation::Portrait.to_panel(p), p);
        assert_eq!(Rotation::ReversePortrait.to_panel(p), (0.75, 0.9));
        let (a, b) = (Rotation::Landscape.to_panel(p), Rotation::ReverseLandscape.to_panel(p));
        assert!((a.0 + b.0 - 1.0).abs() < 1e-9 && (a.1 + b.1 - 1.0).abs() < 1e-9);
    }

    #[test]
    fn pixels_stay_on_the_panel() {
        assert_eq!(to_pixel((1.0, 1.0), (720, 1280)), (719, 1279));
        assert_eq!(to_pixel((0.0, 0.5), (720, 1280)), (0, 640));
    }
}
