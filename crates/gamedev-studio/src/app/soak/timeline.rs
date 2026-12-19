use studio_core::soak::{Finding, SoakEvent, SoakSample};

const MAX_BARS: usize = 88;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Span {
    pub start: f64,
    pub end: f64,
}

impl Span {
    pub fn recorded(samples: &[SoakSample], events: &[SoakEvent]) -> Self {
        let end = samples
            .iter()
            .map(|s| s.t)
            .chain(events.iter().map(|e| e.t))
            .filter(|t| t.is_finite())
            .fold(0.0, f64::max);
        Self { start: 0.0, end }
    }

    pub fn finding(self, finding: &Finding, interval: f64) -> Option<Self> {
        let (start, end) = (finding.t_start, finding.t_end);
        if !start.is_finite()
            || !end.is_finite()
            || end < start
            || end < self.start
            || start > self.end
        {
            return None;
        }
        Some(Self {
            start: (start - interval).max(self.start),
            end: (end + interval).min(self.end),
        })
    }

    pub fn contains(self, time: f64) -> bool {
        (self.start..=self.end).contains(&time)
    }
}

pub(super) struct Series {
    pub bars: Vec<Option<f64>>,
    pub latest: Option<f64>,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub missing: usize,
}

pub(super) fn series(
    samples: &[SoakSample],
    span: Span,
    interval: f64,
    value: impl Fn(&SoakSample) -> Option<f64>,
) -> Series {
    let width = interval.max((span.end - span.start) / (MAX_BARS - 1) as f64);
    let len = ((((span.end - span.start) / width).floor() as usize) + 1).min(MAX_BARS);
    let mut output = Series {
        bars: vec![None; len],
        latest: None,
        minimum: None,
        maximum: None,
        missing: 0,
    };
    let mut latest_time = f64::NEG_INFINITY;
    for sample in samples.iter().filter(|sample| span.contains(sample.t)) {
        let reading = value(sample).filter(|value| value.is_finite());
        if sample.t >= latest_time {
            latest_time = sample.t;
            output.latest = reading;
        }
        let Some(reading) = reading else {
            output.missing += 1;
            continue;
        };
        let index = (((sample.t - span.start) / width).floor() as usize).min(len - 1);
        let bar = &mut output.bars[index];
        *bar = Some(bar.map_or(reading, |max| reading.max(max)));
        output.minimum = Some(output.minimum.map_or(reading, |min| reading.min(min)));
        output.maximum = Some(output.maximum.map_or(reading, |max| reading.max(max)));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::soak::{FindingKind, Severity};

    #[test]
    fn keeps_elapsed_gaps_and_uses_the_latest_timestamp() {
        let sample = |t, frames, frame_ms_p95| SoakSample {
            t,
            frames,
            frame_ms_p95,
            ..Default::default()
        };
        let samples = [
            sample(25.0, 0, 99.0),
            sample(0.0, 1, 3.0),
            sample(10.0, 2, 7.0),
        ];
        let span = Span::recorded(
            &samples,
            &[SoakEvent {
                t: 30.0,
                ..Default::default()
            }],
        );
        let p95 = series(&samples, span, 5.0, |s| {
            (s.frames > 0).then_some(s.frame_ms_p95)
        });
        assert_eq!(
            p95.bars,
            [Some(3.0), None, Some(7.0), None, None, None, None]
        );
        assert_eq!(p95.missing, 1);
        assert_eq!(p95.latest, None);
        assert_eq!((p95.minimum, p95.maximum), (Some(3.0), Some(7.0)));
    }

    #[test]
    fn focuses_only_valid_findings_with_recorded_context() {
        let span = Span {
            start: 0.0,
            end: 90.0,
        };
        let mut finding = Finding {
            kind: FindingKind::ErrorBurst,
            severity: Severity::High,
            confidence: 1.0,
            metric: "errors".into(),
            message: "Burst".into(),
            t_start: 80.0,
            t_end: 90.0,
        };
        assert_eq!(
            span.finding(&finding, 5.0),
            Some(Span {
                start: 75.0,
                end: 90.0
            })
        );
        finding.t_start = 95.0;
        assert_eq!(span.finding(&finding, 5.0), None);
        finding.t_end = f64::NAN;
        assert_eq!(span.finding(&finding, 5.0), None);
    }

    #[test]
    fn long_recordings_stay_bounded_and_keep_the_final_sample() {
        let samples = [
            SoakSample {
                t: 0.0,
                ..Default::default()
            },
            SoakSample {
                t: 43200.0,
                game_objects: 15,
                ..Default::default()
            },
        ];
        let span = Span::recorded(&samples, &[]);
        let objects = series(&samples, span, 5.0, |s| Some(s.game_objects as f64));
        assert!(objects.bars.len() <= MAX_BARS);
        assert_eq!(objects.bars.last(), Some(&Some(15.0)));
    }
}
