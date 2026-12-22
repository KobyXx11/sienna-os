//! Multi-line text editing, used by Text Editor and Notes.

use crate::gfx::{Color, Rect};
use crate::text::{self, attrs, TextStyle};
use crate::ui::{hash_id, Cmd, Cursor as Mouse, Sym, Ui};
use cosmic_text::{Action, Buffer, Change, Cursor, Edit, Editor, Metrics, Motion, Selection, Shaping, Wrap};

pub struct TextArea {
    ed: Editor<'static>,
    style: TextStyle,
    size: (f32, f32),
    scroll: f32,
    target: f32,
    seen: f64,
    blink: f64,
    undo: Vec<Change>,
    redo: Vec<Change>,
    follow: bool,
    grab: Option<f32>,
    pub changed: bool,
    pub wrap: bool,
    want_focus: bool,
    height: f32,
    last_edit: f64,
}

impl TextArea {
    pub fn new(s: &str, style: TextStyle) -> Self {
        let mut b = Buffer::new_empty(Metrics::new(style.size, (style.size * style.line_height).round()));
        b.set_wrap(Wrap::WordOrGlyph);
        let mut t = Self {
            ed: Editor::new(b),
            style,
            size: (0.0, 0.0),
            scroll: 0.0,
            target: 0.0,
            seen: 0.0,
            blink: 0.0,
            undo: vec![],
            redo: vec![],
            follow: false,
            grab: None,
            changed: false,
            wrap: true,
            want_focus: true,
            height: 0.0,
            last_edit: 0.0,
        };
        t.set_text(s);
        t
    }
    pub fn set_text(&mut self, s: &str) {
        let a = attrs(&self.style);
        self.ed.with_buffer_mut(|b| b.set_text(s, &a, Shaping::Advanced, None));
        self.ed.set_cursor(Cursor::new(0, 0));
        self.ed.set_selection(Selection::None);
        self.undo.clear();
        self.redo.clear();
        self.scroll = 0.0;
        self.target = 0.0;
        self.size = (0.0, 0.0);
        self.changed = false;
    }
    pub fn text(&self) -> String {
        self.ed.with_buffer(|b| {
            let mut s = String::new();
            for (i, l) in b.lines.iter().enumerate() {
                if i > 0 {
                    s.push('\n');
                }
                s += l.text();
            }
            s
        })
    }
    pub fn set_style(&mut self, st: TextStyle) {
        if st.size != self.style.size || st.mono != self.style.mono || st.line_height != self.style.line_height {
            self.style = st;
            let a = attrs(&st);
            self.ed.with_buffer_mut(|b| {
                b.set_metrics(Metrics::new(st.size, (st.size * st.line_height).round()));
                for l in b.lines.iter_mut() {
                    l.set_attrs_list(cosmic_text::AttrsList::new(&a));
                }
            });
            self.size = (0.0, 0.0);
        }
        self.style = st;
    }
    pub fn set_wrap(&mut self, on: bool) {
        self.wrap = on;
        self.ed.with_buffer_mut(|b| b.set_wrap(if on { Wrap::WordOrGlyph } else { Wrap::None }));
        self.size = (0.0, 0.0);
    }
    /// Line and column, both counted from 1.
    pub fn position(&self) -> (usize, usize) {
        let c = self.ed.cursor();
        let col = self.ed.with_buffer(|b| b.lines.get(c.line).map_or(0, |l| l.text()[..c.index.min(l.text().len())].chars().count()));
        (c.line + 1, col + 1)
    }
    pub fn focus(&mut self) {
        self.want_focus = true;
    }
    pub fn move_to_end(&mut self) {
        text::with(|t| self.ed.action(&mut t.fonts, Action::Motion(Motion::BufferEnd)));
        self.follow = true;
    }
    /// Selects the next match after the cursor, wrapping round. False if there is none.
    pub fn find_next(&mut self, q: &str) -> bool {
        if q.is_empty() {
            return false;
        }
        let q = q.to_lowercase();
        let c = self.ed.cursor();
        let hit = self.ed.with_buffer(|b| {
            let n = b.lines.len();
            (0..=n).find_map(|i| {
                let li = (c.line + i) % n;
                let t = b.lines[li].text().to_lowercase();
                let from = if i == 0 { c.index.min(t.len()) } else { 0 };
                t.get(from..).and_then(|s| s.find(&q)).map(|p| (li, from + p))
            })
        });
        let Some((l, i)) = hit else { return false };
        self.ed.set_selection(Selection::Normal(Cursor::new(l, i)));
        self.ed.set_cursor(Cursor::new(l, i + q.len()));
        self.follow = true;
        true
    }
    pub fn selected(&self) -> Option<String> {
        self.ed.copy_selection()
    }
    /// Replaces the selection (or inserts at the cursor), as one undo step.
    pub fn insert(&mut self, s: &str) {
        self.ed.start_change();
        self.ed.delete_selection();
        self.ed.insert_string(s, None);
        self.commit(true);
        self.follow = true;
    }

    fn commit(&mut self, force_new: bool) {
        if let Some(c) = self.ed.finish_change() {
            if c.items.is_empty() {
                return;
            }
            self.changed = true;
            self.redo.clear();
            // Typing a run of letters undoes as one step.
            let single = !force_new && c.items.len() == 1 && c.items[0].insert && c.items[0].text.len() <= 4 && !c.items[0].text.contains(['\n', ' ']);
            if single {
                if let Some(p) = self.undo.last_mut() {
                    let joins = p.items.last().is_some_and(|l| l.insert && l.end == c.items[0].start && !l.text.contains('\n'));
                    if joins && p.items.len() < 60 {
                        p.items.extend(c.items);
                        return;
                    }
                }
            }
            self.undo.push(c);
            if self.undo.len() > 500 {
                self.undo.remove(0);
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, r: Rect, pad: (f32, f32), key: &str) {
        let id = hash_id(("area", key));
        let th = ui.th;
        let now = ui.inp.time;
        self.style.color = th.text;
        let inner_w = (r.w - pad.0 * 2.0).max(20.0);
        if self.size.0 != inner_w {
            self.size = (inner_w, 0.0);
            let w = self.wrap;
            self.ed.with_buffer_mut(|b| b.set_size(if w { Some(inner_w) } else { None }, None));
        }
        if self.want_focus {
            ui.mem.focus = Some(id);
            self.want_focus = false;
            self.blink = now;
        }
        let bar_zone = Rect::new(r.right() - 12.0, r.y, 12.0, r.h);
        let max = (self.height + pad.1 * 2.0 - r.h).max(0.0);
        let bar = if max > 0.0 { ui.interact(hash_id((id, "bar")), bar_zone) } else { Default::default() };
        let resp = ui.interact(id, r);
        if resp.hovered && !ui.hovering(bar_zone) {
            ui.mem.cursor = Mouse::Text;
        }
        let (mx, my) = ui.mouse();
        let (bx, by) = ((mx - r.x - pad.0) as i32, (my - r.y - pad.1 + self.scroll) as i32);
        if resp.pressed {
            ui.mem.focus = Some(id);
            self.blink = now;
            let a = match ui.inp.clicks {
                2 => Action::DoubleClick { x: bx, y: by },
                n if n >= 3 => Action::TripleClick { x: bx, y: by },
                _ if ui.inp.mods.shift => Action::Drag { x: bx, y: by },
                _ => Action::Click { x: bx, y: by },
            };
            text::with(|t| self.ed.action(&mut t.fonts, a));
        } else if resp.held && resp.drag != (0.0, 0.0) {
            text::with(|t| self.ed.action(&mut t.fonts, Action::Drag { x: bx, y: by }));
            if my < r.y {
                self.target -= 14.0;
                ui.repaint();
            } else if my > r.bottom() {
                self.target += 14.0;
                ui.repaint();
            }
        }
        let focused = ui.mem.focus == Some(id) && ui.enabled;
        if focused {
            self.keys(ui, now);
        }
        text::with(|t| self.ed.shape_as_needed(&mut t.fonts, false));
        let lh = self.ed.with_buffer(|b| b.metrics().line_height);
        self.height = self.ed.with_buffer(|b| {
            b.lines.iter().map(|l| l.layout_opt().map_or(1, |l| l.len().max(1)) as f32 * lh).sum::<f32>()
        });

        // Scrolling
        let max = (self.height + pad.1 * 2.0 - r.h).max(0.0);
        if ui.hovering(r) && ui.inp.scroll.1 != 0.0 {
            self.target += ui.inp.scroll.1;
            ui.inp.scroll.1 = 0.0;
            self.seen = now;
        }
        if self.follow {
            self.follow = false;
            if let Some((_, cy)) = self.caret() {
                let (top, bot) = (cy + pad.1, cy + pad.1 + lh);
                if top - 6.0 < self.target {
                    self.target = top - 6.0;
                }
                if bot + 6.0 > self.target + r.h {
                    self.target = bot + 6.0 - r.h;
                }
            }
        }
        let thumb_h = (r.h * r.h / (self.height + pad.1 * 2.0).max(1.0)).clamp(28.0, r.h.max(28.0));
        if bar.pressed {
            let ty = r.y + self.scroll / max.max(1.0) * (r.h - thumb_h);
            self.grab = Some(if my >= ty && my <= ty + thumb_h { my - ty } else { thumb_h / 2.0 });
        }
        if bar.held {
            if let Some(g) = self.grab {
                self.target = (my - g - r.y) / (r.h - thumb_h).max(1.0) * max;
                self.scroll = self.target.clamp(0.0, max);
                self.seen = now;
            }
        }
        self.target = self.target.clamp(0.0, max);
        if (self.target - self.scroll).abs() > 0.4 {
            self.scroll += (self.target - self.scroll) * 0.4;
            ui.repaint();
        } else {
            self.scroll = self.target;
        }

        // Drawing
        let y0 = r.y + pad.1 - self.scroll.round();
        let x0 = r.x + pad.0;
        let active = ui.inp.active;
        ui.clip(r, |ui| {
            let sel = self.ed.selection_bounds();
            let selc = if focused && active { th.accent.fade(0.30) } else { th.select_dim };
            let top = self.scroll - pad.1 - lh;
            let bottom = top + r.h + lh * 2.0;
            let mut y = 0.0f32;
            self.ed.with_buffer(|b| {
                for (li, line) in b.lines.iter().enumerate() {
                    let Some(lay) = line.layout_opt() else {
                        y += lh;
                        continue;
                    };
                    let h = lay.len().max(1) as f32 * lh;
                    if y + h < top || y > bottom {
                        y += h;
                        continue;
                    }
                    for l in lay.iter() {
                        if let Some((a, z)) = sel {
                            if li >= a.line && li <= z.line {
                                let (mut sx, mut ex) = (None, 0.0f32);
                                for g in &l.glyphs {
                                    let after = li > a.line || g.start >= a.index;
                                    let before = li < z.line || g.end <= z.index;
                                    if after && before {
                                        sx.get_or_insert(g.x);
                                        ex = g.x + g.w;
                                    }
                                }
                                let end = l.glyphs.last().map_or(0.0, |g| g.x + g.w);
                                let whole = li < z.line && ex >= end - 0.01;
                                if let Some(sx) = sx {
                                    let w = if whole { ex - sx + 6.0 } else { ex - sx };
                                    ui.cv.rect(Rect::new(x0 + sx, y0 + y, w, lh), selc);
                                } else if l.glyphs.is_empty() && li < z.line {
                                    ui.cv.rect(Rect::new(x0, y0 + y, 6.0, lh), selc);
                                }
                            }
                        }
                        // Baseline sits where the text would be centred in its line.
                        let base = lh / 2.0 + self.style.size * 0.3636;
                        let run = std::rc::Rc::new(text::Layout {
                            runs: vec![text::Run { baseline: base, width: l.w, glyphs: l.glyphs.clone() }],
                            width: l.w,
                            height: lh,
                            line_height: lh,
                            first_baseline: base,
                        });
                        ui.cv.layout(&run, x0, y0 + y, self.style.color);
                        y += lh;
                    }
                }
            });
            if focused && active {
                let phase = (now - self.blink) % 1.06;
                if phase < 0.53 {
                    if let Some((cx, cy)) = self.caret() {
                        ui.cv.fill(Rect::new(x0 + cx - 0.8, y0 + cy + 1.0, 1.8, lh - 2.0), 0.9, th.accent);
                    }
                }
                ui.repaint_in(if phase < 0.53 { 0.531 - phase } else { 1.061 - phase });
            }
        });
        if max > 0.0 {
            let idle = now - self.seen;
            let wide = bar.hovered || bar.held;
            if wide || idle < 1.2 {
                let w = if wide { 8.0 } else { 6.0 };
                let ty = r.y + self.scroll / max * (r.h - thumb_h - 4.0) + 2.0;
                let c = if th.dark { Color::white(0.42) } else { Color::black(0.36) };
                ui.cv.fill(Rect::new(r.right() - w - 3.0, ty, w, thumb_h), w / 2.0, c);
                if !wide {
                    ui.repaint_in(1.21 - idle);
                }
            }
        }
    }

    /// Caret position relative to the text's top left.
    fn caret(&self) -> Option<(f32, f32)> {
        let c = self.ed.cursor();
        self.ed.with_buffer(|b| {
            let lh = b.metrics().line_height;
            let mut y = 0.0;
            for (li, line) in b.lines.iter().enumerate() {
                let n = line.layout_opt().map_or(1, |l| l.len().max(1));
                if li < c.line {
                    y += n as f32 * lh;
                    continue;
                }
                let lay = line.layout_opt()?;
                for (i, l) in lay.iter().enumerate() {
                    let last = i + 1 == lay.len();
                    let end = l.glyphs.last().map_or(0, |g| g.end);
                    if c.index < end || last {
                        let mut x = 0.0;
                        for g in &l.glyphs {
                            if g.end <= c.index {
                                x = g.x + g.w;
                            } else if g.start < c.index {
                                x = g.x + g.w * (c.index - g.start) as f32 / (g.end - g.start) as f32;
                            }
                        }
                        return Some((x, y));
                    }
                    y += lh;
                }
            }
            None
        })
    }

    fn keys(&mut self, ui: &mut Ui, now: f64) {
        if let Some(p) = ui.inp.paste.take() {
            self.insert(&p.replace("\r\n", "\n"));
        }
        let keys = std::mem::take(&mut ui.inp.keys);
        let mut left = vec![];
        for k in keys {
            self.blink = now;
            let (sh, ctl) = (k.mods.shift, k.mods.ctrl || k.mods.logo);
            let motion = match k.sym {
                Sym::Left if ctl => Some(Motion::LeftWord),
                Sym::Right if ctl => Some(Motion::RightWord),
                Sym::Left => Some(Motion::Left),
                Sym::Right => Some(Motion::Right),
                Sym::Up => Some(Motion::Up),
                Sym::Down => Some(Motion::Down),
                Sym::Home if ctl => Some(Motion::BufferStart),
                Sym::End if ctl => Some(Motion::BufferEnd),
                Sym::Home => Some(Motion::Home),
                Sym::End => Some(Motion::End),
                Sym::PageUp => Some(Motion::Vertical(-(ui.size.1 * 0.7) as i32)),
                Sym::PageDown => Some(Motion::Vertical((ui.size.1 * 0.7) as i32)),
                _ => None,
            };
            if let Some(m) = motion {
                if sh {
                    if self.ed.selection() == Selection::None {
                        let c = self.ed.cursor();
                        self.ed.set_selection(Selection::Normal(c));
                    }
                } else {
                    self.ed.set_selection(Selection::None);
                }
                text::with(|t| self.ed.action(&mut t.fonts, Action::Motion(m)));
                self.follow = true;
                continue;
            }
            let act = match k.sym {
                Sym::Enter => Some(Action::Enter),
                Sym::Backspace if ctl => {
                    if self.ed.selection() == Selection::None {
                        let c = self.ed.cursor();
                        self.ed.set_selection(Selection::Normal(c));
                        text::with(|t| self.ed.action(&mut t.fonts, Action::Motion(Motion::LeftWord)));
                    }
                    Some(Action::Backspace)
                }
                Sym::Backspace => Some(Action::Backspace),
                Sym::Delete => Some(Action::Delete),
                Sym::Tab if sh => Some(Action::Unindent),
                Sym::Tab => Some(Action::Indent),
                _ => None,
            };
            if let Some(a) = act {
                self.ed.start_change();
                text::with(|t| self.ed.action(&mut t.fonts, a));
                self.commit(true);
                self.follow = true;
                continue;
            }
            if let (Sym::Char(c), true) = (k.sym, ctl) {
                match c.to_ascii_lowercase() {
                    'a' => {
                        text::with(|t| self.ed.action(&mut t.fonts, Action::Motion(Motion::BufferEnd)));
                        self.ed.set_selection(Selection::Normal(Cursor::new(0, 0)));
                    }
                    'c' | 'x' => {
                        if let Some(s) = self.ed.copy_selection() {
                            ui.cmd(Cmd::Copy(s));
                            if c.eq_ignore_ascii_case(&'x') {
                                self.ed.start_change();
                                self.ed.delete_selection();
                                self.commit(true);
                            }
                        }
                    }
                    'v' => ui.cmd(Cmd::Paste),
                    'z' if sh => self.redo(),
                    'z' => self.undo(),
                    'y' => self.redo(),
                    _ => left.push(k),
                }
                continue;
            }
            match &k.text {
                Some(s) if !k.mods.alt => {
                    self.ed.start_change();
                    for c in s.chars() {
                        text::with(|t| self.ed.action(&mut t.fonts, Action::Insert(c)));
                    }
                    let pause = now - self.last_edit > 2.0;
                    self.last_edit = now;
                    self.commit(pause);
                    self.follow = true;
                }
                _ => left.push(k),
            }
        }
        ui.inp.keys = left;
    }

    pub fn undo(&mut self) {
        if let Some(mut c) = self.undo.pop() {
            c.reverse();
            self.ed.apply_change(&c);
            self.ed.set_selection(Selection::None);
            c.reverse();
            self.redo.push(c);
            self.changed = true;
            self.follow = true;
        }
    }
    pub fn redo(&mut self) {
        if let Some(c) = self.redo.pop() {
            self.ed.apply_change(&c);
            self.undo.push(c);
            self.changed = true;
            self.follow = true;
        }
    }
}
