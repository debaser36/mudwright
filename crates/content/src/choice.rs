//! Which language and which voice language play (ENG-LOC, Languages; Voice clips and language
//! packages): the language a first start takes from the OS's preferred languages, which
//! declared languages have their voice package installed, and the voice language a line's
//! clips come from.

use mudwright_assets::PackageStack;

use crate::translation::same_tag;

/// The language a first start takes: the declared language that the first matching of the
/// OS's preferred languages, most preferred first, matches, else the default language. A
/// declared tag matches an OS tag it equals, or else the OS tag's primary language subtag,
/// so an OS set to `de-DE` matches a declared `de`.
pub fn first_start_language(os: &[String], declared: &[&str], default: &str) -> String {
    for tag in os {
        let primary = tag.split(['-', '_']).next().unwrap_or(tag);
        let exact = declared.iter().find(|d| same_tag(d, tag));
        if let Some(found) = exact.or_else(|| declared.iter().find(|d| same_tag(d, primary))) {
            return (*found).to_owned();
        }
    }
    default.to_owned()
}

/// The voice language setting: "same as text", or one declared language.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum VoiceChoice {
    /// The text language's voice package when installed, else the first declared language
    /// whose package is.
    #[default]
    SameAsText,
    /// One language, by its tag.
    Language(String),
}

/// The declared languages, in declaration order, whose voice package is installed: some
/// asset of an active package lies under `voice/<language tag>/` among `paths`, the logical
/// paths of every active package's assets.
pub fn installed_voices<'a>(
    paths: impl IntoIterator<Item = &'a str>,
    declared: &[&str],
) -> Vec<String> {
    let mut found = vec![false; declared.len()];
    for path in paths {
        let Some((tag, rest)) = path.strip_prefix("voice/").and_then(|r| r.split_once('/')) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        if let Some(i) = declared.iter().position(|d| same_tag(d, tag)) {
            found[i] = true;
        }
    }
    declared
        .iter()
        .zip(found)
        .filter(|&(_, f)| f)
        .map(|(d, _)| (*d).to_owned())
        .collect()
}

/// As [`installed_voices`], over the assets of every package of a stack.
pub fn installed_voices_in(stack: &PackageStack, declared: &[&str]) -> Vec<String> {
    let packages = (0..).map_while(|i| stack.package(i));
    let paths = packages.flat_map(|p| p.entries().map(|e| e.name.as_str()));
    installed_voices(paths, declared)
}

/// What the voice language setting lists: "same as text" first, then each declared
/// language whose voice package is installed, in declaration order. `installed` is
/// [`installed_voices`]'s answer.
pub fn voice_options(installed: &[String]) -> Vec<VoiceChoice> {
    std::iter::once(VoiceChoice::SameAsText)
        .chain(installed.iter().cloned().map(VoiceChoice::Language))
        .collect()
}

/// The language whose clips lines play, or `None` for no clips: a chosen language's when its
/// package is installed; for "same as text", the text language's when installed, else the
/// first installed one in declaration order. `installed` is [`installed_voices`]'s answer,
/// so it is in declaration order. A missing package is not an error (ENG-LOC, Failures).
pub fn voice_language(choice: &VoiceChoice, text: &str, installed: &[String]) -> Option<String> {
    let find = |tag: &str| installed.iter().find(|i| same_tag(i, tag)).cloned();
    match choice {
        VoiceChoice::Language(tag) => find(tag),
        VoiceChoice::SameAsText => find(text).or_else(|| installed.first().cloned()),
    }
}

#[cfg(test)]
mod tests;
