//! Where an operator step belongs: before the first phase, after the last one, or
//! in between, where the build would run past it.

use crate::items::PlanItem;
use crate::owners::one_line;

use super::heading::{Mark, mark_of, split_id};
use super::{DocPhase, Place, Refusal, Section};

/// How much of a step's text is its title when it has no heading.
const TITLE_MAX_CHARS: usize = 80;

/// An operator step before its place is known.
pub(super) struct Draft {
    pub title: String,
    pub line: usize,
    pub items: Vec<usize>,
    id: Option<String>,
    /// The words that can say where it belongs.
    words: String,
    /// How many phases stand before it in the doc.
    phases_before: usize,
}

impl Draft {
    pub fn of_section(section: &Section, id: Option<String>, phases_before: usize, own: &[&PlanItem]) -> Self {
        Self {
            title: section.heading.clone(),
            line: section.line,
            items: own.iter().map(|i| i.number).collect(),
            id,
            words: section.heading.clone(),
            phases_before,
        }
    }

    /// An item below the heading of the steps, with what stands under it. When it does not
    /// say when it is due, that heading can. `step` is never empty.
    pub fn of_items(step: Vec<&PlanItem>, section: &Section, phases_before: usize) -> Self {
        let lead_ins = step[0].context.join(" ; ");
        let mut draft = Self::inside_a_phase(step, phases_before);
        draft.words = format!("{lead_ins} ; {}", draft.words);
        if !says_when(&draft.words) {
            draft.words = section.heading.clone();
        }
        draft
    }

    /// A bullet such as "Operator step: restart the daemon". `step` is never empty.
    pub fn inside_a_phase(step: Vec<&PlanItem>, phases_before: usize) -> Self {
        let id = match mark_of(&step[0].text) {
            Some(Mark::Step(id)) => id,
            _ => None,
        };
        let words = one_line(&step[0].text.replace("**", ""));
        Self {
            title: words.chars().take(TITLE_MAX_CHARS).collect(),
            line: *step[0].lines.start(),
            items: step.iter().map(|i| i.number).collect(),
            id,
            words,
            phases_before,
        }
    }
}

/// A phase that "after Phase 3" can mean. One for a person is none to build.
pub(super) struct Milestone {
    id: String,
    /// How many phases are built when it begins, and when it ends.
    before: usize,
    after: usize,
}

impl Milestone {
    pub fn phase(id: &str, before: usize) -> Self {
        Self {
            id: id.to_string(),
            before,
            after: before + 1,
        }
    }

    pub fn step(id: &str, before: usize) -> Self {
        Self {
            id: id.to_string(),
            before,
            after: before,
        }
    }
}

pub(super) fn place_of(
    draft: &Draft,
    drafts: &[Draft],
    milestones: &[Milestone],
    phases: &[DocPhase],
) -> Result<Place, Refusal> {
    let at = phases_before(draft, drafts, milestones, &mut Vec::new()).map_err(|place| Refusal::UnknownPlace {
        step: draft.title.clone(),
        place,
    })?;
    if at == 0 {
        return Ok(Place::BeforeTheFirstPhase);
    }
    match phases.get(at) {
        None => Ok(Place::AfterTheLastPhase),
        Some(next) => Err(Refusal::StepBetweenPhases {
            step: draft.title.clone(),
            before: phases[at - 1].heading.clone(),
            after: next.heading.clone(),
        }),
    }
}

/// How many phases are built when the step is due. What its words say counts more
/// than where it stands. The error is a place that the doc does not have.
fn phases_before(
    draft: &Draft,
    drafts: &[Draft],
    milestones: &[Milestone],
    seen: &mut Vec<usize>,
) -> Result<usize, String> {
    // Two steps that wait for each other have no place.
    if seen.contains(&draft.line) {
        return Err(draft.title.clone());
    }
    seen.push(draft.line);
    let (mut after, mut before) = (None, None);
    for due in due_words(&draft.words) {
        let mut found = Vec::new();
        if due.is_phase {
            let meant = milestones.iter().filter(|m| m.id.eq_ignore_ascii_case(&due.id));
            found.extend(meant.map(|m| if due.is_after { m.after } else { m.before }));
        } else {
            let is_meant = |d: &&Draft| d.id.as_ref().is_some_and(|id| id.eq_ignore_ascii_case(&due.id));
            for other in drafts.iter().filter(is_meant) {
                found.push(phases_before(other, drafts, milestones, seen)?);
            }
        }
        // With two phases of that number, the one that leaves a phase behind the
        // step decides.
        if due.is_after {
            let first = found.into_iter().min().ok_or(due.place)?;
            after = after.max(Some(first));
        } else {
            let last = found.into_iter().max().ok_or(due.place)?;
            before = Some(before.map_or(last, |b: usize| b.min(last)));
        }
    }
    seen.pop();
    if let (Some(after), Some(before)) = (after, before)
        && after > before
    {
        return Err(draft.words.clone());
    }
    Ok(after.or(before).unwrap_or(draft.phases_before))
}

/// One "after Phase 3" or "before step 2".
struct Due {
    is_after: bool,
    is_phase: bool,
    id: String,
    place: String,
}

/// Whether `text` says "after Phase 3" or the like.
pub(super) fn says_when(text: &str) -> bool {
    !due_words(text).is_empty()
}

fn due_words(text: &str) -> Vec<Due> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let clean = |word: &str| word.trim_matches(|c: char| !c.is_alphanumeric()).to_string();
    let mut dues = Vec::new();
    let mut side = None;
    let mut kind = None;
    for word in words {
        let bare = clean(word);
        match bare.to_lowercase().as_str() {
            "after" => (side, kind) = (Some(true), None),
            "before" => (side, kind) = (Some(false), None),
            "phase" | "phases" => kind = Some(true),
            "step" | "steps" => kind = Some(false),
            "and" | "operator" | "or" | "the" | "to" => {}
            _ => match (side, kind, split_id(&bare)) {
                (Some(is_after), Some(is_phase), Some((id, ""))) => dues.push(Due {
                    is_after,
                    is_phase,
                    id: id.to_string(),
                    place: format!("{} {id}", if is_phase { "Phase" } else { "step" }),
                }),
                _ => (side, kind) = (None, None),
            },
        }
        if word.ends_with([')', ':', ';', '.']) {
            (side, kind) = (None, None);
        }
    }
    dues
}

/// "Phase 7: Cutover (operator step)", "Phase 0: Prove it (dotfiles, operator-run)".
pub(super) fn is_marked_for_a_person(heading: &str) -> bool {
    let inner = heading.split('(').skip(1).filter_map(|rest| rest.split(')').next());
    inner.flat_map(|text| text.split([',', ';'])).any(names_a_person)
}

/// "n/a (operator)", "operator". Not "sonnet + operator", which has a part for loopr.
pub(super) fn model_is_a_person(model: &str) -> bool {
    names_a_person(model) || is_marked_for_a_person(model)
}

fn names_a_person(text: &str) -> bool {
    let text = text.trim().to_lowercase();
    let Some(rest) = text.strip_prefix("operator") else {
        return false;
    };
    matches!(
        rest.trim_start_matches([' ', '-']),
        "" | "action" | "driven" | "only" | "run" | "run spike" | "spike" | "step" | "steps"
    )
}
