pub mod config;
pub mod diagnostics;
pub mod ipc;
pub mod model;
pub mod planner;
pub mod policy;

#[cfg(test)]
mod tests {
    use super::config::*;
    use super::diagnostics::*;
    use super::ipc::*;
    use super::model::*;
    use super::planner::*;
    use super::policy::*;
    use tempfile::TempDir;

    fn sample_multichannel_node(positions: &[&str], profile: &str) -> HardwareNode {
        HardwareNode {
            id: 63,
            serial: 63,
            node_name: format!("alsa_output.usb-Acme_Audio_4x4_0001-00.{profile}"),
            description: "Acme Audio 4x4".to_string(),
            media_class: "Audio/Sink".to_string(),
            device_id: 48,
            device_name: "alsa_card.usb-Acme_Audio_4x4_0001-00".to_string(),
            device_bus_id: "usb-Acme_Audio_4x4_0001-00".to_string(),
            device_serial: "Acme_Audio_4x4_0001".to_string(),
            alsa_components: "USB1234:5678".to_string(),
            profile_name: profile.to_string(),
            channels: positions.len() as u32,
            positions: positions.iter().map(|s| s.to_string()).collect(),
            is_split_parent: false,
            is_ucm_split: false,
            kanso_managed: false,
            kanso_route_id: String::new(),
            kanso_parent_node: String::new(),
        }
    }

    fn sample_input_node(positions: &[&str]) -> HardwareNode {
        HardwareNode {
            id: 64,
            serial: 64,
            node_name: "alsa_input.usb-Acme_Audio_4x4_0001-00.pro-input-0".to_string(),
            description: "Acme Audio 4x4 Pro".to_string(),
            media_class: "Audio/Source".to_string(),
            device_id: 48,
            device_name: "alsa_card.usb-Acme_Audio_4x4_0001-00".to_string(),
            device_bus_id: "usb-Acme_Audio_4x4_0001-00".to_string(),
            device_serial: "Acme_Audio_4x4_0001".to_string(),
            alsa_components: "USB1234:5678".to_string(),
            profile_name: "pro-audio".to_string(),
            channels: positions.len() as u32,
            positions: positions.iter().map(|s| s.to_string()).collect(),
            is_split_parent: false,
            is_ucm_split: false,
            kanso_managed: false,
            kanso_route_id: String::new(),
            kanso_parent_node: String::new(),
        }
    }

    #[test]
    fn partial_and_empty_config_deserializes_with_defaults() {
        let empty: AudioRoutingConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.version, 1);
        assert!(empty.policy.block_webrtc_agc);
        assert!(!empty.policy.bluetooth_autoswitch_hfp);
        assert_eq!(empty.policy.bluetooth_ldac_quality, LdacQuality::Auto);
        assert!(!empty.policy.bluetooth_disable_le_audio);
        assert_eq!(empty.policy.latency_preset, LatencyPreset::Dynamic);
        assert!(empty.policy.hide_split_parent_nodes);
        assert!(!empty.voice_processing.enabled);
        assert!(empty.voice_processing.noise_suppression);
        assert_eq!(empty.voice_processing.vad_threshold, 50);

        let partial: AudioRoutingConfig = serde_json::from_str(
            r#"{
                "policy": { "latency_preset": "pro", "bluetooth_ldac_quality": "hq" },
                "output_splits": [{ "id": "dac-1", "device_match": "usb-Acme_Audio_4x4_0001-00", "pairs": [{ "id": "main", "channels": [0, 1] }] }]
            }"#,
        )
        .unwrap();
        assert_eq!(partial.policy.latency_preset.force_quantum(), 128);
        assert_eq!(partial.policy.bluetooth_ldac_quality, LdacQuality::Hq);
        assert!(partial.policy.block_webrtc_agc);
        assert!(partial.output_splits[0].enabled);
        assert!(partial.output_splits[0].hide_parent);
        assert_eq!(partial.output_splits[0].profile_mode, ProfileMode::ProAudio);
        assert_eq!(
            partial.output_splits[0].pairs[0].icon,
            "audio-speakers-symbolic"
        );
    }

    #[test]
    fn latency_preset_quantum_mapping() {
        assert_eq!(LatencyPreset::Dynamic.force_quantum(), 0);
        assert_eq!(LatencyPreset::Balanced.force_quantum(), 512);
        assert_eq!(LatencyPreset::Low.force_quantum(), 256);
        assert_eq!(LatencyPreset::Pro.force_quantum(), 128);
    }

    #[test]
    fn audio_positions_parse_and_resolve_dynamically() {
        assert_eq!(
            parse_audio_positions("[ FL, FR, RL, RR ]"),
            vec!["FL", "FR", "RL", "RR"]
        );
        assert_eq!(
            parse_audio_positions("[ AUX0 AUX1 AUX2 AUX3 ]"),
            vec!["AUX0", "AUX1", "AUX2", "AUX3"]
        );

        let surround = parse_audio_positions("[ FL, FR, RL, RR ]");
        assert_eq!(
            resolve_channel_positions(&surround, &[0, 1]),
            vec!["FL", "FR"]
        );
        assert_eq!(
            resolve_channel_positions(&surround, &[2, 3]),
            vec!["RL", "RR"]
        );
        // Out-of-bounds falls back cleanly to AUX{idx}
        assert_eq!(
            resolve_channel_positions(&surround, &[4, 5]),
            vec!["AUX4", "AUX5"]
        );

        let pro = parse_audio_positions("[ AUX0 AUX1 AUX2 AUX3 ]");
        assert_eq!(
            resolve_channel_positions(&pro, &[2, 3]),
            vec!["AUX2", "AUX3"]
        );
    }

    #[test]
    fn plan_output_split_works_in_both_pro_audio_and_surround_modes() {
        let cfg = AudioRoutingConfig {
            output_splits: vec![OutputSplit {
                id: "iface-out".to_string(),
                enabled: true,
                device_match: "usb-Acme_Audio_4x4_0001-00".to_string(),
                device_label: "Acme 4x4".to_string(),
                profile_mode: ProfileMode::Current,
                hide_parent: true,
                pairs: vec![
                    OutputSplitPair {
                        id: "monitors".to_string(),
                        name: "Monitors (1-2)".to_string(),
                        icon: "audio-speakers-symbolic".to_string(),
                        channels: vec![0, 1],
                    },
                    OutputSplitPair {
                        id: "phones".to_string(),
                        name: "Headphones (3-4)".to_string(),
                        icon: "audio-headphones-symbolic".to_string(),
                        channels: vec![2, 3],
                    },
                ],
            }],
            ..Default::default()
        };

        // Surround 4.0 positions
        let hw_surround = vec![sample_multichannel_node(
            &["FL", "FR", "RL", "RR"],
            "analog-surround-40",
        )];
        let plan_surround = plan_routes(&cfg, &hw_surround, true);
        assert_eq!(plan_surround.modules.len(), 2);
        assert_eq!(
            plan_surround.modules[0].node_name,
            "kanso_split_iface_out_monitors"
        );
        assert!(plan_surround.modules[0]
            .pw_args_spa_json
            .contains("audio.position = [ FL FR ]"));
        assert!(plan_surround.modules[0]
            .pw_args_spa_json
            .contains("media.class = \"Stream/Output/Audio/Internal\""));
        assert!(plan_surround.modules[0]
            .pw_args_spa_json
            .contains("kanso.internal = \"1\""));
        assert!(plan_surround.modules[0]
            .pw_args_spa_json
            .contains("device.icon-name = \"audio-speakers\""));

        assert_eq!(
            plan_surround.modules[1].node_name,
            "kanso_split_iface_out_phones"
        );
        assert!(plan_surround.modules[1]
            .pw_args_spa_json
            .contains("audio.position = [ RL RR ]"));
        assert!(plan_surround.modules[1]
            .pw_args_spa_json
            .contains("device.icon-name = \"audio-headphones\""));
        assert!(plan_surround.modules[1]
            .pw_args_spa_json
            .contains("priority.session = 1990"));

        // Pro Audio AUX0..AUX3 positions
        let hw_pro = vec![sample_multichannel_node(
            &["AUX0", "AUX1", "AUX2", "AUX3"],
            "pro-output-0",
        )];
        let plan_pro = plan_routes(&cfg, &hw_pro, true);
        assert_eq!(plan_pro.modules.len(), 2);
        assert!(plan_pro.modules[0]
            .pw_args_spa_json
            .contains("audio.position = [ AUX0 AUX1 ]"));
        assert!(plan_pro.modules[1]
            .pw_args_spa_json
            .contains("audio.position = [ AUX2 AUX3 ]"));
    }

    #[test]
    fn plan_input_split_mono_and_mirror_and_virtual_channel() {
        let cfg = AudioRoutingConfig {
            input_splits: vec![InputSplit {
                id: "mic-ch1".to_string(),
                enabled: true,
                device_match: "usb-Acme_Audio_4x4_0001-00".to_string(),
                device_label: "Acme 4x4".to_string(),
                name: "Mic 1 (Mono)".to_string(),
                mode: InputSplitMode::Mono,
                channels: vec![0],
            }],
            mirrors: vec![MirrorRoute {
                id: "desk-all".to_string(),
                enabled: true,
                name: "Monitors + Headphones".to_string(),
                targets: vec![
                    "kanso_split_iface_out_monitors".to_string(),
                    "kanso_split_iface_out_phones".to_string(),
                ],
                latency_compensate: true,
            }],
            virtual_channels: vec![VirtualChannel {
                id: "game".to_string(),
                enabled: true,
                name: "Game Audio".to_string(),
                role: VirtualChannelRole::Game,
                target_sink: String::new(),
            }],
            ..Default::default()
        };

        let hw = vec![sample_input_node(&["AUX0", "AUX1"])];
        let plan = plan_routes(&cfg, &hw, true);
        assert_eq!(plan.modules.len(), 3);

        // Input split
        let mic = &plan.modules[0];
        assert_eq!(mic.node_name, "kanso_mic_mic_ch1");
        assert!(mic
            .pw_args_spa_json
            .contains("media.class = \"Stream/Input/Audio/Internal\""));
        assert!(mic
            .pw_args_spa_json
            .contains("media.class = \"Audio/Source\""));
        assert!(mic.pw_args_spa_json.contains("audio.position = [ AUX0 ]"));
        assert!(mic.pw_args_spa_json.contains("audio.position = [ MONO ]"));

        // Mirror
        let mirror = &plan.modules[1];
        assert_eq!(mirror.node_name, "kanso_mirror_desk_all");
        assert_eq!(mirror.pw_module_name, MODULE_COMBINE_STREAM);
        assert!(mirror.pw_args_spa_json.contains("combine.mode = sink"));
        assert!(mirror
            .pw_args_spa_json
            .contains("combine.latency-compensate = true"));
        assert!(mirror
            .pw_args_spa_json
            .contains("kanso_split_iface_out_monitors"));
        assert!(mirror
            .pw_args_spa_json
            .contains("kanso_split_iface_out_phones"));

        // Virtual channel (default sink routing -> no target.object)
        let vchan = &plan.modules[2];
        assert_eq!(vchan.node_name, "kanso_vchan_game");
        assert_eq!(vchan.pw_module_name, MODULE_LOOPBACK);
        assert!(vchan.pw_args_spa_json.contains("priority.session = 1700"));
        assert!(!vchan.pw_args_spa_json.contains("target.object"));
    }

    #[test]
    fn voice_processing_chains_aec_before_rnnoise_and_handles_missing_plugin() {
        let cfg = AudioRoutingConfig {
            voice_processing: VoiceProcessingConfig {
                enabled: true,
                target_source: "kanso_mic_mic_ch1".to_string(),
                echo_cancel: true,
                noise_suppression: true,
                vad_threshold: 65,
            },
            ..Default::default()
        };

        let plan_ok = plan_routes(&cfg, &[], true);
        assert_eq!(plan_ok.modules.len(), 2);
        // AEC MUST be first
        assert_eq!(plan_ok.modules[0].pw_module_name, MODULE_ECHO_CANCEL);
        assert_eq!(plan_ok.modules[0].node_name, VOICE_AEC_NODE_NAME);
        assert!(plan_ok.modules[0]
            .pw_args_spa_json
            .contains("media.class = \"Audio/Source/Internal\""));
        assert!(plan_ok.modules[0]
            .pw_args_spa_json
            .contains("webrtc.gain_control = false"));
        assert!(plan_ok.modules[0]
            .pw_args_spa_json
            .contains("webrtc.noise_suppression = false"));
        assert!(plan_ok.modules[0]
            .pw_args_spa_json
            .contains("target.object = \"kanso_mic_mic_ch1\""));

        // RNNoise MUST be second targeting kanso_voice_aec
        assert_eq!(plan_ok.modules[1].pw_module_name, MODULE_FILTER_CHAIN);
        assert_eq!(plan_ok.modules[1].node_name, VOICE_CLEAN_NODE_NAME);
        assert!(plan_ok.modules[1]
            .pw_args_spa_json
            .contains("target.object = \"kanso_voice_aec\""));
        assert!(plan_ok.modules[1]
            .pw_args_spa_json
            .contains("\"VAD Threshold (%)\" = 65.0"));
        assert!(plan_ok.modules[1]
            .pw_args_spa_json
            .contains("priority.session = 2100"));

        // Missing LADSPA plugin produces graceful error route, not panic
        let plan_missing = plan_routes(&cfg, &[], false);
        assert!(plan_missing.modules.is_empty());
        assert_eq!(plan_missing.inactive_routes.len(), 1);
        assert_eq!(plan_missing.inactive_routes[0].state, "error");
    }

    #[test]
    fn wireplumber_and_pulse_policy_generation_and_atomic_write() {
        let dir = TempDir::new().unwrap();
        let mut cfg = AudioRoutingConfig::default();
        cfg.policy.block_webrtc_agc = false;
        cfg.policy.bluetooth_autoswitch_hfp = true;
        cfg.policy.bluetooth_ldac_quality = LdacQuality::Hq;
        cfg.policy.bluetooth_disable_le_audio = true;
        cfg.output_splits.push(OutputSplit {
            id: "usb-out".to_string(),
            enabled: true,
            device_match: "usb-Acme_Audio_4x4_0001-00".to_string(),
            device_label: "Acme".to_string(),
            profile_mode: ProfileMode::ProAudio,
            hide_parent: true,
            pairs: vec![],
        });
        cfg.device_quirks.push(DeviceQuirk {
            match_id: "usb-Headset_0002-00".to_string(),
            description: "Headset".to_string(),
            force_profile: String::new(),
            soft_mixer: true,
            ignore_db: true,
            headroom: 1024,
            disable_batch: true,
            hidden: false,
            priority_session: 1400,
        });

        let wp = render_wireplumber_policy(&cfg);
        assert!(wp.contains("\"bluetooth.autoswitch-to-headset-profile\" = true"));
        assert!(wp.contains("\"bluez5.a2dp.ldac.quality\" = \"hq\""));
        assert!(wp.contains("\"bluez5.roles\" = [ \"a2dp_sink\""));
        assert!(!wp.contains("bap_sink"));
        assert!(wp.contains("\"device.profile\" = \"pro-audio\""));
        assert!(wp.contains(&format!(
            "\"priority.session\" = {}",
            crate::policy::SPLIT_PARENT_PRIORITY_SESSION
        )));
        assert!(wp.contains("\"priority.session\" = 1400"));
        assert!(!wp.contains("\"priority.session\" = 0"));
        const _: () = {
            assert!(crate::policy::SPLIT_PARENT_PRIORITY_SESSION < 1700);
            assert!(crate::policy::SPLIT_PARENT_PRIORITY_SESSION > 1200);
        };
        assert!(!wp.contains("node.disabled"));
        assert!(wp.contains("\"api.alsa.soft-mixer\" = true"));
        assert!(wp.contains("\"api.alsa.ignore-dB\" = true"));
        assert!(wp.contains("\"api.alsa.headroom\" = 1024"));
        assert!(wp.contains("\"api.alsa.disable-batch\" = true"));

        let res1 = apply_policy_files_in(&cfg, dir.path()).unwrap();
        assert!(res1.wireplumber_changed);
        assert!(res1.pipewire_pulse_changed);
        assert!(res1.pipewire_pulse_path.exists());

        // Second apply with no changes reports unchanged
        let res2 = apply_policy_files_in(&cfg, dir.path()).unwrap();
        assert!(!res2.wireplumber_changed);
        assert!(!res2.pipewire_pulse_changed);

        // Re-enabling block_webrtc_agc removes the user override cleanly
        cfg.policy.block_webrtc_agc = true;
        let res3 = apply_policy_files_in(&cfg, dir.path()).unwrap();
        assert!(!res3.wireplumber_changed);
        assert!(res3.pipewire_pulse_changed);
        assert!(!res3.pipewire_pulse_path.exists());
    }

    #[test]
    fn ucm_split_and_unsplit_multichannel_detection() {
        assert!(detect_ucm_split(
            "alsa_output.usb-Generic-00.HiFi__Speaker__sink",
            "HiFi: Speaker: sink",
            false,
            false
        ));
        assert!(!detect_ucm_split(
            "alsa_output.usb-Acme-00.analog-surround-40",
            "analog-surround-40",
            false,
            false
        ));

        let mut nodes = vec![sample_multichannel_node(
            &["FL", "FR", "RL", "RR"],
            "analog-surround-40",
        )];
        assert_eq!(find_unsplit_multichannel_devices(&nodes).len(), 1);

        let cfg = AudioRoutingConfig {
            output_splits: vec![OutputSplit {
                id: "acme".to_string(),
                enabled: true,
                device_match: "usb-Acme_Audio_4x4_0001-00".to_string(),
                device_label: "Acme".to_string(),
                profile_mode: ProfileMode::Current,
                hide_parent: true,
                pairs: vec![OutputSplitPair {
                    id: "main".to_string(),
                    name: "Main".to_string(),
                    icon: "audio-speakers-symbolic".to_string(),
                    channels: vec![0, 1],
                }],
            }],
            ..Default::default()
        };
        mark_split_parents(&mut nodes, &cfg);
        assert!(nodes[0].is_split_parent);
        assert!(find_unsplit_multichannel_devices(&nodes).is_empty());
    }

    #[test]
    fn ipc_roundtrip_serialization() {
        let req = IpcRequest::Reload;
        let json = serde_json::to_string(&req).unwrap();
        assert_eq!(json, r#"{"cmd":"reload"}"#);
        assert_eq!(serde_json::from_str::<IpcRequest>(&json).unwrap(), req);

        let resp = IpcResponse::ok_message("reloaded");
        let rjson = serde_json::to_string(&resp).unwrap();
        let parsed: IpcResponse = serde_json::from_str(&rjson).unwrap();
        assert!(parsed.ok);
        assert_eq!(parsed.message.as_deref(), Some("reloaded"));
    }

    #[test]
    fn validation_catches_invalid_entries() {
        let cfg = AudioRoutingConfig {
            voice_processing: VoiceProcessingConfig {
                enabled: true,
                vad_threshold: 120,
                ..Default::default()
            },
            output_splits: vec![OutputSplit {
                id: "".to_string(),
                device_match: "".to_string(),
                pairs: vec![OutputSplitPair {
                    id: "".to_string(),
                    channels: vec![],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let issues = validate_config(&cfg);
        assert!(issues
            .iter()
            .any(|i| i.field == "voice_processing.vad_threshold"));
        assert!(issues.iter().any(|i| i.field == "output_splits[0].id"));
        assert!(issues
            .iter()
            .any(|i| i.field == "output_splits[0].device_match"));
        assert!(issues
            .iter()
            .any(|i| i.field == "output_splits[0].pairs[0].channels"));
    }

    fn fake_proc_stat(tid: u32, comm: &str, nice: i32, rt_prio: u32, policy: u32) -> String {
        // Fields #3..#41 (39 fields after `(<comm>) `):
        // index 16 = nice, index 37 = rt_priority, index 38 = policy.
        let mut fields = vec!["0".to_string(); 39];
        fields[0] = "S".to_string();
        fields[16] = nice.to_string();
        fields[37] = rt_prio.to_string();
        fields[38] = policy.to_string();
        format!("{tid} ({comm}) {}", fields.join(" "))
    }

    #[test]
    fn parse_proc_task_stat_extracts_sched_policy_and_handles_parens() {
        let non_rt = fake_proc_stat(1547, "data-loop.0", 0, 0, 0);
        let parsed = parse_proc_task_stat("pipewire", 1537, 1547, &non_rt).unwrap();
        assert_eq!(parsed.thread_name, "data-loop.0");
        assert_eq!(parsed.policy, "SCHED_OTHER");
        assert_eq!(parsed.rt_priority, 0);
        assert_eq!(parsed.nice, 0);
        assert!(!parsed.is_realtime);

        let rr = fake_proc_stat(77459, "data-loop.0", 0, 20, 2);
        let parsed_rr = parse_proc_task_stat("pipewire-pulse", 77447, 77459, &rr).unwrap();
        assert_eq!(parsed_rr.policy, "SCHED_RR");
        assert_eq!(parsed_rr.rt_priority, 20);
        assert!(parsed_rr.is_realtime);

        let fifo = fake_proc_stat(9001, "data-loop (1)", -11, 50, 1);
        let parsed_fifo = parse_proc_task_stat("pipewire", 9000, 9001, &fifo).unwrap();
        assert_eq!(parsed_fifo.thread_name, "data-loop (1)");
        assert_eq!(parsed_fifo.policy, "SCHED_FIFO");
        assert_eq!(parsed_fifo.nice, -11);
        assert!(parsed_fifo.is_realtime);

        let dl = fake_proc_stat(9002, "data-loop.2", 0, 0, 6);
        let parsed_dl = parse_proc_task_stat("pipewire", 9000, 9002, &dl).unwrap();
        assert_eq!(parsed_dl.policy, "SCHED_DEADLINE");
        assert!(parsed_dl.is_realtime);

        assert!(parse_proc_task_stat("pipewire", 1, 1, "1 (broken) S 0").is_none());
    }

    #[test]
    fn evaluate_pipewire_realtime_distinguishes_ok_warn_and_unknown() {
        let pw_non_rt = parse_proc_task_stat(
            "pipewire",
            1537,
            1547,
            &fake_proc_stat(1547, "data-loop.0", 0, 0, 0),
        )
        .unwrap();
        let pw_rt = parse_proc_task_stat(
            "pipewire",
            1537,
            1547,
            &fake_proc_stat(1547, "data-loop.0", 0, 20, 2),
        )
        .unwrap();
        let pulse_rt = parse_proc_task_stat(
            "pipewire-pulse",
            77447,
            77459,
            &fake_proc_stat(77459, "data-loop.0", 0, 20, 2),
        )
        .unwrap();
        let main_thread = parse_proc_task_stat(
            "pipewire",
            1537,
            1537,
            &fake_proc_stat(1537, "pipewire", -11, 0, 0),
        )
        .unwrap();

        // All audio data-loop threads realtime (non-audio main thread ignored) => ok
        let (outcome_ok, chk_ok, rec_ok) = evaluate_pipewire_realtime(
            &[main_thread.clone(), pw_rt, pulse_rt.clone()],
            true,
            true,
            false,
        );
        assert_eq!(outcome_ok, RealtimeCheckOutcome::Ok);
        assert_eq!(chk_ok.status, "ok");
        assert!(chk_ok.detail.contains("SCHED_RR prio 20"));
        assert!(rec_ok.is_none());

        // Main pipewire data-loop lacks RT even though rtkit is available => warn + restart recommendation
        let (outcome_warn, chk_warn, rec_warn) =
            evaluate_pipewire_realtime(&[main_thread, pw_non_rt, pulse_rt], true, true, false);
        assert_eq!(outcome_warn, RealtimeCheckOutcome::Warn);
        assert_eq!(chk_warn.status, "warn");
        assert!(chk_warn.detail.contains("SCHED_OTHER"));
        assert!(rec_warn.as_deref().unwrap().contains("restart pipewire"));

        // Uninspectable (headless / pipewire not running) => unknown, no false warning
        let (outcome_unk, chk_unk, rec_unk) = evaluate_pipewire_realtime(&[], false, true, false);
        assert_eq!(outcome_unk, RealtimeCheckOutcome::Unknown);
        assert_eq!(chk_unk.status, "unknown");
        assert!(rec_unk.is_none());
    }

    #[test]
    fn parse_and_evaluate_pw_top_graph_timing_as_context_only() {
        let sample = "\
S   ID  QUANT   RATE    WAIT    BUSY   W/Q   B/Q  ERR FORMAT           NAME 
C  183      0      0    ---     ---   ---   ---     0                  alsa_input.usb-Acme-00.pro-input-0
C  303      0      0    ---     ---   ---   ---     0                  WEBRTC VoiceEngine
S   ID  QUANT   RATE    WAIT    BUSY   W/Q   B/Q  ERR FORMAT           NAME 
I   29      0      0   0.0us   0.0us  ???   ???     0                  Dummy-Driver
R  183   2048  48000  34.9us   0.6us  0.00  0.00    3    S32LE 2 48000 alsa_input.usb-Acme-00.pro-input-0
R   75      0      0   4.3us   5.8us  0.00  0.00    0    S32LE 4 48000  + alsa_output.usb-Acme-00.pro-output-0
R  110      0      0   4.9us   3.5us  0.00  0.00    0         F32P 2 0  + kanso_split_acme_out_main
R  303    360  48000  14.9us   9.1us  0.00  0.00    0    S16LE 2 48000  + WEBRTC VoiceEngine
R  290   1440  48000  25.7us   5.7us  0.00  0.00    0    S16LE 2 48000  + WEBRTC VoiceEngine
I  132   2048  48000   2.7us   3.9us  0.00  0.00    0    S16LE 2 48000 alsa_output.usb-Generic-00.HiFi__SPDIF__sink
";

        let graphs = parse_pw_top_snapshot(sample).unwrap();
        assert_eq!(graphs.len(), 1);
        let g = &graphs[0];
        assert_eq!(g.driver_id, 183);
        assert_eq!(g.driver_name, "alsa_input.usb-Acme-00.pro-input-0");
        assert_eq!(g.quantum, 2048);
        assert_eq!(g.rate, 48000);
        assert_eq!(g.cycle_us, Some(42667));
        assert_eq!(g.errors, 3);
        assert_eq!(g.streams.len(), 4);
        assert_eq!(g.streams[2].name, "WEBRTC VoiceEngine");
        assert_eq!(g.streams[2].requested_quantum, 360);
        assert_eq!(g.streams[2].requested_us, Some(7500));

        // Context check MUST be "info" (never "warn") even though 2048 > 360
        let chk = evaluate_graph_timing(Some(&graphs));
        assert_eq!(chk.name, "graph_timing");
        assert_eq!(chk.status, "info");
        assert!(chk
            .detail
            .contains("2048/48000 (42.7 ms, cumulative err=3)"));
        assert!(chk
            .detail
            .contains("WEBRTC VoiceEngine req 360/48000 (7.5 ms)"));
        assert!(chk
            .detail
            .contains("WEBRTC VoiceEngine req 1440/48000 (30.0 ms)"));

        // Idle snapshot => info (no active running audio graph)
        let idle = "\
S   ID  QUANT   RATE    WAIT    BUSY   W/Q   B/Q  ERR FORMAT           NAME 
I   29      0      0   0.0us   0.0us  ???   ???     0                  Dummy-Driver
";
        let idle_graphs = parse_pw_top_snapshot(idle).unwrap();
        assert!(idle_graphs.is_empty());
        let idle_chk = evaluate_graph_timing(Some(&idle_graphs));
        assert_eq!(idle_chk.status, "info");

        // Unparseable / unavailable => unknown
        assert!(parse_pw_top_snapshot("error: cannot connect").is_none());
        let unk_chk = evaluate_graph_timing(None);
        assert_eq!(unk_chk.status, "unknown");
    }
}
