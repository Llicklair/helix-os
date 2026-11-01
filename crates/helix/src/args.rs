//! A tiny argument parser: positionals in order, `--flag value` anywhere.

pub struct Args {
    items: Vec<String>,
}

impl Args {
    pub fn from_env() -> Self {
        Self { items: std::env::args().skip(1).collect() }
    }

    #[cfg(test)]
    pub fn from(items: &[&str]) -> Self {
        Self { items: items.iter().map(|s| s.to_string()).collect() }
    }

    /// Next positional argument (skips nothing: call `flag` first for flags).
    pub fn next(&mut self) -> Option<String> {
        let i = self.items.iter().position(|a| !a.starts_with("--"))?;
        Some(self.items.remove(i))
    }

    /// Removes `--name value` and returns the value.
    pub fn flag(&mut self, name: &str) -> Option<String> {
        let i = self.items.iter().position(|a| a == name)?;
        self.items.remove(i);
        (i < self.items.len()).then(|| self.items.remove(i))
    }

    /// Removes a boolean `--name` and says whether it was there.
    pub fn switch(&mut self, name: &str) -> bool {
        let found = self.items.iter().position(|a| a == name);
        if let Some(i) = found {
            self.items.remove(i);
        }
        found.is_some()
    }

    /// Fails if anything was left unread: a typo must not pass silently.
    pub fn finish(self) -> Result<(), String> {
        if self.items.is_empty() { Ok(()) } else { Err(format!("unexpected arguments: {}", self.items.join(" "))) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_anywhere_and_leftovers_fail() {
        let mut a = Args::from(&["eval", "--order", "4", "adfa", "--dry", "dir"]);
        assert_eq!(a.flag("--order").as_deref(), Some("4"));
        assert!(a.switch("--dry"));
        assert_eq!(a.next().as_deref(), Some("eval"));
        assert_eq!(a.next().as_deref(), Some("adfa"));
        assert_eq!(a.next().as_deref(), Some("dir"));
        assert!(a.finish().is_ok());
        let mut b = Args::from(&["x", "--typo"]);
        b.next();
        assert!(b.finish().is_err());
    }
}
