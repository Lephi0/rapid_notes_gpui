use crate::config::ScrollModifier;
use crate::markdown::{
    build_markdown_lines, find_checklist_boxes, handle_smart_enter, toggle_checklist_at_cursor,
    toggle_checklist_box_at_byte, wrap_selection, ChecklistBoxSpan,
};
use crate::math::{evaluate_note_math, LineMathResult};
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId,
    InteractiveElement, IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PaintQuad, ParentElement, Pixels, Point, Render, ScrollDelta,
    ScrollEvent, SharedString, StatefulInteractiveElement, Style, Styled, TextAlign,
    UTF16Selection, Window, WrappedLine, div, fill, point, px, relative, size,
};
use gpui_glass_ui::{
    editor_font, make_glass_tooltip, with_alpha, GlassCheckbox, GlassPalette,
};
use std::ops::Range;
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, PartialEq, Eq)]
struct EditorLayoutKey {
    content_version: u64,
    wrap_w_bits: u32,
    scale_factor_bits: u32,
    font_family: String,
    font_size_bits: u32,
    markdown_highlighting: bool,
    is_light: bool,
    primary_text_bits: [u32; 4],
    accent_bits: [u32; 4],
}

struct LaidOutEditorLine {
    byte_start: usize,
    byte_end: usize,
    y_top: f32,
    height: f32,
    line_height: Pixels,
    line_bg: Option<gpui::Hsla>,
    wrapped: Option<WrappedLine>,
}

struct EditorLayoutCache {
    key: EditorLayoutKey,
    lines: Vec<LaidOutEditorLine>,
    total_height: f32,
    placeholder: Option<WrappedLine>,
}

#[derive(Clone)]
struct ChecklistOverlay {
    span: ChecklistBoxSpan,
    x: f32,
    y: f32,
}

#[derive(Clone)]
struct MathOverlay {
    line_idx: usize,
    y_center: f32,
    badge_text: String,
    copy_value: String,
}

pub struct MarkdownEditor {
    focus_handle: FocusHandle,
    content: String,
    content_version: u64,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    undo_stack: Vec<(String, Range<usize>)>,
    redo_stack: Vec<(String, Range<usize>)>,
    scroll_offset_y: f32,
    is_selecting: bool,
    preferred_x: Option<Pixels>,
    layout_cache: Option<Rc<EditorLayoutCache>>,
    last_bounds: Bounds<Pixels>,
    cached_math_key: Option<(u64, bool)>,
    cached_math: Vec<LineMathResult>,
    cached_checklists_version: Option<u64>,
    cached_checklists: Vec<ChecklistBoxSpan>,

    palette: GlassPalette,
    font_family: String,
    font_size: f32,
    markdown_highlighting: bool,
    inline_math: bool,
    scroll_modifier: ScrollModifier,

    on_change: Rc<dyn Fn(&str, &mut Window, &mut App)>,
    on_copy_math: Rc<dyn Fn(String, &mut Window, &mut App)>,
}

impl MarkdownEditor {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        initial_content: String,
        palette: GlassPalette,
        font_family: String,
        font_size: f32,
        markdown_highlighting: bool,
        inline_math: bool,
        scroll_modifier: ScrollModifier,
        on_change: impl Fn(&str, &mut Window, &mut App) + 'static,
        on_copy_math: impl Fn(String, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: initial_content,
            content_version: 0,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            scroll_offset_y: 0.0,
            is_selecting: false,
            preferred_x: None,
            layout_cache: None,
            last_bounds: Bounds::default(),
            cached_math_key: None,
            cached_math: Vec::new(),
            cached_checklists_version: None,
            cached_checklists: Vec::new(),
            palette,
            font_family,
            font_size,
            markdown_highlighting,
            inline_math,
            scroll_modifier,
            on_change: Rc::new(on_change),
            on_copy_math: Rc::new(on_copy_math),
        }
    }

    fn mark_content_changed(&mut self) {
        self.content_version = self.content_version.wrapping_add(1);
    }

    fn ensure_parsed_caches(&mut self) {
        let math_key = (self.content_version, self.inline_math);
        if self.cached_math_key != Some(math_key) {
            self.cached_math = if self.inline_math {
                evaluate_note_math(&self.content)
            } else {
                Vec::new()
            };
            self.cached_math_key = Some(math_key);
        }
        if self.cached_checklists_version != Some(self.content_version) {
            self.cached_checklists = find_checklist_boxes(&self.content);
            self.cached_checklists_version = Some(self.content_version);
        }
    }

    pub fn set_content(&mut self, text: String, reset_cursor: bool, cx: &mut Context<Self>) {
        self.content = text;
        self.mark_content_changed();
        if reset_cursor {
            self.selected_range = 0..0;
            self.selection_reversed = false;
            self.scroll_offset_y = 0.0;
        } else {
            let len = self.content.len();
            self.selected_range = self.selected_range.start.min(len)..self.selected_range.end.min(len);
        }
        self.marked_range = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.preferred_x = None;
        cx.notify();
    }

    pub fn update_style(
        &mut self,
        palette: GlassPalette,
        font_family: String,
        font_size: f32,
        markdown_highlighting: bool,
        inline_math: bool,
        scroll_modifier: ScrollModifier,
        cx: &mut Context<Self>,
    ) {
        self.palette = palette;
        self.font_family = font_family;
        self.font_size = font_size;
        self.markdown_highlighting = markdown_highlighting;
        self.inline_math = inline_math;
        self.scroll_modifier = scroll_modifier;
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
    }

    pub fn toggle_checklist_at_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.push_undo();
        let cursor_char = self.byte_to_char(self.cursor_offset());
        let new_char = toggle_checklist_at_cursor(&mut self.content, cursor_char);
        self.mark_content_changed();
        let new_byte = self.char_to_byte(new_char);
        self.selected_range = new_byte..new_byte;
        self.selection_reversed = false;
        self.preferred_x = None;
        (self.on_change)(&self.content, window, cx);
        cx.notify();
    }

    pub fn wrap_selection(&mut self, delim: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.push_undo();
        let a = self.byte_to_char(self.selected_range.start);
        let b = self.byte_to_char(self.selected_range.end);
        let (na, nb) = wrap_selection(&mut self.content, a, b, delim, delim);
        self.mark_content_changed();
        let ba = self.char_to_byte(na);
        let bb = self.char_to_byte(nb);
        self.selected_range = ba..bb;
        self.selection_reversed = false;
        self.preferred_x = None;
        (self.on_change)(&self.content, window, cx);
        cx.notify();
    }

    fn toggle_checkbox_at_span(
        &mut self,
        span: ChecklistBoxSpan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.push_undo();
        if toggle_checklist_box_at_byte(&mut self.content, span.state_byte) {
            self.mark_content_changed();
            let new_byte = self.char_to_byte(span.after_prefix_char);
            self.selected_range = new_byte..new_byte;
            self.selection_reversed = false;
            window.focus(&self.focus_handle, cx);
            (self.on_change)(&self.content, window, cx);
            cx.notify();
        }
    }

    fn push_undo(&mut self) {
        if self
            .undo_stack
            .last()
            .is_some_and(|(s, _)| s == &self.content)
        {
            return;
        }
        self.undo_stack
            .push((self.content.clone(), self.selected_range.clone()));
        if self.undo_stack.len() > 150 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((prev, range)) = self.undo_stack.pop() {
            self.redo_stack
                .push((self.content.clone(), self.selected_range.clone()));
            self.content = prev;
            self.mark_content_changed();
            let len = self.content.len();
            self.selected_range = range.start.min(len)..range.end.min(len);
            self.selection_reversed = false;
            self.marked_range = None;
            (self.on_change)(&self.content, window, cx);
            cx.notify();
        }
    }

    fn redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((next, range)) = self.redo_stack.pop() {
            self.undo_stack
                .push((self.content.clone(), self.selected_range.clone()));
            self.content = next;
            self.mark_content_changed();
            let len = self.content.len();
            self.selected_range = range.start.min(len)..range.end.min(len);
            self.selection_reversed = false;
            self.marked_range = None;
            (self.on_change)(&self.content, window, cx);
            cx.notify();
        }
    }

    fn char_to_byte(&self, char_idx: usize) -> usize {
        self.content
            .char_indices()
            .nth(char_idx)
            .map_or(self.content.len(), |(b, _)| b)
    }

    fn byte_to_char(&self, byte_idx: usize) -> usize {
        self.content[..byte_idx.min(self.content.len())].chars().count()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        let clamped = self.clamp_to_char_boundary(offset);
        self.selected_range = clamped..clamped;
        self.selection_reversed = false;
        self.preferred_x = None;
        self.ensure_cursor_visible();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        let clamped = self.clamp_to_char_boundary(offset);
        if self.selection_reversed {
            self.selected_range.start = clamped;
        } else {
            self.selected_range.end = clamped;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.ensure_cursor_visible();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn clamp_to_char_boundary(&self, offset: usize) -> usize {
        let mut idx = offset.min(self.content.len());
        while idx > 0 && !self.content.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }

    fn previous_word_boundary(&self, offset: usize) -> usize {
        let before = &self.content[..offset.min(self.content.len())];
        let mut seen_word = false;
        for (idx, ch) in before.char_indices().rev() {
            let is_word = ch.is_alphanumeric() || ch == '_';
            if seen_word && !is_word {
                return idx + ch.len_utf8();
            }
            if is_word {
                seen_word = true;
            }
        }
        0
    }

    fn next_word_boundary(&self, offset: usize) -> usize {
        let start = offset.min(self.content.len());
        let after = &self.content[start..];
        let mut seen_word = false;
        for (rel_idx, ch) in after.char_indices() {
            let is_word = ch.is_alphanumeric() || ch == '_';
            if seen_word && !is_word {
                return start + rel_idx;
            }
            if is_word {
                seen_word = true;
            }
        }
        self.content.len()
    }

    fn line_bounds_at(&self, offset: usize) -> (usize, usize) {
        let clamped = self.clamp_to_char_boundary(offset);
        let start = self.content[..clamped].rfind('\n').map_or(0, |p| p + 1);
        let end = self.content[clamped..]
            .find('\n')
            .map_or(self.content.len(), |p| clamped + p);
        (start, end)
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn position_for_byte(&self, byte_idx: usize) -> Option<(Point<Pixels>, Pixels)> {
        let cache = self.layout_cache.as_ref()?;
        let line = cache
            .lines
            .iter()
            .find(|l| byte_idx >= l.byte_start && byte_idx <= l.byte_end)
            .or_else(|| cache.lines.last())?;

        let local = byte_idx.saturating_sub(line.byte_start).min(line.byte_end - line.byte_start);
        let local_pos = if let Some(ref w) = line.wrapped {
            w.position_for_index(local, line.line_height)
                .unwrap_or_else(|| point(px(0.0), px(0.0)))
        } else {
            point(px(0.0), px(0.0))
        };

        let abs_x = self.last_bounds.left() + local_pos.x;
        let abs_y = self.last_bounds.top() + px(line.y_top - self.scroll_offset_y) + local_pos.y;
        Some((point(abs_x, abs_y), line.line_height))
    }

    fn index_for_mouse_position(&self, pos: Point<Pixels>) -> usize {
        let Some(ref cache) = self.layout_cache else {
            return 0;
        };
        if cache.lines.is_empty() {
            return 0;
        }
        let doc_y = f32::from(pos.y - self.last_bounds.top()) + self.scroll_offset_y;
        let local_x = (pos.x - self.last_bounds.left()).max(px(0.0));

        let line = if doc_y <= 0.0 {
            &cache.lines[0]
        } else {
            cache
                .lines
                .iter()
                .find(|l| doc_y >= l.y_top && doc_y < l.y_top + l.height)
                .unwrap_or_else(|| cache.lines.last().unwrap())
        };

        let local_y = px((doc_y - line.y_top).max(0.0));
        let local_byte = if let Some(ref w) = line.wrapped {
            match w.closest_index_for_position(point(local_x, local_y), line.line_height) {
                Ok(i) | Err(i) => i,
            }
        } else {
            0
        };
        self.clamp_to_char_boundary((line.byte_start + local_byte).min(line.byte_end))
    }

    fn move_vertical(&mut self, delta_rows: isize, select: bool, window: &Window, cx: &mut Context<Self>) {
        let cur = self.cursor_offset();
        let Some((cur_pos, cur_lh)) = self.position_for_byte(cur) else {
            return;
        };
        let target_x = self.preferred_x.unwrap_or(cur_pos.x);
        let target_y = cur_pos.y + cur_lh * (delta_rows as f32) + cur_lh * 0.5;
        let next = self.index_for_mouse_position(point(target_x, target_y));

        if select {
            self.select_to(next, window, cx);
        } else {
            self.selected_range = next..next;
            self.selection_reversed = false;
            self.ensure_cursor_visible();
            window.notify_text_selection_changed(&self.focus_handle);
            cx.notify();
        }
        self.preferred_x = Some(target_x);
    }

    fn ensure_cursor_visible(&mut self) {
        let Some(ref cache) = self.layout_cache else {
            return;
        };
        let viewport_h = f32::from(self.last_bounds.size.height).max(20.0);
        let max_scroll = (cache.total_height - viewport_h + 24.0).max(0.0);

        let cur = self.cursor_offset();
        if let Some(line) = cache
            .lines
            .iter()
            .find(|l| cur >= l.byte_start && cur <= l.byte_end)
        {
            let local = cur.saturating_sub(line.byte_start);
            let local_y = line
                .wrapped
                .as_ref()
                .and_then(|w| w.position_for_index(local, line.line_height))
                .map_or(0.0, |p| f32::from(p.y));
            let cursor_top = line.y_top + local_y;
            let cursor_bottom = cursor_top + f32::from(line.line_height);

            if cursor_top < self.scroll_offset_y {
                self.scroll_offset_y = cursor_top.max(0.0);
            } else if cursor_bottom > self.scroll_offset_y + viewport_h {
                self.scroll_offset_y = (cursor_bottom - viewport_h).min(max_scroll);
            }
        }
        self.scroll_offset_y = self.scroll_offset_y.clamp(0.0, max_scroll);
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_selecting = true;
        window.focus(&self.focus_handle, cx);
        let idx = self.index_for_mouse_position(event.position);
        if event.modifiers.shift {
            self.select_to(idx, window, cx);
        } else {
            self.move_to(idx, window, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            let idx = self.index_for_mouse_position(event.position);
            self.select_to(idx, window, cx);
        }
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.scroll_modifier.matches(event.modifiers) {
            return;
        }
        let delta_y = match event.delta {
            ScrollDelta::Lines(p) => p.y * 28.0,
            ScrollDelta::Pixels(p) => f32::from(p.y),
        };
        let max_scroll = self.layout_cache.as_ref().map_or(0.0, |c| {
            let vh = f32::from(self.last_bounds.size.height).max(20.0);
            (c.total_height - vh + 24.0).max(0.0)
        });
        self.scroll_offset_y = (self.scroll_offset_y - delta_y).clamp(0.0, max_scroll);
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let ctrl = ks.modifiers.control || ks.modifiers.platform;
        let shift = ks.modifiers.shift;
        let alt = ks.modifiers.alt;
        let key = ks.key.as_str();

        if ctrl && !alt {
            match key {
                "a" => {
                    self.selected_range = 0..self.content.len();
                    self.selection_reversed = false;
                    window.notify_text_selection_changed(&self.focus_handle);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "c" => {
                    if !self.selected_range.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            self.content[self.selected_range.clone()].to_string(),
                        ));
                    }
                    cx.stop_propagation();
                    return;
                }
                "x" => {
                    if !self.selected_range.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            self.content[self.selected_range.clone()].to_string(),
                        ));
                        self.replace_text_in_range(None, "", window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        let clean = text.replace("\r\n", "\n");
                        self.replace_text_in_range(None, &clean, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "z" => {
                    if shift {
                        self.redo(window, cx);
                    } else {
                        self.undo(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "y" => {
                    self.redo(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "left" => {
                    let next = self.previous_word_boundary(self.cursor_offset());
                    if shift {
                        self.select_to(next, window, cx);
                    } else {
                        self.move_to(next, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    let next = self.next_word_boundary(self.cursor_offset());
                    if shift {
                        self.select_to(next, window, cx);
                    } else {
                        self.move_to(next, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    if self.selected_range.is_empty() {
                        let prev = self.previous_word_boundary(self.cursor_offset());
                        if prev != self.cursor_offset() {
                            self.select_to(prev, window, cx);
                            self.replace_text_in_range(None, "", window, cx);
                        }
                    } else {
                        self.replace_text_in_range(None, "", window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        if !ctrl && !alt {
            match key {
                "left" => {
                    if shift {
                        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
                    } else if self.selected_range.is_empty() {
                        self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
                    } else {
                        self.move_to(self.selected_range.start, window, cx);
                    }
                    cx.stop_propagation();
                }
                "right" => {
                    if shift {
                        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
                    } else if self.selected_range.is_empty() {
                        self.move_to(self.next_boundary(self.cursor_offset()), window, cx);
                    } else {
                        self.move_to(self.selected_range.end, window, cx);
                    }
                    cx.stop_propagation();
                }
                "up" => {
                    self.move_vertical(-1, shift, window, cx);
                    cx.stop_propagation();
                }
                "down" => {
                    self.move_vertical(1, shift, window, cx);
                    cx.stop_propagation();
                }
                "pageup" => {
                    self.move_vertical(-10, shift, window, cx);
                    cx.stop_propagation();
                }
                "pagedown" => {
                    self.move_vertical(10, shift, window, cx);
                    cx.stop_propagation();
                }
                "home" => {
                    let (start, _) = self.line_bounds_at(self.cursor_offset());
                    if shift {
                        self.select_to(start, window, cx);
                    } else {
                        self.move_to(start, window, cx);
                    }
                    cx.stop_propagation();
                }
                "end" => {
                    let (_, end) = self.line_bounds_at(self.cursor_offset());
                    if shift {
                        self.select_to(end, window, cx);
                    } else {
                        self.move_to(end, window, cx);
                    }
                    cx.stop_propagation();
                }
                "backspace" => {
                    if self.selected_range.is_empty() {
                        let prev = self.previous_boundary(self.cursor_offset());
                        if self.cursor_offset() != prev {
                            self.select_to(prev, window, cx);
                            self.replace_text_in_range(None, "", window, cx);
                        }
                    } else {
                        self.replace_text_in_range(None, "", window, cx);
                    }
                    cx.stop_propagation();
                }
                "delete" => {
                    if self.selected_range.is_empty() {
                        let next = self.next_boundary(self.cursor_offset());
                        if self.cursor_offset() != next {
                            self.select_to(next, window, cx);
                            self.replace_text_in_range(None, "", window, cx);
                        }
                    } else {
                        self.replace_text_in_range(None, "", window, cx);
                    }
                    cx.stop_propagation();
                }
                "enter" => {
                    if !shift && self.selected_range.is_empty() {
                        let cursor_char = self.byte_to_char(self.cursor_offset());
                        let mut trial = self.content.clone();
                        if let Some(new_char) = handle_smart_enter(&mut trial, cursor_char) {
                            self.push_undo();
                            self.content = trial;
                            self.mark_content_changed();
                            let new_byte = self.char_to_byte(new_char);
                            self.selected_range = new_byte..new_byte;
                            self.selection_reversed = false;
                            self.preferred_x = None;
                            self.ensure_cursor_visible();
                            (self.on_change)(&self.content, window, cx);
                            cx.notify();
                            cx.stop_propagation();
                            return;
                        }
                    }
                    self.replace_text_in_range(None, "\n", window, cx);
                    cx.stop_propagation();
                }
                "tab" if !shift => {
                    if self.inline_math && self.selected_range.is_empty() {
                        let byte_pos = self.cursor_offset();
                        let line_idx = self.content[..byte_pos].matches('\n').count();
                        let (line_start, line_end) = self.line_bounds_at(byte_pos);
                        let line_trim = self.content[line_start..line_end].trim_end();
                        if line_trim.ends_with('=') {
                            self.ensure_parsed_caches();
                            if let Some(res) = self.cached_math.iter().find(|m| m.line_idx == line_idx).cloned() {
                                self.push_undo();
                                let insert_str = if self.content[..line_end].ends_with(' ') {
                                    res.formatted.clone()
                                } else {
                                    format!(" {}", res.formatted)
                                };
                                self.content.insert_str(line_end, &insert_str);
                                self.mark_content_changed();
                                let new_byte = line_end + insert_str.len();
                                self.selected_range = new_byte..new_byte;
                                self.selection_reversed = false;
                                self.ensure_cursor_visible();
                                (self.on_change)(&self.content, window, cx);
                                cx.notify();
                                cx.stop_propagation();
                                return;
                            }
                        }
                    }
                    self.replace_text_in_range(None, "  ", window, cx);
                    cx.stop_propagation();
                }
                _ => {}
            }
        }
    }
}

impl Focusable for MarkdownEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for MarkdownEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.push_undo();
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());

        let clean = new_text.replace("\r\n", "\n");
        self.content =
            self.content[0..range.start].to_owned() + &clean + &self.content[range.end..];
        self.mark_content_changed();
        let next = range.start + clean.len();
        self.selected_range = next..next;
        self.selection_reversed = false;
        self.marked_range = None;
        self.preferred_x = None;
        self.ensure_cursor_visible();
        window.notify_text_input_changed(&self.focus_handle);
        (self.on_change)(&self.content, window, cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());

        let clean = new_text.replace("\r\n", "\n");
        self.content =
            self.content[0..range.start].to_owned() + &clean + &self.content[range.end..];
        self.mark_content_changed();
        self.marked_range = (!clean.is_empty()).then_some(range.start..range.start + clean.len());
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_len_utf16 = clean.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|sel| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + sel.start.min(inserted_len_utf16)
                        ..insertion_start_utf16 + sel.end.min(inserted_len_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + clean.len()..range.start + clean.len());
        self.selection_reversed = false;
        window.notify_text_input_changed(&self.focus_handle);
        (self.on_change)(&self.content, window, cx);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let (p0, lh) = self.position_for_byte(range.start)?;
        let (p1, _) = self.position_for_byte(range.end)?;
        let _ = bounds;
        Some(Bounds::from_corners(p0, point(p1.x, p1.y + lh)))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let utf8 = self.index_for_mouse_position(point);
        Some(self.offset_to_utf16(utf8))
    }
}

impl Render for MarkdownEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        self.ensure_parsed_caches();

        let mut checkbox_overlays: Vec<ChecklistOverlay> = Vec::new();
        let mut math_overlays: Vec<MathOverlay> = Vec::new();

        if let Some(ref cache) = self.layout_cache {
            let view_h = f32::from(self.last_bounds.size.height);
            for &span in &self.cached_checklists {
                if let Some(line) = cache.lines.get(span.line_idx) {
                    let local_pos = line
                        .wrapped
                        .as_ref()
                        .and_then(|w| w.position_for_index(span.box_start_in_line_byte, line.line_height))
                        .unwrap_or_else(|| point(px(0.0), px(0.0)));
                    let end_pos = line
                        .wrapped
                        .as_ref()
                        .and_then(|w| w.position_for_index(span.box_end_in_line_byte, line.line_height))
                        .unwrap_or_else(|| point(px(24.0), px(0.0)));
                    let y_rel = (line.y_top - self.scroll_offset_y) + f32::from(local_pos.y)
                        + (f32::from(line.line_height) - 14.0) * 0.5;
                    if y_rel + 16.0 >= 0.0 && y_rel <= view_h {
                        let box_mid_x = (f32::from(local_pos.x) + f32::from(end_pos.x)) * 0.5;
                        checkbox_overlays.push(ChecklistOverlay {
                            span,
                            x: (box_mid_x - 7.0).max(0.0),
                            y: y_rel,
                        });
                    }
                }
            }

            for res in &self.cached_math {
                if let Some(line) = cache.lines.get(res.line_idx) {
                    let y_center =
                        (line.y_top - self.scroll_offset_y) + f32::from(line.line_height) * 0.5;
                    if y_center + 14.0 >= 0.0 && y_center - 14.0 <= view_h {
                        let badge_text = if res.has_trailing_equals {
                            res.formatted.clone()
                        } else {
                            format!("= {}", res.formatted)
                        };
                        math_overlays.push(MathOverlay {
                            line_idx: res.line_idx,
                            y_center,
                            badge_text,
                            copy_value: res.formatted.clone(),
                        });
                    }
                }
            }
        }

        let editor_entity = cx.entity().clone();
        let on_copy_math = self.on_copy_math.clone();
        let has_math = !self.cached_math.is_empty();

        div()
            .id("markdown_editor_root")
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .track_focus(&self.focus_handle)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_scroll_wheel))
            .on_key_down(cx.listener(Self::on_key_down))
            .child(MarkdownEditorElement {
                editor: editor_entity.clone(),
                has_math,
            })
            .children(checkbox_overlays.into_iter().map(|ov| {
                let entity = editor_entity.clone();
                let span = ov.span;
                div()
                    .absolute()
                    .left(px(ov.x))
                    .top(px(ov.y))
                    .child(
                        GlassCheckbox::new(
                            SharedString::from(format!("md_cb_{}", span.line_idx)),
                            span.checked,
                            p,
                        )
                        .compact()
                        .tooltip(if span.checked {
                            "Click to uncheck"
                        } else {
                            "Click to check"
                        })
                        .on_toggle(move |_, window, cx| {
                            entity.update(cx, |ed, cx| {
                                ed.toggle_checkbox_at_span(span, window, cx);
                            });
                        }),
                    )
                    .into_any_element()
            }))
            .children(math_overlays.into_iter().map(move |ov| -> AnyElement {
                let copy_val = ov.copy_value.clone();
                let on_copy = on_copy_math.clone();
                let tip: SharedString = "Click to copy result (or press Tab after =)".into();
                div()
                    .id(SharedString::from(format!("math_badge_{}", ov.line_idx)))
                    .absolute()
                    .right(px(2.0))
                    .top(px(ov.y_center - 10.0))
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(6.0))
                    .bg(p.math_badge_fill)
                    .hover(move |s| s.bg(with_alpha(p.accent_fill, 0.32)))
                    .cursor_pointer()
                    .tooltip(make_glass_tooltip(tip, p))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_val.clone()));
                        on_copy(copy_val.clone(), window, cx);
                    })
                    .font(editor_font(&self.font_family, false, false))
                    .text_size(px((self.font_size * 0.80).clamp(10.0, 14.0)))
                    .text_color(p.math_badge_text)
                    .child(ov.badge_text)
                    .into_any_element()
            }))
    }
}

struct MarkdownEditorElement {
    editor: Entity<MarkdownEditor>,
    has_math: bool,
}

struct EditorPrepaintState {
    cache: Rc<EditorLayoutCache>,
    selection_quads: Vec<PaintQuad>,
    cursor_quad: Option<PaintQuad>,
}

impl Element for MarkdownEditorElement {
    type RequestLayoutState = ();
    type PrepaintState = EditorPrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let wrap_w = if self.has_math {
            px((f32::from(bounds.size.width) - 78.0).max(120.0))
        } else {
            px((f32::from(bounds.size.width) - 4.0).max(120.0))
        };
        let scale_factor = window.scale_factor();

        let (
            p,
            selected_range,
            cursor_byte,
            scroll_y,
            focused,
            bounds_changed,
            has_overlays,
            desired_key,
            cached,
        ) = {
            let ed = self.editor.read(cx);
            let p = ed.palette;
            let desired_key = EditorLayoutKey {
                content_version: ed.content_version,
                wrap_w_bits: f32::from(wrap_w).to_bits(),
                scale_factor_bits: scale_factor.to_bits(),
                font_family: ed.font_family.clone(),
                font_size_bits: ed.font_size.to_bits(),
                markdown_highlighting: ed.markdown_highlighting,
                is_light: p.is_light,
                primary_text_bits: [
                    p.primary_text.h.to_bits(),
                    p.primary_text.s.to_bits(),
                    p.primary_text.l.to_bits(),
                    p.primary_text.a.to_bits(),
                ],
                accent_bits: [
                    p.accent_fill.h.to_bits(),
                    p.accent_fill.s.to_bits(),
                    p.accent_fill.l.to_bits(),
                    p.accent_fill.a.to_bits(),
                ],
            };
            let cached = ed
                .layout_cache
                .as_ref()
                .filter(|c| c.key == desired_key)
                .cloned();
            let has_overlays = !ed.cached_checklists.is_empty() || !ed.cached_math.is_empty();
            (
                p,
                ed.selected_range.clone(),
                ed.cursor_offset(),
                ed.scroll_offset_y,
                ed.focus_handle.is_focused(window),
                ed.last_bounds != bounds,
                has_overlays,
                desired_key,
                cached,
            )
        };

        let cache = if let Some(hit) = cached {
            if bounds_changed {
                self.editor.update(cx, |ed, _| {
                    ed.last_bounds = bounds;
                });
                if has_overlays {
                    window.request_animation_frame();
                }
            }
            hit
        } else {
            let (styled_lines, raw_lines_owned, is_empty, base_font_size, font_family) = {
                let ed = self.editor.read(cx);
                let styled_lines = build_markdown_lines(
                    &ed.content,
                    &ed.font_family,
                    ed.font_size,
                    &p,
                    ed.markdown_highlighting,
                );
                let raw_lines_owned: Vec<String> = ed
                    .content
                    .split('\n')
                    .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
                    .collect();
                (
                    styled_lines,
                    raw_lines_owned,
                    ed.content.is_empty(),
                    ed.font_size,
                    ed.font_family.clone(),
                )
            };

            let raw_split_lens: Vec<usize> = {
                let ed = self.editor.read(cx);
                ed.content.split('\n').map(|r| r.len()).collect()
            };

            let mut laid_out = Vec::with_capacity(raw_lines_owned.len());
            let mut running_y = 0.0_f32;
            let mut running_byte = 0usize;

            for ((line, raw_len), styled) in raw_lines_owned
                .iter()
                .zip(raw_split_lens.iter())
                .zip(styled_lines.iter())
            {
                let line_height = px((styled.font_size * 1.42).round());
                let byte_start = running_byte;
                let byte_end = running_byte + line.len();
                running_byte += *raw_len + 1;

                let wrapped = if line.is_empty() {
                    None
                } else {
                    window
                        .text_system()
                        .shape_text(
                            SharedString::from(line.clone()),
                            px(styled.font_size),
                            &styled.runs,
                            Some(wrap_w),
                            None,
                        )
                        .ok()
                        .and_then(|mut v| v.pop())
                };

                let height = wrapped
                    .as_ref()
                    .map_or(f32::from(line_height), |w| f32::from(w.size(line_height).height));

                laid_out.push(LaidOutEditorLine {
                    byte_start,
                    byte_end,
                    y_top: running_y,
                    height,
                    line_height,
                    line_bg: styled.line_bg,
                    wrapped,
                });
                running_y += height;
            }

            let placeholder = if is_empty {
                let run = gpui::TextRun {
                    len: "Start typing...".len(),
                    font: editor_font(&font_family, false, false),
                    color: p.muted_text,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                window
                    .text_system()
                    .shape_text(
                        SharedString::from("Start typing..."),
                        px(base_font_size),
                        &[run],
                        Some(wrap_w),
                        None,
                    )
                    .ok()
                    .and_then(|mut v| v.pop())
            } else {
                None
            };

            let built = Rc::new(EditorLayoutCache {
                key: desired_key,
                lines: laid_out,
                total_height: running_y,
                placeholder,
            });

            self.editor.update(cx, |ed, _| {
                ed.layout_cache = Some(built.clone());
                ed.last_bounds = bounds;
            });
            if has_overlays {
                window.request_animation_frame();
            }
            built
        };

        let mut selection_quads = Vec::new();
        let mut cursor_quad = None;
        let view_h = f32::from(bounds.size.height);

        if focused {
            if selected_range.is_empty() {
                if let Some(line) = cache
                    .lines
                    .iter()
                    .find(|l| cursor_byte >= l.byte_start && cursor_byte <= l.byte_end)
                    .or_else(|| cache.lines.last())
                {
                    let local = cursor_byte
                        .saturating_sub(line.byte_start)
                        .min(line.byte_end - line.byte_start);
                    let pos = line
                        .wrapped
                        .as_ref()
                        .and_then(|w| w.position_for_index(local, line.line_height))
                        .unwrap_or_else(|| point(px(0.0), px(0.0)));
                    cursor_quad = Some(fill(
                        Bounds::new(
                            point(
                                bounds.left() + pos.x,
                                bounds.top() + px(line.y_top - scroll_y) + pos.y + px(2.0),
                            ),
                            size(px(1.6), line.line_height - px(4.0)),
                        ),
                        p.accent_fill,
                    ));
                }
            } else {
                for line in &cache.lines {
                    let rel_y = line.y_top - scroll_y;
                    if rel_y + line.height < 0.0 || rel_y > view_h {
                        continue;
                    }
                    if selected_range.end <= line.byte_start || selected_range.start >= line.byte_end {
                        if selected_range.start <= line.byte_start && selected_range.end > line.byte_end
                        {
                            selection_quads.push(fill(
                                Bounds::new(
                                    point(
                                        bounds.left(),
                                        bounds.top() + px(rel_y),
                                    ),
                                    size(px(8.0), line.line_height),
                                ),
                                p.selection_fill,
                            ));
                        }
                        continue;
                    }
                    let ls = selected_range.start.max(line.byte_start) - line.byte_start;
                    let le = selected_range.end.min(line.byte_end) - line.byte_start;
                    if let Some(ref w) = line.wrapped {
                        let p0 = w
                            .position_for_index(ls, line.line_height)
                            .unwrap_or_else(|| point(px(0.0), px(0.0)));
                        let p1 = w
                            .position_for_index(le, line.line_height)
                            .unwrap_or_else(|| point(w.width(), px(0.0)));
                        if (f32::from(p0.y) - f32::from(p1.y)).abs() < 1.0 {
                            let width = (p1.x - p0.x).max(px(4.0));
                            selection_quads.push(fill(
                                Bounds::new(
                                    point(
                                        bounds.left() + p0.x,
                                        bounds.top() + px(rel_y) + p0.y,
                                    ),
                                    size(width, line.line_height),
                                ),
                                p.selection_fill,
                            ));
                        } else {
                            let y0 = f32::from(p0.y);
                            let y1 = f32::from(p1.y);
                            let lh = f32::from(line.line_height);
                            selection_quads.push(fill(
                                Bounds::new(
                                    point(
                                        bounds.left() + p0.x,
                                        bounds.top() + px(rel_y + y0),
                                    ),
                                    size((wrap_w - p0.x).max(px(8.0)), line.line_height),
                                ),
                                p.selection_fill,
                            ));
                            let mut row_y = y0 + lh;
                            while row_y + 1.0 < y1 {
                                selection_quads.push(fill(
                                    Bounds::new(
                                        point(
                                            bounds.left(),
                                            bounds.top() + px(rel_y + row_y),
                                        ),
                                        size(wrap_w, line.line_height),
                                    ),
                                    p.selection_fill,
                                ));
                                row_y += lh;
                            }
                            selection_quads.push(fill(
                                Bounds::new(
                                    point(
                                        bounds.left(),
                                        bounds.top() + px(rel_y + y1),
                                    ),
                                    size(p1.x.max(px(4.0)), line.line_height),
                                ),
                                p.selection_fill,
                            ));
                        }
                    }
                }
            }
        }

        EditorPrepaintState {
            cache,
            selection_quads,
            cursor_quad,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let ed = self.editor.read(cx);
        let focus_handle = ed.focus_handle.clone();
        let scroll_y = ed.scroll_offset_y;
        let font_size = ed.font_size;
        let view_h = f32::from(bounds.size.height);

        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );

        for quad in prepaint.selection_quads.drain(..) {
            window.paint_quad(quad);
        }

        if let Some(ref placeholder) = prepaint.cache.placeholder {
            let lh = px((font_size * 1.42).round());
            let _ = placeholder.paint(bounds.origin, lh, TextAlign::Left, Some(bounds), window, cx);
        }

        for line in &prepaint.cache.lines {
            let rel_y = line.y_top - scroll_y;
            if rel_y + line.height < 0.0 || rel_y > view_h {
                continue;
            }
            let origin = point(bounds.left(), bounds.top() + px(rel_y));
            if let Some(bg) = line.line_bg {
                let mut bg_quad = fill(
                    Bounds::new(origin, size(bounds.size.width, px(line.height))),
                    bg,
                );
                bg_quad.corner_radii = px(4.0).into();
                window.paint_quad(bg_quad);
            }
            if let Some(ref w) = line.wrapped {
                let _ = w.paint_background(
                    origin,
                    line.line_height,
                    TextAlign::Left,
                    Some(bounds),
                    window,
                    cx,
                );
                let _ = w.paint(
                    origin,
                    line.line_height,
                    TextAlign::Left,
                    Some(bounds),
                    window,
                    cx,
                );
            }
        }

        if let Some(cursor) = prepaint.cursor_quad.take() {
            window.paint_quad(cursor);
        }
    }
}
