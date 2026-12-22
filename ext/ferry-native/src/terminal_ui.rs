//! Ghostty-backed terminal view (Phase 1 spike).
//!
//! A custom NSH component: program bytes are fed to a `libghostty-vt` terminal
//! on the engine thread; the render state is converted to row/cell paints and
//! drawn with NSH canvas. Keys are encoded by libghostty; text and IME come
//! through a hidden native input.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ghostty_vt::key::{Action, Encoder as KeyEncoder, Event as KeyEvent, Key, Mods, OptionAsAlt};
use ghostty_vt::mouse;
use ghostty_vt::render::{CellIterator, CursorVisualStyle, RowIteration, RowIterator};
use ghostty_vt::search::Search;
use ghostty_vt::selection::Selection;
use ghostty_vt::selection::gesture::{
    DragEvent, Gesture, Geometry as GestureGeometry, PressEvent as GPress, ReleaseEvent,
};
use ghostty_vt::selection::FormatOptions;
use ghostty_vt::style::{Palette, RgbColor, Underline};
use ghostty_vt::terminal::{
    Event as TermEvent, Mode, Options, Point as GPoint, PointCoordinate, PointSpace,
    ScrollViewport,
};
use ghostty_vt::{RenderState, Terminal};
use nsh_base::input;
use nsh_core::canvas::CanvasTextBaseline;
use nsh_core::prelude::*;

const BG: Rgb = Rgb { r: 10, g: 13, b: 19 };
const FG: Rgb = Rgb { r: 230, g: 235, b: 245 };
const CURSOR: Rgb = Rgb { r: 110, g: 168, b: 254 };
const SELECTION_BG: Rgb = Rgb { r: 38, g: 79, b: 120 };
const MATCH_BG: Rgb = Rgb { r: 90, g: 74, b: 28 };
const CURRENT_MATCH_BG: Rgb = Rgb { r: 166, g: 122, b: 20 };


static NEXT_TERMINAL_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static TERMINALS: RefCell<HashMap<u64, ViewState>> = RefCell::new(HashMap::new());
}

/// Feeds program output directly into a mounted terminal on the engine thread.
/// Returns false when the terminal is not mounted.
pub(crate) fn feed_terminal(id: u64, text: &str) -> bool {
    let state = TERMINALS.with(|m| m.borrow().get(&id).cloned());
    if let Some(state) = state {
        state.feed_bytes(text.as_bytes());
        true
    } else {
        false
    }
}

const ANSI: [Rgb; 16] = [
    Rgb { r: 0x3b, g: 0x40, b: 0x4a },
    Rgb { r: 0xff, g: 0x5c, b: 0x57 },
    Rgb { r: 0x4e, g: 0xc9, b: 0x6b },
    Rgb { r: 0xe5, g: 0xb9, b: 0x4f },
    Rgb { r: 0x61, g: 0xaf, b: 0xef },
    Rgb { r: 0xc6, g: 0x78, b: 0xdd },
    Rgb { r: 0x56, g: 0xb6, b: 0xc2 },
    Rgb { r: 0xb9, g: 0xbf, b: 0xc9 },
    Rgb { r: 0x6b, g: 0x72, b: 0x80 },
    Rgb { r: 0xff, g: 0x7b, b: 0x72 },
    Rgb { r: 0x7e, g: 0xe7, b: 0x8a },
    Rgb { r: 0xf6, g: 0xd3, b: 0x65 },
    Rgb { r: 0x79, g: 0xc0, b: 0xff },
    Rgb { r: 0xd2, g: 0xa8, b: 0xff },
    Rgb { r: 0x73, g: 0xd8, b: 0xe5 },
    Rgb { r: 0xf0, g: 0xf3, b: 0xfa },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rgb {
    r: u8,
    g: u8,
    b: u8,
}

impl From<RgbColor> for Rgb {
    fn from(c: RgbColor) -> Self {
        Rgb { r: c.r, g: c.g, b: c.b }
    }
}

impl Rgb {
    fn to_ghostty(self) -> RgbColor {
        RgbColor { r: self.r, g: self.g, b: self.b }
    }
}

fn hsla(c: Rgb, alpha: f32) -> Hsla {
    let rgba: Rgba = nsh_core::color::rgb(((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32);
    let mut h: Hsla = rgba.into();
    h.a *= alpha;
    h
}

fn full_palette() -> Palette {
    let mut out = [RgbColor { r: 0, g: 0, b: 0 }; 256];
    for (i, c) in ANSI.iter().enumerate() {
        out[i] = c.to_ghostty();
    }
    for i in 16..232 {
        let n = (i - 16) as u8;
        let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
        out[i] = RgbColor { r: level(n / 36), g: level((n / 6) % 6), b: level(n % 6) };
    }
    for i in 232..256 {
        let v = 8 + (i as u8 - 232) * 10;
        out[i] = RgbColor { r: v, g: v, b: v };
    }
    Palette(out)
}

#[derive(Clone, PartialEq)]
struct Metrics {
    font: String,
    bold: String,
    italic: String,
    bold_italic: String,
    cell_w: f32,
    line_h: f32,
    baseline: f32,
}

impl Metrics {
    fn font_for(&self, bold: bool, italic: bool) -> &str {
        match (bold, italic) {
            (false, false) => &self.font,
            (true, false) => &self.bold,
            (false, true) => &self.italic,
            (true, true) => &self.bold_italic,
        }
    }
}

#[derive(Clone, PartialEq)]
struct CellPaint {
    col: u16,
    text: String,
    fg: Rgb,
    bg: Option<Rgb>,
    bold: bool,
    italic: bool,
    underline: bool,
}

#[derive(Clone, Default, PartialEq)]
struct RowPaint {
    y: u16,
    cells: Vec<CellPaint>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CursorStyle {
    Block,
    Bar,
    Underline,
    Hollow,
}

struct CursorPaint {
    x: u16,
    y: u16,
    style: CursorStyle,
}

struct Ghost {
    term: Terminal,
    render: RenderState,
    row_iter: RowIterator,
    cell_iter: CellIterator,
    paints: Vec<RowPaint>,
    cursor: Option<CursorPaint>,
    cols: u16,
    rows: u16,
    cell_px: (u32, u32),
    search: Option<Search>,
    search_ranges: Vec<(u16, u16, u16)>,
    current_ranges: Vec<(u16, u16, u16)>,
    dirty_rows: Vec<u16>,
    clipboard: Vec<String>,
}

impl Ghost {
    fn new(cols: u16, rows: u16) -> Result<Self, String> {
        let mut term = Terminal::new(Options {
            cols,
            rows,
            max_scrollback: 10_000 * 2048,
        })
        .map_err(|e| format!("ghostty terminal: {e}"))?;
        let _ = term.set_default_color_palette(Some(full_palette()));
        let _ = term.set_default_fg_color(Some(FG.to_ghostty()));
        let _ = term.set_default_bg_color(Some(BG.to_ghostty()));
        let _ = term.set_default_cursor_color(Some(CURSOR.to_ghostty()));
        let render = RenderState::new().map_err(|e| format!("ghostty render state: {e}"))?;
        let row_iter = RowIterator::new().map_err(|e| format!("ghostty row iterator: {e}"))?;
        let cell_iter = CellIterator::new().map_err(|e| format!("ghostty cell iterator: {e}"))?;
        Ok(Ghost {
            term,
            render,
            row_iter,
            cell_iter,
            paints: Vec::new(),
            cursor: None,
            cols,
            rows,
            cell_px: (8, 18),
            search: None,
            search_ranges: Vec::new(),
            current_ranges: Vec::new(),
            dirty_rows: Vec::new(),
            clipboard: Vec::new(),
        })
    }

    /// Refreshes row paints from the render state. With `force_full == false`
    /// only rows libghostty marked dirty are rebuilt; otherwise every row is
    /// rebuilt (resize, scroll, search, selection, resize). Dirty rows are
    /// recorded in `dirty_rows` for the UI to repaint only those canvases.
    fn refresh(&mut self, force_full: bool) {
        let ranges_changed = self.update_search_ranges();
        let cols = self.cols;
        let rows = self.rows as usize;
        let full = force_full || self.paints.len() != rows || ranges_changed;
        let mut paints = if full {
            vec![RowPaint::default(); rows]
        } else {
            std::mem::take(&mut self.paints)
        };
        let mut changed: Vec<u16> = Vec::new();
        if full {
            changed.extend(0..rows as u16);
        }
        let mut cursor: Option<CursorPaint> = None;
        {
            let Ok(snap) = self.render.update(&self.term) else {
                self.paints = paints;
                self.dirty_rows = Vec::new();
                return;
            };
            let Ghost {
                row_iter,
                cell_iter,
                search_ranges,
                current_ranges,
                ..
            } = self;
            if let Ok(mut rows_iter) = row_iter.update(&snap) {
                if full {
                    while let Some(row) = rows_iter.next() {
                        let Ok(y) = row.viewport_y() else { continue };
                        if y < 0 || y as usize >= rows {
                            continue;
                        }
                        let y = y as u16;
                        paints[y as usize] = build_row(
                            row,
                            y,
                            cols,
                            cell_iter,
                            search_ranges,
                            current_ranges,
                        );
                    }
                } else {
                    while let Some((y, row)) = rows_iter.next_dirty() {
                        let y = y as usize;
                        if y >= rows {
                            continue;
                        }
                        let paint = build_row(
                            row,
                            y as u16,
                            cols,
                            cell_iter,
                            search_ranges,
                            current_ranges,
                        );
                        if paint != paints[y] {
                            paints[y] = paint;
                            changed.push(y as u16);
                        }
                    }
                }
            }
            if let Ok(cur) = snap.cursor() {
                if cur.visible {
                    if let Some(vp) = cur.viewport {
                        let style = match cur.visual_style {
                            CursorVisualStyle::Bar => CursorStyle::Bar,
                            CursorVisualStyle::Underline => CursorStyle::Underline,
                            CursorVisualStyle::BlockHollow => CursorStyle::Hollow,
                            _ => CursorStyle::Block,
                        };
                        cursor = Some(CursorPaint { x: vp.x, y: vp.y, style });
                    }
                }
            }
            let _ = snap.clean();
        }
        self.paints = paints;
        self.cursor = cursor;
        self.dirty_rows = changed;
    }

    fn take_dirty(&mut self) -> Vec<u16> {
        std::mem::take(&mut self.dirty_rows)
    }

    fn take_clipboard(&mut self) -> Vec<String> {
        std::mem::take(&mut self.clipboard)
    }

    fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        self.term.vt_write(bytes);
        let events: Vec<TermEvent> = self.term.events().collect();
        let mut replies = Vec::new();
        for ev in events {
            match ev {
                TermEvent::PtyWrite(b) => {
                    replies.push(String::from_utf8_lossy(&b).into_owned());
                }
                TermEvent::ClipboardWrite(write) => {
                    let mut chosen = None;
                    for content in write.contents {
                        if content.mime == "text/plain" || content.mime.starts_with("text/") {
                            if let Ok(text) = String::from_utf8(content.data) {
                                chosen = Some(text);
                                break;
                            }
                        }
                    }
                    if let Some(text) = chosen {
                        if !text.is_empty() {
                            self.clipboard.push(text);
                        }
                    }
                }
                _ => {}
            }
        }
        self.refresh(false);
        replies
    }

    fn resize(&mut self, cols: u16, rows: u16, cell_px: (u32, u32)) -> bool {
        if self.cols == cols && self.rows == rows && self.cell_px == cell_px {
            return false;
        }
        self.cols = cols;
        self.rows = rows;
        self.cell_px = cell_px;
        let _ = self.term.resize(cols, rows, cell_px.0.max(1), cell_px.1.max(1));
        self.refresh(true);
        true
    }

    fn reset(&mut self) {
        self.term.reset();
        self.search = None;
        self.search_ranges.clear();
        self.current_ranges.clear();
        self.refresh(true);
    }

    fn selection_text(&self) -> String {
        self.term
            .format_selection_alloc(FormatOptions::new())
            .ok()
            .flatten()
            .map(|b| String::from_utf8_lossy(&b).trim_end_matches('\n').to_owned())
            .unwrap_or_default()
    }

    fn tracking(&self) -> bool {
        self.term.is_mouse_tracking().unwrap_or(false)
    }

    /// Recomputes search highlight ranges; returns true when they changed
    /// (so the caller should rebuild every row).
    fn update_search_ranges(&mut self) -> bool {
        let cols = self.cols;
        let rows = self.rows;
        let mut search_ranges = Vec::new();
        let mut current_ranges = Vec::new();
        {
            let Ghost { term, search, .. } = self;
            if let Some(search) = search.as_mut() {
                let _ = search.run(&*term);
                if let Ok(list) = search.viewport_matches(&*term) {
                    for sel in &list {
                        ranges_for_selection(&*term, sel, cols, rows, &mut search_ranges);
                    }
                }
                if let Ok(Some(sel)) = search.selected_match(&*term) {
                    ranges_for_selection(&*term, &sel, cols, rows, &mut current_ranges);
                }
            }
        }
        let changed = search_ranges != self.search_ranges || current_ranges != self.current_ranges;
        self.search_ranges = search_ranges;
        self.current_ranges = current_ranges;
        changed
    }

    fn set_search(&mut self, query: Option<&str>) -> (usize, i64) {
        match query.filter(|q| !q.trim().is_empty()) {
            None => {
                self.search = None;
                self.search_ranges.clear();
                self.current_ranges.clear();
            }
            Some(q) => {
                if self.search.is_none() {
                    self.search = Search::new(&self.term).ok();
                }
                if let Some(search) = self.search.as_mut() {
                    let _ = search.set_select_scroll(Some(ghostty_vt::search::Scroll::IfNeeded));
                    let _ = search.set_needle(&self.term, Some(q));
                    let _ = search.run(&self.term);
                    let _ = search.select_next(&self.term);
                }
            }
        }
        self.refresh(true);
        self.search_counts()
    }

    fn search_step(&mut self, backwards: bool) -> (usize, i64) {
        if let Some(search) = self.search.as_mut() {
            let _ = search.run(&self.term);
            if backwards {
                let _ = search.select_prev(&self.term);
            } else {
                let _ = search.select_next(&self.term);
            }
        }
        self.refresh(true);
        self.search_counts()
    }

    fn search_counts(&self) -> (usize, i64) {
        match &self.search {
            Some(s) => {
                let count = s.total_matches().unwrap_or(0);
                let current = s.selected_index().ok().flatten().map(|i| i as i64).unwrap_or(-1);
                (count, current)
            }
            None => (0, -1),
        }
    }
}

fn build_row(
    row: &RowIteration<'_>,
    y: u16,
    cols: u16,
    cell_iter: &mut CellIterator,
    search_ranges: &[(u16, u16, u16)],
    current_ranges: &[(u16, u16, u16)],
) -> RowPaint {
    let row_sel = row.selection().ok().flatten();
    let mut cells_out: Vec<CellPaint> = Vec::new();
    if let Ok(mut cells) = cell_iter.update(row) {
        let mut col = 0u16;
        while let Some(cell) = cells.next() {
            if col >= cols {
                break;
            }
            let mut text = String::new();
            let _ = cell.graphemes_utf8(&mut text);
            let style = cell.style().unwrap_or_default();
            let fg_opt = cell.fg_color().ok().flatten().map(Rgb::from);
            let bg_opt = cell.bg_color().ok().flatten().map(Rgb::from);
            let mut fg = fg_opt.unwrap_or(FG);
            let mut bg = bg_opt;
            if style.inverse {
                let old_fg = fg;
                fg = bg.unwrap_or(BG);
                bg = Some(old_fg);
            }
            let mut selected = false;
            if let Some(sel) = &row_sel {
                if col >= sel.start_x && col <= sel.end_x {
                    fg = FG;
                    bg = Some(SELECTION_BG);
                    selected = true;
                }
            }
            if !selected {
                if current_ranges
                    .iter()
                    .any(|(ry, sx, ex)| *ry == y && col >= *sx && col <= *ex)
                {
                    bg = Some(CURRENT_MATCH_BG);
                } else if search_ranges
                    .iter()
                    .any(|(ry, sx, ex)| *ry == y && col >= *sx && col <= *ex)
                {
                    bg = Some(MATCH_BG);
                }
            }
            if !text.is_empty() || bg.is_some() {
                cells_out.push(CellPaint {
                    col,
                    text: if style.invisible { String::new() } else { text },
                    fg,
                    bg,
                    bold: style.bold,
                    italic: style.italic,
                    underline: style.underline != Underline::None,
                });
            }
            col += 1;
        }
    }
    RowPaint {
        y,
        cells: cells_out,
    }
}

fn ranges_for_selection(
    term: &Terminal,
    sel: &Selection<'_>,
    cols: u16,
    rows: u16,
    out: &mut Vec<(u16, u16, u16)>,
) {
    let Ok(Some(a)) = term.point_from_grid_ref(&sel.start(), PointSpace::Viewport) else {
        return;
    };
    let Ok(Some(b)) = term.point_from_grid_ref(&sel.end(), PointSpace::Viewport) else {
        return;
    };
    let (mut y1, mut x1) = (a.y, a.x);
    let (mut y2, mut x2) = (b.y, b.x);
    if y1 > y2 || (y1 == y2 && x1 > x2) {
        std::mem::swap(&mut y1, &mut y2);
        std::mem::swap(&mut x1, &mut x2);
    }
    if rows == 0 || cols == 0 {
        return;
    }
    let max_col = cols - 1;
    if y1 == y2 {
        if y1 < rows as u32 {
            out.push((y1 as u16, x1.min(max_col), x2.min(max_col)));
        }
        return;
    }
    for y in y1..=y2 {
        if y >= rows as u32 {
            break;
        }
        let sx = if y == y1 { x1.min(max_col) } else { 0 };
        let ex = if y == y2 { x2.min(max_col) } else { max_col };
        out.push((y as u16, sx, ex));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragKind {
    None,
    Select,
    Report(mouse::Button),
}

struct Shared {
    ghost: RefCell<Ghost>,
    sink_sent: RefCell<String>,
    sink_latest: RefCell<String>,
    composing: Cell<bool>,
    key_encoder: RefCell<KeyEncoder>,
    mouse_encoder: RefCell<mouse::Encoder>,
    gesture: RefCell<Gesture>,
    drag: Cell<DragKind>,
    last_cell: Cell<(u16, u16)>,
    epoch: Instant,
    wheel_acc: Cell<f32>,
}

fn gpoint(col: u16, row: u16) -> GPoint {
    GPoint::Viewport(PointCoordinate { x: col, y: row as u32 })
}

fn ghost_mods(m: &nsh_core::keymap::Modifiers) -> Mods {
    let mut out = Mods::empty();
    if m.shift {
        out |= Mods::SHIFT;
    }
    if m.alt {
        out |= Mods::ALT;
    }
    if m.ctrl {
        out |= Mods::CTRL;
    }
    if m.cmd {
        out |= Mods::SUPER;
    }
    out
}

fn whole_cell(cell: f32) -> f32 {
    cell.round().max(1.0)
}

fn in_whole_cells(v: f32, pad: f32, cell: f32) -> f32 {
    let along = v - pad;
    if along <= 0.0 {
        v
    } else {
        pad.floor() + along * whole_cell(cell) / cell
    }
}

#[derive(Clone, Copy)]
struct MouseGeometry {
    width: f32,
    height: f32,
    cell_w: f32,
    cell_h: f32,
    pad_x: f32,
    pad_y: f32,
}

fn mouse_report(
    encoder: &mut mouse::Encoder,
    term: &Terminal,
    geom: MouseGeometry,
    action: mouse::Action,
    button: Option<mouse::Button>,
    mods: Mods,
    x: f32,
    y: f32,
) -> Option<Vec<u8>> {
    if !term.is_mouse_tracking().unwrap_or(false) {
        return None;
    }
    encoder.set_options_from_terminal(term);
    encoder.set_size(mouse::EncoderSize {
        screen_width: in_whole_cells(geom.width, geom.pad_x, geom.cell_w).ceil().max(1.0) as u32,
        screen_height: in_whole_cells(geom.height, geom.pad_y, geom.cell_h).ceil().max(1.0) as u32,
        cell_width: whole_cell(geom.cell_w) as u32,
        cell_height: whole_cell(geom.cell_h) as u32,
        padding_top: geom.pad_y as u32,
        padding_bottom: geom.pad_y as u32,
        padding_left: geom.pad_x as u32,
        padding_right: geom.pad_x as u32,
    });
    let mut ev = mouse::Event::new().ok()?;
    let (x, y) = (
        in_whole_cells(x, geom.pad_x, geom.cell_w),
        in_whole_cells(y, geom.pad_y, geom.cell_h),
    );
    ev.set_action(action)
        .set_button(button)
        .set_mods(mods)
        .set_position(mouse::Position { x, y });
    let mut out = Vec::new();
    encoder.encode_to_vec(&ev, &mut out).ok()?;
    (!out.is_empty()).then_some(out)
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}')
}

fn find_url_spans(chars: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let rest = &chars[i..];
        let starts = rest.starts_with(&['h', 't', 't', 'p', ':', '/', '/'])
            || rest.starts_with(&['h', 't', 't', 'p', 's', ':', '/', '/']);
        if !starts {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < chars.len() {
            let c = chars[j];
            if c.is_whitespace() || is_cjk(c) || matches!(c, '"' | '\'' | '<' | '>' | '`') {
                break;
            }
            j += 1;
        }
        let mut end = j;
        while end > i {
            let c = chars[end - 1];
            if matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}') {
                end -= 1;
            } else {
                break;
            }
        }
        if end > i {
            out.push((i, end));
        }
        i = j.max(i + 1);
    }
    out
}

/// Lazily grown per-row repaint signals, owned by the terminal component.
struct RowSignals {
    owner: Owner,
    signals: RefCell<Vec<Signal<u64>>>,
}

impl RowSignals {
    fn new(owner: Owner, initial: usize) -> Rc<Self> {
        let signals = (0..initial).map(|_| owner.run(|| signal(0u64))).collect();
        Rc::new(Self {
            owner,
            signals: RefCell::new(signals),
        })
    }

    fn ensure(&self, count: usize) {
        let mut signals = self.signals.borrow_mut();
        while signals.len() < count {
            let sig = self.owner.run(|| signal(0u64));
            signals.push(sig);
        }
    }

    fn get(&self, index: usize) -> Option<Signal<u64>> {
        self.signals.borrow().get(index).copied()
    }
}

#[derive(Clone)]
struct ViewState {
    id: u64,
    shared: Rc<Shared>,
    cx: Scope<FerryTerminalEvent>,
    sink: ElementRef,
    focused: Signal<bool>,
    composition: Signal<Option<String>>,
    view_size: Signal<(f32, f32)>,
    metrics: Memo<Metrics>,
    pad: Memo<(f32, f32)>,
    cursor_x: Signal<f32>,
    cursor_y: Signal<f32>,
    blink_on: Signal<bool>,
    rows: Signal<u16>,
    cols: Signal<u16>,
    row_revs: Rc<RowSignals>,
    cursor_rev: Signal<u64>,
    scroll_shift: Signal<f32>,
    scroll_gen: Rc<std::cell::Cell<u64>>,
}

impl ViewState {
    /// Repaints only the rows whose paints changed, plus the small cursor
    /// overlay. Called after every ghost mutation.
    fn bump(&self) {
        let dirty = self.shared.ghost.borrow_mut().take_dirty();
        for y in dirty {
            if let Some(sig) = self.row_revs.get(y as usize) {
                sig.update(|v| *v += 1);
            }
        }
        self.cursor_rev.update(|v| *v += 1);
    }

    fn input(&self, data: String) {
        if !data.is_empty() {
            self.blink_on.set(true);
            self.cx.emit(FerryTerminalEvent::Input(SharedString::from(data)));
        }
    }

    fn sync_cursor(&self) {
        let g = self.shared.ghost.borrow();
        let m = self.metrics.get_untracked();
        let pad = self.pad.get_untracked();
        if let Some(c) = &g.cursor {
            self.cursor_x.set(pad.0 + c.x as f32 * m.cell_w);
            self.cursor_y.set(pad.1 + c.y as f32 * m.line_h);
        }
    }

    fn feed_bytes(&self, bytes: &[u8]) {
        let (replies, clipboard) = {
            let mut ghost = self.shared.ghost.borrow_mut();
            let replies = ghost.feed(bytes);
            let clipboard = ghost.take_clipboard();
            (replies, clipboard)
        };
        self.sync_cursor();
        self.bump();
        for r in replies {
            self.input(r);
        }
        for text in clipboard {
            self.cx
                .emit(FerryTerminalEvent::Copy(SharedString::from(text)));
        }
    }

    fn reset(&self) {
        self.scroll_shift.set(0.0);
        self.scroll_gen.set(self.scroll_gen.get().wrapping_add(1));
        self.shared.ghost.borrow_mut().reset();
        self.shared.sink_sent.borrow_mut().clear();
        self.shared.sink_latest.borrow_mut().clear();
        self.bump();
    }

    fn focus(&self) {
        self.sink.focus();
    }

    fn sink_changed(&self, text: &str) {
        *self.shared.sink_latest.borrow_mut() = text.to_owned();
        if self.shared.composing.get() {
            return;
        }
        let typed = {
            let mut sent = self.shared.sink_sent.borrow_mut();
            let typed = if text.starts_with(sent.as_str()) {
                text[sent.len()..].to_owned()
            } else if sent.starts_with(text) {
                "\x7f".repeat(sent[text.len()..].chars().count())
            } else {
                let shared: usize = sent
                    .chars()
                    .zip(text.chars())
                    .take_while(|(a, b)| a == b)
                    .map(|(a, _)| a.len_utf8())
                    .sum();
                text[shared..].to_owned()
            };
            *sent = text.to_owned();
            typed
        };
        if !typed.is_empty() {
            self.input(typed);
        }
        if text.len() > 256 {
            self.shared.sink_sent.borrow_mut().clear();
            self.sink.set_selection(0, text.encode_utf16().count() as u32);
            self.sink.insert_text("");
        }
    }

    fn sink_composed(&self, c: &Composition) {
        let ended = self.shared.composing.get() && !c.composing;
        self.shared.composing.set(c.composing);
        self.composition.set(c.composing.then(|| c.text.clone()));
        if ended {
            let text = self.shared.sink_latest.borrow().clone();
            self.sink_changed(&text);
        }
    }

    fn cell_at(&self, pos: Point<Points>) -> (u16, u16) {
        let m = self.metrics.get_untracked();
        let (px_, py_) = self.pad.get_untracked();
        let g = self.shared.ghost.borrow();
        let x = (pos.x.0 - px_).max(0.0);
        let y = (pos.y.0 - py_).max(0.0);
        let col = ((x / m.cell_w) as u16).min(g.cols.saturating_sub(1));
        let row = ((y / m.line_h) as u16).min(g.rows.saturating_sub(1));
        (col, row)
    }

    fn gesture_geometry(&self) -> GestureGeometry {
        let m = self.metrics.get_untracked();
        let (px_, _) = self.pad.get_untracked();
        let (_, h) = self.view_size.get_untracked();
        let cols = self.shared.ghost.borrow().cols;
        GestureGeometry {
            columns: cols.max(1) as u32,
            cell_width: whole_cell(m.cell_w) as u32,
            padding_left: px_.max(0.0) as u32,
            screen_height: h.max(1.0) as u32,
        }
    }

    fn gesture_position(&self, pos: Point<Points>) -> (f64, f64) {
        let m = self.metrics.get_untracked();
        let (px_, _) = self.pad.get_untracked();
        (in_whole_cells(pos.x.0, px_, m.cell_w) as f64, pos.y.0 as f64)
    }

    fn report(
        &self,
        action: mouse::Action,
        button: Option<mouse::Button>,
        mods: &nsh_core::keymap::Modifiers,
        pos: Point<Points>,
    ) {
        let bytes = {
            let m = self.metrics.get_untracked();
            let (px_, py_) = self.pad.get_untracked();
            let (w, h) = self.view_size.get_untracked();
            let r = pixel_ratio();
            let g = self.shared.ghost.borrow();
            let geom = MouseGeometry {
                width: w * r,
                height: h * r,
                cell_w: m.cell_w * r,
                cell_h: m.line_h * r,
                pad_x: px_ * r,
                pad_y: py_ * r,
            };
            let mut enc = self.shared.mouse_encoder.borrow_mut();
            mouse_report(
                &mut enc,
                &g.term,
                geom,
                action,
                button,
                ghost_mods(mods),
                pos.x.0 * r,
                pos.y.0 * r,
            )
        };
        if let Some(bytes) = bytes {
            self.input(String::from_utf8_lossy(&bytes).into_owned());
        }
    }

    fn after_selection_change(&self) {
        self.shared.ghost.borrow_mut().refresh(true);
        self.sync_cursor();
        self.bump();
    }

    fn paste(&self, text: &str) {
        let bracketed = self
            .shared
            .ghost
            .borrow()
            .term
            .mode(Mode::BRACKETED_PASTE)
            .unwrap_or(false);
        let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
        let mut data = normalized.into_bytes();
        let mut buf = vec![0u8; data.len() * 2 + 32];
        match ghostty_vt::paste::encode(&mut data, bracketed, &mut buf) {
            Ok(n) => self.input(String::from_utf8_lossy(&buf[..n]).into_owned()),
            Err(_) => self.input(text.to_owned()),
        }
    }

    fn scroll_by_lines(&self, delta: isize) {
        if delta == 0 {
            return;
        }
        let line_h = self.metrics.get_untracked().line_h;
        {
            let mut g = self.shared.ghost.borrow_mut();
            g.term.scroll_viewport(ScrollViewport::Delta(delta));
            g.refresh(true);
        }
        self.sync_cursor();
        self.bump();
        // Slide the freshly scrolled content into place for a smoother feel.
        let animated = delta.clamp(-6, 6) as f32;
        let start = -animated * line_h;
        let generation = self.scroll_gen.get().wrapping_add(1);
        self.scroll_gen.set(generation);
        self.scroll_shift.set(start);
        let state = self.clone();
        spawn(async move {
            const STEPS: u32 = 8;
            for step in 1..=STEPS {
                tokio::time::sleep(Duration::from_millis(12)).await;
                if state.scroll_gen.get() != generation {
                    return;
                }
                let t = step as f32 / STEPS as f32;
                let eased = 1.0 - (1.0 - t) * (1.0 - t);
                state.scroll_shift.set(start * (1.0 - eased));
            }
            if state.scroll_gen.get() == generation {
                state.scroll_shift.set(0.0);
            }
        });
    }

    fn scroll_page(&self, up: bool) {
        let rows = self.shared.ghost.borrow().rows as isize;
        let delta = if up { -(rows.saturating_sub(1)) } else { rows.saturating_sub(1) };
        self.scroll_by_lines(delta);
    }

    fn link_at(&self, col: u16, row: u16) -> Option<String> {
        let g = self.shared.ghost.borrow();
        if let Ok(grid) = g.term.grid_ref(gpoint(col, row)) {
            let mut buf = [0u8; 2048];
            if let Ok(n) = grid.hyperlink_uri(&mut buf) {
                if n > 0 {
                    let uri = String::from_utf8_lossy(&buf[..n]).trim().to_owned();
                    if !uri.is_empty() {
                        return Some(uri);
                    }
                }
            }
        }
        let rp = g.paints.iter().find(|r| r.y == row)?;
        let cols = g.cols as usize;
        if cols == 0 {
            return None;
        }
        let mut chars: Vec<char> = vec![' '; cols];
        for cell in &rp.cells {
            let idx = cell.col as usize;
            if idx >= cols {
                continue;
            }
            if let Some(ch) = cell.text.chars().next() {
                chars[idx] = ch;
            }
        }
        let spans = find_url_spans(&chars);
        let col = col as usize;
        spans
            .into_iter()
            .find(|(a, b)| col >= *a && col < *b)
            .map(|(a, b)| chars[a..b].iter().collect())
    }

    fn search_set(&self, query: Option<String>) {
        let (count, current) = self.shared.ghost.borrow_mut().set_search(query.as_deref());
        self.sync_cursor();
        self.bump();
        self.cx.emit(FerryTerminalEvent::SearchResults(count as f64, current as f64));
    }

    fn search_next(&self, backwards: bool) {
        let (count, current) = self.shared.ghost.borrow_mut().search_step(backwards);
        self.sync_cursor();
        self.bump();
        self.cx.emit(FerryTerminalEvent::SearchResults(count as f64, current as f64));
    }

    fn copy_selection(&self) {
        let text = self.shared.ghost.borrow().selection_text();
        if !text.is_empty() {
            self.cx.emit(FerryTerminalEvent::Copy(SharedString::from(text)));
        }
    }

    fn press_down(&self, e: &PressEvent) {
        self.cx.emit(FerryTerminalEvent::Activate);
        self.focus();
        let (col, row) = self.cell_at(e.position);
        if e.modifiers.ctrl || e.modifiers.cmd {
            if let Some(url) = self.link_at(col, row) {
                self.cx.emit(FerryTerminalEvent::OpenLink(SharedString::from(url)));
                return;
            }
        }
        let tracking = self.shared.ghost.borrow().tracking();
        if tracking && !e.modifiers.shift {
            self.shared.drag.set(DragKind::Report(mouse::Button::Left));
            self.shared.last_cell.set((col, row));
            self.report(mouse::Action::Press, Some(mouse::Button::Left), &e.modifiers, e.position);
            return;
        }
        let (gx, gy) = self.gesture_position(e.position);
        let geom = self.gesture_geometry();
        {
            let g = self.shared.ghost.borrow();
            let term = &g.term;
            let mut gesture = self.shared.gesture.borrow_mut();
            if let Ok(grid) = term.grid_ref(gpoint(col, row)) {
                if e.modifiers.shift && e.clicks <= 1 && term.selection().ok().flatten().is_some() {
                    if let Ok(mut drag) = DragEvent::new() {
                        let _ = drag.set_position(gx, gy);
                        if let Ok(Some(sel)) = drag.apply(&mut gesture, term, grid, geom) {
                            let _ = term.set_selection(Some(&sel));
                        }
                    }
                } else if let Ok(mut press) = GPress::new() {
                    let _ = press.set_position(gx, gy);
                    let _ = press.set_time(self.shared.epoch.elapsed());
                    let _ = press.set_repeat_interval(Duration::from_millis(500));
                    let _ = press.set_repeat_distance(6.0);
                    match press.apply(&mut gesture, term, grid) {
                        Ok(Some(sel)) => {
                            let _ = term.set_selection(Some(&sel));
                        }
                        _ => {
                            let _ = term.set_selection(None);
                        }
                    }
                }
            }
        }
        self.shared.drag.set(DragKind::Select);
        self.after_selection_change();
    }

    fn mouse_move(&self, e: &MouseEvent) {
        let (col, row) = self.cell_at(e.position);
        match self.shared.drag.get() {
            DragKind::Select if e.pressed_button.is_some() => {
                // Dragging past the top or bottom edge scrolls the viewport.
                let (rows, m, py_) = {
                    let g = self.shared.ghost.borrow();
                    (g.rows, self.metrics.get_untracked(), self.pad.get_untracked().1)
                };
                let y = e.position.y.0 - py_;
                if y < 0.0 || y > rows as f32 * m.line_h {
                    let mut g = self.shared.ghost.borrow_mut();
                    g.term.scroll_viewport(ScrollViewport::Delta(if y < 0.0 { -1 } else { 1 }));
                    g.refresh(true);
                }
                let (gx, gy) = self.gesture_position(e.position);
                let geom = self.gesture_geometry();
                {
                    let g = self.shared.ghost.borrow();
                    let term = &g.term;
                    let mut gesture = self.shared.gesture.borrow_mut();
                    if let Ok(grid) = term.grid_ref(gpoint(col, row)) {
                        if let Ok(mut drag) = DragEvent::new() {
                            let _ = drag.set_position(gx, gy);
                            let _ = drag.set_rectangle(e.modifiers.alt);
                            if let Ok(Some(sel)) = drag.apply(&mut gesture, term, grid, geom) {
                                let _ = term.set_selection(Some(&sel));
                            }
                        }
                    }
                }
                self.after_selection_change();
            }
            DragKind::Report(button) => {
                if self.shared.last_cell.get() != (col, row) {
                    self.shared.last_cell.set((col, row));
                    self.report(mouse::Action::Motion, Some(button), &e.modifiers, e.position);
                }
            }
            _ => {
                let tracking = self.shared.ghost.borrow().tracking();
                if tracking && self.shared.last_cell.get() != (col, row) {
                    self.shared.last_cell.set((col, row));
                    self.report(mouse::Action::Motion, None, &e.modifiers, e.position);
                }
            }
        }
    }

    fn mouse_up(&self, e: &MouseEvent) {
        let kind = self.shared.drag.replace(DragKind::None);
        match kind {
            DragKind::Report(button) => {
                self.report(mouse::Action::Release, Some(button), &e.modifiers, e.position);
            }
            DragKind::Select => {
                let (col, row) = self.cell_at(e.position);
                {
                    let g = self.shared.ghost.borrow();
                    let term = &g.term;
                    let mut gesture = self.shared.gesture.borrow_mut();
                    if let Ok(mut release) = ReleaseEvent::new() {
                        let _ = release.apply(&mut gesture, term, term.grid_ref(gpoint(col, row)).ok());
                    }
                }
                self.after_selection_change();
                self.copy_selection();
            }
            DragKind::None => {}
        }
    }

    fn wheel(&self, e: &WheelEvent) {
        let m = self.metrics.get_untracked();
        let lines = -match e.delta {
            WheelDelta::Lines(p) => p.y * 3.0,
            WheelDelta::Points(p) => p.y.0 / m.line_h,
        };
        let acc = self.shared.wheel_acc.get() + lines;
        let whole = acc.trunc();
        self.shared.wheel_acc.set(acc - whole);
        let n = whole as i32;
        if n == 0 {
            return;
        }
        let (tracking, alt, alt_scroll) = {
            let g = self.shared.ghost.borrow();
            (
                g.tracking() && !e.modifiers.shift,
                matches!(g.term.active_screen(), Ok(ghostty_vt::screen::Screen::Alternate)),
                g.term.mode(Mode::ALT_SCROLL).unwrap_or(false),
            )
        };
        if tracking {
            let button = if n > 0 { mouse::Button::Four } else { mouse::Button::Five };
            for _ in 0..n.unsigned_abs().min(10) {
                self.report(mouse::Action::Press, Some(button), &e.modifiers, e.position);
            }
            return;
        }
        if alt && alt_scroll && !e.modifiers.shift {
            let b = Binding {
                key: if n > 0 { Key::ArrowUp } else { Key::ArrowDown },
                mods: Mods::empty(),
                codepoint: None,
            };
            for _ in 0..n.unsigned_abs().min(20) {
                self.send_binding(&b);
            }
            return;
        }
        self.scroll_by_lines(-(n as isize));
    }

    fn send_binding(&self, b: &Binding) {
        let bytes = {
            let g = self.shared.ghost.borrow();
            let mut enc = self.shared.key_encoder.borrow_mut();
            encode_key(&mut enc, &g.term, b)
        };
        if !bytes.is_empty() {
            self.input(String::from_utf8_lossy(&bytes).into_owned());
        }
    }
}

#[derive(Clone, Copy)]
struct Binding {
    key: Key,
    mods: Mods,
    codepoint: Option<char>,
}

fn mods_of(prefix: &str) -> Mods {
    let mut m = Mods::empty();
    for part in prefix.split('+') {
        match part {
            "ctrl" => m |= Mods::CTRL,
            "shift" => m |= Mods::SHIFT,
            "alt" => m |= Mods::ALT,
            "cmd" => m |= Mods::SUPER,
            _ => {}
        }
    }
    m
}

fn letter_key(c: char) -> Key {
    use Key::*;
    const LETTERS: [Key; 26] = [
        A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    ];
    LETTERS[(c as u8 - b'a') as usize]
}

fn terminal_bindings() -> Vec<(String, Binding)> {
    let mut out = Vec::new();
    let mut add = |stroke: String, key: Key, codepoint: Option<char>| {
        let mods = {
            let (prefix, _) = stroke.rsplit_once('+').unwrap_or(("", &stroke));
            mods_of(prefix)
        };
        out.push((stroke, Binding { key, mods, codepoint }));
    };
    let named: [(&str, Key); 14] = [
        ("enter", Key::Enter),
        ("backspace", Key::Backspace),
        ("tab", Key::Tab),
        ("escape", Key::Escape),
        ("up", Key::ArrowUp),
        ("down", Key::ArrowDown),
        ("left", Key::ArrowLeft),
        ("right", Key::ArrowRight),
        ("home", Key::Home),
        ("end", Key::End),
        ("insert", Key::Insert),
        ("delete", Key::Delete),
        ("pageup", Key::PageUp),
        ("pagedown", Key::PageDown),
    ];
    let function: [Key; 12] = [
        Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10, Key::F11, Key::F12,
    ];
    let prefixes = ["", "shift+", "alt+", "shift+alt+", "ctrl+", "ctrl+alt+"];
    for prefix in prefixes {
        for (name, key) in named {
            if prefix == "shift+" && (name == "pageup" || name == "pagedown") {
                continue;
            }
            add(format!("{prefix}{name}"), key, None);
        }
        for (i, key) in function.iter().enumerate() {
            add(format!("{prefix}f{}", i + 1), *key, None);
        }
    }
    for c in 'a'..='z' {
        add(format!("ctrl+{c}"), letter_key(c), Some(c));
        add(format!("ctrl+alt+{c}"), letter_key(c), Some(c));
        add(format!("alt+{c}"), letter_key(c), Some(c));
    }
    let punct: [(&str, Key, char); 8] = [
        ("[", Key::BracketLeft, '['),
        ("]", Key::BracketRight, ']'),
        ("\\", Key::Backslash, '\\'),
        ("/", Key::Slash, '/'),
        (".", Key::Period, '.'),
        (",", Key::Comma, ','),
        ("-", Key::Minus, '-'),
        ("=", Key::Equal, '='),
    ];
    for (name, key, c) in punct {
        add(format!("ctrl+{name}"), key, Some(c));
        add(format!("alt+{name}"), key, Some(c));
    }
    add("ctrl+space".to_owned(), Key::Space, Some(' '));
    add("cmd+backspace".to_owned(), Key::Backspace, None);
    add("cmd+left".to_owned(), Key::ArrowLeft, None);
    add("cmd+right".to_owned(), Key::ArrowRight, None);
    out
}

fn encode_key(encoder: &mut KeyEncoder, term: &Terminal, b: &Binding) -> Vec<u8> {
    if b.mods.contains(Mods::SUPER) {
        return match b.key {
            Key::Backspace => b"\x15".to_vec(),
            Key::ArrowLeft => b"\x01".to_vec(),
            Key::ArrowRight => b"\x05".to_vec(),
            _ => Vec::new(),
        };
    }
    encoder.set_options_from_terminal(term);
    encoder.set_macos_option_as_alt(OptionAsAlt::True);
    let Ok(mut ev) = KeyEvent::new() else { return Vec::new() };
    ev.set_action(Action::Press).set_key(b.key).set_mods(b.mods);
    if let Some(c) = b.codepoint {
        ev.set_unshifted_codepoint(c);
        if !b.mods.intersects(Mods::CTRL | Mods::ALT) {
            ev.set_utf8(Some(c.to_string()));
        }
    }
    let mut out = Vec::new();
    let _ = encoder.encode_to_vec(&ev, &mut out);
    out
}

/// The events of [`FerryTerminal`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum FerryTerminalEvent {
    /// The terminal was pressed (focus its pane).
    Activate,
    /// Bytes to send to the program (typing, keys, query answers).
    #[args(data)]
    Input(SharedString),
    /// The terminal's size in cells, as laid out here.
    #[args(cols, rows)]
    Resize(f64, f64),
    /// Selected text, or a program's OSC 52 clipboard write, to copy to the
    /// system clipboard.
    #[args(text)]
    Copy(SharedString),
    /// Search progress: total matches and the selected index (-1 if none).
    #[args(count, current)]
    SearchResults(f64, f64),
    /// A link was activated (Ctrl/Cmd-click): its URL.
    #[args(url)]
    OpenLink(SharedString),
}

/// The props of [`FerryTerminal`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct FerryTerminalProps {
    /// Font size in points (default 13).
    #[prop(default = 13.0)]
    pub font_size: Prop<f64>,
    /// Line height in points (default 18).
    #[prop(default = 18.0)]
    pub line_height: Prop<f64>,
    /// CSS font family list (default a monospace stack).
    pub font_family: Prop<Option<SharedString>>,
    /// Horizontal padding in points (default 8).
    #[prop(default = 8.0)]
    pub padding_x: Prop<f64>,
    /// Vertical padding in points (default 6).
    #[prop(default = 6.0)]
    pub padding_y: Prop<f64>,
    /// Text to search in the terminal (highlights matches; scrolls to the
    /// selected match). `null` clears the search.
    pub search: Prop<Option<SharedString>>,
}

/// Ref methods of [`FerryTerminal`].
pub struct FerryTerminalApi {
    state: ViewState,
}

#[methods]
impl FerryTerminalApi {
    /// Feeds program output bytes (as text) into the terminal emulator.
    pub fn write(&self, data: String) {
        self.state.feed_bytes(data.as_bytes());
    }

    /// Resets the terminal screen and modes.
    pub fn reset(&self) {
        self.state.reset();
    }

    /// Takes the keyboard focus.
    pub fn focus(&self) {
        self.state.focus();
    }

    /// Moves to the next (`backwards` false) or previous match.
    pub fn search_next(&self, backwards: bool) {
        self.state.search_next(backwards);
    }

    /// The terminal's runtime id (for routing program output directly from Rust).
    pub fn terminal_id(&self) -> f64 {
        self.state.id as f64
    }
}

fn draw_row(state: &ViewState, y: u16) -> Painter {
    let m = state.metrics.get_untracked();
    let g = state.shared.ghost.borrow();
    let Some(row) = g.paints.get(y as usize) else {
        return Painter::new();
    };
    let mut p = Painter::new().text_baseline(CanvasTextBaseline::Alphabetic);

    // 1. Background runs: contiguous cells with the same background share one rect.
    let mut i = 0usize;
    while i < row.cells.len() {
        let Some(bg) = row.cells[i].bg else {
            i += 1;
            continue;
        };
        let start_col = row.cells[i].col;
        let mut end_col = start_col;
        let mut j = i + 1;
        while j < row.cells.len() {
            let next = &row.cells[j];
            if next.bg != Some(bg) || next.col != end_col + 1 {
                break;
            }
            end_col = next.col;
            j += 1;
        }
        let x0 = (start_col as f32 * m.cell_w).floor();
        let x1 = ((end_col as f32 + 1.0) * m.cell_w).ceil();
        p = p
            .fill_color(hsla(bg, 1.0))
            .fill_rect(px(x0), px(0.0), px(x1 - x0), px(m.line_h));
        i = j;
    }

    // 2. Text runs: contiguous single-column ASCII cells with the same style
    // share one fill_text; other graphemes are drawn one cell at a time.
    let mut current_font = String::new();
    let mut current_color: Option<Rgb> = None;
    let mut i = 0usize;
    while i < row.cells.len() {
        let c = &row.cells[i];
        if c.text.is_empty() {
            i += 1;
            continue;
        }
        let start_col = c.col;
        let mut end_col = start_col;
        let mut text = c.text.clone();
        let mut j = i + 1;
        let joinable = |cell: &CellPaint| -> bool {
            cell.text.len() == 1 && cell.text.is_ascii()
        };
        if joinable(c) {
            while j < row.cells.len() {
                let next = &row.cells[j];
                if next.col != end_col + 1
                    || next.fg != c.fg
                    || next.bold != c.bold
                    || next.italic != c.italic
                    || next.underline != c.underline
                    || !joinable(next)
                {
                    break;
                }
                text.push_str(&next.text);
                end_col = next.col;
                j += 1;
            }
        }
        let x = start_col as f32 * m.cell_w;
        let font = m.font_for(c.bold, c.italic);
        if current_font != font {
            p = p.font(font);
            current_font = font.to_owned();
        }
        if current_color != Some(c.fg) {
            p = p.fill_color(hsla(c.fg, 1.0));
            current_color = Some(c.fg);
        }
        p = p.fill_text(&text, px(x), px(m.baseline));
        if c.underline {
            let w = (end_col as f32 + 1.0 - start_col as f32) * m.cell_w;
            p = p
                .fill_color(hsla(c.fg, 1.0))
                .fill_rect(px(x), px(m.baseline + 1.0), px(w), px(1.0));
            current_color = Some(c.fg);
        }
        i = j;
    }
    p
}

fn draw_cursor(state: &ViewState) -> Painter {
    let g = state.shared.ghost.borrow();
    let Some(c) = &g.cursor else {
        return Painter::new();
    };
    let show = !state.focused.get_untracked() || state.blink_on.get_untracked();
    if !show {
        return Painter::new();
    }
    let m = state.metrics.get_untracked();
    let mut p = Painter::new().text_baseline(CanvasTextBaseline::Alphabetic);
    match c.style {
        CursorStyle::Bar => {
            p = p
                .fill_color(hsla(CURSOR, 1.0))
                .fill_rect(px(0.0), px(0.0), px(2.0), px(m.line_h));
        }
        CursorStyle::Underline => {
            p = p.fill_color(hsla(CURSOR, 1.0)).fill_rect(
                px(0.0),
                px(m.line_h - 2.0),
                px(m.cell_w),
                px(2.0),
            );
        }
        CursorStyle::Block | CursorStyle::Hollow => {
            p = p
                .fill_color(hsla(CURSOR, 1.0))
                .fill_rect(px(0.0), px(0.0), px(m.cell_w), px(m.line_h));
            if let Some(row) = g.paints.get(c.y as usize) {
                if let Some(cell) = row.cells.iter().find(|cl| cl.col == c.x) {
                    if !cell.text.is_empty() {
                        let font = m.font_for(cell.bold, cell.italic);
                        p = p
                            .font(font)
                            .fill_color(hsla(BG, 1.0))
                            .fill_text(&cell.text, px(0.0), px(m.baseline));
                    }
                }
            }
        }
    }
    p
}

fn draw_composition(state: &ViewState) -> Painter {
    let Some(comp) = state.composition.get_untracked() else {
        return Painter::new();
    };
    if comp.is_empty() {
        return Painter::new();
    }
    let m = state.metrics.get_untracked();
    let w = text_metrics(&m.font, &comp).width.0.max(m.cell_w) + 4.0;
    Painter::new()
        .text_baseline(CanvasTextBaseline::Alphabetic)
        .fill_color(hsla(BG, 1.0))
        .fill_rect(px(0.0), px(0.0), px(w), px(m.line_h))
        .font(&m.font)
        .fill_color(hsla(FG, 1.0))
        .fill_text(&comp, px(2.0), px(m.baseline))
}

/// A Ghostty (libghostty-vt) terminal view. Feed it program output with its
/// ref's `write`; it reports input via `onInput` and cell size changes via
/// `onResize`.
#[component(methods = FerryTerminalApi)]
pub fn FerryTerminal(props: FerryTerminalProps, cx: Scope<FerryTerminalEvent>) -> impl IntoElement {
    let metrics = computed(move || {
        let family = props
            .font_family
            .get()
            .map(|f| f.to_string())
            .filter(|f| !f.trim().is_empty())
            .unwrap_or_else(|| "Menlo, Monaco, Consolas, 'DejaVu Sans Mono', monospace".to_owned());
        let size = props.font_size.get().clamp(6.0, 48.0) as f32;
        let font = format!("{size}px {family}");
        let tm = text_metrics(&font, "0000000000");
        let advance = (tm.width.0 / 10.0).max(1.0);
        // Use the font's true advance as the cell width so merged ASCII runs
        // and single-cell placements align exactly.
        let cell_w = advance;
        let line_h = props.line_height.get().clamp(size as f64 * 0.8, size as f64 * 3.0) as f32;
        let baseline = ((line_h - (tm.ascent.0 + tm.descent.0)) / 2.0 + tm.ascent.0).round();
        Metrics {
            font: font.clone(),
            bold: format!("600 {font}"),
            italic: format!("italic {font}"),
            bold_italic: format!("italic 600 {font}"),
            cell_w,
            line_h,
            baseline,
        }
    });
    let pad = computed(move || {
        (
            props.padding_x.get().max(0.0) as f32,
            props.padding_y.get().max(0.0) as f32,
        )
    });

    let ghost = Ghost::new(80, 24).expect("ghostty terminal");
    let encoder = KeyEncoder::new().expect("ghostty key encoder");
    let mouse_encoder = mouse::Encoder::new().expect("ghostty mouse encoder");
    let gesture = Gesture::new().expect("ghostty selection gesture");
    let shared = Rc::new(Shared {
        ghost: RefCell::new(ghost),
        sink_sent: RefCell::new(String::new()),
        sink_latest: RefCell::new(String::new()),
        composing: Cell::new(false),
        key_encoder: RefCell::new(encoder),
        mouse_encoder: RefCell::new(mouse_encoder),
        gesture: RefCell::new(gesture),
        drag: Cell::new(DragKind::None),
        last_cell: Cell::new((u16::MAX, u16::MAX)),
        epoch: Instant::now(),
        wheel_acc: Cell::new(0.0),
    });
    let sink = element_ref();
    let id = NEXT_TERMINAL_ID.fetch_add(1, Ordering::Relaxed);
    let row_revs = RowSignals::new(Owner::current(), 24);
    let state = ViewState {
        id,
        shared,
        cx,
        sink,
        focused: signal(false),
        composition: signal(None::<String>),
        view_size: signal((0.0f32, 0.0f32)),
        metrics,
        pad,
        cursor_x: signal(0.0f32),
        cursor_y: signal(0.0f32),
        blink_on: signal(true),
        rows: signal(24u16),
        cols: signal(80u16),
        row_revs,
        cursor_rev: signal(0u64),
        scroll_shift: signal(0.0f32),
        scroll_gen: Rc::new(std::cell::Cell::new(0)),
    };
    cx.methods(FerryTerminalApi { state: state.clone() });
    TERMINALS.with(|m| {
        m.borrow_mut().insert(id, state.clone());
    });
    cleanup(move || {
        TERMINALS.with(|m| {
            m.borrow_mut().remove(&id);
        });
    });

    // Fit the cell grid into the view size.
    let fit: Rc<dyn Fn(f32, f32)> = {
        let state = state.clone();
        Rc::new(move |w: f32, h: f32| {
            let m = state.metrics.get_untracked();
            let (px_, py_) = state.pad.get_untracked();
            if w <= 2.0 * px_ || h <= 2.0 * py_ {
                return;
            }
            let cols = (((w - 2.0 * px_) / m.cell_w).floor() as i32).clamp(2, 1000) as u16;
            let rows = (((h - 2.0 * py_) / m.line_h).floor() as i32).clamp(1, 1000) as u16;
            let ratio = pixel_ratio();
            let cell_px = (
                (m.cell_w * ratio).round().max(1.0) as u32,
                (m.line_h * ratio).round().max(1.0) as u32,
            );
            let changed = state.shared.ghost.borrow_mut().resize(cols, rows, cell_px);
            if changed {
                state.scroll_shift.set(0.0);
                state.scroll_gen.set(state.scroll_gen.get().wrapping_add(1));
                state.row_revs.ensure(rows as usize);
                state.rows.set(rows);
                state.cols.set(cols);
                state.sync_cursor();
                state.bump();
                state.cx.emit(FerryTerminalEvent::Resize(cols as f64, rows as f64));
            }
        })
    };

    {
        let state = state.clone();
        let fit = fit.clone();
        effect(move || {
            let _ = state.metrics.get();
            let _ = state.pad.get();
            let _ = pixel_ratio();
            let (w, h) = state.view_size.get();
            if w > 0.0 && h > 0.0 {
                untracked(|| fit(w, h));
            }
        });
    }

    // Terminal keys while the hidden input has focus.
    {
        let state = state.clone();
        effect(move || {
            if !state.focused.get() {
                return;
            }
            let opts = KeyOptions {
                when: nsh_core::keymap::When::Always,
                repeat: true,
                for_focus: true,
                ..Default::default()
            };
            for (stroke, binding) in terminal_bindings() {
                let state = state.clone();
                on_key_with(&stroke, opts, move |_| state.send_binding(&binding));
            }
            let up = state.clone();
            on_key_with("shift+pageup", opts, move |_| up.scroll_page(true));
            let down = state.clone();
            on_key_with("shift+pagedown", opts, move |_| down.scroll_page(false));
            let copy = state.clone();
            on_key_with("cmd+c", opts, move |_| copy.copy_selection());
        });
    }

    let on_layout = {
        let state = state.clone();
        let fit = fit.clone();
        move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            let h = b.size.height.0;
            state.view_size.set((w, h));
            fit(w, h);
        }
    };

    let sink_view = {
        let s_change = state.clone();
        let s_comp = state.clone();
        let s_focus = state.clone();
        let s_blur = state.clone();
        let s_pos = state.clone();
        input()
            .element_ref(&state.sink)
            .absolute()
            .left(move || Length::from(px(s_pos.cursor_x.get())))
            .top(move || Length::from(px(s_pos.cursor_y.get())))
            .w(px(2.0))
            .h(move || Length::from(px(s_pos.metrics.get().line_h)))
            .pointer_events(PointerEvents::None)
            .opacity(0.02)
            .caret(false)
            .auto_correct(false)
            .auto_capitalize(AutoCapitalize::None)
            .paste_behavior(PasteBehavior::Report)
            .submit_behavior(SubmitBehavior::Submit)
            .value(String::new())
            .on_change(move |text: &str| s_change.sink_changed(text))
            .on_composition_change(move |c: &Composition| s_comp.sink_composed(c))
            .on_paste({
                let s_paste = state.clone();
                move |p: &PasteEvent| s_paste.paste(&p.text)
            })
            .on_focus(move || s_focus.focused.set(true))
            .on_blur(move || s_blur.focused.set(false))
    };

    // Search prop drives the terminal search.
    {
        let state = state.clone();
        effect(move || {
            let q = props.search.get().map(|s| s.to_string());
            let s = state.clone();
            set_timeout(Duration::from_millis(0), move || s.search_set(q));
        });
    }

    // Cursor blink timer while focused.
    {
        let state = state.clone();
        spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(540)).await;
                if state.focused.get() {
                    state.blink_on.update(|b| *b = !*b);
                } else if !state.blink_on.get() {
                    state.blink_on.set(true);
                }
            }
        });
    }

    let row_list = computed({
        let state = state.clone();
        move || (0..state.rows.get()).collect::<Vec<u16>>()
    });

    let rows_view = {
        let state = state.clone();
        view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::None)
            .child(each(
                move || row_list.get(),
                |y: &u16| *y,
                move |y, _| {
                    let state = state.clone();
                    let index = y.get_untracked();
                    let paint_state = state.clone();
                    canvas(move || {
                        if let Some(sig) = paint_state.row_revs.get(index as usize) {
                            sig.get();
                        }
                        draw_row(&paint_state, index)
                    })
                    .absolute()
                    .left(move || Length::from(px(state.pad.get().0)))
                    .top(move || {
                        Length::from(px(
                            state.pad.get().1
                                + index as f32 * state.metrics.get().line_h
                                + state.scroll_shift.get()
                        ))
                    })
                    .w(move || {
                        Length::from(px(
                            state.cols.get() as f32 * state.metrics.get().cell_w + 1.0
                        ))
                    })
                    .h(move || Length::from(px(state.metrics.get().line_h)))
                    .pointer_events(PointerEvents::None)
                },
            ))
    };

    let cursor_view = {
        let state = state.clone();
        let paint_state = state.clone();
        canvas(move || {
            paint_state.cursor_rev.get();
            paint_state.blink_on.get();
            paint_state.focused.get();
            draw_cursor(&paint_state)
        })
        .absolute()
        .left(move || Length::from(px(state.cursor_x.get())))
        .top(move || Length::from(px(state.cursor_y.get() + state.scroll_shift.get())))
        .w(move || Length::from(px(state.metrics.get().cell_w)))
        .h(move || Length::from(px(state.metrics.get().line_h)))
        .pointer_events(PointerEvents::None)
    };

    let comp_width = computed({
        let state = state.clone();
        move || {
            let Some(comp) = state.composition.get() else {
                return 0.0;
            };
            if comp.is_empty() {
                return 0.0;
            }
            let m = state.metrics.get();
            text_metrics(&m.font, &comp).width.0.max(m.cell_w) + 4.0
        }
    });

    let comp_view = {
        let state = state.clone();
        let paint_state = state.clone();
        canvas(move || {
            paint_state.composition.get();
            draw_composition(&paint_state)
        })
        .absolute()
        .left(move || Length::from(px(state.cursor_x.get() - 2.0)))
        .top(move || Length::from(px(state.cursor_y.get() + state.scroll_shift.get())))
        .w(move || Length::from(px(comp_width.get())))
        .h(move || Length::from(px(state.metrics.get().line_h)))
        .pointer_events(PointerEvents::None)
    };

    let down = {
        let state = state.clone();
        move |e: &PressEvent| state.press_down(e)
    };
    let press = {
        let state = state.clone();
        move || state.focus()
    };
    let mv = {
        let state = state.clone();
        move |e: &MouseEvent| state.mouse_move(e)
    };
    let up = {
        let state = state.clone();
        move |e: &MouseEvent| state.mouse_up(e)
    };
    let wh = {
        let state = state.clone();
        move |e: &WheelEvent| state.wheel(e)
    };

    view()
        .w_full()
        .h_full()
        .flex_1()
        .overflow_hidden()
        .bg(hsla(BG, 1.0))
        .on_layout(on_layout)
        .on_press_down(down)
        .on_press(press)
        .on_mouse_move(mv)
        .on_mouse_up(up)
        .on_wheel(wh)
        .child(rows_view)
        .child(cursor_view)
        .child(comp_view)
        .child(sink_view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc52_writes_clipboard() {
        let mut ghost = Ghost::new(80, 24).expect("ghostty terminal");
        ghost.feed(b"\x1b]52;c;aGVsbG8=\x07");
        assert_eq!(ghost.take_clipboard(), vec!["hello".to_owned()]);
    }

    #[test]
    fn incremental_refresh_marks_only_changed_rows() {
        let mut g = Ghost::new(80, 24).expect("ghostty terminal");
        g.feed(b"\x1b[2J\x1b[H");
        let first = g.take_dirty();
        assert!(!first.is_empty(), "first refresh should paint rows");
        g.feed(b"hello\r\n");
        let dirty = g.take_dirty();
        assert!(!dirty.is_empty());
        assert!(dirty.len() < 24, "only changed rows should be dirty, got {dirty:?}");
        g.feed(b"world");
        let dirty2 = g.take_dirty();
        assert!(dirty2.len() <= 2, "typing should dirty at most one row, got {dirty2:?}");
    }

    #[test]
    fn rows_grow_past_256() {
        let mut g = Ghost::new(80, 300).expect("ghostty terminal");
        g.feed(b"");
        assert_eq!(g.paints.len(), 300);
    }

    #[test]
    fn feed_throughput_probe() {
        let mut g = Ghost::new(120, 40).expect("ghostty terminal");
        g.feed(b"");
        let _ = g.take_dirty();
        let start = std::time::Instant::now();
        let mut total_dirty = 0usize;
        let mut chunks = 0usize;
        for i in 0..500 {
            let line = format!("\x1b[32mline {i:04}\x1b[0m some output text\r\n");
            for chunk in line.as_bytes().chunks(8) {
                g.feed(chunk);
                total_dirty += g.take_dirty().len();
                chunks += 1;
            }
        }
        let elapsed = start.elapsed();
        eprintln!(
            "feed throughput: {} chunks in {:?} ({:.2} chunks/ms), dirty rows total {} ({:.2}/chunk)",
            chunks,
            elapsed,
            chunks as f64 / elapsed.as_secs_f64() / 1000.0,
            total_dirty,
            total_dirty as f64 / chunks as f64
        );
        assert!(elapsed.as_secs() < 20);
    }
}
