//! The LE Audio channels of the stream to a device: each device profile's
//! own (`le_swap_channels`, `le_alone_channel` in profiles.json); the swap
//! is in force only in developer mode with its feature on. One stream
//! runs at a time, so the encode threads share one [`ChannelsHandle`]: the
//! profile that starts streaming sets it, and a change saved while it
//! streams takes effect from the next frame, without reconnecting.

use std::sync::LazyLock;

use pipeline::channels::{AloneChannel, Channels, ChannelsHandle};

static HANDLE: LazyLock<ChannelsHandle> = LazyLock::new(ChannelsHandle::default);

/// The channels the encode threads read
pub fn handle() -> ChannelsHandle {
    HANDLE.clone()
}

/// `le_alone_channel` as saved: a known key, mono (the default) as none
pub fn saved_key(key: &str) -> String {
    match AloneChannel::from_key(key) {
        AloneChannel::Mono => String::new(),
        a => a.key().to_string(),
    }
}

/// What plays for a profile's channels: left and right swapped only with
/// the feature on (`swap`), as the crossfeed
pub fn in_force(channels: Channels, swap: bool) -> Channels {
    Channels { swap: channels.swap && swap, ..channels }
}

/// The stream's channels from now on ([`Channels::default`] for a stream
/// without a profile), with Swap L/R on or off in developer mode
pub fn apply(channels: Channels, swap: bool) {
    HANDLE.set(in_force(channels, swap));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn left_and_right_are_swapped_only_with_the_feature_on() {
        let saved = Channels { swap: true, alone: AloneChannel::Left };
        assert_eq!(in_force(saved, true), saved);
        assert_eq!(in_force(saved, false), Channels { swap: false, alone: AloneChannel::Left });
    }

    #[test]
    fn saved_as_a_known_key_and_mono_as_none() {
        assert_eq!(saved_key("left"), "left");
        assert_eq!(saved_key("auto"), "auto");
        assert_eq!(saved_key("mono"), "");
        assert_eq!(saved_key("rear"), "");
    }
}
