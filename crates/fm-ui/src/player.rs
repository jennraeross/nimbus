//! In-app audio playback through rodio. One track plays at a time; the preview card offers
//! Play/Pause and Stop, and playback stops when the app closes.

use std::path::{Path, PathBuf};

use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player};

/// One audio player shared by Quick Look and the preview card.
#[derive(Default)]
pub struct AudioPlayer {
    stream: Option<MixerDeviceSink>,
    player: Option<Player>,
    path: Option<PathBuf>,
    error: Option<String>,
}

impl AudioPlayer {
    /// A player with no track loaded and no audio device opened yet.
    pub fn new() -> Self {
        AudioPlayer::default()
    }

    /// The path of the loaded track, even after it has finished playing.
    pub fn loaded_path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Whether this path is loaded and still has sound to play.
    pub fn is_current(&self, path: &Path) -> bool {
        self.path.as_deref() == Some(path)
            && self.player.as_ref().is_some_and(|player| !player.empty())
    }

    /// Whether this path is loaded and paused.
    pub fn is_paused(&self, path: &Path) -> bool {
        self.is_current(path)
            && self
                .player
                .as_ref()
                .is_some_and(|player| player.is_paused())
    }

    /// Whether this path is loaded and playing.
    pub fn is_playing(&self, path: &Path) -> bool {
        self.is_current(path)
            && self
                .player
                .as_ref()
                .is_some_and(|player| !player.is_paused())
    }

    /// Playback position in milliseconds for the loaded path.
    pub fn position_ms(&self, path: &Path) -> Option<u64> {
        if self.path.as_deref() != Some(path) {
            return None;
        }
        self.player
            .as_ref()
            .map(|player| player.get_pos().as_millis() as u64)
    }

    /// The last playback error, if any.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Starts `path`, or pauses or resumes it when it is already loaded.
    pub fn toggle(&mut self, path: &Path) -> Result<(), String> {
        self.error = None;
        if self.path.as_deref() == Some(path)
            && let Some(player) = &self.player
            && !player.empty()
        {
            if player.is_paused() {
                player.play();
            } else {
                player.pause();
            }
            return Ok(());
        }
        self.play(path)
    }

    /// Stops the current track and plays `path` from the start.
    pub fn play(&mut self, path: &Path) -> Result<(), String> {
        self.error = None;
        let result = self.start(path);
        if let Err(message) = &result {
            self.error = Some(message.clone());
        }
        result
    }

    fn start(&mut self, path: &Path) -> Result<(), String> {
        let file = std::fs::File::open(path)
            .map_err(|err| format!("Could not open the audio file: {err}"))?;
        let source = Decoder::try_from(file)
            .map_err(|err| format!("Could not decode the audio file: {err}"))?;
        if self.stream.is_none() {
            let stream = DeviceSinkBuilder::open_default_sink()
                .map_err(|err| format!("No audio output: {err}"))?;
            self.stream = Some(stream);
        }
        self.stop();
        let stream = self
            .stream
            .as_ref()
            .ok_or_else(|| "No audio output".to_string())?;
        let player = Player::connect_new(stream.mixer());
        player.append(source);
        self.player = Some(player);
        self.path = Some(path.to_path_buf());
        Ok(())
    }

    /// Stops playback and unloads the track.
    pub fn stop(&mut self) {
        if let Some(player) = &self.player {
            player.stop();
        }
        self.player = None;
        self.path = None;
    }

    /// Clears the loaded track once it has played to the end.
    pub fn refresh(&mut self) {
        if self.player.as_ref().is_some_and(|player| player.empty()) {
            self.player = None;
            self.path = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_player_has_no_track() {
        let player = AudioPlayer::new();
        assert!(player.loaded_path().is_none());
        assert!(!player.is_current(Path::new("/tmp/song.mp3")));
        assert!(player.position_ms(Path::new("/tmp/song.mp3")).is_none());
        assert!(player.error().is_none());
    }

    #[test]
    fn a_missing_audio_file_is_a_clean_error() {
        let dir = tempfile::tempdir().expect("temp");
        let mut player = AudioPlayer::new();
        let result = player.toggle(&dir.path().join("missing.mp3"));
        assert!(result.is_err());
        assert!(player.error().is_some());
        assert!(player.loaded_path().is_none());
    }

    #[test]
    fn stopping_clears_the_track() {
        let mut player = AudioPlayer::new();
        player.path = Some(PathBuf::from("/tmp/a.mp3"));
        player.stop();
        assert!(player.loaded_path().is_none());
    }
}
