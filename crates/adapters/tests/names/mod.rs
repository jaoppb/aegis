//! A fake source of the controller's own names, for tests that call a server on loopback.

use std::future::{Future, ready};

use aegis_application::{OwnNameSource, OwnNames, OwnNamesError};

/// The names of a controller reached at `127.0.0.1`, whatever the port.
#[derive(Debug)]
pub struct Loopback;

impl OwnNameSource for Loopback {
    fn read(&self) -> impl Future<Output = Result<OwnNames, OwnNamesError>> + Send {
        let names = OwnNames::of_node(Some("controller.tail.ts.net."), ["127.0.0.1"]);
        ready(Ok(names))
    }
}
