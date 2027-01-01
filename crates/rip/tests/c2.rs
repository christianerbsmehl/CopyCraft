//! C2 reports of every quality (CC-028).

mod common;

use common::{Bench, Oracle, Run};
use copycraft_core::{Confidence, RipParams};
use copycraft_drive::C2Trust;
use copycraft_rip::NoVerifier;

const FAULTS: &str = r#"
[[faults]]
kind = "flaky"
rate = 0.02
from = 200
to = 204
[[faults]]
kind = "rare"
correct = 0.75
bytes = 3
from = 400
to = 403
[[faults]]
kind = "stuck"
bytes = 2
from = 600
to = 602
"#;

fn bench(c2: &str, trust: C2Trust, faults: &str) -> Bench {
    let mut bench = Bench::new(&format!(
        "seed = 9\n[disc]\noutside = \"noise\"\n[[disc.tracks]]\nsectors = 900\n[drive]\nc2 = {{ {c2} }}\n{faults}"
    ));
    bench.job.profile.c2 = trust;
    bench
}

/// The places with errors that move, which rereading can correct.
fn assert_corrected(run: &mut Run, c2: &str) {
    let wrong = run.wrong();
    assert!(
        wrong.iter().all(|s| (600..602).contains(s)),
        "{c2}: {wrong:?}"
    );
}

#[test]
fn bad_c2_never_makes_an_error_look_good() {
    for c2 in [
        "hit = 0.0",
        "hit = 0.5",
        "hit = 1.0, shift = 500",
        "hit = 1.0, false_alarm = 0.3",
        "hit = 0.0, false_alarm = 1.0",
        "supported = false",
    ] {
        for trust in [C2Trust::Trusted, C2Trust::Untrusted, C2Trust::None] {
            let bench = bench(c2, trust, FAULTS);
            let mut run = bench.run(&mut NoVerifier);
            assert_corrected(&mut run, c2);
            assert!(run.with(Confidence::Confirmed).is_empty());

            let mut oracle = Oracle::new(bench.sim().disc());
            let mut run = bench.run(&mut oracle);
            let confirmed = run.with(Confidence::Confirmed);
            assert!(run.wrong().iter().all(|sector| !confirmed.contains(sector)));
        }
    }
}

#[test]
fn a_trusted_report_is_never_forgotten() {
    let mut run = bench("hit = 1.0", C2Trust::Trusted, FAULTS).run(&mut NoVerifier);
    assert_eq!(run.wrong(), [600, 601]);
    for sector in run.wrong() {
        assert_eq!(run.confidence(sector), Confidence::Uncertain);
    }
    // Corrected, but the reports remain.
    assert_eq!(run.confidence(200), Confidence::Uncertain);
}

#[test]
fn an_error_that_always_reads_the_same_is_given_away_by_untrusted_c2() {
    for trust in [C2Trust::Untrusted, C2Trust::None] {
        let mut run = bench("hit = 1.0", trust, FAULTS).run(&mut NoVerifier);
        assert_eq!(run.wrong(), [600, 601]);
        let seen = trust == C2Trust::Untrusted;
        for sector in run.wrong() {
            let confidence = run.confidence(sector);
            assert_eq!(
                confidence == Confidence::Uncertain,
                seen,
                "{trust:?} {confidence:?}"
            );
        }
        // Corrected, with enough readings that nothing was reported for.
        let good = (400..403).filter(|&s| run.confidence(s) == Confidence::Repeated);
        assert!(good.count() > 0, "{trust:?}");
    }
}

#[test]
fn silence_of_c2_does_not_save_the_second_reading() {
    let run = bench("hit = 1.0", C2Trust::Trusted, "").run(&mut NoVerifier);
    assert_eq!(run.outcome.reading_count(copycraft_core::Lba(5)), 2);
}

#[test]
fn false_alarms_of_untrusted_c2_do_not_lower_the_grade() {
    let run = bench("hit = 0.0, false_alarm = 0.05", C2Trust::Untrusted, "").run(&mut NoVerifier);
    assert_eq!(run.with(Confidence::Repeated).len(), 900);
}

#[test]
fn a_damaged_disc_shows_what_c2_is_worth() {
    let damage = "[[faults]]\nkind = \"flaky\"\nrate = 0.01\nfrom = 200\nto = 260\n";
    let params = RipParams::default();
    for (c2, trust) in [
        ("hit = 1.0", C2Trust::Trusted),
        ("hit = 0.6", C2Trust::Untrusted),
        ("hit = 1.0, shift = 400", C2Trust::Untrusted),
        ("hit = 0.0, false_alarm = 1.0", C2Trust::Untrusted),
    ] {
        let mut bench = bench(c2, C2Trust::Untrusted, damage);
        let evidence = bench.run(&mut NoVerifier).outcome.report.c2_evidence;
        assert_eq!(evidence.faulty_sectors, 60, "{c2}");
        bench.job.profile.learn_c2(evidence, &params);
        assert_eq!(bench.job.profile.c2, trust, "{c2}");
    }
    let clean = bench("hit = 1.0", C2Trust::Untrusted, "").run(&mut NoVerifier);
    assert_eq!(clean.outcome.report.c2_evidence.faulty_sectors, 0);
}
