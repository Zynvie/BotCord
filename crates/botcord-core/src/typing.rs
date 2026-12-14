//! "Someone is typing…" under the message box.

use std::time::Duration;

/// How long Discord counts someone as typing after it says they started.
pub const TYPING_FOR: Duration = Duration::from_secs(10);

/// How often to tell Discord the bot is still typing: a little under
/// [`TYPING_FOR`], so it doesn't flicker off for others.
pub const RESEND_AFTER: Duration = Duration::from_secs(8);

/// What Discord shows for the people typing in a channel, in the order they
/// started, split into the names and the words after them, so the names can
/// be bold.
pub fn typing_text(names: &[String]) -> Option<(Vec<String>, &'static str)> {
    match names {
        [] => None,
        [one] => Some((vec![one.clone()], " is typing…")),
        [_, _] | [_, _, _] => Some((names.to_vec(), " are typing…")),
        _ => Some((Vec::new(), "Several people are typing…")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_who_is_typing() {
        let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        assert_eq!(typing_text(&[]), None);
        assert_eq!(typing_text(&names(&["a"])), Some((names(&["a"]), " is typing…")));
        assert_eq!(typing_text(&names(&["a", "b", "c"])).unwrap().1, " are typing…");
        assert_eq!(typing_text(&names(&["a", "b", "c", "d"])), Some((Vec::new(), "Several people are typing…")));
    }
}
