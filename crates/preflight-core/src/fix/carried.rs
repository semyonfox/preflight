use crate::report::Report;
use crate::rules;
use crate::types::{CheckId, Finding};

use super::FixId;

const CARRIED: &str = "In the original export: ";

/// keep these alongside measurements so judging a fixed copy again does not lose them
pub fn carried_findings(report: &Report) -> Vec<Finding> {
    report
        .findings
        .iter()
        .filter(|f| f.detail.starts_with(CARRIED))
        .cloned()
        .collect()
}

pub fn restore_carried(report: &mut Report, carried: &[Finding]) {
    add_missing(report, carried.iter().cloned());
}

fn add_missing(report: &mut Report, findings: impl Iterator<Item = Finding>) {
    let mut added = false;
    for f in findings {
        if !report
            .findings
            .iter()
            .any(|g| g.check == f.check && g.title == f.title)
        {
            report.findings.push(f);
            added = true;
        }
    }
    if added {
        rules::sort(&mut report.findings);
        report.verdict = crate::types::Verdict::from_findings(&report.findings);
    }
}

/// bigger codecs can hide the original bitrate reading. they cannot repair blocks or swirl
pub(super) fn carry_over_lost_quality(before: &Report, after: &mut Report, ids: &[FixId]) {
    let video_redone = ids.iter().any(|i| i.reencodes_video());
    let audio_redone = ids.iter().any(|i| i.touches_audio());
    // a starved picture stays starved inside a re-encode, and so does
    // squeezed sound inside PCM
    let lost = before.findings.iter().filter(|f| {
        (f.check == CheckId::Bitrate && video_redone)
            || (f.check == CheckId::AudioBitrate && audio_redone)
    });
    let carried = lost.map(|f| Finding {
        detail: format!(
            "{CARRIED}{} Converting it doesn't bring the lost detail back.",
            f.detail
        ),
        ..f.clone()
    });
    add_missing(after, carried);
}
