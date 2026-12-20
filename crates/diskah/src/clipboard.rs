//! Files and folders on the clipboard, which is shared with all other programs.

use std::path::PathBuf;

/// What was copied or cut, here or in another program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub paths: Vec<PathBuf>,
    /// Whether they are to be moved and not copied.
    pub cut: bool,
}

/// The system's clipboard, or something that stands in for it.
pub trait Clipboard {
    fn put(&mut self, held: &Held) -> Result<(), String>;

    /// The files and folders on it, whoever put them there.
    fn held(&mut self) -> Option<Held>;

    /// Whether it still has what was last put there from here.
    fn is_unchanged(&mut self) -> bool;

    /// Takes out what was last put there from here, but nothing else.
    fn clear(&mut self);
}

/// Stands in for the system's clipboard, which must not change in tests.
#[cfg(test)]
pub mod fake {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// All clones are the same clipboard.
    #[derive(Clone, Default)]
    pub struct Fake(Rc<RefCell<State>>);

    #[derive(Default)]
    struct State {
        held: Option<Held>,
        is_ours: bool,
        broken: bool,
    }

    impl Fake {
        /// What another program does.
        pub fn change(&self, held: Option<Held>) {
            let mut state = self.0.borrow_mut();
            (state.held, state.is_ours) = (held, false);
        }

        /// From now on, nothing can be put there.
        pub fn break_down(&self) {
            self.0.borrow_mut().broken = true;
        }

        pub fn now(&self) -> Option<Held> {
            self.0.borrow().held.clone()
        }
    }

    impl Clipboard for Fake {
        fn put(&mut self, held: &Held) -> Result<(), String> {
            let mut state = self.0.borrow_mut();
            if state.broken {
                return Err("broken".to_owned());
            }
            (state.held, state.is_ours) = (Some(held.clone()), true);
            Ok(())
        }

        fn held(&mut self) -> Option<Held> {
            self.now()
        }

        fn is_unchanged(&mut self) -> bool {
            self.0.borrow().is_ours
        }

        fn clear(&mut self) {
            if self.is_unchanged() {
                self.change(None);
            }
        }
    }
}
