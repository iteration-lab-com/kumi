//! Diagnostics: a stable code, severity, the file, what is wrong, and how to fix it.
use kumi_rt::json;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone)]
pub struct Diag {
    pub severity: Severity,
    pub code: &'static str,
    pub file: String,
    pub msg: String,
    pub fix: Option<String>,
}

#[derive(Default)]
pub struct Diags {
    pub list: Vec<Diag>,
}

impl Diags {
    pub fn err(&mut self, code: &'static str, file: &str, msg: impl Into<String>) {
        self.list.push(Diag { severity: Severity::Error, code, file: file.to_string(), msg: msg.into(), fix: None });
    }
    pub fn fix(&mut self, code: &'static str, file: &str, msg: impl Into<String>, fix: impl Into<String>) {
        self.list.push(Diag { severity: Severity::Error, code, file: file.to_string(), msg: msg.into(), fix: Some(fix.into()) });
    }
    #[allow(dead_code)]
    pub fn warn(&mut self, code: &'static str, file: &str, msg: impl Into<String>) {
        self.list.push(Diag { severity: Severity::Warning, code, file: file.to_string(), msg: msg.into(), fix: None });
    }
    #[allow(dead_code)]
    pub fn warn_fix(&mut self, code: &'static str, file: &str, msg: impl Into<String>, fix: impl Into<String>) {
        self.list.push(Diag { severity: Severity::Warning, code, file: file.to_string(), msg: msg.into(), fix: Some(fix.into()) });
    }
    pub fn ok(&self) -> bool {
        !self.list.iter().any(|d| d.severity == Severity::Error)
    }
    pub fn error_count(&self) -> usize {
        self.list.iter().filter(|d| d.severity == Severity::Error).count()
    }
    #[allow(dead_code)]
    pub fn warning_count(&self) -> usize {
        self.list.iter().filter(|d| d.severity == Severity::Warning).count()
    }
    /// Print the diagnostics. Text output stops after 30; JSON output is complete.
    pub fn print(&self, as_json: bool) {
        let shown = if as_json { self.list.len() } else { self.list.len().min(30) };
        if shown < self.list.len() {
            eprintln!("kumi: showing the first {shown} of {} diagnostics", self.list.len());
        }
        for d in &self.list[..shown] {
            let sev = match d.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            };
            if as_json {
                let mut s = String::from("{\"code\":");
                json::str_into(&mut s, d.code);
                s.push_str(",\"file\":");
                json::str_into(&mut s, &d.file);
                s.push_str(",\"message\":");
                json::str_into(&mut s, &d.msg);
                if let Some(f) = &d.fix {
                    s.push_str(",\"fix\":");
                    json::str_into(&mut s, f);
                }
                s.push_str(",\"severity\":");
                json::str_into(&mut s, sev);
                s.push('}');
                println!("{s}");
            } else {
                eprintln!("{sev}[{}] {}: {}", d.code, d.file, d.msg);
                match &d.fix {
                    Some(f) => eprintln!("  fix: {f}"),
                    // No fix line of its own: the code's entry has the general one, with a
                    // before and an after. A diagnostic that says what to write needs no pointer.
                    None => eprintln!("  more: kumi docs {}", d.code),
                }
            }
        }
    }
}

/// The closest known name, for "did you mean".
pub fn nearest<'a>(word: &str, known: &[&'a str]) -> Option<&'a str> {
    fn dist(a: &str, b: &str) -> usize {
        let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        let mut prev: Vec<usize> = (0..=b.len()).collect();
        for i in 1..=a.len() {
            let mut cur = vec![i];
            for j in 1..=b.len() {
                cur.push((prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + (a[i - 1] != b[j - 1]) as usize));
            }
            prev = cur;
        }
        prev[b.len()]
    }
    known.iter().map(|k| (dist(word, k), *k)).filter(|(d, _)| *d <= 2.max(word.len() / 3)).min().map(|(_, k)| k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warnings_do_not_fail_ok_and_count_separately() {
        let mut d = Diags::default();
        assert!(d.ok());
        d.warn_fix("W001", "kumi.toml", "deprecated setting", "run `kumi upgrade`");
        assert!(d.ok(), "warnings must never make Diags::ok() false");
        assert_eq!(d.error_count(), 0);
        assert_eq!(d.warning_count(), 1);
        d.err("E001", "kumi.toml", "broken");
        assert!(!d.ok());
        assert_eq!(d.error_count(), 1);
        assert_eq!(d.warning_count(), 1);
    }
}
