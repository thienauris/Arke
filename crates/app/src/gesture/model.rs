//! ported from GestureSign Go (owner's own project)
//! TEMPORARY minimal stand-in so gest-hook builds alone; the real model.rs (gest-model) replaces it.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default)]
pub struct Target {
    pub hwnd: isize,
    pub exe: String,
    pub title: String,
    pub class: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppRule {
    #[serde(default)]
    pub exe: String,
    #[serde(default, rename = "matchBy")]
    pub match_by: String,
    #[serde(default)]
    pub regex: bool,
    #[serde(default)]
    pub ignore: bool,
}

impl AppRule {
    pub fn matches(&self, t: &Target) -> bool {
        !self.exe.is_empty() && self.exe.trim().eq_ignore_ascii_case(t.exe.trim())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    pub enabled: bool,
    pub button: String,
    #[serde(rename = "showTrail")]
    pub show_trail: bool,
    #[serde(rename = "trailColor")]
    pub trail_color: String,
    #[serde(rename = "trailWidth")]
    pub trail_width: i32,
    #[serde(rename = "trailOpacity")]
    pub trail_opacity: i32,
    #[serde(rename = "initialTimeout")]
    pub initial_timeout: i32,
    #[serde(rename = "ignoreFullScreen")]
    pub ignore_full_screen: bool,
    pub apps: Vec<AppRule>,
}

impl Config {
    pub fn ignored_rules(&self) -> Vec<AppRule> {
        self.apps.iter().skip(1).filter(|r| r.ignore).cloned().collect()
    }
}
