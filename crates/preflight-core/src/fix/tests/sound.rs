use crate::fix::level::db_to_lin;
use crate::fix::sound::AudioPlan;
use crate::fix::sound_codec::{aac_rate, carried_codec};
use crate::types::AudioFacts;

#[test]
fn untouched_sound_is_copied_unless_the_file_type_cant_carry_it() {
    let sound = |codec: &str| AudioFacts {
        stream_index: 1,
        audio_index: 0,
        codec: codec.into(),
        sample_rate: 48000,
        channels: 2,
        layout: Some("stereo".into()),
        bits_per_sample: None,
        bit_rate: None,
        duration: None,
        start_time: None,
    };
    assert_eq!(carried_codec(&sound("pcm_s24le"), false, false), None);
    assert_eq!(carried_codec(&sound("pcm_s24le"), true, false), Some("aac"));
    assert_eq!(carried_codec(&sound("aac"), true, false), None);
    assert_eq!(
        carried_codec(&sound("flac"), false, false),
        Some("pcm_s24le")
    );
    assert_eq!(carried_codec(&sound("opus"), true, false), Some("aac"));
}

#[test]
fn limiter_ceiling_is_clamped_to_what_alimiter_accepts() {
    assert!((db_to_lin(-1.8) - 0.8128).abs() < 1e-3);
    assert_eq!(db_to_lin(-40.0), 0.0625);
    assert_eq!(db_to_lin(3.0), 1.0);
}

#[test]
fn audio_plan_only_adds_what_is_needed() {
    let plan = AudioPlan::default();
    assert_eq!(plan.filters(), None);
    let plan = AudioPlan {
        gain_db: -6.2,
        limit: Some(0.8),
        ..AudioPlan::default()
    };
    let f = plan.filters().unwrap_or_default();
    assert!(
        f.starts_with("volume=-6.20dB,alimiter=limit=0.80000"),
        "{f}"
    );
    assert!(f.contains("level=0") && f.contains("latency=1"), "{f}");
}

#[test]
fn aac_gets_enough_bits_for_every_channel() {
    assert_eq!(aac_rate(1), 320_000);
    assert_eq!(aac_rate(2), 320_000);
    assert!(aac_rate(6) >= 6 * 64_000);
}
