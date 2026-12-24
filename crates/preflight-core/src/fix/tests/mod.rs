mod files;
mod picture;
mod sound;

use crate::fix::output::{FileType, Output, VideoFormat};
use crate::preset::Preset;
use crate::types::VideoFacts;

fn preset(id: &str) -> Preset {
    crate::preset::load(id).unwrap()
}

#[test]
fn settings_round_trip_with_kebab_case_names() {
    let o: Output = serde_json::from_str(
        r#"{"video":"prores-lt","quality":"smaller","sound":"aac","file_type":"mp4"}"#,
    )
    .unwrap();
    assert_eq!(o.video, VideoFormat::ProresLt);
    assert_eq!(o.file_type, FileType::Mp4);
    assert_eq!(o.folder, None);
    let o: Output = serde_json::from_str("{}").unwrap();
    assert_eq!(o, Output::default());
}

fn picture(width: u32, height: u32, tagged: bool) -> VideoFacts {
    let tag = tagged.then(|| "bt709".to_string());
    VideoFacts {
        stream_index: 0,
        codec: "h264".into(),
        profile: None,
        width,
        height,
        frame_rate: crate::types::FrameRate { num: 25, den: 1 },
        display_aspect_ratio: None,
        pix_fmt: Some("yuv420p".into()),
        field_order: Some("tt".into()),
        color_primaries: tag.clone(),
        color_transfer: tag.clone(),
        color_space: tag,
        color_range: None,
        sample_aspect_ratio: None,
        r_frame_rate: None,
        duration: Some(10.0),
        bit_rate: None,
        rotation: None,
        start_time: None,
        closed_captions: false,
    }
}
