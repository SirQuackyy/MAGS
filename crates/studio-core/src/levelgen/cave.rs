//! Cellular-automata caves: random fill, smoothing with the 4/5 rule, keep the largest region.

use super::grid::{Grid, FLOOR, WALL};
use super::rng::Rng;
use super::Base;

const FILL: f32 = 0.45;
const ITERATIONS: usize = 5;
const MIN_FLOOR_RATIO: f32 = 0.25;

pub(super) fn generate(w: usize, h: usize, rng: &mut Rng) -> Result<Base, String> {
    if w < 12 || h < 12 {
        return Err("caves need at least 12×12".into());
    }
    let mut wall = vec![true; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            wall[y * w + x] = rng.chance(FILL);
        }
    }
    for _ in 0..ITERATIONS {
        let src = wall.clone();
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let mut n = 0;
                for dy in -1i64..=1 {
                    for dx in -1i64..=1 {
                        if (dx, dy) != (0, 0) && src[(y as i64 + dy) as usize * w + (x as i64 + dx) as usize] {
                            n += 1;
                        }
                    }
                }
                if n > 4 {
                    wall[y * w + x] = true;
                } else if n < 4 {
                    wall[y * w + x] = false;
                }
            }
        }
    }
    let mut grid = Grid::new(w, h, WALL);
    for (i, &is_wall) in wall.iter().enumerate() {
        if !is_wall {
            grid.cells[i] = FLOOR;
        }
    }
    let floor = grid.keep_largest_region();
    let interior = (w - 2) * (h - 2);
    if (floor as f32) < interior as f32 * MIN_FLOOR_RATIO {
        return Err(format!("cave region too small ({floor} of {interior} cells)"));
    }
    Ok(Base { grid, heights: None, ramps: vec![], rooms: vec![], corridors: vec![], room_levels: vec![] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_connected_region_with_solid_border() {
        let mut found = false;
        for seed in 0..10 {
            let Ok(b) = generate(40, 30, &mut Rng::new(seed)) else { continue };
            found = true;
            let g = &b.grid;
            for x in 0..40 {
                assert_eq!(g.get(x, 0), WALL);
                assert_eq!(g.get(x, 29), WALL);
            }
            let mut copy = g.clone();
            assert_eq!(copy.keep_largest_region(), g.count(|c| c == FLOOR), "already one region");
        }
        assert!(found, "some seed must produce a usable cave");
    }
}
