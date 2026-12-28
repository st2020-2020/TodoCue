//! The mark in the tray. macOS: the ring with its gap and the dot, as in the original status item
//! (`StatusItemController.cueImage`, an 18-point canvas), drawn here in black as a template image.
//! Elsewhere: the app's own mark, drawn for each small size, so it is
//! never scaled and reads on light and dark taskbars.

const CANVAS: f64 = 18.0;
const RING_CENTER: (f64, f64) = (8.0, 9.0);
const RING_RADIUS: f64 = 6.0;
const RING_WIDTH: f64 = 1.7;
const GAP_HALF_ANGLE_DEGREES: f64 = 38.0;
const DOT_CENTER: (f64, f64) = (14.7, 9.0);
const DOT_RADIUS: f64 = 1.7;

pub const TEMPLATE_BLACK: [u8; 3] = [0, 0, 0];

fn coverage(x: f64, y: f64) -> f64 {
    let (dx, dy) = (x - RING_CENTER.0, y - RING_CENTER.1);
    let distance = (dx * dx + dy * dy).sqrt();
    // Image y grows downward; the original arc is measured with y up.
    let angle = (-dy).atan2(dx).to_degrees().abs();
    let ring = if angle >= GAP_HALF_ANGLE_DEGREES {
        (distance - RING_RADIUS).abs() - RING_WIDTH / 2.0
    } else {
        // Inside the gap the nearest ring material is a round cap at either end.
        let end = GAP_HALF_ANGLE_DEGREES.to_radians();
        let cap = |sign: f64| {
            let (ex, ey) = (RING_CENTER.0 + RING_RADIUS * end.cos(), RING_CENTER.1 + sign * RING_RADIUS * end.sin());
            ((x - ex).powi(2) + (y - ey).powi(2)).sqrt() - RING_WIDTH / 2.0
        };
        cap(1.0).min(cap(-1.0))
    };
    let dot = ((x - DOT_CENTER.0).powi(2) + (y - DOT_CENTER.1).powi(2)).sqrt() - DOT_RADIUS;
    ring.min(dot)
}

/// Straight (non-premultiplied) RGBA, `size` × `size`, antialiased by signed distance.
pub fn mark_rgba(size: u32, color: [u8; 3]) -> Vec<u8> {
    let scale = size as f64 / CANVAS;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for row in 0..size {
        for column in 0..size {
            let x = (column as f64 + 0.5) / scale;
            let y = (row as f64 + 0.5) / scale;
            let alpha = (0.5 - coverage(x, y) * scale).clamp(0.0, 1.0);
            pixels.extend_from_slice(&[color[0], color[1], color[2], (alpha * 255.0).round() as u8]);
        }
    }
    pixels
}

const TILES: [(u32, &[u8]); 5] = [
    (16, include_bytes!("../icons/tray-16.rgba")),
    (20, include_bytes!("../icons/tray-20.rgba")),
    (24, include_bytes!("../icons/tray-24.rgba")),
    (32, include_bytes!("../icons/tray-32.rgba")),
    (48, include_bytes!("../icons/tray-48.rgba")),
];

/// The app's mark for a tray that shows `size` pixels: that size, or the next one up.
pub fn tile(size: u32) -> (u32, &'static [u8]) {
    TILES.into_iter().find(|(drawn, _)| *drawn >= size).unwrap_or(TILES[TILES.len() - 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(pixels: &[u8], size: u32, x: f64, y: f64) -> u8 {
        let scale = size as f64 / CANVAS;
        let (column, row) = ((x * scale) as u32, (y * scale) as u32);
        pixels[((row * size + column) * 4 + 3) as usize]
    }

    #[test]
    fn draws_the_ring_the_dot_and_leaves_the_gap_and_corners_clear() {
        let size = 36;
        let pixels = mark_rgba(size, TEMPLATE_BLACK);
        assert_eq!(pixels.len(), (size * size * 4) as usize);
        // Left of the ring, and the dot in the gap.
        assert!(alpha(&pixels, size, 2.0, 9.0) > 200);
        assert!(alpha(&pixels, size, 14.7, 9.0) > 200);
        // The ring is open to the right of its centre, apart from the dot.
        assert_eq!(alpha(&pixels, size, 13.64, 6.95), 0);
        // Ring centre and canvas corners are clear.
        assert_eq!(alpha(&pixels, size, 8.0, 9.0), 0);
        assert_eq!(alpha(&pixels, size, 0.2, 0.2), 0);
        assert_eq!(alpha(&pixels, size, 17.8, 17.8), 0);
    }

    #[test]
    fn colour_is_constant_so_it_works_as_a_template() {
        let pixels = mark_rgba(22, [0xF2, 0x6A, 0x2E]);
        assert!(pixels.chunks(4).all(|p| p[..3] == [0xF2, 0x6A, 0x2E]));
        let template = mark_rgba(22, TEMPLATE_BLACK);
        assert!(template.chunks(4).all(|p| p[..3] == [0, 0, 0]));
    }

    #[test]
    fn the_tile_fits_the_tray_and_shows_the_tick_and_the_cue() {
        for (wanted, drawn) in [(16, 16), (18, 20), (20, 20), (24, 24), (28, 32), (32, 32), (40, 48), (64, 48)] {
            assert_eq!(tile(wanted).0, drawn);
        }
        for (size, pixels) in TILES {
            assert_eq!(pixels.len(), (size * size * 4) as usize);
            assert!(pixels.chunks(4).any(|p| p[3] == 255 && p[0] > 230 && (150..210).contains(&p[1]) && p[2] < 110), "{size}: cue");
            assert!(pixels.chunks(4).any(|p| p[3] == 255 && p[..3].iter().all(|c| *c > 230)), "{size}: tick");
        }
    }

    #[test]
    fn it_is_symmetric_top_to_bottom() {
        let size = 36;
        let pixels = mark_rgba(size, TEMPLATE_BLACK);
        for row in 0..size / 2 {
            for column in 0..size {
                let a = pixels[((row * size + column) * 4 + 3) as usize] as i16;
                let b = pixels[(((size - 1 - row) * size + column) * 4 + 3) as usize] as i16;
                assert!((a - b).abs() <= 1, "row {row} column {column}");
            }
        }
    }
}
