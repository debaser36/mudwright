//! Keeping the OS user name out of logs, reports, and bundles: the player's home directory is
//! replaced in every path (ENG-DIAG, Crash reports).

use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// The environment variable that holds the home directory.
#[cfg(windows)]
const HOME_VAR: &str = "USERPROFILE";
#[cfg(not(windows))]
const HOME_VAR: &str = "HOME";

/// What a home directory is replaced with.
#[cfg(windows)]
pub const HOME_SHOWN: &str = "%USERPROFILE%";
/// What a home directory is replaced with.
#[cfg(not(windows))]
pub const HOME_SHOWN: &str = "~";

/// The home directory from the environment, if one is set.
pub fn home_from_env() -> Option<PathBuf> {
    std::env::var_os(HOME_VAR)
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// Replaces the player's home directory in text with [`HOME_SHOWN`].
#[derive(Clone, Debug, Default)]
pub struct Redactor {
    /// The home directory as it may appear in text; on Windows also with `/` separators.
    forms: Vec<String>,
    /// Windows paths match without regard to ASCII case.
    fold_case: bool,
}

impl Redactor {
    /// A redactor for the home directory in the environment.
    pub fn from_env() -> Self {
        Self::new(home_from_env().as_deref())
    }

    /// A redactor for `home`; none, or a root directory, which every path would match,
    /// redacts nothing.
    pub fn new(home: Option<&Path>) -> Self {
        let Some(home) = home else {
            return Self::default();
        };
        let text = home.to_string_lossy();
        let text = text.trim_end_matches(['/', '\\']);
        if Path::new(text).components().count() < 2 {
            return Self::default();
        }
        let mut forms = vec![text.to_owned()];
        if cfg!(windows) {
            let slashed = text.replace('\\', "/");
            if slashed != text {
                forms.push(slashed);
            }
        }
        Self {
            forms,
            fold_case: cfg!(windows),
        }
    }

    /// `text` with every occurrence of the home directory that ends a path segment replaced.
    pub fn apply<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut out = Cow::Borrowed(text);
        for form in &self.forms {
            if let Some(replaced) = replace(&out, form, self.fold_case) {
                out = Cow::Owned(replaced);
            }
        }
        out
    }
}

/// `text` with `home` replaced, or none if it doesn't occur.
fn replace(text: &str, home: &str, fold_case: bool) -> Option<String> {
    // ASCII case folding keeps every byte offset, so offsets in `hay` are offsets in `text`.
    let (hay, needle) = if fold_case {
        (
            Cow::Owned(text.to_ascii_lowercase()),
            home.to_ascii_lowercase(),
        )
    } else {
        (Cow::Borrowed(text), home.to_owned())
    };
    let mut out = String::new();
    let mut copied = 0;
    let mut from = 0;
    while let Some(i) = hay[from..].find(&needle) {
        let start = from + i;
        let end = start + needle.len();
        if ends_segment(&text[end..]) {
            out.push_str(&text[copied..start]);
            out.push_str(HOME_SHOWN);
            copied = end;
        }
        from = end;
    }
    if copied == 0 {
        return None;
    }
    out.push_str(&text[copied..]);
    Some(out)
}

/// Whether the text after a match ends the home directory's last segment, so `/home/ann`
/// doesn't match inside `/home/anna`. A full stop ends it only before a space or the end, as
/// at the end of a sentence.
fn ends_segment(rest: &str) -> bool {
    let mut chars = rest.chars();
    match chars.next() {
        None => true,
        Some('.') => chars.next().is_none_or(char::is_whitespace),
        Some(c) => !(c.is_alphanumeric() || c == '_' || c == '-'),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn the_home_directory_is_replaced_where_it_ends_a_segment() {
        let r = Redactor::new(Some(Path::new("/home/ann/")));
        assert_eq!(
            r.apply("can't read /home/ann/mods/a.ron, see /home/ann."),
            "can't read ~/mods/a.ron, see ~."
        );
        assert_eq!(
            r.apply("/home/anna/x and /home/ann.bak"),
            "/home/anna/x and /home/ann.bak"
        );
        assert_eq!(r.apply("\"/home/ann\""), "\"~\"");
        assert!(matches!(r.apply("nothing here"), Cow::Borrowed(_)));
    }

    #[cfg(windows)]
    #[test]
    fn the_home_directory_is_replaced_in_either_separator_and_case() {
        let r = Redactor::new(Some(Path::new(r"C:\Users\Ann")));
        assert_eq!(
            r.apply(r"c:\users\ann\mods\a.ron and C:/Users/Ann/x"),
            r"%USERPROFILE%\mods\a.ron and %USERPROFILE%/x"
        );
    }

    #[test]
    fn a_root_or_missing_home_redacts_nothing() {
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        assert_eq!(Redactor::new(Some(Path::new(root))).apply("/a/b"), "/a/b");
        assert_eq!(Redactor::new(None).apply("/a/b"), "/a/b");
    }
}
