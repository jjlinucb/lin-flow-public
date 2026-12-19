//! The call chat's minute update: what the call is talking about right now, posted into the chat
//! without John asking (John, 2026-12-17: he typed "what are they talking about now?" into a
//! chat every minute or two of every meeting). About once a minute the local model reads the
//! newest minute or two of the transcript and writes two short things: the subject in a few words, and one sentence on who is saying what
//! about it. A minute that says what the last update said posts nothing, so the chat does not
//! fill with repeats. The sentence passes the running notes' filters: a name, a number or a date
//! the stretch never said drops it, and so does a transcript line copied out.

use serde::{Deserialize, Serialize};

use super::running;
use super::summary::{parse_lists, ListSpec, ModelError, NoteModel, Request};
use crate::notes::TranscriptSegment;

/// The shortest gap between two updates.
pub const INTERVAL_SECONDS: f64 = 60.0;
/// New words since the last pass before another is worth a model call: a quiet minute, or one of
/// "yeah" and "okay", gets none.
pub const MINIMUM_NEW_WORDS: usize = 30;
/// How much of the newest transcript the model reads: about the last minute and a half of talk.
/// More, and a small model keeps describing what the call was on two minutes ago.
pub const WINDOW_WORDS: usize = 220;
/// How many earlier updates the model sees and a new one is compared with.
pub const CONTEXT_UPDATES: usize = 3;
/// The most words in a subject.
pub const SUBJECT_WORDS: usize = 8;

pub const INSTRUCTIONS: &str = concat!(
    "You tell John what a call is talking about right now, so he can glance at it and follow. Lines look like \"[m:ss] Speaker: words\". \"You\" is John's microphone and \"Others\" is everyone else; the transcript is machine speech recognition, so read through misheard words. You are given your last updates and the newest stretch of the call. Describe the last lines of the newest stretch: where the conversation is now. Two things. subject: the thing being talked about, in 2 to 6 words, like a heading: a project, a bug, a feature, a decision. saying: one full sentence of 8 to 20 words, in your own words, on who is saying or asking what about it right now, with the concrete detail (the problem, the proposal, the number, the question). Use the speaker's name when the line has one, \"someone\" when it only says Others, and John for the lines marked You. Never copy a transcript line, never start with a speaker label, and never write an empty sentence such as \"The team is discussing the project\" or \"X is being reviewed\": say what is being said. When the newest lines move to something new, the subject changes with them. Leave both empty only when the stretch is greetings, small talk or filler. Keep names, numbers, dates and product names exactly as written, and never add a name, a number or a date the stretch does not contain. No advice, no commentary, no em dashes.",
    crate::names_rule!()
);

/// One update in the chat (`updates.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    /// Seconds into the meeting, where the stretch it describes ends.
    pub at: f64,
    /// When it was posted, so the chat can order it among John's questions.
    #[serde(serialize_with = "crate::notes::ser_date", deserialize_with = "crate::notes::de_date")]
    pub posted_at: chrono::DateTime<chrono::Utc>,
    /// What the call is on, in a few words. Empty when the model gave none worth showing.
    #[serde(default)]
    pub subject: String,
    /// One sentence: who is saying what about it.
    pub text: String,
}

/// Whether to run a pass now.
pub fn is_due(new_words: usize, since_last: f64) -> bool {
    new_words >= MINIMUM_NEW_WORDS && since_last >= INTERVAL_SECONDS
}

/// The newest segments in time order, back to a word budget: never a partial segment, always at
/// least one.
pub fn tail(segments: &[TranscriptSegment], max_words: usize) -> Vec<TranscriptSegment> {
    let mut sorted: Vec<&TranscriptSegment> = segments.iter().collect();
    sorted.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut out: Vec<TranscriptSegment> = vec![];
    let mut words = 0;
    for s in sorted.into_iter().rev() {
        let n = running::word_count(&s.text);
        if !out.is_empty() && words + n > max_words {
            break;
        }
        out.push(s.clone());
        words += n;
    }
    out.reverse();
    out
}

/// The latest updates, oldest first, for the prompt and the repeat check.
pub fn recent(updates: &[Update], n: usize) -> &[Update] {
    &updates[updates.len().saturating_sub(n)..]
}

/// One pass: the update for the newest stretch as (subject, sentence), or None when there is
/// nothing new to say.
pub fn pass(model: &mut dyn NoteModel, previous: &[Update], transcript: &str, title: &str) -> Result<Option<(String, String)>, ModelError> {
    let (mut subject, mut saying) = ask(model, previous, transcript, title)?;
    // "The team is discussing X" names a topic and says nothing about it. One more try, told
    // what was wrong; the first answer still posts when the second is no better.
    if vague(&saying) {
        let (again_subject, again) = ask_again(model, previous, transcript, title, Some(&saying))?;
        if !vague(&again) && keep(&again_subject, &again, previous, transcript.trim()).is_some() {
            (subject, saying) = (again_subject, again);
        }
    }
    Ok(keep(&subject, &saying, previous, transcript.trim()))
}

/// What the model writes for the newest stretch, before the filters: (subject, sentence).
pub fn ask(model: &mut dyn NoteModel, previous: &[Update], transcript: &str, title: &str) -> Result<(String, String), ModelError> {
    ask_again(model, previous, transcript, title, None)
}

/// `ask`, with the vague sentence it wrote last time when this is the second try.
fn ask_again(model: &mut dyn NoteModel, previous: &[Update], transcript: &str, title: &str, vague_draft: Option<&str>) -> Result<(String, String), ModelError> {
    let text = transcript.trim();
    if text.is_empty() {
        return Ok(Default::default());
    }
    let earlier = if previous.is_empty() { "(none yet)".to_string() } else { previous.iter().map(|u| format!("* {}: {}", u.subject, u.text)).collect::<Vec<_>>().join("\n") };
    let request = Request {
        instructions: INSTRUCTIONS.into(),
        prompt: format!("Meeting: {title}\nYour last updates:\n{earlier}\n\nNewest stretch of the call:\n\n{text}{}", match vague_draft {
            Some(draft) => format!("\n\nYour draft was too vague: \"{draft}\" It names a topic and says nothing about it. Write it again: name the person from the lines, or say someone, then what they say, ask, propose or decide, with one concrete detail from the lines. Do not write \"the team\" and do not write \"is discussing\"."),
            None => String::new(),
        }),
        max_tokens: 120,
        lists: vec![
            ListSpec { key: "subject".into(), description: "One entry: what the call is on right now, 2 to 6 words, like a heading.".into(), at_most: 1 },
            ListSpec { key: "saying".into(), description: "One entry: a full sentence of 8 to 20 words, in your own words, on who is saying or asking what about it. Empty only for greetings and small talk.".into(), at_most: 1 },
        ],
        greedy: true,
    };
    let answer = model.complete(&request)?;
    let mut lists = parse_lists(&answer, &["subject", "saying"]).into_iter().map(|l| l.into_iter().next().unwrap_or_default());
    Ok((lists.next().unwrap_or_default(), lists.next().unwrap_or_default()))
}

/// What the model wrote, made fit to post. The sentence decides: a fragment, something the
/// stretch did not say, a transcript line copied out, or what an earlier update already said
/// posts nothing. The subject is shown when it is short and says nothing the stretch did not.
pub fn keep(subject: &str, saying: &str, previous: &[Update], transcript: &str) -> Option<(String, String)> {
    let earlier: Vec<String> = previous.iter().map(|u| u.text.clone()).collect();
    let said = running::worth_keeping(saying).filter(|l| !copied(l, transcript) && !hollow(l) && running::grounded(l, transcript, &earlier))?;
    if running::drop_repeats(std::slice::from_ref(&said), &earlier).is_empty() {
        return None;
    }
    let subject = subject.trim().trim_end_matches(['.', ':']).to_string();
    let shown = !subject.is_empty() && running::word_count(&subject) <= SUBJECT_WORDS && running::grounded(&subject, transcript, &earlier);
    Some((if shown { subject } else { String::new() }, said))
}

fn plain(text: &str) -> String {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// A transcript line handed back as the update: the words appear in the stretch, in a row.
fn copied(line: &str, transcript: &str) -> bool {
    let line = plain(line);
    line.split(' ').count() >= 4 && plain(transcript).contains(&line)
}

/// A sentence that names a subject and says nothing about it: "The roadmap is being discussed."
fn hollow(line: &str) -> bool {
    const EMPTY: &[&str] = &["is being discussed", "are being discussed", "is being reviewed", "are being reviewed", "is being refined", "is being discussed and refined", "is discussing the", "are discussing the"];
    let l = line.to_lowercase();
    let l = l.trim_end_matches('.');
    running::word_count(l) <= 9 && EMPTY.iter().any(|e| l.contains(e))
}

/// A sentence about nobody in particular doing nothing in particular: "The team is discussing
/// the onboarding flow and the integrations." Any length, unlike `hollow`.
fn vague(line: &str) -> bool {
    const WHO: &[&str] = &["the team ", "they ", "everyone ", "the group ", "participants ", "people ", "the call ", "the meeting "];
    const DOING: &[&str] = &["is discussing", "are discussing", "is talking about", "are talking about", "is reviewing", "are reviewing", "is going over", "are going over", "is focused on", "are focused on"];
    let l = line.trim().to_lowercase();
    WHO.iter().any(|w| l.strip_prefix(w).is_some_and(|rest| DOING.iter().any(|d| rest.starts_with(d))))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scripted(Vec<String>, Vec<Request>);

    impl NoteModel for Scripted {
        fn name(&self) -> String {
            "scripted".into()
        }
        fn window_characters(&self) -> usize {
            6_500
        }
        fn complete(&mut self, request: &Request) -> Result<String, ModelError> {
            self.1.push(request.clone());
            Ok(self.0.remove(0))
        }
    }

    const STRETCH: &str = "[4:02] Priya: The parser rewrite is slipping, the tokenizer still fails on nested quotes.\n[4:15] Marcus: Can it land by Friday if we skip the fuzz tests?\n[4:21] Priya: Maybe, I need a day to look at the nested quotes first.";

    fn update(subject: &str, text: &str) -> Update {
        Update { at: 0.0, posted_at: crate::notes::now(), subject: subject.into(), text: text.into() }
    }

    fn pair(subject: &str, text: &str) -> Option<(String, String)> {
        Some((subject.into(), text.into()))
    }

    #[test]
    fn an_update_is_the_subject_and_who_is_saying_what() {
        let answer = r#"{"subject":["Parser rewrite"],"saying":["Marcus asks Priya whether the rewrite can land by Friday without the fuzz tests."]}"#;
        let mut m = Scripted(vec![answer.into()], vec![]);
        assert_eq!(pass(&mut m, &[], STRETCH, "Standup").unwrap(), pair("Parser rewrite", "Marcus asks Priya whether the rewrite can land by Friday without the fuzz tests."));
        assert!(m.1[0].prompt.contains("Your last updates:\n(none yet)"));
        assert!(m.1[0].prompt.ends_with("first."));
    }

    #[test]
    fn what_the_last_update_said_posts_nothing() {
        let previous = [update("Parser rewrite", "Marcus asks Priya whether the rewrite can land by Friday without the fuzz tests.")];
        let answers = [
            r#"{"subject":["Parser rewrite"],"saying":["Marcus is asking Priya whether the rewrite lands by Friday without fuzz tests."]}"#,
            r#"{"subject":["Parser rewrite"],"saying":["Priya needs a day on the nested quotes before she can promise the rewrite."]}"#,
        ];
        let mut m = Scripted(answers.iter().map(|a| a.to_string()).collect(), vec![]);
        assert_eq!(pass(&mut m, &previous, STRETCH, "Standup").unwrap(), None);
        // The same subject with something new said about it does post.
        assert_eq!(pass(&mut m, &previous, STRETCH, "Standup").unwrap(), pair("Parser rewrite", "Priya needs a day on the nested quotes before she can promise the rewrite."));
        assert!(m.1[0].prompt.contains("* Parser rewrite: Marcus asks Priya"));
    }

    #[test]
    fn nothing_new_and_empty_answers_post_nothing() {
        let mut m = Scripted(vec![r#"{"subject":[],"saying":[]}"#.into(), "not json at all".into(), r#"{"subject":["Parser rewrite"],"saying":[]}"#.into()], vec![]);
        for _ in 0..3 {
            assert_eq!(pass(&mut m, &[], STRETCH, "Standup").unwrap(), None);
        }
        // No transcript, no model call.
        assert_eq!(pass(&mut m, &[], "  \n", "Standup").unwrap(), None);
        assert_eq!(m.1.len(), 3);
    }

    #[test]
    fn what_the_call_never_said_is_dropped() {
        let good = "Priya needs a day on the nested quotes before she can promise the rewrite.";
        // An invented person or date in the sentence: no update at all.
        assert_eq!(keep("Parser rewrite", "Dana wants the parser rewrite finished before the 2027 budget review.", &[], STRETCH), None);
        // A transcript line copied out, with or without its speaker label.
        assert_eq!(keep("Parser rewrite", "Marcus: Can it land by Friday if we skip the fuzz tests?", &[], STRETCH), None);
        assert_eq!(keep("Parser rewrite", "I need a day to look at the nested quotes first", &[], STRETCH), None);
        // A sentence that says nothing.
        assert_eq!(keep("Parser rewrite", "The parser rewrite is being discussed.", &[], STRETCH), None);
        assert_eq!(keep("Parser rewrite", "Parser rewrite", &[], STRETCH), None);
        // A subject that is a sentence, or names what the stretch did not, is left off; the sentence still posts.
        assert_eq!(keep("The team talks about whether the parser rewrite can possibly land on time", good, &[], STRETCH), pair("", good));
        assert_eq!(keep("Budget for 2027", good, &[], STRETCH), pair("", good));
        assert_eq!(keep("Parser rewrite.", good, &[], STRETCH), pair("Parser rewrite", good));
    }

    #[test]
    fn a_pass_waits_for_a_minute_and_for_new_words() {
        assert!(is_due(MINIMUM_NEW_WORDS, INTERVAL_SECONDS));
        assert!(!is_due(MINIMUM_NEW_WORDS, INTERVAL_SECONDS - 1.0));
        assert!(!is_due(MINIMUM_NEW_WORDS - 1, 600.0));
    }

    #[test]
    fn the_tail_is_the_newest_talk_and_never_splits_a_line() {
        let seg = |id: &str, start: f64, text: &str| TranscriptSegment { id: id.into(), start, end: start + 5.0, text: text.into(), speaker: "Others".into() };
        let all = vec![seg("c", 30.0, "five more words right here"), seg("a", 10.0, "one two three four five"), seg("b", 20.0, "six seven eight nine ten")];
        let ids = |v: Vec<TranscriptSegment>| v.into_iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(ids(tail(&all, 10)), ["b", "c"]);
        assert_eq!(ids(tail(&all, 9)), ["c"]);
        // One long line is still read whole.
        assert_eq!(ids(tail(&all, 2)), ["c"]);
        assert!(tail(&[], 10).is_empty());
    }

    #[test]
    fn recent_is_the_latest_updates() {
        let all = [update("a", "one"), update("b", "two"), update("c", "three")];
        assert_eq!(recent(&all, 2).iter().map(|u| u.text.as_str()).collect::<Vec<_>>(), ["two", "three"]);
        assert_eq!(recent(&all, 9).len(), 3);
    }

    #[test]
    fn a_vague_sentence_gets_one_more_try() {
        let vague_answer = r#"{"subject":["Parser rewrite"],"saying":["The team is discussing the parser rewrite and the nested quotes in the tokenizer."]}"#;
        let better = r#"{"subject":["Parser rewrite"],"saying":["Marcus asks Priya whether the rewrite can land by Friday without the fuzz tests."]}"#;
        let mut m = Scripted(vec![vague_answer.into(), better.into()], vec![]);
        assert_eq!(pass(&mut m, &[], STRETCH, "Standup").unwrap(), pair("Parser rewrite", "Marcus asks Priya whether the rewrite can land by Friday without the fuzz tests."));
        assert!(m.1[1].prompt.contains("Your draft was too vague"));
        // A second vague answer leaves the first one standing: the topic is still worth a line.
        let mut m = Scripted(vec![vague_answer.into(), vague_answer.into()], vec![]);
        assert_eq!(pass(&mut m, &[], STRETCH, "Standup").unwrap().unwrap().1, "The team is discussing the parser rewrite and the nested quotes in the tokenizer.");
        // A sentence with a person and a point is not asked for twice.
        let mut m = Scripted(vec![better.into()], vec![]);
        assert!(pass(&mut m, &[], STRETCH, "Standup").unwrap().is_some());
        assert_eq!(m.1.len(), 1);
    }
}
