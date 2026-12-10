# Audio Reliability & WebRTC Validation Notes

Long-term reference tracking the 2026-12-10 Discord/WebRTC playout-stall investigation, what Kanso OS already guarantees, and what must be confirmed experimentally before altering any PipeWire or ALSA defaults.

---

## 1. Incident Summary & Verified Evidence (2026-12-10)

### Observed Symptom
During Discord calls (Flatpak `com.discordapp.Discord`, using Chromium/Electron `WEBRTC VoiceEngine` over `pipewire-pulse`), remote participants' voices went permanently silent while:
* The green speaking ring around their avatar continued updating (WebSocket signaling unaffected).
* Discord UI sounds continued playing (played via Chromium's separate audio stream, not `WEBRTC VoiceEngine`'s `playStream`).
* Local microphone capture (`recStream`) kept working normally.
* Reconnecting the call closed and recreated the PulseAudio stream, temporarily restoring voice.

### Forensic Findings
1. **Exact trigger (`discord-webrtc_0`):** All 3 observed freezes immediately followed paired `(audio_device_pulse_linux.cc:1770): Playout underflow` warnings (~72–84 ms apart). After each pair, WebRTC's playout callback count dropped to zero permanently while inbound RTP packets kept arriving and decrypting (causing the jitter buffer to grow until `Packet buffer flushed.`).
2. **Strong correlation with non-realtime `pipewire` under CPU load:**
   * The host had booted on Dec 6 before `rtkit` was installed live on Dec 8 (commit `de9f7e5`), and the main `pipewire` process had never restarted—leaving its `data-loop.0` thread at normal `SCHED_OTHER nice 0` (while `pipewire-pulse` and `wireplumber` had restarted and held `SCHED_RR prio 20`).
   * All 3 freezes occurred **4–8 seconds after parallel `makechrootpkg` Rust builds started** (`22:43:06 → 22:43:11`, `22:51:18 → 22:51:22`, `22:58:43 → 22:58:51`).
   * Once builds finished (~`23:03:40`), the call ran **1h 41m (`22:59:52 → 00:41:16`) with zero underflows** on the exact same `2048/48000` Pro Audio graph.
3. **Graph timing context:** On the PreSonus Studio 26c in `pro-audio` mode (used by `kanso-audio-router` for 4ch output splitting) with `session.suspend-timeout-seconds = 0` (`configs/etc/wireplumber/wireplumber.conf.d/50-kanso-alsa-policy.conf`), capture (`pro-input-0`) drove the graph at `2048/48000` (`42.7 ms`, IRQ scheduling) while Discord's `playStream` requested `360/48000` (`7.5 ms`, `tlength = 1080` frames / `22.5 ms`). Note that `pw-top`'s `ERR` column is cumulative over the node's lifetime and cannot by itself prove per-event timestamps.

---

## 2. What Is Already Shipped

* **Fresh installs (post-`de9f7e5`):** `archiso/packages.x86_64` ships both `rtkit` (D-Bus auto-activated) and `realtime-privileges`, and `calamares/modules/users.conf` adds every created user to the `realtime` group.
* **Diagnostics (`kanso-audio-router diagnose [--json]`, commit `570cdc5`):**
  * `pipewire_realtime`: inspects `/proc/<pid>/task/<tid>/stat` for `pipewire` and `pipewire-pulse` `data-loop.*` threads—reporting `ok` when realtime (`SCHED_RR` / `SCHED_FIFO` / `SCHED_DEADLINE`), `warn` with restart guidance when non-realtime, and `unknown` if uninspectable.
  * `graph_timing`: reports active `pw-top` driver quantum/rate (ms + cumulative error count) alongside stream latency requests as informational context (`info` / `unknown`, never warning solely on a cycle-vs-hint difference).

---

## 3. Open Items to Confirm Before Changing Audio Defaults

Do **not** change global PipeWire/ALSA defaults (such as forcing a fixed `512`/`1024` ALSA period, disabling `disable-tsched` globally, re-enabling ALSA idle suspend, or adding Discord-specific `pipewire-pulse` buffer rules) until the following checks are completed:

1. **Validate calls under heavy CPU load with realtime `pipewire` active:**
   * Confirm `kanso-audio-router diagnose` reports `[ok] pipewire_realtime` (`SCHED_RR prio 20` on both `pipewire` and `pipewire-pulse`).
   * Run one or more 30+ minute Discord calls while imposing real CPU load (e.g., `makechrootpkg` / `cargo build` or gaming) using the unchanged Pro Audio output-split routing.
   * Check `~/.var/app/com.discordapp.Discord/config/discord/logs/discord-webrtc_0` for any `Playout underflow` entries and note the `graph_timing` values from `kanso-audio-router diagnose`.
   * **Decision gate:** If calls stay drop-free under heavy CPU load, no ALSA/PipeWire timing override is needed.
2. **Controlled per-interface ALSA timing test (only if underflows recur with RT active):**
   * If `Playout underflow` stalls still recur while `pipewire_realtime` is `[ok]`, test timer-based scheduling (`api.alsa.disable-tsched = false`) **scoped to the affected interface alone** first.
   * Verify both split output pairs, microphone capture, and timestamped underruns under load.
   * Before generalizing any ALSA timing change into a Kanso OS default, validate it on a second distinct split multichannel USB interface to ensure no regressions or XRUNs.
3. **Packaging & parity follow-ups (safe to land independently when ready):**
   * **Pre-`de9f7e5` upgraders (`N-1 → N`):** Neither `packages/kanso-audio-router/PKGBUILD` nor `packages/kanso-desktop-config/PKGBUILD` currently depends on `rtkit`. Adding `'rtkit'` to `kanso-audio-router` (or `kanso-desktop-config`) `depends` ensures older Kanso installations pull `rtkit` automatically on `pacman -Syu`.
   * **Live ISO user parity:** `archiso/airootfs/etc/sysusers.d/99-kanso-live.conf` currently adds `kanso` to `wheel`, `video`, `audio`, and `input`, but omits `realtime` (minor since `rtkit` covers the live session).
4. **Upstream boundary:** Discord's failure to recover a `WEBRTC VoiceEngine` playout stream after `audio_device_pulse_linux.cc: Playout underflow` is inside Discord's proprietary WebRTC binary. Kanso OS can only minimize underflow triggers, not patch recovery inside Discord itself.
