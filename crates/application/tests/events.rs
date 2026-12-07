//! The event port: a reference to a sink is a sink.

use std::sync::Mutex;

use aegis_application::{Event, Events, LookEvent};

#[derive(Default)]
struct Heard(Mutex<Vec<Event>>);

#[cfg(test)]
impl Events for Heard {
    fn record(&self, event: &Event) {
        self.0.lock().unwrap().push(event.clone());
    }
}

#[cfg(test)]
fn tell<Sink: Events>(sink: Sink, event: &Event) {
    sink.record(event);
}

#[test]
fn a_reference_to_a_sink_forwards_the_event_to_it() {
    let heard = Heard::default();
    let event = Event::Look(LookEvent::Unreachable);
    tell(&heard, &event);
    assert_eq!(*heard.0.lock().unwrap(), vec![event]);
}
