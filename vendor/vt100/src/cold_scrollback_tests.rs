use core::num::NonZeroU16;
use vt100::{Cell, Color, Parser, ProgressState};

fn make_parser(rows: u16, cols: u16, scrollback: usize) -> Parser {
    Parser::new(
        NonZeroU16::new(rows).unwrap(),
        NonZeroU16::new(cols).unwrap(),
        scrollback,
    )
}

#[test]
fn roundtrip_preserves_ascii_cjk_combining_colors_osc8_and_osc133() {
    assert_eq!(core::mem::size_of::<Cell>(), 32);

    let mut parser = make_parser(4, 48, 64);

    // Row 0: OSC 133;A/B prompt + ASCII with SGR colors + OSC 8 link
    parser.process(
        b"\x1b]133;A\x07\x1b[1;32muser@host\x1b[0m:\x1b]133;B\x07\x1b]8;;https://quasar.example/docs\x07docs\x1b]8;;\x07 \x1b[38;2;12;34;56;48;5;236mRGB\x1b[0m\r\n",
    );
    // Row 1: OSC 133;C + CJK wide chars + combining mark + BCE colored empty cells
    parser.process(
        "\x1b]133;C\x07你好世界 e\u{0301} \x1b[44m\x1b[K\x1b[0m\r\n".as_bytes(),
    );
    // Row 2: pure ASCII log line with multiple attribute bands
    parser.process(
        b"\x1b[33mWARN\x1b[0m [2026-12-14] connection pool steady at 12 active\r\n",
    );
    // Exit code attached to prompt on row 0, then push all 3 rows into scrollback
    parser.process(b"\x1b]133;D;42\x07line3\r\nline4\r\nline5\r\nline6\r\nline7\r\n");

    let scrollback_len = parser.screen().scrollback_len();
    assert!(scrollback_len >= 4);

    // Capture baseline cell-by-cell snapshots, links, and prompt marks before compaction
    let cols = parser.screen().size().1.get();
    parser.screen_mut().set_scrollback(scrollback_len);
    let mut baseline_cells: Vec<Vec<Cell>> = Vec::new();
    let mut baseline_links: Vec<Vec<(u16, u16, String)>> = Vec::new();
    let mut baseline_marks = Vec::new();
    for row in 0..3_u16 {
        let mut row_cells = Vec::with_capacity(usize::from(cols));
        for col in 0..cols {
            row_cells.push(parser.screen().cell(row, col).unwrap().clone());
        }
        let spans = parser
            .screen()
            .row_link_spans(row)
            .iter()
            .map(|span| {
                (
                    span.start_col,
                    span.end_col,
                    String::from(parser.screen().link_uri(span.link_id).unwrap()),
                )
            })
            .collect();
        baseline_cells.push(row_cells);
        baseline_links.push(spans);
        baseline_marks.push(parser.screen().prompt_mark(row));
    }

    // Return to live viewport so all scrollback rows are eligible for compaction
    parser.screen_mut().set_scrollback(0);
    let compacted = parser.screen_mut().compact_scrollback(0, 100);
    assert!(compacted >= 3);

    // Verify storage tiers: ASCII rows -> BandedAscii, CJK/combining row -> Cold
    assert!(parser.screen().scrollback_row_is_banded_ascii(0));
    assert!(parser.screen().scrollback_row_is_cold(1));
    assert!(parser.screen().scrollback_row_is_banded_ascii(2));

    // Scroll back to top of scrollback: materializes rows on demand
    parser.screen_mut().set_scrollback(scrollback_len);

    for row in 0..3_u16 {
        let row_idx = usize::from(row);
        for col in 0..cols {
            let actual = parser.screen().cell(row, col).unwrap();
            let expected = &baseline_cells[row_idx][usize::from(col)];
            assert_eq!(actual, expected, "cell mismatch at row {row}, col {col}");
            assert_eq!(actual.is_wide(), expected.is_wide());
            assert_eq!(
                actual.is_wide_continuation(),
                expected.is_wide_continuation()
            );
            assert_eq!(actual.fgcolor(), expected.fgcolor());
            assert_eq!(actual.bgcolor(), expected.bgcolor());
            assert_eq!(actual.bold(), expected.bold());
            assert_eq!(actual.dim(), expected.dim());
            assert_eq!(actual.italic(), expected.italic());
            assert_eq!(actual.underline(), expected.underline());
            assert_eq!(actual.inverse(), expected.inverse());
        }
        let actual_spans: Vec<_> = parser
            .screen()
            .row_link_spans(row)
            .iter()
            .map(|span| {
                (
                    span.start_col,
                    span.end_col,
                    String::from(parser.screen().link_uri(span.link_id).unwrap()),
                )
            })
            .collect();
        assert_eq!(actual_spans, baseline_links[row_idx]);
        assert_eq!(parser.screen().prompt_mark(row), baseline_marks[row_idx]);
    }

    // Explicit spot checks on CJK continuation, combining mark, BCE space, OSC 8, and OSC 133
    assert!(parser.screen().cell(1, 0).unwrap().is_wide());
    assert_eq!(parser.screen().cell(1, 0).unwrap().contents(), "你");
    assert!(parser.screen().cell(1, 1).unwrap().is_wide_continuation());
    assert_eq!(parser.screen().cell(1, 9).unwrap().contents(), "e\u{0301}");
    assert_eq!(parser.screen().cell(1, 12).unwrap().bgcolor(), Color::Idx(4));
    assert!(!parser.screen().cell(1, 12).unwrap().has_contents());
    assert_eq!(
        parser.screen().link_at(0, 10),
        Some("https://quasar.example/docs")
    );
    assert!(parser.screen().prompt_mark(0).is_prompt_start());
    assert!(parser.screen().prompt_mark(0).is_command_start());
    assert_eq!(parser.screen().prompt_mark(0).exit_code, Some(42));
    assert!(parser.screen().prompt_mark(1).is_output_start());
}

#[test]
fn memory_footprint_drops_by_at_least_55_percent_on_10k_log_rows() {
    let mut parser = make_parser(24, 120, 12_000);
    for i in 0..10_000_usize {
        let line = format!(
            "\x1b[32mINFO\x1b[0m  2026-12-14T09:00:{:02}Z service=quasar req_id={i:06} status=200 latency=1.2ms\r\n",
            i % 60
        );
        parser.process(line.as_bytes());
    }

    let scrollback_len = parser.screen().scrollback_len();
    assert!(scrollback_len >= 9_900);

    let before_bytes = parser.screen().allocated_bytes();

    // Incremental budgeted compaction: compact in chunks while keeping 128 recent rows hot
    let mut total_compacted = 0_usize;
    loop {
        let n = parser.screen_mut().compact_scrollback(128, 500);
        if n == 0 {
            break;
        }
        total_compacted += n;
    }
    assert!(total_compacted >= scrollback_len.saturating_sub(128));

    let after_bytes = parser.screen().allocated_bytes();
    assert!(
        after_bytes.saturating_mul(100) <= before_bytes.saturating_mul(45),
        "expected >= 55% memory drop: before={before_bytes} bytes, after={after_bytes} bytes"
    );
}

#[test]
fn osc_9_4_parses_all_states_clamps_and_resets_on_ris() {
    let mut parser = make_parser(10, 40, 10);
    assert_eq!(parser.screen().progress(), ProgressState::Hidden);

    parser.process(b"\x1b]9;4;1;42\x07");
    assert_eq!(parser.screen().progress(), ProgressState::Normal(42));

    parser.process(b"\x1b]9;4;1;250\x07");
    assert_eq!(parser.screen().progress(), ProgressState::Normal(100));

    parser.process(b"\x1b]9;4;2;9999\x07");
    assert_eq!(parser.screen().progress(), ProgressState::Error(100));

    parser.process(b"\x1b]9;4;2;15\x1b\\");
    assert_eq!(parser.screen().progress(), ProgressState::Error(15));

    parser.process(b"\x1b]9;4;3\x07");
    assert_eq!(parser.screen().progress(), ProgressState::Indeterminate);

    parser.process(b"\x1b]9;4;4;75\x07");
    assert_eq!(parser.screen().progress(), ProgressState::Paused(75));

    parser.process(b"\x1b]9;4;4;180\x07");
    assert_eq!(parser.screen().progress(), ProgressState::Paused(100));

    // Unknown state leaves current progress unchanged
    parser.process(b"\x1b]9;4;9;50\x07");
    assert_eq!(parser.screen().progress(), ProgressState::Paused(100));

    // RIS (ESC c) resets progress to Hidden
    parser.process(b"\x1bc");
    assert_eq!(parser.screen().progress(), ProgressState::Hidden);

    // Explicit hide (state 0)
    parser.process(b"\x1b]9;4;1;60\x07");
    assert_eq!(parser.screen().progress(), ProgressState::Normal(60));
    parser.process(b"\x1b]9;4;0\x07");
    assert_eq!(parser.screen().progress(), ProgressState::Hidden);
}
