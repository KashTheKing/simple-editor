//! The macOS half of the app: what `windows` calls do elsewhere, on Apple's frameworks (objc2).
//! Each file is one subsystem; the module that needs it calls it from a `#[cfg(target_os = "macos")]`
//! twin of its Windows function, so callers never see which system they are on.

pub mod input;
pub mod keys; // Command as ctrl, Control+click, how chords are shown
pub mod keychain;
pub mod proc;
pub mod window;
pub mod workspace;
pub mod camera; // cameras and their formats (AVFoundation)
pub mod screen; // displays, the windows on screen
pub mod image; // pictures through ImageIO
#[cfg(test)]
mod bundle_tests; // Info.plist against the code
#[cfg(test)]
mod words_tests; // no text names Windows, its programs or its keys
#[cfg(test)]
mod helpers_real; // our own add-on programs, installed from dist/helpers-mac (ignored)
pub mod sys; // sysctl, child priority, files open for writing
pub mod launch;
pub mod fonts; // the UI's fonts: SF, Menlo, the icon font
pub mod app; // quit, documents, the menu bar
pub mod dock_icon;
pub mod dialogs; // open / save panels
#[cfg(debug_assertions)]
pub mod probe; // SE_MAC_PROBE: windows checked from inside
#[cfg(debug_assertions)]
pub mod walk; // its steps by what is painted
#[macro_use]
pub mod addons; // hashing, unpacking and starting downloaded add-ons
#[cfg(test)]
mod addons_real; // every add-on installed and used for real (ignored: they download)
pub mod programs; // FFmpeg and yt-dlp: download, and the one that has what a feature needs
pub mod shellpath; // the login shell's PATH (a Finder launch has none of Homebrew, npm, ...)
pub mod access; // may we record the screen, the microphone, the camera
pub mod pixels; // CVPixelBuffer, VideoToolbox scaling
pub mod capturekit; // ScreenCaptureKit streams
pub mod voiceover; // a voiceover take through CoreAudio
#[cfg(test)]
pub mod main_test; // AppKit tests on a real main thread
pub mod hid; // one maker's HID devices (jog / shuttle controllers)
pub mod audio_out; // the players' output stream
pub mod power; // App Nap, sleep, memory pressure
