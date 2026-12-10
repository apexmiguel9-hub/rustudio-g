use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Diagnostic config file name (ADB-accessible app-specific external dir preferred).
pub const DIAG_FILE_NAME: &str = "wgui_diag.txt";
/// Legacy compat file name.
pub const LEGACY_FILE_NAME: &str = "wgui_fx.txt";
/// Legacy env var (compat).
pub const LEGACY_ENV: &str = "RUSTUDIO_WGUI_FX";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FxFormatSel {
    Rgb10a2Unorm,
    Rgba16Float,
    Rgba8Unorm,
}

impl FxFormatSel {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "rgb10a2unorm" | "rgb10a2" | "10a2" => Some(Self::Rgb10a2Unorm),
            "rgba16float" | "rgba16f" | "rgba16" | "16f" => Some(Self::Rgba16Float),
            "rgba8unorm" | "rgba8" | "8unorm" => Some(Self::Rgba8Unorm),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rgb10a2Unorm => "Rgb10a2Unorm",
            Self::Rgba16Float => "Rgba16Float",
            Self::Rgba8Unorm => "Rgba8Unorm",
        }
    }
    pub fn to_wgpu(self) -> egui_wgpu::wgpu::TextureFormat {
        match self {
            Self::Rgb10a2Unorm => egui_wgpu::wgpu::TextureFormat::Rgb10a2Unorm,
            Self::Rgba16Float => egui_wgpu::wgpu::TextureFormat::Rgba16Float,
            Self::Rgba8Unorm => egui_wgpu::wgpu::TextureFormat::Rgba8Unorm,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Off,
    Error,
    Warn,
    Info,
    Debug,
}

/// Phase E2 diagnostic variant for the `world gui effects` pipeline only.
/// Default is B (current production behavior): fs_fx_gui + FX blend.
/// A/B/C/D are used to isolate fragment entry point vs blend state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldGuiEffectsVariant {
    /// A (control): fs + GUI blend (same combo as base "world gui")
    A,
    /// B (control/default): fs_fx_gui + FX blend (current behavior)
    B,
    /// C (experiment): fs_fx_gui + GUI blend
    C,
    /// D (experiment): fs + FX blend
    D,
}
impl WorldGuiEffectsVariant {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "a" | "variant_a" | "fs_gui" => Some(Self::A),
            "b" | "variant_b" | "fx_default" | "default" => Some(Self::B),
            "c" | "variant_c" | "fxfs_guiblend" => Some(Self::C),
            "d" | "variant_d" | "fs_fxblend" => Some(Self::D),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self { Self::A => "A", Self::B => "B", Self::C => "C", Self::D => "D" }
    }
    pub fn description(self) -> &'static str {
        match self {
            Self::A => "fs + GUI blend (control)",
            Self::B => "fs_fx_gui + FX blend (default/control)",
            Self::C => "fs_fx_gui + GUI blend (experiment)",
            Self::D => "fs + FX blend (experiment)",
        }
    }
}
impl LogLevel {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "0" => Some(Self::Off),
            "error" | "1" => Some(Self::Error),
            "warn" | "warning" | "2" => Some(Self::Warn),
            "info" | "3" => Some(Self::Info),
            "debug" | "trace" | "4" => Some(Self::Debug),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
        }
    }
    pub fn allows(self, msg: Self) -> bool {
        fn rank(l: LogLevel) -> u8 { match l { LogLevel::Off=>0, LogLevel::Error=>1, LogLevel::Warn=>2, LogLevel::Info=>3, LogLevel::Debug=>4 } }
        rank(self) >= rank(msg)
    }
}

#[derive(Clone, Debug)]
pub struct WguiDiagConfig {
    // metadata
    pub source: String,
    pub raw: String,
    pub warnings: Vec<String>,
    // startup (require restart/rebuild) - formats
    pub fx_format: FxFormatSel,
    pub scene_format: FxFormatSel,
    // startup - pipeline creation
    pub pipe_world_gui: bool,
    pub pipe_world_gui_surfaces: bool,
    pub pipe_world_gui_effects: bool,
    pub pipe_world_gui_surfaces_effects: bool,
    pub pipe_effects_strips: bool,
    pub pipe_effects_particles: bool,
    pub pipe_effects_sparkles: bool,
    pub pipe_effects_curve_add: bool,
    pub pipe_effects_curve_crazy: bool,
    pub pipe_effects_curve_modulate: bool,
    /// Phase E2: variant for `world gui effects` only (startup-only). Default B.
    pub world_gui_effects_variant: WorldGuiEffectsVariant,
    // dynamic (safe at frame boundary) - draw/use
    pub draw_world_gui_effects: bool,
    pub draw_effects_strips: bool,
    pub draw_effects_particles: bool,
    pub draw_effects_sparkles: bool,
    pub draw_effects_curve_add: bool,
    pub draw_effects_curve_crazy: bool,
    pub draw_effects_curve_modulate: bool,
    pub log_level: LogLevel,
    pub report_state: bool,
}

impl Default for WguiDiagConfig {
    fn default() -> Self {
        Self {
            source: "default".to_string(),
            raw: String::new(),
            warnings: Vec::new(),
            fx_format: FxFormatSel::Rgb10a2Unorm,
            scene_format: FxFormatSel::Rgb10a2Unorm,
            pipe_world_gui: true,
            pipe_world_gui_surfaces: true,
            pipe_world_gui_effects: true,
            pipe_world_gui_surfaces_effects: true,
            pipe_effects_strips: true,
            pipe_effects_particles: true,
            pipe_effects_sparkles: true,
            pipe_effects_curve_add: true,
            pipe_effects_curve_crazy: true,
            pipe_effects_curve_modulate: true,
            world_gui_effects_variant: WorldGuiEffectsVariant::B,
            draw_world_gui_effects: true,
            draw_effects_strips: true,
            draw_effects_particles: true,
            draw_effects_sparkles: true,
            draw_effects_curve_add: true,
            draw_effects_curve_crazy: true,
            draw_effects_curve_modulate: true,
            log_level: LogLevel::Info,
            report_state: false,
        }
    }
}

impl WguiDiagConfig {
    pub fn is_default_behavior(&self) -> bool {
        // raw may contain explicit defaults; behavior-default means all toggles default.
        let d = Self::default();
        self.fx_format == d.fx_format && self.scene_format == d.scene_format &&
        self.pipe_world_gui == d.pipe_world_gui && self.pipe_world_gui_surfaces == d.pipe_world_gui_surfaces &&
        self.pipe_world_gui_effects == d.pipe_world_gui_effects && self.pipe_world_gui_surfaces_effects == d.pipe_world_gui_surfaces_effects &&
        self.pipe_effects_strips == d.pipe_effects_strips && self.pipe_effects_particles == d.pipe_effects_particles &&
        self.pipe_effects_sparkles == d.pipe_effects_sparkles && self.pipe_effects_curve_add == d.pipe_effects_curve_add &&
        self.pipe_effects_curve_crazy == d.pipe_effects_curve_crazy && self.pipe_effects_curve_modulate == d.pipe_effects_curve_modulate &&
        self.world_gui_effects_variant == d.world_gui_effects_variant &&
        self.draw_world_gui_effects == d.draw_world_gui_effects && self.draw_effects_strips == d.draw_effects_strips &&
        self.draw_effects_particles == d.draw_effects_particles && self.draw_effects_sparkles == d.draw_effects_sparkles &&
        self.draw_effects_curve_add == d.draw_effects_curve_add && self.draw_effects_curve_crazy == d.draw_effects_curve_crazy &&
        self.draw_effects_curve_modulate == d.draw_effects_curve_modulate
    }

    pub fn effective_summary(&self) -> String {
        format!(
            "source={} raw={:?} fx_format={} scene_format={} pipes(gui={},gui_surfaces={},gui_effects={},surf_effects={},strips={},particles={},sparkles={},curve_add={},curve_crazy={},curve_modulate={}) gui_effects_variant={}({}) draws(gui_effects={},strips={},particles={},sparkles={},curve_add={},curve_crazy={},curve_modulate={}) log={} report_state={}",
            self.source, self.raw,
            self.fx_format.as_str(), self.scene_format.as_str(),
            on(self.pipe_world_gui), on(self.pipe_world_gui_surfaces), on(self.pipe_world_gui_effects), on(self.pipe_world_gui_surfaces_effects),
            on(self.pipe_effects_strips), on(self.pipe_effects_particles), on(self.pipe_effects_sparkles), on(self.pipe_effects_curve_add), on(self.pipe_effects_curve_crazy), on(self.pipe_effects_curve_modulate),
            self.world_gui_effects_variant.as_str(), self.world_gui_effects_variant.description(),
            on(self.draw_world_gui_effects), on(self.draw_effects_strips), on(self.draw_effects_particles), on(self.draw_effects_sparkles), on(self.draw_effects_curve_add), on(self.draw_effects_curve_crazy), on(self.draw_effects_curve_modulate),
            self.log_level.as_str(), self.report_state
        )
    }
}

fn on(v: bool) -> &'static str { if v { "on" } else { "off" } }

fn parse_bool(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" | "y" => Some(true),
        "0" | "false" | "off" | "no" | "n" => Some(false),
        _ => None,
    }
}

pub fn parse_diag_config(raw: &str, source: String) -> WguiDiagConfig {
    let mut cfg = WguiDiagConfig::default();
    cfg.source = source;
    cfg.raw = raw.trim().to_string();
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return cfg;
    }

    // detect key=value mode if any non-comment line contains '=' or is a known legacy token list
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        // strip inline comment only for key=value lines
        let (k, v) = if let Some((k, v)) = line.split_once('=') {
            let v = v.split('#').next().unwrap_or(v).trim();
            (k.trim().to_ascii_lowercase(), Some(v.to_string()))
        } else {
            (line.to_ascii_lowercase(), None)
        };

        if let Some(v) = v {
            apply_kv(&mut cfg, &k, &v);
        } else {
            // legacy token list (comma-separated), e.g. "base", "rgba16", "no_gui_effects", "base,sparkles"
            for tok in k.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                apply_legacy_token(&mut cfg, tok);
            }
        }
    }

    // Validate format compatibility for known uses (no silent fallback).
    // FX/scene targets in this codebase are used as color attachments; Rgba8Unorm is accepted as explicit
    // diagnostic choice but may be incompatible with HDR expectations; we keep requested value and log it.
    // (Actual GPU capability/usage validation happens at pipeline/texture creation; we log requested/effective.)
    if let Some(msg) = validate_format_use("fx_format", cfg.fx_format) {
        cfg.warnings.push(msg);
    }
    if let Some(msg) = validate_format_use("scene_format", cfg.scene_format) {
        cfg.warnings.push(msg);
    }

    cfg
}

fn validate_format_use(name: &str, fmt: FxFormatSel) -> Option<String> {
    // All three are common color-attachable formats; we do not silently fallback.
    // Keep as info/warn note for risky combos.
    match (name, fmt) {
        ("scene_format", FxFormatSel::Rgba8Unorm) => Some("scene_format=Rgba8Unorm requested (diagnostic): may reduce HDR range; no fallback applied".to_string()),
        ("fx_format", FxFormatSel::Rgba8Unorm) => Some("fx_format=Rgba8Unorm requested (diagnostic): differs from default FX buffer; no fallback applied".to_string()),
        _ => None,
    }
}

fn push_warn(cfg: &mut WguiDiagConfig, msg: String) {
    log::warn!("[wgui-diag] {msg}");
    cfg.warnings.push(msg);
}

fn apply_kv(cfg: &mut WguiDiagConfig, k: &str, v: &str) {
    match k {
        "fx_format" | "format_fx" | "fx_buffer_format" => {
            if let Some(f) = FxFormatSel::parse(v) { cfg.fx_format = f; }
            else { push_warn(cfg, format!("unknown fx_format={v:?} (expected rgb10a2unorm|rgba16float|rgba8unorm)")); }
        }
        "scene_format" | "format_scene" => {
            if let Some(f) = FxFormatSel::parse(v) { cfg.scene_format = f; }
            else { push_warn(cfg, format!("unknown scene_format={v:?} (expected rgb10a2unorm|rgba16float|rgba8unorm)")); }
        }
        "pipe_world_gui" | "pipeline_world_gui" => set_bool(cfg, "pipe_world_gui", v, |c,b| c.pipe_world_gui=b),
        "pipe_world_gui_surfaces" | "pipeline_world_gui_surfaces" => set_bool(cfg, "pipe_world_gui_surfaces", v, |c,b| c.pipe_world_gui_surfaces=b),
        "pipe_world_gui_effects" | "pipeline_world_gui_effects" => set_bool(cfg, "pipe_world_gui_effects", v, |c,b| c.pipe_world_gui_effects=b),
        "pipe_world_gui_surfaces_effects" | "pipe_surface_effects" | "pipeline_surface_effects" => set_bool(cfg, "pipe_world_gui_surfaces_effects", v, |c,b| c.pipe_world_gui_surfaces_effects=b),
        "pipe_effects_strips" | "pipe_strips" | "pipeline_effects_strips" => set_bool(cfg, "pipe_effects_strips", v, |c,b| c.pipe_effects_strips=b),
        "pipe_effects_particles" | "pipe_particles" | "pipeline_effects_particles" => set_bool(cfg, "pipe_effects_particles", v, |c,b| c.pipe_effects_particles=b),
        "pipe_effects_sparkles" | "pipe_sparkles" | "pipeline_effects_sparkles" => set_bool(cfg, "pipe_effects_sparkles", v, |c,b| c.pipe_effects_sparkles=b),
        "pipe_effects_curve_add" | "pipe_curve_add" | "pipeline_effects_curve_add" => set_bool(cfg, "pipe_effects_curve_add", v, |c,b| c.pipe_effects_curve_add=b),
        "pipe_effects_curve_crazy" | "pipe_curve_crazy" | "pipeline_effects_curve_crazy" => set_bool(cfg, "pipe_effects_curve_crazy", v, |c,b| c.pipe_effects_curve_crazy=b),
        "pipe_effects_curve_modulate" | "pipe_curve_modulate" | "pipeline_effects_curve_modulate" => set_bool(cfg, "pipe_effects_curve_modulate", v, |c,b| c.pipe_effects_curve_modulate=b),

        "draw_world_gui_effects" | "draw_gui_effects" => set_bool(cfg, "draw_world_gui_effects", v, |c,b| c.draw_world_gui_effects=b),
        "draw_effects_strips" | "draw_strips" => set_bool(cfg, "draw_effects_strips", v, |c,b| c.draw_effects_strips=b),
        "draw_effects_particles" | "draw_particles" => set_bool(cfg, "draw_effects_particles", v, |c,b| c.draw_effects_particles=b),
        "draw_effects_sparkles" | "draw_sparkles" => set_bool(cfg, "draw_effects_sparkles", v, |c,b| c.draw_effects_sparkles=b),
        "draw_effects_curve_add" | "draw_curve_add" => set_bool(cfg, "draw_effects_curve_add", v, |c,b| c.draw_effects_curve_add=b),
        "draw_effects_curve_crazy" | "draw_curve_crazy" => set_bool(cfg, "draw_effects_curve_crazy", v, |c,b| c.draw_effects_curve_crazy=b),
        "draw_effects_curve_modulate" | "draw_curve_modulate" => set_bool(cfg, "draw_effects_curve_modulate", v, |c,b| c.draw_effects_curve_modulate=b),

        "log_level" | "log" => {
            if let Some(l) = LogLevel::parse(v) { cfg.log_level = l; }
            else { push_warn(cfg, format!("unknown log_level={v:?} (expected off|error|warn|info|debug)")); }
        }
        "report_state" | "report" => set_bool(cfg, "report_state", v, |c,b| c.report_state=b),
        "world_gui_effects_variant" | "gui_effects_variant" | "wgui_effects_variant" => {
            if let Some(var) = WorldGuiEffectsVariant::parse(v) { cfg.world_gui_effects_variant = var; }
            else { push_warn(cfg, format!("unknown world_gui_effects_variant={v:?} (expected A|B|C|D)")); }
        }
        "all_fx_pipelines" => {
            if let Some(b) = parse_bool(v) { set_all_fx_pipes(cfg, b); }
            else { push_warn(cfg, format!("invalid bool for {k}={v:?}")); }
        }
        "all_fx_draws" => {
            if let Some(b) = parse_bool(v) { set_all_fx_draws(cfg, b); }
            else { push_warn(cfg, format!("invalid bool for {k}={v:?}")); }
        }
        _ => {
            push_warn(cfg, format!("unknown config key={k:?} value={v:?} (ignored)"));
        }
    }
}

fn set_bool(cfg: &mut WguiDiagConfig, name: &str, v: &str, f: impl FnOnce(&mut WguiDiagConfig, bool)) {
    if let Some(b) = parse_bool(v) { f(cfg, b); }
    else { push_warn(cfg, format!("invalid bool for {name}={v:?} (expected on/off/true/false/1/0)")); }
}

fn set_all_fx_pipes(cfg: &mut WguiDiagConfig, b: bool) {
    cfg.pipe_world_gui_effects = b;
    cfg.pipe_world_gui_surfaces_effects = b;
    cfg.pipe_effects_strips = b;
    cfg.pipe_effects_particles = b;
    cfg.pipe_effects_sparkles = b;
    cfg.pipe_effects_curve_add = b;
    cfg.pipe_effects_curve_crazy = b;
    cfg.pipe_effects_curve_modulate = b;
}
fn set_all_fx_draws(cfg: &mut WguiDiagConfig, b: bool) {
    cfg.draw_world_gui_effects = b;
    cfg.draw_effects_strips = b;
    cfg.draw_effects_particles = b;
    cfg.draw_effects_sparkles = b;
    cfg.draw_effects_curve_add = b;
    cfg.draw_effects_curve_crazy = b;
    cfg.draw_effects_curve_modulate = b;
}

fn apply_legacy_token(cfg: &mut WguiDiagConfig, tok: &str) {
    match tok {
        "all" | "default" => { /* keep defaults */ }
        "base" => {
            // Legacy meaning: disable sparkles/curves (keeps gui effects + strips + particles). Preserved.
            cfg.pipe_effects_sparkles = false;
            cfg.pipe_effects_curve_add = false;
            cfg.pipe_effects_curve_crazy = false;
            cfg.pipe_effects_curve_modulate = false;
            cfg.draw_effects_sparkles = false;
            cfg.draw_effects_curve_add = false;
            cfg.draw_effects_curve_crazy = false;
            cfg.draw_effects_curve_modulate = false;
        }
        "no_gui_effects" => {
            cfg.pipe_world_gui_effects = false;
            cfg.draw_world_gui_effects = false;
        }
        "rgba16" => {
            // Legacy compat: rgba16 toggled FX and scene format.
            cfg.fx_format = FxFormatSel::Rgba16Float;
            cfg.scene_format = FxFormatSel::Rgba16Float;
        }
        "rgb10a2" | "rgb10a2unorm" => { cfg.fx_format = FxFormatSel::Rgb10a2Unorm; }
        "rgba8" | "rgba8unorm" => { cfg.fx_format = FxFormatSel::Rgba8Unorm; }
        "sparkles" => { cfg.pipe_effects_sparkles = true; cfg.draw_effects_sparkles = true; }
        "curve_add" => { cfg.pipe_effects_curve_add = true; cfg.draw_effects_curve_add = true; }
        "curve_crazy" => { cfg.pipe_effects_curve_crazy = true; cfg.draw_effects_curve_crazy = true; }
        "curve_modulate" => { cfg.pipe_effects_curve_modulate = true; cfg.draw_effects_curve_modulate = true; }
        "no_strips" => { cfg.pipe_effects_strips = false; cfg.draw_effects_strips = false; }
        "no_particles" => { cfg.pipe_effects_particles = false; cfg.draw_effects_particles = false; }
        "no_sparkles" => { cfg.pipe_effects_sparkles = false; cfg.draw_effects_sparkles = false; }
        "no_curves" => {
            cfg.pipe_effects_curve_add = false; cfg.pipe_effects_curve_crazy = false; cfg.pipe_effects_curve_modulate = false;
            cfg.draw_effects_curve_add = false; cfg.draw_effects_curve_crazy = false; cfg.draw_effects_curve_modulate = false;
        }
        "no_all_fx" => { set_all_fx_pipes(cfg, false); set_all_fx_draws(cfg, false); }
        _ => {
            push_warn(cfg, format!("unknown legacy token={tok:?} (ignored); known: base,no_gui_effects,rgba16,rgb10a2unorm,rgba8unorm,sparkles,curve_add,curve_crazy,curve_modulate,no_strips,no_particles,no_sparkles,no_curves,no_all_fx,all"));
        }
    }
}

#[derive(Clone, Debug)]
struct ReadResult {
    raw: String,
    source: String,
    watch_path: Option<PathBuf>,
}

fn read_file_if_exists(path: &PathBuf) -> Option<Result<String, std::io::Error>> {
    match std::fs::read_to_string(path) {
        Ok(s) => Some(Ok(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(Err(e)),
    }
}

fn read_diag_source() -> ReadResult {
    // 1) env (new)
    if let Ok(v) = std::env::var("RUSTUDIO_WGUI_DIAG") {
        let t = v.trim().to_string();
        if !t.is_empty() {
            return ReadResult { raw: t, source: "env:RUSTUDIO_WGUI_DIAG".to_string(), watch_path: None };
        }
    }
    // 2) env (legacy compat)
    if let Ok(v) = std::env::var(LEGACY_ENV) {
        let t = v.trim().to_string();
        if !t.is_empty() {
            return ReadResult { raw: t, source: format!("env:{LEGACY_ENV}"), watch_path: None };
        }
    }

    #[cfg(target_os = "android")]
    {
        let internal = rustudio_core::android_ffi::files_dir();
        let external = rustudio_core::android_ffi::external_files_dir();

        // 3) external diag (ADB-accessible)
        if let Some(dir) = external.as_ref() {
            let p = dir.join(DIAG_FILE_NAME);
            if let Some(r) = read_file_if_exists(&p) {
                return match r {
                    Ok(s) => ReadResult { raw: s.trim().to_string(), source: format!("file:{}", p.display()), watch_path: Some(p) },
                    Err(e) => ReadResult { raw: String::new(), source: format!("read-error:{}", p.display()), watch_path: Some(p) },
                };
            }
        }
        // 4) internal diag
        if let Some(dir) = internal.as_ref() {
            let p = dir.join(DIAG_FILE_NAME);
            if let Some(r) = read_file_if_exists(&p) {
                return match r {
                    Ok(s) => ReadResult { raw: s.trim().to_string(), source: format!("file:{}", p.display()), watch_path: Some(p) },
                    Err(e) => ReadResult { raw: String::new(), source: format!("read-error:{}", p.display()), watch_path: Some(p) },
                };
            }
        }
        // 5) external legacy
        if let Some(dir) = external.as_ref() {
            let p = dir.join(LEGACY_FILE_NAME);
            if let Some(r) = read_file_if_exists(&p) {
                return match r {
                    Ok(s) => ReadResult { raw: s.trim().to_string(), source: format!("file:{}", p.display()), watch_path: Some(p) },
                    Err(e) => ReadResult { raw: String::new(), source: format!("read-error:{}", p.display()), watch_path: Some(p) },
                };
            }
        }
        // 6) internal legacy
        if let Some(dir) = internal.as_ref() {
            let p = dir.join(LEGACY_FILE_NAME);
            if let Some(r) = read_file_if_exists(&p) {
                return match r {
                    Ok(s) => ReadResult { raw: s.trim().to_string(), source: format!("file:{}", p.display()), watch_path: Some(p) },
                    Err(e) => ReadResult { raw: String::new(), source: format!("read-error:{}", p.display()), watch_path: Some(p) },
                };
            }
        }
        let ext = external.as_ref().map(|p| p.join(DIAG_FILE_NAME).display().to_string()).unwrap_or_else(|| "<no-external>".to_string());
        let int = internal.as_ref().map(|p| p.join(DIAG_FILE_NAME).display().to_string()).unwrap_or_else(|| "<no-internal>".to_string());
        return ReadResult { raw: String::new(), source: format!("default(no-file:{ext}; no-file:{int})"), watch_path: external.or(internal).map(|d| d.join(DIAG_FILE_NAME)) };
    }

    #[cfg(not(target_os = "android"))]
    {
        ReadResult { raw: String::new(), source: "default(no-env)".to_string(), watch_path: None }
    }
}

pub fn load_diag_config() -> WguiDiagConfig {
    let r = read_diag_source();
    if r.source.starts_with("read-error:") {
        log::warn!("[wgui-diag] config read error source={}", r.source);
    }
    let cfg = parse_diag_config(&r.raw, r.source.clone());
    log::info!("[wgui-diag] loaded {}", cfg.effective_summary());
    for w in &cfg.warnings {
        log::warn!("[wgui-diag] warning: {w}");
    }
    cfg
}

#[derive(Clone, Debug)]
pub struct DynamicDiag {
    pub draw_world_gui_effects: bool,
    pub draw_effects_strips: bool,
    pub draw_effects_particles: bool,
    pub draw_effects_sparkles: bool,
    pub draw_effects_curve_add: bool,
    pub draw_effects_curve_crazy: bool,
    pub draw_effects_curve_modulate: bool,
    pub log_level: LogLevel,
    pub report_state: bool,
}
impl From<&WguiDiagConfig> for DynamicDiag {
    fn from(c: &WguiDiagConfig) -> Self {
        Self {
            draw_world_gui_effects: c.draw_world_gui_effects,
            draw_effects_strips: c.draw_effects_strips,
            draw_effects_particles: c.draw_effects_particles,
            draw_effects_sparkles: c.draw_effects_sparkles,
            draw_effects_curve_add: c.draw_effects_curve_add,
            draw_effects_curve_crazy: c.draw_effects_curve_crazy,
            draw_effects_curve_modulate: c.draw_effects_curve_modulate,
            log_level: c.log_level,
            report_state: c.report_state,
        }
    }
}

struct DynState {
    dyn_cfg: DynamicDiag,
    watch_path: Option<PathBuf>,
    last_check: Instant,
    last_mtime: Option<std::time::SystemTime>,
    last_len: Option<u64>,
    last_raw: String,
}

static STARTUP: OnceLock<WguiDiagConfig> = OnceLock::new();
static DYN: OnceLock<Mutex<DynState>> = OnceLock::new();

pub fn startup() -> &'static WguiDiagConfig {
    STARTUP.get_or_init(|| {
        let cfg = load_diag_config();
        // init dynamic state alongside startup
        let watch_path = startup_watch_path();
        let _ = DYN.get_or_init(|| Mutex::new(DynState {
            dyn_cfg: DynamicDiag::from(&cfg),
            watch_path,
            last_check: Instant::now() - Duration::from_secs(10),
            last_mtime: None,
            last_len: None,
            last_raw: cfg.raw.clone(),
        }));
        cfg
    })
}

fn startup_watch_path() -> Option<PathBuf> {
    // Recompute using same priority: env means no watch.
    if let Ok(v) = std::env::var("RUSTUDIO_WGUI_DIAG") { if !v.trim().is_empty() { return None; } }
    if let Ok(v) = std::env::var(LEGACY_ENV) { if !v.trim().is_empty() { return None; } }
    #[cfg(target_os = "android")]
    {
        let internal = rustudio_core::android_ffi::files_dir();
        let external = rustudio_core::android_ffi::external_files_dir();
        // same priority as read
        for dir in [external.as_ref(), internal.as_ref()].into_iter().flatten() {
            let p = dir.join(DIAG_FILE_NAME);
            if p.exists() { return Some(p); }
        }
        for dir in [external.as_ref(), internal.as_ref()].into_iter().flatten() {
            let p = dir.join(LEGACY_FILE_NAME);
            if p.exists() { return Some(p); }
        }
        // default watch location (external preferred) so file can be created later
        return external.or(internal).map(|d| d.join(DIAG_FILE_NAME));
    }
    #[cfg(not(target_os = "android"))]
    { None }
}

fn dyn_state() -> &'static Mutex<DynState> {
    // ensure startup initialized
    let _ = startup();
    DYN.get_or_init(|| Mutex::new(DynState {
        dyn_cfg: DynamicDiag::from(startup()),
        watch_path: None,
        last_check: Instant::now(),
        last_mtime: None,
        last_len: None,
        last_raw: startup().raw.clone(),
    }))
}

/// Call at safe frame boundary (not per-draw). Rate-limited; reloads only when file changed.
pub fn poll_dynamic_if_due() {
    let st = dyn_state();
    let mut g = match st.lock() { Ok(v) => v, Err(_) => return };
    if g.last_check.elapsed() < Duration::from_millis(500) { return; }
    g.last_check = Instant::now();
    let Some(path) = g.watch_path.clone() else { return; };
    let meta = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // if file was removed, revert dynamic to startup defaults? keep last applied; just note once via debug
            return;
        }
        Err(_) => return,
    };
    let mtime = meta.modified().ok();
    let len = meta.len();
    if g.last_mtime == mtime && g.last_len == Some(len) { return; }
    g.last_mtime = mtime;
    g.last_len = Some(len);
    let raw = match std::fs::read_to_string(&path) {
        Ok(s) => s.trim().to_string(),
        Err(e) => { log::warn!("[wgui-diag] reload read error path={} err={e}", path.display()); return; }
    };
    if raw == g.last_raw { return; }
    let new_cfg = parse_diag_config(&raw, format!("file:{}", path.display()));
    let old = g.dyn_cfg.clone();
    let new_dyn = DynamicDiag::from(&new_cfg);
    // apply only dynamic-safe fields
    g.dyn_cfg = new_dyn.clone();
    g.last_raw = raw;
    drop(g);
    log::info!("[wgui-diag] reloaded dynamic config from {} {}", path.display(), new_cfg.effective_summary());
    for w in &new_cfg.warnings { log::warn!("[wgui-diag] warning: {w}"); }
    // report what requires restart
    let s = startup();
    let mut restart = Vec::new();
    if new_cfg.fx_format != s.fx_format { restart.push("fx_format"); }
    if new_cfg.scene_format != s.scene_format { restart.push("scene_format"); }
    if new_cfg.pipe_world_gui != s.pipe_world_gui { restart.push("pipe_world_gui"); }
    if new_cfg.pipe_world_gui_surfaces != s.pipe_world_gui_surfaces { restart.push("pipe_world_gui_surfaces"); }
    if new_cfg.pipe_world_gui_effects != s.pipe_world_gui_effects { restart.push("pipe_world_gui_effects"); }
    if new_cfg.pipe_world_gui_surfaces_effects != s.pipe_world_gui_surfaces_effects { restart.push("pipe_world_gui_surfaces_effects"); }
    if new_cfg.pipe_effects_strips != s.pipe_effects_strips { restart.push("pipe_effects_strips"); }
    if new_cfg.pipe_effects_particles != s.pipe_effects_particles { restart.push("pipe_effects_particles"); }
    if new_cfg.pipe_effects_sparkles != s.pipe_effects_sparkles { restart.push("pipe_effects_sparkles"); }
    if new_cfg.pipe_effects_curve_add != s.pipe_effects_curve_add { restart.push("pipe_effects_curve_add"); }
    if new_cfg.pipe_effects_curve_crazy != s.pipe_effects_curve_crazy { restart.push("pipe_effects_curve_crazy"); }
    if new_cfg.pipe_effects_curve_modulate != s.pipe_effects_curve_modulate { restart.push("pipe_effects_curve_modulate"); }
    if new_cfg.world_gui_effects_variant != s.world_gui_effects_variant { restart.push("world_gui_effects_variant"); }
    if !restart.is_empty() {
        log::warn!("[wgui-diag] restart required for changed startup-only options: {}", restart.join(","));
    }
    let _ = old; // silence
    log::info!("[wgui-diag] applied dynamic: draws(gui_effects={},strips={},particles={},sparkles={},curve_add={},curve_crazy={},curve_modulate={}) log={} report_state={}",
        on(new_dyn.draw_world_gui_effects), on(new_dyn.draw_effects_strips), on(new_dyn.draw_effects_particles), on(new_dyn.draw_effects_sparkles), on(new_dyn.draw_effects_curve_add), on(new_dyn.draw_effects_curve_crazy), on(new_dyn.draw_effects_curve_modulate), new_dyn.log_level.as_str(), new_dyn.report_state);
}

pub fn dynamic() -> DynamicDiag {
    let st = dyn_state();
    match st.lock() {
        Ok(g) => g.dyn_cfg.clone(),
        Err(_) => DynamicDiag::from(startup()),
    }
}

pub fn log_enabled(level: LogLevel) -> bool {
    dynamic().log_level.allows(level)
}
