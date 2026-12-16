use core::num::NonZeroU16;
use vt100::{Color, Parser};
fn n(value: u16) -> NonZeroU16 {
    NonZeroU16::new(value).unwrap()
}
fn parser(rows: u16, cols: u16, history: usize) -> Parser {
    Parser::new(n(rows), n(cols), history)
}
#[test]
fn primary_unicode_attrs_cursor_and_append_survive_narrow_widen() {
    let mut p = parser(8, 8, 20);
    p.process("\x1b[31;1mabc界defZ\x1b[0m".as_bytes());
    p.set_size(n(8), n(4));
    assert!(!p.screen().resize_reflow_fallback());
    assert_eq!(p.screen().contents(), "abc界defZ");
    assert_eq!(p.screen().cursor_position(), (2, 2));
    assert!(p.screen().row_wrapped(0) && p.screen().row_wrapped(1));
    let cell = p.screen().cell(1, 0).unwrap();
    assert_eq!(cell.contents(), "界");
    assert!(cell.bold() && cell.is_wide());
    assert_eq!(cell.fgcolor(), Color::Idx(1));
    assert!(p.screen().cell(1, 1).unwrap().is_wide_continuation());
    p.process(b"!");
    assert_eq!(p.screen().contents(), "abc界defZ!");
    p.set_size(n(8), n(12));
    assert_eq!(p.screen().contents(), "abc界defZ!");
    assert_eq!(p.screen().cursor_position(), (0, 10));
}
#[test]
fn explicit_spaces_combining_and_hard_breaks_survive_roundtrip() {
    let mut p = parser(8, 5, 20);
    p.process("ab 界e\u{301}\r\nNEXT".as_bytes());
    let expected = p.screen().contents();
    p.set_size(n(8), n(3));
    assert_eq!(p.screen().contents(), expected);
    p.set_size(n(8), n(9));
    assert_eq!(p.screen().contents(), expected);
    assert!(expected.contains("ab 界e\u{301}\nNEXT"));
}
#[test]
fn saved_cursor_and_pending_wrap_keep_their_logical_insertion_points() {
    let mut p = parser(6, 8, 20);
    p.process(b"abcdef\x1b7gh\x1b8");
    p.set_size(n(6), n(4));
    assert_eq!(p.screen().cursor_position(), (1, 2));
    p.process(b"Q\x1b8R");
    assert_eq!(p.screen().contents(), "abcdefRh");
    let mut pending = parser(6, 4, 20);
    pending.process(b"abcd");
    pending.set_size(n(6), n(2));
    assert_eq!(pending.screen().cursor_position(), (1, 2));
    pending.process(b"Z");
    assert_eq!(pending.screen().contents(), "abcdZ");
}
#[test]
fn history_anchor_and_capacity_are_bounded_after_reflow() {
    for cap in [2, 20] {
        let mut p = parser(3, 6, cap);
        p.process(b"line00\r\nline01\r\nline02\r\nline03\r\nline04\r\nline05");
        p.screen_mut().set_scrollback(2);
        p.set_size(n(3), n(3));
        assert!(p.screen().scrollback_len() <= cap);
        assert!(p.screen().scrollback() <= cap);
        if cap == 20 {
            assert_eq!(p.screen().rows(0, 3).next().unwrap(), "lin");
            assert!(p.screen().contents().starts_with("line01"));
        }
        p.screen_mut().set_scrollback(0);
        assert!(p.screen().contents().ends_with("line05"));
        p.set_size(n(5), n(6));
        assert!(p.screen().scrollback_len() <= cap);
    }
}
#[test]
fn below_cursor_overflow_refuses_resize_without_losing_cells_even_after_writes() {
    let mut p = parser(4, 12, 20);
    p.process(b"top\r\nmiddle-data\r\nbottom-data\x1b[H");
    let original = p.screen().contents();
    let cursor = p.screen().cursor_position();
    p.set_size(n(4), n(3));
    assert!(p.screen().resize_reflow_fallback());
    assert_eq!(p.screen().contents(), original);
    assert_eq!(p.screen().cursor_position(), cursor);
    assert_eq!(p.screen().resize_status().requested, (4, 3));
    assert_eq!(p.screen().resize_status().actual, (4, 12));
    p.set_size(n(4), n(12));
    assert_eq!(p.screen().contents(), original);
    assert_eq!(p.screen().cursor_position(), cursor);
    p.set_size(n(4), n(3));
    p.process(b"X");
    let changed = p.screen().contents();
    assert!(
        changed.starts_with("Xop")
            && changed.contains("middle-data")
            && changed.contains("bottom-data")
    );
    p.set_size(n(4), n(3));
    assert!(p.screen().resize_status().refused);
    assert_eq!(p.screen().contents(), changed);
    p.set_size(n(4), n(12));
    assert!(
        !p.screen().contents().starts_with("top"),
        "A refused request must not undo a real write on the actual grid"
    );
}
#[test]
fn saved_cursor_outside_new_viewport_refuses_projection_and_remains_usable() {
    let mut p = parser(3, 8, 20);
    p.process(b"\x1b7abcdefghijk");
    let original = p.screen().contents();
    p.set_size(n(3), n(2));
    assert!(p.screen().resize_reflow_fallback());
    assert_eq!(p.screen().contents(), original);
    p.set_size(n(3), n(8));
    assert_eq!(p.screen().contents(), original);
    p.process(b"\x1b8Z");
    assert!(p.screen().contents().starts_with("Zbcdefghijk"));
}
#[test]
fn exit_alternate_screen_does_not_block_future_resize() {
    let mut p = parser(10, 40, 100);
    p.process(b"\x1b[?1049hALT\x1b[?1049l");
    for i in 0..15 {
        p.process(format!("line {i}\r\n").as_bytes());
    }
    p.set_size(n(8), n(30));
    assert!(!p.screen().resize_status().refused);
    assert_eq!(p.screen().size(), (n(8), n(30)));
}
#[test]
fn widened_fe0f_at_right_edge_preserves_wrap_attrs_and_narrow_grid_safety() {
    let mut p = parser(4, 6, 20);
    p.process("12345\x1b[31m\u{2764}\x1b[32m\u{FE0F}".as_bytes());
    assert!(p.screen().row_wrapped(0));
    let cell = p.screen().cell(1, 0).unwrap();
    assert_eq!(cell.fgcolor(), Color::Idx(1));
    assert!(cell.is_wide());

    let mut one_col = parser(3, 1, 20);
    one_col.process("\x1b[2;1H\u{2764}\u{FE0F}\u{200D}\u{1F525}".as_bytes());

    let mut one_row = parser(1, 4, 20);
    one_row.process("123\u{2764}\u{FE0F}".as_bytes());
    one_row.set_size(n(2), n(6));
    assert!(!one_row.screen().resize_status().refused);
}
#[test]
fn rep_is_bounded_against_csi_65535_b_dos() {
    let mut p = parser(24, 80, 100);
    let payload = b"a\x1b[65535b".repeat(100);
    let started = std::time::Instant::now();
    p.process(&payload);
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}
#[test]
fn styled_explicit_blank_is_not_implicit_wrap_padding() {
    let mut p = parser(6, 6, 20);
    p.process("\x1b[44m \x1b[0ma界".as_bytes());
    p.set_size(n(6), n(3));
    assert_eq!(p.screen().contents(), " a界");
    assert_eq!(p.screen().cell(0, 0).unwrap().bgcolor(), Color::Idx(4));
    assert_eq!(p.screen().cell(0, 0).unwrap().contents(), " ");
    assert!(p.screen().row_wrapped(0));
}
#[test]
fn one_column_wide_fallback_roundtrip_retains_original_cells() {
    let mut p = parser(5, 4, 20);
    p.process("a界b".as_bytes());
    let original = p.screen().contents();
    p.set_size(n(5), n(1));
    assert!(p.screen().resize_reflow_fallback());
    assert_eq!(p.screen().resize_status().actual, (5, 4));
    assert_eq!(p.screen().contents(), original);
    p.set_size(n(5), n(4));
    assert_eq!(p.screen().contents(), original);
    assert!(
        p.screen().cell(0, 1).unwrap().is_wide()
            && p.screen().cell(0, 2).unwrap().is_wide_continuation()
    );
}
#[test]
fn reachable_unsafe_request_keeps_both_grids_and_dimensions_coherent() {
    let mut p = parser(4, 20, 20);
    p.process(b"top\r\nmiddle-long-output\r\nbottom-long-output\x1b[H");
    let primary = p.screen().contents();
    p.process(b"\x1b[?1049hALTERNATE");
    let alternate = p.screen().contents();
    p.set_size(n(2), n(10));
    assert_eq!(
        p.screen().resize_status(),
        vt100::ResizeStatus {
            requested: (2, 10),
            actual: (4, 20),
            refused: true
        }
    );
    assert_eq!(p.screen().contents(), alternate);
    assert_eq!(p.screen().size(), (n(4), n(20)));
    p.process(b"\x1b[?1049l");
    assert_eq!(p.screen().contents(), primary);
    assert_eq!(p.screen().size(), (n(4), n(20)));
}
#[test]
fn alternate_screen_stays_fixed_while_inactive_primary_reflows() {
    let mut p = parser(8, 8, 20);
    p.process("abc界defZ".as_bytes());
    p.process(b"\x1b[?1049hABCDEFGH");
    assert!(p.screen().alternate_screen());
    p.set_size(n(8), n(4));
    assert_eq!(p.screen().contents(), "ABCD");
    p.process(b"\x1b[?1049l");
    assert!(!p.screen().alternate_screen());
    assert_eq!(p.screen().contents(), "abc界defZ");
}

#[test]
fn reflow_preserves_osc133_prompt_mark_and_osc8_links() {
    assert_eq!(core::mem::size_of::<vt100::Cell>(), 32);

    let mut p = parser(8, 12, 20);
    p.process(
        b"\x1b]133;A\x07$ \x1b]8;;https://example.com/doc\x07abcdefgh\x1b]8;;\x07\x1b]133;D;42\x07",
    );
    assert!(p.screen().prompt_mark(0).is_prompt_start());
    assert_eq!(p.screen().prompt_mark(0).exit_code, Some(42));
    assert_eq!(p.screen().link_at(0, 2), Some("https://example.com/doc"));
    assert_eq!(p.screen().link_at(0, 9), Some("https://example.com/doc"));
    assert_eq!(p.screen().link_at(0, 10), None);

    p.set_size(n(8), n(5));
    assert!(!p.screen().resize_reflow_fallback());
    assert!(p.screen().prompt_mark(0).is_prompt_start());
    assert_eq!(p.screen().prompt_mark(0).exit_code, Some(42));
    assert!(p.screen().prompt_mark(1).is_empty());
    assert_eq!(p.screen().link_at(0, 1), None);
    assert_eq!(p.screen().link_at(0, 2), Some("https://example.com/doc"));
    assert_eq!(p.screen().link_at(0, 4), Some("https://example.com/doc"));
    assert_eq!(p.screen().link_at(1, 0), Some("https://example.com/doc"));
    assert_eq!(p.screen().link_at(1, 4), Some("https://example.com/doc"));
    assert_eq!(
        p.screen()
            .row_link_spans(0)
            .iter()
            .map(|s| (s.start_col, s.end_col))
            .collect::<Vec<_>>(),
        vec![(2, 5)]
    );
    assert_eq!(
        p.screen()
            .row_link_spans(1)
            .iter()
            .map(|s| (s.start_col, s.end_col))
            .collect::<Vec<_>>(),
        vec![(0, 5)]
    );

    p.set_size(n(8), n(12));
    assert!(!p.screen().resize_reflow_fallback());
    assert!(p.screen().prompt_mark(0).is_prompt_start());
    assert_eq!(p.screen().prompt_mark(0).exit_code, Some(42));
    assert_eq!(
        p.screen()
            .row_link_spans(0)
            .iter()
            .map(|s| (s.start_col, s.end_col))
            .collect::<Vec<_>>(),
        vec![(2, 10)]
    );
    assert_eq!(p.screen().link_at(0, 2), Some("https://example.com/doc"));
    assert_eq!(p.screen().link_at(0, 9), Some("https://example.com/doc"));
}

#[test]
fn dec_2026_synchronized_output_toggles_flag() {
    let mut p = parser(8, 20, 10);
    assert!(!p.screen().synchronized_output());
    p.process(b"\x1b[?2026h");
    assert!(p.screen().synchronized_output());
    p.process(b"frame");
    assert!(p.screen().synchronized_output());
    p.process(b"\x1b[?2026l");
    assert!(!p.screen().synchronized_output());
    p.process(b"\x1b[?2026h\x1bc");
    assert!(!p.screen().synchronized_output());
}
