//! The progress of `aegis bootstrap` as plain lines, so a slow step is visible while it runs.

use std::io::Write;
use std::sync::Mutex;
use std::time::Instant;

use aegis_application::{Progress, Step};

/// Writes `aegis: <step> ...` when a step begins and `aegis: <step> done in 1.2s` when it ends.
#[derive(Debug)]
pub struct LineProgress<Output> {
    output: Mutex<Output>,
    began: Mutex<Option<Instant>>,
}

impl LineProgress<std::io::Stderr> {
    /// Write the lines to the standard error, so the standard output keeps only the report.
    #[must_use]
    pub fn stderr() -> Self {
        Self::new(std::io::stderr())
    }
}

impl<Output: Write> LineProgress<Output> {
    /// Write the lines to `output`.
    #[must_use]
    pub const fn new(output: Output) -> Self {
        Self {
            output: Mutex::new(output),
            began: Mutex::new(None),
        }
    }

    /// The output, with everything written to it.
    #[must_use]
    pub fn into_output(self) -> Option<Output> {
        self.output.into_inner().ok()
    }

    fn say(&self, line: &str) {
        let locked = self.output.lock().ok();
        locked.and_then(|mut output| writeln!(output, "aegis: {line}").ok());
    }

    fn mark(&self, now: Option<Instant>) -> Option<Instant> {
        let locked = self.began.lock().ok();
        locked.and_then(|mut began| std::mem::replace(&mut *began, now))
    }
}

impl<Output: Write> Progress for LineProgress<Output> {
    fn begin(&self, step: &Step) {
        self.mark(Some(Instant::now()));
        self.say(&format!("{step} ..."));
    }

    fn end(&self, step: &Step) {
        let seconds = self
            .mark(None)
            .map_or(0.0, |began| began.elapsed().as_secs_f64());
        self.say(&format!("{step} done in {seconds:.1}s"));
    }
}

#[cfg(test)]
mod tests {
    use aegis_domain::StackName;

    use super::*;

    #[test]
    fn a_step_prints_a_line_when_it_begins_and_another_with_its_time_when_it_ends() {
        let progress = LineProgress::new(Vec::new());
        let step = Step::Start(StackName::new("agent").unwrap());
        progress.begin(&step);
        progress.end(&step);
        let text = String::from_utf8(progress.into_output().unwrap()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines.first(),
            Some(&"aegis: docker compose up of agent ...")
        );
        let last = lines.last().unwrap();
        assert!(last.starts_with("aegis: docker compose up of agent done in "));
        assert!(last.ends_with('s'));
    }
}
