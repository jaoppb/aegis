//! The link watch against a scripted tailnet interface.

use std::collections::VecDeque;
use std::future::{Future, ready};
use std::sync::Mutex;

use aegis_application::{LinkWatch, Presence, TailnetLink};

/// Answers each look with the next scripted state, and reports the interface absent after them.
#[cfg(test)]
struct Scripted(Mutex<VecDeque<bool>>);

#[cfg(test)]
impl Scripted {
    fn from_states(states: &[bool]) -> Self {
        Self(Mutex::new(states.iter().copied().collect()))
    }
}

#[cfg(test)]
impl TailnetLink for Scripted {
    fn presence(&self) -> impl Future<Output = Presence> + Send {
        let next = self.0.lock().unwrap().pop_front();
        ready(match next {
            Some(true) => Presence::Present,
            _ => Presence::Absent,
        })
    }
}

#[cfg(test)]
mod cases {
    use super::*;

    fn looks(states: &[bool]) -> Vec<bool> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let mut watch = LinkWatch::new(Scripted::from_states(states));
        states
            .iter()
            .map(|_| runtime.block_on(watch.lost()))
            .collect()
    }

    #[test]
    fn an_interface_that_is_there_is_not_lost() {
        assert_eq!(looks(&[true, true]), [false, false]);
    }

    #[test]
    fn an_interface_that_was_seen_and_went_is_lost() {
        assert_eq!(looks(&[true, false]), [false, true]);
    }

    #[test]
    fn an_interface_that_was_never_there_is_never_lost() {
        assert_eq!(looks(&[false, false, false]), [false, false, false]);
    }

    #[test]
    fn an_interface_that_comes_after_the_start_is_watched_from_then_on() {
        assert_eq!(looks(&[false, true, false]), [false, false, true]);
    }
}
