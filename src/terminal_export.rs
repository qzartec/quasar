use anyhow::{bail, Result};
use eframe::egui;
use std::path::{Path, PathBuf};

pub const MAX_EXPORT_BYTES: usize = 64 * 1024 * 1024;
pub const HTML_CSP_META: &str = r#"<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">"#;

#[allow(dead_code)]
pub mod phrases {
    pub const MENU_EXPORT_FULL_TXT: &str = "msg.d23cab316034de0d";
    pub const MENU_EXPORT_FULL_HTML: &str = "msg.213a4a7dacf2f9a4";
    pub const MENU_EXPORT_VISIBLE_TXT: &str = "msg.010cd4579f7d2df1";
    pub const MENU_EXPORT_VISIBLE_HTML: &str = "msg.9840d1046916b0bb";
    pub const LIMIT_EXCEEDED: &str = "msg.68fa403e055fcbfc";
    pub const DEFAULT_HTML_TITLE: &str = "msg.6ef667e4b8915df3";
    pub const FILTER_TXT_LABEL: &str = "msg.843eaf6aa73bc3d2";
    pub const FILTER_HTML_LABEL: &str = "msg.e6d5a68a949f33db";
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportKind {
    FullTxt,
    FullHtml,
    VisibleTxt,
    VisibleHtml,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportStats {
    pub bytes_written: usize,
    pub lines: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CellStyle {
    fg: [u8; 3],
    bg: [u8; 3],
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
}

struct ScrollbackGuard<'a> {
    screen: &'a mut vt100::Screen,
    original: usize,
}

impl<'a> ScrollbackGuard<'a> {
    fn new(screen: &'a mut vt100::Screen) -> Self {
        let original = screen.scrollback();
        Self { screen, original }
    }
}

impl Drop for ScrollbackGuard<'_> {
    fn drop(&mut self) {
        self.screen.set_scrollback(self.original);
    }
}

fn is_filtered_char(ch: char) -> bool {
    if ch == '\t' {
        return false;
    }
    ch.is_control()
        || matches!(
            ch,
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'
        )
}

fn push_checked(out: &mut String, text: &str, limit: usize) -> Result<()> {
    if out.len().saturating_add(text.len()) > limit {
        bail!("{}", crate::i18n::text(phrases::LIMIT_EXCEEDED));
    }
    out.push_str(text);
    Ok(())
}

fn push_char_checked(out: &mut String, ch: char, limit: usize) -> Result<()> {
    if out.len().saturating_add(ch.len_utf8()) > limit {
        bail!("{}", crate::i18n::text(phrases::LIMIT_EXCEEDED));
    }
    out.push(ch);
    Ok(())
}

pub fn escape_html_filtered(input: &str, out: &mut String, limit: usize) -> Result<()> {
    for ch in input.chars() {
        if is_filtered_char(ch) {
            continue;
        }
        match ch {
            '&' => push_checked(out, "&amp;", limit)?,
            '<' => push_checked(out, "&lt;", limit)?,
            '>' => push_checked(out, "&gt;", limit)?,
            '"' => push_checked(out, "&quot;", limit)?,
            '\'' => push_checked(out, "&#39;", limit)?,
            _ => push_char_checked(out, ch, limit)?,
        }
    }
    Ok(())
}

fn push_plain_filtered(input: &str, out: &mut String, limit: usize) -> Result<()> {
    for ch in input.chars() {
        if !is_filtered_char(ch) {
            push_char_checked(out, ch, limit)?;
        }
    }
    Ok(())
}

fn resolve_color(
    color: vt100::Color,
    default: [u8; 3],
    palette: &crate::theme::ColorTheme,
) -> [u8; 3] {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => [r, g, b],
        vt100::Color::Idx(index) => {
            if index < 16 {
                palette.ansi[usize::from(index)]
            } else if index >= 232 {
                [8 + (index - 232) * 10; 3]
            } else {
                let n = index - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                [level(n / 36), level(n / 6 % 6), level(n % 6)]
            }
        }
    }
}

fn cell_style(cell: &vt100::Cell, palette: &crate::theme::ColorTheme) -> CellStyle {
    let fg = resolve_color(cell.fgcolor(), palette.foreground, palette);
    let bg = resolve_color(cell.bgcolor(), palette.background, palette);
    let (fg, bg) = if cell.inverse() { (bg, fg) } else { (fg, bg) };
    CellStyle {
        fg,
        bg,
        bold: cell.bold(),
        dim: cell.dim(),
        italic: cell.italic(),
        underline: cell.underline(),
    }
}

fn format_hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

fn row_visible_end(screen: &vt100::Screen, row: u16, cols: u16, wrapped: bool) -> u16 {
    if wrapped {
        return (0..cols)
            .rev()
            .find(|&col| {
                screen.cell(row, col).is_some_and(|cell| {
                    cell.has_contents()
                        || cell.is_wide_continuation()
                        || cell.bgcolor() != vt100::Color::Default
                        || cell.inverse()
                })
            })
            .map_or(0, |col| col + 1);
    }
    (0..cols)
        .rev()
        .find(|&col| {
            screen.cell(row, col).is_some_and(|cell| {
                (cell.has_contents() && cell.contents() != " ")
                    || cell.is_wide_continuation()
                    || cell.bgcolor() != vt100::Color::Default
                    || cell.inverse()
                    || cell.underline()
            })
        })
        .map_or(0, |col| col + 1)
}

fn row_plain_end(screen: &vt100::Screen, row: u16, cols: u16, wrapped: bool) -> u16 {
    if wrapped {
        return (0..cols)
            .rev()
            .find(|&col| {
                screen
                    .cell(row, col)
                    .is_some_and(|cell| cell.has_contents() || cell.is_wide_continuation())
            })
            .map_or(0, |col| col + 1);
    }
    (0..cols)
        .rev()
        .find(|&col| {
            screen.cell(row, col).is_some_and(|cell| {
                (cell.has_contents() && cell.contents() != " ") || cell.is_wide_continuation()
            })
        })
        .map_or(0, |col| col + 1)
}

fn append_txt_row(
    screen: &vt100::Screen,
    row: u16,
    cols: u16,
    out: &mut String,
    limit: usize,
) -> Result<bool> {
    let wrapped = screen.row_wrapped(row);
    let end_col = row_plain_end(screen, row, cols, wrapped);
    let mut has_content = end_col > 0;
    for col in 0..end_col {
        let Some(cell) = screen.cell(row, col) else {
            break;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        if cell.has_contents() {
            push_plain_filtered(cell.contents(), out, limit)?;
        } else {
            push_char_checked(out, ' ', limit)?;
        }
    }
    if !wrapped {
        push_char_checked(out, '\n', limit)?;
    } else {
        has_content = true;
    }
    Ok(has_content)
}

fn open_span(
    style: CellStyle,
    default_fg: [u8; 3],
    default_bg: [u8; 3],
    out: &mut String,
    limit: usize,
) -> Result<bool> {
    let mut css = String::new();
    if style.fg != default_fg {
        css.push_str("color:");
        css.push_str(&format_hex(style.fg));
        css.push(';');
    }
    if style.bg != default_bg {
        css.push_str("background:");
        css.push_str(&format_hex(style.bg));
        css.push(';');
    }
    if style.bold {
        css.push_str("font-weight:700;");
    }
    if style.dim {
        css.push_str("opacity:0.65;");
    }
    if style.italic {
        css.push_str("font-style:italic;");
    }
    if style.underline {
        css.push_str("text-decoration:underline;");
    }
    if css.is_empty() {
        return Ok(false);
    }
    push_checked(out, "<span style=\"", limit)?;
    push_checked(out, &css, limit)?;
    push_checked(out, "\">", limit)?;
    Ok(true)
}

fn append_html_row(
    screen: &vt100::Screen,
    row: u16,
    cols: u16,
    palette: &crate::theme::ColorTheme,
    out: &mut String,
    limit: usize,
) -> Result<bool> {
    let wrapped = screen.row_wrapped(row);
    let end_col = row_visible_end(screen, row, cols, wrapped);
    let mut active_style: Option<(CellStyle, bool)> = None;

    for col in 0..end_col {
        let Some(cell) = screen.cell(row, col) else {
            break;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let style = cell_style(cell, palette);
        match active_style {
            Some((current, _)) if current == style => {}
            Some((_, was_open)) => {
                if was_open {
                    push_checked(out, "</span>", limit)?;
                }
                let opened = open_span(style, palette.foreground, palette.background, out, limit)?;
                active_style = Some((style, opened));
            }
            None => {
                let opened = open_span(style, palette.foreground, palette.background, out, limit)?;
                active_style = Some((style, opened));
            }
        }
        if cell.has_contents() {
            escape_html_filtered(cell.contents(), out, limit)?;
        } else {
            push_char_checked(out, ' ', limit)?;
        }
    }
    if let Some((_, true)) = active_style {
        push_checked(out, "</span>", limit)?;
    }
    if !wrapped {
        push_char_checked(out, '\n', limit)?;
    }
    Ok(end_col > 0 || wrapped)
}

fn for_each_full_row(
    screen: &mut vt100::Screen,
    mut visit: impl FnMut(&vt100::Screen, u16, u16) -> Result<()>,
) -> Result<()> {
    let guard = ScrollbackGuard::new(screen);
    let (rows_nz, cols_nz) = guard.screen.size();
    let rows = usize::from(rows_nz.get());
    let cols = cols_nz.get();
    guard.screen.set_scrollback(usize::MAX);
    let maximum = guard.screen.scrollback();
    let total = maximum + rows;
    let mut offset = 0usize;
    while offset < total {
        if offset <= maximum {
            guard.screen.set_scrollback(maximum - offset);
            let count = rows.min(total - offset);
            for vis_row in 0..count {
                visit(guard.screen, vis_row as u16, cols)?;
            }
            offset += count;
        } else {
            guard.screen.set_scrollback(0);
            let first_vis = offset - maximum;
            for vis_row in first_vis..rows {
                visit(guard.screen, vis_row as u16, cols)?;
            }
            offset = total;
        }
    }
    Ok(())
}

fn trim_trailing_blank_lines(text: &mut String) {
    while text.ends_with("\n\n") {
        text.pop();
    }
    if text == "\n" {
        text.clear();
    }
}

fn render_txt_with_limit(screen: &mut vt100::Screen, limit: usize) -> Result<String> {
    let mut out = String::new();
    let mut last_non_empty_len = 0usize;
    for_each_full_row(screen, |s, row, cols| {
        let non_empty = append_txt_row(s, row, cols, &mut out, limit)?;
        if non_empty {
            last_non_empty_len = out.len();
        }
        Ok(())
    })?;
    out.truncate(last_non_empty_len);
    trim_trailing_blank_lines(&mut out);
    Ok(out)
}

fn render_visible_txt_with_limit(screen: &vt100::Screen, limit: usize) -> Result<String> {
    let (rows_nz, cols_nz) = screen.size();
    let rows = rows_nz.get();
    let cols = cols_nz.get();
    let mut out = String::new();
    let mut last_non_empty_len = 0usize;
    for row in 0..rows {
        let non_empty = append_txt_row(screen, row, cols, &mut out, limit)?;
        if non_empty {
            last_non_empty_len = out.len();
        }
    }
    out.truncate(last_non_empty_len);
    trim_trailing_blank_lines(&mut out);
    Ok(out)
}

fn write_html_header(
    out: &mut String,
    palette: &crate::theme::ColorTheme,
    title: &str,
    limit: usize,
) -> Result<()> {
    let effective_title = if title.trim().is_empty() {
        crate::i18n::text(phrases::DEFAULT_HTML_TITLE)
    } else {
        title
    };
    let bg = format_hex(palette.background);
    let fg = format_hex(palette.foreground);
    push_checked(out, "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n", limit)?;
    push_checked(out, HTML_CSP_META, limit)?;
    push_checked(out, "\n<title>", limit)?;
    escape_html_filtered(effective_title, out, limit)?;
    push_checked(out, "</title>\n<style>\nhtml,body{margin:0;padding:16px;background:", limit)?;
    push_checked(out, &bg, limit)?;
    push_checked(out, ";color:", limit)?;
    push_checked(out, &fg, limit)?;
    push_checked(
        out,
        ";font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:14px;line-height:1.4;}\npre{margin:0;white-space:pre-wrap;word-break:break-word;}\n</style>\n</head>\n<body>\n<pre>",
        limit,
    )?;
    Ok(())
}

fn render_html_with_limit(
    screen: &mut vt100::Screen,
    palette: &crate::theme::ColorTheme,
    title: &str,
    limit: usize,
) -> Result<String> {
    let mut out = String::new();
    write_html_header(&mut out, palette, title, limit)?;
    let body_start = out.len();
    let mut last_non_empty_len = body_start;
    for_each_full_row(screen, |s, row, cols| {
        let non_empty = append_html_row(s, row, cols, palette, &mut out, limit)?;
        if non_empty {
            last_non_empty_len = out.len();
        }
        Ok(())
    })?;
    out.truncate(last_non_empty_len);
    push_checked(&mut out, "</pre>\n</body>\n</html>\n", limit)?;
    Ok(out)
}

fn render_visible_html_with_limit(
    screen: &vt100::Screen,
    palette: &crate::theme::ColorTheme,
    title: &str,
    limit: usize,
) -> Result<String> {
    let (rows_nz, cols_nz) = screen.size();
    let rows = rows_nz.get();
    let cols = cols_nz.get();
    let mut out = String::new();
    write_html_header(&mut out, palette, title, limit)?;
    let body_start = out.len();
    let mut last_non_empty_len = body_start;
    for row in 0..rows {
        let non_empty = append_html_row(screen, row, cols, palette, &mut out, limit)?;
        if non_empty {
            last_non_empty_len = out.len();
        }
    }
    out.truncate(last_non_empty_len);
    push_checked(&mut out, "</pre>\n</body>\n</html>\n", limit)?;
    Ok(out)
}

pub fn render_txt(screen: &mut vt100::Screen) -> Result<String> {
    render_txt_with_limit(screen, MAX_EXPORT_BYTES)
}

pub fn render_visible_txt(screen: &vt100::Screen) -> Result<String> {
    render_visible_txt_with_limit(screen, MAX_EXPORT_BYTES)
}

pub fn render_html(
    screen: &mut vt100::Screen,
    palette: &crate::theme::ColorTheme,
    title: &str,
) -> Result<String> {
    render_html_with_limit(screen, palette, title, MAX_EXPORT_BYTES)
}

pub fn render_visible_html(
    screen: &vt100::Screen,
    palette: &crate::theme::ColorTheme,
    title: &str,
) -> Result<String> {
    render_visible_html_with_limit(screen, palette, title, MAX_EXPORT_BYTES)
}

fn write_export_atomic(path: &Path, content: &str) -> Result<ExportStats> {
    let bytes = content.as_bytes();
    if bytes.len() > MAX_EXPORT_BYTES {
        bail!("{}", crate::i18n::text(phrases::LIMIT_EXCEEDED));
    }
    crate::export_file::write(path, bytes)?;
    Ok(ExportStats {
        bytes_written: bytes.len(),
        lines: content.lines().count(),
    })
}

pub fn export_txt(screen: &mut vt100::Screen, path: &Path) -> Result<ExportStats> {
    let content = render_txt(screen)?;
    write_export_atomic(path, &content)
}

pub fn export_visible_txt(screen: &vt100::Screen, path: &Path) -> Result<ExportStats> {
    let content = render_visible_txt(screen)?;
    write_export_atomic(path, &content)
}

pub fn export_html(
    screen: &mut vt100::Screen,
    palette: &crate::theme::ColorTheme,
    title: &str,
    path: &Path,
) -> Result<ExportStats> {
    let content = render_html(screen, palette, title)?;
    write_export_atomic(path, &content)
}

pub fn export_visible_html(
    screen: &vt100::Screen,
    palette: &crate::theme::ColorTheme,
    title: &str,
    path: &Path,
) -> Result<ExportStats> {
    let content = render_visible_html(screen, palette, title)?;
    write_export_atomic(path, &content)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn spawn_export_async(
    mut screen: vt100::Screen,
    kind: ExportKind,
    palette: crate::theme::ColorTheme,
    title: String,
    path: PathBuf,
    repaint_ctx: Option<egui::Context>,
) -> std::sync::mpsc::Receiver<std::result::Result<PathBuf, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let tx_err = tx.clone();
    let spawn_result = std::thread::Builder::new()
        .name("terminal-export".into())
        .spawn(move || {
            let outcome = match kind {
                ExportKind::FullTxt => export_txt(&mut screen, &path),
                ExportKind::FullHtml => export_html(&mut screen, &palette, &title, &path),
                ExportKind::VisibleTxt => export_visible_txt(&screen, &path),
                ExportKind::VisibleHtml => export_visible_html(&screen, &palette, &title, &path),
            };
            let result = match outcome {
                Ok(_) => Ok(path),
                Err(err) => Err(format!("{err:#}")),
            };
            let _ = tx.send(result);
            if let Some(ctx) = repaint_ctx {
                ctx.request_repaint();
            }
        });
    if let Err(err) = spawn_result {
        let _ = tx_err.send(Err(format!("{err:#}")));
    }
    rx
}

#[allow(dead_code)]
pub(crate) fn file_picker_request(
    kind: ExportKind,
    terminal_id: u64,
    owner: egui::ViewportId,
    initial_directory: PathBuf,
) -> crate::file_picker::Request {
    let (id_tag, suggested_name, ext, filter_label) = match kind {
        ExportKind::FullTxt => (
            "terminal-export-full-txt",
            "terminal-buffer.txt",
            "txt",
            phrases::FILTER_TXT_LABEL,
        ),
        ExportKind::FullHtml => (
            "terminal-export-full-html",
            "terminal-buffer.html",
            "html",
            phrases::FILTER_HTML_LABEL,
        ),
        ExportKind::VisibleTxt => (
            "terminal-export-vis-txt",
            "terminal-screen.txt",
            "txt",
            phrases::FILTER_TXT_LABEL,
        ),
        ExportKind::VisibleHtml => (
            "terminal-export-vis-html",
            "terminal-screen.html",
            "html",
            phrases::FILTER_HTML_LABEL,
        ),
    };
    crate::file_picker::Request {
        id: egui::Id::unique((id_tag, terminal_id)),
        owner,
        title: None,
        mode: crate::file_picker::Mode::SaveFile,
        directory: initial_directory,
        suggested_name: suggested_name.into(),
        filters: vec![crate::file_picker::Filter {
            label: filter_label,
            extensions: vec![ext.into()],
        }],
    }
}


