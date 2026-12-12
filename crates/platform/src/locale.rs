//! The OS's preferred languages, for the language a first start takes (ENG-LOC, Languages).

use std::ffi::CStr;

use sdl3_sys::everything as sdl;

/// The OS's preferred languages, most preferred first, as BCP 47 tags such as `de-DE` or
/// `en`; empty when the OS doesn't say. SDL asks the OS each call, which may be slow, so a
/// caller asks once, at start.
pub fn preferred_languages() -> Vec<String> {
    // SAFETY: needs no initialized SDL; it returns null or one allocation holding a
    // null-terminated array of locales, freed below and read only before that.
    let list = unsafe { sdl::SDL_GetPreferredLocales(std::ptr::null_mut()) };
    if list.is_null() {
        return Vec::new();
    }
    let mut tags = Vec::new();
    for i in 0.. {
        // SAFETY: the array is null-terminated, and `i` stops at its terminator.
        let locale = unsafe { *list.add(i) };
        if locale.is_null() {
            break;
        }
        // SAFETY: a non-null entry points to a valid `SDL_Locale` in the same allocation.
        let locale = unsafe { *locale };
        if locale.language.is_null() {
            continue;
        }
        // SAFETY: SDL's strings are NUL-terminated and live as long as the allocation.
        let language = unsafe { CStr::from_ptr(locale.language) }.to_string_lossy();
        let mut tag = language.into_owned();
        if !locale.country.is_null() {
            // SAFETY: as above.
            let country = unsafe { CStr::from_ptr(locale.country) }.to_string_lossy();
            if !country.is_empty() {
                tag.push('-');
                tag.push_str(&country);
            }
        }
        if !tag.is_empty() {
            tags.push(tag);
        }
    }
    // SAFETY: `list` came from SDL_GetPreferredLocales as one allocation, freed once, and
    // nothing read from it is used after this.
    unsafe { sdl::SDL_free(list.cast()) };
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHILD: &str = "MUDWRIGHT_CHILD_TEST";

    /// Runs `name` again in a child process with the locale variables set to `env`.
    #[cfg(unix)]
    fn run_child(name: &str, env: &[(&str, &str)]) {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env(CHILD, "1");
        for key in ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"] {
            cmd.env_remove(key);
        }
        cmd.envs(env.iter().copied());
        let out = cmd.output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success() && text.contains("1 passed"), "{text}");
    }

    // req: ENG-LOC-022
    #[cfg(unix)]
    #[test]
    fn an_os_set_to_german_reports_de_de_first() {
        if std::env::var_os(CHILD).is_none() {
            return run_child(
                "locale::tests::an_os_set_to_german_reports_de_de_first",
                &[("LANG", "de_DE.UTF-8")],
            );
        }
        assert_eq!(
            preferred_languages().first().map(String::as_str),
            Some("de-DE")
        );
    }

    // req: ENG-LOC-022
    #[cfg(unix)]
    #[test]
    fn an_os_set_to_french_reports_fr_fr_first() {
        if std::env::var_os(CHILD).is_none() {
            return run_child(
                "locale::tests::an_os_set_to_french_reports_fr_fr_first",
                &[("LANG", "fr_FR.UTF-8")],
            );
        }
        assert_eq!(
            preferred_languages().first().map(String::as_str),
            Some("fr-FR")
        );
    }

    #[test]
    fn every_reported_tag_is_non_empty() {
        assert!(preferred_languages().iter().all(|t| !t.is_empty()));
    }
}
