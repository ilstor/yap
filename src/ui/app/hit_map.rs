use ratatui::layout::Rect;

use super::types::{RequestTab, ResponseTab};

/// Which pane's vertical scrollbar is being interacted with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarTarget {
    RequestView,
    RequestEdit,
    ResponseView,
}

/// Geometry and scroll bounds of a rendered vertical scrollbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScrollbarHit {
    pub track: Rect,
    pub thumb_start: u16,
    pub thumb_len: u16,
    pub max_scroll: usize,
}

/// Active mouse drag state for a vertical scrollbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ScrollbarDrag {
    pub(super) target: ScrollbarTarget,
    pub(super) track: Rect,
    pub(super) thumb_len: u16,
    pub(super) max_scroll: usize,
    pub(super) grab_offset: u16,
}

/// Compute scrollbar geometry for `track`, returning `None` when content fits
/// within `viewport_height` (`max_scroll == 0`) or `track` is empty.
pub(crate) fn compute_scrollbar_hit(
    track: Rect,
    scroll: usize,
    total_lines: usize,
    viewport_height: usize,
) -> Option<ScrollbarHit> {
    let h = viewport_height.max(1);
    let max_scroll = total_lines.saturating_sub(h);
    if max_scroll == 0 || track.height == 0 || track.width == 0 {
        return None;
    }
    let track_h = track.height as usize;
    let max_thumb = track_h.saturating_sub(usize::from(track_h >= 2));
    let thumb_len = ((h * track_h) / total_lines).max(1).min(max_thumb.max(1));
    let travel = track_h.saturating_sub(thumb_len);
    let clamped_scroll = scroll.min(max_scroll);
    let thumb_start = if travel == 0 {
        0
    } else {
        (clamped_scroll * travel + max_scroll / 2) / max_scroll
    };
    Some(ScrollbarHit {
        track,
        thumb_start: thumb_start as u16,
        thumb_len: thumb_len as u16,
        max_scroll,
    })
}

pub const DEFAULT_REQUEST_SPLIT_RATIO: f32 = 0.42;
pub const MIN_PANE_HEIGHT: u16 = 4;

/// Compute `(request_height, separator_height, response_height)` for a vertical
/// split container of `total_height` rows given `ratio` in `[0.0, 1.0]`.
pub fn compute_split_heights(total_height: u16, ratio: f32) -> (u16, u16, u16) {
    if total_height == 0 {
        return (0, 0, 0);
    }
    if total_height == 1 {
        return (1, 0, 0);
    }
    if total_height == 2 {
        return (1, 0, 1);
    }

    let avail = total_height - 1;
    let min_each = if avail >= MIN_PANE_HEIGHT * 2 {
        MIN_PANE_HEIGHT
    } else {
        (avail / 2).max(1)
    };
    let max_req = avail - min_each;
    let clamped_ratio = ratio.clamp(0.0, 1.0);
    let desired = (avail as f32 * clamped_ratio).round() as u16;
    let req_h = desired.clamp(min_each, max_req);
    let resp_h = avail - req_h;
    (req_h, 1, resp_h)
}

/// Clickable screen regions recorded during the most recent frame draw so
/// [`App::handle_mouse`] can hit-test without knowing layout geometry.
#[derive(Debug, Clone, Default)]
pub struct HitMap {
    pub sidebar_toggle: Rect,
    pub theme_badge: Rect,
    pub env_badge: Rect,
    pub list_area: Rect,
    pub list_inner: Rect,
    pub list_scroll_offset: usize,
    pub url_area: Rect,
    pub url_edit_text: Rect,
    pub method_badge: Rect,
    pub save_button: Rect,
    pub send_button: Rect,
    pub request_area: Rect,
    pub request_inner: Rect,
    pub request_scroll_offset: usize,
    pub request_max_scroll: u16,
    pub request_scrollbar: Option<ScrollbarHit>,
    pub kv_edit_text: Rect,
    pub body_editor_inner: Rect,
    pub body_editor_scroll: usize,
    pub body_editor_scrollbar: Option<ScrollbarHit>,
    pub request_tabs: Vec<(Rect, RequestTab)>,
    pub split_container: Rect,
    pub pane_separator: Rect,
    pub response_area: Rect,
    pub response_max_scroll: u16,
    pub response_scrollbar: Option<ScrollbarHit>,
    pub response_tabs: Vec<(Rect, ResponseTab)>,
    pub response_collapsible: Vec<CollapsibleHit>,
    pub env_modal: Option<EnvModalHitMap>,
    pub theme_modal: Option<ThemeModalHitMap>,
    pub method_modal: Option<MethodModalHitMap>,
    pub add_modal: Option<AddModalHitMap>,
}

/// A clickable collapse gutter in the response Body pane: `start`/`height`
/// are wrapped-row offsets into the response content, before scrolling.
#[derive(Debug, Clone)]
pub struct CollapsibleHit {
    pub start: usize,
    pub height: usize,
    pub path: Vec<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct AddModalHitMap {
    pub popup: Rect,
    pub options_inner: Rect,
    pub confirm_button: Rect,
    pub cancel_button: Rect,
}

#[derive(Debug, Clone, Default)]
pub struct MethodModalHitMap {
    pub popup: Rect,
    pub methods_inner: Rect,
    pub apply_button: Rect,
    pub close_button: Rect,
}

#[derive(Debug, Clone, Default)]
pub struct ThemeModalHitMap {
    pub popup: Rect,
    pub themes_inner: Rect,
    pub apply_button: Rect,
    pub close_button: Rect,
}

#[derive(Debug, Clone, Default)]
pub struct EnvModalHitMap {
    pub popup: Rect,
    pub envs_inner: Rect,
    pub apply_button: Rect,
    pub secrets_button: Rect,
    pub close_button: Rect,
}

pub(super) fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    rect.width > 0
        && rect.height > 0
        && col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

/// OS mouse pointer shape emitted via OSC 22 based on what is under the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseCursor {
    #[default]
    Default,
    Text,
    Pointer,
    NsResize,
}

impl MouseCursor {
    /// Standard OSC 22 escape sequence using W3C CSS cursor names and ST (`ESC \`).
    pub fn osc22_sequence(self) -> &'static str {
        match self {
            Self::Default => "\x1b]22;\x1b\\",
            Self::Text => "\x1b]22;text\x1b\\",
            Self::Pointer => "\x1b]22;pointer\x1b\\",
            Self::NsResize => "\x1b]22;ns-resize\x1b\\",
        }
    }
}
