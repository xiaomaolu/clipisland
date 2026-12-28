use crate::model::{PerfSnapshot, RuntimeState};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Sanitized local diagnostic logger (FR-012 & Section 0):
/// Never writes raw clipboard plaintext, file paths, or sensitive window titles.
pub struct DiagnosticLogger {
    log_path: PathBuf,
}

impl DiagnosticLogger {
    pub fn new(logs_dir: &Path) -> Self {
        let _ = std::fs::create_dir_all(logs_dir);
        let date = chrono::Local::now().format("%Y-%m-%d");
        Self {
            log_path: logs_dir.join(format!("clipisland-{date}.log")),
        }
    }

    pub fn info(&self, event: &str, code: Option<&str>) {
        self.write_line("INFO", event, code);
    }

    pub fn warn(&self, event: &str, code: Option<&str>) {
        self.write_line("WARN", event, code);
    }

    pub fn error(&self, event: &str, code: Option<&str>) {
        self.write_line("ERROR", event, code);
    }

    fn write_line(&self, level: &str, event: &str, code: Option<&str>) {
        let ts = chrono::Local::now().to_rfc3339();
        let safe_event = sanitize_log_field(event);
        let safe_code = code.map(sanitize_log_field).unwrap_or_else(|| "-".into());
        let line = format!("{ts} [{level}] event={safe_event} code={safe_code}\n");
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)
        {
            let _ = file.write_all(line.as_bytes());
        }
    }

    pub fn log_path(&self) -> &Path {
        &self.log_path
    }
}

fn sanitize_log_field(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect()
}

pub fn dir_size_bytes(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            total = total.saturating_add(dir_size_bytes(&p));
        } else if let Ok(meta) = entry.metadata() {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

/// Builds a sanitized diagnostics summary suitable for crash reports or settings UI.
pub fn format_diagnostic_summary(state: &RuntimeState, perf: &PerfSnapshot) -> String {
    serde_json::json!({
        "state": state,
        "perf": perf,
        "privacy": "no_clipboard_plaintext_included"
    })
    .to_string()
}
