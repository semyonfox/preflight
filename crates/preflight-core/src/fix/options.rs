use serde::Serialize;

use crate::preset::Preset;
use crate::report::Report;
use crate::rules;
use crate::types::{CheckId, Finding, Severity};

use super::FixId;
use super::output::Output;
use super::picture_options::picture_options;
use super::sound_options::sound_options;

#[derive(Debug, Clone, Serialize)]
pub struct FixOption {
    pub id: FixId,
    pub title: String,
    pub description: String,
    pub slow: bool,
    pub checks: Vec<CheckId>,
    /// the findings it takes care of, as indexes into the report's
    /// findings: two findings can share a check when only one is fixable
    pub covers: Vec<usize>,
    pub recommended: bool,
}

fn covers(id: FixId, f: &Finding) -> bool {
    match id {
        // the whole-channel failure, not a channel dropping out for a while
        FixId::FillLeft | FixId::FillRight => f.severity == Severity::Fail,
        // the room-tone stretches, not the ones with something on both sides
        FixId::CentreOneSided => f.title == rules::ROOM_TONE_TITLE,
        _ => true,
    }
}

pub fn options(report: &Report, preset: &Preset) -> Vec<FixOption> {
    options_for(report, preset, &Output::default())
}

pub fn options_for(report: &Report, preset: &Preset, output: &Output) -> Vec<FixOption> {
    let mut out = Vec::new();
    let mut push = |id: FixId, title: String, description: String, checks: Vec<CheckId>| {
        let slow = id.reencodes_video();
        // slow ones, and ones that change how the mix was panned, are only
        // pre-ticked when they clear a hard failure
        let cautious = slow || matches!(id, FixId::Balance | FixId::CentreOneSided);
        let recommended = !cautious
            || checks.iter().any(|c| {
                report
                    .findings
                    .iter()
                    .any(|f| f.check == *c && f.severity == Severity::Fail)
            });
        let covered = report
            .findings
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                f.severity >= Severity::Warn && checks.contains(&f.check) && covers(id, f)
            })
            .map(|(i, _)| i)
            .collect();
        out.push(FixOption {
            id,
            title,
            description,
            slow,
            checks,
            covers: covered,
            recommended,
        });
    };

    sound_options(report, preset, output, &mut push);
    if let Some(v) = &report.file.video {
        picture_options(report, v, preset, output, &mut push);
    }
    for o in out.iter_mut().filter(|o| o.checks == [CheckId::FastStart]) {
        o.recommended = false;
    }
    out
}
