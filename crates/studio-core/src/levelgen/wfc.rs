//! Wave Function Collapse (overlapping model, N×N patterns with rotations/reflections) learned
//! from a tiny example grid. Output borders are constrained to walls. A contradiction restarts
//! the run with a derived seed, at most `max_attempts` times.

use super::grid::{Grid, WALL};
use super::rng::{derive, Rng};
use std::collections::BTreeMap;

/// Default example: rooms, 1-wide doorways and corridors. `#` wall, `.` floor.
pub const DUNGEON_EXAMPLE: &[&str] = &[
    "##############",
    "#....##......#",
    "#....##......#",
    "#............#",
    "#....##......#",
    "###.#####.####",
    "###.#####.####",
    "#.......#....#",
    "#.......#....#",
    "#............#",
    "#.......#....#",
    "####.#########",
    "#............#",
    "##############",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WfcError {
    BadExample(String),
    Contradiction { attempts: u32 },
}

impl std::fmt::Display for WfcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WfcError::BadExample(e) => write!(f, "bad WFC example: {e}"),
            WfcError::Contradiction { attempts } => write!(f, "WFC hit a contradiction in all {attempts} attempt(s)"),
        }
    }
}

const DX: [i64; 4] = [-1, 0, 1, 0];
const DY: [i64; 4] = [0, 1, 0, -1];

struct Model {
    n: usize,
    patterns: Vec<Vec<u8>>,
    weights: Vec<f64>,
    /// propagator[d][p] = patterns q that may sit at offset d from p
    propagator: [Vec<Vec<usize>>; 4],
}

fn patterns_from(example: &[&str], n: usize) -> Result<(Vec<Vec<u8>>, Vec<f64>), WfcError> {
    let h = example.len();
    let w = example.first().map(|r| r.len()).unwrap_or(0);
    if h < n || w < n || example.iter().any(|r| r.len() != w || !r.is_ascii()) {
        return Err(WfcError::BadExample(format!("example must be a rectangle of ASCII rows at least {n}×{n}")));
    }
    let px = |x: usize, y: usize| example[y].as_bytes()[x];
    let mut counts: BTreeMap<Vec<u8>, usize> = BTreeMap::new();
    for y in 0..=h - n {
        for x in 0..=w - n {
            let mut p: Vec<u8> = (0..n * n).map(|i| px(x + i % n, y + i / n)).collect();
            for _ in 0..4 {
                *counts.entry(p.clone()).or_default() += 1;
                *counts.entry(reflect(&p, n)).or_default() += 1;
                p = rotate(&p, n);
            }
        }
    }
    let (patterns, weights) = counts.into_iter().map(|(p, c)| (p, c as f64)).unzip();
    Ok((patterns, weights))
}

fn rotate(p: &[u8], n: usize) -> Vec<u8> {
    (0..n * n).map(|i| p[n - 1 - i / n + (i % n) * n]).collect()
}

fn reflect(p: &[u8], n: usize) -> Vec<u8> {
    (0..n * n).map(|i| p[n - 1 - i % n + (i / n) * n]).collect()
}

/// Do `p1` and `p2` agree where `p2` is shifted by (dx, dy)?
fn agrees(p1: &[u8], p2: &[u8], dx: i64, dy: i64, n: usize) -> bool {
    let n = n as i64;
    let (xmin, xmax) = if dx < 0 { (0, dx + n) } else { (dx, n) };
    let (ymin, ymax) = if dy < 0 { (0, dy + n) } else { (dy, n) };
    for y in ymin..ymax {
        for x in xmin..xmax {
            if p1[(x + n * y) as usize] != p2[(x - dx + n * (y - dy)) as usize] {
                return false;
            }
        }
    }
    true
}

impl Model {
    fn new(example: &[&str], n: usize) -> Result<Self, WfcError> {
        let (patterns, weights) = patterns_from(example, n)?;
        let t = patterns.len();
        let propagator = std::array::from_fn(|d| {
            (0..t).map(|p| (0..t).filter(|&q| agrees(&patterns[p], &patterns[q], DX[d], DY[d], n)).collect()).collect()
        });
        Ok(Self { n, patterns, weights, propagator })
    }

    /// One collapse attempt over an output of `w × h` cells. `None` on contradiction.
    fn run_once(&self, w: usize, h: usize, rng: &mut Rng) -> Option<Grid> {
        let n = self.n;
        let (ww, wh) = (w - n + 1, h - n + 1);
        let cells = ww * wh;
        let t = self.patterns.len();
        let wlogw: Vec<f64> = self.weights.iter().map(|w| w * w.ln()).collect();
        let (total_w, total_wl): (f64, f64) = (self.weights.iter().sum(), wlogw.iter().sum());
        let mut st = State {
            t,
            wave: vec![true; cells * t],
            compatible: vec![[0i32; 4]; cells * t],
            count: vec![t; cells],
            sum_w: vec![total_w; cells],
            sum_wl: vec![total_wl; cells],
            stack: vec![],
        };
        for i in 0..cells {
            for p in 0..t {
                for d in 0..4 {
                    st.compatible[i * t + p][d] = self.propagator[(d + 2) % 4][p].len() as i32;
                }
            }
        }
        // border constraint: every pixel landing on the output border must be a wall
        for wy in 0..wh {
            for wx in 0..ww {
                let i = wy * ww + wx;
                for p in 0..t {
                    let bad = (0..n * n).any(|k| {
                        let (ox, oy) = (wx + k % n, wy + k / n);
                        (ox == 0 || oy == 0 || ox == w - 1 || oy == h - 1) && self.patterns[p][k] != WALL
                    });
                    if bad {
                        st.ban(i, p, &self.weights, &wlogw);
                    }
                }
            }
        }
        loop {
            // propagate
            while let Some((i, p)) = st.stack.pop() {
                let (x1, y1) = ((i % ww) as i64, (i / ww) as i64);
                for d in 0..4 {
                    let (x2, y2) = (x1 + DX[d], y1 + DY[d]);
                    if x2 < 0 || y2 < 0 || x2 >= ww as i64 || y2 >= wh as i64 {
                        continue;
                    }
                    let j = y2 as usize * ww + x2 as usize;
                    for &q in &self.propagator[d][p] {
                        let c = &mut st.compatible[j * t + q][d];
                        *c -= 1;
                        if *c == 0 {
                            st.ban(j, q, &self.weights, &wlogw);
                        }
                    }
                }
            }
            if st.count.contains(&0) {
                return None;
            }
            // observe: lowest weighted entropy (with tie-breaking noise)
            let mut best: Option<(f64, usize)> = None;
            for (i, &c) in st.count.iter().enumerate() {
                if c <= 1 {
                    continue;
                }
                let entropy = st.sum_w[i].ln() - st.sum_wl[i] / st.sum_w[i] + 1e-6 * rng.f32() as f64;
                if best.is_none_or(|(e, _)| entropy < e) {
                    best = Some((entropy, i));
                }
            }
            let Some((_, i)) = best else { break };
            let mut r = rng.f32() as f64 * st.sum_w[i];
            let mut chosen = None;
            for p in 0..t {
                if st.wave[i * t + p] {
                    r -= self.weights[p];
                    chosen = Some(p);
                    if r <= 0.0 {
                        break;
                    }
                }
            }
            let chosen = chosen?;
            for p in 0..t {
                if p != chosen {
                    st.ban(i, p, &self.weights, &wlogw);
                }
            }
        }
        let mut grid = Grid::new(w, h, WALL);
        for y in 0..h {
            for x in 0..w {
                let (wx, wy) = (x.min(ww - 1), y.min(wh - 1));
                let i = wy * ww + wx;
                let p = (0..t).find(|&p| st.wave[i * t + p])?;
                grid.set(x, y, self.patterns[p][(x - wx) + (y - wy) * n]);
            }
        }
        Some(grid)
    }
}

struct State {
    t: usize,
    wave: Vec<bool>,
    compatible: Vec<[i32; 4]>,
    count: Vec<usize>,
    sum_w: Vec<f64>,
    sum_wl: Vec<f64>,
    stack: Vec<(usize, usize)>,
}

impl State {
    fn ban(&mut self, i: usize, p: usize, weights: &[f64], wlogw: &[f64]) {
        let k = i * self.t + p;
        if self.wave[k] {
            self.wave[k] = false;
            self.count[i] -= 1;
            self.sum_w[i] -= weights[p];
            self.sum_wl[i] -= wlogw[p];
            self.stack.push((i, p));
        }
    }
}

/// Generate a `w × h` grid. Returns the grid and the attempt count that succeeded (1-based).
pub fn run(example: &[&str], w: usize, h: usize, n: usize, seed: u64, max_attempts: u32) -> Result<(Grid, u32), WfcError> {
    if w < n + 2 || h < n + 2 {
        return Err(WfcError::BadExample(format!("output must be at least {}×{}", n + 2, n + 2)));
    }
    let model = Model::new(example, n)?;
    let attempts = max_attempts.max(1);
    for a in 0..attempts {
        let mut rng = Rng::new(derive(seed, a));
        if let Some(g) = model.run_once(w, h, &mut rng) {
            return Ok((g, a + 1));
        }
    }
    Err(WfcError::Contradiction { attempts })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symmetry_helpers() {
        let p = b"abcdefghi".to_vec();
        let r = rotate(&p, 3);
        assert_eq!(rotate(&rotate(&rotate(&r, 3), 3), 3), p, "4 rotations = identity");
        assert_eq!(reflect(&reflect(&p, 3), 3), p);
        // 2×2 "ab/cd" overlapped one column to the right by "bx/dy"
        assert!(agrees(b"abcd", b"bxdy", 1, 0, 2));
        assert!(!agrees(b"abcd", b"cxdy", 1, 0, 2));
    }

    #[test]
    fn deterministic_output_with_wall_border() {
        let (a, na) = run(DUNGEON_EXAMPLE, 24, 18, 3, 11, 10).unwrap();
        let (b, nb) = run(DUNGEON_EXAMPLE, 24, 18, 3, 11, 10).unwrap();
        assert_eq!(a, b);
        assert_eq!(na, nb);
        for x in 0..24 {
            assert_eq!(a.get(x, 0), WALL);
            assert_eq!(a.get(x, 17), WALL);
        }
        for y in 0..18 {
            assert_eq!(a.get(0, y), WALL);
            assert_eq!(a.get(23, y), WALL);
        }
        assert!(a.cells.iter().all(|c| *c == b'#' || *c == b'.'));
        assert!(a.count(|c| c == b'.') > 0);
    }

    #[test]
    fn contradictions_are_bounded() {
        // no wall pixels at all: the border constraint can never be met
        let open = ["....", "....", "....", "...."];
        let e = run(&open, 10, 10, 3, 1, 4).unwrap_err();
        assert_eq!(e, WfcError::Contradiction { attempts: 4 });
        let e = run(&open, 10, 10, 3, 1, 0).unwrap_err();
        assert_eq!(e, WfcError::Contradiction { attempts: 1 }, "at least one attempt");
        assert!(matches!(run(&["#."], 10, 10, 3, 1, 3), Err(WfcError::BadExample(_))));
    }
}
