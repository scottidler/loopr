//! Judges whether the second attempts with the Director's guidance are worse
//! than those without. `tests/live_implementer_guidance.rs` is the only user. It
//! is not in `tests/`, because the check that a test can fail breaks no file
//! there.

/// How a second attempt and its review ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Accepted,
    /// The review sent it back, or there was no Bundle to review.
    NotAccepted(String),
    /// It broke off for a reason that says nothing about the attempt.
    Missing(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Try {
    pub outcome: Outcome,
    /// The attempt and its review, in millionths of a dollar. Not the order of
    /// the Director, which every retry needs.
    pub cost: u64,
}

/// The tries of one group.
#[derive(Default)]
pub struct Group(pub Vec<Try>);

impl Group {
    pub fn accepts(&self) -> usize {
        self.0.iter().filter(|t| t.outcome == Outcome::Accepted).count()
    }

    pub fn cost(&self) -> u64 {
        self.0.iter().map(|t| t.cost).sum()
    }

    pub fn in_short(&self) -> String {
        format!(
            "{} of {} accepted for ${:.4}",
            self.accepts(),
            self.0.len(),
            self.cost() as f64 / 1e6
        )
    }
}

/// Operator step 4 of `docs/plan/2026-12-26-plan-to-trusted-branch.md`: "three
/// tries with guidance, three without. 'Worse' is fewer accepts, or the same
/// number at more than 1.5 times the cost." Both groups are taken over all the
/// Works. Written down before the first paid run: do not change it to fit a
/// result.
pub fn is_worse(with: &Group, without: &Group) -> bool {
    match with.accepts().cmp(&without.accepts()) {
        std::cmp::Ordering::Less => true,
        std::cmp::Ordering::Greater => false,
        std::cmp::Ordering::Equal => with.cost() * 2 > without.cost() * 3,
    }
}

fn numbers(with: &Group, without: &Group) -> String {
    format!("with guidance {}, without {}", with.in_short(), without.in_short())
}

/// `Err` when a try is missing or broke off.
fn complete(with: &Group, without: &Group, tries: usize) -> Result<(), String> {
    let mut open = Vec::new();
    for (name, group) in [("with guidance", with), ("without", without)] {
        for attempt in &group.0 {
            if let Outcome::Missing(why) = &attempt.outcome {
                open.push(format!("{name}: {why}"));
            }
        }
        if group.0.len() != tries {
            open.push(format!("{name}: {} of {tries} tries were made", group.0.len()));
        }
    }
    if !open.is_empty() {
        let numbers = numbers(with, without);
        return Err(format!("ERROR, not a result\n{}\nso far: {numbers}", open.join("\n")));
    }
    Ok(())
}

/// `tries` is how many each group has to have.
pub fn verdict(with: &Group, without: &Group, tries: usize) -> Result<String, String> {
    complete(with, without, tries)?;
    let numbers = numbers(with, without);
    if is_worse(with, without) {
        Err(format!("FAIL, the group with guidance is worse: {numbers}"))
    } else {
        Ok(format!("PASS, the group with guidance is not worse: {numbers}"))
    }
}

/// For a run over only one of the Works. It is no verdict, because the step
/// compares the groups over all of them.
pub fn part(with: &Group, without: &Group, tries: usize) -> Result<String, String> {
    complete(with, without, tries)?;
    let numbers = numbers(with, without);
    Ok(format!(
        "PART of a result, add the other Work before you compare: {numbers}"
    ))
}
