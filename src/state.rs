use crate::config::{
    clamp_glow, clamp_height, clamp_width, Placement, UserConfig, DEFAULT_GLOW_SCALE,
    DEFAULT_HEIGHT_SCALE, DEFAULT_WIDTH_SCALE,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisualState {
    Idle,
    Active,
    Synthesis,
    Intervention,
}

impl VisualState {
    pub fn label(self) -> &'static str {
        match self {
            VisualState::Idle => "HEALTHY // IDLE",
            VisualState::Active => "PROCESSING // ACTIVE",
            VisualState::Synthesis => "MULTI-AGENT // SYNTHESIS",
            VisualState::Intervention => "INTERVENTION REQUIRED",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Idle,
    Running,
    Intervention,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuroraEvent {
    pub harness: String,
    pub session_id: String,
    pub status: SessionStatus,
    #[serde(default)]
    pub subagent_count: u32,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub is_error: bool,
    #[serde(default)]
    pub pulse: bool,
    #[serde(default)]
    pub decay_secs: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct SessionInfo {
    pub harness: String,
    pub session_id: String,
    pub status: SessionStatus,
    pub subagent_count: u32,
    pub label: String,
    pub is_error: bool,
    pub decay_after: Option<Duration>,
    pub last_event_at: Instant,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionSnapshot {
    pub key: String,
    pub harness: String,
    pub session_id: String,
    pub status: SessionStatus,
    pub subagent_count: u32,
    pub label: String,
    pub age_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusSnapshot {
    pub visual_state: VisualState,
    pub hud_enabled: bool,
    pub spectrum_enabled: bool,
    pub placement: Placement,
    pub demo_mode: bool,
    pub idle_level: f32,
    pub width_pct: u32,
    pub height_pct: u32,
    pub glow_pct: u32,
    pub config_open: bool,
    pub active_agents: u32,
    pub active_sessions: u32,
    pub total_sessions: usize,
    pub primary_detail: String,
    pub sessions: Vec<SessionSnapshot>,
}

#[derive(Debug, Clone, Copy)]
pub struct TargetVisualParams {
    pub state: VisualState,
    pub color_a: [f32; 3],
    pub color_b: [f32; 3],
    pub color_crest: [f32; 3],
    pub wave_height: f32,
    pub wave_speed: f32,
    pub pillar_strength: f32,
    pub horizontal_spread: f32,
    pub attention_pulse: f32,
    pub alpha_scale: f32,
    pub idle_level: f32,
}

fn hex_rgb(hex: u32) -> [f32; 3] {
    [
        ((hex >> 16) & 0xFF) as f32 / 255.0,
        ((hex >> 8) & 0xFF) as f32 / 255.0,
        (hex & 0xFF) as f32 / 255.0,
    ]
}

pub struct AuroraStore {
    pub sessions: HashMap<String, SessionInfo>,
    pub hud_enabled: bool,
    pub spectrum_enabled: bool,
    pub placement: Placement,
    pub demo_mode: bool,
    pub demo_started_at: Instant,
    pub idle_dim_after: Duration,
    pub stale_running_after: Duration,
    pub error_decay_after: Duration,
    pub last_activity_at: Instant,
    pub pulse_energy: f32,
    pub width_scale: f32,
    pub height_scale: f32,
    pub glow_scale: f32,
    pub config_open: bool,
    pub quit_requested: bool,
}

impl AuroraStore {
    pub fn new(hud_enabled: bool, demo_mode: bool, idle_dim_secs: u64) -> Self {
        let now = Instant::now();
        Self {
            sessions: HashMap::new(),
            hud_enabled,
            spectrum_enabled: false,
            placement: Placement::Bottom,
            demo_mode,
            demo_started_at: now,
            idle_dim_after: Duration::from_secs(idle_dim_secs),
            stale_running_after: Duration::from_secs(180),
            error_decay_after: Duration::from_secs(45),
            last_activity_at: now,
            pulse_energy: 0.0,
            width_scale: DEFAULT_WIDTH_SCALE,
            height_scale: DEFAULT_HEIGHT_SCALE,
            glow_scale: DEFAULT_GLOW_SCALE,
            config_open: false,
            quit_requested: false,
        }
    }

    pub fn from_config(cfg: &UserConfig, demo_mode: bool, config_open: bool) -> Self {
        let mut s = Self::new(cfg.hud_enabled, demo_mode, cfg.idle_dim_secs);
        s.spectrum_enabled = cfg.spectrum_enabled;
        s.placement = cfg.placement;
        s.width_scale = clamp_width(cfg.width_scale);
        s.height_scale = clamp_height(cfg.height_scale);
        s.glow_scale = clamp_glow(cfg.glow_scale);
        s.config_open = config_open;
        s
    }

    pub fn set_dimensions(&mut self, width_scale: Option<f32>, height_scale: Option<f32>) {
        if let Some(w) = width_scale {
            self.width_scale = clamp_width(w);
        }
        if let Some(h) = height_scale {
            self.height_scale = clamp_height(h);
        }
        self.last_activity_at = Instant::now();
    }

    pub fn set_glow(&mut self, glow_scale: f32) {
        self.glow_scale = clamp_glow(glow_scale);
        self.last_activity_at = Instant::now();
    }

    pub fn reset_dimensions(&mut self) {
        self.width_scale = DEFAULT_WIDTH_SCALE;
        self.height_scale = DEFAULT_HEIGHT_SCALE;
        self.glow_scale = DEFAULT_GLOW_SCALE;
        self.last_activity_at = Instant::now();
    }

    pub fn to_user_config(&self) -> UserConfig {
        UserConfig {
            width_scale: self.width_scale,
            height_scale: self.height_scale,
            glow_scale: self.glow_scale,
            hud_enabled: self.hud_enabled,
            spectrum_enabled: self.spectrum_enabled,
            placement: self.placement,
            idle_dim_secs: self.idle_dim_after.as_secs(),
        }
    }

    pub fn save_config(&self) {
        let _ = self.to_user_config().save();
    }

    pub fn apply_event(&mut self, ev: AuroraEvent) {
        self.apply_event_at(ev, Instant::now());
    }

    pub fn apply_event_at(&mut self, ev: AuroraEvent, now: Instant) {
        let key = format!("{}:{}", ev.harness, ev.session_id);

        // Protect fresh end-of-turn feedback Intervention against trailing unpulsed Idle events
        // (e.g., Stop hook or conversation_summaries.db arriving right after PLANNER_RESPONSE).
        if ev.status == SessionStatus::Idle && !ev.pulse {
            if let Some(existing) = self.sessions.get(&key) {
                if existing.status == SessionStatus::Intervention
                    && !existing.is_error
                    && existing.decay_after.is_some()
                    && now.saturating_duration_since(existing.last_event_at)
                        < Duration::from_secs(5)
                {
                    return;
                }
            }
        }

        let should_pulse = ev.pulse || ev.status != SessionStatus::Idle;
        if ev.status != SessionStatus::Idle || ev.pulse {
            self.last_activity_at = now;
        } else if !self.sessions.contains_key(&key) {
            // New session discovered -> briefly show soft emerald wave before dimming.
            self.last_activity_at = now;
        }

        if should_pulse {
            self.pulse_trigger(0.28);
        }

        let decay_after = if let Some(secs) = ev.decay_secs {
            Some(Duration::from_secs(secs))
        } else if ev.status == SessionStatus::Intervention && ev.is_error {
            Some(self.error_decay_after)
        } else {
            None
        };

        self.sessions.insert(
            key,
            SessionInfo {
                harness: ev.harness,
                session_id: ev.session_id,
                status: ev.status,
                subagent_count: if ev.status == SessionStatus::Idle {
                    0
                } else {
                    ev.subagent_count
                },
                label: ev.label,
                is_error: ev.is_error,
                decay_after,
                last_event_at: now,
            },
        );
    }

    pub fn pulse_trigger(&mut self, amount: f32) {
        self.pulse_energy = (self.pulse_energy + amount).min(0.55);
    }

    pub fn touch_running_session(&mut self, harness: &str, session_id: &str) -> bool {
        self.touch_running_session_at(harness, session_id, Instant::now())
    }

    pub fn touch_running_session_at(
        &mut self,
        harness: &str,
        session_id: &str,
        now: Instant,
    ) -> bool {
        let key = format!("{harness}:{session_id}");
        if let Some(sess) = self.sessions.get_mut(&key) {
            if sess.status == SessionStatus::Running {
                sess.last_event_at = now;
                self.last_activity_at = now;
                return true;
            }
        }
        false
    }

    pub fn step_decay(&mut self, dt: f32, now: Instant) {
        self.pulse_energy = (self.pulse_energy - dt * 0.75).max(0.0);

        for sess in self.sessions.values_mut() {
            let age = now.saturating_duration_since(sess.last_event_at);
            if sess.status == SessionStatus::Running && age >= self.stale_running_after {
                sess.status = SessionStatus::Idle;
                sess.subagent_count = 0;
            } else if sess.status == SessionStatus::Intervention {
                if let Some(limit) = sess.decay_after {
                    if age >= limit {
                        sess.status = SessionStatus::Idle;
                        sess.is_error = false;
                        sess.decay_after = None;
                        sess.subagent_count = 0;
                    }
                }
            }
        }
    }

    pub fn resolve_visual(&self, now: Instant) -> TargetVisualParams {
        if self.demo_mode {
            let elapsed = now
                .saturating_duration_since(self.demo_started_at)
                .as_secs_f32();
            // 5 phases of 5.5s each: Idle (full), Active, Synthesis, Intervention, Idle (dimmed 2px)
            let phase = ((elapsed / 5.5) as usize) % 5;
            return match phase {
                0 => self.params_for(VisualState::Idle, 1.0),
                1 => self.params_for(VisualState::Active, 1.0),
                2 => self.params_for(VisualState::Synthesis, 1.0),
                3 => self.params_for(VisualState::Intervention, 1.0),
                _ => self.params_for(VisualState::Idle, 0.12),
            };
        }

        let (state, _, _) = self.aggregate_state();
        let idle_level = if state == VisualState::Idle && !self.config_open {
            let inactive_for = now.saturating_duration_since(self.last_activity_at);
            if inactive_for >= self.idle_dim_after {
                0.12
            } else {
                1.0
            }
        } else {
            1.0
        };

        self.params_for(state, idle_level)
    }

    pub fn aggregate_state(&self) -> (VisualState, u32, String) {
        let mut has_intervention = false;
        let mut intervention_detail = String::new();
        let mut total_active_agents: u32 = 0;
        let mut active_labels: Vec<String> = Vec::new();

        for sess in self.sessions.values() {
            match sess.status {
                SessionStatus::Intervention => {
                    has_intervention = true;
                    if intervention_detail.is_empty() {
                        intervention_detail = if sess.label.is_empty() {
                            sess.harness.to_uppercase()
                        } else {
                            format!("{} // {}", sess.harness.to_uppercase(), sess.label)
                        };
                    }
                }
                SessionStatus::Running => {
                    total_active_agents += 1 + sess.subagent_count;
                    let item = if sess.label.is_empty() {
                        sess.harness.to_uppercase()
                    } else {
                        format!("{}:{}", sess.harness.to_uppercase(), sess.label)
                    };
                    active_labels.push(item);
                }
                SessionStatus::Idle => {}
            }
        }

        if has_intervention {
            return (
                VisualState::Intervention,
                total_active_agents.max(1),
                intervention_detail,
            );
        }

        if total_active_agents >= 2 {
            let detail = if active_labels.is_empty() {
                format!("{total_active_agents} AGENTS")
            } else {
                active_labels
                    .into_iter()
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" + ")
            };
            return (VisualState::Synthesis, total_active_agents, detail);
        }

        if total_active_agents == 1 {
            let detail = active_labels
                .into_iter()
                .next()
                .unwrap_or_else(|| "AGENT".to_string());
            return (VisualState::Active, 1, detail);
        }

        let detail = if self.sessions.is_empty() {
            "LISTENING".to_string()
        } else {
            format!("{} CONNECTED", self.sessions.len())
        };
        (VisualState::Idle, 0, detail)
    }

    fn params_for(&self, state: VisualState, idle_level: f32) -> TargetVisualParams {
        match state {
            VisualState::Idle => {
                // Smoothly blend between soft emerald wave (idle_level=1.0) and 2px resting shimmer (idle_level=0.12)
                let wave_height = 0.03 + 0.37 * idle_level;
                let alpha_scale = 0.42 + 0.43 * idle_level;
                let spread = 0.42 - 0.16 * (1.0 - idle_level);
                TargetVisualParams {
                    state,
                    color_a: hex_rgb(0x00F5A0),
                    color_b: hex_rgb(0x059669),
                    color_crest: hex_rgb(0xA7F3D0),
                    wave_height,
                    wave_speed: 0.32,
                    pillar_strength: 0.0,
                    horizontal_spread: spread,
                    attention_pulse: 0.0,
                    alpha_scale,
                    idle_level,
                }
            }
            VisualState::Active => TargetVisualParams {
                state,
                color_a: hex_rgb(0x00F5D4),
                color_b: hex_rgb(0x00BBF9),
                color_crest: hex_rgb(0x60A5FA),
                wave_height: 0.54,
                wave_speed: 0.68,
                pillar_strength: 0.16,
                horizontal_spread: 0.34,
                attention_pulse: 0.0,
                alpha_scale: 0.94,
                idle_level: 1.0,
            },
            VisualState::Synthesis => TargetVisualParams {
                state,
                color_a: hex_rgb(0x4F46E5),
                color_b: hex_rgb(0xEC4899),
                color_crest: hex_rgb(0xC084FC),
                wave_height: 0.72,
                wave_speed: 0.88,
                pillar_strength: 1.0,
                horizontal_spread: 0.36,
                attention_pulse: 0.0,
                alpha_scale: 0.98,
                idle_level: 1.0,
            },
            VisualState::Intervention => TargetVisualParams {
                state,
                color_a: hex_rgb(0xF97316),
                color_b: hex_rgb(0xFACC15),
                color_crest: hex_rgb(0xFEF08A),
                wave_height: 0.56,
                wave_speed: 0.58,
                pillar_strength: 0.08,
                horizontal_spread: 0.33,
                attention_pulse: 1.0,
                alpha_scale: 0.96,
                idle_level: 1.0,
            },
        }
    }

    pub fn snapshot(&self, now: Instant) -> StatusSnapshot {
        let params = self.resolve_visual(now);
        let (_, active_agents, primary_detail) = self.aggregate_state();
        let active_sessions = self
            .sessions
            .values()
            .filter(|s| s.status != SessionStatus::Idle)
            .count() as u32;

        let mut sessions: Vec<SessionSnapshot> = self
            .sessions
            .iter()
            .map(|(k, s)| SessionSnapshot {
                key: k.clone(),
                harness: s.harness.clone(),
                session_id: s.session_id.clone(),
                status: s.status,
                subagent_count: s.subagent_count,
                label: s.label.clone(),
                age_secs: now.saturating_duration_since(s.last_event_at).as_secs(),
            })
            .collect();
        sessions.sort_by_key(|s| s.age_secs);

        StatusSnapshot {
            visual_state: params.state,
            hud_enabled: self.hud_enabled,
            spectrum_enabled: self.spectrum_enabled,
            placement: self.placement,
            demo_mode: self.demo_mode,
            idle_level: params.idle_level,
            width_pct: (self.width_scale * 100.0).round() as u32,
            height_pct: (self.height_scale * 100.0).round() as u32,
            glow_pct: (self.glow_scale * 100.0).round() as u32,
            config_open: self.config_open,
            active_agents: if self.demo_mode {
                match params.state {
                    VisualState::Synthesis => 4,
                    VisualState::Active | VisualState::Intervention => 1,
                    VisualState::Idle => 0,
                }
            } else {
                active_agents
            },
            active_sessions,
            total_sessions: self.sessions.len(),
            primary_detail: if self.demo_mode {
                "DEMO_SHOWCASE".to_string()
            } else {
                primary_detail
            },
            sessions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(harness: &str, id: &str, status: SessionStatus, subagents: u32) -> AuroraEvent {
        AuroraEvent {
            harness: harness.to_string(),
            session_id: id.to_string(),
            status,
            subagent_count: subagents,
            label: "test".to_string(),
            is_error: false,
            pulse: true,
            decay_secs: None,
        }
    }

    #[test]
    fn resolves_priority_and_multi_agent_synthesis() {
        let mut store = AuroraStore::new(false, false, 20);
        let t0 = Instant::now();

        assert_eq!(store.resolve_visual(t0).state, VisualState::Idle);

        // Single active agent -> Active
        store.apply_event_at(ev("antigravity", "s1", SessionStatus::Running, 0), t0);
        assert_eq!(store.resolve_visual(t0).state, VisualState::Active);

        // Second running session -> Synthesis
        store.apply_event_at(ev("claude", "c1", SessionStatus::Running, 0), t0);
        assert_eq!(store.resolve_visual(t0).state, VisualState::Synthesis);

        // Intervention overrides everything
        store.apply_event_at(ev("claude", "c1", SessionStatus::Intervention, 0), t0);
        assert_eq!(store.resolve_visual(t0).state, VisualState::Intervention);

        // Clear intervention -> back to Active (s1 still running)
        store.apply_event_at(ev("claude", "c1", SessionStatus::Idle, 0), t0);
        assert_eq!(store.resolve_visual(t0).state, VisualState::Active);

        // Subagents on a single session also trigger Synthesis
        store.apply_event_at(ev("antigravity", "s1", SessionStatus::Running, 2), t0);
        assert_eq!(store.resolve_visual(t0).state, VisualState::Synthesis);
    }

    #[test]
    fn dims_to_2px_shimmer_after_inactivity() {
        let mut store = AuroraStore::new(false, false, 20);
        let t0 = Instant::now();

        store.apply_event_at(ev("antigravity", "s1", SessionStatus::Idle, 0), t0);
        let active_idle = store.resolve_visual(t0 + Duration::from_secs(5));
        assert_eq!(active_idle.state, VisualState::Idle);
        assert!((active_idle.idle_level - 1.0).abs() < 0.001);

        let dimmed_idle = store.resolve_visual(t0 + Duration::from_secs(21));
        assert_eq!(dimmed_idle.state, VisualState::Idle);
        assert!((dimmed_idle.idle_level - 0.12).abs() < 0.001);
        assert!(dimmed_idle.wave_height < 0.10);
    }

    #[test]
    fn config_open_prevents_idle_dim_and_clamps_dimensions() {
        let mut store = AuroraStore::new(false, false, 20);
        let t0 = Instant::now();
        store.set_dimensions(Some(2.0), Some(0.05));
        assert!((store.width_scale - 1.0).abs() < 1e-6);
        assert!((store.height_scale - 0.20).abs() < 1e-6);

        store.config_open = true;
        let vis = store.resolve_visual(t0 + Duration::from_secs(60));
        assert!((vis.idle_level - 1.0).abs() < 1e-6);

        let snap = store.snapshot(t0);
        assert_eq!(snap.width_pct, 100);
        assert_eq!(snap.height_pct, 20);
        assert!(snap.config_open);

        store.reset_dimensions();
        let snap2 = store.snapshot(t0);
        assert_eq!(snap2.width_pct, 70);
        assert_eq!(snap2.height_pct, 100);
    }

    #[test]
    fn blocking_intervention_persists_until_explicit_clear() {
        let mut store = AuroraStore::new(false, false, 20);
        let t0 = Instant::now();

        store.apply_event_at(
            AuroraEvent {
                harness: "antigravity".to_string(),
                session_id: "s1".to_string(),
                status: SessionStatus::Intervention,
                subagent_count: 0,
                label: "COMMAND APPROVAL".to_string(),
                is_error: false,
                pulse: true,
                decay_secs: None,
            },
            t0,
        );

        store.step_decay(1.0, t0 + Duration::from_secs(45));
        assert_eq!(
            store.resolve_visual(t0 + Duration::from_secs(45)).state,
            VisualState::Intervention
        );

        store.step_decay(1.0, t0 + Duration::from_secs(180));
        assert_eq!(
            store.resolve_visual(t0 + Duration::from_secs(180)).state,
            VisualState::Intervention
        );

        store.apply_event_at(
            ev("antigravity", "s1", SessionStatus::Running, 0),
            t0 + Duration::from_secs(181),
        );
        assert_eq!(
            store.resolve_visual(t0 + Duration::from_secs(181)).state,
            VisualState::Active
        );
    }

    #[test]
    fn feedback_intervention_survives_trailing_idle_and_decays_after_timeout() {
        let mut store = AuroraStore::new(false, false, 20);
        let t0 = Instant::now();

        store.apply_event_at(
            AuroraEvent {
                harness: "antigravity".to_string(),
                session_id: "s1".to_string(),
                status: SessionStatus::Intervention,
                subagent_count: 0,
                label: "AWAITING FEEDBACK".to_string(),
                is_error: false,
                pulse: true,
                decay_secs: Some(300),
            },
            t0,
        );

        // Trailing unpulsed Idle within 5s must NOT overwrite feedback Intervention.
        store.apply_event_at(
            AuroraEvent {
                harness: "antigravity".to_string(),
                session_id: "s1".to_string(),
                status: SessionStatus::Idle,
                subagent_count: 0,
                label: "READY".to_string(),
                is_error: false,
                pulse: false,
                decay_secs: None,
            },
            t0 + Duration::from_secs(2),
        );
        assert_eq!(
            store.resolve_visual(t0 + Duration::from_secs(2)).state,
            VisualState::Intervention
        );

        // Still Intervention before 300s
        store.step_decay(1.0, t0 + Duration::from_secs(120));
        assert_eq!(
            store.resolve_visual(t0 + Duration::from_secs(120)).state,
            VisualState::Intervention
        );

        // Decays to Idle after 300s
        store.step_decay(1.0, t0 + Duration::from_secs(300));
        assert_eq!(
            store.resolve_visual(t0 + Duration::from_secs(300)).state,
            VisualState::Idle
        );

        // Also clears immediately on Running
        store.apply_event_at(
            AuroraEvent {
                harness: "antigravity".to_string(),
                session_id: "s1".to_string(),
                status: SessionStatus::Intervention,
                subagent_count: 0,
                label: "AWAITING FEEDBACK".to_string(),
                is_error: false,
                pulse: true,
                decay_secs: Some(300),
            },
            t0 + Duration::from_secs(310),
        );
        store.apply_event_at(
            ev("antigravity", "s1", SessionStatus::Running, 0),
            t0 + Duration::from_secs(311),
        );
        assert_eq!(
            store.resolve_visual(t0 + Duration::from_secs(311)).state,
            VisualState::Active
        );
    }

    #[test]
    fn running_session_heartbeat_prevents_stale_expiry() {
        let mut store = AuroraStore::new(false, false, 20);
        let t0 = Instant::now();
        store.apply_event_at(ev("antigravity", "bg1", SessionStatus::Running, 0), t0);

        for step in (30..=600).step_by(30) {
            let now = t0 + Duration::from_secs(step);
            store.step_decay(1.0, now);
            assert!(store.touch_running_session_at("antigravity", "bg1", now));
            assert_eq!(store.resolve_visual(now).state, VisualState::Active);
        }

        // Still active before 180s after last heartbeat
        let almost = t0 + Duration::from_secs(600 + 179);
        store.step_decay(1.0, almost);
        assert_eq!(store.resolve_visual(almost).state, VisualState::Active);

        // Expires once heartbeats stop for 180s
        let expired = t0 + Duration::from_secs(600 + 180);
        store.step_decay(1.0, expired);
        assert_eq!(store.resolve_visual(expired).state, VisualState::Idle);
    }
}
