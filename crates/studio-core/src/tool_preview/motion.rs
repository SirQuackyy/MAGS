//! Geometry published with the original contact sheet, never inferred from
//! file names or an unverified rendering report.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MotionLayout {
    pub clip: Option<String>,
    pub angles: Vec<String>,
    pub times_s: Vec<f32>,
    pub cell_width: u32,
    pub cell_height: u32,
    pub header_height: u32,
}

impl MotionLayout {
    fn labels_valid(&self) -> bool {
        self.angles.iter().chain(&self.clip).all(|label| {
            !label.trim().is_empty() && label.len() <= 160 && !label.chars().any(char::is_control)
        })
    }

    pub fn extent(&self) -> Option<(u32, u32)> {
        if !(1..=12).contains(&self.angles.len())
            || !(1..=16).contains(&self.times_s.len())
            || !self.labels_valid()
            || !self.times_s.iter().all(|t| t.is_finite() && *t >= 0.0)
            || !self.times_s.windows(2).all(|pair| pair[0] <= pair[1])
            || (self.clip.is_none() && self.times_s.as_slice() != [0.0])
            || !(1..=1024).contains(&self.cell_width)
            || !(1..=1024).contains(&self.cell_height)
            || self.header_height > 128
        {
            return None;
        }
        let (columns, rows) = if self.clip.is_some() {
            (self.times_s.len(), self.angles.len())
        } else {
            (self.angles.len(), 1)
        };
        let width = columns as u32 * self.cell_width;
        let height = self.header_height + rows as u32 * self.cell_height;
        (width <= 4096 && height <= 4096).then_some((width, height))
    }

    pub fn cell(&self, angle: usize, sample: usize) -> Option<[u32; 4]> {
        self.extent()?;
        self.angles.get(angle)?;
        self.times_s.get(sample)?;
        let (column, row) = if self.clip.is_some() {
            (sample, angle)
        } else {
            (angle, 0)
        };
        Some([
            column as u32 * self.cell_width,
            self.header_height + row as u32 * self.cell_height,
            self.cell_width,
            self.cell_height,
        ])
    }
}
