//! The editable ruler uses only the script. During comparison, keep the
//! script, Unity and mixed result on one scale, including skipped moves.
use super::*;

pub(super) struct Change {
    pub index: usize,
    pub script: CameraKey,
    pub unity: CameraKey,
    pub skipped: bool,
}

impl Session {
    pub(super) fn graph_changes(&self) -> Vec<Change> {
        let Some(r) = self.review.as_ref() else {
            return Vec::new();
        };
        let Some(source) = r.frame.imported.as_ref() else {
            return Vec::new();
        };
        r.graph_keys()
            .map(|(index, skipped)| Change {
                index,
                script: self.frame.keys[index].clone(),
                unity: source.keys[index].clone(),
                skipped,
            })
            .collect()
    }

    // Never seek or change inclusion on a miss. The normal script ruler
    // remains separate, so a click cannot edit while reviewing.
    pub(in crate::app::cutscenes::transport::trim::camera) fn review_hit(
        &self,
        x: f32,
        y: f32,
        width: f32,
    ) -> Option<usize> {
        let frame = &self.review.as_ref()?.frame;
        if !width.is_finite()
            || width <= 2. * INSET
            || !(0.0..=width).contains(&x)
            || !(RULER..HEIGHT).contains(&y)
        {
            return None;
        }
        let axis = ((y - RULER) / ROW) as usize;
        let changes = self.graph_changes();
        let at_y = channel_y(frame, axis, &changes);
        let distance = |key: &CameraKey| {
            let dx = x - key_x(key.t, self.duration, width);
            let dy = y - at_y(key.offset[axis]);
            dx * dx + dy * dy
        };
        changes
            .iter()
            .map(|m| {
                let d = distance(&frame.keys[m.index])
                    .min(distance(&m.script))
                    .min(distance(&m.unity));
                (m.index, d)
            })
            .filter(|(_, d)| *d <= 6. * 6.)
            .min_by(|(left, a), (right, b)| {
                // A retimed key can exactly cover its neighbor's old point.
                // Cycle ties in script order rather than hiding a choice.
                a.total_cmp(b)
                    .then_with(|| (*left <= frame.selected).cmp(&(*right <= frame.selected)))
                    .then_with(|| left.cmp(right))
            })
            .map(|(index, _)| index)
    }
}
