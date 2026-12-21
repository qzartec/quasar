use unicode_bidi::{bidi_class, BidiClass, BidiInfo, Level};
use unicode_joining_type::{get_joining_type, JoiningType};

pub struct Layout {
    rows: Vec<Option<Row>>,
}

struct Row {
    logical: Vec<u16>,
    visual: Vec<u16>,
    display: Vec<Option<String>>,
    ligatures: Vec<Option<String>>,
}

impl Layout {
    pub fn new(screen: &vt100::Screen, rows: u16, cols: u16) -> Self {
        Self {
            rows: (0..rows).map(|row| Row::new(screen, row, cols)).collect(),
        }
    }

    pub fn new_if_needed(screen: &vt100::Screen, rows: u16, cols: u16) -> Option<Self> {
        let mut layout_rows: Option<Vec<Option<Row>>> = None;
        for row in 0..rows {
            if let Some(bidi_row) = Row::new(screen, row, cols) {
                let list = layout_rows.get_or_insert_with(|| (0..rows).map(|_| None).collect());
                list[usize::from(row)] = Some(bidi_row);
            }
        }
        layout_rows.map(|rows| Self { rows })
    }

    pub fn logical(&self, row: u16, visual: u16) -> u16 {
        self.rows
            .get(usize::from(row))
            .and_then(Option::as_ref)
            .and_then(|row| row.logical.get(usize::from(visual)))
            .copied()
            .unwrap_or(visual)
    }

    pub fn visual(&self, row: u16, logical: u16) -> u16 {
        self.rows
            .get(usize::from(row))
            .and_then(Option::as_ref)
            .and_then(|row| row.visual.get(usize::from(logical)))
            .copied()
            .unwrap_or(logical)
    }

    pub fn display<'a>(&'a self, row: u16, logical: u16, original: &'a str) -> &'a str {
        self.rows
            .get(usize::from(row))
            .and_then(Option::as_ref)
            .and_then(|row| row.display.get(usize::from(logical)))
            .and_then(Option::as_deref)
            .unwrap_or(original)
    }

    pub fn ligature(&self, row: u16, logical: u16) -> Option<&str> {
        self.rows
            .get(usize::from(row))
            .and_then(Option::as_ref)?
            .ligatures
            .get(usize::from(logical))?
            .as_deref()
    }
}

impl Row {
    fn new(screen: &vt100::Screen, row: u16, cols: u16) -> Option<Self> {
        let needs_bidi = (0..cols)
            .filter_map(|col| screen.cell(row, col))
            .any(|cell| {
                !cell.contents().is_ascii()
                    && cell.contents().chars().any(|ch| {
                        matches!(
                            bidi_class(ch),
                            BidiClass::R
                                | BidiClass::AL
                                | BidiClass::AN
                                | BidiClass::RLE
                                | BidiClass::RLO
                                | BidiClass::RLI
                        )
                    })
            });
        if !needs_bidi {
            return None;
        }

        let mut text = String::new();
        let mut cells = Vec::new();
        let mut col = 0;
        while col < cols {
            let cell = screen.cell(row, col);
            let width = if col + 1 < cols && cell.is_some_and(vt100::Cell::is_wide) {
                2
            } else {
                1
            };
            cells.push((col, width, text.len()));
            match cell
                .map(vt100::Cell::contents)
                .filter(|value| !value.is_empty())
            {
                Some(value) => text.push_str(value),
                None => text.push(' '),
            }
            col += width;
        }
        let bidi = BidiInfo::new(&text, Some(Level::ltr()));
        if bidi.paragraphs.len() != 1 {
            return None;
        }
        let paragraph = &bidi.paragraphs[0];
        let resolved = bidi.reordered_levels(paragraph, paragraph.range.clone());
        let forms = shape_arabic(&text);
        let levels: Vec<_> = cells
            .iter()
            .map(|&(_, _, offset)| resolved[offset])
            .collect();
        let order = BidiInfo::reorder_visual(&levels);
        let mut display = vec![None; usize::from(cols)];
        let mut ligatures = vec![None; usize::from(cols)];
        for pair in order.windows(2) {
            let (alef, alef_width, _) = cells[pair[0]];
            let (lam, lam_width, lam_offset) = cells[pair[1]];
            if alef_width != 1 || lam_width != 1 || alef != lam + 1 {
                continue;
            }
            let Some(lam_cell) = screen.cell(row, lam) else {
                continue;
            };
            let Some(alef_cell) = screen.cell(row, alef) else {
                continue;
            };
            ligatures[usize::from(alef)] =
                lam_alef(lam_cell.contents(), alef_cell.contents(), forms[lam_offset]);
        }
        for &(column, _, start) in &cells {
            let Some(cell) = screen.cell(row, column) else {
                continue;
            };
            let original = cell.contents();
            let mut result = String::new();
            let mut changed = false;
            for (offset, ch) in original.char_indices() {
                let byte = start + offset;
                if matches!(ch, '\u{200C}' | '\u{200D}') {
                    changed = true;
                    continue;
                }
                let replacement = forms[byte]
                    .or_else(|| {
                        if resolved[byte].is_rtl() {
                            unicode_bidi_mirroring::get_mirrored(ch)
                        } else {
                            None
                        }
                    })
                    .unwrap_or(ch);
                changed |= replacement != ch;
                result.push(replacement);
            }
            if changed {
                display[usize::from(column)] = Some(result);
            }
        }
        if order.iter().copied().eq(0..cells.len()) && display.iter().all(Option::is_none) {
            return None;
        }

        let mut logical = Vec::with_capacity(usize::from(cols));
        let mut visual = vec![0; usize::from(cols)];
        for index in order {
            let (col, width, _) = cells[index];
            for source in col..col.saturating_add(width) {
                if let Some(slot) = visual.get_mut(usize::from(source)) {
                    *slot = logical.len() as u16;
                    logical.push(source);
                }
            }
        }
        Some(Self {
            logical,
            visual,
            display,
            ligatures,
        })
    }
}

fn lam_alef(lam: &str, alef: &str, lam_form: Option<char>) -> Option<String> {
    let lam_marks = lam.strip_prefix('\u{0644}')?;
    let mut alef_chars = alef.chars();
    let isolated = match alef_chars.next()? {
        '\u{0622}' => 0xFEF5,
        '\u{0623}' => 0xFEF7,
        '\u{0625}' => 0xFEF9,
        '\u{0627}' => 0xFEFB,
        _ => return None,
    };
    let alef_marks = alef_chars.as_str();
    if !lam_marks
        .chars()
        .chain(alef_marks.chars())
        .all(|ch| get_joining_type(ch) == JoiningType::Transparent)
    {
        return None;
    }
    let codepoint = match lam_form {
        Some('\u{FEDF}') => isolated,
        Some('\u{FEE0}') => isolated + 1,
        _ => return None,
    };
    let mut result = String::new();
    result.push(char::from_u32(codepoint)?);
    result.push_str(lam_marks);
    result.push_str(alef_marks);
    Some(result)
}

fn shape_arabic(text: &str) -> Vec<Option<char>> {
    use JoiningType::{
        DualJoining, JoinCausing, LeftJoining, NonJoining, RightJoining, Transparent,
    };

    let toward_previous = |kind| matches!(kind, DualJoining | RightJoining | JoinCausing);
    let toward_next = |kind| matches!(kind, DualJoining | LeftJoining | JoinCausing);
    let mut letters = text
        .char_indices()
        .map(|(offset, ch)| (offset, ch, get_joining_type(ch)))
        .filter(|&(_, _, kind)| kind != Transparent)
        .peekable();
    let mut previous = NonJoining;
    let mut forms = vec![None; text.len()];
    while let Some((offset, ch, current)) = letters.next() {
        if let Some(shapes) = crate::terminal_arabic_forms::forms(ch) {
            let joins_previous = toward_next(previous) && toward_previous(current);
            let joins_next = toward_next(current)
                && letters
                    .peek()
                    .is_some_and(|&(_, _, next)| toward_previous(next));
            let index = joins_previous as usize + 2 * joins_next as usize;
            forms[offset] = char::from_u32(shapes[index]).filter(|&form| form != '\0');
        }
        previous = current;
    }
    forms
}


