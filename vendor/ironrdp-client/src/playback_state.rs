use core::time::Duration;
use std::sync::atomic::{AtomicU8, Ordering};

/// What the client has observed from the server's audio output channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AudioPlaybackStatus {
    AwaitingFormats = 1,
    NoCompatibleFormat,
    CompatibleFormat,
    DataReceived,
    // This status is derived from the elapsed time, never stored.
    NoFormatsYet,
}

#[derive(Debug, Default)]
pub(crate) struct PlaybackObservation(AtomicU8);

impl PlaybackObservation {
    pub(crate) fn reset(&self) {
        self.0.store(0, Ordering::Relaxed);
    }

    pub(crate) fn observe(&self, status: AudioPlaybackStatus) {
        // A secondary (static or dynamic) channel offering no compatible format
        // must not erase progress on the other channel.
        self.0.fetch_max(status as u8, Ordering::Relaxed);
    }

    pub(crate) fn status(&self, elapsed: Duration) -> Option<AudioPlaybackStatus> {
        use AudioPlaybackStatus::*;
        match self.0.load(Ordering::Relaxed) {
            1 if elapsed >= Duration::from_secs(10) => Some(NoFormatsYet),
            1 => Some(AwaitingFormats),
            2 => Some(NoCompatibleFormat),
            3 => Some(CompatibleFormat),
            4 => Some(DataReceived),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AudioPlaybackStatus::*;

    #[test]
    fn audio_observation_recovers_from_late_or_incompatible_offers() {
        let state = PlaybackObservation::default();
        assert_eq!(state.status(Duration::ZERO), None);
        state.observe(AwaitingFormats);
        assert_eq!(state.status(Duration::from_secs(9)), Some(AwaitingFormats));
        assert_eq!(state.status(Duration::from_secs(10)), Some(NoFormatsYet));

        state.observe(NoCompatibleFormat);
        assert_eq!(
            state.status(Duration::from_secs(11)),
            Some(NoCompatibleFormat)
        );
        state.observe(CompatibleFormat);
        assert_eq!(
            state.status(Duration::from_secs(12)),
            Some(CompatibleFormat)
        );
        state.observe(NoCompatibleFormat);
        assert_eq!(
            state.status(Duration::from_secs(13)),
            Some(CompatibleFormat)
        );
        state.observe(DataReceived);
        assert_eq!(state.status(Duration::from_secs(14)), Some(DataReceived));

        state.reset();
        state.observe(AwaitingFormats);
        assert_eq!(state.status(Duration::ZERO), Some(AwaitingFormats));
    }
}
