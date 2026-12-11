//! Shader Lab v1 (diagnostic): startup-only WGSL override loader via ADB.
//!
//! Disabled by default. When enabled, replaces the *final* WGSL source passed to
//! `wgpu::Device::create_shader_module()` with an external file from the app's
//! external files dir (ADB-accessible). Originals are never modified.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const CONFIG_FILE_NAME: &str = "config.txt";
pub const OVERRIDES_DIR: &str = "overrides";
pub const ORIGINALS_DIR: &str = "originals";
pub const METADATA_DIR: &str = "metadata";
pub const MAX_OVERRIDE_BYTES: usize = 2 * 1024 * 1024; // 2 MiB

#[derive(Clone, Debug)]
struct ShaderLabConfig {
    enabled: bool,
    validate_naga: bool,
    log_source: bool,
    allow_ids: AllowIds,
    base_dir: Option<PathBuf>,
    config_source: String,
    parse_warnings: u32,
}

#[derive(Clone, Debug)]
enum AllowIds {
    All,
    List(Vec<String>),
}

impl AllowIds {
    fn allows(&self, id: &str) -> bool {
        match self {
            AllowIds::All => true,
            AllowIds::List(v) => v.iter().any(|x| x == id),
        }
    }
}

impl Default for ShaderLabConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            validate_naga: true,
            log_source: false,
            allow_ids: AllowIds::All,
            base_dir: None,
            config_source: "default(disabled)".to_string(),
            parse_warnings: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ResolvedShader {
    pub source: String,
    pub shader_id: String,
    pub used_override: bool,
    pub fallback_original: bool,
    pub original_sha256: String,
    pub override_sha256: Option<String>,
    pub override_bytes: Option<usize>,
    pub reason: Option<String>,
}

static CONFIG: OnceLock<ShaderLabConfig> = OnceLock::new();
/// Tracks dumped original variants by "<shader_id>\0<original_sha256>" to avoid
/// repeated disk work/log noise within the same process. This is process-local only.
static ORIGINAL_DUMPED: OnceLock<std::sync::Mutex<BTreeMap<String, String>>> = OnceLock::new();

fn dumped_map() -> &'static std::sync::Mutex<BTreeMap<String, String>> {
    ORIGINAL_DUMPED.get_or_init(|| std::sync::Mutex::new(BTreeMap::new()))
}

fn config() -> &'static ShaderLabConfig {
    CONFIG.get_or_init(load_config)
}

fn parse_bool(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" | "y" => Some(true),
        "0" | "false" | "off" | "no" | "n" => Some(false),
        _ => None,
    }
}

fn sanitize_id(id: &str) -> Result<String, String> {
    if id.is_empty() || id.len() > 64 {
        return Err("invalid_id_length".to_string());
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("invalid_id_chars".to_string());
    }
    Ok(id.to_string())
}

fn base_dir_candidates() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if let Some(ext) = rustudio_core::android_ffi::external_files_dir() {
        out.push(("external_files_dir".to_string(), ext.join("shader_lab")));
    }
    if let Some(files) = rustudio_core::android_ffi::files_dir() {
        out.push(("files_dir".to_string(), files.join("shader_lab")));
    }
    out
}

fn load_config() -> ShaderLabConfig {
    let mut cfg = ShaderLabConfig::default();
    let candidates = base_dir_candidates();
    for (_source_name, base) in &candidates {
        let path = base.join(CONFIG_FILE_NAME);
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                cfg.base_dir = Some(base.clone());
                cfg.config_source = format!("file:{}", path.display());
                apply_config_text(&mut cfg, &text);
                log::info!(
                    "[SHADER_LAB] ENABLED={} validate_naga={} log_source={} allow_ids={} config_source={} base_dir={} config_parse_warnings={}",
                    cfg.enabled,
                    cfg.validate_naga,
                    cfg.log_source,
                    match &cfg.allow_ids {
                        AllowIds::All => "*".to_string(),
                        AllowIds::List(v) => v.join(","),
                    },
                    cfg.config_source,
                    base.display(),
                    cfg.parse_warnings
                );
                if cfg.parse_warnings > 0 {
                    log::warn!(
                        "[SHADER_LAB] config parsed with warnings={} (invalid/unknown/duplicate/malformed lines were ignored; previous/default values kept where applicable)",
                        cfg.parse_warnings
                    );
                }
                if !cfg.enabled {
                    log::info!("[SHADER_LAB] disabled by config; originals/overrides will not be used");
                }
                return cfg;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                continue;
            }
            Err(e) => {
                log::warn!(
                    "[SHADER_LAB] config read failed path={} err={}; Shader Lab disabled",
                    path.display(),
                    e
                );
                cfg.base_dir = Some(base.clone());
                cfg.config_source = format!("read_error:{}", path.display());
                cfg.enabled = false;
                log::info!(
                    "[SHADER_LAB] ENABLED=false config_source={} base_dir={}",
                    cfg.config_source,
                    base.display()
                );
                return cfg;
            }
        }
    }
    // No config file found. Keep disabled (no side effects).
    if let Some((source_name, base)) = candidates.first() {
        cfg.base_dir = Some(base.clone());
        cfg.config_source = format!("not_found(default disabled, preferred={})", source_name);
    }
    log::info!("[SHADER_LAB] ENABLED=false config_source={}", cfg.config_source);
    cfg
}

fn apply_config_text(cfg: &mut ShaderLabConfig, text: &str) {
    let mut seen_keys: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut warnings: u32 = 0;

    for (line_no, raw) in text.lines().enumerate() {
        let line_no = line_no + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            warnings += 1;
            log::warn!(
                "[SHADER_LAB] CONFIG_PARSE_WARNING line={} reason=malformed_line_missing_equals raw={:?}",
                line_no,
                line
            );
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();

        if key.is_empty() {
            warnings += 1;
            log::warn!(
                "[SHADER_LAB] CONFIG_PARSE_WARNING line={} reason=empty_key value={:?}",
                line_no,
                val
            );
            continue;
        }

        if !seen_keys.insert(key.clone()) {
            warnings += 1;
            log::warn!(
                "[SHADER_LAB] CONFIG_PARSE_WARNING line={} key={} reason=duplicate_key_last_value_wins value={:?}",
                line_no,
                key,
                val
            );
            // continue applying last value (documented behavior) but warn.
        }

        match key.as_str() {
            "enabled" => {
                if let Some(b) = parse_bool(val) {
                    cfg.enabled = b;
                } else {
                    warnings += 1;
                    log::warn!(
                        "[SHADER_LAB] CONFIG_PARSE_WARNING line={} key={} value={:?} reason=invalid_bool (expected on/off/true/false/1/0/yes/no); keeping previous value={}",
                        line_no,
                        key,
                        val,
                        cfg.enabled
                    );
                }
            }
            "validate_naga" => {
                if let Some(b) = parse_bool(val) {
                    cfg.validate_naga = b;
                } else {
                    warnings += 1;
                    log::warn!(
                        "[SHADER_LAB] CONFIG_PARSE_WARNING line={} key={} value={:?} reason=invalid_bool (expected on/off/true/false/1/0/yes/no); keeping previous value={}",
                        line_no,
                        key,
                        val,
                        cfg.validate_naga
                    );
                }
            }
            "log_source" => {
                if let Some(b) = parse_bool(val) {
                    cfg.log_source = b;
                } else {
                    warnings += 1;
                    log::warn!(
                        "[SHADER_LAB] CONFIG_PARSE_WARNING line={} key={} value={:?} reason=invalid_bool (expected on/off/true/false/1/0/yes/no); keeping previous value={}",
                        line_no,
                        key,
                        val,
                        cfg.log_source
                    );
                }
            }
            "allow_ids" => {
                let t = val.trim();
                if t == "*" {
                    cfg.allow_ids = AllowIds::All;
                } else if t.is_empty() {
                    warnings += 1;
                    log::warn!(
                        "[SHADER_LAB] CONFIG_PARSE_WARNING line={} key={} value={:?} reason=empty_allow_ids_value; keeping previous value",
                        line_no,
                        key,
                        val
                    );
                } else {
                    let ids = t
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>();
                    if ids.is_empty() {
                        warnings += 1;
                        log::warn!(
                            "[SHADER_LAB] CONFIG_PARSE_WARNING line={} key={} value={:?} reason=empty_allow_ids_list; keeping previous value",
                            line_no,
                            key,
                            val
                        );
                    } else {
                        cfg.allow_ids = AllowIds::List(ids);
                    }
                }
            }
            _ => {
                warnings += 1;
                log::warn!(
                    "[SHADER_LAB] CONFIG_PARSE_WARNING line={} key={} value={:?} reason=unknown_key",
                    line_no,
                    key,
                    val
                );
            }
        }
    }

    cfg.parse_warnings = warnings;
}

fn sha256_hex(bytes: &[u8]) -> String {
    // Minimal SHA-256 (FIPS 180-4) for diagnostics; no external dependency.
    fn rotr(x: u32, n: u32) -> u32 {
        (x >> n) | (x << (32 - n))
    }
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let k: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut msg = bytes.to_vec();
    let bit_len = (msg.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    let mut i = 0;
    while i < msg.len() {
        let mut w = [0u32; 64];
        for j in 0..16 {
            let p = i + j * 4;
            w[j] = u32::from_be_bytes([msg[p], msg[p + 1], msg[p + 2], msg[p + 3]]);
        }
        for j in 16..64 {
            let s0 = rotr(w[j - 15], 7) ^ rotr(w[j - 15], 18) ^ (w[j - 15] >> 3);
            let s1 = rotr(w[j - 2], 17) ^ rotr(w[j - 2], 19) ^ (w[j - 2] >> 10);
            w[j] = w[j - 16]
                .wrapping_add(s0)
                .wrapping_add(w[j - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for j in 0..64 {
            let s1 = rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(k[j])
                .wrapping_add(w[j]);
            let s0 = rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
        i += 64;
    }
    let mut out = String::with_capacity(64);
    for v in h {
        let _ = write!(&mut out, "{:08x}", v);
    }
    out
}

fn ensure_dir(path: &Path) {
    if let Err(e) = std::fs::create_dir_all(path) {
        log::warn!("[SHADER_LAB] mkdir failed path={} err={}", path.display(), e);
    }
}

fn write_metadata(base: &Path, shader_id: &str, meta: &str) {
    let dir = base.join(METADATA_DIR);
    ensure_dir(&dir);
    let path = dir.join(format!("{}.last.txt", shader_id));
    if let Err(e) = std::fs::write(&path, meta) {
        log::warn!(
            "[SHADER_LAB] metadata write failed path={} err={}",
            path.display(),
            e
        );
    }
}

fn original_dump_path(base: &Path, shader_id: &str, original_sha256: &str) -> PathBuf {
    // Include hash so dynamic/variant sources sharing an ID do not collide.
    base.join(ORIGINALS_DIR)
        .join(format!("{}.{}.wgsl", shader_id, original_sha256))
}

fn dump_original_if_needed(base: &Path, shader_id: &str, original: &str, original_sha256: &str) -> PathBuf {
    let path = original_dump_path(base, shader_id, original_sha256);
    let key = format!("{}\0{}", shader_id, original_sha256);

    // Serialize check/create to avoid concurrent truncate/write races (F1).
    let mut map = match dumped_map().lock() {
        Ok(m) => m,
        Err(poisoned) => poisoned.into_inner(),
    };
    if map.contains_key(&key) {
        return path;
    }

    let dir = base.join(ORIGINALS_DIR);
    ensure_dir(&dir);

    // Helper: verify existing file content hash. Returns true only when content matches expected hash.
    let verify_existing = |p: &Path| -> Option<bool> {
        match std::fs::read_to_string(p) {
            Ok(existing) => {
                let existing_hash = sha256_hex(existing.as_bytes());
                if existing_hash != original_sha256 {
                    log::warn!(
                        "[SHADER_LAB] ORIGINAL_DUMP_CONFLICT shader_id={} path={} existing_sha256={} expected_sha256={} (kept existing, not marked valid)",
                        shader_id,
                        p.display(),
                        existing_hash,
                        original_sha256
                    );
                    Some(false)
                } else {
                    log::info!(
                        "[SHADER_LAB] ORIGINAL_DUMP_EXISTS shader_id={} path={} sha256={}",
                        shader_id,
                        p.display(),
                        existing_hash
                    );
                    Some(true)
                }
            }
            Err(e) => {
                log::warn!(
                    "[SHADER_LAB] ORIGINAL_DUMP_EXISTS_UNREADABLE shader_id={} path={} err={} (kept existing, not marked valid)",
                    shader_id,
                    p.display(),
                    e
                );
                None
            }
        }
    };

    if path.exists() {
        if let Some(true) = verify_existing(&path) {
            map.insert(key, path.display().to_string());
        }
        // On mismatch/unreadable: do not insert into map (do not claim success).
        return path;
    }

    // Create destination atomically with create_new(true); never truncate existing final path.
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut f) => {
            use std::io::Write;
            let write_res = f.write_all(original.as_bytes()).and_then(|_| f.sync_all());
            match write_res {
                Ok(()) => {
                    log::info!(
                        "[SHADER_LAB] ORIGINAL_DUMPED shader_id={} path={} bytes={} sha256={}",
                        shader_id,
                        path.display(),
                        original.len(),
                        original_sha256
                    );
                    map.insert(key, path.display().to_string());
                }
                Err(e) => {
                    // Do not leave a partial file marked as valid; best-effort cleanup.
                    drop(f);
                    let _ = std::fs::remove_file(&path);
                    log::warn!(
                        "[SHADER_LAB] ORIGINAL_DUMP_FAILED shader_id={} path={} err={} (partial file removed best-effort, not marked valid)",
                        shader_id,
                        path.display(),
                        e
                    );
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // Concurrent creator/process won the race; verify existing content.
            if let Some(true) = verify_existing(&path) {
                map.insert(key, path.display().to_string());
            }
            // On mismatch/unreadable: do not insert.
        }
        Err(e) => {
            log::warn!(
                "[SHADER_LAB] ORIGINAL_DUMP_CREATE_FAILED shader_id={} path={} err={} (not marked valid)",
                shader_id,
                path.display(),
                e
            );
        }
    }

    path
}

fn validate_naga(shader_id: &str, source: &str) -> Result<(), String> {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| {
        let msg = e.emit_to_string(source);
        format!("naga_parse: {msg}")
    })?;
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    validator.validate(&module).map_err(|e| {
        let msg = format!("{e:?}");
        format!("naga_validate: {msg}")
    })?;
    log::info!(
        "[SHADER_LAB] NAGA_VALIDATION=PASS shader_id={} funcs={} entry_points={}",
        shader_id,
        module.functions.len(),
        module.entry_points.len()
    );
    Ok(())
}

fn read_override(path: &Path) -> Result<String, String> {
    use std::io::Read;

    let meta = std::fs::metadata(path).map_err(|e| format!("read_error:metadata:{e}"))?;
    let len = meta.len();
    let limit = MAX_OVERRIDE_BYTES as u64;
    if len > limit {
        return Err(format!("too_large:{}bytes_limit_{}", len, MAX_OVERRIDE_BYTES));
    }

    let file = std::fs::File::open(path).map_err(|e| format!("read_error:open:{e}"))?;
    let mut bytes = Vec::new();
    // Read at most limit+1 bytes to avoid loading an arbitrarily large file if size changed.
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("read_error:{e}"))?;
    let actual = bytes.len() as u64;
    if actual > limit {
        return Err(format!("too_large:{}bytes_limit_{}", actual, MAX_OVERRIDE_BYTES));
    }

    String::from_utf8(bytes).map_err(|e| format!("utf8_error:{e}"))
}

pub fn resolve_shader_source(shader_id: &str, original: &str) -> ResolvedShader {
    let cfg = config();

    // Fast path: when disabled, keep behavior equivalent and avoid unnecessary work.
    if !cfg.enabled {
        return ResolvedShader {
            source: original.to_string(),
            shader_id: shader_id.to_string(),
            used_override: false,
            fallback_original: false,
            original_sha256: String::new(),
            override_sha256: None,
            override_bytes: None,
            reason: Some("disabled".to_string()),
        };
    }

    let original_sha256 = sha256_hex(original.as_bytes());
    let mut meta_lines: Vec<String> = Vec::new();

    meta_lines.push(format!("shader_id={}", shader_id));
    meta_lines.push(format!("config_source={}", cfg.config_source));
    meta_lines.push(format!("config_parse_warnings={}", cfg.parse_warnings));
    meta_lines.push(format!("enabled={}", cfg.enabled));
    meta_lines.push(format!("original_bytes={}", original.len()));
    meta_lines.push(format!("original_sha256={}", original_sha256));

    let id = match sanitize_id(shader_id) {
        Ok(v) => v,
        Err(reason) => {
            log::warn!(
                "[SHADER_LAB] SHADER_ID={} SOURCE=original FALLBACK=ORIGINAL REASON={}",
                shader_id,
                reason
            );
            meta_lines.push("source=original".to_string());
            meta_lines.push(format!("reason={}", reason));
            if let Some(base) = &cfg.base_dir {
                write_metadata(base, &shader_id.replace('/', "_"), &meta_lines.join("\n"));
            }
            return ResolvedShader {
                source: original.to_string(),
                shader_id: shader_id.to_string(),
                used_override: false,
                fallback_original: true,
                original_sha256,
                override_sha256: None,
                override_bytes: None,
                reason: Some(reason),
            };
        }
    };

    if !cfg.allow_ids.allows(&id) {
        let reason = "id_not_allowed".to_string();
        log::info!("[SHADER_LAB] SHADER_ID={} SOURCE=original REASON={}", id, reason);
        meta_lines.push("source=original".to_string());
        meta_lines.push(format!("reason={}", reason));
        if let Some(base) = &cfg.base_dir {
            write_metadata(base, &id, &meta_lines.join("\n"));
        }
        return ResolvedShader {
            source: original.to_string(),
            shader_id: id,
            used_override: false,
            fallback_original: false,
            original_sha256,
            override_sha256: None,
            override_bytes: None,
            reason: Some(reason),
        };
    }

    let Some(base) = cfg.base_dir.clone() else {
        let reason = "no_base_dir".to_string();
        log::warn!(
            "[SHADER_LAB] SHADER_ID={} SOURCE=original FALLBACK=ORIGINAL REASON={}",
            id,
            reason
        );
        meta_lines.push("source=original".to_string());
        meta_lines.push(format!("reason={}", reason));
        return ResolvedShader {
            source: original.to_string(),
            shader_id: id,
            used_override: false,
            fallback_original: true,
            original_sha256,
            override_sha256: None,
            override_bytes: None,
            reason: Some(reason),
        };
    };

    // Dump original (immutable, variant-specific by hash) before checking override.
    let original_dump = dump_original_if_needed(&base, &id, original, &original_sha256);
    meta_lines.push(format!("original_dump_path={}", original_dump.display()));

    // Variant-specific override selection:
    // - Only <id>.<original_sha256>.wgsl is eligible.
    // - A generic <id>.wgsl is never applied (would be ambiguous for dynamic IDs).
    let override_path = base
        .join(OVERRIDES_DIR)
        .join(format!("{}.{}.wgsl", id, original_sha256));
    let generic_override_path = base.join(OVERRIDES_DIR).join(format!("{}.wgsl", id));
    meta_lines.push(format!("override_path={}", override_path.display()));
    meta_lines.push(format!("generic_override_path={}", generic_override_path.display()));

    if !override_path.exists() {
        let reason = if generic_override_path.exists() {
            log::warn!(
                "[SHADER_LAB] SHADER_ID={} SOURCE=original ORIGINAL_SHA256={} generic_override_present_but_ignored={} (use hash-specific override)",
                id,
                original_sha256,
                generic_override_path.display()
            );
            meta_lines.push("generic_override_ignored=true".to_string());
            "no_variant_specific_override_generic_present".to_string()
        } else {
            "no_variant_specific_override".to_string()
        };
        log::info!(
            "[SHADER_LAB] SHADER_ID={} SOURCE=original ORIGINAL_SHA256={} ORIGINAL_DUMP={} (no variant-specific override file)",
            id,
            original_sha256,
            original_dump.display()
        );
        meta_lines.push("source=original".to_string());
        meta_lines.push(format!("reason={}", reason));
        write_metadata(&base, &id, &meta_lines.join("\n"));
        return ResolvedShader {
            source: original.to_string(),
            shader_id: id,
            used_override: false,
            fallback_original: false,
            original_sha256,
            override_sha256: None,
            override_bytes: None,
            reason: Some(reason),
        };
    }

    log::info!(
        "[SHADER_LAB] ENABLED=true SHADER_ID={} ORIGINAL_SHA256={} override_path={}",
        id,
        original_sha256,
        override_path.display()
    );
    let override_source = match read_override(&override_path) {
        Ok(s) => s,
        Err(reason) => {
            log::error!(
                "[SHADER_LAB] OVERRIDE_LOAD=FAILED SHADER_ID={} path={} REASON={} FALLBACK=ORIGINAL",
                id,
                override_path.display(),
                reason
            );
            meta_lines.push("source=original".to_string());
            meta_lines.push("override_load=FAILED".to_string());
            meta_lines.push(format!("reason={}", reason));
            meta_lines.push("fallback=original".to_string());
            write_metadata(&base, &id, &meta_lines.join("\n"));
            return ResolvedShader {
                source: original.to_string(),
                shader_id: id,
                used_override: false,
                fallback_original: true,
                original_sha256,
                override_sha256: None,
                override_bytes: None,
                reason: Some(reason),
            };
        }
    };

    let override_sha256 = sha256_hex(override_source.as_bytes());
    let override_bytes = override_source.len();
    meta_lines.push(format!("override_bytes={}", override_bytes));
    meta_lines.push(format!("override_sha256={}", override_sha256));
    log::info!(
        "[SHADER_LAB] SHADER_ID={} SOURCE=external ORIGINAL_SHA256={} OVERRIDE_SHA256={} OVERRIDE_BYTES={} ORIGINAL_DUMP={}",
        id,
        original_sha256,
        override_sha256,
        override_bytes,
        original_dump.display()
    );
    if cfg.log_source {
        // Explicitly opted-in; still avoid flooding metadata with full source by default.
        log::info!(
            "[SHADER_LAB] SHADER_ID={} ORIGINAL_SOURCE_BEGIN\n{}\n[SHADER_LAB] ORIGINAL_SOURCE_END",
            id,
            original
        );
        log::info!(
            "[SHADER_LAB] SHADER_ID={} OVERRIDE_SOURCE_BEGIN\n{}\n[SHADER_LAB] OVERRIDE_SOURCE_END",
            id,
            override_source
        );
    }

    if cfg.validate_naga {
        match validate_naga(&id, &override_source) {
            Ok(()) => {
                meta_lines.push("naga_validation=PASS".to_string());
            }
            Err(reason) => {
                log::error!("[SHADER_LAB] NAGA_VALIDATION=FAIL SHADER_ID={} REASON={}", id, reason);
                log::error!(
                    "[SHADER_LAB] OVERRIDE_LOAD=FAILED SHADER_ID={} FALLBACK=ORIGINAL REASON=naga_validation_failed",
                    id
                );
                meta_lines.push("naga_validation=FAIL".to_string());
                meta_lines.push(format!("reason={}", reason));
                meta_lines.push("source=original".to_string());
                meta_lines.push("fallback=original".to_string());
                write_metadata(&base, &id, &meta_lines.join("\n"));
                return ResolvedShader {
                    source: original.to_string(),
                    shader_id: id,
                    used_override: false,
                    fallback_original: true,
                    original_sha256,
                    override_sha256: Some(override_sha256),
                    override_bytes: Some(override_bytes),
                    reason: Some(reason),
                };
            }
        }
    } else {
        log::warn!("[SHADER_LAB] NAGA_VALIDATION=SKIPPED shader_id={} (validate_naga=off)", id);
        meta_lines.push("naga_validation=SKIPPED".to_string());
    }

    meta_lines.push("source=external".to_string());
    meta_lines.push("fallback=false".to_string());
    write_metadata(&base, &id, &meta_lines.join("\n"));

    ResolvedShader {
        source: override_source,
        shader_id: id,
        used_override: true,
        fallback_original: false,
        original_sha256,
        override_sha256: Some(override_sha256),
        override_bytes: Some(override_bytes),
        reason: None,
    }
}

/// Log shader-module call markers (used by integration sites). Keep lightweight.
///
/// Important: these markers only describe the create_shader_module() call boundary.
/// A returned call is NOT proof of successful driver compilation/validation.
/// Naga validation (when enabled) is logged separately as NAGA_VALIDATION=PASS/FAIL.
pub fn log_module_begin(shader_id: &str, label: &str) {
    if config().enabled {
        log::info!(
            "[SHADER_LAB] MODULE_CREATE_CALL=BEGIN shader_id={} label={} (create_shader_module call starting; not validation proof)",
            shader_id,
            label
        );
    }
}
pub fn log_module_end(shader_id: &str, label: &str) {
    if config().enabled {
        log::info!(
            "[SHADER_LAB] MODULE_CREATE_CALL=RETURNED shader_id={} label={} (create_shader_module returned; not driver compilation/validation proof)",
            shader_id,
            label
        );
    }
}
pub fn log_module_error(shader_id: &str, label: &str, reason: &str) {
    // Only emit when the caller has an actual observed error to report.
    log::error!(
        "[SHADER_LAB] MODULE_CREATE_ERROR_OBSERVED shader_id={} label={} reason={}",
        shader_id,
        label,
        reason
    );
}


#[cfg(test)]
mod tests {
    use super::sha256_hex;

    #[test]
    fn sha256_empty() {
        // NIST/FIPS 180-4 / common vector
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn sha256_abc() {
        // NIST/FIPS 180-4
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn sha256_two_block_padding_case() {
        // 56-byte input: requires padding that spills into a second block (common SHA-256 vector).
        let msg = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(msg.len(), 56);
        assert_eq!(
            sha256_hex(msg),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn sha256_over_64_bytes() {
        // >64 bytes and multi-block input.
        let msg = vec![b'a'; 65];
        assert_eq!(msg.len(), 65);
        assert_eq!(
            sha256_hex(&msg),
            "635361c48bb9eab14198e76ea8ab7f1a41685d6ad62aa9146d301d4f17eb0ae0"
        );
    }

    #[test]
    fn sha256_long_multi_block_112_bytes() {
        // Known-style 112-byte multi-block vector.
        let msg = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
        assert_eq!(msg.len(), 112);
        assert_eq!(
            sha256_hex(msg),
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1"
        );
    }

    fn default_cfg() -> super::ShaderLabConfig {
        super::ShaderLabConfig::default()
    }

    fn apply(cfg: &mut super::ShaderLabConfig, text: &str) {
        super::apply_config_text(cfg, text);
    }

    #[test]
    fn allow_ids_star_means_all() {
        let mut cfg = default_cfg();
        cfg.allow_ids = super::AllowIds::List(vec!["world_gui".to_string()]);
        apply(&mut cfg, "allow_ids=*\n");
        assert!(matches!(cfg.allow_ids, super::AllowIds::All));
        assert_eq!(cfg.parse_warnings, 0);
    }

    #[test]
    fn allow_ids_valid_list() {
        let mut cfg = default_cfg();
        apply(&mut cfg, "allow_ids=world_gui,postfx\n");
        match &cfg.allow_ids {
            super::AllowIds::List(v) => assert_eq!(v, &vec!["world_gui".to_string(), "postfx".to_string()]),
            super::AllowIds::All => panic!("expected List, got All"),
        }
        assert_eq!(cfg.parse_warnings, 0);
    }

    #[test]
    fn allow_ids_empty_keeps_previous_and_warns() {
        let mut cfg = default_cfg();
        cfg.allow_ids = super::AllowIds::List(vec!["world_gui".to_string()]);
        apply(&mut cfg, "allow_ids=\n");
        match &cfg.allow_ids {
            super::AllowIds::List(v) => assert_eq!(v, &vec!["world_gui".to_string()]),
            super::AllowIds::All => panic!("empty allow_ids must not enable All"),
        }
        assert_eq!(cfg.parse_warnings, 1);
    }

    #[test]
    fn allow_ids_spaces_only_keeps_previous_and_warns() {
        let mut cfg = default_cfg();
        cfg.allow_ids = super::AllowIds::List(vec!["world_gui".to_string()]);
        apply(&mut cfg, "allow_ids=   \n");
        match &cfg.allow_ids {
            super::AllowIds::List(v) => assert_eq!(v, &vec!["world_gui".to_string()]),
            super::AllowIds::All => panic!("spaces-only allow_ids must not enable All"),
        }
        assert_eq!(cfg.parse_warnings, 1);
    }

    #[test]
    fn allow_ids_commas_only_keeps_previous_and_warns() {
        let mut cfg = default_cfg();
        cfg.allow_ids = super::AllowIds::List(vec!["world_gui".to_string()]);
        apply(&mut cfg, "allow_ids=,,,\n");
        match &cfg.allow_ids {
            super::AllowIds::List(v) => assert_eq!(v, &vec!["world_gui".to_string()]),
            super::AllowIds::All => panic!("commas-only allow_ids must not enable All"),
        }
        assert_eq!(cfg.parse_warnings, 1);
    }

    #[test]
    fn allow_ids_duplicate_key_last_valid_wins() {
        let mut cfg = default_cfg();
        apply(&mut cfg, "allow_ids=world_gui\nallow_ids=postfx,clouds\n");
        match &cfg.allow_ids {
            super::AllowIds::List(v) => assert_eq!(v, &vec!["postfx".to_string(), "clouds".to_string()]),
            super::AllowIds::All => panic!("expected List"),
        }
        // duplicate warning is expected
        assert_eq!(cfg.parse_warnings, 1);
    }
}
