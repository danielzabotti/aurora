use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

pub const DEFAULT_WIDTH_SCALE: f32 = 0.70;
pub const MIN_WIDTH_SCALE: f32 = 0.15;
pub const MAX_WIDTH_SCALE: f32 = 1.00;

pub const DEFAULT_HEIGHT_SCALE: f32 = 1.00;
pub const MIN_HEIGHT_SCALE: f32 = 0.20;
pub const MAX_HEIGHT_SCALE: f32 = 2.00;

pub const DEFAULT_GLOW_SCALE: f32 = 1.00;
pub const MIN_GLOW_SCALE: f32 = 0.00;
pub const MAX_GLOW_SCALE: f32 = 2.00;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl Placement {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "bottom" => Some(Placement::Bottom),
            "top" => Some(Placement::Top),
            "left" => Some(Placement::Left),
            "right" => Some(Placement::Right),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Placement::Bottom => "bottom",
            Placement::Top => "top",
            Placement::Left => "left",
            Placement::Right => "right",
        }
    }

    pub fn shader_code(self) -> f32 {
        match self {
            Placement::Bottom => 0.0,
            Placement::Top => 1.0,
            Placement::Left => 2.0,
            Placement::Right => 3.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UserConfig {
    pub width_scale: f32,
    pub height_scale: f32,
    pub glow_scale: f32,
    pub hud_enabled: bool,
    pub spectrum_enabled: bool,
    pub placement: Placement,
    pub idle_dim_secs: u64,
}

impl Default for UserConfig {
    fn default() -> Self {
        Self {
            width_scale: DEFAULT_WIDTH_SCALE,
            height_scale: DEFAULT_HEIGHT_SCALE,
            glow_scale: DEFAULT_GLOW_SCALE,
            hud_enabled: false,
            spectrum_enabled: false,
            placement: Placement::Bottom,
            idle_dim_secs: 20,
        }
    }
}

impl UserConfig {
    pub fn clamped(mut self) -> Self {
        self.width_scale = clamp_width(self.width_scale);
        self.height_scale = clamp_height(self.height_scale);
        self.glow_scale = clamp_glow(self.glow_scale);
        self
    }

    pub fn config_path() -> Option<PathBuf> {
        #[cfg(unix)]
        {
            dirs::home_dir().map(|h| h.join(".config").join("aurora").join("config.json"))
        }
        #[cfg(windows)]
        {
            dirs::config_dir().map(|d| d.join("aurora").join("config.json"))
        }
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(&raw)
            .unwrap_or_default()
            .clamped()
    }

    pub fn save(&self) -> Result<(), String> {
        let path =
            Self::config_path().ok_or_else(|| "cannot determine config directory".to_string())?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let cloned = self.clone().clamped();
        let json = serde_json::to_string_pretty(&cloned).map_err(|e| e.to_string())?;
        fs::write(&path, format!("{json}\n")).map_err(|e| e.to_string())?;
        Ok(())
    }
}

pub fn clamp_width(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(MIN_WIDTH_SCALE, MAX_WIDTH_SCALE)
    } else {
        DEFAULT_WIDTH_SCALE
    }
}

pub fn clamp_height(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(MIN_HEIGHT_SCALE, MAX_HEIGHT_SCALE)
    } else {
        DEFAULT_HEIGHT_SCALE
    }
}

pub fn clamp_glow(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(MIN_GLOW_SCALE, MAX_GLOW_SCALE)
    } else {
        DEFAULT_GLOW_SCALE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_values_and_roundtrips_json() {
        let cfg = UserConfig {
            width_scale: 2.5,
            height_scale: 0.01,
            glow_scale: 4.0,
            hud_enabled: true,
            spectrum_enabled: true,
            placement: Placement::Left,
            idle_dim_secs: 30,
        }
        .clamped();
        assert!((cfg.width_scale - MAX_WIDTH_SCALE).abs() < 1e-6);
        assert!((cfg.height_scale - MIN_HEIGHT_SCALE).abs() < 1e-6);
        assert!((cfg.glow_scale - MAX_GLOW_SCALE).abs() < 1e-6);
        assert_eq!(Placement::parse("TOP"), Some(Placement::Top));

        let json = serde_json::to_string(&cfg).unwrap();
        let parsed = serde_json::from_str::<UserConfig>(&json).unwrap().clamped();
        assert_eq!(parsed, cfg);

        // Legacy config JSON without glow_scale defaults to 1.0
        let legacy = r#"{"width_scale":0.6,"height_scale":0.8,"hud_enabled":false,"spectrum_enabled":false,"placement":"right","idle_dim_secs":20}"#;
        let parsed_legacy = serde_json::from_str::<UserConfig>(legacy)
            .unwrap()
            .clamped();
        assert!((parsed_legacy.glow_scale - DEFAULT_GLOW_SCALE).abs() < 1e-6);
    }
}
