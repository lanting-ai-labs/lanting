//! Choosing the shell a terminal session runs.

/// Fallback shell when `$SHELL` is missing or empty.
pub const FALLBACK_SHELL: &str = "/bin/sh";

/// The shell of the current process: `$SHELL`, falling back to `/bin/sh`.
pub fn select_shell() -> String {
    select_shell_from(|key| std::env::var(key).ok())
}

/// [`select_shell`] with an injectable lookup, so the fallback can be tested
/// without touching the process environment.
///
/// A missing, empty or whitespace-only `$SHELL` falls back to
/// [`FALLBACK_SHELL`]. The value is trimmed so a trailing newline in the
/// environment does not turn into a path that cannot be spawned.
pub fn select_shell_from(lookup: impl Fn(&str) -> Option<String>) -> String {
    lookup("SHELL")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| FALLBACK_SHELL.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configured_shell_is_used_verbatim() {
        let shell = select_shell_from(|key| (key == "SHELL").then(|| "/bin/bash".to_owned()));
        assert_eq!(shell, "/bin/bash");

        let shell =
            select_shell_from(|key| (key == "SHELL").then(|| " /usr/bin/zsh \n".to_owned()));
        assert_eq!(shell, "/usr/bin/zsh");
    }

    #[test]
    fn a_missing_or_empty_shell_falls_back_to_bin_sh() {
        assert_eq!(select_shell_from(|_| None), FALLBACK_SHELL);
        assert_eq!(
            select_shell_from(|key| (key == "SHELL").then(String::new)),
            FALLBACK_SHELL
        );
        assert_eq!(
            select_shell_from(|key| (key == "SHELL").then(|| "   ".to_owned())),
            FALLBACK_SHELL
        );
    }
}
