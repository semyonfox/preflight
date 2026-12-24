use crate::preset::Preset;
use crate::report::Report;
use crate::rules;
use crate::types::VideoFacts;

use super::FixId;

pub(super) fn conform_target(v: &VideoFacts, preset: &Preset) -> Option<u32> {
    let actual = v.frame_rate.as_f64();
    preset
        .video
        .frame_rates
        .iter()
        .copied()
        .filter(|r| r.fract() == 0.0 && *r > 0.0)
        .find(|r| {
            let d = (r - actual).abs();
            d > 0.001 && d <= r * 0.0015
        })
        .map(|r| r as u32)
}

pub(super) fn kept_range(report: &Report, ids: &[FixId]) -> (f64, f64) {
    let content = content_length(report);
    match chosen_cut(report, ids) {
        Some(c) => (c.start, c.end.unwrap_or(content).min(content)),
        None => (0.0, content),
    }
}

/// how much film the check actually found: what it decoded, not what the
/// container claims, so a film that was already cut short can still be fixed
pub(super) fn content_length(report: &Report) -> f64 {
    let sound = report.audio.as_ref().map(|a| a.duration);
    let picture = report.picture.as_ref().and_then(|p| p.last_frame);
    match (sound, picture) {
        (None, None) => report.file.duration,
        (a, b) => a.unwrap_or(0.0).max(b.unwrap_or(0.0)),
    }
}

/// leader trims use the original clock, before the conform changes the playback rate
pub(super) struct LeaderCut {
    pub(super) start: f64,
    pub(super) end: Option<f64>,
    pub(super) black_before: bool,
    pub(super) black_after: bool,
}

pub(super) fn leader_cut(report: &Report) -> Option<LeaderCut> {
    let fps = report.file.video.as_ref().map(|v| v.frame_rate);
    let l = rules::Leader::find(
        &report.file,
        report.audio.as_ref(),
        report.picture.as_ref(),
        fps,
    )?;
    let start = l.film_start();
    let end = l.film_end();
    (start.is_some() || end.is_some()).then(|| LeaderCut {
        start: start.unwrap_or(0.0).max(0.0),
        end,
        black_before: l.black_after_head(),
        black_after: l.black_before_tail(),
    })
}

pub(super) fn chosen_cut(report: &Report, ids: &[FixId]) -> Option<LeaderCut> {
    ids.contains(&FixId::TrimLeader)
        .then(|| leader_cut(report))
        .flatten()
}

pub(super) fn conform_ratio(ids: &[FixId], report: &Report, preset: &Preset) -> Option<f64> {
    let v = report.file.video.as_ref()?;
    let to = conform_target(v, preset).filter(|_| ids.contains(&FixId::Conform))?;
    Some(f64::from(to) / v.frame_rate.as_f64())
}
