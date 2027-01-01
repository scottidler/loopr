#![allow(clippy::unwrap_used)]

use domain::{
    AmendmentCheck, AuditCheck, AuditFinding, AuditOutcome, CheckKind, FailedAttempt, FailureCause, PlanId,
    ProposedChange, RedCheck, ReviewerCheck, WorkStatus,
};

use super::*;

const TIP: &str = "c9";

fn unfinished(round: u32) -> Audit {
    Audit::new(PlanId::new(), round, None, TIP.to_string())
}

fn found(round: u32, defects: &[&str]) -> Audit {
    let mut audit = unfinished(round);
    audit.outcome = Some(AuditOutcome::Reviewed);
    audit.findings = defects
        .iter()
        .map(|defect| AuditFinding {
            defect: defect.to_string(),
            blocking: true,
            dismissed: None,
            proof: None,
            sentence: None,
            found_by: None,
            ..AuditFinding::default()
        })
        .collect();
    audit
}

fn work(status: WorkStatus, fixes: Option<&Audit>) -> Work {
    let mut work = Work::new(PlanId::new(), "w".to_string());
    work.status = status;
    work.fixes_audit = fixes.map(|a| a.id.clone());
    work
}

fn next(audits: &[Audit], works: &[Work], tip: &str) -> Step {
    next_with(audits, works, tip, &AuditConfig::default())
}

fn next_with(audits: &[Audit], works: &[Work], tip: &str, config: &AuditConfig) -> Step {
    // The commands name the Plan of the audits.
    let mut plan = Plan::new("- build it".to_string());
    if let Some(last) = audits.last() {
        plan.id = last.plan_id.clone();
    }
    step_of(&plan, audits, works, tip, config)
}

fn step_of(plan: &Plan, audits: &[Audit], works: &[Work], tip: &str, config: &AuditConfig) -> Step {
    let mut all = vec![work(WorkStatus::Done, None)];
    all.extend_from_slice(works);
    next_step(plan, audits, &all, tip, config)
}

fn stalls(step: Step) -> String {
    match step {
        Step::Stall(reason) => reason,
        other => panic!("no stall: {other:?}"),
    }
}

fn repair(audit: &Audit, direction: Option<usize>) -> Step {
    Step::Repair {
        audit: audit.clone(),
        direction,
    }
}

/// Its first repair was given up, so the Director is asked on the same audit.
fn after_a_failed_repair(defects: &[&str]) -> (Audit, Work) {
    let audit = found(1, defects);
    let failed = work(WorkStatus::Abandoned, Some(&audit));
    (audit, failed)
}

/// An answer about what is open in `audit` now.
fn answered(audit: &mut Audit, answer: DirectionAnswer) {
    let answer = Direction {
        findings: audit.numbered_open_findings().map(|(number, _)| number).collect(),
        red_checks: audit.red_checks().map(RedCheck::from).collect(),
        cause: "the streams are joined\nbefore the function reads them".to_string(),
        answer,
    };
    audit.directions.push(answer);
}

fn one_more() -> DirectionAnswer {
    DirectionAnswer::Repair {
        guidance: "read them apart".to_string(),
        files: Vec::new(),
    }
}

fn check(kind: CheckKind, command: &str, exit_code: i32) -> AuditCheck {
    AuditCheck {
        kind,
        command: command.to_string(),
        exit_code,
        output: String::new(),
    }
}

fn spent(audit: &mut Audit, micros: u64) {
    audit.reviewer("opus", Default::default()).spent_micros = micros;
}

#[test]
fn it_begins_and_begins_again() {
    assert_eq!(next(&[], &[], TIP), Step::Begin { round: 1 });
    let cut_short = unfinished(1);
    assert_eq!(
        next(std::slice::from_ref(&cut_short), &[], TIP),
        Step::BeginAgain(cut_short)
    );
}

#[test]
fn an_audit_without_an_open_finding_completes_only_its_own_commit() {
    assert_eq!(next(&[found(1, &[])], &[], TIP), Step::Complete);
    assert_eq!(next(&[found(1, &[])], &[], "c10"), Step::Begin { round: 2 });
    assert_eq!(next(&[found(2, &[])], &[], "c10"), Step::Begin { round: 3 });
}

#[test]
fn a_repair_that_is_open_is_built_and_a_branch_that_moved_is_audited() {
    let first = found(1, &["it writes outside"]);
    let audits = [first.clone()];
    let open = work(WorkStatus::Pending, Some(&first));
    assert_eq!(next(&audits, &[open], TIP), Step::Build);
    // Somebody has changed the branch, and can have repaired it. So has a merged repair.
    assert_eq!(next(&audits, &[], "c10"), Step::Begin { round: 2 });
    let merged = work(WorkStatus::Done, Some(&first));
    assert_eq!(next(&audits, &[merged], "c10"), Step::Begin { round: 2 });
    let given_up = work(WorkStatus::Abandoned, Some(&first));
    assert_eq!(next(&audits, &[given_up], "c10"), Step::Begin { round: 2 });
}

/// The answer is about the old commit.
#[test]
fn an_answer_about_a_branch_that_moved_is_not_looked_at() {
    let (mut audit, failed) = after_a_failed_repair(&["it deletes"]);
    for answer in [one_more(), DirectionAnswer::GiveUp] {
        answered(&mut audit, answer);
        let step = next(std::slice::from_ref(&audit), std::slice::from_ref(&failed), "c10");
        assert_eq!(step, Step::Begin { round: 2 });
    }
}

/// Also one that does not fix an audit: the operator can bring a Work back.
#[test]
fn an_open_work_comes_first() {
    let open = work(WorkStatus::Blocked, None);
    assert_eq!(next(&[found(2, &["x"])], &[open], TIP), Step::Build);
}

#[test]
fn a_dismissed_finding_is_not_open() {
    let mut last = found(2, &["it writes outside"]);
    last.findings[0].dismissed = Some("not demanded".to_string());
    assert_eq!(next(&[last.clone()], &[], TIP), Step::Complete);
    assert_eq!(next(&[last], &[], "c10"), Step::Begin { round: 3 });
}

// ---------- Something blocks, and the branch has not moved ----------

/// Before the limits: a higher one would change nothing.
#[test]
fn row_1_a_question_or_the_end_stalls_with_its_words() {
    let question = DirectionAnswer::Design {
        question: "Whose words win?".to_string(),
        changes: Vec::new(),
        proof: String::new(),
    };
    // Nobody can change the text of a Plan from a goal, so it stalls like any other question.
    let with_a_change = DirectionAnswer::Design {
        question: "Whose words win?".to_string(),
        changes: vec![ProposedChange {
            item: 2,
            text: "the words of the remote win".to_string(),
        }],
        proof: "finding 1".to_string(),
    };
    let its_words = "the Director says that the plan is the cause. Why the last repair has failed:\n    \
                     the streams are joined\n    before the function reads them\nIts question to you:\n    Whose words win?\n";
    let more = AuditConfig {
        max_repairs: 9,
        ..AuditConfig::default()
    };
    for (answer, words) in [
        (question, its_words),
        (with_a_change, its_words),
        (
            DirectionAnswer::GiveUp,
            "the Director has given up. Why the last repair has failed:\n    \
             the streams are joined\n    before the function reads them\n",
        ),
    ] {
        let (mut audit, failed) = after_a_failed_repair(&["it deletes"]);
        answered(&mut audit, one_more());
        answered(&mut audit, answer);
        for config in [&AuditConfig::default(), &more] {
            let reason = stalls(next_with(
                std::slice::from_ref(&audit),
                std::slice::from_ref(&failed),
                TIP,
                config,
            ));
            let open = format!(
                "The last audit ({}, round 1) of commit c9 has blocking findings that are still open:\n- [1] it deletes\n",
                audit.id
            );
            assert_eq!(
                reason,
                format!(
                    "{words}{open}`loopr audit dismiss {} <finding> --reason \"...\"` overrules the one with that number\n\
                     After that, or after a repair by hand on the branch of the Plan, \
                     `loopr plan override {} --to active` goes on\n\
                     Or change the plan, and create a new Plan from it",
                    audit.id, audit.plan_id
                )
            );
        }
    }
}

/// Merged or given up. A saved answer waits for a higher limit.
#[test]
fn row_2_without_a_repair_that_is_left_it_stalls() {
    let mut first = found(1, &["it writes outside"]);
    first.head_commit = "c5".to_string();
    let mut last = found(2, &["it still writes outside"]);
    let mut works = vec![
        work(WorkStatus::Done, Some(&first)),
        work(WorkStatus::Superseded, Some(&last)),
        work(WorkStatus::Abandoned, Some(&last)),
    ];
    works[1].direction = Some(0);
    works[2].direction = Some(1);
    (0..3).for_each(|_| answered(&mut last, one_more()));
    let audits = [first, last.clone()];
    let reason = stalls(next(&audits, &works, TIP));
    assert!(
        reason.starts_with("no repair is left: `audit.max-repairs` is 3, and 3 were ordered\nThe last audit ("),
        "{reason}"
    );
    assert!(
        reason.ends_with("\nThe commit before the last repair is c5"),
        "{reason}"
    );
    let limit = |max_repairs| AuditConfig {
        max_repairs,
        ..AuditConfig::default()
    };
    assert_eq!(next_with(&audits, &works, TIP, &limit(4)), repair(&last, Some(2)));

    let none = stalls(next_with(&[found(1, &["x"])], &[], TIP, &limit(0)));
    assert!(none.contains("`audit.max-repairs` is 0"), "{none}");
}

#[test]
fn row_3_without_the_money_for_the_next_audit_it_stalls() {
    let more = AuditConfig {
        max_cost_usd: 11.0,
        ..AuditConfig::default()
    };
    // The first repair, a question, and a repair that is ordered already.
    let first = (found(1, &["it deletes"]), Vec::new());
    let (audit, failed) = after_a_failed_repair(&["it deletes"]);
    let mut directed = audit.clone();
    answered(&mut directed, one_more());
    for (mut audit, works) in [first, (audit, vec![failed.clone()]), (directed, vec![failed])] {
        spent(&mut audit, 7_000_000);
        let step = next(std::slice::from_ref(&audit), &works, TIP);
        assert!(!matches!(step, Step::Stall(_)), "$3 are left: {step:?}");
        spent(&mut audit, 7_100_000);
        let reason = stalls(next(std::slice::from_ref(&audit), &works, TIP));
        assert!(
            reason.contains("have cost $7.10 of `audit.max-cost-usd`, which is $10, and $3 of it"),
            "{reason}"
        );
        let step = next_with(std::slice::from_ref(&audit), &works, TIP, &more);
        assert!(!matches!(step, Step::Stall(_)), "{step:?}");
    }
}

/// The author's or loopr's: the audit has the number of them.
#[test]
fn a_change_to_the_plan_pays_for_a_repair_after_it() {
    let (mut audit, failed) = after_a_failed_repair(&["it deletes"]);
    audit.amendments = 1;
    spent(&mut audit, 12_000_000);
    let now = |audit: &Audit| next(std::slice::from_ref(audit), std::slice::from_ref(&failed), TIP);
    assert_eq!(now(&audit), Step::Ask(audit.clone()));
    spent(&mut audit, 12_100_000);
    let reason = stalls(now(&audit));
    let words = "the audits have cost $12.10 of $15, which is $10 (`audit.max-cost-usd`) and $5 for the applied \
                 change to the plan (`audit.change-cost-usd`), and $3 of it have to be there";
    assert!(reason.contains(words), "{reason}");
}

#[test]
fn row_4_a_repair_of_the_director_is_ordered_once() {
    let (mut audit, failed) = after_a_failed_repair(&["it deletes"]);
    answered(&mut audit, one_more());
    let step = next(std::slice::from_ref(&audit), std::slice::from_ref(&failed), TIP);
    assert_eq!(step, repair(&audit, Some(0)));
    // It was given up too. The answer is used, and does not order it again.
    let mut second = work(WorkStatus::Abandoned, Some(&audit));
    second.direction = Some(0);
    let step = next(std::slice::from_ref(&audit), &[failed, second], TIP);
    assert_eq!(step, Step::Ask(audit));
}

/// Whether it was merged or given up, and in which round.
#[test]
fn row_5_after_a_repair_the_director_is_asked() {
    let (audit, failed) = after_a_failed_repair(&["it deletes"]);
    assert_eq!(next(std::slice::from_ref(&audit), &[failed], TIP), Step::Ask(audit));

    let first = found(1, &["it writes outside"]);
    let merged = work(WorkStatus::Done, Some(&first));
    let last = found(2, &["it deletes"]);
    let audits = [first.clone(), last.clone()];
    assert_eq!(next(&audits, std::slice::from_ref(&merged), TIP), Step::Ask(last));
    // Somebody has set the branch back.
    assert_eq!(next(std::slice::from_ref(&first), &[merged], TIP), Step::Ask(first));
}

/// Repairs by hand between two rounds do not count.
#[test]
fn row_6_the_first_repair_needs_no_question() {
    let first = found(1, &["it writes outside"]);
    assert_eq!(next(std::slice::from_ref(&first), &[], TIP), repair(&first, None));
    let last = found(2, &["it deletes"]);
    assert_eq!(next(&[first, last.clone()], &[], TIP), repair(&last, None));
}

#[test]
fn an_answer_is_void_when_other_findings_are_open() {
    let (mut audit, failed) = after_a_failed_repair(&["it deletes", "it hangs"]);
    answered(&mut audit, DirectionAnswer::GiveUp);
    let now = |audit: &Audit| next(std::slice::from_ref(audit), std::slice::from_ref(&failed), TIP);
    stalls(now(&audit));
    audit.findings[0].dismissed = Some("not demanded".to_string());
    assert_eq!(now(&audit), Step::Ask(audit.clone()));
    audit.findings[1].dismissed = Some("not demanded".to_string());
    assert_eq!(now(&audit), Step::Complete);
}

#[test]
fn an_answer_is_void_when_other_checks_are_red() {
    let (mut audit, failed) = after_a_failed_repair(&["it deletes"]);
    let red = |kind, command: &str| check(kind, command, 2);
    let both = vec![red(CheckKind::Review, "make test"), red(CheckKind::Merge, "make lint")];
    audit.checks = both.clone();
    answered(&mut audit, DirectionAnswer::GiveUp);
    let mut now = |checks: Vec<AuditCheck>| {
        audit.checks = checks;
        match next(std::slice::from_ref(&audit), std::slice::from_ref(&failed), TIP) {
            Step::Stall(_) => "holds",
            Step::Ask(_) => "void",
            other => panic!("{other:?}"),
        }
    };
    let mut in_another_order = both.clone();
    in_another_order.reverse();
    assert_eq!(now(in_another_order), "holds");
    let one_is_green = vec![both[0].clone(), check(CheckKind::Merge, "make lint", 0)];
    assert_eq!(now(one_is_green), "void");
    let another_kind = vec![both[0].clone(), red(CheckKind::Review, "make lint")];
    assert_eq!(now(another_kind), "void");
    let one_more = [both.clone(), vec![red(CheckKind::Merge, "make doc")]].concat();
    assert_eq!(now(one_more), "void");
}

/// The store lists the Works by their last change.
#[test]
fn the_repairs_are_in_the_order_of_their_audits_and_answers() {
    let (first, last) = (found(1, &["x"]), found(2, &["y"]));
    let directed = |audit: &Audit, direction| {
        let mut work = work(WorkStatus::Abandoned, Some(audit));
        work.direction = direction;
        work
    };
    let of_the_plan = work(WorkStatus::Done, None);
    let works = [
        directed(&last, Some(1)),
        directed(&first, None),
        of_the_plan,
        directed(&last, Some(0)),
    ];
    let audits = [first, last];
    let order: Vec<_> = repairs(&audits, &works).iter().map(|w| w.id.clone()).collect();
    assert_eq!(order, [&works[1], &works[3], &works[0]].map(|w| w.id.clone()));
}

/// It blocks like a finding, and there is nothing to overrule.
#[test]
fn a_red_check_gets_a_repair_and_stalls_without_one() {
    let red = |round| {
        let mut audit = found(round, &[]);
        audit.checks = vec![check(CheckKind::Review, "make test", 2)];
        audit
    };
    let first = red(1);
    assert_eq!(next(std::slice::from_ref(&first), &[], TIP), repair(&first, None));
    let none = AuditConfig {
        max_repairs: 0,
        ..AuditConfig::default()
    };
    let reason = stalls(next_with(&[first], &[], TIP, &none));
    let line = "\n- the configured check `make test` ended with exit 2. It cannot be overruled\nAfter a repair by hand";
    assert!(reason.contains(line) && !reason.contains("audit dismiss"), "{reason}");
}

// ---------- The Director has given the plan new words ----------

/// `[1]` is a goal, `[2]` a table of the design, `[3]` a task and `[4]` a criterion.
const DOC: &str = "# Planning Doc: A shop\n\n## Goals\n\n- It sells\n\n## Design\n\n| a |\n|---|\n| b |\n\n\
                   ## Implementation Plan\n\n### Phase 1: Build it\n- Write `it.txt`\n\
                   - **Success criteria:**\n  - `cat it.txt` prints it\n";

const TABLE: (usize, &str) = (2, "| a |\n|---|\n| c |");

/// A Plan from `DOC` whose last audit blocks after a failed repair, and the Director has
/// answered with these changes.
struct Changed {
    plan: Plan,
    audit: Audit,
    failed: Work,
    config: AuditConfig,
}

impl Changed {
    fn by_the_director(changes: &[(usize, &str)]) -> Self {
        let (mut audit, failed) = after_a_failed_repair(&["it deletes"]);
        answered(&mut audit, design(changes));
        let mut plan = Plan::new(DOC.to_string());
        plan.id = audit.plan_id.clone();
        plan.doc = Some(decomposer::read_doc(DOC, "shop").unwrap().source("shop"));
        let config = AuditConfig {
            max_amendments: Some(1),
            ..AuditConfig::default()
        };
        Self {
            plan,
            audit,
            failed,
            config,
        }
    }

    fn next(&self) -> Step {
        let works = std::slice::from_ref(&self.failed);
        step_of(&self.plan, std::slice::from_ref(&self.audit), works, TIP, &self.config)
    }

    fn amendment(&self) -> (Amendment, bool) {
        match self.next() {
            Step::Amend { amendment, waits, .. } => (amendment, waits),
            other => panic!("{other:?}"),
        }
    }

    /// Save it as the daemon does, after these answers.
    fn save(&mut self, checks: &[AmendmentCheck]) {
        let (mut amendment, _) = self.amendment();
        amendment.checks = checks.iter().map(said).collect();
        self.plan.amendments = vec![amendment];
    }
}

fn design(changes: &[(usize, &str)]) -> DirectionAnswer {
    let changes = changes.iter().map(|(item, text)| ProposedChange {
        item: *item,
        text: text.to_string(),
    });
    DirectionAnswer::Design {
        question: "May it?".to_string(),
        changes: changes.collect(),
        proof: "finding 1".to_string(),
    }
}

fn said(check: &AmendmentCheck) -> ReviewerCheck {
    ReviewerCheck {
        model: "sonnet".to_string(),
        check: check.clone(),
    }
}

fn applied(plan: &mut Plan, mut amendment: Amendment, by: AppliedBy) {
    amendment.applied_at = Some(1);
    amendment.applied_by = Some(by);
    plan.amendments.push(amendment);
}

/// The Director is asked three times for a change that the plan takes, so this is only for one
/// that an older daemon has saved.
#[test]
fn change_row_1_one_that_the_plan_cannot_take_stalls_with_the_fault() {
    let changed = Changed::by_the_director(&[(2, "no table")]);
    let reason = stalls(changed.next());
    let words = "Its question to you:\n    May it?\nIt gives the plan new words:\n[2] would be:\n    no table\nIts proof:\n    \
                 finding 1\nThe plan cannot take this change:\n    [2] would stand in another place, or be something \
                 else, such as a table\nThe last audit (";
    assert!(reason.contains(words), "{reason}");

    // Also when it is saved already: nobody is paid to check what cannot be applied.
    let mut saved = Changed::by_the_director(&[TABLE]);
    saved.save(&[]);
    saved.audit.directions[0].answer = design(&[(2, "no table")]);
    assert!(stalls(saved.next()).contains("The plan cannot take this change:"));
}

#[test]
fn change_row_2_one_of_a_protected_item_is_saved_and_waits() {
    let mut changed = Changed::by_the_director(&[TABLE, (1, "It sells a little")]);
    let (amendment, waits) = changed.amendment();
    assert!(waits, "nobody is asked");
    assert_eq!((amendment.items(), &amendment.protected[..]), (vec![1, 2], &[1][..]));
    assert_eq!(amendment.changes[0].was, "It sells");
    assert_eq!((amendment.tip.as_deref(), amendment.after), (Some(TIP), 0));
    assert!(amendment.is_from(&changed.audit.id, 0) && amendment.applied_at.is_none());

    changed.save(&[]);
    let reason = stalls(changed.next());
    let id = &changed.plan.id;
    let words = format!(
        "\n[1] was:\n    It sells\n[1] would be:\n    It sells a little\n[2] was:\n    | a |\n    |---|\n    | b |\n\
         [2] would be:\n    | a |\n    |---|\n    | c |\nIts proof:\n    finding 1\nThis is change 1, and it waits for you: \
         only you can change [1], because the plan promises or records something there.\n\
         `loopr plan amend {id} --accept 1` applies it, and after that `loopr plan override {id} --to active` goes on. \
         No repair of loopr removes a test. When one holds the code to the old words, remove it on the branch of the \
         Plan yourself\n\
         The last audit ("
    );
    assert!(reason.contains(&words), "{reason}");
    assert!(
        reason.contains(&format!("`loopr plan amend {id} --doc <path> --reason")),
        "{reason}"
    );
}

#[test]
fn change_row_3_without_a_change_that_is_left_it_waits() {
    let mut changed = Changed::by_the_director(&[TABLE]);
    let (mut before, waits) = changed.amendment();
    assert!(!waits);
    changed.config.max_amendments = Some(0);
    assert!(changed.amendment().1);
    changed.config.max_amendments = None;
    assert!(changed.amendment().1, "the daemon always names a number");

    // The author's do not count.
    changed.config.max_amendments = Some(1);
    before.audit = None;
    changed.audit.amendments = 1;
    applied(&mut changed.plan, before, AppliedBy::Author);
    assert!(!changed.amendment().1);
    changed.plan.amendments[0].applied_by = Some(AppliedBy::Loopr);
    let (amendment, waits) = changed.amendment();
    assert!(waits && amendment.after == 1);

    changed.plan.amendments.push(amendment);
    let reason = stalls(changed.next());
    assert!(
        reason.contains("waits for you: `audit.max-amendments` allows loopr no other"),
        "{reason}"
    );
    // A higher limit uses the change that is there.
    changed.config.max_amendments = Some(2);
    assert!(!changed.amendment().1);
}

#[test]
fn change_row_4_an_objection_stays_and_a_missing_answer_is_asked_for_again() {
    let objects = AmendmentCheck::Changes {
        items: vec![1],
        why: "[1] it sells\nless".to_string(),
    };
    let silent = AmendmentCheck::NoAnswer {
        why: "no key".to_string(),
    };
    let unpaid = AmendmentCheck::NotAsked {
        why: "no money".to_string(),
    };
    let mut changed = Changed::by_the_director(&[TABLE]);
    changed.save(&[objects.clone(), unpaid.clone()]);
    let reason = stalls(changed.next());
    let words = "This is change 1, and it waits for you: a reviewer says that the plan does not keep its promises with it.\n\
                 - sonnet: the plan does not keep [1]: [1] it sells\\nless\n- sonnet: not asked: no money\n`loopr plan amend";
    assert!(reason.contains(words), "{reason}");
    for checks in [vec![silent.clone()], vec![unpaid], vec![AmendmentCheck::Keeps, silent]] {
        changed.plan.amendments.clear();
        changed.save(&checks);
        let (amendment, waits) = changed.amendment();
        assert!(!waits && amendment == changed.plan.amendments[0], "{amendment:?}");
    }
}

#[test]
fn change_row_5_one_that_nobody_has_to_decide_about_is_checked() {
    let changed = Changed::by_the_director(&[TABLE, (3, "Write `it.txt` twice")]);
    let (amendment, waits) = changed.amendment();
    assert!(!waits && amendment.protected.is_empty() && amendment.checks.is_empty());
    // Neither the repairs nor their money matter to it.
    let mut without = Changed::by_the_director(&[TABLE]);
    without.config.max_repairs = 1;
    assert!(!without.amendment().1);
}

/// Before the limits of a repair, and as before.
#[test]
fn an_answer_without_a_change_is_a_question_also_for_a_doc() {
    let reason = stalls(Changed::by_the_director(&[]).next());
    assert!(
        reason.contains("Its question to you:\n    May it?\nThe last audit ("),
        "{reason}"
    );
    assert!(!reason.contains("--accept"), "{reason}");
}

/// A change by loopr or by the author, and nobody has looked at the branch since.
#[test]
fn after_a_change_of_the_plan_comes_another_round_before_anything_else() {
    for by in [AppliedBy::Loopr, AppliedBy::Author] {
        let mut changed = Changed::by_the_director(&[TABLE]);
        let (amendment, _) = changed.amendment();
        applied(&mut changed.plan, amendment, by);
        assert_eq!(changed.next(), Step::Begin { round: 2 });
        // The last finding is dismissed, so the audit of the old words allows completion.
        changed.audit.findings[0].dismissed = Some("no".to_string());
        assert!(changed.audit.allows_completion_at(TIP));
        assert_eq!(changed.next(), Step::Begin { round: 2 });
        // Also when the last round has looked at nothing.
        changed.audit.outcome = Some(AuditOutcome::Skipped);
        assert_eq!(changed.next(), Step::Begin { round: 2 });
        changed.audit.amendments = 1;
        assert_eq!(
            changed.next(),
            Step::Begin { round: 2 },
            "it was there and was not looked at"
        );
        changed.audit.outcome = Some(AuditOutcome::Reviewed);
        assert_eq!(changed.next(), Step::Complete);
    }
    // One that only waits changes no word.
    let mut changed = Changed::by_the_director(&[(1, "It sells a little")]);
    changed.save(&[]);
    changed.audit.findings[0].dismissed = Some("no".to_string());
    assert_eq!(changed.next(), Step::Complete);
}

/// Without the audit, a round that looks at nothing would let the new words through.
#[test]
fn a_change_that_nobody_has_seen_stalls_when_the_audit_is_switched_off() {
    let mut changed = Changed::by_the_director(&[TABLE]);
    let (amendment, _) = changed.amendment();
    applied(&mut changed.plan, amendment, AppliedBy::Author);
    changed.config.enabled = false;
    // What the audit has found is not taken back, so the next round looks at the branch.
    assert_eq!(changed.next(), Step::Begin { round: 2 });

    changed.audit.findings[0].dismissed = Some("no".to_string());
    let words = format!(
        "[2] got new words, and nobody has compared them with the branch. `audit.enabled` is false, so nobody would, and \
         a Plan does not complete without that look. Set `audit.enabled: true` and restart the daemon. Then `loopr plan \
         override {} --to active` goes on with another round of the audit",
        changed.plan.id
    );
    assert_eq!(stalls(changed.next()), words);
    // Also for a round that an earlier daemon has skipped after the change, and for one that it
    // has begun.
    changed.audit.amendments = 1;
    changed.audit.outcome = Some(AuditOutcome::Skipped);
    assert_eq!(stalls(changed.next()), words);
    changed.audit.outcome = None;
    changed.audit.findings.clear();
    assert_eq!(stalls(changed.next()), words);
    changed.config.enabled = true;
    assert!(matches!(changed.next(), Step::BeginAgain(_)));

    // A reviewed round has seen it, and then the switch is the user's as before.
    changed.config.enabled = false;
    changed.audit.outcome = Some(AuditOutcome::Reviewed);
    assert_eq!(changed.next(), Step::Complete);
}

#[test]
fn the_stall_names_a_test_that_can_hold_the_code_to_the_old_words() {
    let mut changed = Changed::by_the_director(&[TABLE]);
    let (amendment, _) = changed.amendment();
    applied(&mut changed.plan, amendment, AppliedBy::Loopr);
    let attempt = |reason: &str| FailedAttempt {
        attempt: 1,
        bundle_id: None,
        implementer_run: None,
        cause: FailureCause::ChangesRequested,
        reason: reason.to_string(),
        changed_files: Default::default(),
        guidance: None,
    };
    let gone =
        "error: This test was there before and is gone: tests/old.rs: it_is_b. A Work that repairs a finding ...";
    changed.failed.failed_attempts = vec![attempt(gone), attempt(gone), attempt("it asked for help")];
    changed.audit.directions.clear();
    answered(&mut changed.audit, DirectionAnswer::GiveUp);

    let shown = "because no repair may remove a test:\n- tests/old.rs: it_is_b\nThey can hold the code to words that the \
                 plan does not have any more:\n[2] was:\n    | a |\n    |---|\n    | b |\n[2] is now:\n    | a |\n    |---|\n    \
                 | c |\nWhen they do, remove them on the branch of the Plan yourself\nThe last audit (";
    // It repairs the round after the change.
    changed.audit.amendments = 1;
    let reason = stalls(changed.next());
    assert!(reason.contains(shown), "{reason}");
    assert!(
        !reason.contains("No repair of loopr removes a test"),
        "once is enough: {reason}"
    );
    // A test that the repair of an older round removed says nothing about the change.
    changed.plan.amendments.clear();
    changed.audit.amendments = 0;
    assert!(!stalls(changed.next()).contains("removed these tests"));
}

/// Of an earlier round, closed, and the open one that the list below has anyway.
#[test]
fn the_stall_has_the_text_of_each_finding_that_the_answer_names() {
    let mut first = found(1, &["it writes outside", "it hangs"]);
    first.head_commit = "c5".to_string();
    let merged = work(WorkStatus::Done, Some(&first));
    let mut last = found(2, &["it deletes", "it prints\ntwice"]);
    last.plan_id = first.plan_id.clone();
    last.findings[1].blocking = false;
    answered(&mut last, design(&[]));
    last.directions[0].cause = "finding 1 comes back, like finding 2 of audit 1".to_string();
    let DirectionAnswer::Design { question, .. } = &mut last.directions[0].answer else {
        panic!("a question")
    };
    *question = "May finding 2, or finding 9 of audit 1, stay?".to_string();
    let audits = [first, last];
    let reason = stalls(next(&audits, std::slice::from_ref(&merged), TIP));
    let words = "stay?\nFindings that it names and that are not in the list of the open ones:\n\
                 - finding 2 of audit 1: it hangs\n- finding 2 of audit 2: it prints\\ntwice\nThe last audit (";
    assert!(reason.contains(words), "{reason}");
    assert_eq!(reason.matches("it deletes").count(), 1, "{reason}");
}

#[test]
fn the_stall_of_a_round_after_a_change_says_that_the_plan_was_changed() {
    let mut changed = Changed::by_the_director(&[TABLE]);
    let (amendment, _) = changed.amendment();
    applied(&mut changed.plan, amendment, AppliedBy::Loopr);
    changed.audit.round = 2;
    changed.audit.amendments = 1;
    changed.audit.directions.clear();
    spent(&mut changed.audit, 14_000_000);
    let reason = stalls(changed.next());
    let words = format!(
        "a revival goes on\nThe plan was changed before round 2: [2], in the words of the Director. `loopr show {}` has the \
         old and the new ones. No repair of loopr removes a test. When one holds the code to the old words, remove it on \
         the branch of the Plan yourself\nThe last audit (",
        changed.plan.id
    );
    assert!(reason.contains(&words), "{reason}");
    let own = format!(
        "`loopr plan amend {} --doc <path> --after 1 --reason \"...\"`",
        changed.plan.id
    );
    assert!(reason.contains(&own), "{reason}");
    changed.plan.amendments[0].by = AmendedBy::Author;
    assert!(stalls(changed.next()).contains("[2], in your words."));
    // One that only waits changes nothing.
    changed.plan.amendments[0].applied_at = None;
    assert!(!stalls(changed.next()).contains("was changed"));
}

/// As in the live test: loopr had applied one change, and the next one waited for the author.
#[test]
fn a_stall_with_a_second_change_says_once_that_no_repair_removes_a_test() {
    let mut changed = Changed::by_the_director(&[(1, "It sells a little")]);
    let (mut first, _) = changed.amendment();
    first.audit = None;
    applied(&mut changed.plan, first, AppliedBy::Loopr);
    changed.audit.round = 2;
    changed.audit.amendments = 1;
    let (second, _) = changed.amendment();
    changed.plan.amendments.push(second);
    let reason = stalls(changed.next());
    assert!(
        reason.contains("This is change 2, and it waits for you")
            && reason.contains("--accept 2`")
            && reason.contains("was changed before round 2"),
        "{reason}"
    );
    assert_eq!(
        reason.matches("No repair of loopr removes a test").count(),
        1,
        "{reason}"
    );
}
