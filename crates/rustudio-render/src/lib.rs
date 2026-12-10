//! The GPU renderer: the wgpu viewport renderer with its scene build,
//! lighting, shadow maps, skinning and effects. No mlua, rapier3d or parry3d
//! dependencies. The scene probe
//! that casts rays through the collision meshes is engine's (`env_probe`);
//! its GPU half is [`render::env_probe_gpu`] and stays here.
//!
//! What is not added here: anything that runs Luau or steps physics, editor
//! state, and any reference to `rustudio-engine` or the studio crate — those
//! do not compile. `cargo test -p rustudio-render` and
//! `cargo build -p rustudio-render --example dof_regression` build without
//! the editor.

pub mod quality;
pub mod postfx;
pub mod occlusion;
pub mod render;
pub mod render_thread;
pub mod gpu_timing;
pub mod gpu_health;
pub mod gpu_caps;
pub mod pixel_probe;
pub mod pipeline_cache;
pub mod world_gui;
pub mod sun_shadow;
pub mod highlight;
pub mod forcefield;
pub mod adorn;
pub mod terrain_stream;
pub mod water;
pub mod clouds;
pub mod skin;
pub mod skin_gpu;
pub mod wrap;
pub mod hsr;
pub mod lightgrid;
pub mod lightgrid_gpu;
pub mod lightocc;
pub mod lshadow;
pub mod light_cells;
pub mod matpack;
pub mod grass_temporal;
pub mod effects;
pub mod lighting;
pub mod scene;
pub mod camera;
pub mod snapshot;

/// Stack size for threads that parse WGSL shaders or emit Metal/SPIR-V/HLSL
/// via `naga`. iOS gives the main thread 1 MiB and secondary pthreads 512 KiB
/// by default, which `naga`'s recursive WGSL expression parser overflows on
/// `shader.wgsl`.
pub const SHADER_STACK_SIZE: usize = 8 * 1024 * 1024;

/// Diagnostic World GUI FX config (shared, cached once).
/// Source priority: env var `RUSTUDIO_WGUI_FX` -> Android app files dir `wgui_fx.txt` -> default.
/// Default (empty/missing) preserves current behavior exactly.
#[derive(Clone, Debug)]
pub(crate) struct WguiFxConfig {
    pub raw: String,
    pub source: String,
    pub gui_effects: bool,
    pub sparkles: bool,
    pub curve_add: bool,
    pub curve_crazy: bool,
    pub curve_modulate: bool,
    pub rgba16: bool,
}

pub(crate) fn wgui_fx_config() -> &'static WguiFxConfig {
    static ONCE: std::sync::OnceLock<WguiFxConfig> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        let (raw, source) = read_wgui_fx_mode();
        let v = raw.trim().to_ascii_lowercase();
        let has = |name: &str| v.split(',').any(|s| s.trim() == name);
        let all = v.is_empty() || has("all");
        let base_only = has("base");
        let known = ["base", "all", "sparkles", "curve_add", "curve_crazy", "curve_modulate", "rgba16", "no_gui_effects"];
        for tok in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if !known.contains(&tok) {
                log::warn!("[world-gui] wgui_fx unknown token={tok:?} (ignored); known: base,sparkles,curve_add,curve_crazy,curve_modulate,rgba16,no_gui_effects,all");
            }
        }
        let cfg = WguiFxConfig {
            raw: v.clone(),
            source,
            gui_effects: !has("no_gui_effects"),
            sparkles: if all { true } else if base_only { has("sparkles") } else { true },
            curve_add: if all { true } else if base_only { has("curve_add") } else { true },
            curve_crazy: if all { true } else if base_only { has("curve_crazy") } else { true },
            curve_modulate: if all { true } else if base_only { has("curve_modulate") } else { true },
            rgba16: has("rgba16"),
        };
        log::info!(
            "[world-gui] wgui_fx config source={} value={:?} parsed=(gui_effects={},sparkles={},curve_add={},curve_crazy={},curve_modulate={},rgba16={})",
            cfg.source, cfg.raw, cfg.gui_effects, cfg.sparkles, cfg.curve_add, cfg.curve_crazy, cfg.curve_modulate, cfg.rgba16
        );
        cfg
    })
}

fn read_wgui_fx_mode() -> (String, String) {
    // 1) env var (desktop/dev/CI)
    if let Ok(v) = std::env::var("RUSTUDIO_WGUI_FX") {
        let t = v.trim().to_string();
        if !t.is_empty() {
            return (t, "env:RUSTUDIO_WGUI_FX".to_string());
        }
    }
    // 2) Android app files dir (ADB-writable, app-specific). No hardcoded path.
    #[cfg(target_os = "android")]
    {
        if let Some(dir) = rustudio_core::android_ffi::files_dir() {
            let path = dir.join("wgui_fx.txt");
            match std::fs::read_to_string(&path) {
                Ok(v) => {
                    let t = v.trim().to_string();
                    if t.is_empty() {
                        return (String::new(), format!("file-empty:{}", path.display()));
                    }
                    return (t, format!("file:{}", path.display()));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return (String::new(), format!("default(no-file:{})", path.display()));
                }
                Err(e) => {
                    log::warn!("[world-gui] wgui_fx config read error path={} err={e}", path.display());
                    return (String::new(), format!("default(read-error:{})", path.display()));
                }
            }
        }
        return (String::new(), "default(no-android-files-dir)".to_string());
    }
    #[cfg(not(target_os = "android"))]
    {
        (String::new(), "default(no-env)".to_string())
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
std::thread_local! {
    static IN_SHADER_STACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` on an 8 MiB stack on iOS/Android (inline on other targets).
#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) fn with_shader_stack<R: Send>(f: impl FnOnce() -> R + Send) -> R {
    if IN_SHADER_STACK.with(|c| c.get()) {
        return f();
    }
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .name("ios-shader".into())
            .stack_size(SHADER_STACK_SIZE)
            .spawn_scoped(s, || {
                IN_SHADER_STACK.with(|c| c.set(true));
                f()
            })
            .expect("spawn ios-shader thread")
            .join()
            .unwrap_or_else(|e| std::panic::resume_unwind(e))
    })
}

#[cfg(all(not(any(target_os = "ios", target_os = "android")), not(target_arch = "wasm32")))]
#[inline(always)]
pub(crate) fn with_shader_stack<R: Send>(f: impl FnOnce() -> R + Send) -> R {
    f()
}

#[cfg(target_arch = "wasm32")]
#[inline(always)]
pub(crate) fn with_shader_stack<R>(f: impl FnOnce() -> R) -> R {
    f()
}

/// Parse+validate a WGSL shader with naga and log diagnostics. This runs before
/// handing the source to the GPU driver so a PowerVR "Unexpected error variant"
/// device-lost can be correlated with the last shader that was being compiled.
pub(crate) fn log_shader_naga(label: &str, source: &str) {
    let lines = source.lines().count();
    let bytes = source.len();
    log::info!("[shader-naga] compile '{label}' ({bytes} bytes, {lines} lines)");
    let label_owned = label.to_string();
    let source_owned = source.to_string();
    let run = move || {
        match naga::front::wgsl::parse_str(&source_owned) {
            Err(e) => {
                let msg = e.emit_to_string(&source_owned);
                log::error!("[shader-naga] PARSE FAILED '{label_owned}':\n{msg}");
            }
            Ok(module) => {
                let entry_points: Vec<String> = module
                    .entry_points
                    .iter()
                    .map(|ep| format!("{}:{:?}", ep.name, ep.stage))
                    .collect();
                log::info!(
                    "[shader-naga] parsed '{label_owned}': {} funcs, {} consts, {} globals, {} types, entries={entry_points:?}",
                    module.functions.len(),
                    module.constants.len(),
                    module.global_variables.len(),
                    module.types.len(),
                );
                let mut validator = naga::valid::Validator::new(
                    naga::valid::ValidationFlags::all(),
                    naga::valid::Capabilities::all(),
                );
                match validator.validate(&module) {
                    Ok(_) => {
                        log::info!("[shader-naga] validated '{label_owned}' OK");
                    }
                    Err(e) => {
                        log::error!("[shader-naga] VALIDATE FAILED '{label_owned}': {e}");
                        log::error!("[shader-naga] VALIDATE FAILED '{label_owned}' debug: {e:?}");
                    }
                }
            }
        }
    };
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        if IN_SHADER_STACK.with(|c| c.get()) {
            run();
        } else {
            let _ = std::thread::Builder::new()
                .name("naga-validate".into())
                .stack_size(SHADER_STACK_SIZE)
                .spawn(run)
                .expect("spawn naga-validate")
                .join();
        }
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        run();
    }
    log::info!("[shader-naga] done '{label}'");
}
