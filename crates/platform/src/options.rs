//! The platform crate's command-line options, which work in every build and are not test
//! hooks: `--user-data <path>` and `--frame-cap <fps>` (ENG-PLAT, File system paths; Timing).

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use crate::error::PlatformError;
use crate::pacing::FrameCap;

/// The option that sets the user data directory for one run.
pub const USER_DATA: &str = "--user-data";
/// The option that sets the frame cap for one run.
pub const FRAME_CAP: &str = "--frame-cap";

/// The platform options of one run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// The user data directory, as given; relative paths resolve against the working
    /// directory.
    pub user_data: Option<PathBuf>,
    /// The frame cap for this run, overriding the setting without changing it.
    pub frame_cap: Option<FrameCap>,
}

impl Options {
    /// Takes the platform options out of the arguments after the program name, as
    /// `--option value` or `--option=value`, and returns the other arguments in order.
    pub fn parse(
        args: impl IntoIterator<Item = OsString>,
    ) -> Result<(Self, Vec<OsString>), PlatformError> {
        let mut options = Self::default();
        let mut rest = Vec::new();
        let mut args = args.into_iter().peekable();
        while let Some(arg) = args.next() {
            let Some((option, inline)) = split(&arg) else {
                rest.push(arg);
                continue;
            };
            let mut value = || -> Result<OsString, PlatformError> {
                let value = match inline.clone() {
                    Some(v) => Some(v),
                    None => args.next_if(|next| !next.to_string_lossy().starts_with("--")),
                };
                value
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| PlatformError::Option {
                        option,
                        problem: "needs a value".to_owned(),
                    })
            };
            match option {
                USER_DATA => options.user_data = Some(PathBuf::from(value()?)),
                _ => {
                    let raw = value()?;
                    let cap = raw
                        .to_str()
                        .and_then(|s| s.parse::<u32>().ok())
                        .and_then(FrameCap::from_value)
                        .ok_or_else(|| PlatformError::Option {
                            option,
                            problem: format!(
                                "`{}` is not 0 or a rate from {} to {}",
                                raw.to_string_lossy(),
                                FrameCap::MIN,
                                FrameCap::MAX
                            ),
                        })?;
                    options.frame_cap = Some(cap);
                }
            }
        }
        Ok((options, rest))
    }
}

/// The platform option an argument names, with its inline value.
fn split(arg: &OsStr) -> Option<(&'static str, Option<OsString>)> {
    let text = arg.to_str()?;
    [USER_DATA, FRAME_CAP].into_iter().find_map(|option| {
        if text == option {
            Some((option, None))
        } else {
            text.strip_prefix(option)
                .and_then(|r| r.strip_prefix('='))
                .map(|v| (option, Some(OsString::from(v))))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<(Options, Vec<OsString>), PlatformError> {
        Options::parse(args.iter().map(OsString::from))
    }

    // req: ENG-PLAT-056, ENG-PLAT-057
    #[test]
    fn options_take_their_values_and_leave_other_arguments() {
        let (o, rest) =
            parse(&["--test-hook", "--user-data", "dir", "--frame-cap=30", "x"]).unwrap();
        assert_eq!(o.user_data, Some(PathBuf::from("dir")));
        assert_eq!(o.frame_cap, Some(FrameCap::Fps(30)));
        assert_eq!(rest, ["--test-hook", "x"]);
        let (o, _) = parse(&["--frame-cap", "0"]).unwrap();
        assert_eq!(o.frame_cap, Some(FrameCap::Unlimited));
    }

    // req: ENG-PLAT-057
    #[test]
    fn a_value_outside_the_range_or_a_missing_value_names_the_option() {
        for (args, option) in [
            (&["--frame-cap", "5"][..], FRAME_CAP),
            (&["--frame-cap", "fast"][..], FRAME_CAP),
            (&["--user-data"][..], USER_DATA),
            (&["--user-data", "--frame-cap", "30"][..], USER_DATA),
            (&["--user-data="][..], USER_DATA),
        ] {
            let error = parse(args).unwrap_err();
            assert!(
                matches!(error, PlatformError::Option { option: o, .. } if o == option),
                "{args:?}: {error}"
            );
            assert!(error.to_string().contains(option));
            assert!(mudwright_core::Classify::is_fatal(&error));
        }
    }
}
