pub(super) const TICKS: i64 = 10_000_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Span {
    pub start: i64,
    pub end: i64,
}

impl Span {
    pub(super) fn seconds(start: f64, end: f64) -> Self {
        Self {
            start: (start * TICKS as f64).round() as i64,
            end: (end * TICKS as f64).round() as i64,
        }
    }

    pub(super) fn duration(self) -> i64 {
        self.end - self.start
    }
}

#[derive(Clone, Copy)]
pub(super) struct Segment {
    pub source: Span,
    pub output_start: i64,
}

pub(super) struct Timeline {
    segments: Vec<Segment>,
    duration: i64,
}

impl Timeline {
    pub(super) fn new(bounds: Span, cuts: &[Span]) -> Self {
        let mut cuts: Vec<_> = cuts
            .iter()
            .map(|cut| Span {
                start: cut.start.max(bounds.start),
                end: cut.end.min(bounds.end),
            })
            .filter(|cut| cut.start < cut.end)
            .collect();
        cuts.sort_unstable_by_key(|cut| cut.start);
        let mut segments = Vec::new();
        let mut source_start = bounds.start;
        let mut duration = 0;
        for cut in cuts.into_iter().chain([Span {
            start: bounds.end,
            end: bounds.end,
        }]) {
            if cut.start > source_start {
                let source = Span {
                    start: source_start,
                    end: cut.start,
                };
                segments.push(Segment {
                    source,
                    output_start: duration,
                });
                duration += source.duration();
            }
            source_start = source_start.max(cut.end);
        }
        Self { segments, duration }
    }

    pub(super) fn duration(&self) -> i64 {
        self.duration
    }

    pub(super) fn segments(&self) -> &[Segment] {
        &self.segments
    }

    pub(super) fn source_at(&self, at: i64) -> Option<(usize, i64)> {
        if at < 0 || at >= self.duration {
            return None;
        }
        let index = self
            .segments
            .partition_point(|segment| segment.output_start <= at)
            - 1;
        let segment = self.segments[index];
        Some((index, segment.source.start + at - segment.output_start))
    }

    pub(super) fn next_source(&self, at: i64) -> Option<i64> {
        self.segments
            .iter()
            .find(|segment| at < segment.source.end)
            .map(|segment| at.max(segment.source.start))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_unsorted_cuts_leave_contiguous_output_with_exclusive_boundaries() {
        let timeline = Timeline::new(
            Span {
                start: 10,
                end: 100,
            },
            &[
                Span { start: 30, end: 60 },
                Span { start: 20, end: 35 },
                Span {
                    start: 80,
                    end: 120,
                },
            ],
        );
        assert_eq!(timeline.duration(), 30);
        assert_eq!(timeline.source_at(9), Some((0, 19)));
        assert_eq!(timeline.source_at(10), Some((1, 60)));
        assert_eq!(timeline.source_at(29), Some((1, 79)));
        assert_eq!(timeline.source_at(30), None);
        assert_eq!(timeline.next_source(25), Some(60));
        assert_eq!(timeline.next_source(85), None);
    }
}
