//! Audio player for YouTube Music streams.
//!
//! Provides audio playback functionality using rodio for audio output
//! and symphonia for decoding various audio formats.

use std::io::BufReader;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use log::{debug, info, warn};
use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use thiserror::Error;

/// How long playback may stay paused before the audio device is released.
const PAUSED_RELEASE_AFTER: Duration = Duration::from_secs(30);

/// How long the player may sit stopped (or at the end of a track) before the
/// audio device is released. Short, but long enough to bridge track changes.
const STOPPED_RELEASE_AFTER: Duration = Duration::from_secs(2);

/// How long the player may be idle in the given condition before the audio
/// device should be released, or `None` if it is actively playing.
fn idle_release_after(state: PlayerState, sink_empty: bool) -> Option<Duration> {
    match state {
        PlayerState::Paused if !sink_empty => Some(PAUSED_RELEASE_AFTER),
        PlayerState::Playing if !sink_empty => None,
        _ => Some(STOPPED_RELEASE_AFTER),
    }
}

/// Errors that can occur during audio playback.
#[derive(Debug, Error)]
pub enum PlayerError {
    #[error("Failed to initialize audio output: {0}")]
    Output(String),

    #[error("Failed to decode audio: {0}")]
    Decode(String),

    #[error("Failed to load audio from URL: {0}")]
    Load(String),

    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

/// Audio player state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerState {
    /// Player is stopped (no track loaded).
    Stopped,
    /// Player is playing.
    Playing,
    /// Player is paused.
    Paused,
}

/// Audio player for streaming YouTube Music content.
///
/// The audio output device is opened lazily when something is played and
/// released again once the player has been idle for a while (see
/// [`Player::release_if_idle`]), so the speakers are not held open while
/// nothing is playing.
pub struct Player {
    /// Audio output stream and its handle, while the device is open.
    output: Option<(OutputStream, OutputStreamHandle)>,
    /// Current audio sink.
    sink: Option<Sink>,
    /// Local file backing the current track, used to resume after release.
    source_path: Option<String>,
    /// Position the current sink started from (non-zero after a resume).
    start_offset: Duration,
    /// Position to resume from after the audio device was released.
    resume_pos: Option<Duration>,
    /// When the player became idle (paused, stopped or track finished).
    idle_since: Option<Instant>,
    /// Current player state.
    state: PlayerState,
    /// Volume level (0.0 to 1.0).
    volume: f32,
    /// Current playback position in milliseconds.
    position_ms: Arc<AtomicU64>,
    /// Total duration in milliseconds.
    duration_ms: Arc<AtomicU64>,
    /// Whether playback has finished.
    finished: Arc<AtomicBool>,
}

impl Player {
    /// Create a new audio player.
    ///
    /// The audio device is not opened until something is played.
    pub fn new() -> Result<Self, PlayerError> {
        Ok(Self {
            output: None,
            sink: None,
            source_path: None,
            start_offset: Duration::ZERO,
            resume_pos: None,
            idle_since: None,
            state: PlayerState::Stopped,
            volume: 1.0,
            position_ms: Arc::new(AtomicU64::new(0)),
            duration_ms: Arc::new(AtomicU64::new(0)),
            finished: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Load and play audio from a URL or file path.
    ///
    /// # Arguments
    ///
    /// * `url` - The URL to stream audio from, or a file:// URL for local files
    /// * `start_playing` - Whether to start playing immediately
    pub fn load_url(&mut self, url: &str, start_playing: bool) -> Result<(), PlayerError> {
        info!("Loading audio from URL: {}", &url[..url.len().min(100)]);

        // Stop any current playback
        self.stop();

        // Check if this is a local file (file:// URL)
        let path = if let Some(path) = url.strip_prefix("file://") {
            self.check_local_file(path)?;
            path.to_string()
        } else {
            self.download_to_file(url)?
        };

        self.start_sink(&path, Duration::ZERO, start_playing)?;
        self.source_path = Some(path);
        self.finished.store(false, Ordering::SeqCst);
        self.position_ms.store(0, Ordering::SeqCst);

        Ok(())
    }

    /// Open the audio output device if it is not open already.
    fn ensure_output(&mut self) -> Result<&OutputStreamHandle, PlayerError> {
        if self.output.is_none() {
            let output =
                OutputStream::try_default().map_err(|e| PlayerError::Output(e.to_string()))?;
            info!("Audio output device opened");
            self.output = Some(output);
        }
        Ok(&self.output.as_ref().expect("output was just opened").1)
    }

    /// Decode `path` into a new sink, starting at `start_pos`.
    fn start_sink(
        &mut self,
        path: &str,
        start_pos: Duration,
        start_playing: bool,
    ) -> Result<(), PlayerError> {
        let file = std::fs::File::open(path)
            .map_err(|e| PlayerError::Load(format!("Failed to open file: {}", e)))?;
        let mut source =
            Decoder::new(BufReader::new(file)).map_err(|e| PlayerError::Decode(e.to_string()))?;

        if let Some(duration) = source.total_duration() {
            self.duration_ms
                .store(duration.as_millis() as u64, Ordering::SeqCst);
        }

        self.start_offset = Duration::ZERO;
        if !start_pos.is_zero() {
            match source.try_seek(start_pos) {
                Ok(()) => self.start_offset = start_pos,
                Err(e) => warn!("Could not seek to {:?}, restarting track: {}", start_pos, e),
            }
        }

        let sink =
            Sink::try_new(self.ensure_output()?).map_err(|e| PlayerError::Output(e.to_string()))?;
        sink.set_volume(self.volume);
        sink.append(source);

        if start_playing {
            self.state = PlayerState::Playing;
            self.idle_since = None;
        } else {
            sink.pause();
            self.state = PlayerState::Paused;
            self.idle_since = Some(Instant::now());
        }

        self.sink = Some(sink);
        self.resume_pos = None;
        Ok(())
    }

    /// Drop the sink and close the audio output device.
    fn release_output(&mut self) {
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
        if self.output.take().is_some() {
            info!("Audio output device released");
        }
    }

    /// Release the audio device if the player has been idle long enough.
    ///
    /// Should be called periodically. A paused track keeps its position and
    /// resumes from it on the next [`Player::play`].
    pub fn release_if_idle(&mut self) {
        if self.output.is_none() {
            return;
        }

        let sink_empty = self.sink.as_ref().map(|s| s.empty()).unwrap_or(true);
        let Some(release_after) = idle_release_after(self.state, sink_empty) else {
            self.idle_since = None;
            return;
        };

        let idle_since = *self.idle_since.get_or_insert_with(Instant::now);
        if idle_since.elapsed() < release_after {
            return;
        }

        if self.state == PlayerState::Paused && !sink_empty {
            let pos =
                self.start_offset + self.sink.as_ref().map(|s| s.get_pos()).unwrap_or_default();
            debug!("Paused for {:?}, saving position {:?}", release_after, pos);
            self.resume_pos = Some(pos);
        }
        self.release_output();
    }

    /// Check that a local audio file exists and is not empty.
    fn check_local_file(&self, path: &str) -> Result<(), PlayerError> {
        use std::io::Write;

        fn dlog(msg: &str) {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open("/tmp/ncytm_debug.log")
            {
                let _ = writeln!(f, "[PLAYER] {}", msg);
            }
        }

        dlog(&format!("Opening local file: {}", path));

        // Check if file exists and has content
        let metadata = std::fs::metadata(path)
            .map_err(|e| PlayerError::Load(format!("File not found: {} - {}", path, e)))?;

        if metadata.len() == 0 {
            return Err(PlayerError::Load("Audio file is empty".to_string()));
        }

        dlog(&format!("File size: {} bytes", metadata.len()));

        Ok(())
    }

    /// Download audio to a temp file for reliable playback, returning its path.
    fn download_to_file(&self, url: &str) -> Result<String, PlayerError> {
        use std::io::Write;

        fn dlog(msg: &str) {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open("/tmp/ncytm_debug.log")
            {
                let _ = writeln!(f, "[PLAYER] {}", msg);
            }
        }

        dlog("Downloading audio...");

        // Create a temp file path
        let temp_path = format!("/tmp/ncytm_audio_{}.webm", std::process::id());

        // Use curl for downloading (more reliable with these URLs).
        // --max-time bounds the whole transfer so a stalled download can't hang
        // the player thread forever.
        let status = std::process::Command::new("curl")
            .args([
                "-s", // Silent
                "-L", // Follow redirects
                "--connect-timeout",
                "15",
                "--max-time",
                "60",
                "-o",
                &temp_path,
                url,
            ])
            .status()
            .map_err(|e| PlayerError::Decode(format!("curl failed: {}", e)))?;

        dlog(&format!("curl exit status: {:?}", status));

        if !status.success() {
            return Err(PlayerError::Decode("Failed to download audio".to_string()));
        }

        // Check file size
        let metadata =
            std::fs::metadata(&temp_path).map_err(|e| PlayerError::Decode(e.to_string()))?;

        dlog(&format!("Downloaded {} bytes", metadata.len()));

        if metadata.len() == 0 {
            return Err(PlayerError::Decode("Downloaded file is empty".to_string()));
        }

        Ok(temp_path)
    }

    /// Start or resume playback.
    ///
    /// If the audio device was released while paused, it is reopened and the
    /// track resumes from the saved position.
    pub fn play(&mut self) {
        if let Some(ref sink) = self.sink {
            sink.play();
            self.state = PlayerState::Playing;
            self.idle_since = None;
            debug!("Playback started");
        } else if let (Some(pos), Some(path)) = (self.resume_pos, self.source_path.clone()) {
            debug!("Resuming {} from {:?}", path, pos);
            if let Err(e) = self.start_sink(&path, pos, true) {
                warn!("Failed to resume playback: {}", e);
            }
        }
    }

    /// Pause playback.
    pub fn pause(&mut self) {
        if let Some(ref sink) = self.sink {
            sink.pause();
            self.state = PlayerState::Paused;
            self.idle_since = Some(Instant::now());
            debug!("Playback paused");
        }
    }

    /// Stop playback and unload the current track.
    ///
    /// The audio device stays open briefly so a following track can start
    /// without reopening it; [`Player::release_if_idle`] closes it afterwards.
    pub fn stop(&mut self) {
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
        self.source_path = None;
        self.resume_pos = None;
        self.start_offset = Duration::ZERO;
        self.idle_since = Some(Instant::now());
        self.state = PlayerState::Stopped;
        self.position_ms.store(0, Ordering::SeqCst);
        self.duration_ms.store(0, Ordering::SeqCst);
        self.finished.store(false, Ordering::SeqCst);
        debug!("Playback stopped");
    }

    /// Set the volume level.
    ///
    /// # Arguments
    ///
    /// * `volume` - Volume level from 0.0 (mute) to 1.0 (full volume)
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        if let Some(ref sink) = self.sink {
            sink.set_volume(self.volume);
        }
        debug!("Volume set to {:.0}%", self.volume * 100.0);
    }

    /// Get the current player state.
    #[cfg(test)]
    pub fn state(&self) -> PlayerState {
        self.state
    }

    /// Get the current volume level.
    #[cfg(test)]
    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// Check if the current track has finished playing.
    ///
    /// Returns `true` if the audio sink is empty (no more audio to play),
    /// or if no track is loaded.
    pub fn is_finished(&self) -> bool {
        self.sink.as_ref().map(|s| s.empty()).unwrap_or(true)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
        self.release_output();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Note: Audio tests are difficult to run in CI environments
    // These tests are marked as ignored and should be run manually

    #[test]
    fn test_player_state() {
        // Test state enum
        assert_eq!(PlayerState::Stopped, PlayerState::Stopped);
        assert_ne!(PlayerState::Playing, PlayerState::Paused);
    }

    #[test]
    fn test_volume_clamping() {
        // Test that volume is clamped to valid range
        let volume = 1.5_f32.clamp(0.0, 1.0);
        assert_eq!(volume, 1.0);

        let volume = (-0.5_f32).clamp(0.0, 1.0);
        assert_eq!(volume, 0.0);

        let volume = 0.5_f32.clamp(0.0, 1.0);
        assert_eq!(volume, 0.5);
    }

    #[test]
    fn test_idle_release_timeouts() {
        assert_eq!(idle_release_after(PlayerState::Playing, false), None);
        assert_eq!(
            idle_release_after(PlayerState::Playing, true),
            Some(STOPPED_RELEASE_AFTER)
        );
        assert_eq!(
            idle_release_after(PlayerState::Paused, false),
            Some(PAUSED_RELEASE_AFTER)
        );
        assert_eq!(
            idle_release_after(PlayerState::Paused, true),
            Some(STOPPED_RELEASE_AFTER)
        );
        assert_eq!(
            idle_release_after(PlayerState::Stopped, true),
            Some(STOPPED_RELEASE_AFTER)
        );
    }

    #[test]
    fn test_player_does_not_open_device_until_played() {
        let mut player = Player::new().unwrap();
        assert!(player.output.is_none());
        player.play();
        player.pause();
        player.release_if_idle();
        assert!(player.output.is_none());
    }

    #[test]
    #[ignore] // Requires audio output device
    fn test_player_creation() {
        let player = Player::new();
        assert!(player.is_ok());

        let player = player.unwrap();
        assert_eq!(player.state(), PlayerState::Stopped);
        assert_eq!(player.volume(), 1.0);
    }
}
