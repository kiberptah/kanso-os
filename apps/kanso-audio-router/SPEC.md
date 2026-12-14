# `kanso-audio-router` — Systematic PipeWire Audio Routing Daemon & CLI for Kanso OS

* **Status:** `MVP`
* **Tech Stack:** Rust + `libpipewire-0.3` C FFI bridge (`cc` via `pkg-config`, zero `bindgen`/Clang requirement) — zero GNOME, KDE, Qt, GTK, or AUR dependencies.
* **Architecture:** Pure headless library (`kanso-audio-router-core`) + resident PipeWire daemon & CLI (`kanso-audio-router`).

---

## 1. Goals

1. **Generic Multichannel Audio Splitting (Any USB/PCI/Bluetooth Interface):**
   * Dynamically split any multichannel playback device (4ch, 6ch, 8ch, or higher) into independent virtual stereo/mono `Audio/Sink` devices via `libpipewire-module-loopback`, resolving 0-based channel indices dynamically against each hardware node's live `audio.position` array (supporting both `pro-audio` `AUX*` positions and surround positions such as `FL`/`FR`/`RL`/`RR`).
   * Extract individual mono or stereo capture channels (e.g., Mic 1 / Mic 2 on dual-preamp or multichannel interfaces) into clean `Audio/Source` devices via `libpipewire-module-loopback`.
   * Keep internal loopback streams invisible in application volume mixers by assigning `Stream/Output/Audio/Internal` and `Stream/Input/Audio/Internal` plus `kanso.internal = "1"`.
2. **Simultaneous Output Mirroring (`libpipewire-module-combine-stream`):**
   * Combine any set of physical or split sinks into a single latency-compensated `Audio/Sink`.
3. **Voice Processing Pipeline (AEC + RNNoise):**
   * Chain WebRTC acoustic echo cancellation (`libpipewire-module-echo-cancel`) BEFORE RNNoise LADSPA noise suppression (`libpipewire-module-filter-chain` with `/usr/lib/ladspa/librnnoise_ladspa.so`) when both are enabled, or load either stage independently.
   * Fail gracefully with actionable diagnostics if optional LADSPA plugins are missing.
4. **Virtual Mixer Channels:**
   * Create persistent virtual sinks (`game`, `chat`, `media`, `stream`, `custom`) via `libpipewire-module-loopback` that route either to a pinned sink or dynamically follow the default sink.
5. **Declarative WirePlumber 0.5 & PipeWire-Pulse User Policies:**
   * Generate atomic SPA-JSON drop-ins for WirePlumber (`~/.config/wireplumber/wireplumber.conf.d/60-kanso-audio-policy.conf`) and PipeWire-Pulse (`~/.config/pipewire/pipewire-pulse.conf.d/60-kanso-audio-policy.conf`) covering Bluetooth HFP autoswitch, LDAC quality, LE Audio toggle, per-device quirks (`soft-mixer`, `ignore-dB`, `headroom`, `disable-batch`, `force_profile`, `hidden`, `priority_session`), split-parent session priority lowering (never `node.disabled = true`), and WebRTC AGC override.
   * Apply live latency presets (`dynamic`, `balanced`, `low`, `pro` -> `clock.force-quantum` `0`, `512`, `256`, `128`).
   * Only restart `wireplumber.service` when the WirePlumber drop-in actually changed on disk; never restart `pipewire.service` during normal route reloads.
6. **Hotplug-Resilient Resident Daemon + Interactive Channel Identification:**
   * Monitor PipeWire registry events inside a single `pw_main_loop` (with debounced reconciliation and `pw_loop_add_io` Unix socket IPC on `$XDG_RUNTIME_DIR/kanso-audio-router.sock`).
   * Support direct per-channel test chimes (`test-channels`) via `pw_stream` with `stream.dont-remix = true` and bounded timeout so users can audibly verify channel wiring.

---

## 2. Non-Goals

* Never hardcode or special-case any single hardware vendor or model.
* Never depend on GNOME (`gnome-shell`, `libadwaita`, `gnome-desktop`), KDE (`kf5-*`, `kf6-*`, `plasma-*`, `kio`), GTK, Qt, or AUR packages.
* Never require `clang` / `bindgen` at build time.
* Never disable split parent hardware nodes (`node.disabled = true` breaks downstream loopbacks); only lower `priority.session = 1500` (below split sinks `1910–2000`, above onboard/consumer ALSA sinks so PipeWire-JACK physical auto-connect still prefers the split interface).
* Never restart `pipewire.service` during routine configuration reloads.

---

## 3. Shared Configuration Contract (`~/.config/kanso/audio-routing.json`)

Shared verbatim with `kanso-settings` and `kanso-volume`. All fields default gracefully when omitted or when the file does not exist:

* `version`: integer schema version (`1`).
* `policy`:
  * `block_webrtc_agc`: `bool` (default `true`)
  * `bluetooth_autoswitch_hfp`: `bool` (default `false`)
  * `bluetooth_ldac_quality`: `"auto" | "hq" | "sq" | "mq"` (default `"auto"`)
  * `bluetooth_disable_le_audio`: `bool` (default `false`)
  * `latency_preset`: `"dynamic" | "balanced" | "low" | "pro"` (default `"dynamic"`)
  * `hide_split_parent_nodes`: `bool` (default `true`)
* `device_quirks[]`: `match_id`, `description`, `force_profile`, `soft_mixer`, `ignore_db`, `headroom`, `disable_batch`, `hidden`, `priority_session`.
* `output_splits[]`: `id`, `enabled`, `device_match`, `device_label`, `profile_mode` (`"pro-audio" | "current"`), `hide_parent`, `pairs[]` (`id`, `name`, `icon`, `channels`).
* `input_splits[]`: `id`, `enabled`, `device_match`, `device_label`, `name`, `mode` (`"mono" | "stereo"`), `channels`.
* `mirrors[]`: `id`, `enabled`, `name`, `targets`, `latency_compensate`.
* `voice_processing`: `enabled`, `target_source`, `echo_cancel`, `noise_suppression`, `vad_threshold`.
* `virtual_channels[]`: `id`, `enabled`, `name`, `role` (`"game" | "chat" | "media" | "stream" | "custom"`), `target_sink`.

---

## 4. CLI & IPC Contract

Unix socket: `$XDG_RUNTIME_DIR/kanso-audio-router.sock` (line-delimited JSON request -> single-line JSON response).

| Command | Behavior |
|---|---|
| `kanso-audio-router daemon` | Run persistent PipeWire registry watcher, in-process module manager, and Unix socket IPC server inside `pw_main_loop`. |
| `kanso-audio-router status [--json]` | Query daemon status (hardware nodes + active/pending route states), or return structured offline status if daemon is stopped. |
| `kanso-audio-router reload` | Re-read `audio-routing.json`, apply changed policy files, and reconcile live PipeWire modules in-process. |
| `kanso-audio-router apply-policy` | Write WirePlumber and PipeWire-Pulse user policy drop-ins (restarting WirePlumber only on change) and set `clock.force-quantum`. |
| `kanso-audio-router test-channels --node <name> --channels <csv> [--side left\|right\|both]` | Play a bounded 48 kHz sine/harmonic test chime directly to the specified 0-based channels with `stream.dont-remix = true`. |
| `kanso-audio-router diagnose [--json]` | Inspect PipeWire/WirePlumber versions, rtkit, realtime group, actual realtime scheduling of PipeWire audio processing threads (`ok` / `warn` / `unknown`), active PipeWire graph cycle and stream latency requests (informational context), RNNoise LADSPA plugin, ALSA mixer mutes, quantum, unsplit multichannel devices, and managed routes. |
| `kanso-audio-router reset-wp-state` | Remove `~/.local/state/wireplumber` and restart `wireplumber.service`. |
| `kanso-audio-router check [--json]` / `--dry-run` | Headless config validation and planned module/policy dump (zero PipeWire or display required). |
| `kanso-audio-router quit` | Gracefully stop the running daemon and unload managed modules. |

---

## 5. Automated Acceptance Criteria

* A duplicate daemon must leave the live IPC socket intact. A new owner may reclaim a refused socket after a crash. See [kanso-ipc](../kanso-ipc/SPEC.md).

* `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` pass with zero warnings.
* `kanso-audio-router check`, `kanso-audio-router --dry-run`, and `kanso-audio-router diagnose --json` succeed headlessly with `WAYLAND_DISPLAY` and `DISPLAY` unset.
* Built Arch package passes `scripts/check-pkg-deps.sh` with zero GNOME/KDE dependency bleed.

---

## 6. Long-Term Reliability & Open Validation

* See [`docs/audio-reliability-and-validation.md`](../../docs/audio-reliability-and-validation.md) for the recorded WebRTC `Playout underflow` / realtime-scheduling investigation and the validation criteria required before altering any PipeWire or ALSA scheduling defaults.
