use std::time::Duration;

use indicatif::{ProgressBar, ProgressStyle};
use unity_package_core::{PROJECT_SCAN_PROGRESS_TOTAL, ProjectScanProgress};

pub struct Progress {
    bar: ProgressBar,
}

impl Progress {
    pub fn new(silent: bool) -> Self {
        let bar = if silent {
            ProgressBar::hidden()
        } else {
            ProgressBar::new_spinner()
        };
        if !silent {
            bar.enable_steady_tick(Duration::from_millis(100));
        }
        bar.set_style(spinner_style());
        if !silent {
            bar.set_message("Starting...");
            bar.tick();
        }
        Self { bar }
    }

    pub fn phase(&self, message: impl Into<String>) {
        self.resume();
        self.bar.unset_length();
        self.bar.set_style(spinner_style());
        self.bar.set_message(message.into());
        self.bar.tick();
    }

    pub fn begin(&self, message: impl Into<String>, total: usize) {
        self.resume();
        self.bar.set_length(total as u64);
        self.bar.set_position(0);
        self.bar.set_style(bar_style());
        self.bar.set_message(message.into());
        self.bar.tick();
    }

    pub fn increment(&self) {
        self.bar.inc(1);
    }

    pub fn set_position(&self, completed: usize) {
        self.resume();
        self.bar.set_position(completed as u64);
    }

    pub fn scan_project(&self, scan: &ProjectScanProgress) {
        self.resume();
        self.bar.set_length(PROJECT_SCAN_PROGRESS_TOTAL as u64);
        self.bar.set_position(scan.position as u64);
        self.bar.set_style(scan_style());
        let local_progress = if scan.total == 0 {
            "enumerating".to_owned()
        } else {
            format!("{}/{}", scan.completed, scan.total)
        };
        self.bar.set_message(format!(
            "Scanning GUIDs depth {} ({local_progress}): {}",
            scan.depth,
            scan.path.display()
        ));
        self.bar.tick();
    }

    pub fn finish_and_clear(&self) {
        self.bar.finish_and_clear();
    }

    pub fn suspend<R>(&self, action: impl FnOnce() -> R) -> R {
        self.bar.suspend(action)
    }

    fn resume(&self) {
        if self.bar.is_finished() && !self.bar.is_hidden() {
            self.bar.reset();
        }
    }

    #[cfg(test)]
    pub fn is_hidden(&self) -> bool {
        self.bar.is_hidden()
    }

    #[cfg(test)]
    pub fn message(&self) -> String {
        self.bar.message()
    }
}

fn spinner_style() -> ProgressStyle {
    ProgressStyle::with_template("{spinner:.cyan} {msg}")
        .expect("static progress style should be valid")
        .tick_chars("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏ ")
}

fn bar_style() -> ProgressStyle {
    ProgressStyle::with_template("[{bar:32.cyan/blue}] {percent:>3}% {msg}")
        .expect("static progress style should be valid")
        .progress_chars("=> ")
}

fn scan_style() -> ProgressStyle {
    ProgressStyle::with_template("[{bar:24.cyan/blue}] {percent:>3}% {msg}")
        .expect("static progress style should be valid")
        .progress_chars("=> ")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use unity_package_core::ProjectScanProgress;

    use super::Progress;

    #[test]
    fn silent_progress_is_hidden() {
        assert!(Progress::new(true).is_hidden());
    }

    #[test]
    fn initial_progress_message_is_not_empty() {
        assert_eq!(Progress::new(false).message(), "Starting...");
    }

    #[test]
    fn project_scan_message_includes_depth_and_local_progress() {
        let progress = Progress::new(false);
        progress.scan_project(&ProjectScanProgress {
            path: PathBuf::from("Assets/Example"),
            depth: 2,
            completed: 1,
            total: 3,
            position: 2_500,
        });
        assert_eq!(
            progress.message(),
            "Scanning GUIDs depth 2 (1/3): Assets/Example"
        );
    }
}
