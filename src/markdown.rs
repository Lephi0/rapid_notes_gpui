use std::ops::Range;

use gpui::{Font, Hsla, StrikethroughStyle, TextRun, UnderlineStyle, px};
use gpui_glass_ui::{editor_font, GlassPalette};

const INDENT_STEP: &str = "  ";

#[derive(Debug, Clone)]
pub struct StyledMarkdownLine {
    pub font_size: f32,
    pub runs: Vec<TextRun>,
    pub line_bg: Option<Hsla>,
}

fn plain_run(len: usize, font: Font, color: Hsla) -> TextRun {
    TextRun {
        len,
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

fn push_run(runs: &mut Vec<TextRun>, len: usize, font: Font, color: Hsla) {
    if len > 0 {
        runs.push(plain_run(len, font, color));
    }
}

/// Builds per-line GPUI `TextRun` lists with Markdown syntax styling while preserving exact
/// 1-to-1 UTF-8 byte parity with each line's slice so cursor/selection offsets remain exact.
pub fn build_markdown_lines(
    text: &str,
    font_family: &str,
    base_font_size: f32,
    palette: &GlassPalette,
    highlight_enabled: bool,
) -> Vec<StyledMarkdownLine> {
    let reg_font = editor_font(font_family, false, false);
    let bold_font = editor_font(font_family, true, false);
    let italic_font = editor_font(font_family, false, true);

    if !highlight_enabled {
        return text
            .split('\n')
            .map(|raw_line| {
                let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
                let runs = if line.is_empty() {
                    Vec::new()
                } else {
                    vec![plain_run(line.len(), reg_font.clone(), palette.primary_text)]
                };
                StyledMarkdownLine {
                    font_size: base_font_size,
                    runs,
                    line_bg: None,
                }
            })
            .collect();
    }

    let mut out = Vec::new();
    let mut in_code_fence = false;

    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim_start();
        let leading_len = line.len() - trimmed.len();
        let mut runs = Vec::new();

        if trimmed.starts_with("```") {
            if !line.is_empty() {
                runs.push(TextRun {
                    len: line.len(),
                    font: reg_font.clone(),
                    color: palette.syntax_muted,
                    background_color: Some(palette.code_bg),
                    underline: None,
                    strikethrough: None,
                });
            }
            out.push(StyledMarkdownLine {
                font_size: (base_font_size * 0.92).max(9.0),
                runs,
                line_bg: Some(palette.code_bg),
            });
            in_code_fence = !in_code_fence;
            continue;
        }

        if in_code_fence {
            if !line.is_empty() {
                runs.push(TextRun {
                    len: line.len(),
                    font: reg_font.clone(),
                    color: palette.secondary_text,
                    background_color: Some(palette.code_bg),
                    underline: None,
                    strikethrough: None,
                });
            }
            out.push(StyledMarkdownLine {
                font_size: (base_font_size * 0.94).max(9.0),
                runs,
                line_bg: Some(palette.code_bg),
            });
            continue;
        }

        if let Some(prefix_len) = heading_prefix_len(trimmed) {
            let hashes = trimmed[..prefix_len].trim_end().len();
            let scale = match hashes {
                1 => 1.22,
                2 => 1.14,
                _ => 1.07,
            };
            let h_size = (base_font_size * scale).round();
            push_run(&mut runs, leading_len, bold_font.clone(), palette.primary_text);
            push_run(&mut runs, prefix_len, reg_font.clone(), palette.syntax_muted);
            append_inline_markdown(
                &mut runs,
                &trimmed[prefix_len..],
                font_family,
                palette,
                true,
                palette.primary_text,
            );
            out.push(StyledMarkdownLine {
                font_size: h_size,
                runs,
                line_bg: None,
            });
            continue;
        }

        if is_horizontal_rule(trimmed) {
            push_run(&mut runs, line.len(), reg_font.clone(), palette.syntax_muted);
            out.push(StyledMarkdownLine {
                font_size: base_font_size,
                runs,
                line_bg: None,
            });
            continue;
        }

        if trimmed.starts_with('>') {
            let prefix_len = if trimmed.starts_with("> ") { 2 } else { 1 };
            push_run(&mut runs, leading_len, reg_font.clone(), palette.primary_text);
            push_run(&mut runs, prefix_len, bold_font.clone(), palette.accent_fill);
            push_run(
                &mut runs,
                trimmed.len().saturating_sub(prefix_len),
                italic_font.clone(),
                palette.secondary_text,
            );
            out.push(StyledMarkdownLine {
                font_size: base_font_size,
                runs,
                line_bg: None,
            });
            continue;
        }

        if let Some((marker_len, checked)) = checklist_prefix_len(trimmed) {
            push_run(&mut runs, leading_len, reg_font.clone(), palette.primary_text);
            let marker_color = if checked {
                palette.success_text
            } else {
                palette.accent_text
            };
            push_run(&mut runs, marker_len, bold_font.clone(), marker_color);
            let text_color = if checked {
                palette.muted_text
            } else {
                palette.primary_text
            };
            append_inline_markdown(
                &mut runs,
                &trimmed[marker_len..],
                font_family,
                palette,
                false,
                text_color,
            );
            out.push(StyledMarkdownLine {
                font_size: base_font_size,
                runs,
                line_bg: None,
            });
            continue;
        }

        if let Some(marker_len) = list_prefix_len(trimmed) {
            push_run(&mut runs, leading_len, reg_font.clone(), palette.primary_text);
            push_run(&mut runs, marker_len, bold_font.clone(), palette.accent_text);
            append_inline_markdown(
                &mut runs,
                &trimmed[marker_len..],
                font_family,
                palette,
                false,
                palette.primary_text,
            );
            out.push(StyledMarkdownLine {
                font_size: base_font_size,
                runs,
                line_bg: None,
            });
            continue;
        }

        append_inline_markdown(
            &mut runs,
            line,
            font_family,
            palette,
            false,
            palette.primary_text,
        );
        out.push(StyledMarkdownLine {
            font_size: base_font_size,
            runs,
            line_bg: None,
        });
    }

    out
}

fn heading_prefix_len(trimmed: &str) -> Option<usize> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
        Some(hashes + 1)
    } else {
        None
    }
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    if trimmed.len() < 3 {
        return false;
    }
    let first = trimmed.as_bytes()[0];
    matches!(first, b'-' | b'*' | b'_')
        && trimmed
            .bytes()
            .filter(|&b| b != b' ')
            .all(|b| b == first)
        && trimmed.bytes().filter(|&b| b == first).count() >= 3
}

fn checklist_prefix_len(trimmed: &str) -> Option<(usize, bool)> {
    for prefix in ["- [ ] ", "* [ ] "] {
        if trimmed.starts_with(prefix) {
            return Some((prefix.len(), false));
        }
    }
    for prefix in ["- [x] ", "- [X] ", "* [x] ", "* [X] "] {
        if trimmed.starts_with(prefix) {
            return Some((prefix.len(), true));
        }
    }
    if matches!(trimmed, "- [ ]" | "* [ ]") {
        return Some((5, false));
    }
    if matches!(trimmed, "- [x]" | "- [X]" | "* [x]" | "* [X]") {
        return Some((5, true));
    }
    None
}

fn list_prefix_len(trimmed: &str) -> Option<usize> {
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
        return Some(2);
    }
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && trimmed[digits..].starts_with(". ") {
        return Some(digits + 2);
    }
    None
}

/// Returns `true` if `line` (with optional leading whitespace) starts with a list or checklist marker.
pub fn is_list_or_checklist_line(line: &str) -> bool {
    let trimmed = line.trim_start_matches([' ', '\t']);
    checklist_prefix_len(trimmed).is_some() || list_prefix_len(trimmed).is_some()
}

fn append_inline_markdown(
    runs: &mut Vec<TextRun>,
    line: &str,
    font_family: &str,
    palette: &GlassPalette,
    force_bold: bool,
    base_color: Hsla,
) {
    let reg_font = editor_font(font_family, false, false);
    let bold_font = editor_font(font_family, true, false);
    let italic_font = editor_font(font_family, false, true);
    let base_font = if force_bold {
        bold_font.clone()
    } else {
        reg_font.clone()
    };

    let mut i = 0;
    while i < line.len() {
        let rest = &line[i..];

        if rest.starts_with('`') {
            if let Some(end_rel) = rest[1..].find('`') {
                let code_end = i + 1 + end_rel + 1;
                push_run(runs, 1, reg_font.clone(), palette.syntax_muted);
                let inner_len = (code_end - 1) - (i + 1);
                if inner_len > 0 {
                    runs.push(TextRun {
                        len: inner_len,
                        font: reg_font.clone(),
                        color: palette.primary_text,
                        background_color: Some(palette.code_bg),
                        underline: None,
                        strikethrough: None,
                    });
                }
                push_run(runs, 1, reg_font.clone(), palette.syntax_muted);
                i = code_end;
                continue;
            }
        }

        if rest.starts_with("**") && rest.len() > 4 {
            if let Some(end_rel) = rest[2..].find("**") {
                if end_rel > 0 {
                    let end = i + 2 + end_rel + 2;
                    push_run(runs, 2, reg_font.clone(), palette.syntax_muted);
                    push_run(runs, end - 2 - (i + 2), bold_font.clone(), base_color);
                    push_run(runs, 2, reg_font.clone(), palette.syntax_muted);
                    i = end;
                    continue;
                }
            }
        }

        if rest.starts_with("~~") && rest.len() > 4 {
            if let Some(end_rel) = rest[2..].find("~~") {
                if end_rel > 0 {
                    let end = i + 2 + end_rel + 2;
                    push_run(runs, 2, reg_font.clone(), palette.syntax_muted);
                    let inner_len = end - 2 - (i + 2);
                    if inner_len > 0 {
                        runs.push(TextRun {
                            len: inner_len,
                            font: base_font.clone(),
                            color: palette.muted_text,
                            background_color: None,
                            underline: None,
                            strikethrough: Some(StrikethroughStyle {
                                thickness: px(1.0),
                                color: Some(palette.muted_text),
                            }),
                        });
                    }
                    push_run(runs, 2, reg_font.clone(), palette.syntax_muted);
                    i = end;
                    continue;
                }
            }
        }

        if rest.starts_with('*') && !rest.starts_with("**") && rest.len() > 2 {
            if let Some(end_rel) = rest[1..].find('*') {
                if end_rel > 0 {
                    let end = i + 1 + end_rel + 1;
                    push_run(runs, 1, reg_font.clone(), palette.syntax_muted);
                    push_run(runs, end - 1 - (i + 1), italic_font.clone(), base_color);
                    push_run(runs, 1, reg_font.clone(), palette.syntax_muted);
                    i = end;
                    continue;
                }
            }
        }

        if rest.starts_with('[') {
            if let Some(close_bracket) = rest.find("](") {
                if !rest[1..close_bracket].contains(['[', ']']) {
                    if let Some(close_paren_rel) = rest[close_bracket + 2..].find(')') {
                        let label_start = i + 1;
                        let label_end = i + close_bracket;
                        let url_start = label_end + 2;
                        let url_end = url_start + close_paren_rel;
                        push_run(runs, label_start - i, reg_font.clone(), palette.syntax_muted);
                        let label_len = label_end - label_start;
                        if label_len > 0 {
                            runs.push(TextRun {
                                len: label_len,
                                font: base_font.clone(),
                                color: palette.link_text,
                                background_color: None,
                                underline: Some(UnderlineStyle {
                                    thickness: px(1.0),
                                    color: Some(palette.link_text),
                                    wavy: false,
                                }),
                                strikethrough: None,
                            });
                        }
                        push_run(
                            runs,
                            (url_end + 1) - label_end,
                            reg_font.clone(),
                            palette.syntax_muted,
                        );
                        i = url_end + 1;
                        continue;
                    }
                }
            }
        }

        if rest.starts_with("https://") || rest.starts_with("http://") {
            let url_len = rest
                .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '>'))
                .unwrap_or(rest.len());
            if url_len > 0 {
                runs.push(TextRun {
                    len: url_len,
                    font: base_font.clone(),
                    color: palette.link_text,
                    background_color: None,
                    underline: Some(UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(palette.link_text),
                        wavy: false,
                    }),
                    strikethrough: None,
                });
            }
            i += url_len;
            continue;
        }

        let Some(first_ch) = rest.chars().next() else {
            break;
        };
        let first_len = first_ch.len_utf8();
        let next_trigger = rest[first_len..]
            .char_indices()
            .find(|&(_, c)| matches!(c, '`' | '*' | '~' | '[' | 'h'))
            .map_or(line.len(), |(offset, _)| i + first_len + offset);

        push_run(runs, next_trigger - i, base_font.clone(), base_color);
        i = next_trigger;
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map_or(s.len(), |(b, _)| b)
}

fn byte_to_char_idx(s: &str, byte_idx: usize) -> usize {
    let clamped = clamp_byte_to_char_boundary(s, byte_idx);
    s[..clamped].chars().count()
}

fn clamp_byte_to_char_boundary(s: &str, mut byte_idx: usize) -> usize {
    byte_idx = byte_idx.min(s.len());
    while byte_idx > 0 && !s.is_char_boundary(byte_idx) {
        byte_idx -= 1;
    }
    byte_idx
}

fn line_outdent_bytes(line: &str) -> usize {
    if line.starts_with('\t') {
        1
    } else {
        line.bytes()
            .take(INDENT_STEP.len())
            .take_while(|b| *b == b' ')
            .count()
    }
}

fn line_starts_in_range(content: &str, range: &Range<usize>) -> Vec<usize> {
    let start = clamp_byte_to_char_boundary(content, range.start);
    let end = clamp_byte_to_char_boundary(content, range.end).max(start);
    let first_line_start = content[..start].rfind('\n').map_or(0, |p| p + 1);
    let mut starts = vec![first_line_start];
    if end > start {
        // Ignore a trailing newline so full-line selections don't include the following empty/unrelated line.
        let effective_end = if content.as_bytes()[end - 1] == b'\n' {
            end - 1
        } else {
            end
        };
        let mut search_from = first_line_start;
        while let Some(rel) = content[search_from..effective_end].find('\n') {
            let next_start = search_from + rel + 1;
            if next_start <= effective_end {
                starts.push(next_start);
            }
            search_from = next_start;
        }
    }
    starts
}

/// Smart Enter continuation for lists and checklists.
/// Returns `Some(new_cursor_char_idx)` if handled (caller should NOT insert plain Enter again).
pub fn handle_smart_enter(content: &mut String, cursor_char_idx: usize) -> Option<usize> {
    let cursor_byte = char_to_byte_idx(content, cursor_char_idx);
    let line_start = content[..cursor_byte].rfind('\n').map_or(0, |p| p + 1);
    let before_cursor = &content[line_start..cursor_byte];
    let after_on_line = content[cursor_byte..]
        .find('\n')
        .map_or(&content[cursor_byte..], |p| &content[cursor_byte..cursor_byte + p]);

    let leading_spaces: String = before_cursor
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let trimmed = &before_cursor[leading_spaces.len()..];

    let (prefix_len, next_prefix) = if let Some((6, _)) = checklist_prefix_len(trimmed) {
        let bullet = &trimmed[..1];
        (6usize, format!("{leading_spaces}{bullet} [ ] "))
    } else if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
        let bullet = &trimmed[..1];
        (2usize, format!("{leading_spaces}{bullet} "))
    } else {
        let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && trimmed[digits..].starts_with(". ") {
            let num: usize = trimmed[..digits].parse().unwrap_or(1);
            (digits + 2, format!("{leading_spaces}{}. ", num + 1))
        } else {
            return None;
        }
    };

    if trimmed.len() == prefix_len && after_on_line.trim().is_empty() {
        let line_end = line_start + before_cursor.len() + after_on_line.len();
        let outdent_bytes = if leading_spaces.ends_with('\t') {
            1
        } else {
            leading_spaces
                .bytes()
                .rev()
                .take_while(|b| *b == b' ')
                .take(INDENT_STEP.len())
                .count()
        };
        if outdent_bytes > 0 {
            if !after_on_line.is_empty() {
                content.replace_range(cursor_byte..line_end, "");
            }
            let indent_end = line_start + leading_spaces.len();
            content.replace_range(indent_end - outdent_bytes..indent_end, "");
            return Some(byte_to_char_idx(content, cursor_byte - outdent_bytes));
        }

        content.replace_range(line_start..line_end, "");
        return Some(byte_to_char_idx(content, line_start));
    }

    let insertion = format!("\n{next_prefix}");
    content.insert_str(cursor_byte, &insertion);
    let new_byte = cursor_byte + insertion.len();
    Some(byte_to_char_idx(content, new_byte))
}

/// Converts a second space typed immediately after a list or checklist prefix
/// into a 2-space leading sublist indent. Returns the updated byte cursor offset.
pub fn handle_double_space_sublist(content: &mut String, cursor_byte: usize) -> Option<usize> {
    let cursor_byte = clamp_byte_to_char_boundary(content, cursor_byte);
    let line_start = content[..cursor_byte].rfind('\n').map_or(0, |p| p + 1);
    let before_cursor = &content[line_start..cursor_byte];

    let leading_len = before_cursor
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    let trimmed = &before_cursor[leading_len..];

    let prefix_len = match checklist_prefix_len(trimmed) {
        Some((6, _)) => 6,
        _ => list_prefix_len(trimmed)?,
    };

    if trimmed.len() == prefix_len + 1 && trimmed.as_bytes()[prefix_len] == b' ' {
        content.replace_range(cursor_byte - 1..cursor_byte, "");
        content.insert_str(line_start, INDENT_STEP);
        return Some(cursor_byte - 1 + INDENT_STEP.len());
    }

    None
}

/// Indents all lines touched by `range` by 2 spaces and returns the adjusted byte selection range.
pub fn indent_lines(content: &mut String, range: Range<usize>) -> Range<usize> {
    let start = clamp_byte_to_char_boundary(content, range.start);
    let end = clamp_byte_to_char_boundary(content, range.end).max(start);
    let orig_range = start..end;
    let starts = line_starts_in_range(content, &orig_range);

    for &line_start in starts.iter().rev() {
        content.insert_str(line_start, INDENT_STEP);
    }

    let step = INDENT_STEP.len();
    if orig_range.is_empty() {
        let new_pos = start + step;
        new_pos..new_pos
    } else {
        let new_start = if start > starts[0] { start + step } else { start };
        let new_end = end + starts.len() * step;
        new_start..new_end
    }
}

/// Outdents all lines touched by `range` by 1 tab or up to 2 spaces, returning the adjusted range.
pub fn outdent_lines(content: &mut String, range: Range<usize>) -> Range<usize> {
    let start = clamp_byte_to_char_boundary(content, range.start);
    let end = clamp_byte_to_char_boundary(content, range.end).max(start);
    let orig_range = start..end;
    let starts = line_starts_in_range(content, &orig_range);

    let removals: Vec<(usize, usize)> = starts
        .iter()
        .map(|&line_start| (line_start, line_outdent_bytes(&content[line_start..])))
        .collect();

    let removed_before = |pos: usize| -> usize {
        removals
            .iter()
            .map(|&(line_start, rem)| rem.min(pos.saturating_sub(line_start)))
            .sum()
    };

    let new_start = start - removed_before(start);
    let new_end = if orig_range.is_empty() {
        new_start
    } else {
        (end - removed_before(end)).max(new_start)
    };

    for &(line_start, rem) in removals.iter().rev() {
        if rem > 0 {
            content.replace_range(line_start..line_start + rem, "");
        }
    }

    new_start..new_end
}

/// Toggles `- [ ] ` <-> `- [x] ` (including `* ` bullets and bare end-of-line checkboxes)
/// on the cursor's current line, or adds `- [ ] ` if plain text.
pub fn toggle_checklist_at_cursor(content: &mut String, cursor_char_idx: usize) -> usize {
    let cursor_byte = char_to_byte_idx(content, cursor_char_idx);
    let line_start = content[..cursor_byte].rfind('\n').map_or(0, |p| p + 1);
    let line_end = content[cursor_byte..]
        .find('\n')
        .map_or(content.len(), |p| cursor_byte + p);
    let line = content[line_start..line_end].to_string();
    let indent_len = line.len() - line.trim_start().len();
    let indent = &line[..indent_len];
    let rest = &line[indent_len..];

    let (replacement, byte_delta): (String, isize) =
        if let Some((prefix_len, checked)) = checklist_prefix_len(rest) {
            let bullet = &rest[..1];
            let mark = if checked { ' ' } else { 'x' };
            let sep = if prefix_len == 6 { " " } else { "" };
            let after = &rest[prefix_len..];
            (format!("{indent}{bullet} [{mark}]{sep}{after}"), 0)
        } else if let Some(after) = rest.strip_prefix("- ") {
            (format!("{indent}- [ ] {after}"), 4)
        } else if let Some(after) = rest.strip_prefix("* ") {
            (format!("{indent}- [ ] {after}"), 4)
        } else {
            (format!("{indent}- [ ] {rest}"), 6)
        };

    content.replace_range(line_start..line_end, &replacement);
    let new_byte = ((cursor_byte as isize + byte_delta).max(line_start as isize)) as usize;
    byte_to_char_idx(content, new_byte.min(content.len()))
}

/// Wraps `[start_char, end_char]` (or inserts empty delimiters at cursor) with `prefix`/`suffix`.
pub fn wrap_selection(
    content: &mut String,
    start_char: usize,
    end_char: usize,
    prefix: &str,
    suffix: &str,
) -> (usize, usize) {
    let (a, b) = if start_char <= end_char {
        (start_char, end_char)
    } else {
        (end_char, start_char)
    };
    let start_byte = char_to_byte_idx(content, a);
    let end_byte = char_to_byte_idx(content, b);

    if a == b {
        let both = format!("{prefix}{suffix}");
        content.insert_str(start_byte, &both);
        let inner = a + prefix.chars().count();
        (inner, inner)
    } else {
        let selected = content[start_byte..end_byte].to_string();
        let replaced = format!("{prefix}{selected}{suffix}");
        content.replace_range(start_byte..end_byte, &replaced);
        let p_chars = prefix.chars().count();
        (a + p_chars, b + p_chars)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChecklistBoxSpan {
    pub line_idx: usize,
    pub box_start_char: usize,
    pub box_end_char: usize,
    pub after_prefix_char: usize,
    pub state_byte: usize,
    pub checked: bool,
    /// Byte offset of `[` within this line (relative to line start).
    pub box_start_in_line_byte: usize,
    /// Byte offset immediately after `]` within this line (relative to line start).
    pub box_end_in_line_byte: usize,
}

/// Finds all Markdown task-list checkboxes outside fenced code blocks in `content`.
pub fn find_checklist_boxes(content: &str) -> Vec<ChecklistBoxSpan> {
    let mut boxes = Vec::new();
    let mut in_code_fence = false;
    let mut line_start_byte = 0usize;
    let mut line_start_char = 0usize;

    for (line_idx, raw_line) in content.split_inclusive('\n').enumerate() {
        let cur_byte = line_start_byte;
        let cur_char = line_start_char;
        line_start_byte += raw_line.len();
        line_start_char += raw_line.chars().count();

        let line_body = raw_line
            .strip_suffix("\r\n")
            .or_else(|| raw_line.strip_suffix('\n'))
            .unwrap_or(raw_line);
        let trimmed = line_body.trim_start();
        let leading_bytes = line_body.len() - trimmed.len();
        let leading_chars = line_body[..leading_bytes].chars().count();

        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence {
            continue;
        }

        if let Some((prefix_len, checked)) = checklist_prefix_len(trimmed) {
            let box_start_char = cur_char + leading_chars + 2;
            let box_start_in_line_byte = leading_bytes + 2;
            boxes.push(ChecklistBoxSpan {
                line_idx,
                box_start_char,
                box_end_char: box_start_char + 3,
                after_prefix_char: cur_char + leading_chars + prefix_len,
                state_byte: cur_byte + leading_bytes + 3,
                checked,
                box_start_in_line_byte,
                box_end_in_line_byte: box_start_in_line_byte + 3,
            });
        }
    }

    boxes
}

/// Toggles the ASCII state byte (`' '` <-> `'x'`, or `'X'` -> `' '`) inside `[...]` at `state_byte`.
pub fn toggle_checklist_box_at_byte(content: &mut String, state_byte: usize) -> bool {
    let bytes = content.as_bytes();
    if state_byte == 0 || state_byte + 1 >= bytes.len() {
        return false;
    }
    if bytes[state_byte - 1] != b'[' || bytes[state_byte + 1] != b']' {
        return false;
    }
    let replacement = match bytes[state_byte] {
        b' ' => "x",
        b'x' | b'X' => " ",
        _ => return false,
    };
    content.replace_range(state_byte..state_byte + 1, replacement);
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineFormat {
    Bold,
    Italic,
    Strikethrough,
    InlineCode,
}

impl InlineFormat {
    pub fn delimiter(self) -> &'static str {
        match self {
            Self::Bold => "**",
            Self::Italic => "*",
            Self::Strikethrough => "~~",
            Self::InlineCode => "`",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockFormat {
    Heading1,
    Heading2,
    Heading3,
    BulletList,
    NumberedList,
    Checklist,
    Blockquote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SelectionFormatState {
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub inline_code: bool,
    pub heading_level: Option<u8>,
    pub bullet_list: bool,
    pub numbered_list: bool,
    pub checklist: bool,
    pub blockquote: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParsedBlockKind {
    Heading(u8),
    Checklist,
    BulletList,
    NumberedList,
    Blockquote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ParsedBlockPrefix {
    kind: ParsedBlockKind,
    prefix_len: usize,
}

fn parse_block_prefix(trimmed: &str) -> Option<ParsedBlockPrefix> {
    if let Some(prefix_len) = heading_prefix_len(trimmed) {
        let level = (prefix_len - 1) as u8;
        return Some(ParsedBlockPrefix {
            kind: ParsedBlockKind::Heading(level),
            prefix_len,
        });
    }
    if let Some((prefix_len, _)) = checklist_prefix_len(trimmed) {
        return Some(ParsedBlockPrefix {
            kind: ParsedBlockKind::Checklist,
            prefix_len,
        });
    }
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
        return Some(ParsedBlockPrefix {
            kind: ParsedBlockKind::BulletList,
            prefix_len: 2,
        });
    }
    if let Some(prefix_len) = list_prefix_len(trimmed) {
        return Some(ParsedBlockPrefix {
            kind: ParsedBlockKind::NumberedList,
            prefix_len,
        });
    }
    if trimmed.starts_with('>') {
        let prefix_len = if trimmed.starts_with("> ") { 2 } else { 1 };
        return Some(ParsedBlockPrefix {
            kind: ParsedBlockKind::Blockquote,
            prefix_len,
        });
    }
    None
}

fn line_ranges_in_selection(content: &str, range: &Range<usize>) -> Vec<(usize, usize)> {
    line_starts_in_range(content, range)
        .into_iter()
        .map(|line_start| {
            let mut line_end = content[line_start..]
                .find('\n')
                .map_or(content.len(), |p| line_start + p);
            if line_end > line_start && content.as_bytes()[line_end - 1] == b'\r' {
                line_end -= 1;
            }
            (line_start, line_end)
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
struct InlineSpan {
    line_start: usize,
    line_end: usize,
    start: usize,
    end: usize,
}

fn extract_inline_spans(content: &str, range: &Range<usize>) -> Vec<InlineSpan> {
    let orig_start = clamp_byte_to_char_boundary(content, range.start);
    let orig_end = clamp_byte_to_char_boundary(content, range.end).max(orig_start);
    let mut spans = Vec::new();

    for (line_start, line_end) in line_ranges_in_selection(content, &(orig_start..orig_end)) {
        let mut s = orig_start.max(line_start);
        let mut e = orig_end.min(line_end);
        if s >= e {
            continue;
        }

        let line = &content[line_start..line_end];
        let leading_len = line
            .bytes()
            .take_while(|&b| b == b' ' || b == b'\t')
            .count();
        let prefix_len = parse_block_prefix(&line[leading_len..]).map_or(0, |p| p.prefix_len);
        let content_start = line_start + leading_len + prefix_len;
        if s < content_start && e > content_start {
            s = content_start;
        }

        let lead_ws = content[s..e]
            .bytes()
            .take_while(|&b| b == b' ' || b == b'\t')
            .count();
        s += lead_ws;
        let trail_ws = content[s..e]
            .bytes()
            .rev()
            .take_while(|&b| b == b' ' || b == b'\t')
            .count();
        e = e.saturating_sub(trail_ws);

        if s < e {
            spans.push(InlineSpan {
                line_start,
                line_end,
                start: s,
                end: e,
            });
        }
    }

    spans
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatchedInlineDelim {
    Outer {
        left_start: usize,
        left_end: usize,
        right_start: usize,
        right_end: usize,
    },
    Inner {
        left_start: usize,
        left_end: usize,
        right_start: usize,
        right_end: usize,
    },
}

fn has_star_run(s: &str, min_len_or_odd: bool) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'*' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'*' {
                i += 1;
            }
            let run = i - start;
            if min_len_or_odd {
                if run >= 2 {
                    return true;
                }
            } else if run % 2 == 1 {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

fn match_inline_delimiters(
    content: &str,
    span: InlineSpan,
    format: InlineFormat,
) -> Option<MatchedInlineDelim> {
    let s = span.start;
    let e = span.end;
    let ls = span.line_start;
    let le = span.line_end;

    match format {
        InlineFormat::Bold | InlineFormat::Italic => {
            let dlen = format.delimiter().len();
            let left_outer = content[ls..s]
                .bytes()
                .rev()
                .take_while(|&b| b == b'*')
                .count();
            let right_outer = content[e..le]
                .bytes()
                .take_while(|&b| b == b'*')
                .count();
            let left_inner = content[s..e]
                .bytes()
                .take_while(|&b| b == b'*')
                .count();
            let right_inner = content[s..e]
                .bytes()
                .rev()
                .take_while(|&b| b == b'*')
                .count();

            let check_bold = matches!(format, InlineFormat::Bold);
            let outer_counts_match = if check_bold {
                left_outer >= 2 && right_outer >= 2
            } else {
                left_outer % 2 == 1 && right_outer % 2 == 1
            };
            if outer_counts_match
                && left_inner == 0
                && right_inner == 0
                && !has_star_run(&content[s..e], check_bold)
            {
                return Some(MatchedInlineDelim::Outer {
                    left_start: s - dlen,
                    left_end: s,
                    right_start: e,
                    right_end: e + dlen,
                });
            }

            let inner_counts_match = if check_bold {
                left_inner >= 2 && right_inner >= 2
            } else {
                left_inner % 2 == 1 && right_inner % 2 == 1
            };
            if inner_counts_match
                && left_outer == 0
                && right_outer == 0
                && e - s > 2 * dlen
                && !has_star_run(&content[s + dlen..e - dlen], check_bold)
            {
                return Some(MatchedInlineDelim::Inner {
                    left_start: s,
                    left_end: s + dlen,
                    right_start: e - dlen,
                    right_end: e,
                });
            }
            None
        }
        InlineFormat::Strikethrough | InlineFormat::InlineCode => {
            let delim = format.delimiter();
            let dlen = delim.len();
            if content[ls..s].ends_with(delim)
                && content[e..le].starts_with(delim)
                && !content[s..e].contains(delim)
            {
                return Some(MatchedInlineDelim::Outer {
                    left_start: s - dlen,
                    left_end: s,
                    right_start: e,
                    right_end: e + dlen,
                });
            }
            if e - s > 2 * dlen
                && content[s..e].starts_with(delim)
                && content[s..e].ends_with(delim)
                && !content[s + dlen..e - dlen].contains(delim)
            {
                return Some(MatchedInlineDelim::Inner {
                    left_start: s,
                    left_end: s + dlen,
                    right_start: e - dlen,
                    right_end: e,
                });
            }
            None
        }
    }
}

/// Detects active inline and block Markdown formatting across `range`.
pub fn detect_selection_formats(content: &str, range: Range<usize>) -> SelectionFormatState {
    let start = clamp_byte_to_char_boundary(content, range.start);
    let end = clamp_byte_to_char_boundary(content, range.end).max(start);
    let mut state = SelectionFormatState::default();

    let spans = extract_inline_spans(content, &(start..end));
    if !spans.is_empty() {
        state.bold = spans
            .iter()
            .all(|&sp| match_inline_delimiters(content, sp, InlineFormat::Bold).is_some());
        state.italic = spans
            .iter()
            .all(|&sp| match_inline_delimiters(content, sp, InlineFormat::Italic).is_some());
        state.strikethrough = spans
            .iter()
            .all(|&sp| match_inline_delimiters(content, sp, InlineFormat::Strikethrough).is_some());
        state.inline_code = spans
            .iter()
            .all(|&sp| match_inline_delimiters(content, sp, InlineFormat::InlineCode).is_some());
    }

    let line_ranges = line_ranges_in_selection(content, &(start..end));
    let non_blank: Vec<(usize, usize)> = line_ranges
        .iter()
        .copied()
        .filter(|&(ls, le)| !content[ls..le].trim().is_empty())
        .collect();
    let target_lines = if non_blank.is_empty() {
        line_ranges
    } else {
        non_blank
    };

    if !target_lines.is_empty() {
        let mut kinds = target_lines.iter().map(|&(ls, le)| {
            let line = &content[ls..le];
            let indent_len = line
                .bytes()
                .take_while(|&b| b == b' ' || b == b'\t')
                .count();
            parse_block_prefix(&line[indent_len..]).map(|p| p.kind)
        });
        if let Some(Some(first_kind)) = kinds.next()
            && kinds.all(|k| k == Some(first_kind))
        {
            match first_kind {
                ParsedBlockKind::Heading(level) if (1..=3).contains(&level) => {
                    state.heading_level = Some(level);
                }
                ParsedBlockKind::Heading(_) => {}
                ParsedBlockKind::BulletList => state.bullet_list = true,
                ParsedBlockKind::NumberedList => state.numbered_list = true,
                ParsedBlockKind::Checklist => state.checklist = true,
                ParsedBlockKind::Blockquote => state.blockquote = true,
            }
        }
    }

    state
}

fn remap_pos_after_edit(pos_val: usize, edit_pos: usize, old_len: usize, new_len: usize, is_end: bool) -> usize {
    let delta = new_len as isize - old_len as isize;
    if pos_val < edit_pos {
        pos_val
    } else if pos_val == edit_pos {
        if old_len == 0 && is_end {
            edit_pos + new_len
        } else {
            pos_val
        }
    } else if pos_val >= edit_pos + old_len {
        (pos_val as isize + delta).max(0) as usize
    } else {
        edit_pos + new_len
    }
}

/// Toggles an inline Markdown format on `range` and returns the updated byte selection range.
pub fn toggle_inline_format(
    content: &mut String,
    range: Range<usize>,
    format: InlineFormat,
) -> Range<usize> {
    let orig_start = clamp_byte_to_char_boundary(content, range.start);
    let orig_end = clamp_byte_to_char_boundary(content, range.end).max(orig_start);
    let delim = format.delimiter();
    let dlen = delim.len();

    if orig_start == orig_end {
        let both = format!("{delim}{delim}");
        content.insert_str(orig_start, &both);
        let cursor = orig_start + dlen;
        return cursor..cursor;
    }

    let spans = extract_inline_spans(content, &(orig_start..orig_end));
    if spans.is_empty() {
        return orig_start..orig_end;
    }

    let matches: Vec<Option<MatchedInlineDelim>> = spans
        .iter()
        .map(|&sp| match_inline_delimiters(content, sp, format))
        .collect();
    let all_active = matches.iter().all(|m| m.is_some());
    let single_exact = spans.len() == 1 && orig_start == spans[0].start && orig_end == spans[0].end;

    if single_exact {
        let sp = spans[0];
        if all_active {
            match matches[0].unwrap() {
                MatchedInlineDelim::Outer {
                    left_start,
                    left_end,
                    right_start,
                    right_end,
                } => {
                    content.replace_range(right_start..right_end, "");
                    content.replace_range(left_start..left_end, "");
                    let ns = clamp_byte_to_char_boundary(content, sp.start - dlen);
                    let ne = clamp_byte_to_char_boundary(content, sp.end - dlen).max(ns);
                    return ns..ne;
                }
                MatchedInlineDelim::Inner {
                    left_start,
                    left_end,
                    right_start,
                    right_end,
                } => {
                    content.replace_range(right_start..right_end, "");
                    content.replace_range(left_start..left_end, "");
                    let ns = clamp_byte_to_char_boundary(content, sp.start);
                    let ne = clamp_byte_to_char_boundary(content, sp.end - 2 * dlen).max(ns);
                    return ns..ne;
                }
            }
        } else {
            let had_boundary_star = matches!(format, InlineFormat::Bold | InlineFormat::Italic)
                && (content[sp.start..sp.end].starts_with('*')
                    || content[sp.start..sp.end].ends_with('*'));
            content.insert_str(sp.end, delim);
            content.insert_str(sp.start, delim);
            return if had_boundary_star {
                sp.start..(sp.end + 2 * dlen)
            } else {
                (sp.start + dlen)..(sp.end + dlen)
            };
        }
    }

    // Collect edits in ascending byte order, then apply in descending order.
    let mut edits: Vec<(usize, usize, &str)> = Vec::new();
    if all_active {
        for m in matches.into_iter().flatten() {
            let (ls, le, rs, re) = match m {
                MatchedInlineDelim::Outer {
                    left_start,
                    left_end,
                    right_start,
                    right_end,
                }
                | MatchedInlineDelim::Inner {
                    left_start,
                    left_end,
                    right_start,
                    right_end,
                } => (left_start, left_end, right_start, right_end),
            };
            edits.push((ls, le - ls, ""));
            edits.push((rs, re - rs, ""));
        }
    } else {
        for (sp, m) in spans.iter().zip(matches.iter()) {
            if m.is_none() {
                edits.push((sp.start, 0, delim));
                edits.push((sp.end, 0, delim));
            }
        }
    }

    edits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    let mut new_start = orig_start;
    let mut new_end = orig_end;
    for (pos, old_len, rep) in edits {
        let new_len = rep.len();
        content.replace_range(pos..pos + old_len, rep);
        new_start = remap_pos_after_edit(new_start, pos, old_len, new_len, false);
        new_end = remap_pos_after_edit(new_end, pos, old_len, new_len, true);
    }

    let final_start = clamp_byte_to_char_boundary(content, new_start);
    let final_end = clamp_byte_to_char_boundary(content, new_end).max(final_start);
    final_start..final_end
}

/// Toggles a block-level Markdown format across all lines touched by `range` and returns
/// the adjusted byte selection range.
pub fn toggle_block_format(
    content: &mut String,
    range: Range<usize>,
    format: BlockFormat,
) -> Range<usize> {
    let orig_start = clamp_byte_to_char_boundary(content, range.start);
    let orig_end = clamp_byte_to_char_boundary(content, range.end).max(orig_start);
    let line_ranges = line_ranges_in_selection(content, &(orig_start..orig_end));
    if line_ranges.is_empty() {
        return orig_start..orig_end;
    }

    let non_blank: Vec<(usize, usize)> = line_ranges
        .iter()
        .copied()
        .filter(|&(ls, le)| !content[ls..le].trim().is_empty())
        .collect();
    let target_lines = if non_blank.is_empty() {
        line_ranges
    } else {
        non_blank
    };

    let target_kind = match format {
        BlockFormat::Heading1 => ParsedBlockKind::Heading(1),
        BlockFormat::Heading2 => ParsedBlockKind::Heading(2),
        BlockFormat::Heading3 => ParsedBlockKind::Heading(3),
        BlockFormat::BulletList => ParsedBlockKind::BulletList,
        BlockFormat::NumberedList => ParsedBlockKind::NumberedList,
        BlockFormat::Checklist => ParsedBlockKind::Checklist,
        BlockFormat::Blockquote => ParsedBlockKind::Blockquote,
    };

    let parsed_lines: Vec<(usize, Option<ParsedBlockPrefix>)> = target_lines
        .iter()
        .map(|&(ls, le)| {
            let line = &content[ls..le];
            let indent_len = line
                .bytes()
                .take_while(|&b| b == b' ' || b == b'\t')
                .count();
            let parsed = parse_block_prefix(&line[indent_len..]);
            (ls + indent_len, parsed)
        })
        .collect();

    let all_match = parsed_lines
        .iter()
        .all(|&(_, p)| p.map(|x| x.kind) == Some(target_kind));

    let edits: Vec<(usize, usize, String)> = parsed_lines
        .into_iter()
        .enumerate()
        .map(|(idx, (pos, parsed))| {
            let old_len = parsed.map_or(0, |p| p.prefix_len);
            let rep = if all_match {
                String::new()
            } else {
                match format {
                    BlockFormat::Heading1 => "# ".to_string(),
                    BlockFormat::Heading2 => "## ".to_string(),
                    BlockFormat::Heading3 => "### ".to_string(),
                    BlockFormat::BulletList => "- ".to_string(),
                    BlockFormat::NumberedList => format!("{}. ", idx + 1),
                    BlockFormat::Checklist => "- [ ] ".to_string(),
                    BlockFormat::Blockquote => "> ".to_string(),
                }
            };
            (pos, old_len, rep)
        })
        .collect();

    let mut new_start = orig_start;
    let mut new_end = orig_end;
    for (pos, old_len, rep) in edits.into_iter().rev() {
        let new_len = rep.len();
        content.replace_range(pos..pos + old_len, &rep);
        new_start = remap_pos_after_edit(new_start, pos, old_len, new_len, false);
        new_end = remap_pos_after_edit(new_end, pos, old_len, new_len, true);
    }

    if orig_start == orig_end {
        new_start = new_end;
    }

    let final_start = clamp_byte_to_char_boundary(content, new_start);
    let final_end = clamp_byte_to_char_boundary(content, new_end).max(final_start);
    final_start..final_end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_markdown_lines_preserve_exact_bytes() {
        let sample = "# Title\n\n## Section **bold** *italic* `code` ~~strike~~\n- [ ] Task one\n- [x] Done\n- [ ]\n> Quote [link](https://example.com)\n```\ncode block\n```\n";
        let palette = GlassPalette::for_theme(false);
        let styled = build_markdown_lines(sample, "Courier New", 15.0, &palette, true);
        let raw_lines: Vec<&str> = sample.split('\n').collect();
        assert_eq!(styled.len(), raw_lines.len());

        for (line_styled, raw) in styled.iter().zip(raw_lines.iter()) {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            let sum_bytes: usize = line_styled.runs.iter().map(|r| r.len).sum();
            assert_eq!(sum_bytes, line.len(), "byte mismatch on line: {line:?}");
        }
    }

    #[test]
    fn test_smart_enter_and_checklist_toggle() {
        let mut s = "- [ ] First".to_string();
        let len0 = s.chars().count();
        let pos = handle_smart_enter(&mut s, len0).unwrap();
        assert_eq!(s, "- [ ] First\n- [ ] ");
        assert_eq!(pos, s.chars().count());

        let pos2 = handle_smart_enter(&mut s, pos).unwrap();
        assert_eq!(s, "- [ ] First\n");
        assert_eq!(pos2, s.chars().count());

        let mut item = "Buy coffee".to_string();
        let c1 = toggle_checklist_at_cursor(&mut item, 3);
        assert_eq!(item, "- [ ] Buy coffee");
        assert_eq!(c1, 9);
        toggle_checklist_at_cursor(&mut item, c1);
        assert_eq!(item, "- [x] Buy coffee");

        let mut bare = "  * [X]".to_string();
        let c2 = toggle_checklist_at_cursor(&mut bare, 2);
        assert_eq!(bare, "  * [ ]");
        assert_eq!(c2, 2);
        toggle_checklist_at_cursor(&mut bare, c2);
        assert_eq!(bare, "  * [x]");
    }

    #[test]
    fn test_find_checklist_boxes_offsets_and_code_fences() {
        let doc = "Café — note\n  - [ ] First\n* [x] Second\n```\n- [ ] inside fence\n```\n- [X] Upper\n- [ ]nospace\n- [ ]";
        let boxes = find_checklist_boxes(doc);
        assert_eq!(boxes.len(), 4);

        assert_eq!(boxes[0].line_idx, 1);
        assert_eq!(boxes[0].box_start_char, 12 + 2 + 2);
        assert_eq!(boxes[0].box_end_char, boxes[0].box_start_char + 3);
        assert_eq!(boxes[0].after_prefix_char, 12 + 2 + 6);
        assert_eq!(boxes[0].state_byte, 15 + 2 + 3);
        assert!(!boxes[0].checked);
        assert_eq!(&doc[boxes[0].state_byte..boxes[0].state_byte + 1], " ");

        assert_eq!(boxes[1].line_idx, 2);
        assert!(boxes[1].checked);
        assert_eq!(&doc[boxes[1].state_byte..boxes[1].state_byte + 1], "x");

        assert_eq!(boxes[2].line_idx, 6);
        assert!(boxes[2].checked);
        assert_eq!(&doc[boxes[2].state_byte..boxes[2].state_byte + 1], "X");

        assert_eq!(boxes[3].line_idx, 8);
    }

    #[test]
    fn test_is_list_or_checklist_line() {
        assert!(is_list_or_checklist_line("- item"));
        assert!(is_list_or_checklist_line("  * nested"));
        assert!(is_list_or_checklist_line("12. numbered"));
        assert!(is_list_or_checklist_line("- [ ] todo"));
        assert!(is_list_or_checklist_line("  * [x] done"));
        assert!(!is_list_or_checklist_line("plain text"));
        assert!(!is_list_or_checklist_line("-no-space"));
    }

    #[test]
    fn test_nested_smart_enter_continues_and_outdents() {
        let mut s = "  * [x] task".to_string();
        let len = s.chars().count();
        let next = handle_smart_enter(&mut s, len).unwrap();
        assert_eq!(s, "  * [x] task\n  * [ ] ");
        assert_eq!(next, s.chars().count());

        // Enter on empty nested item steps back one level instead of clearing completely.
        let mut nested = "    - [ ] ".to_string();
        let len1 = nested.chars().count();
        let c1 = handle_smart_enter(&mut nested, len1).unwrap();
        assert_eq!(nested, "  - [ ] ");
        assert_eq!(c1, nested.chars().count());

        let len2 = nested.chars().count();
        let c2 = handle_smart_enter(&mut nested, len2).unwrap();
        assert_eq!(nested, "- [ ] ");
        assert_eq!(c2, nested.chars().count());

        // Enter on top-level empty item exits the list.
        let len3 = nested.chars().count();
        let c3 = handle_smart_enter(&mut nested, len3).unwrap();
        assert_eq!(nested, "");
        assert_eq!(c3, 0);
    }

    #[test]
    fn test_handle_double_space_sublist() {
        let mut bullet = "-  ".to_string();
        assert_eq!(handle_double_space_sublist(&mut bullet, 3), Some(4));
        assert_eq!(bullet, "  - ");

        let mut star = "  *  existing".to_string();
        assert_eq!(handle_double_space_sublist(&mut star, 5), Some(6));
        assert_eq!(star, "    * existing");

        let mut numbered = "1.  ".to_string();
        assert_eq!(handle_double_space_sublist(&mut numbered, 4), Some(5));
        assert_eq!(numbered, "  1. ");

        let mut checklist = "- [ ]  ".to_string();
        assert_eq!(handle_double_space_sublist(&mut checklist, 7), Some(8));
        assert_eq!(checklist, "  - [ ] ");

        let mut star_check = "* [x]  task".to_string();
        assert_eq!(handle_double_space_sublist(&mut star_check, 7), Some(8));
        assert_eq!(star_check, "  * [x] task");

        // Typing the first space after `- [ ]` should NOT indent.
        let mut first_space_check = "- [ ] ".to_string();
        assert_eq!(handle_double_space_sublist(&mut first_space_check, 6), None);

        // Typing double space inside normal text should NOT indent.
        let mut plain = "hello  ".to_string();
        assert_eq!(handle_double_space_sublist(&mut plain, 7), None);

        let mut inside_item = "- hello  ".to_string();
        assert_eq!(handle_double_space_sublist(&mut inside_item, 9), None);
    }

    #[test]
    fn test_indent_and_outdent_lines() {
        let mut single = "- item".to_string();
        let r = indent_lines(&mut single, 6..6);
        assert_eq!(single, "  - item");
        assert_eq!(r, 8..8);

        let mut multi = "- a\n- [ ] b\nc".to_string();
        let multi_len = multi.len();
        let r = indent_lines(&mut multi, 0..multi_len);
        assert_eq!(multi, "  - a\n  - [ ] b\n  c");
        assert_eq!(r, 0..multi.len());

        let r2 = outdent_lines(&mut multi, r);
        assert_eq!(multi, "- a\n- [ ] b\nc");
        assert_eq!(r2, 0..multi.len());

        // Single space + tab mixed outdent and cursor clamping.
        let mut mixed = " a\n\tb\nc".to_string();
        let r3 = outdent_lines(&mut mixed, 1..4);
        assert_eq!(mixed, "a\nb\nc");
        assert_eq!(r3, 0..2);

        // Trailing newline selection shouldn't indent the next line.
        let mut trailing_nl = "a\nb\n".to_string();
        let r4 = indent_lines(&mut trailing_nl, 0..2);
        assert_eq!(trailing_nl, "  a\nb\n");
        assert_eq!(r4, 0..4);
    }

    fn assert_styled_lines_valid(sample: &str) {
        let palette = GlassPalette::for_theme(false);
        let styled = build_markdown_lines(sample, "Courier New", 15.0, &palette, true);
        let raw_lines: Vec<&str> = sample.split('\n').collect();
        assert_eq!(styled.len(), raw_lines.len());

        for (line_styled, raw) in styled.iter().zip(raw_lines.iter()) {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            let mut offset = 0usize;
            for run in &line_styled.runs {
                assert!(run.len > 0, "empty TextRun on line: {line:?}");
                offset += run.len;
                assert!(
                    line.is_char_boundary(offset),
                    "TextRun boundary {offset} is not a char boundary on line: {line:?}"
                );
            }
            assert_eq!(offset, line.len(), "byte mismatch on line: {line:?}");
        }
    }

    #[test]
    fn test_pasted_ue5_guide_with_citations_and_em_dashes() {
        let sample = concat!(
            "1. Install and Authenticate agy\n",
            "Install the Antigravity CLI (agy) in your terminal and run agy --version to verify setup.\n",
            "Sign in to your account and confirm workspace trust for your Unreal Engine project directory.\n",
            "Optionally install relevant plugins via agy plugin install <source> (or /plugin install inside agy). [[1](https://antigravity.google/docs/plugins/), [2](https://github.com/danicat/agy-game-studio), [3](https://antigravity.google/docs/getting-started/)]\n",
            "2. Enable MCP / Assistant Plugins in Unreal Engine 5\n",
            "Open your project in Unreal Engine 5 (such as UE 5.8 or 5.9, or back up your project with version control first).\n",
            "Go to Edit > Plugins and enable the MCP / toolset plugins (such as Unreal MCP, MCP Client Tool Set, and All Tool Sets or Editor Tool Set, depending on your UE 5 version and plugin availability).\n",
            "Restart the Unreal Editor. [[1](https://dev.epicgames.com/documentation/unreal-engine/run-external-ai-agents-in-the-unreal-assistant-panel-in-unreal-engine), [2](https://www.youtube.com/watch?v=_oOzJeoMatM&t=27), [3](https://www.facebook.com/0density/posts/ai-assisted-workflows-in-reality-58-start-with-a-simple-connection-in-our-first/1790198696443647/), [4](https://www.youtube.com/watch?v=L3Etgt-jfxs)]\n",
            "3. Start the MCP Server and Generate Client Config\n",
            "In Edit > Editor Preferences, find Model Context Protocol and enable Auto Start Server if you want the server to launch automatically. [[1](https://www.youtube.com/watch?v=R_HFCPd5eAw), [2](https://www.youtube.com/watch?v=RyXbJOct5M0&t=115)]\n",
            "To start the server manually or generate client configuration, use the Unreal console commands (for example, ModelContextProtocol.StartServer or ModelContextProtocol.GenerateClientConfig All / Gemini, depending on your UE 5 build) and check the Output Log for the local server address. [[1](https://www.youtube.com/watch?v=L3Etgt-jfxs), [2](https://www.youtube.com/watch?v=_oOzJeoMatM&t=27), [3](https://www.youtube.com/watch?v=R_HFCPd5eAw), [4](https://www.facebook.com/derelivisuals/posts/use-gemini-directly-inside-unreal-engine-in-this-quick-tutorial-ill-show-you-how/1423819319839701/)]\n",
            "On UE 5.9 workflows using the Unreal Assistant panel, open Window > Unreal Assistant and configure external agents under Edit > Editor Preferences > Unreal Assistant > External Agent as needed. [[1](https://dev.epicgames.com/documentation/unreal-engine/run-external-ai-agents-in-the-unreal-assistant-panel-in-unreal-engine)]\n",
            "4. Connect and Test the Connection\n",
            "Open your terminal or Unreal terminal panel inside your project folder and launch agy.\n",
            "Point agy to your Unreal MCP server/config if required, and test with a read-only check—such as asking it to list actors in the current level or identify the open project and level—before letting it modify assets or code. [[1](https://www.youtube.com/watch?v=nfoLELX6chI&t=286), [2](https://www.facebook.com/derelivisuals/posts/use-gemini-directly-inside-unreal-engine-in-this-quick-tutorial-ill-show-you-how/1423819319839701/), [3](https://www.youtube.com/watch?v=_oOzJeoMatM&t=27), [4](https://ai-game.dev/docs/wiki/unreal/getting-started), [5](https://www.facebook.com/0density/posts/ai-assisted-workflows-in-reality-58-start-with-a-simple-connection-in-our-first/1790198696443647/)]"
        );
        assert_styled_lines_valid(sample);

        // Citation lists [[1](url1), [2](url2)] should keep the outer '[' separate and style "1" & "2" as links.
        let palette = GlassPalette::for_theme(false);
        let citation = "[[1](https://a.example), [2](https://b.example)]";
        let styled = build_markdown_lines(citation, "Courier New", 15.0, &palette, true);
        let mut cursor = 0usize;
        let mut link_labels = Vec::new();
        for run in &styled[0].runs {
            let slice = &citation[cursor..cursor + run.len];
            if run.underline.is_some() {
                link_labels.push(slice);
            }
            cursor += run.len;
        }
        assert_eq!(link_labels, vec!["1", "2"]);
    }

    #[test]
    fn test_multibyte_utf8_at_line_starts_and_after_inline_constructs() {
        let sample = concat!(
            "• Item with bullet\n",
            "— dash at start\n",
            "“curly quotes” and ‘single’\n",
            "\u{00a0}non-breaking space\n",
            "🚀 emoji start\n",
            "日本語テスト\n",
            "é accent start\n",
            "`code`—emdash after code\n",
            "**bold**—emdash after bold\n",
            "*italic*—emdash after italic\n",
            "~~strike~~—emdash after strike\n",
            "[1](https://example.com)—emdash after link\n",
            "(https://example.com)—emdash after bare url\n",
            "check—such as 🚀—end"
        );
        assert_styled_lines_valid(sample);
    }

    #[test]
    fn test_toggle_inline_format_wrap_unwrap_and_disambiguation() {
        // Wrap and unwrap outer Bold
        let mut s = "hello world".to_string();
        let r = toggle_inline_format(&mut s, 0..5, InlineFormat::Bold);
        assert_eq!(s, "**hello** world");
        assert_eq!(&s[r.clone()], "hello");
        assert!(detect_selection_formats(&s, r.clone()).bold);
        assert!(!detect_selection_formats(&s, r.clone()).italic);

        let r2 = toggle_inline_format(&mut s, r, InlineFormat::Bold);
        assert_eq!(s, "hello world");
        assert_eq!(&s[r2], "hello");

        // Unwrap inner Bold (`**hello**` selected directly)
        let mut inner = "**hello** world".to_string();
        let ri = toggle_inline_format(&mut inner, 0..9, InlineFormat::Bold);
        assert_eq!(inner, "hello world");
        assert_eq!(&inner[ri], "hello");

        // Strikethrough and InlineCode roundtrips
        let mut st = "check this".to_string();
        let rs = toggle_inline_format(&mut st, 6..10, InlineFormat::Strikethrough);
        assert_eq!(st, "check ~~this~~");
        assert_eq!(&st[rs.clone()], "this");
        assert!(detect_selection_formats(&st, rs.clone()).strikethrough);
        let rs2 = toggle_inline_format(&mut st, rs, InlineFormat::Strikethrough);
        assert_eq!(st, "check this");
        assert_eq!(&st[rs2], "this");

        let mut ic = "run cmd".to_string();
        let rc = toggle_inline_format(&mut ic, 4..7, InlineFormat::InlineCode);
        assert_eq!(ic, "run `cmd`");
        assert_eq!(&ic[rc.clone()], "cmd");
        assert!(detect_selection_formats(&ic, rc.clone()).inline_code);
        let rc2 = toggle_inline_format(&mut ic, rc, InlineFormat::InlineCode);
        assert_eq!(ic, "run cmd");
        assert_eq!(&ic[rc2], "cmd");

        // `*` vs `**` vs `***` disambiguation
        let mut bi = "word".to_string();
        let r_b = toggle_inline_format(&mut bi, 0..4, InlineFormat::Bold);
        let r_bi = toggle_inline_format(&mut bi, r_b, InlineFormat::Italic);
        assert_eq!(bi, "***word***");
        assert_eq!(&bi[r_bi.clone()], "word");
        let fmt_bi = detect_selection_formats(&bi, r_bi.clone());
        assert!(fmt_bi.bold);
        assert!(fmt_bi.italic);

        // Toggle Bold off on `***word***` leaves `*word*`
        let r_only_i = toggle_inline_format(&mut bi, r_bi, InlineFormat::Bold);
        assert_eq!(bi, "*word*");
        assert_eq!(&bi[r_only_i.clone()], "word");
        let fmt_i = detect_selection_formats(&bi, r_only_i);
        assert!(!fmt_i.bold);
        assert!(fmt_i.italic);

        // `**a** and **b**` is NOT detected as bold
        let two_bold = "**a** and **b**".to_string();
        assert!(!detect_selection_formats(&two_bold, 0..two_bold.len()).bold);

        // Trailing/leading whitespace trimming
        let mut ws = "hello world".to_string();
        let r_ws = toggle_inline_format(&mut ws, 0..6, InlineFormat::Bold);
        assert_eq!(ws, "**hello** world");
        assert!(detect_selection_formats(&ws, r_ws.clone()).bold);
        let r_ws2 = toggle_inline_format(&mut ws, r_ws, InlineFormat::Bold);
        assert_eq!(ws, "hello world");
        assert_eq!(r_ws2, 0..6);

        // Multi-line and full-row checklist selection skips `- [ ] ` prefix
        let mut rows = "- [ ] first\n## second".to_string();
        let len0 = rows.len();
        let r_rows = toggle_inline_format(&mut rows, 0..len0, InlineFormat::Bold);
        assert_eq!(rows, "- [ ] **first**\n## **second**");
        let fmt_rows = detect_selection_formats(&rows, r_rows.clone());
        assert!(fmt_rows.bold);
        let r_rows2 = toggle_inline_format(&mut rows, r_rows, InlineFormat::Bold);
        assert_eq!(rows, "- [ ] first\n## second");
        assert_eq!(r_rows2, 0..rows.len());

        // Empty selection inserts delimiters and places cursor inside
        let mut empty = "ab".to_string();
        let r_empty = toggle_inline_format(&mut empty, 1..1, InlineFormat::Strikethrough);
        assert_eq!(empty, "a~~~~b");
        assert_eq!(r_empty, 3..3);

        // Multi-byte UTF-8
        let mut utf8 = "café 🚀".to_string();
        let cafe_len = "café".len();
        let r_u = toggle_inline_format(&mut utf8, 0..cafe_len, InlineFormat::Italic);
        assert_eq!(utf8, "*café* 🚀");
        assert_eq!(&utf8[r_u], "café");
    }

    #[test]
    fn test_toggle_block_format_and_detect_selection() {
        // Heading apply, switch H1 -> H2 -> H3, toggle off
        let mut h = "Title".to_string();
        let r1 = toggle_block_format(&mut h, 0..5, BlockFormat::Heading1);
        assert_eq!(h, "# Title");
        assert_eq!(&h[r1.clone()], "# Title");
        assert_eq!(detect_selection_formats(&h, r1.clone()).heading_level, Some(1));

        let r2 = toggle_block_format(&mut h, r1, BlockFormat::Heading2);
        assert_eq!(h, "## Title");
        assert_eq!(detect_selection_formats(&h, r2.clone()).heading_level, Some(2));

        let r3 = toggle_block_format(&mut h, r2, BlockFormat::Heading3);
        assert_eq!(h, "### Title");
        assert_eq!(detect_selection_formats(&h, r3.clone()).heading_level, Some(3));

        let r_off = toggle_block_format(&mut h, r3, BlockFormat::Heading3);
        assert_eq!(h, "Title");
        assert_eq!(&h[r_off], "Title");
        assert_eq!(detect_selection_formats(&h, 0..5).heading_level, None);

        // Numbered list sequential numbering across multiple rows (skipping blank lines)
        let mut multi = "  one\n\n  two\nthree".to_string();
        let len_m = multi.len();
        let rm = toggle_block_format(&mut multi, 0..len_m, BlockFormat::NumberedList);
        assert_eq!(multi, "  1. one\n\n  2. two\n3. three");
        let fm = detect_selection_formats(&multi, rm.clone());
        assert!(fm.numbered_list);
        assert!(!fm.bullet_list);

        // Switch numbered list -> bullet list -> checklist -> blockquote -> off
        let rb = toggle_block_format(&mut multi, rm, BlockFormat::BulletList);
        assert_eq!(multi, "  - one\n\n  - two\n- three");
        assert!(detect_selection_formats(&multi, rb.clone()).bullet_list);

        let rc = toggle_block_format(&mut multi, rb, BlockFormat::Checklist);
        assert_eq!(multi, "  - [ ] one\n\n  - [ ] two\n- [ ] three");
        assert!(detect_selection_formats(&multi, rc.clone()).checklist);

        let rq = toggle_block_format(&mut multi, rc, BlockFormat::Blockquote);
        assert_eq!(multi, "  > one\n\n  > two\n> three");
        assert!(detect_selection_formats(&multi, rq.clone()).blockquote);

        let r_clear = toggle_block_format(&mut multi, rq, BlockFormat::Blockquote);
        assert_eq!(multi, "  one\n\n  two\nthree");
        assert_eq!(r_clear, 0..multi.len());

        // Mixed block selection reports no uniform block format
        let mixed = "# Head\nplain".to_string();
        let f_mixed = detect_selection_formats(&mixed, 0..mixed.len());
        assert_eq!(f_mixed.heading_level, None);
        assert!(!f_mixed.bullet_list);

        // Mid-line selection stays pinned to selected text when toggling block format
        let mut mid = "hello café world".to_string();
        let cafe_pos = mid.find("café").unwrap();
        let r_mid = toggle_block_format(&mut mid, cafe_pos..cafe_pos + "café".len(), BlockFormat::Heading2);
        assert_eq!(mid, "## hello café world");
        assert_eq!(&mid[r_mid], "café");
    }
}
