//! ADR-0002

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChannelRole {
    Mono,
    Left,
    Right,
    Center,
    Lfe,
    LeftSurround,
    RightSurround,
    LeftBack,
    RightBack,
    Other,
}

/// ADR-0002
pub fn channel_roles(layout: Option<&str>, channels: u16) -> Vec<ChannelRole> {
    use ChannelRole::*;
    let n = usize::from(channels);
    let named = match layout {
        Some("mono") => Some(vec![Mono]),
        Some(tag) => channel_order(tag).map(|order| order.split('+').map(role).collect()),
        None => None,
    };
    match named {
        Some(roles) if roles.len() == n => roles,
        // a tag nobody can read is no tag; a named layout with the wrong
        // count is a wrong tag, and the count is the better witness
        _ if crate::types::is_untagged(layout) || named.is_some() => match channels {
            1 => vec![Mono],
            2 => vec![Left, Right],
            6 => vec![Left, Right, Center, Lfe, LeftSurround, RightSurround],
            _ => vec![Other; n],
        },
        _ => vec![Other; n],
    }
}

/// a layout's channels in order, by ffmpeg's names for them. one with no
/// name of its own spells them out: "6 channels (FL+FR+FC+LFE+SL+SR)"
fn channel_order(tag: &str) -> Option<&str> {
    Some(match tag {
        "stereo" | "downmix" => "FL+FR",
        "2.1" => "FL+FR+LFE",
        "3.0" => "FL+FR+FC",
        "3.0(back)" => "FL+FR+BC",
        "4.0" => "FL+FR+FC+BC",
        "quad" => "FL+FR+BL+BR",
        "quad(side)" => "FL+FR+SL+SR",
        "3.1" => "FL+FR+FC+LFE",
        // 5.x's back pair is its surrounds
        "5.0" | "5.0(side)" => "FL+FR+FC+SL+SR",
        "4.1" => "FL+FR+FC+LFE+BC",
        "5.1" | "5.1(side)" => "FL+FR+FC+LFE+SL+SR",
        "6.0" => "FL+FR+FC+BC+SL+SR",
        "6.0(front)" => "FL+FR+FLC+FRC+SL+SR",
        "hexagonal" => "FL+FR+FC+BL+BR+BC",
        "6.1" => "FL+FR+FC+LFE+BC+SL+SR",
        "6.1(back)" => "FL+FR+FC+LFE+BL+BR+BC",
        "6.1(front)" => "FL+FR+LFE+FLC+FRC+SL+SR",
        "7.0" => "FL+FR+FC+BL+BR+SL+SR",
        "7.0(front)" => "FL+FR+FC+FLC+FRC+SL+SR",
        "7.1" => "FL+FR+FC+LFE+BL+BR+SL+SR",
        "7.1(wide)" => "FL+FR+FC+LFE+BL+BR+FLC+FRC",
        "7.1(wide-side)" => "FL+FR+FC+LFE+FLC+FRC+SL+SR",
        "octagonal" => "FL+FR+FC+BL+BR+BC+SL+SR",
        _ => tag.split_once('(')?.1.strip_suffix(')')?,
    })
}

fn role(name: &str) -> ChannelRole {
    use ChannelRole::*;
    match name {
        "FL" => Left,
        "FR" => Right,
        "FC" => Center,
        "LFE" => Lfe,
        "SL" => LeftSurround,
        "SR" => RightSurround,
        "BL" => LeftBack,
        "BR" => RightBack,
        _ => Other,
    }
}

pub fn is_surround(roles: &[ChannelRole]) -> bool {
    roles.len() >= 5 && roles.contains(&ChannelRole::Center)
}

pub fn front_pair(roles: &[ChannelRole]) -> Option<(usize, usize)> {
    let left = roles.iter().position(|r| *r == ChannelRole::Left)?;
    let right = roles.iter().position(|r| *r == ChannelRole::Right)?;
    Some((left, right))
}

pub fn index_of(roles: &[ChannelRole], role: ChannelRole) -> Option<usize> {
    roles.iter().position(|r| *r == role)
}

pub fn role_name(role: ChannelRole) -> &'static str {
    match role {
        ChannelRole::Mono => "mono",
        ChannelRole::Left => "left",
        ChannelRole::Right => "right",
        ChannelRole::Center => "centre",
        ChannelRole::Lfe => "LFE",
        ChannelRole::LeftSurround => "left surround",
        ChannelRole::RightSurround => "right surround",
        ChannelRole::LeftBack => "left back",
        ChannelRole::RightBack => "right back",
        ChannelRole::Other => "channel",
    }
}

#[cfg(test)]
mod tests {
    use super::ChannelRole::*;
    use super::*;

    #[test]
    fn tagged_layouts() {
        assert_eq!(channel_roles(Some("stereo"), 2), vec![Left, Right]);
        assert_eq!(
            channel_roles(Some("5.1(side)"), 6),
            vec![Left, Right, Center, Lfe, LeftSurround, RightSurround]
        );
        assert_eq!(channel_roles(Some("7.1"), 8).len(), 8);
    }

    #[test]
    fn tag_that_disagrees_with_count_falls_back_on_count() {
        assert_eq!(channel_roles(Some("stereo"), 1), vec![Mono]);
        assert_eq!(channel_roles(Some("5.1"), 2), vec![Left, Right]);
    }

    #[test]
    fn untagged_falls_back_on_count() {
        assert_eq!(channel_roles(None, 2), vec![Left, Right]);
        assert_eq!(channel_roles(None, 6)[3], Lfe);
        assert_eq!(channel_roles(Some("unknown"), 6)[3], Lfe);
        assert_eq!(channel_roles(None, 4), vec![Other; 4]);
    }

    #[test]
    fn other_six_channel_layouts_are_not_read_as_five_one() {
        for tag in ["6.0", "6.0(front)", "hexagonal"] {
            let roles = channel_roles(Some(tag), 6);
            assert!(!roles.contains(&Lfe), "{tag}: {roles:?}");
        }
        assert_eq!(
            channel_roles(Some("6.0"), 6),
            vec![Left, Right, Center, Other, LeftSurround, RightSurround]
        );
        assert_eq!(channel_roles(Some("22.2"), 6), vec![Other; 6]);
    }

    #[test]
    fn a_custom_order_is_read_channel_by_channel() {
        assert_eq!(
            channel_roles(Some("6 channels (FL+FR+LFE+FC+SL+SR)"), 6),
            vec![Left, Right, Lfe, Center, LeftSurround, RightSurround]
        );
        assert_eq!(
            channel_roles(Some("9 channels (FL+FR+FC+LFE+BL+BR+SL+SR+TC)"), 9)[8],
            Other
        );
    }

    #[test]
    fn helpers() {
        let s = channel_roles(Some("5.1"), 6);
        assert!(is_surround(&s));
        assert!(!is_surround(&channel_roles(Some("stereo"), 2)));
        assert_eq!(front_pair(&s), Some((0, 1)));
        assert_eq!(index_of(&s, Lfe), Some(3));
        assert_eq!(front_pair(&channel_roles(None, 1)), None);
        assert_eq!(role_name(Center), "centre");
    }
}
