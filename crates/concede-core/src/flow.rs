//! The wrapping layout of the grouped map (ADR 0024): a frame per group, each holding a
//! single column of boxes, in a grid of equal-width frames that fills the available width,
//! so the map only ever scrolls vertically. Pure geometry, cheap enough to run per frame.

/// Sizes and gaps, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlowOptions {
    pub min_frame_width: f32,
    pub box_height: f32,
    /// Between boxes in a frame.
    pub box_gap: f32,
    /// Between a frame's edge and its boxes.
    pub frame_pad: f32,
    /// Extra room above a frame's boxes, for its title.
    pub title_height: f32,
    /// Between frames.
    pub frame_gap: f32,
}

/// A placed rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlowRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The laid-out frames and boxes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Flow {
    /// One per group, in order.
    pub frames: Vec<FlowRect>,
    /// Per group, its boxes top to bottom.
    pub boxes: Vec<Vec<FlowRect>>,
    pub width: f32,
    pub height: f32,
}

/// Place groups of `sizes[i]` boxes within `available` width, in order: as many equal-width
/// columns as fit, stretched to fill the width. Frames in one row share the tallest one's
/// height. A width below one column's minimum gets one column, which then overflows.
pub fn flow(sizes: &[usize], available: f32, opts: FlowOptions) -> Flow {
    if sizes.is_empty() {
        return Flow::default();
    }
    let fits = ((available + opts.frame_gap) / (opts.min_frame_width + opts.frame_gap)) as usize;
    let columns = fits.clamp(1, sizes.len());
    let gaps = (columns - 1) as f32 * opts.frame_gap;
    let width = ((available - gaps) / columns as f32)
        .floor()
        .max(opts.min_frame_width);

    let mut out = Flow {
        width: columns as f32 * width + gaps,
        ..Flow::default()
    };
    let mut y = 0.0;
    for row in sizes.chunks(columns) {
        let tallest = row.iter().copied().max().unwrap_or(0).max(1) as f32;
        let height = opts.title_height
            + tallest * opts.box_height
            + (tallest - 1.0) * opts.box_gap
            + 2.0 * opts.frame_pad;
        for (column, &size) in row.iter().enumerate() {
            let x = column as f32 * (width + opts.frame_gap);
            out.frames.push(FlowRect {
                x,
                y,
                width,
                height,
            });
            out.boxes.push(
                (0..size)
                    .map(|n| FlowRect {
                        x: x + opts.frame_pad,
                        y: y + opts.frame_pad
                            + opts.title_height
                            + n as f32 * (opts.box_height + opts.box_gap),
                        width: width - 2.0 * opts.frame_pad,
                        height: opts.box_height,
                    })
                    .collect(),
            );
        }
        out.height = y + height;
        y += height + opts.frame_gap;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPTS: FlowOptions = FlowOptions {
        min_frame_width: 120.0,
        box_height: 50.0,
        box_gap: 10.0,
        frame_pad: 10.0,
        title_height: 20.0,
        frame_gap: 20.0,
    };

    fn inside(inner: &FlowRect, outer: &FlowRect) -> bool {
        inner.x >= outer.x
            && inner.y >= outer.y
            && inner.x + inner.width <= outer.x + outer.width
            && inner.y + inner.height <= outer.y + outer.height
    }

    #[test]
    fn nothing_takes_no_room() {
        assert_eq!(flow(&[], 500.0, OPTS), Flow::default());
    }

    #[test]
    fn frames_fill_the_width_and_match_heights_within_a_row() {
        // Two columns of at least 120 and a gap fit 300; a third frame wraps.
        let out = flow(&[1, 2, 2], 300.0, OPTS);
        let at: Vec<(f32, f32, f32)> = out.frames.iter().map(|f| (f.x, f.y, f.width)).collect();
        assert_eq!(
            at,
            [(0.0, 0.0, 140.0), (160.0, 0.0, 140.0), (0.0, 170.0, 140.0)]
        );
        // The single box's frame is as tall as its neighbour: 20 + 2 * 50 + 10 + 2 * 10.
        assert_eq!(out.frames[0].height, 150.0);
        assert_eq!((out.width, out.height), (300.0, 320.0));
    }

    #[test]
    fn few_groups_stretch_instead_of_leaving_empty_columns() {
        let out = flow(&[1, 1], 1000.0, OPTS);
        assert_eq!(out.frames[1].x + out.frames[1].width, 1000.0);
    }

    #[test]
    fn never_wider_than_the_space_and_never_overlapping() {
        let sizes = [6, 2, 4, 2, 6, 2, 3, 5, 12];
        for available in [130.0, 300.0, 700.0, 1400.0, 4000.0] {
            let out = flow(&sizes, available, OPTS);
            assert!(out.width <= available, "{} > {available}", out.width);
            for (i, frame) in out.frames.iter().enumerate() {
                assert_eq!(out.boxes[i].len(), sizes[i]);
                assert!(out.boxes[i].iter().all(|b| inside(b, frame)));
                for other in &out.frames[i + 1..] {
                    let apart = frame.x + frame.width <= other.x
                        || other.x + other.width <= frame.x
                        || frame.y + frame.height <= other.y
                        || other.y + other.height <= frame.y;
                    assert!(apart, "{frame:?} overlaps {other:?} at {available}");
                }
            }
        }
    }

    #[test]
    fn too_narrow_still_gives_one_column() {
        let out = flow(&[2], 10.0, OPTS);
        assert_eq!(out.boxes[0][0].x, out.boxes[0][1].x);
    }
}
