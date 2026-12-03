//! which speaker each interleaved channel feeds. we decode with ffmpeg to
//! interleaved f32 without remapping, so sample order follows ffmpeg's native
//! order for the layout tag ffprobe reported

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

/// roles per channel index, in ffmpeg's order for the tag (`ffmpeg
/// -layouts`). a missing or "unknown" tag falls back on the channel count:
/// 6 channels is nearly always 5.1 in ffmpeg order, and rules.rs flags that
/// assumption to the user. a tag that names a layout this doesn't map is
/// never guessed at: its channels are Other, so a 6.0 file's back centre
/// isn't read as an LFE. ffprobe's own spelling of a custom order, "6
/// channels (FL+FR+...)", is read channel by channel
pub fn channel_roles(layout: Option<&str>, channels: u16) -> Vec<ChannelRole> {
    use ChannelRole::*;
    let n = usize::from(channels);
    let named: Option<Vec<ChannelRole>> = match layout {
        Some("mono") => Some(vec![Mono]),
        Some("stereo" | "downmix") => Some(vec![Left, Right]),
        Some("2.1") => Some(vec![Left, Right, Lfe]),
        Some("3.0") => Some(vec![Left, Right, Center]),
        Some("3.0(back)") => Some(vec![Left, Right, Other]),
        Some("4.0") => Some(vec![Left, Right, Center, Other]),
        Some("quad") => Some(vec![Left, Right, LeftBack, RightBack]),
        Some("quad(side)") => Some(vec![Left, Right, LeftSurround, RightSurround]),
        Some("3.1") => Some(vec![Left, Right, Center, Lfe]),
        // 5.x's back pair is its surrounds
        Some("5.0" | "5.0(side)") => Some(vec![Left, Right, Center, LeftSurround, RightSurround]),
        Some("4.1") => Some(vec![Left, Right, Center, Lfe, Other]),
        Some("5.1" | "5.1(side)") => {
            Some(vec![Left, Right, Center, Lfe, LeftSurround, RightSurround])
        }
        Some("6.0") => Some(vec![
            Left,
            Right,
            Center,
            Other,
            LeftSurround,
            RightSurround,
        ]),
        Some("6.0(front)") => Some(vec![Left, Right, Other, Other, LeftSurround, RightSurround]),
        Some("hexagonal") => Some(vec![Left, Right, Center, LeftBack, RightBack, Other]),
        Some("6.1") => Some(vec![
            Left,
            Right,
            Center,
            Lfe,
            Other,
            LeftSurround,
            RightSurround,
        ]),
        Some("6.1(back)") => Some(vec![Left, Right, Center, Lfe, LeftBack, RightBack, Other]),
        Some("6.1(front)") => Some(vec![
            Left,
            Right,
            Lfe,
            Other,
            Other,
            LeftSurround,
            RightSurround,
        ]),
        Some("7.0") => Some(vec![
            Left,
            Right,
            Center,
            LeftBack,
            RightBack,
            LeftSurround,
            RightSurround,
        ]),
        Some("7.0(front)") => Some(vec![
            Left,
            Right,
            Center,
            Other,
            Other,
            LeftSurround,
            RightSurround,
        ]),
        Some("7.1") => Some(vec![
            Left,
            Right,
            Center,
            Lfe,
            LeftBack,
            RightBack,
            LeftSurround,
            RightSurround,
        ]),
        Some("7.1(wide)") => Some(vec![
            Left, Right, Center, Lfe, LeftBack, RightBack, Other, Other,
        ]),
        Some("7.1(wide-side)") => Some(vec![
            Left,
            Right,
            Center,
            Lfe,
            Other,
            Other,
            LeftSurround,
            RightSurround,
        ]),
        Some("octagonal") => Some(vec![
            Left,
            Right,
            Center,
            LeftBack,
            RightBack,
            Other,
            LeftSurround,
            RightSurround,
        ]),
        Some(tag) => custom_order(tag),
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

/// "6 channels (FL+FR+FC+LFE+SL+SR)", how ffprobe spells an order with no
/// name
fn custom_order(tag: &str) -> Option<Vec<ChannelRole>> {
    use ChannelRole::*;
    let inner = tag.split_once('(')?.1.strip_suffix(')')?;
    let roles = inner
        .split('+')
        .map(|name| match name {
            "FL" => Left,
            "FR" => Right,
            "FC" => Center,
            "LFE" => Lfe,
            "SL" => LeftSurround,
            "SR" => RightSurround,
            "BL" => LeftBack,
            "BR" => RightBack,
            _ => Other,
        })
        .collect();
    Some(roles)
}

pub fn is_surround(roles: &[ChannelRole]) -> bool {
    roles.len() >= 5 && roles.contains(&ChannelRole::Center)
}

/// indices of the L and R channels, for stereo files and the front pair of
/// surround layouts
pub fn front_pair(roles: &[ChannelRole]) -> Option<(usize, usize)> {
    let left = roles.iter().position(|r| *r == ChannelRole::Left)?;
    let right = roles.iter().position(|r| *r == ChannelRole::Right)?;
    Some((left, right))
}

pub fn index_of(roles: &[ChannelRole], role: ChannelRole) -> Option<usize> {
    roles.iter().position(|r| *r == role)
}

/// human name for findings, e.g. "right", "centre", "LFE"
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
        // a name this doesn't know isn't guessed at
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
