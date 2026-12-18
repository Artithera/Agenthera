// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

use super::{stopped, CacheType, Config, ExpertPlacement, GgufInfo, Process, Settings};
use std::{
    io::Read,
    path::Path,
    process::Stdio,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default)]
pub(super) struct SamplingHints {
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub top_k: Option<u32>,
    pub min_p: Option<f32>,
    pub repeat_penalty: Option<f32>,
}

#[derive(Clone)]
pub(crate) struct Automatic {
    pub hardware: String,
    temperature: f32,
    top_p: f32,
    top_k: u32,
    min_p: f32,
    repeat_penalty: f32,
    output: i32,
}

impl Automatic {
    fn sampling(context: u32, hints: &SamplingHints) -> Self {
        // A GGUF is untrusted. Ignore invalid recommendations instead of
        // sending arbitrary values (including NaN) to the server.
        static DEFAULTS: std::sync::LazyLock<Config> = std::sync::LazyLock::new(Config::default);
        let defaults = &*DEFAULTS;
        Self {
            hardware: String::new(),
            temperature: hints
                .temperature
                .filter(|v| (0.0..=2.0).contains(v))
                .unwrap_or(defaults.temperature),
            top_p: hints
                .top_p
                .filter(|v| *v > 0.0 && *v <= 1.0)
                .unwrap_or(defaults.top_p),
            top_k: hints.top_k.filter(|v| *v <= 200).unwrap_or(defaults.top_k),
            min_p: hints
                .min_p
                .filter(|v| (0.0..=1.0).contains(v))
                .unwrap_or(defaults.min_p),
            repeat_penalty: hints
                .repeat_penalty
                .filter(|v| (0.8..=2.0).contains(v))
                .unwrap_or(defaults.repeat_penalty),
            output: (context / 4).clamp(128, 8192) as i32,
        }
    }

    pub fn external(context: u32) -> Self {
        Self::sampling(context, &SamplingHints::default())
    }

    // Mutate only the worker's copy. The saved hardware and sampler settings
    // remain available if the user switches back to manual mode.
    pub(super) fn local(
        s: &mut Settings,
        info: &GgufInfo,
        bytes: u64,
        free: Option<u64>,
        vision: bool,
    ) -> Result<Self, String> {
        if (1..512).contains(&info.context_length) {
            return Err("The model context is too small for Auto inference.".into());
        }
        let size = bytes.div_ceil(1024 * 1024);
        let headroom = free.unwrap_or(0).saturating_sub(size);
        let recommended = if info.context_length == 0 { 8192 } else {
            match headroom {
                4096.. => 32768,
                1024.. => 16384,
                _ => 8192,
            }
        };
        let target = s.auto_context.unwrap_or(recommended).clamp(512, 262144);
        s.context = if info.context_length == 0 { target } else { u64::from(target).min(info.context_length) as u32 };
        let logical = thread::available_parallelism().map_or(4, |n| n.get().min(256) as u32);
        s.threads = logical.div_ceil(2);
        s.prompt_threads = logical;
        s.batch = if headroom >= 4096 { 512 } else { 256 };
        s.micro_batch = s.batch / 2;
        // Leave the layer count and expert placement unset so llama.cpp can
        // fit the actual tensor sizes, cache and compute buffers together.
        s.auto_fit = true;
        s.fit_margin = if free.is_some_and(|m| m < 4096) {
            512
        } else {
            1024
        };
        s.experts = ExpertPlacement::Default;
        s.expert_cache_mib = 0;
        s.expert_cpu_percent = 0;
        s.cpu_kv = false;
        s.cache_type_k = CacheType::F16;
        s.cache_type_v = CacheType::F16;
        s.flash = false; // Let the backend choose a compatible kernel.
        s.mtp = true;
        s.mtp_draft = 3;
        s.projector_cpu = vision && headroom < 4096;

        let mut auto = Self::sampling(s.context, &info.sampling);
        let memory = free.map_or_else(
            || "GPU memory unavailable".into(),
            |m| format!("{m} MiB free on GPU"),
        );
        let experts = if info.experts > 0 { " and experts" } else { "" };
        let projector = if !vision {
            ""
        } else if s.projector_cpu {
            " · CPU projector"
        } else {
            " · GPU projector"
        };
        auto.hardware = format!(
            "{} · {size} MiB GGUF · {memory}\n{} context tokens · {} threads · {} prompt threads · batch {} · microbatch {}\nFit layers{experts} with {} MiB reserve · F16 KV · automatic flash attention{projector}",
            info.architecture, s.context, s.threads, s.prompt_threads, s.batch, s.micro_batch, s.fit_margin
        );
        Ok(auto)
    }

    pub fn apply(&self, config: &mut Config) {
        config.temperature = self.temperature;
        config.top_p = self.top_p;
        config.seed = None;
        config.max_tokens = self.output;
        if config.managed {
            config.top_k = self.top_k;
            config.min_p = self.min_p;
            config.repeat_penalty = self.repeat_penalty;
        }
    }

    pub fn summary(&self, managed: bool) -> String {
        let extra = if managed {
            format!(
                " · Top K {} · Min P {} · repeat penalty {}",
                self.top_k, self.min_p, self.repeat_penalty
            )
        } else {
            String::new()
        };
        format!(
            "Temperature {} · Top P {}{extra}\nRandom seed · up to {} output tokens",
            self.temperature, self.top_p, self.output
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Device {
    pub id: String,
    pub name: String,
    pub free_mib: u64,
}
fn parse_devices(output: &str) -> Vec<Device> {
    let mut devices: Vec<Device> = Vec::new();
    for line in output.lines() {
        let Some((id, rest)) = line.trim().split_once(": ") else { continue; };
        if id.is_empty() || !id.as_bytes().last().is_some_and(u8::is_ascii_digit) ||
            !id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c,b'_'|b'-'|b'.')) { continue; }
        let Some((name, memory)) = rest.rsplit_once(" (") else { continue; };
        let Some((_, free)) = memory.rsplit_once(", ") else { continue; };
        let Some(free_mib) = free.strip_suffix(" MiB free)").and_then(|v| v.parse::<u64>().ok()) else { continue; };
        if !devices.iter().any(|d| d.id == id) {
            devices.push(Device { id: id.to_owned(), name: name.to_owned(), free_mib });
        }
    }
    devices
}
pub(super) fn selected_memory(devices: &[Device], ids: &[&str]) -> Option<u64> {
    devices.iter().filter(|d| ids.is_empty() || ids.contains(&d.id.as_str())).map(|d| d.free_mib).max()
}

// Drain both pipes concurrently: backend initialization can print more than
// a pipe buffer before process exit. Bound retained bytes, not bytes drained.
fn drain(mut pipe: impl Read) -> Vec<u8> {
    let mut result = Vec::new();
    let mut buffer = [0u8;4096];
    while let Ok(n) = pipe.read(&mut buffer) {
        if n == 0 { break; }
        result.extend_from_slice(&buffer[..n]);
        if result.len() > 65536 { result.drain(..result.len()-65536); }
    }
    result
}
pub(super) fn probe_devices(exe: &Path, stop: &mpsc::Receiver<()>) -> Result<Option<Vec<Device>>, String> {
    let mut cmd = super::server_command(exe);
    cmd.arg("--list-devices").stderr(Stdio::piped());
    let mut process = Process(cmd.spawn().map_err(|e| e.to_string())?);
    let stdout = process.0.stdout.take().ok_or("Missing probe stdout")?;
    let stderr = process.0.stderr.take().ok_or("Missing probe stderr")?;
    let out = thread::spawn(move || drain(stdout));
    let err = thread::spawn(move || drain(stderr));
    let start = Instant::now();
    loop {
        if stopped(stop) { return Ok(None); }
        if start.elapsed() >= Duration::from_secs(6) { return Err("Device probe timed out.".into()); }
        if let Some(status) = process.0.try_wait().map_err(|e| e.to_string())? {
            if !status.success() { return Err(format!("Device probe exited {status}.")); }
            let output = out.join().map_err(|_| "Device probe stdout failed.")?;
            let errors = err.join().map_err(|_| "Device probe stderr failed.")?;
            return Ok(Some(parse_devices(&format!("{}\n{}", String::from_utf8_lossy(&output), String::from_utf8_lossy(&errors)))));
        }
        thread::sleep(Duration::from_millis(40));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_load_is_scoped_to_a_copy_and_respects_model_limits() {
        let manual: Settings =
            serde_json::from_str(r#"{"gpu_layers":7,"context":24576,"mtp":false}"#).unwrap();
        assert!(!manual.auto_inference);
        let saved = Settings {
            auto_inference: true,
            ..manual
        };
        let mut s: Settings =
            serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert!(s.auto_inference);
        let mut info = GgufInfo {
            architecture: "qwen35moe".into(),
            experts: 256,
            context_length: 262144,
            sampling: SamplingHints {
                temperature: Some(0.65),
                top_k: Some(20),
                top_p: Some(0.9),
                min_p: Some(f32::NAN),
                repeat_penalty: Some(9.),
            },
            ..Default::default()
        };
        let auto = Automatic::local(&mut s, &info, 13388547776, Some(7215), true).unwrap();
        assert_eq!(s.context, 8192);
        assert!(s.auto_fit && s.mtp && s.projector_cpu);
        assert_eq!(s.experts, ExpertPlacement::Default);
        assert_eq!(s.micro_batch, 128);
        assert_eq!(saved.context, 24576);
        assert_eq!(saved.gpu_layers, 7);
        assert!(!saved.mtp);
        let mut c = Config {
            seed: Some(51),
            team_mode: true,
            max_rounds: 77,
            ..Default::default()
        };
        auto.apply(&mut c);
        assert_eq!((c.temperature, c.top_k, c.top_p), (0.65, 20, 0.9));
        assert_eq!(
            (c.min_p, c.repeat_penalty),
            (Config::default().min_p, Config::default().repeat_penalty)
        );
        assert!(c.seed.is_none() && c.team_mode && c.max_rounds == 77);
        assert_eq!(c.max_tokens, 2048);
        Automatic::local(&mut s, &info, 1024, Some(16384), true).unwrap();
        assert_eq!(s.context, 32768);
        assert!(!s.projector_cpu);
        info.context_length = 4096;
        Automatic::local(&mut s, &info, 1024, None, false).unwrap();
        assert_eq!(s.context, 4096);
    }

    #[test]
    fn automatic_context_override_is_persistent_and_bounded() {
        let legacy: Settings = serde_json::from_str(r#"{"auto_inference":true,"context":24576}"#).unwrap();
        assert_eq!(legacy.auto_context, None);
        let saved = Settings { auto_context: Some(12288), ..legacy };
        let mut settings: Settings = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        let mut info = GgufInfo { context_length: 16384, ..Default::default() };
        let automatic = Automatic::local(&mut settings, &info, 1024, Some(16384), false).unwrap();
        assert_eq!(settings.context, 12288);
        let mut config = Config::default();
        automatic.apply(&mut config);
        assert_eq!(config.max_tokens, 3072);

        info.context_length = 8192;
        Automatic::local(&mut settings, &info, 1024, None, false).unwrap();
        assert_eq!(settings.context, 8192);
        assert_eq!(settings.auto_context, Some(12288));

        info.context_length = 0;
        settings.auto_context = Some(0);
        Automatic::local(&mut settings, &info, 1024, Some(16384), false).unwrap();
        assert_eq!(settings.context, 512);
        settings.auto_context = Some(u32::MAX);
        Automatic::local(&mut settings, &info, 1024, None, false).unwrap();
        assert_eq!(settings.context, 262144);
        settings.auto_context = None;
        Automatic::local(&mut settings, &info, 1024, Some(16384), false).unwrap();
        assert_eq!(settings.context, 8192);
    }

    #[test]
    fn external_sampling_keeps_server_and_agent_settings() {
        let mut c = Config {
            managed: false,
            top_k: 88,
            seed: Some(9),
            context_capacity: 16384,
            ..Default::default()
        };
        Automatic::external(c.context_capacity).apply(&mut c);
        assert_eq!(c.top_k, 88);
        assert_eq!(c.max_tokens, 4096);
        assert_eq!(c.context_capacity, 16384);
        assert!(c.seed.is_none());
        assert_eq!(
            selected_memory(&parse_devices(
                "CUDA0: card (8191 MiB, 7215 MiB free)\r\nCUDA1: card (4096 MiB, 3000 MiB free)"
            ), &[]),
            Some(7215)
        );
        assert_eq!(selected_memory(&parse_devices("no devices"), &[]), None);
        let devices = parse_devices("Available devices:\n  Vulkan0: AMD Radeon RX 6700 XT (12272 MiB, 11000 MiB free)\n  Vulkan1: Intel Graphics (4096 MiB, 3000 MiB free)\n  ROCm0: AMD Radeon (16384 MiB, 15000 MiB free)");
        assert_eq!(devices.len(), 3);
        assert_eq!(selected_memory(&devices, &["Vulkan0"]), Some(11000));
        assert_eq!(selected_memory(&devices, &["Vulkan1"]), Some(3000));
        assert_eq!(selected_memory(&devices, &["none"]), None);
    }

    #[cfg(feature = "local-model-tests")]
    #[test]
    fn local_auto_inference() {
        let mut runtime = crate::runtime::Runtime::default();
        runtime.load(Settings {
            model_path: std::env::var("AGENTHERA_TEST_MODEL").unwrap(),
            auto_inference: true,
            ..Settings::default()
        });
        while runtime.active() && runtime.connection.is_none() {
            thread::sleep(Duration::from_millis(100));
            runtime.poll();
        }
        for log in &runtime.logs {
            if [
                "Auto inference:",
                "fit_params",
                "error",
                "failed",
                "model buffer size",
                "n_cpu_moe",
            ]
            .iter()
            .any(|key| log.contains(key))
            {
                println!("{log}");
            }
        }
        let c = runtime
            .connection
            .as_ref()
            .unwrap_or_else(|| panic!("{}", runtime.status));
        let auto = c.automatic.as_ref().unwrap();
        println!(
            "{} | {} | vision {} | MTP {}",
            auto.hardware,
            auto.summary(true),
            c.vision,
            c.mtp
        );
        let mut cfg = Config::default();
        auto.apply(&mut cfg);
        let body = serde_json::json!({"model":c.model,"messages":[{"role":"user","content":"Reply with the word READY."}],
            "temperature":cfg.temperature,"top_p":cfg.top_p,"top_k":cfg.top_k,"min_p":cfg.min_p,
            "repeat_penalty":cfg.repeat_penalty,"seed":cfg.generation_seed().unwrap(),"max_tokens":24,
            "chat_template_kwargs":{"enable_thinking":false}});
        let res = ureq::post(&format!("{}/chat/completions", c.endpoint))
            .timeout(Duration::from_secs(120))
            .set("Authorization", &format!("Bearer {}", c.key))
            .set("Content-Type", "application/json")
            .send_string(&body.to_string())
            .unwrap();
        let result: serde_json::Value = serde_json::from_reader(res.into_reader()).unwrap();
        assert!(result["choices"][0]["message"]["content"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()));
    }
}
