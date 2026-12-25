//! File ignore rules: sensible cross-platform defaults plus optional `.cloudcoveignore`.

use std::path::Path;

const DEFAULT_NAME_PATTERNS: &[&str] = &[
    ".DS_Store",
    "Thumbs.db",
    "desktop.ini",
    "*.tmp",
    "*.swp",
    "*.swo",
    "*~",
    "~$*",
    ".cloudcove-tmp-*",
];

#[derive(Clone, Debug)]
struct Rule {
    pattern: String,
    dir_only: bool,
    has_slash: bool,
}

#[derive(Clone, Debug)]
pub struct IgnoreRules {
    rules: Vec<Rule>,
}

impl IgnoreRules {
    pub fn load(root: &Path) -> Self {
        let mut rules: Vec<Rule> = DEFAULT_NAME_PATTERNS
            .iter()
            .map(|p| Rule {
                pattern: (*p).to_string(),
                dir_only: false,
                has_slash: false,
            })
            .collect();

        let ignore_file = root.join(".cloudcoveignore");
        if let Ok(content) = std::fs::read_to_string(ignore_file) {
            for line in content.lines() {
                let mut s = line.trim();
                if s.is_empty() || s.starts_with('#') {
                    continue;
                }
                let dir_only = s.ends_with('/');
                if dir_only {
                    s = s.trim_end_matches('/');
                }
                s = s.trim_start_matches('/');
                if s.is_empty() {
                    continue;
                }
                rules.push(Rule {
                    has_slash: s.contains('/'),
                    pattern: s.to_string(),
                    dir_only,
                });
            }
        }
        Self { rules }
    }

    /// `rel_path` uses forward slashes (`a/b/c.txt`).
    pub fn is_ignored(&self, rel_path: &str, is_dir: bool) -> bool {
        let name = rel_path.rsplit('/').next().unwrap_or(rel_path);
        for rule in &self.rules {
            if rule.dir_only && !is_dir {
                continue;
            }
            if rule.has_slash {
                if wildcard_match(&rule.pattern, rel_path) {
                    return true;
                }
            } else if wildcard_match(&rule.pattern, name) {
                return true;
            }
        }
        false
    }
}

/// Simple `*` and `?` glob matcher operating on Unicode scalar values.
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None, 0usize);

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_custom_ignore_rules() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".cloudcoveignore"),
            "# comment\nnode_modules/\n*.log\nbuild/out*\n",
        )
        .unwrap();
        let rules = IgnoreRules::load(dir.path());
        assert!(rules.is_ignored(".DS_Store", false));
        assert!(rules.is_ignored("docs/~$report.docx", false));
        assert!(rules.is_ignored("a/.cloudcove-tmp-1234", false));
        assert!(rules.is_ignored("node_modules", true));
        assert!(!rules.is_ignored("node_modules", false));
        assert!(rules.is_ignored("debug.log", false));
        assert!(rules.is_ignored("build/output.bin", false));
        assert!(!rules.is_ignored("src/main.rs", false));
    }
}
