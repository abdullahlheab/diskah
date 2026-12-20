//! The search box, and what it finds.

use diskah_core::{Matches, Query, Tree};
use eframe::egui::text::CCursorRange;
use eframe::egui::{
    Context, Id, Key, Margin, Modifiers, Pos2, Rect, Role, Sense, Stroke, TextEdit, TextStyle, Ui,
    WidgetInfo, vec2,
};

use crate::sys::CTRL;
use crate::theme;

const HEIGHT: f32 = 28.0;

/// What happened in the box.
pub struct Typed {
    /// Something else is searched for now.
    pub changed: bool,
    /// Enter or the arrow down was pressed, to go on to what was found.
    pub done: bool,
}

/// What the user searches for in the names of files and folders.
#[derive(Default)]
pub struct Search {
    text: String,
    query: Query,
    /// Counts changes of the query, to know when cached results are outdated.
    revision: u32,
    /// And which query and tree it is from.
    matches: Option<(u32, u32, Matches)>,
    /// Whether the box had the keyboard at the end of the last frame. Esc takes
    /// it away before anything else gets to know.
    typing: bool,
}

impl Search {
    /// The same for another tree.
    pub fn without_matches(&self) -> Self {
        Self {
            text: self.text.clone(),
            query: self.query.clone(),
            revision: self.revision,
            ..Self::default()
        }
    }

    pub fn is_on(&self) -> bool {
        !self.query.is_empty()
    }

    pub fn text(&self) -> &str {
        self.text.trim()
    }

    pub fn revision(&self) -> u32 {
        self.revision
    }

    /// None while nothing is searched for.
    pub fn matches(&self) -> Option<&Matches> {
        self.matches.as_ref().map(|(.., matches)| matches)
    }

    /// Looks again if the text or the tree changed, which takes about as long as
    /// drawing a frame.
    pub fn refresh(&mut self, tree: &Tree, tree_revision: u32) {
        if !self.is_on() {
            self.matches = None;
            return;
        }
        let current = (self.revision, tree_revision);
        if self.matches.as_ref().is_none_or(|&(query, tree, _)| (query, tree) != current) {
            self.matches = Some((current.0, current.1, Matches::new(tree, &self.query)));
        }
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.read();
    }

    /// Whether what is searched for changed, and not just how it is written.
    fn read(&mut self) -> bool {
        let query = Query::new(&self.text);
        let changed = query != self.query;
        if changed {
            self.query = query;
            self.revision += 1;
        }
        changed
    }

    pub fn is_typing(&self, ctx: &Context) -> bool {
        self.typing || ctx.memory(|memory| memory.has_focus(id()))
    }

    /// Goes to the box, with everything in it selected so that typing replaces
    /// it.
    pub fn start_typing(&self, ctx: &Context) {
        ctx.memory_mut(|memory| memory.request_focus(id()));
        let mut state = TextEdit::load_state(ctx, id()).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::select_all_str(&self.text)));
        state.store(ctx, id());
    }

    pub fn stop_typing(&mut self, ctx: &Context) {
        ctx.memory_mut(|memory| memory.surrender_focus(id()));
        self.typing = false;
    }

    pub fn show(&mut self, ui: &mut Ui) -> Typed {
        let palette = theme::palette(ui);
        let done = self.is_typing(ui.ctx())
            && ui.input_mut(|i| {
                i.consume_key(Modifiers::NONE, Key::Enter)
                    | i.consume_key(Modifiers::NONE, Key::ArrowDown)
            });
        let icon = HEIGHT as i8;
        let space = HEIGHT - ui.text_style_height(&TextStyle::Body);
        let above = (space / 2.0).round() as i8;
        let response = ui.add(
            TextEdit::singleline(&mut self.text)
                .id(id())
                .hint_text("Search files and folders")
                .desired_width(f32::INFINITY)
                .min_size(vec2(0.0, HEIGHT))
                .margin(Margin {
                    left: icon,
                    right: icon,
                    top: above,
                    bottom: space as i8 - above,
                }),
        );
        let rect = response.rect;
        self.typing = response.has_focus();

        let at = |x: f32| Pos2::new(x, rect.center().y);
        let stroke = Stroke::new(1.5, palette.ink_soft);
        let lens = at(rect.left() + 13.5) - vec2(0.0, 1.5);
        ui.painter().circle_stroke(lens, 4.5, stroke);
        ui.painter().line_segment([lens + vec2(3.4, 3.4), lens + vec2(7.0, 7.0)], stroke);

        if self.text.is_empty() {
            if !response.has_focus() {
                let text = format!(
                    "{CTRL}+F. Several words can be in any order. * stands for anything and ? for \
                     one character, as in *.mp4"
                );
                response.on_hover_text(text);
            }
        } else {
            let center = at(rect.right() - HEIGHT / 2.0);
            let button = Rect::from_center_size(center, vec2(20.0, 20.0));
            let button = ui.interact(button, id().with("clear"), Sense::click());
            button
                .widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), "Clear search"));
            if button.hovered() {
                ui.painter().rect_filled(button.rect, 4.0, palette.hover);
            }
            let color = if button.hovered() { palette.ink } else { palette.ink_soft };
            for (x, y) in [(3.5, 3.5), (3.5, -3.5)] {
                let ends = [center - vec2(x, y), center + vec2(x, y)];
                ui.painter().line_segment(ends, Stroke::new(1.5, color));
            }
            if button.on_hover_text("Clear. Esc").clicked() {
                self.text.clear();
                self.start_typing(ui.ctx());
            }
        }
        Typed { changed: self.read(), done }
    }
}

fn id() -> Id {
    Id::unique("search")
}
