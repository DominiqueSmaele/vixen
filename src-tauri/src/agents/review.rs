//! Reviews of an agent's changes, in rounds: what a new reviewer is asked, with the earlier
//! rounds' reviews and the author's answers, and how a review is handed back to the author.
//! Everything about earlier rounds is read from the author's conversation and its snapshots,
//! so it survives reviewers being discarded.

use super::checkpoint::Checkpoint;
use super::stream::{Entry, Transcript};

/// What a hand-off to the author starts with. Earlier rounds are found by it, so it stays the
/// same as in conversations from older versions.
pub(super) const HANDOFF_START: &str = "A reviewer looked at your changes";

/// How many of the latest rounds a new reviewer reads.
const ROUNDS_SHOWN: usize = 3;

/// How much of each earlier review, and of each answer, a new reviewer reads.
const ROUND_CHARS: usize = 6_000;

/// What holds a merge back, said the same way to reviewers and authors.
pub(super) const BLOCKING: &str = "A finding blocks merging when it can lose the user's work, merge work that wasn't reviewed or was thrown away, \
leak private data, or break a main flow. Everything else is a follow-up.";

/// How an author deals with findings: by the rule they break, not one place at a time.
pub(super) const FIXING: &str = "For each finding, name the rule it breaks (such as \"only the reviewed commit is merged\"), \
look through the whole branch for other places that break the same rule, and fix them all. \
Give each fix a test that fails on the old code.";

/// One earlier round: a review handed to the author, and what the author answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Round {
    pub review: String,
    /// The author's last message of the turn the review started; None while it hasn't answered.
    pub answer: Option<String>,
    /// The snapshot of the author's files from just before it read the review: what was reviewed.
    pub snapshot: Option<String>,
}

/// What a reviewer says about merging, from the review's own words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    Ready,
    NotReady,
    /// The review doesn't say.
    Unsaid,
}

/// The rounds of review the author was handed, oldest first.
pub(super) fn rounds(transcript: &Transcript, checkpoints: &[Checkpoint]) -> Vec<Round> {
    let entries = &transcript.entries;
    let mut rounds = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let Entry::User { text, .. } = entry else { continue };
        if !text.starts_with(HANDOFF_START) {
            continue;
        }
        // The review comes after the hand-off's own first paragraph.
        let review = text.split_once("\n\n").map_or("", |(_, review)| review).trim();
        if review.is_empty() {
            continue;
        }
        let answer = entries[index + 1..]
            .iter()
            .take_while(|entry| !matches!(entry, Entry::User { .. }))
            .filter_map(|entry| match entry {
                Entry::Assistant { text, .. } if !text.trim().is_empty() => Some(text.trim().to_string()),
                _ => None,
            })
            .last();
        let snapshot = checkpoints.iter().find(|checkpoint| checkpoint.entry == index).map(|checkpoint| checkpoint.commit.clone());
        rounds.push(Round { review: review.to_string(), answer, snapshot });
    }
    rounds
}

/// What a new reviewer is asked. From the second round on, it reads the latest earlier rounds,
/// checks those fixes first, and looks hardest at what changed since: `now` is a snapshot of
/// the author's files as they are.
pub(super) fn task(rounds: &[Round], now: Option<&str>) -> String {
    let Some(last) = rounds.last() else { return "Review the changes on this branch.".to_string() };
    let number = rounds.len() + 1;
    let since = match (&last.snapshot, now) {
        (Some(before), Some(now)) => {
            format!(" What changed since the last review is `git diff {before} {now}` (both are snapshots of every file, untracked ones too): review that closely.")
        }
        _ => String::new(),
    };
    let mut out = format!(
        "Review the changes on this branch. This is review round {number}; earlier reviews and the author's answers are below.\n\n\
         First check each finding the author says it fixed: is it really fixed, and did the fix break anything nearby? \
         Don't raise again what the author chose not to change unless its reason is wrong, and then say why.{since} \
         Look at the rest of the branch only for problems that block merging; any other new problem is a follow-up."
    );
    let shown = rounds.len().saturating_sub(ROUNDS_SHOWN);
    for (offset, round) in rounds[shown..].iter().enumerate() {
        let round_number = shown + offset + 1;
        out.push_str(&format!("\n\n## Review {round_number}\n\n{}", clip(&round.review)));
        let answer = round.answer.as_deref().map_or_else(|| "(The author didn't answer.)".to_string(), clip);
        out.push_str(&format!("\n\n## The author's answer to review {round_number}\n\n{answer}"));
    }
    out
}

/// What the author is sent with a review: what to fix, and how, by what the reviewer concluded.
pub(super) fn handoff(review: &str) -> String {
    let ask = match verdict(review) {
        Verdict::Ready => format!(
            "{HANDOFF_START} and found nothing that blocks merging. Fix only the follow-ups that are quick and safe, each with a test, and list the rest for later. \
             End with what you chose not to change and why."
        ),
        Verdict::NotReady | Verdict::Unsaid => format!(
            "{HANDOFF_START}. {FIXING} Fix every finding that blocks merging; of the follow-ups, fix what's quick and safe. \
             End with the rules you fixed, and what you chose not to change and why."
        ),
    };
    format!("{ask}\n\n{}", review.trim())
}

/// Whether the review says the branch is ready to merge. The verdict line reviewers are asked
/// to end with decides, also when a remark follows it, and only an exact "ready to merge" there
/// approves. Without one, the first time the review mentions merging counts, unless it says
/// what has to happen first.
pub(super) fn verdict(review: &str) -> Verdict {
    let markup = |c: char| matches!(c, '*' | '_' | '`');
    let line = review.lines().rev().map(|line| line.trim().trim_start_matches(['#', '-', ' ']).trim_matches(markup).trim().to_lowercase()).find(|line| line.starts_with("verdict"));
    if let Some(said) = line.as_deref().and_then(|line| line.strip_prefix("verdict")) {
        let said = said.trim_start_matches(|c: char| c == ':' || c == ' ' || markup(c));
        return if said.trim_end_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace()) == "ready to merge" { Verdict::Ready } else { Verdict::NotReady };
    }
    let lower = review.to_lowercase().replace('’', "'");
    let Some(at) = lower.find("ready to merge") else { return Verdict::Unsaid };
    let mut before = lower[..at].trim_end();
    while let Some(rest) = ["quite", "yet", "fully", "really", "entirely"].iter().find_map(|word| before.strip_suffix(word)) {
        before = rest.trim_end();
    }
    let after = lower[at + "ready to merge".len()..].trim_start();
    let not_yet = ["once ", "after ", "when ", "if ", "as soon as "].iter().any(|word| after.starts_with(word));
    // A whole word: "knot ready to merge" isn't a no.
    let denied = ["not", "isn't", "aren't", "wouldn't", "won't", "never", "almost", "nearly"]
        .iter()
        .any(|word| before.strip_suffix(word).is_some_and(|rest| !rest.ends_with(|c: char| c.is_alphanumeric())));
    if denied || not_yet { Verdict::NotReady } else { Verdict::Ready }
}

fn clip(text: &str) -> String {
    if text.chars().count() <= ROUND_CHARS { text.to_string() } else { format!("{}…", text.chars().take(ROUND_CHARS).collect::<String>()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transcript(entries: Vec<Entry>) -> Transcript {
        let mut transcript = Transcript::default();
        for entry in entries {
            transcript.push(entry);
        }
        transcript
    }

    fn user(text: &str) -> Entry {
        Entry::User { text: text.into(), images: Vec::new(), files: Vec::new(), typed_by_user: None }
    }

    fn said(text: &str) -> Entry {
        Entry::Assistant { text: text.into(), live: false }
    }

    #[test]
    fn the_verdict_line_decides_and_only_an_exact_ready_to_merge_there_approves() {
        assert_eq!(verdict("Two follow-ups.\n\nVerdict: ready to merge"), Verdict::Ready);
        assert_eq!(verdict("**Verdict: ready to merge.**\n"), Verdict::Ready);
        assert_eq!(verdict("Ready to merge, I thought.\n\nVerdict: needs changes"), Verdict::NotReady, "the verdict line wins");
        assert_eq!(verdict("Verdict: almost ready to merge"), Verdict::NotReady);
        assert_eq!(verdict("Verdict: ready to merge after one fix"), Verdict::NotReady);
    }

    #[test]
    fn without_a_verdict_line_the_first_mention_of_merging_counts() {
        assert_eq!(verdict("Ready to merge. Two follow-ups below."), Verdict::Ready);
        assert_eq!(verdict("**Not ready to merge.** Fix 1–3 first."), Verdict::NotReady);
        assert_eq!(verdict("The branch isn’t ready to merge: three things need fixing."), Verdict::NotReady);
        assert_eq!(verdict("I wouldn't merge this yet, so it's not\nready to merge."), Verdict::NotReady);
        assert_eq!(verdict("Ready to merge. It would not be ready to merge without the test."), Verdict::Ready, "the first mention counts");
        assert_eq!(verdict("Looks fine overall, the knot ready to merge"), Verdict::Ready, "a word ending in “not” isn't a no");
        assert_eq!(verdict("Some findings."), Verdict::Unsaid);
        assert_eq!(verdict("It will be ready to merge once 1 and 2 are fixed."), Verdict::NotReady);
        assert_eq!(verdict("This isn’t quite ready to merge."), Verdict::NotReady);
        assert_eq!(verdict("Verdict: needs changes\n\nIt will be ready to merge after that."), Verdict::NotReady, "a remark after the verdict changes nothing");
    }

    #[test]
    fn rounds_are_read_from_hand_offs_in_the_authors_conversation_with_their_answers_and_snapshots() {
        let conversation = transcript(vec![
            user("Build the feature"),
            said("Done."),
            // As older versions of Vixen worded it.
            user("A reviewer looked at your changes. Address what's worth fixing, and say what you chose not to change and why.\n\nNot ready to merge. 1. Races."),
            said("Looking."),
            said("Fixed the race. Left the label alone."),
            user("A follow-up of the user's"),
            said("Sure."),
            user(&handoff("A follow-up.\n\nVerdict: ready to merge")),
        ]);
        let checkpoints = [Checkpoint { entry: 2, commit: "abc".into(), after: None }];
        assert_eq!(
            rounds(&conversation, &checkpoints),
            [
                Round { review: "Not ready to merge. 1. Races.".into(), answer: Some("Fixed the race. Left the label alone.".into()), snapshot: Some("abc".into()) },
                Round { review: "A follow-up.\n\nVerdict: ready to merge".into(), answer: None, snapshot: None },
            ]
        );
    }

    #[test]
    fn the_first_reviewer_just_reviews_and_later_ones_check_earlier_rounds_and_what_changed_since() {
        assert_eq!(task(&[], Some("now")), "Review the changes on this branch.");

        let earlier = [
            Round { review: "First review".into(), answer: Some("First answer".into()), snapshot: Some("one".into()) },
            Round { review: "Second review".into(), answer: None, snapshot: Some("two".into()) },
        ];
        let asked = task(&earlier, Some("now"));
        assert!(asked.contains("review round 3"), "{asked}");
        assert!(asked.contains("`git diff two now`"), "the diff runs from the last review's snapshot: {asked}");
        assert!(asked.contains("## Review 1\n\nFirst review") && asked.contains("## The author's answer to review 1\n\nFirst answer"));
        assert!(asked.contains("## The author's answer to review 2\n\n(The author didn't answer.)"));
        assert!(!task(&earlier, None).contains("git diff"), "without a snapshot of now there's no diff to point at");
    }

    #[test]
    fn a_new_reviewer_reads_only_the_latest_rounds_each_cut_to_length() {
        let earlier: Vec<Round> = (1..=5).map(|n| Round { review: format!("Review {n} {}", "x".repeat(ROUND_CHARS)), answer: None, snapshot: None }).collect();
        let asked = task(&earlier, None);
        assert!(!asked.contains("## Review 2\n") && asked.contains("## Review 3\n") && asked.contains("## Review 5\n"), "{}", &asked[..400]);
        assert!(asked.contains("x…"), "long reviews are cut");
    }

    #[test]
    fn the_author_fixes_by_rule_and_does_less_when_nothing_blocks() {
        let blocking = handoff("1. A race.\n\nVerdict: needs changes");
        assert!(blocking.starts_with(HANDOFF_START) && blocking.contains("look through the whole branch") && blocking.contains("fails on the old code"), "{blocking}");
        assert!(blocking.ends_with("\n\n1. A race.\n\nVerdict: needs changes"));

        let ready = handoff("Follow-up: a label.\n\nVerdict: ready to merge");
        assert!(ready.contains("found nothing that blocks merging") && ready.contains("list the rest for later"), "{ready}");
        assert!(!ready.contains("whole branch"));
    }
}
