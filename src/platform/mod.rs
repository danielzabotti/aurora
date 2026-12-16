#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub use linux::*;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(target_os = "windows")]
pub use windows::*;

/// `NSWindowCollectionBehavior` bitmask for the macOS overlay window:
/// - `1 << 0` (`CanJoinAllSpaces`): stay visible across all Spaces.
/// - `1 << 3` (`Transient`): float in Spaces and hide during Mission Control / Exposé so a
///   full-screen `NSStatusWindowLevel` window never blanks out Spaces-bar Desktop previews
///   (must never use `Stationary` `1 << 4` or `Managed` `1 << 2`).
/// - `1 << 6` (`IgnoresCycle`): exclude from Cmd+` window cycling.
/// - `1 << 8` (`FullScreenAuxiliary`): allow displaying alongside full-screen apps.
/// - `1 << 12` (`FullScreenDisallowsTiling`): prevent Split View tiling.
#[allow(dead_code)]
pub(crate) const MACOS_OVERLAY_COLLECTION_BEHAVIOR: usize =
    (1 << 0) | (1 << 3) | (1 << 6) | (1 << 8) | (1 << 12);
