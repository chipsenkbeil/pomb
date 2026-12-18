use std::time::{Duration, Instant};

use super::{AiJobs, CARD_COOLDOWN, HOUR, Phase, REVIEWS_PER_HOUR, Turned};

const SHORT: Duration = Duration::from_millis(1);

fn finish_at(jobs: &AiJobs, card: &str, now: Instant) {
    let mut slot = jobs
        .start_at("account", card, now)
        .expect("a review under the limits");
    slot.begin();
    slot.close(now);
}

#[test]
fn start_should_name_the_phase_of_the_live_review() {
    let jobs = AiJobs::new();
    let slot = jobs.start("account", "card").expect("a first review");
    assert_eq!(
        jobs.start("account", "other").err(),
        Some(Turned::Running {
            card: "card".to_string(),
            phase: Phase::WaitingForGpu,
        })
    );

    slot.enter(Phase::Generating);
    assert_eq!(
        jobs.start("account", "other").err(),
        Some(Turned::Running {
            card: "card".to_string(),
            phase: Phase::Generating,
        })
    );
}

#[test]
fn phase_of_should_follow_the_live_review_of_that_card_only() {
    let jobs = AiJobs::new();
    assert_eq!(jobs.phase_of("card"), None);

    let slot = jobs.start("account", "card").expect("a first review");
    assert_eq!(jobs.phase_of("card"), Some(Phase::WaitingForGpu));
    assert_eq!(jobs.phase_of("other"), None);

    slot.enter(Phase::Generating);
    assert_eq!(jobs.phase_of("card"), Some(Phase::Generating));

    drop(slot);
    assert_eq!(jobs.phase_of("card"), None);
}

#[test]
fn chat_live_should_hold_for_a_marked_job_of_that_card_only() {
    let jobs = AiJobs::new();
    let slot = jobs.start("account", "card").expect("a first job");
    assert!(!jobs.chat_live("card"));

    slot.mark_chat();
    assert!(jobs.chat_live("card"));
    assert!(!jobs.chat_live("other"));

    drop(slot);
    assert!(!jobs.chat_live("card"));
    let next = jobs.start("account", "second").expect("a review");
    assert!(!jobs.chat_live("second"));
    drop(next);
}

#[test]
fn start_should_accept_a_card_at_exactly_the_end_of_its_cooldown() {
    let jobs = AiJobs::new();
    let ended = Instant::now();
    finish_at(&jobs, "card", ended);

    assert_eq!(
        jobs.start_at("account", "card", ended + CARD_COOLDOWN - SHORT)
            .err(),
        Some(Turned::Cooldown)
    );
    assert!(
        jobs.start_at("account", "card", ended + CARD_COOLDOWN)
            .is_ok()
    );
}

#[test]
fn start_should_accept_an_account_at_exactly_an_hour_after_its_earliest_start() {
    let jobs = AiJobs::new();
    let earliest = Instant::now();
    for number in 0..REVIEWS_PER_HOUR {
        finish_at(&jobs, &format!("card-{number}"), earliest);
    }

    assert_eq!(
        jobs.start_at("account", "other", earliest + HOUR - SHORT)
            .err(),
        Some(Turned::Hourly)
    );
    assert!(jobs.start_at("account", "other", earliest + HOUR).is_ok());
}

#[test]
fn start_should_count_no_cooldown_or_hourly_start_for_a_slot_dropped_before_it_began() {
    let jobs = AiJobs::new();
    for _ in 0..=REVIEWS_PER_HOUR {
        drop(
            jobs.start("account", "card")
                .expect("a review that is dropped before it begins"),
        );
    }
    assert!(jobs.start("account", "card").is_ok());
}
