//! Optional-component effects against the real `ffmpeg` on `PATH`:
//! stabilise (two passes), rubberband and libplacebo. Each test returns
//! early (passes) when ffmpeg or the filter it needs isn't available, so
//! `cargo test` works with any build.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ffdsl::effects::{self, AudioEffects, Composition, Effects, Resources, StreamInfo, Strength};
use ffdsl::{Input, Output, Pipeline, RunOptions};

/// True if ffmpeg runs and has every filter in `filters`.
fn has_filters(filters: &[&str]) -> bool {
    let Ok(out) = Command::new("ffmpeg")
        .args(["-hide_banner", "-filters"])
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    filters
        .iter()
        .all(|f| text.lines().any(|l| l.split_whitespace().nth(1) == Some(*f)))
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ffdsl-comp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Make a test clip with `ffmpeg` directly.
fn make(path: &Path, video: &str, audio: Option<&str>) {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", video]);
    if let Some(a) = audio {
        cmd.args(["-f", "lavfi", "-i", a, "-shortest", "-c:a", "aac"]);
    }
    let status = cmd.args(["-c:v", "mpeg4", "-q:v", "4"]).arg(path).status().unwrap();
    assert!(status.success());
}

fn duration(path: &Path) -> f64 {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=nw=1:nk=1",
        ])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

fn info(w: u32, h: u32, secs: f64, audio: bool) -> StreamInfo {
    StreamInfo {
        duration_secs: Some(secs),
        width: Some(w),
        height: Some(h),
        fps: Some(25.0),
        has_video: true,
        has_audio: audio,
    }
}

/// Run a plan's pre-passes, then the main pipeline, like the MCP server.
fn run_plan(input: &Path, output: &Path, plan: &effects::Plan, globals: &[(&str, String)]) {
    for pass in &plan.pre_passes {
        let mut p = Pipeline::new().input(Input::new(input));
        let mut out = Output::new("-")
            .filter_complex(pass.filter_complex.clone())
            .map(pass.map.clone())
            .raw_arg("-f", "null");
        if let Some(d) = pass.source_duration {
            out = out.duration(format!("{d:.3}"));
        }
        p = p.output(out);
        p.run_blocking(&RunOptions::default(), |_| {}).expect("pre-pass runs");
    }
    let mut p = Pipeline::new();
    for (flag, value) in globals {
        p = p.global_arg(*flag, value.clone());
    }
    let out = plan.apply(Output::new(output).video_codec("mpeg4").overwrite(true));
    p.input(Input::new(input))
        .output(out)
        .run_blocking(&RunOptions::default(), |_| {})
        .expect("main pass runs");
}

#[test]
fn stabilise_runs_both_passes() {
    if !has_filters(&["vidstabdetect", "vidstabtransform"]) {
        return;
    }
    let dir = temp_dir("stab");
    let input = dir.join("shaky.mp4");
    // A test pattern jiggled by a moving crop: real camera-like shake.
    make(
        &input,
        "testsrc2=s=680x400:d=3,crop=640:360:'20+12*sin(t*13)':'20+12*cos(t*17)'",
        None,
    );
    let res = Resources {
        stabilise_file: Some(dir.join("motion.trf")),
        ..Resources::default()
    };
    let fx = Effects {
        stabilise: Some(Strength::Medium),
        ..Effects::default()
    };
    let plan = effects::plan_with(&fx, &Composition::single(info(640, 360, 3.0, false)), &res).unwrap();
    let out = dir.join("steady.mp4");
    run_plan(&input, &out, &plan, &[]);
    assert!(dir.join("motion.trf").exists(), "analysis pass wrote its transforms");
    assert!((duration(&out) - 3.0).abs() < 0.2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rubberband_changes_speed_and_pitch() {
    if !has_filters(&["rubberband"]) {
        return;
    }
    let dir = temp_dir("rubber");
    let input = dir.join("tone.mp4");
    make(&input, "testsrc2=s=320x180:d=3", Some("sine=f=440:d=3"));
    let res = Resources {
        rubberband: true,
        ..Resources::default()
    };
    let fx = Effects {
        speed: Some(1.5),
        audio: AudioEffects {
            pitch_semitones: Some(3.0),
            ..AudioEffects::default()
        },
        ..Effects::default()
    };
    let plan = effects::plan_with(&fx, &Composition::single(info(320, 180, 3.0, true)), &res).unwrap();
    assert!(plan.filter_complex.as_deref().unwrap().contains("rubberband"));
    let out = dir.join("out.mp4");
    run_plan(&input, &out, &plan, &[]);
    assert!(
        (duration(&out) - 2.0).abs() < 0.2,
        "3 s at 1.5x is 2 s, got {}",
        duration(&out)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn libplacebo_tone_maps_hdr_when_vulkan_works() {
    if !has_filters(&["libplacebo"]) {
        return;
    }
    // Vulkan must actually work here (same check the server's GPU test does).
    let vulkan = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-v",
            "error",
            "-init_hw_device",
            "vulkan=vk",
            "-f",
            "lavfi",
            "-i",
            "nullsrc=s=64x64:d=0.04",
            "-f",
            "null",
            "-",
        ])
        .status()
        .is_ok_and(|s| s.success());
    if !vulkan {
        return;
    }
    let dir = temp_dir("placebo");
    let input = dir.join("hdr.mkv");
    // A 10-bit clip tagged as HDR10 (PQ / BT.2020).
    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=640x360:d=1",
        ])
        .args(["-vf", "format=yuv420p10le", "-c:v", "ffv1"])
        .args([
            "-color_primaries",
            "bt2020",
            "-color_trc",
            "smpte2084",
            "-colorspace",
            "bt2020nc",
        ])
        .arg(&input)
        .status()
        .unwrap();
    assert!(status.success());
    let res = Resources {
        libplacebo: true,
        ..Resources::default()
    };
    let fx = Effects {
        hdr_to_sdr: true,
        ..Effects::default()
    };
    let plan = effects::plan_with(&fx, &Composition::single(info(640, 360, 1.0, false)), &res).unwrap();
    assert!(plan.needs_vulkan);
    let out = dir.join("sdr.mp4");
    run_plan(
        &input,
        &out,
        &plan,
        &[
            ("-init_hw_device", "vulkan=ffdsl_hw".into()),
            ("-filter_hw_device", "ffdsl_hw".into()),
        ],
    );
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=color_transfer,pix_fmt",
            "-of",
            "default=nw=1",
        ])
        .arg(&out)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&probe.stdout);
    assert!(text.contains("pix_fmt=yuv420p"), "{text}");
    assert!(!text.contains("smpte2084"), "still tagged PQ: {text}");
    let _ = std::fs::remove_dir_all(&dir);
}
