//! Glob / substring matching for entry paths (`cw find`, `cw extract`).

/// Case-insensitive glob match supporting `*` (any run) and `?` (any single character).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Normalise a path to lowercase with `\` separators.
pub fn normalize_path(p: &str) -> String {
    p.replace('/', "\\").to_lowercase()
}

/// A compiled search pattern.
///
/// * With `*` or `?`: a glob. When the pattern has no path separator it is matched against the
///   file name only, otherwise against the full path (a leading `*\` is implied).
/// * Without wildcards: a case-insensitive substring of the full path.
#[derive(Clone, Debug)]
pub struct Pattern {
    raw: String,
    glob: bool,
    has_sep: bool,
}

impl Pattern {
    /// Compile a pattern.
    pub fn new(pattern: &str) -> Self {
        let raw = normalize_path(pattern);
        Self {
            glob: raw.contains('*') || raw.contains('?'),
            has_sep: raw.contains('\\'),
            raw,
        }
    }

    /// True if the pattern uses wildcards.
    pub fn is_glob(&self) -> bool {
        self.glob
    }

    /// Does `path` (full archive path, any separators, any case) match?
    pub fn matches(&self, path: &str) -> bool {
        let path = normalize_path(path);
        if !self.glob {
            return path.contains(&self.raw);
        }
        if self.has_sep {
            glob_match(&self.raw, &path) || glob_match(&format!("*\\{}", self.raw), &path)
        } else {
            let name = path.rsplit('\\').next().unwrap_or(&path);
            glob_match(&self.raw, name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_basics() {
        assert!(glob_match("*.ytd", "Adder.YTD"));
        assert!(!glob_match("*.ytd", "adder.ydr"));
        assert!(glob_match("ad?er.*", "adder.ydr"));
        assert!(glob_match("*", ""));
        assert!(glob_match("a*b*c", "aXXbYYc"));
        assert!(!glob_match("a*b*c", "aXXbYY"));
        assert!(glob_match("**x", "x"));
        assert!(!glob_match("?", ""));
    }

    #[test]
    fn pattern_modes() {
        let p = Pattern::new("*.ytd");
        assert!(p.matches("x64a.rpf\\levels\\foo\\bar.ytd"));
        assert!(!p.matches("x64a.ytd.rpf\\foo.ydr"));
        let p = Pattern::new("adder");
        assert!(p.matches("x64e.rpf\\levels\\vehicles\\Adder.yft"));
        assert!(!p.matches("x64e.rpf\\levels\\vehicles\\zentorno.yft"));
        let p = Pattern::new("levels/*/bar.ytd");
        assert!(p.matches("x64a.rpf\\levels\\foo\\bar.ytd"));
        assert!(!p.matches("x64a.rpf\\levels\\foo\\baz.ytd"));
        let p = Pattern::new("x64a.rpf\\*.ytd");
        assert!(p.matches("x64a.rpf\\a\\b.ytd"));
    }
}
