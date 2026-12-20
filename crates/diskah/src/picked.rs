//! Several files and folders picked to be deleted together.

use std::collections::HashSet;

use diskah_core::{NodeId, Tree};
use eframe::egui::{Event, InputState, Key, Modifiers};

use crate::sys::{CTRL_HELD, CTRL_KEYS};

/// The items picked so far. While it is on, a plain click only ever adds, so
/// that a slip of the mouse loses nothing.
#[derive(Default)]
pub struct Picked {
    on: bool,
    /// In the order they were picked. Never one inside another.
    items: Vec<NodeId>,
    /// What `items` was before each change, the latest last.
    history: Vec<Vec<NodeId>>,
    /// What the latest click added, in case it turns out to be a double-click.
    fresh: Option<NodeId>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Added {
    Yes,
    Already,
    /// It is somewhere in this folder, which was picked before.
    Within(NodeId),
}

/// The difference an undo made.
#[derive(Debug, PartialEq, Eq)]
pub enum Undone {
    TookOut(Vec<NodeId>),
    PutBack(Vec<NodeId>),
}

impl Picked {
    pub fn is_on(&self) -> bool {
        self.on
    }

    pub fn turn_on(&mut self) {
        self.on = true;
    }

    pub fn items(&self) -> &[NodeId] {
        &self.items
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.items.contains(&id)
    }

    /// The picked folder that `id` is somewhere in.
    pub fn around(&self, tree: &Tree, id: NodeId) -> Option<NodeId> {
        if self.items.is_empty() {
            return None;
        }
        tree.ancestors(id).skip(1).find(|&folder| self.contains(folder))
    }

    pub fn add(&mut self, tree: &Tree, id: NodeId) -> Added {
        self.on = true;
        self.fresh = None;
        if self.contains(id) {
            return Added::Already;
        }
        if let Some(folder) = self.around(tree, id) {
            return Added::Within(folder);
        }
        self.remember();
        // Whatever was picked inside a folder is now part of it.
        self.items.retain(|&item| !tree.ancestors(item).any(|folder| folder == id));
        self.items.push(id);
        self.fresh = Some(id);
        Added::Yes
    }

    /// Adds all of these files at once and takes another one out, which one
    /// undo reverses. Returns how many were not picked before.
    pub fn exchange(&mut self, tree: &Tree, files: &[NodeId], out: Option<NodeId>) -> usize {
        self.on = true;
        let before: HashSet<NodeId> = self.items.iter().copied().collect();
        let is_new = |&id: &NodeId| !tree.ancestors(id).any(|id| before.contains(&id));
        let new: Vec<NodeId> = files.iter().copied().filter(is_new).collect();
        if !new.is_empty() || out.is_some_and(|id| before.contains(&id)) {
            self.remember();
            self.items.retain(|&item| Some(item) != out);
            self.items.extend(&new);
        }
        new.len()
    }

    pub fn take_out(&mut self, id: NodeId) {
        if self.contains(id) {
            self.remember();
            self.items.retain(|&item| item != id);
        }
    }

    pub fn clear(&mut self) {
        if !self.items.is_empty() {
            self.remember();
            self.items.clear();
        }
    }

    /// Goes back to ordinary clicking. Only [`Self::undo`] brings items back.
    pub fn turn_off(&mut self) {
        self.clear();
        self.on = false;
    }

    /// Reverses the latest change, whatever it was.
    pub fn undo(&mut self) -> Option<Undone> {
        let before = self.history.pop()?;
        let after = std::mem::replace(&mut self.items, before);
        self.on = true;
        self.fresh = None;
        let now: HashSet<NodeId> = self.items.iter().copied().collect();
        let added: Vec<NodeId> = after.into_iter().filter(|id| !now.contains(id)).collect();
        Some(match added.is_empty() {
            false => Undone::TookOut(added),
            true => Undone::PutBack(self.items.clone()),
        })
    }

    /// The first click of a double-click on a folder is meant for looking
    /// inside, so it should not have picked the folder.
    pub fn was_double_click(&mut self, id: NodeId) {
        if self.fresh == Some(id) {
            self.undo();
        }
    }

    /// After a deletion: keeps only what is still there, and is done if that is
    /// nothing. There is no way back from here.
    pub fn keep_remaining(&mut self, tree: &Tree) {
        let before = self.items.len();
        self.items.retain(|&id| tree.exists(id));
        self.history.clear();
        self.fresh = None;
        self.on &= self.items.len() == before || !self.items.is_empty();
    }

    fn remember(&mut self) {
        self.history.push(self.items.clone());
        self.fresh = None;
    }
}

/// Notices when Ctrl, or Cmd on a Mac, is pressed and let go again with nothing in between. So
/// not when it is part of a shortcut, a click or zooming.
#[derive(Default)]
pub struct CtrlTap {
    held: Modifiers,
    alone: bool,
    /// Whether Ctrl was held when the mouse button went down. It may be up
    /// again by the time that becomes a click.
    with_press: bool,
}

/// What the keys say about picking in this frame.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Keys {
    pub tapped: bool,
    /// Ctrl+Z, once for each time it was pressed but not for holding it down.
    pub undo: u32,
}

impl CtrlTap {
    /// Must be called in every frame, before anything else takes events away.
    pub fn update(&mut self, input: &InputState) -> Keys {
        let mut keys = Keys::default();
        for event in &input.events {
            match event {
                Event::ModifiersChanged(now) => {
                    if self.held == Modifiers::NONE && *now == CTRL_HELD {
                        self.alone = true;
                    } else {
                        keys.tapped |= self.alone && *now == Modifiers::NONE;
                        self.alone = false;
                    }
                    self.held = *now;
                }
                // Comes along with the change above.
                Event::Key { key, .. } if CTRL_KEYS.contains(key) => {}
                Event::Key { key, pressed: true, repeat, modifiers, .. } => {
                    self.alone = false;
                    if *key == Key::Z && *modifiers == CTRL_HELD && !repeat {
                        keys.undo += 1;
                    }
                }
                Event::PointerButton { pressed, modifiers, .. } => {
                    self.alone = false;
                    if *pressed {
                        self.with_press = modifiers.command;
                    }
                }
                Event::MouseWheel { .. }
                | Event::Zoom(_)
                | Event::Copy
                | Event::Cut
                | Event::Paste(_)
                | Event::Text(_) => self.alone = false,
                Event::WindowFocused(false) => {
                    // All keys are reported as released when leaving.
                    (self.held, self.alone, keys.tapped) = (Modifiers::NONE, false, false);
                }
                _ => {}
            }
        }
        keys
    }

    /// Whether Ctrl belongs to the click that just happened.
    pub fn clicked_with_ctrl(&self) -> bool {
        self.with_press
    }

    /// For when the keys are meant for something else.
    pub fn ignore(&mut self) {
        self.alone = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use diskah_core::ROOT;
    use eframe::egui::{self, PointerButton, RawInput, pos2, vec2};

    fn sample() -> Tree {
        Tree::from_files(
            PathBuf::from(r"D:\stuff"),
            &[("a/one", 1), ("a/b/two", 2), ("a/b/three", 3), ("four", 4), ("five", 5)],
        )
    }

    fn find(tree: &Tree, path: &str) -> NodeId {
        path.split('/').fold(ROOT, |folder, name| {
            tree.children(folder).find(|&id| tree.name(id) == name).unwrap()
        })
    }

    #[test]
    fn adding_never_takes_out_and_undo_goes_back_one_by_one() {
        let tree = sample();
        let [one, four, five] = ["a/one", "four", "five"].map(|path| find(&tree, path));
        let mut picked = Picked::default();
        for id in [one, four, five] {
            assert_eq!(picked.add(&tree, id), Added::Yes);
            assert_eq!(picked.add(&tree, id), Added::Already);
            assert_eq!(picked.add(&tree, one), Added::Already);
        }
        assert_eq!(picked.items(), [one, four, five]);
        assert_eq!(picked.undo(), Some(Undone::TookOut(vec![five])));
        assert_eq!(picked.undo(), Some(Undone::TookOut(vec![four])));
        assert_eq!(picked.items(), [one]);
        assert_eq!(picked.undo(), Some(Undone::TookOut(vec![one])));
        assert_eq!(picked.undo(), None);
        assert!(picked.is_on());
    }

    #[test]
    fn a_folder_takes_the_place_of_what_is_in_it() {
        let tree = sample();
        let [a, b, two, four] = ["a", "a/b", "a/b/two", "four"].map(|path| find(&tree, path));
        let mut picked = Picked::default();
        picked.add(&tree, two);
        picked.add(&tree, four);
        assert_eq!(picked.add(&tree, a), Added::Yes);
        assert_eq!(picked.items(), [four, a]);
        assert_eq!(picked.add(&tree, two), Added::Within(a));
        assert_eq!(picked.add(&tree, b), Added::Within(a));
        assert_eq!(picked.around(&tree, a), None);
        assert_eq!(picked.undo(), Some(Undone::TookOut(vec![a])));
        assert_eq!(picked.items(), [two, four]);
    }

    #[test]
    fn several_files_at_once_are_one_step() {
        let tree = sample();
        let [a, one, four, five] = ["a", "a/one", "four", "five"].map(|path| find(&tree, path));
        let mut picked = Picked::default();
        assert_eq!(picked.exchange(&tree, &[one, four], None), 2);
        assert!(picked.is_on());
        assert_eq!(picked.exchange(&tree, &[one, four], Some(five)), 0);
        assert_eq!(picked.exchange(&tree, &[one, five], Some(four)), 1);
        assert_eq!(picked.items(), [one, five]);
        assert_eq!(picked.undo(), Some(Undone::TookOut(vec![five])));
        assert_eq!(picked.items(), [one, four]);
        assert_eq!(picked.undo(), Some(Undone::TookOut(vec![one, four])));
        assert_eq!(picked.undo(), None);

        picked.add(&tree, a);
        assert_eq!(picked.exchange(&tree, &[one, four], None), 1, "one is included already");
        assert_eq!(picked.items(), [a, four]);
    }

    #[test]
    fn taking_out_and_clearing_can_be_undone() {
        let tree = sample();
        let [two, four] = ["a/b/two", "four"].map(|path| find(&tree, path));
        let mut picked = Picked::default();
        picked.add(&tree, two);
        picked.add(&tree, four);
        picked.take_out(two);
        assert_eq!(picked.items(), [four]);
        assert_eq!(picked.undo(), Some(Undone::PutBack(vec![two, four])));

        picked.turn_off();
        assert!(!picked.is_on() && picked.items().is_empty());
        assert_eq!(picked.undo(), Some(Undone::PutBack(vec![two, four])));
        assert!(picked.is_on());
    }

    #[test]
    fn a_double_click_only_reverses_its_own_first_click() {
        let tree = sample();
        let [a, two] = ["a", "a/b/two"].map(|path| find(&tree, path));
        let mut picked = Picked::default();
        picked.add(&tree, two);
        picked.add(&tree, a);
        picked.was_double_click(a);
        assert_eq!(picked.items(), [two]);

        picked.add(&tree, a);
        picked.add(&tree, a);
        picked.was_double_click(a);
        assert_eq!(picked.items(), [a], "it was picked long before");
    }

    #[test]
    fn after_a_deletion_only_failures_stay() {
        let mut tree = sample();
        let [a, four, five] = ["a", "four", "five"].map(|path| find(&tree, path));
        let mut picked = Picked::default();
        for id in [a, four, five] {
            picked.add(&tree, id);
        }
        tree.remove(a);
        tree.remove(five);
        picked.keep_remaining(&tree);
        assert_eq!(picked.items(), [four]);
        assert!(picked.is_on());
        assert_eq!(picked.undo(), None);

        tree.remove(four);
        picked.keep_remaining(&tree);
        assert!(!picked.is_on());

        picked.turn_on();
        picked.keep_remaining(&tree);
        assert!(picked.is_on(), "nothing was picked, so nothing is finished");
    }

    fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
    }

    /// The same events all in one frame, and in a frame each.
    fn keys(events: &[Event]) -> Keys {
        let run = |frames: &[&[Event]]| {
            let (ctx, mut tap, mut sum) =
                (egui::Context::default(), CtrlTap::default(), Keys::default());
            for events in frames {
                let input = RawInput { events: events.to_vec(), ..RawInput::default() };
                let output = ctx.run_ui(input, |ui| {
                    let keys = ui.input(|i| tap.update(i));
                    sum.tapped |= keys.tapped;
                    sum.undo += keys.undo;
                });
                // Nothing is drawn here, and egui insists on being told.
                { output }.textures_delta.clear();
            }
            sum
        };
        let together = run(&[events]);
        let apart: Vec<&[Event]> = events.chunks(1).collect();
        assert_eq!(together, run(&apart));
        together
    }

    const DOWN: Event = Event::ModifiersChanged(CTRL_HELD);
    const UP: Event = Event::ModifiersChanged(Modifiers::NONE);

    #[test]
    fn only_ctrl_by_itself_is_a_tap() {
        let tap =
            [DOWN, key(CTRL_KEYS[0], true, CTRL_HELD), key(CTRL_KEYS[0], false, CTRL_HELD), UP];
        assert!(keys(&tap).tapped);

        let click = |pressed| Event::PointerButton {
            pos: pos2(1.0, 1.0),
            button: PointerButton::Primary,
            pressed,
            modifiers: CTRL_HELD,
        };
        let wheel = Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: CTRL_HELD,
        };
        let ctrl_shift = Event::ModifiersChanged(CTRL_HELD | Modifiers::SHIFT);
        let ctrl_alt = Event::ModifiersChanged(CTRL_HELD | Modifiers::ALT);
        for between in [
            vec![Event::Copy],
            vec![key(Key::Num0, true, CTRL_HELD), key(Key::Num0, false, CTRL_HELD)],
            vec![click(true), click(false)],
            vec![wheel],
            // Switching the keyboard language, and AltGr.
            vec![ctrl_shift, DOWN],
            vec![ctrl_alt, DOWN],
        ] {
            let events = [vec![DOWN], between.clone(), vec![UP]].concat();
            assert!(!keys(&events).tapped, "{between:?}");
        }
        assert!(!keys(&[DOWN]).tapped);
        assert!(!keys(&[Event::ModifiersChanged(Modifiers::SHIFT), DOWN, UP]).tapped);
    }

    #[test]
    fn leaving_the_window_with_ctrl_down_is_no_tap() {
        let mut tap = CtrlTap::default();
        let input =
            RawInput { events: vec![DOWN, UP, Event::WindowFocused(false)], ..RawInput::default() };
        let output = egui::Context::default().run_ui(input, |ui| {
            assert!(!ui.input(|i| tap.update(i)).tapped);
        });
        { output }.textures_delta.clear();
    }

    #[test]
    fn holding_ctrl_z_undoes_only_once() {
        let z = |pressed| key(Key::Z, pressed, CTRL_HELD);
        assert_eq!(keys(&[DOWN, z(true), z(true), z(true), z(false), UP]).undo, 1);
        assert_eq!(keys(&[DOWN, z(true), z(false), z(true), z(false), UP]).undo, 2);
        let redo = key(Key::Z, true, CTRL_HELD | Modifiers::SHIFT);
        assert_eq!(keys(&[redo, key(Key::Z, true, Modifiers::NONE)]).undo, 0);
    }
}
