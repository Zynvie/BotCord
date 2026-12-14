//! Polls: what a new one is made of, and how a posted one stands.

use serde_json::json;
use twilight_model::poll::Poll;

/// How long a poll can run, in hours, as Discord offers.
pub const DURATIONS: [(&str, u32); 5] = [("1 hour", 1), ("4 hours", 4), ("8 hours", 8), ("24 hours", 24), ("3 days", 72)];
/// Discord allows up to 10 answers.
pub const MAX_ANSWERS: usize = 10;
pub const MAX_QUESTION: usize = 300;
pub const MAX_ANSWER: usize = 55;

/// A poll about to be posted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollDraft {
    pub question: String,
    pub answers: Vec<String>,
    pub hours: u32,
    pub multiselect: bool,
}

impl PollDraft {
    /// The message body Discord wants. Twilight's poll model has no
    /// duration, so the request is made by hand.
    pub fn body(&self) -> String {
        let answers: Vec<_> = self.answers.iter().map(|text| json!({ "poll_media": { "text": text } })).collect();
        json!({
            "poll": {
                "question": { "text": self.question },
                "answers": answers,
                "duration": self.hours,
                "allow_multiselect": self.multiselect,
                "layout_type": 1,
            }
        })
        .to_string()
    }
}

/// One answer of a posted poll, with how it's doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerTally {
    pub id: u8,
    pub text: String,
    /// A Unicode emoji, or a custom one's id.
    pub emoji: Option<AnswerEmoji>,
    pub votes: u64,
    pub me_voted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerEmoji {
    Unicode(String),
    Custom { id: u64, animated: bool },
}

/// A posted poll, as the chat shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollView {
    pub question: String,
    pub answers: Vec<AnswerTally>,
    pub multiselect: bool,
    /// When it ends, in Unix seconds.
    pub expiry: Option<i64>,
    /// Whether the votes are final, after it ended.
    pub finalized: bool,
    pub total: u64,
}

impl PollView {
    pub fn new(poll: &Poll) -> Self {
        let counts = poll.results.as_ref().map(|results| results.answer_counts.as_slice()).unwrap_or_default();
        let total: u64 = counts.iter().map(|count| count.count).sum();
        let answers = poll
            .answers
            .iter()
            .map(|answer| {
                let id = answer.answer_id;
                let count = counts.iter().find(|count| u64::from(count.id) == u64::from(id));
                let votes = count.map_or(0, |count| count.count);
                let emoji = answer.poll_media.emoji.as_ref().and_then(|emoji| match (emoji.id, &emoji.name) {
                    (Some(id), _) => Some(AnswerEmoji::Custom { id: id.get(), animated: emoji.animated }),
                    (None, Some(name)) => Some(AnswerEmoji::Unicode(name.clone())),
                    _ => None,
                });
                AnswerTally {
                    id,
                    text: answer.poll_media.text.clone().unwrap_or_default(),
                    emoji,
                    votes,
                    me_voted: count.is_some_and(|count| count.me_voted),
                }
            })
            .collect();
        Self {
            question: poll.question.text.clone().unwrap_or_default(),
            answers,
            multiselect: poll.allow_multiselect,
            expiry: poll.expiry.map(|expiry| expiry.as_secs()),
            finalized: poll.results.as_ref().is_some_and(|results| results.is_finalized),
            total,
        }
    }

    /// Whether it's over, given the time now in Unix seconds.
    pub fn ended(&self, now: i64) -> bool {
        self.finalized || self.expiry.is_some_and(|expiry| expiry <= now)
    }

    /// Counts a vote coming or going, as the gateway reports them.
    pub fn vote(&mut self, answer: u8, add: bool) {
        let Some(tally) = self.answers.iter_mut().find(|tally| tally.id == answer) else { return };
        if add {
            tally.votes += 1;
            self.total += 1;
        } else if tally.votes > 0 {
            tally.votes -= 1;
            self.total -= 1;
        }
    }

    /// An answer's share of all votes, 0 to 1.
    pub fn share(&self, answer: &AnswerTally) -> f32 {
        if self.total == 0 { 0. } else { answer.votes as f32 / self.total as f32 }
    }

    /// The answers with the most votes, once there are any.
    pub fn winners(&self) -> Vec<u8> {
        let best = self.answers.iter().map(|answer| answer.votes).max().unwrap_or(0);
        if best == 0 {
            return Vec::new();
        }
        self.answers.iter().filter(|answer| answer.votes == best).map(|answer| answer.id).collect()
    }
}

/// "23h left", "5m left", like Discord's poll footer.
pub fn time_left(expiry: i64, now: i64) -> String {
    let left = (expiry - now).max(0);
    match left {
        0..60 => "Less than a minute left".to_owned(),
        60..3600 => format!("{}m left", left / 60),
        3600..86_400 => format!("{}h left", left / 3600),
        _ => format!("{}d left", left / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_has_duration_and_answers() {
        let draft = PollDraft { question: "Tabs?".into(), answers: vec!["Yes".into(), "No".into()], hours: 24, multiselect: false };
        let body: serde_json::Value = serde_json::from_str(&draft.body()).unwrap();
        assert_eq!(body["poll"]["duration"], 24);
        assert_eq!(body["poll"]["answers"][1]["poll_media"]["text"], "No");
    }

    #[test]
    fn votes_move_the_shares() {
        let tally = |id, votes| AnswerTally { id, text: String::new(), emoji: None, votes, me_voted: false };
        let mut poll = PollView { question: String::new(), answers: vec![tally(1, 1), tally(2, 0)], multiselect: false, expiry: None, finalized: false, total: 1 };
        poll.vote(2, true);
        poll.vote(2, true);
        poll.vote(1, false);
        poll.vote(1, false);
        assert_eq!((poll.total, poll.answers[0].votes, poll.share(&poll.answers[1])), (2, 0, 1.));
        assert_eq!(poll.winners(), vec![2]);
    }

    #[test]
    fn time_left_reads_like_discord() {
        assert_eq!(time_left(100, 90), "Less than a minute left");
        assert_eq!(time_left(7200 + 100, 100), "2h left");
        assert_eq!(time_left(3 * 86_400, 0), "3d left");
    }
}
