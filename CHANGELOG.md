# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Fork of ncspot to create ncytm (YouTube Music client)
- Updated documentation and branding for ncytm
- Radio/similar tracks feature using YouTube Music's automix functionality
  - Get similar tracks for any song, album, or playlist
  - Uses YouTube Music's "next" API endpoint for generating radio playlists
- Draw cover art directly in supported terminals using terminal image protocols
  (Kitty, iTerm2, Sixel), falling back to block rendering when unsupported.
  Focus the cover view with <kbd>F8</kbd> (`:focus cover`). Inside tmux, cover
  art is hidden while ncytm's pane or session is not on screen, and redrawn
  cleanly when it becomes visible again
- Optional floating album-art thumbnail near the statusbar, enabled with the
  `status_cover` config key (size configurable via `status_cover_size`).
  Requires a graphics-capable terminal (Kitty or iTerm2)
- Release the audio output device when idle: it is opened only when playing,
  closed ~2s after playback stops and after 30s of being paused. Resuming a
  long pause reopens the device and continues from the same position

### Changed

- Renamed project from ncspot to ncytm
- Updated all documentation to reflect YouTube Music focus
- Updated CI configuration and dependencies
- Added husky pre-commit hooks for code quality

---

## Previous ncspot Changelog

*The changelog below documents changes from the original ncspot project prior to this fork.*

## [1.3.3] - ncspot

### Fixed

- Fix crashing when attempting to add a song to a playlist
- Fix incorrect shuffle order after appending a track while shuffle is enabled
- Fix token generation issues after Spotify API changes

### Added

- **Added new Vim motions** for moving to the top/bottom of a page (`g` and `G`)

## [1.3.2] - ncspot

### Fixed

- Playlist retrieval crashing when list contains podcast episodes
- Crash when shifting a song by an amount greater than the queue's length
- Crash when displaying songs that do not have an (available) artist
- Playback broken due to Spotify API change

## [1.3.1] - ncspot

### Fixed

- Bug preventing any type of playback due to spotify API changes.
- Bug preventing retrieval of new song metadata from spotify.

## [1.3.0] - ncspot

### Added

- Automatically find free port for OAuth2 login flow

### Fixed

- Skip unplayable tracks
- Queue UI correctly plays a track when clicking on an already selected item

*For full ncspot changelog history, see [ncspot releases](https://github.com/hrkfdn/ncspot/releases)*
