//! Golden test on the committed fixture: the real EMDF containers (ID14 / OAMD)
//! of 24 syncframes from an Apple Music Atmos stream with the audio payload
//! zeroed, plus a synthetic 5.1 tone bed (see fixtures/make_joc_fixture.py).
//!
//! The expected digests were rendered by am-hook-joc's native reference
//! harness from the same sources; the browser build must produce the same
//! samples, so any change to the DSP shows up here first.

use joc_core::binaural::{Controls, Scene};
use joc_core::rosella_filterbank::LATENCY_SAMPLES as ROSELLA_LATENCY;
use joc_core::sofa_binaural::head_rotation;
use joc_core::stream::{BinauralProfile, Mode, Stream, StreamConfig};
use joc_core::FRAME_SAMPLES;
use sha2::{Digest, Sha256};

const EAC3: &[u8] = include_bytes!("fixtures/joc_fixture.eac3");
const D2: &[u8] = include_bytes!("../../../web/joc/hrtf/D2.jochrtf");
const BUILTIN_ROSELLA: &[u8] =
    include_bytes!("../../../web/joc/rosella/builtin.personalized_headphone");
const APPLE_GENERAL: &[u8] = include_bytes!("../../../web/joc/apple/general.appleir");
const APPLE_MOVIE: &[u8] = include_bytes!("../../../web/joc/apple/movie.appleir");
const CHANNELS: usize = 6;
const TONES_HZ: [f64; 6] = [440.0, 554.0, 659.0, 880.0, 110.0, 55.0];
const AMPLITUDE: f64 = 0.08;

const SPEAKER_SHA256: &str = "6cc8dbbb89c34e2bdf1fd08d024d29ec5c9dc15a99835cf93164e1b8bca73ecd";
const BINAURAL_SHA256: &str = "88706ad9759e799efecfeeedddc768ef0b05f1ced32c8ee1ce6256f95976b3d8";

fn frames() -> Vec<&'static [u8]> {
    let mut out = Vec::new();
    let mut offset = 0;
    while offset + 4 <= EAC3.len() {
        let size = ((((EAC3[offset + 2] & 0x07) as usize) << 8 | EAC3[offset + 3] as usize) + 1) * 2;
        out.push(&EAC3[offset..offset + size]);
        offset += size;
    }
    out
}

fn bed(frames: usize) -> Vec<f32> {
    let mut bed = vec![0.0f32; frames * FRAME_SAMPLES * CHANNELS];
    for sample in 0..frames * FRAME_SAMPLES {
        let t = sample as f64 / 48000.0;
        for channel in 0..CHANNELS {
            let phase = 2.0 * std::f64::consts::PI * TONES_HZ[channel] * t + channel as f64 * 0.3;
            bed[sample * CHANNELS + channel] = (AMPLITUDE * phase.sin()) as f32;
        }
    }
    bed
}

/// Feeds the fixture the way joc/decode-worker.js does: one syncframe and its
/// core PCM at a time, with `flush_pending` at every sample boundary when asked.
fn render(mode: Mode, hrtf: Option<&[u8]>, flush_each: bool, finish: bool) -> Vec<f32> {
    let frames = frames();
    let bed = bed(frames.len());
    let config = StreamConfig { mode, hrtf: hrtf.map(<[u8]>::to_vec), ..StreamConfig::default() };
    let mut stream = Stream::new(config).expect("open");
    let mut out = Vec::new();
    let mut buffer = vec![0.0f32; 4096 * 2];
    let mut drain = |stream: &mut Stream, out: &mut Vec<f32>| loop {
        let count = stream.pull(&mut buffer, 4096).expect("pull");
        if count == 0 {
            break;
        }
        out.extend_from_slice(&buffer[..count * 2]);
    };
    for (index, frame) in frames.iter().enumerate() {
        stream.push_eac3(frame).expect("push_eac3");
        let pcm = &bed[index * FRAME_SAMPLES * CHANNELS..(index + 1) * FRAME_SAMPLES * CHANNELS];
        stream.push_pcm(pcm, CHANNELS).expect("push_pcm");
        if flush_each {
            stream.flush_pending().expect("flush_pending");
        }
        drain(&mut stream, &mut out);
    }
    stream.flush_pending().expect("flush_pending");
    if finish {
        stream.flush().expect("flush");
    }
    drain(&mut stream, &mut out);
    out
}

fn digest(samples: &[f32]) -> String {
    let mut hash = Sha256::new();
    for value in samples {
        hash.update(value.to_le_bytes());
    }
    hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |peak, value| {
        assert!(value.is_finite(), "non-finite sample");
        peak.max(value.abs())
    })
}

/// The stream keeps megabyte-sized fixed arrays; give the test a large stack.
fn on_big_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(f)
        .expect("spawn")
        .join()
        .expect("fixture test");
}

#[test]
fn speaker_matches_the_reference() {
    on_big_stack(|| {
        let out = render(Mode::Speaker20, None, false, false);
        assert_eq!(out.len(), 24 * FRAME_SAMPLES * 2);
        assert_eq!(digest(&out), SPEAKER_SHA256);
        let p = peak(&out);
        assert!(p > 0.1 && p < 1.5, "speaker peak={p}");
        // Rendering every syncframe at its sample boundary (as the worker does)
        // gives the same samples.
        assert_eq!(digest(&render(Mode::Speaker20, None, true, false)), SPEAKER_SHA256);
    });
}

#[test]
fn binaural_matches_the_reference() {
    on_big_stack(|| {
        let out = render(Mode::Binaural, Some(D2), false, false);
        // The kernel's 961-sample latency is trimmed at the start.
        assert_eq!(out.len(), (24 * FRAME_SAMPLES - joc_core::BINAURAL_LATENCY_SAMPLES) * 2);
        assert_eq!(digest(&out), BINAURAL_SHA256);
        let p = peak(&out);
        assert!(p > 0.05 && p < 1.5, "binaural peak={p}");
        assert_eq!(digest(&render(Mode::Binaural, Some(D2), true, false)), BINAURAL_SHA256);
    });
}

#[test]
fn binaural_flush_completes_the_programme_and_adds_the_room_tail() {
    on_big_stack(|| {
        let programme = render(Mode::Binaural, Some(D2), true, false);
        let finished = render(Mode::Binaural, Some(D2), true, true);
        assert!(finished.len() >= 24 * FRAME_SAMPLES * 2, "flush returns the held-back latency");
        assert_eq!(&finished[..programme.len()], &programme[..]);
        peak(&finished);
    });
}

#[test]
fn reset_starts_from_a_clean_state() {
    on_big_stack(|| {
        let frames = frames();
        let bed = bed(frames.len());
        let config = StreamConfig { mode: Mode::Binaural, hrtf: Some(D2.to_vec()), ..StreamConfig::default() };
        let mut stream = Stream::new(config).expect("open");
        for (index, frame) in frames.iter().take(10).enumerate() {
            stream.push_eac3(frame).expect("push_eac3");
            stream
                .push_pcm(&bed[index * FRAME_SAMPLES * CHANNELS..(index + 1) * FRAME_SAMPLES * CHANNELS], CHANNELS)
                .expect("push_pcm");
            stream.flush_pending().expect("flush_pending");
        }
        stream.reset();
        let mut out = Vec::new();
        let mut buffer = vec![0.0f32; 4096 * 2];
        for (index, frame) in frames.iter().enumerate() {
            stream.push_eac3(frame).expect("push_eac3");
            stream
                .push_pcm(&bed[index * FRAME_SAMPLES * CHANNELS..(index + 1) * FRAME_SAMPLES * CHANNELS], CHANNELS)
                .expect("push_pcm");
            stream.flush_pending().expect("flush_pending");
            loop {
                let count = stream.pull(&mut buffer, 4096).expect("pull");
                if count == 0 {
                    break;
                }
                out.extend_from_slice(&buffer[..count * 2]);
            }
        }
        assert_eq!(digest(&out), BINAURAL_SHA256);
    });
}

/// Renders the fixture with interactive controls set before the first frame.
fn render_with(controls: &Controls) -> (Vec<f32>, Vec<Scene>) {
    let frames = frames();
    let bed = bed(frames.len());
    let config = StreamConfig { mode: Mode::Binaural, hrtf: Some(D2.to_vec()), ..StreamConfig::default() };
    let mut stream = Stream::new(config).expect("open");
    stream.set_controls(controls);
    let mut out = Vec::new();
    let mut scenes = Vec::new();
    let mut buffer = vec![0.0f32; 4096 * 2];
    for (index, frame) in frames.iter().enumerate() {
        stream.push_eac3(frame).expect("push_eac3");
        stream
            .push_pcm(&bed[index * FRAME_SAMPLES * CHANNELS..(index + 1) * FRAME_SAMPLES * CHANNELS], CHANNELS)
            .expect("push_pcm");
        stream.flush_pending().expect("flush_pending");
        scenes.push(stream.take_scene().expect("binaural scene"));
        loop {
            let count = stream.pull(&mut buffer, 4096).expect("pull");
            if count == 0 {
                break;
            }
            out.extend_from_slice(&buffer[..count * 2]);
        }
    }
    (out, scenes)
}

#[test]
fn default_controls_keep_the_reference_output() {
    on_big_stack(|| {
        let (out, scenes) = render_with(&Controls::default());
        assert_eq!(digest(&out), BINAURAL_SHA256);
        // The scene follows the programme: the tone bed is audible and the objects have positions
        let last = scenes.last().expect("scenes");
        assert!(last.levels.iter().any(|level| *level > 1e-3), "levels: {:?}", last.levels);
        assert!(last.positions.iter().all(|p| p.iter().all(|v| v.is_finite() && v.abs() <= 1.0)));
    });
}

#[test]
fn controls_change_the_render() {
    on_big_stack(|| {
        let muted = Controls { gains: [0.0; 16], ..Controls::default() };
        let (out, _) = render_with(&muted);
        assert!(peak(&out) < 1e-6, "every source muted: peak {}", peak(&out));

        let turned = Controls {
            head: head_rotation(2.0, 0.3, 0.1),
            walk: [1.0, -2.0, 0.0],
            focus: 1.0,
            height: 2.0,
            ..Controls::default()
        };
        let (out, _) = render_with(&turned);
        assert_ne!(digest(&out), BINAURAL_SHA256);
        assert!(peak(&out) > 0.01 && peak(&out) < 2.0, "peak {}", peak(&out));

        // A walk outside the room is kept inside it
        let config = StreamConfig { mode: Mode::Binaural, hrtf: Some(D2.to_vec()), ..StreamConfig::default() };
        let mut stream = Stream::new(config).expect("open");
        stream.set_controls(&Controls { walk: [100.0, -100.0, f64::NAN], ..Controls::default() });
        let walk = stream.controls().expect("controls").walk;
        assert_eq!(walk, [8.5, -8.5, 0.0]);
    });
}

#[test]
fn every_shipped_field_renders() {
    let names = ["D1", "D2", "H3", "H4", "H5", "H6", "H7", "H8", "H9", "H10", "H11", "H12", "H13", "H14", "H15", "H16", "H17", "H18", "H19", "H20"];
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/joc/hrtf");
    on_big_stack(move || {
        for name in names {
            let bytes = std::fs::read(format!("{root}/{name}.jochrtf")).expect(name);
            let config = StreamConfig { mode: Mode::Binaural, hrtf: Some(bytes), ..StreamConfig::default() };
            let mut stream = Stream::new(config).expect(name);
            let frames = frames();
            let bed = bed(4);
            for (index, frame) in frames.iter().take(4).enumerate() {
                stream.push_eac3(frame).expect("push_eac3");
                stream
                    .push_pcm(&bed[index * FRAME_SAMPLES * CHANNELS..(index + 1) * FRAME_SAMPLES * CHANNELS], CHANNELS)
                    .expect("push_pcm");
            }
            stream.flush_pending().expect("flush_pending");
            let mut buffer = vec![0.0f32; 8192 * 2];
            let count = stream.pull(&mut buffer, 8192).expect("pull");
            assert!(count > 0, "{name}: no output");
            assert!(peak(&buffer[..count * 2]) > 0.0, "{name}: silent");
        }
    });
}

#[test]
fn rosella_renders_fixture_profiles_flush_and_controls() {
    on_big_stack(|| {
        let mid = render(Mode::Rosella, Some(BUILTIN_ROSELLA), true, false);
        assert_eq!(mid.len(), (24 * FRAME_SAMPLES - ROSELLA_LATENCY) * 2);
        let mid_peak = peak(&mid);
        assert!(mid_peak > 0.05 && mid_peak < 1.5, "rosella mid peak={mid_peak}");

        // Flush completes programme latency and appends decaying room tail.
        let finished = render(Mode::Rosella, Some(BUILTIN_ROSELLA), true, true);
        assert!(finished.len() >= 24 * FRAME_SAMPLES * 2);
        assert_eq!(&finished[..mid.len()], &mid[..]);
        peak(&finished);

        // Near / Mid / Far produce distinct outputs.
        let mut digests = Vec::new();
        for profile in [BinauralProfile::Near, BinauralProfile::Mid, BinauralProfile::Far] {
            let frames = frames();
            let bed = bed(frames.len());
            let config = StreamConfig {
                mode: Mode::Rosella,
                binaural_profile: profile,
                hrtf: Some(BUILTIN_ROSELLA.to_vec()),
                ..StreamConfig::default()
            };
            let mut stream = Stream::new(config).expect("open rosella");
            let mut out = Vec::new();
            let mut buffer = vec![0.0f32; 4096 * 2];
            for (index, frame) in frames.iter().enumerate() {
                stream.push_eac3(frame).expect("push_eac3");
                stream
                    .push_pcm(&bed[index * FRAME_SAMPLES * CHANNELS..(index + 1) * FRAME_SAMPLES * CHANNELS], CHANNELS)
                    .expect("push_pcm");
                stream.flush_pending().expect("flush_pending");
                loop {
                    let count = stream.pull(&mut buffer, 4096).expect("pull");
                    if count == 0 { break; }
                    out.extend_from_slice(&buffer[..count * 2]);
                }
            }
            assert!(peak(&out) > 0.05);
            let scene = stream.take_scene().expect("rosella scene");
            assert!(scene.levels.iter().any(|&v| v > 1e-3));
            digests.push(digest(&out));
        }
        assert_ne!(digests[0], digests[1]);
        assert_ne!(digests[1], digests[2]);

        // Controls (head rotation + walk clamping) affect output.
        let config = StreamConfig {
            mode: Mode::Rosella,
            hrtf: Some(BUILTIN_ROSELLA.to_vec()),
            ..StreamConfig::default()
        };
        let mut stream = Stream::new(config).expect("open rosella");
        stream.set_controls(&Controls {
            head: head_rotation(1.4, 0.2, -0.1),
            walk: [100.0, -100.0, f64::NAN],
            focus: 0.7,
            height: 1.5,
            ..Controls::default()
        });
        assert_eq!(stream.controls().unwrap().walk, [8.5, -8.5, 0.0]);
        let frames = frames();
        let bed = bed(frames.len());
        let mut turned = Vec::new();
        let mut buffer = vec![0.0f32; 4096 * 2];
        for (index, frame) in frames.iter().enumerate() {
            stream.push_eac3(frame).expect("push_eac3");
            stream
                .push_pcm(&bed[index * FRAME_SAMPLES * CHANNELS..(index + 1) * FRAME_SAMPLES * CHANNELS], CHANNELS)
                .expect("push_pcm");
            stream.flush_pending().expect("flush_pending");
            loop {
                let count = stream.pull(&mut buffer, 4096).expect("pull");
                if count == 0 { break; }
                turned.extend_from_slice(&buffer[..count * 2]);
            }
        }
        assert_ne!(digest(&turned), digests[1]);
        assert!(peak(&turned) > 0.01 && peak(&turned) < 2.0);
    });
}

#[test]
fn apple_renders_fixture_presets_flush_pose_layers_and_reset() {
    on_big_stack(|| {
        // 校验损坏的预设包会被拒绝
        let mut corrupt = APPLE_GENERAL.to_vec();
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0xff;
        assert!(Stream::new(StreamConfig { mode: Mode::Apple, hrtf: Some(corrupt), ..StreamConfig::default() }).is_err());

        // General 与 Movie 预设渲染结果非静音、有限且互相区分
        let gen_out = render(Mode::Apple, Some(APPLE_GENERAL), true, false);
        let mov_out = render(Mode::Apple, Some(APPLE_MOVIE), true, false);
        assert_eq!(gen_out.len(), (24 * FRAME_SAMPLES - 818) * 2);
        assert_eq!(mov_out.len(), (24 * FRAME_SAMPLES - 818) * 2);
        let gen_peak = peak(&gen_out);
        let mov_peak = peak(&mov_out);
        assert!(gen_peak > 0.05 && gen_peak < 1.5, "apple general peak={gen_peak}");
        assert!(mov_peak > 0.05 && mov_peak < 1.5, "apple movie peak={mov_peak}");
        let gen_digest = digest(&gen_out);
        assert_ne!(gen_digest, digest(&mov_out));

        // Flush 补齐管线延迟与房间尾音，前缀与流式输出逐样本一致
        let finished = render(Mode::Apple, Some(APPLE_GENERAL), true, true);
        assert!(finished.len() >= 24 * FRAME_SAMPLES * 2);
        assert_eq!(&finished[..gen_out.len()], &gen_out[..]);
        peak(&finished);

        // Reset 后重播应与首次渲染逐位一致，同时验证姿态、三层开关、静音与场景导出
        let frames = frames();
        let bed = bed(frames.len());
        let mut stream = Stream::new(StreamConfig {
            mode: Mode::Apple,
            hrtf: Some(APPLE_GENERAL.to_vec()),
            ..StreamConfig::default()
        })
        .expect("open apple");

        let run_stream = |stream: &mut Stream| -> (Vec<f32>, [f32; 64], bool) {
            let mut out = Vec::new();
            let mut buf = vec![0.0f32; 4096 * 2];
            let mut last_scene = [0.0f32; 64];
            let mut has_scene = false;
            for (index, frame) in frames.iter().enumerate() {
                stream.push_eac3(frame).expect("push_eac3");
                stream
                    .push_pcm(&bed[index * FRAME_SAMPLES * CHANNELS..(index + 1) * FRAME_SAMPLES * CHANNELS], CHANNELS)
                    .expect("push_pcm");
                stream.flush_pending().expect("flush_pending");
                let mut cur = [0.0f32; 64];
                if stream.write_apple_scene(&mut cur) {
                    last_scene = cur;
                    has_scene = true;
                }
                loop {
                    let n = stream.pull(&mut buf, 4096).expect("pull");
                    if n == 0 {
                        break;
                    }
                    out.extend_from_slice(&buf[..n * 2]);
                }
            }
            (out, last_scene, has_scene)
        };

        // 先跑 8 帧再 reset，验证完全恢复干净状态
        for (index, frame) in frames.iter().take(8).enumerate() {
            stream.push_eac3(frame).expect("push_eac3");
            stream
                .push_pcm(&bed[index * FRAME_SAMPLES * CHANNELS..(index + 1) * FRAME_SAMPLES * CHANNELS], CHANNELS)
                .expect("push_pcm");
            stream.flush_pending().expect("flush_pending");
        }
        stream.reset();
        let (after_reset, scene, has_scene) = run_stream(&mut stream);
        assert_eq!(digest(&after_reset), gen_digest);
        assert!(has_scene);
        assert!(scene[45..61].iter().any(|&v| v > 1e-3), "apple scene levels: {:?}", &scene[45..61]);
        assert!(scene[..45].iter().any(|v| v.is_finite()));

        // 转头应明显改变输出
        stream.reset();
        stream.set_apple_pose(1.2, 0.2, 0.0).expect("pose");
        let (turned, _, _) = run_stream(&mut stream);
        assert_ne!(digest(&turned), gen_digest);
        assert!(peak(&turned) > 0.01);

        // 图层掩码设为 0 应静音；只开直达层（1）应与全开（7）不同
        stream.reset();
        stream.set_apple_pose(0.0, 0.0, 0.0).expect("pose");
        stream.set_apple_layers(0);
        let (layers_off, _, _) = run_stream(&mut stream);
        assert!(peak(&layers_off) < 1e-5, "layers=0 peak={}", peak(&layers_off));

        stream.reset();
        stream.set_apple_layers(1);
        let (direct_only, _, _) = run_stream(&mut stream);
        assert_ne!(digest(&direct_only), gen_digest);
        assert!(peak(&direct_only) > 0.05);

        // 全静音增益应静音
        stream.reset();
        stream.set_apple_layers(7);
        stream.set_controls(&Controls { gains: [0.0; 16], ..Controls::default() });
        let (muted, _, _) = run_stream(&mut stream);
        assert!(peak(&muted) < 1e-5, "muted peak={}", peak(&muted));
    });
}

