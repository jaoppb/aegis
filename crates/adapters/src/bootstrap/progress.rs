//! The progress of `aegis bootstrap` as plain lines, so a slow step is visible while it runs.

use std::collections::HashMap;
use std::io::Write;
use std::sync::Mutex;
use std::time::Instant;

use aegis_application::{Progress, Step};

/// Writes `aegis: <step> ...` when a step begins and `aegis: <step> done in 1.2s` when it ends.
#[derive(Debug)]
pub struct LineProgress<Output> {
    output: Mutex<Output>,
    began: Mutex<HashMap<String, Instant>>,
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
    pub fn new(output: Output) -> Self {
        Self {
            output: Mutex::new(output),
            began: Mutex::new(HashMap::new()),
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

    fn start(&self, step: &str) {
        let locked = self.began.lock().ok();
        locked.and_then(|mut began| began.insert(step.to_owned(), Instant::now()));
    }

    fn finish(&self, step: &str) -> Option<Instant> {
        let locked = self.began.lock().ok();
        locked.and_then(|mut began| began.remove(step))
    }
}

impl<Output: Write> Progress for LineProgress<Output> {
    fn begin(&self, step: &Step) {
        let name = step.to_string();
        self.start(&name);
        self.say(&format!("{name} ..."));
    }

    fn end(&self, step: &Step) {
        let name = step.to_string();
        let seconds = self
            .finish(&name)
            .map_or(0.0, |began| began.elapsed().as_secs_f64());
        self.say(&format!("{name} done in {seconds:.1}s"));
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

    #[test]
    fn steps_that_overlap_each_keep_their_own_time() {
        let progress = LineProgress::new(Vec::new());
        let agent = Step::Start(StackName::new("agent").unwrap());
        let controller = Step::Start(StackName::new("controller").unwrap());
        progress.begin(&agent);
        progress.begin(&controller);
        std::thread::sleep(std::time::Duration::from_millis(150));
        progress.end(&controller);
        progress.end(&agent);
        let text = String::from_utf8(progress.into_output().unwrap()).unwrap();
        let ended: Vec<&str> = text
            .lines()
            .filter(|line| line.contains("done in"))
            .collect();
        assert!(
            ended.iter().all(|line| !line.contains("done in 0.0s")),
            "{ended:?}"
        );
    }
}
