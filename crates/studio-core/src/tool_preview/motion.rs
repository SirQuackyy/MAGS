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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_seam: Option<MotionSeam>,
    /// Model-space displacement in meters from the unpinned root at clip time zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_displacements_m: Option<Vec<[f32; 3]>>,
}

/// Difference between the source clip's exact endpoints with horizontal root
/// motion pinned. The metric is independent of how the sheets show movement.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MotionSeam {
    pub position_m: f32,
    pub rotation_deg: f32,
}

impl MotionSeam {
    pub fn measured(position_m: f32, rotation_deg: f32) -> Option<Self> {
        (position_m.is_finite() && position_m >= 0.0 && (0.0..=180.01).contains(&rotation_deg))
            .then_some(Self { position_m, rotation_deg })
    }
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
            || self.loop_seam.is_some_and(|seam| {
                self.clip.is_none()
                    || MotionSeam::measured(seam.position_m, seam.rotation_deg).is_none()
            })
            || self.root_displacements_m.as_ref().is_some_and(|samples| {
                self.clip.is_none()
                    || samples.len() != self.times_s.len()
                    || samples.iter().flatten().any(|value| !value.is_finite())
            })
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
