const CHAT_MIN: f32 = 340.0;
const RAIL_W: f32 = 228.0;
const EDITOR_MIN_W: f32 = 360.0;
const EDITOR_MIN_TOTAL: f32 = 700.0;
const EDITOR_FRACTION: f32 = 0.44;

pub fn panes(width: f32, want_rail: bool, want_editor: bool) -> (f32, f32) {
    if !width.is_finite() || width <= 0.0 {
        return (0.0, 0.0);
    }

    let editor = if want_editor && width >= EDITOR_MIN_TOTAL {
        (width * EDITOR_FRACTION).max(EDITOR_MIN_W)
    } else {
        0.0
    };

    let rail = if want_rail && width - editor - RAIL_W >= CHAT_MIN {
        RAIL_W
    } else {
        0.0
    };

    (rail, editor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_widths_are_empty() {
        for width in [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -1.0,
            -0.0,
            0.0,
        ] {
            assert_eq!(panes(width, true, true), (0.0, 0.0));
        }
    }

    #[test]
    fn representative_layouts() {
        assert_eq!(panes(567.0, true, false), (0.0, 0.0));
        assert_eq!(panes(568.0, true, false), (228.0, 0.0));

        assert_eq!(panes(699.0, true, true), (228.0, 0.0));
        assert_eq!(panes(700.0, true, true), (0.0, 360.0));

        assert_eq!(panes(1000.0, true, true), (0.0, 440.0));
        assert_eq!(panes(1015.0, true, true), (228.0, 446.6));

        assert_eq!(panes(4000.0, true, true), (228.0, 1760.0));
        assert_eq!(panes(4000.0, false, false), (0.0, 0.0));
    }

    #[test]
    fn invariants_across_widths() {
        for i in 0..=4000u32 {
            let width = i as f32;
            for want_rail in [false, true] {
                for want_editor in [false, true] {
                    let (rail, editor) = panes(width, want_rail, want_editor);

                    assert!(rail >= 0.0 && editor >= 0.0);
                    assert!(rail == 0.0 || rail == RAIL_W);

                    if rail > 0.0 {
                        assert!(want_rail);
                        assert!(
                            width - rail - editor >= CHAT_MIN - 1e-3,
                            "center below minimum at width {width}"
                        );
                    }

                    if editor > 0.0 {
                        assert!(want_editor);
                        assert!(width >= EDITOR_MIN_TOTAL);
                        assert!(editor >= EDITOR_MIN_W - 1e-4);
                    }

                    if !want_rail {
                        assert_eq!(rail, 0.0);
                    }
                    if !want_editor || width < EDITOR_MIN_TOTAL {
                        assert_eq!(editor, 0.0);
                    }

                    if want_editor && width >= EDITOR_MIN_TOTAL {
                        let expected = (width * EDITOR_FRACTION).max(EDITOR_MIN_W);
                        assert!((editor - expected).abs() <= 1e-2);
                    }

                    if want_rail && !want_editor && width >= 568.0 {
                        assert_eq!(rail, RAIL_W);
                    }

                    if rail > 0.0 || editor > 0.0 {
                        assert!(
                            width - rail - editor >= CHAT_MIN - 1e-3,
                            "center reservation violated at width {width}"
                        );
                    }
                }
            }
        }
    }
}
