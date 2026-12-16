use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandBlockSpan {
    pub start_abs_row: usize,
    pub end_abs_row: usize,
    pub exit_code: Option<u8>,
    pub folded: bool,
}

impl CommandBlockSpan {
    pub fn hidden_line_count(&self) -> usize {
        self.end_abs_row.saturating_sub(self.start_abs_row)
    }

    pub fn format_compact_header(&self) -> String {
        let lines = self.hidden_line_count();
        let text = match self.exit_code {
            Some(code) => crate::tr_format!("msg.0207acfdc2e54646", lines = lines, code = code),
            None => crate::tr_format!("msg.c8b9e9548ce967ef", lines = lines),
        };
        if self.folded {
            text
        } else {
            text.replacen('▶', "▼", 1)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandBlockFoldState {
    folded_by_start: BTreeMap<usize, bool>,
}

impl CommandBlockFoldState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_folded(&self, start_abs_row: usize) -> bool {
        self.folded_by_start
            .get(&start_abs_row)
            .copied()
            .unwrap_or(false)
    }

    pub fn set_folded(&mut self, start_abs_row: usize, folded: bool) {
        self.folded_by_start.insert(start_abs_row, folded);
    }

    pub fn toggle(&mut self, start_abs_row: usize) {
        let next = !self.is_folded(start_abs_row);
        self.folded_by_start.insert(start_abs_row, next);
    }

    pub fn prune_before(&mut self, min_abs_row: usize) {
        self.folded_by_start = self.folded_by_start.split_off(&min_abs_row);
    }

    pub fn has_any_folded(&self) -> bool {
        self.folded_by_start.values().any(|&folded| folded)
    }

    pub fn visible_abs_rows_for_viewport(
        &self,
        view_top: usize,
        viewport_rows: usize,
        max_abs_row: usize,
        blocks: &[CommandBlockSpan],
    ) -> Vec<usize> {
        let mut out = Vec::with_capacity(viewport_rows);
        if viewport_rows == 0 || view_top > max_abs_row {
            return out;
        }
        let mut cursor = view_top;
        if let Some(block) = block_containing_row(blocks, cursor) {
            if cursor > block.start_abs_row && self.block_is_folded(block) {
                cursor = block.start_abs_row;
            }
        }
        while cursor <= max_abs_row && out.len() < viewport_rows {
            if !self.is_row_hidden(cursor, blocks) {
                out.push(cursor);
            }
            cursor = cursor.saturating_add(1);
        }
        out
    }

    pub fn block_is_folded(&self, block: &CommandBlockSpan) -> bool {
        self.folded_by_start
            .get(&block.start_abs_row)
            .copied()
            .unwrap_or(block.folded)
    }

    pub fn is_row_hidden(&self, abs_row: usize, blocks: &[CommandBlockSpan]) -> bool {
        for block in blocks {
            if abs_row > block.start_abs_row
                && abs_row <= block.end_abs_row
                && self.block_is_folded(block)
            {
                return true;
            }
        }
        false
    }

    

    

    
}

pub fn block_at_start_row(
    blocks: &[CommandBlockSpan],
    abs_row: usize,
) -> Option<&CommandBlockSpan> {
    blocks.iter().find(|block| block.start_abs_row == abs_row)
}

pub fn block_containing_row(
    blocks: &[CommandBlockSpan],
    abs_row: usize,
) -> Option<&CommandBlockSpan> {
    blocks
        .iter()
        .find(|block| abs_row >= block.start_abs_row && abs_row <= block.end_abs_row)
}

pub fn extract_command_blocks_full(
    screen: &vt100::Screen,
    fold_state: &CommandBlockFoldState,
) -> Vec<CommandBlockSpan> {
    if screen.alternate_screen() {
        return Vec::new();
    }
    let marks = screen.all_prompt_marks();
    if marks.is_empty() {
        return Vec::new();
    }
    let oldest = screen.oldest_abs_row();
    let total_rows = screen.all_rows_len();
    let total_end_abs_row = oldest.saturating_add(total_rows.saturating_sub(1));
    extract_command_blocks(&marks, total_end_abs_row, fold_state)
}

pub fn extract_command_blocks(
    marks: &[(usize, vt100::PromptMark)],
    total_end_abs_row: usize,
    fold_state: &CommandBlockFoldState,
) -> Vec<CommandBlockSpan> {
    let mut blocks = Vec::new();
    let mut active_exit_code: Option<u8> = None;
    let mut open_output_start: Option<(usize, Option<u8>)> = None;

    for &(abs_row, mark) in marks {
        if mark.is_prompt_start() {
            if let Some((start_row, exit_code)) = open_output_start.take() {
                let end_row = abs_row.saturating_sub(1);
                if end_row > start_row {
                    blocks.push(CommandBlockSpan {
                        start_abs_row: start_row,
                        end_abs_row: end_row,
                        exit_code,
                        folded: fold_state.is_folded(start_row),
                    });
                }
            }
            active_exit_code = mark.exit_code;
        }
        if mark.is_output_start() && !mark.is_prompt_after_output() {
            let exit_code = mark.exit_code.or(active_exit_code);
            open_output_start = Some((abs_row, exit_code));
        }
    }

    if let Some((start_row, exit_code)) = open_output_start {
        if total_end_abs_row > start_row {
            blocks.push(CommandBlockSpan {
                start_abs_row: start_row,
                end_abs_row: total_end_abs_row,
                exit_code,
                folded: fold_state.is_folded(start_row),
            });
        }
    }

    blocks
}


