//! The findings that the Director names in its answer, so that the stall can have their text.

use std::collections::BTreeSet;

use context::one_line;
use domain::{Audit, AuditFinding, Direction, DirectionAnswer};

/// The text of each finding that `direction` names and that the stall does not list as open
/// in the last of `audits`, one line each. Empty when there is none.
pub(super) fn named_findings(direction: &Direction, audits: &[Audit]) -> String {
    let Some(last) = audits.last() else {
        return String::new();
    };
    let mut all = named_in(&direction.cause, last.round);
    if let DirectionAnswer::Design { question, proof, .. } = &direction.answer {
        all.extend(named_in(question, last.round));
        all.extend(named_in(proof, last.round));
    }
    let is_listed = |round: u32, number: usize| {
        let mut open = last.numbered_open_findings();
        round == last.round && open.any(|(known, _)| known == number)
    };
    let text = |(round, number): &(u32, usize)| -> Option<String> {
        let audit = audits.iter().find(|a| a.round == *round)?;
        let finding: &AuditFinding = audit.findings.get(number.checked_sub(1)?)?;
        Some(format!(
            "\n- finding {number} of audit {round}: {}",
            one_line(&finding.defect)
        ))
    };
    all.retain(|(round, number)| !is_listed(*round, *number));
    let lines: String = all.iter().filter_map(text).collect();
    if lines.is_empty() {
        return lines;
    }
    format!("\nFindings that it names and that are not in the list of the open ones:{lines}")
}

/// The rounds and the numbers in words such as "findings 4 and 6 of audit 2". Without a round,
/// they are those of `last`: the prompt of the Director calls every finding by both.
fn named_in(text: &str, last: u32) -> BTreeSet<(u32, usize)> {
    let tokens = tokens(text);
    let mut all = BTreeSet::new();
    for (at, token) in tokens.iter().enumerate() {
        if !["finding", "findings"]
            .iter()
            .any(|word| token.eq_ignore_ascii_case(word))
        {
            continue;
        }
        let (numbers, rest) = numbers(&tokens[at + 1..]);
        let round = round_behind(rest)
            .or_else(|| round_before(&tokens[..at]))
            .unwrap_or(last);
        all.extend(numbers.into_iter().map(|number| (round, number)));
    }
    all
}

/// Words, numbers, and every other character by itself.
fn tokens(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        let end = match first.is_alphanumeric() {
            true => rest.find(|c: char| !c.is_alphanumeric()).unwrap_or(rest.len()),
            false => first.len_utf8(),
        };
        tokens.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    tokens
}

/// The numbers of a list that `tokens` begins with, and what follows it: "1, 2 and 4", "[3]",
/// "1 to 3".
fn numbers<'a, 'b>(tokens: &'a [&'b str]) -> (Vec<usize>, &'a [&'b str]) {
    let mut all: Vec<usize> = Vec::new();
    let (mut end, mut is_range) = (0, false);
    for (at, token) in tokens.iter().enumerate() {
        match *token {
            "," | "and" | "or" | "&" | "#" | "[" | "]" | "`" => {}
            "to" | "-" | "\u{2013}" => is_range = true,
            number => {
                let Ok(number) = number.parse::<usize>() else { break };
                match all.last() {
                    // No audit has as many, so a longer one is no range of findings.
                    Some(&from) if is_range && from < number && number - from < 100 => {
                        all.extend(from + 1..=number);
                    }
                    _ => all.push(number),
                }
                (end, is_range) = (at + 1, false);
            }
        }
    }
    let closes = tokens[end..]
        .iter()
        .take_while(|token| ["]", "`"].contains(token))
        .count();
    (all, &tokens[end + closes..])
}

/// "of audit 2", "in round 2", "(audit 2)".
fn round_behind(tokens: &[&str]) -> Option<u32> {
    let skipped = tokens
        .iter()
        .take_while(|t| ["of", "in", "from", "the", "("].contains(t))
        .count();
    match &tokens[skipped..] {
        [word, number, ..] if is_audit(word) => number.parse().ok(),
        _ => None,
    }
}

/// "audit 2, ", "audit 2's ", "audit 2: ".
fn round_before(tokens: &[&str]) -> Option<u32> {
    let skipped = tokens
        .iter()
        .rev()
        .take_while(|t| [",", ":", "'", "s"].contains(t))
        .count();
    match &tokens[..tokens.len() - skipped] {
        [.., word, number] if is_audit(word) => number.parse().ok(),
        _ => None,
    }
}

fn is_audit(word: &str) -> bool {
    word.eq_ignore_ascii_case("audit") || word.eq_ignore_ascii_case("round")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finding_is_found_in_the_ways_that_the_director_names_one() {
        let named = |text: &str| named_in(text, 3).into_iter().collect::<Vec<_>>();
        for (text, all) in [
            (
                "Finding 8, and finding 1 of audit 1 whose script may fail again",
                vec![(1, 1), (3, 8)],
            ),
            (
                "a harmless warning (findings 4 and 6 of audit 2).",
                vec![(2, 4), (2, 6)],
            ),
            ("findings 1, 2 and 4 of round 2", vec![(2, 1), (2, 2), (2, 4)]),
            ("findings 2 to 4 (audit 1)", vec![(1, 2), (1, 3), (1, 4)]),
            ("finding [7] in the audit 2", vec![(2, 7)]),
            ("audit 2's finding 5, and in audit 1, finding 2", vec![(1, 2), (2, 5)]),
            ("the finding 3\nof audit 2", vec![(2, 3)]),
            ("both findings of audit 2 about item [13]", vec![]),
            ("finding out what 7 of audit 2 means", vec![]),
            ("finding 99999999999999999999999 of audit 2", vec![]),
        ] {
            assert_eq!(named(text), all, "{text}");
        }
    }
}
