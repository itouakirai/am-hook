//! 立体声空间音频（Scotty 上混 + Apple 耳机渲染 + 动态处理）与原生参考实现（PR #18 的 spatial.wasm）对照。

use joc_core::apple::stereo::StereoRenderer;

const FRAMES: usize = 72_000;

/// 确定性的测试信号：脉冲、居中的低音、移动声像的主音、左右无关的噪声、反相成分与鼓点
fn signal() -> (Vec<f32>, Vec<f32>) {
    let mut seed = 1u32;
    let mut noise = move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(seed) / f64::from(1u32 << 31) - 1.0
    };
    let tau = std::f64::consts::TAU;
    (0..FRAMES)
        .map(|i| {
            let t = i as f64 / 48_000.0;
            let pan = (0.5 + 0.5 * (tau * 0.7 * t).sin()) * tau / 4.0;
            let lead = 0.15 * ((tau * 440.0 * t).sin() + 0.5 * (tau * 1320.0 * t + 0.3).sin());
            let center = 0.12 * ((tau * 220.0 * t).sin() + (tau * 55.0 * t).sin());
            let beat = t % 0.5;
            let drum = 0.4 * (-beat * 18.0).exp() * (tau * (60.0 + 80.0 * (-beat * 30.0).exp()) * beat).sin();
            let side = if t > 0.75 { 0.08 * (tau * 700.0 * t).sin() } else { 0.0 };
            let click = if i % 9600 == 100 { 0.25 } else { 0.0 };
            let (nl, nr) = (0.03 * noise(), 0.03 * noise());
            let l = lead * pan.cos() + center + drum + side + nl + click;
            let r = lead * pan.sin() + center + drum - side + nr;
            (l as f32, r as f32)
        })
        .unzip()
}

fn render(preset: usize, chunk: usize) -> Vec<f32> {
    let root = format!("{}/../../web", env!("CARGO_MANIFEST_DIR"));
    let pack = std::fs::read(format!("{root}/joc/apple/{}.appleir", ["general", "movie"][preset])).unwrap();
    let scotty = std::fs::read(format!("{root}/spatial/scotty.bin")).unwrap();
    let mut renderer = StereoRenderer::new(&pack, &scotty, preset).unwrap();
    assert_eq!(renderer.latency(), 2866);
    let (left, right) = signal();
    let (mut l, mut r) = (vec![0.0; FRAMES], vec![0.0; FRAMES]);
    for at in (0..FRAMES).step_by(chunk) {
        let end = FRAMES.min(at + chunk);
        renderer.process(&left[at..end], &right[at..end], &mut l[at..end], &mut r[at..end]);
    }
    l.into_iter().zip(r).flat_map(|(l, r)| [l, r]).collect()
}

/// (交错样本下标, 参考值)：由 `SCOTTY_DUMP=<文件>` 写出的信号经参考实现渲染得到
const GENERAL: &[(usize, f32)] = &[
    (6199, 0.630206), (11423, 0.261436), (16547, -0.390025), (22003, -0.295058), (27239, -0.284010), (32483, -0.298676),
    (37707, -0.280053), (42941, -0.294811), (48380, 0.306521), (53626, 0.299284), (58730, -0.442019), (64201, 0.320018),
    (69451, 0.419040), (74700, 0.427967), (79931, 0.470030), (85172, 0.502028), (90402, 0.541444), (95642, 0.445776),
    (101092, 0.439168), (106330, 0.475985), (111597, 0.438162), (116866, 0.430456), (122145, 0.397854), (127280, 0.404720),
    (132585, 0.379140), (137970, 0.370444), (143200, 0.365420),
];
const MOVIE: &[(usize, f32)] = &[
    (6001, 0.606641), (11275, 0.484755), (16729, 0.538413), (21971, 0.529383), (27199, 0.520965), (32433, 0.504572),
    (37730, 0.496350), (42958, 0.495146), (48198, 0.467519), (53460, 0.354241), (58835, 0.258966), (64183, -0.237207),
    (69430, -0.218255), (74550, 0.223720), (80015, 0.215941), (85246, 0.269985), (90480, 0.352405), (95712, 0.346652),
    (100977, 0.316666), (106377, -0.754453), (111603, -0.495614), (116811, -0.459580), (122023, -0.475824), (127444, -0.456645),
    (132707, -0.534982), (137933, -0.537674), (143163, -0.477353),
];

#[test]
fn matches_the_native_implementation() {
    if let Ok(path) = std::env::var("SCOTTY_DUMP") {
        let (l, r) = signal();
        std::fs::write(path, l.iter().zip(&r).flat_map(|(l, r)| [*l, *r]).flat_map(f32::to_le_bytes).collect::<Vec<u8>>()).unwrap();
    }
    for (preset, reference) in [(0, GENERAL), (1, MOVIE)] {
        let out = render(preset, 512);
        assert!(reference.len() > 20);
        for &(at, expected) in reference {
            assert!((out[at] - expected).abs() < 1.5e-4, "preset {preset}, sample {at}: {} vs {expected}", out[at]);
        }
    }
}

#[test]
fn output_does_not_depend_on_block_size() {
    let reference = render(0, 512);
    for chunk in [1024, 4096, 1470, 333] {
        let out = render(0, chunk);
        let worst = out.iter().zip(&reference).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(worst < 1e-5, "chunk {chunk}: {worst}");
    }
}
