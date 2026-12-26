//! Lightweight single-line text input for GPUI 0.3 with IME (Chinese/CJK) support,
//! password masking, cursor movement, clipboard copy/paste, and Tab/Enter navigation.

use gpui::*;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

actions!(
    cloudcove_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Home,
        End,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Submit,
        Tab,
    ]
);

pub fn bind_keys(cx: &mut App) {
    let ctx = Some("CloudCoveInput");
    #[cfg(target_os = "macos")]
    let (sel_all, copy, cut, paste) = ("cmd-a", "cmd-c", "cmd-x", "cmd-v");
    #[cfg(not(target_os = "macos"))]
    let (sel_all, copy, cut, paste) = ("ctrl-a", "ctrl-c", "ctrl-x", "ctrl-v");

    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("home", Home, ctx),
        KeyBinding::new("end", End, ctx),
        KeyBinding::new(sel_all, SelectAll, ctx),
        KeyBinding::new(copy, Copy, ctx),
        KeyBinding::new(cut, Cut, ctx),
        KeyBinding::new(paste, Paste, ctx),
        KeyBinding::new("enter", Submit, ctx),
        KeyBinding::new("tab", Tab, ctx),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    Submit,
    Tab,
    Changed,
}

pub struct TextInput {
    focus_handle: FocusHandle,
    value: String,
    selected_range: Range<usize>,
    marked_range: Option<Range<usize>>,
    placeholder: SharedString,
    masked: bool,
    dark: bool,
    pill: bool,
}

impl EventEmitter<InputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, masked: bool, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            value: String::new(),
            selected_range: 0..0,
            marked_range: None,
            placeholder: placeholder.into(),
            masked,
            dark: false,
            pill: false,
        }
    }

    pub fn with_value(mut self, initial: impl Into<String>) -> Self {
        self.value = initial.into();
        let len = self.value.len();
        self.selected_range = len..len;
        self
    }

    pub fn with_dark(mut self, dark: bool) -> Self {
        self.dark = dark;
        self
    }

    pub fn with_pill(mut self, pill: bool) -> Self {
        self.pill = pill;
        self
    }

    pub fn set_dark(&mut self, dark: bool, cx: &mut Context<Self>) {
        if self.dark != dark {
            self.dark = dark;
            cx.notify();
        }
    }

    pub fn text(&self) -> &str {
        &self.value
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.value = text.into();
        let len = self.value.len();
        self.selected_range = len..len;
        self.marked_range = None;
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.set_text("", cx);
    }

    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    fn clamp_boundary(&self, idx: usize) -> usize {
        let mut i = idx.min(self.value.len());
        while i > 0 && !self.value.is_char_boundary(i) {
            i -= 1;
        }
        i
    }

    fn prev_grapheme(&self, offset: usize) -> usize {
        self.value[..offset]
            .grapheme_indices(true)
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    fn next_grapheme(&self, offset: usize) -> usize {
        self.value[offset..]
            .grapheme_indices(true)
            .nth(1)
            .map(|(i, _)| offset + i)
            .unwrap_or(self.value.len())
    }

    fn offset_from_utf16(&self, utf16_offset: usize) -> usize {
        let mut u16_count = 0usize;
        for (byte_idx, ch) in self.value.char_indices() {
            if u16_count >= utf16_offset {
                return byte_idx;
            }
            u16_count += ch.len_utf16();
        }
        self.value.len()
    }

    fn offset_to_utf16(&self, byte_offset: usize) -> usize {
        let clamped = self.clamp_boundary(byte_offset);
        self.value[..clamped].encode_utf16().count()
    }

    fn range_from_utf16(&self, range: Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn replace_utf8(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        let start = self.clamp_boundary(range.start);
        let end = self.clamp_boundary(range.end).max(start);
        // Keep single-line input clean.
        let clean = text.replace(['\r', '\n'], "");
        self.value.replace_range(start..end, &clean);
        let cursor = start + clean.len();
        self.selected_range = cursor..cursor;
        self.marked_range = None;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn on_backspace(&mut self, _: &Backspace, _window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            if self.selected_range.start > 0 {
                let prev = self.prev_grapheme(self.selected_range.start);
                self.replace_utf8(prev..self.selected_range.start, "", cx);
            }
        } else {
            self.replace_utf8(self.selected_range.clone(), "", cx);
        }
    }

    fn on_delete(&mut self, _: &Delete, _window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            if self.selected_range.end < self.value.len() {
                let next = self.next_grapheme(self.selected_range.end);
                self.replace_utf8(self.selected_range.end..next, "", cx);
            }
        } else {
            self.replace_utf8(self.selected_range.clone(), "", cx);
        }
    }

    fn on_left(&mut self, _: &Left, _window: &mut Window, cx: &mut Context<Self>) {
        let pos = if self.selected_range.is_empty() {
            self.prev_grapheme(self.selected_range.start)
        } else {
            self.selected_range.start
        };
        self.selected_range = pos..pos;
        cx.notify();
    }

    fn on_right(&mut self, _: &Right, _window: &mut Window, cx: &mut Context<Self>) {
        let pos = if self.selected_range.is_empty() {
            self.next_grapheme(self.selected_range.end)
        } else {
            self.selected_range.end
        };
        self.selected_range = pos..pos;
        cx.notify();
    }

    fn on_home(&mut self, _: &Home, _window: &mut Window, cx: &mut Context<Self>) {
        self.selected_range = 0..0;
        cx.notify();
    }

    fn on_end(&mut self, _: &End, _window: &mut Window, cx: &mut Context<Self>) {
        let len = self.value.len();
        self.selected_range = len..len;
        cx.notify();
    }

    fn on_select_all(&mut self, _: &SelectAll, _window: &mut Window, cx: &mut Context<Self>) {
        self.selected_range = 0..self.value.len();
        cx.notify();
    }

    fn on_copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.masked && !self.selected_range.is_empty() {
            let s = self.value[self.selected_range.clone()].to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(s));
        }
    }

    fn on_cut(&mut self, _: &Cut, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.masked && !self.selected_range.is_empty() {
            let s = self.value[self.selected_range.clone()].to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(s));
            self.replace_utf8(self.selected_range.clone(), "", cx);
        }
    }

    fn on_paste(&mut self, _: &Paste, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_utf8(self.selected_range.clone(), &text, cx);
        }
    }

    fn on_submit(&mut self, _: &Submit, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::Submit);
    }

    fn on_tab(&mut self, _: &Tab, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(InputEvent::Tab);
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(range_utf16);
        *adjusted_range = Some(self.range_to_utf16(&range));
        Some(self.value[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: false,
        })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        self.replace_utf8(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        let start = self.clamp_boundary(range.start);
        let end = self.clamp_boundary(range.end).max(start);
        let clean = new_text.replace(['\r', '\n'], "");
        self.value.replace_range(start..end, &clean);
        if clean.is_empty() {
            self.marked_range = None;
            self.selected_range = start..start;
        } else {
            self.marked_range = Some(start..start + clean.len());
            if let Some(sel) = new_selected_range_utf16 {
                let s = self.offset_from_utf16(self.offset_to_utf16(start) + sel.start);
                let e = self.offset_from_utf16(self.offset_to_utf16(start) + sel.end);
                self.selected_range = s..e;
            } else {
                let end_pos = start + clean.len();
                self.selected_range = end_pos..end_pos;
            }
        }
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(element_bounds)
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.offset_to_utf16(self.value.len()))
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let focus = self.focus_handle.clone();
        let entity = cx.entity().clone();
        let selected_all = !self.value.is_empty()
            && self.selected_range.start == 0
            && self.selected_range.end == self.value.len();

        let (before, after): (String, String) = if self.masked {
            let before_chars = self.value[..self.selected_range.end].chars().count();
            let after_chars = self.value[self.selected_range.end..].chars().count();
            ("•".repeat(before_chars), "•".repeat(after_chars))
        } else {
            (
                self.value[..self.selected_range.end].to_string(),
                self.value[self.selected_range.end..].to_string(),
            )
        };

        let (bg, border, text_col, ph_col, sel_bg, caret_col) = if self.dark {
            (
                if focused { rgb(0x171b26) } else { rgb(0x1c212e) },
                if focused { rgb(0x6e9bff) } else { rgb(0x2b3347) },
                rgb(0xe6e8f2),
                rgb(0x8c93a8),
                rgb(0x1a3366),
                rgb(0x6e9bff),
            )
        } else {
            (
                if focused { rgb(0xffffff) } else { rgb(0xf7f8fd) },
                if focused { rgb(0x0050cb) } else { rgb(0xe2e6f2) },
                rgb(0x191b24),
                rgb(0x727687),
                rgb(0xe3ecff),
                rgb(0x0050cb),
            )
        };

        div()
            .id(ElementId::Name(format!("input-{}", entity.entity_id()).into()))
            .key_context("CloudCoveInput")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_backspace))
            .on_action(cx.listener(Self::on_delete))
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_home))
            .on_action(cx.listener(Self::on_end))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_cut))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_submit))
            .on_action(cx.listener(Self::on_tab))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                window.focus(&this.focus_handle, cx);
                let len = this.value.len();
                this.selected_range = len..len;
                cx.notify();
            }))
            .relative()
            .flex()
            .items_center()
            .h(if self.pill { px(32.) } else { px(38.) })
            .px(if self.pill { px(14.) } else { px(12.) })
            .w_full()
            .rounded(if self.pill { px(999.) } else { px(12.) })
            .bg(bg)
            .border_1()
            .border_color(border)
            .text_size(if self.pill { px(12.5) } else { px(13.5) })
            .cursor_text()
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(if self.value.is_empty() {
                div()
                    .flex()
                    .items_center()
                    .child(if focused {
                        div().w(px(1.5)).h(px(16.)).bg(caret_col).mr(px(1.))
                    } else {
                        div()
                    })
                    .child(div().text_color(ph_col).child(self.placeholder.clone()))
            } else if selected_all && focused {
                div()
                    .px(px(2.))
                    .rounded(px(4.))
                    .bg(sel_bg)
                    .text_color(text_col)
                    .child(format!("{before}{after}"))
            } else {
                div()
                    .flex()
                    .items_center()
                    .text_color(text_col)
                    .whitespace_nowrap()
                    .child(before)
                    .child(if focused {
                        div().w(px(1.5)).h(px(16.)).bg(caret_col)
                    } else {
                        div()
                    })
                    .child(after)
            })
    }
}
