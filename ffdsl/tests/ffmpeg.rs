//! End-to-end tests against the real `ffmpeg`/`ffprobe` on `PATH`.
//!
//! No fixture files are needed: ffmpeg's `lavfi` test sources generate
//! media on the fly. Each test returns early (passes) if ffmpeg isn't
//! installed, so `cargo test` still works on machines without it.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ffdsl::{FfmpegError, FilterGraph, FilterNode, Input, Output, Pipeline, ProbeOptions, RunOptions};

fn ffmpeg_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|p| {
        Command::new(p)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

/// A fresh, empty temp directory for one test.
fn temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ffdsl-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// One second of generated test video.
fn test_source() -> Input {
    Input::new("testsrc=d=1:s=320x240").format("lavfi")
}

#[tokio::test]
async fn transcodes_and_reports_progress() {
    if !ffmpeg_available() {
        return;
    }
    let dir = temp_dir("transcode");
    let out = dir.join("out.mp4");
    let report = Pipeline::new()
        .input(test_source())
        .output(Output::new(&out).video_codec("libx264").pixel_format("yuv420p"))
        .run()
        .await
        .expect("run succeeds");

    assert!(out.exists());
    assert_eq!(report.exit_code, Some(0));
    assert_eq!(report.argv[0], "ffmpeg");
    let last = report.last_progress.expect("progress reported");
    assert!(last.is_end);
    assert!(last.frame.unwrap_or(0) > 0);

    let info = ffdsl::probe(&out).await.expect("probe succeeds");
    assert_eq!(info.streams.len(), 1);
    assert_eq!(info.streams[0].codec_name.as_deref(), Some("h264"));
    assert_eq!(info.streams[0].width, Some(320));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn existing_output_is_refused_without_overwrite_instead_of_hanging() {
    // Regression test for audit H1: this used to block forever on ffmpeg's
    // "Overwrite? [y/N]" prompt.
    if !ffmpeg_available() {
        return;
    }
    let dir = temp_dir("exists");
    let out = dir.join("out.mp4");
    std::fs::write(&out, b"not a video").unwrap();

    let started = Instant::now();
    let err = Pipeline::new()
        .input(test_source())
        .output(Output::new(&out))
        .run()
        .await
        .unwrap_err();
    assert!(matches!(err, FfmpegError::OutputExists { .. }), "{err}");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(std::fs::read(&out).unwrap(), b"not a video", "file untouched");

    // With overwrite allowed, the same run succeeds.
    Pipeline::new()
        .input(test_source())
        .output(Output::new(&out).overwrite(true))
        .run()
        .await
        .expect("overwrite allowed");
    assert_ne!(std::fs::read(&out).unwrap(), b"not a video");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn timeout_stops_a_run_that_would_never_finish() {
    if !ffmpeg_available() {
        return;
    }
    // An infinite test source, discarded to the null muxer.
    let started = Instant::now();
    let err = Pipeline::new()
        .input(Input::new("testsrc").format("lavfi"))
        .output(Output::new("-").raw_arg("-f", "null"))
        .run_with(RunOptions::with_timeout(Duration::from_secs(1)), |_| {})
        .await
        .unwrap_err();
    assert!(matches!(err, FfmpegError::TimedOut { .. }), "{err}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn dropping_the_future_kills_ffmpeg() {
    if !ffmpeg_available() {
        return;
    }
    let dir = temp_dir("cancel");
    let out = dir.join("never-finished.mp4");
    let run = Pipeline::new()
        .input(Input::new("testsrc").format("lavfi"))
        .output(Output::new(&out));
    // Abandon the run after half a second, as a cancelled MCP request would.
    let result = tokio::time::timeout(Duration::from_millis(500), run.run()).await;
    assert!(result.is_err(), "run should still have been going");
    // Once killed, ffmpeg stops writing: the file size stops changing.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    tokio::time::sleep(Duration::from_millis(700)).await;
    let size_later = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    assert_eq!(size, size_later, "ffmpeg kept writing after cancellation");
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn failure_reports_non_ascii_stderr_without_panicking() {
    // Regression test for audit H2.
    if !ffmpeg_available() {
        return;
    }
    let missing = std::env::temp_dir().join(format!("Zürich_日本_{}.mp4", "x".repeat(200)));
    let dir = temp_dir("fail");
    let err = Pipeline::new()
        .input(Input::new(&missing))
        .output(Output::new(dir.join("out.mp4")))
        .run()
        .await
        .unwrap_err();
    match err {
        FfmpegError::NonZeroExit { stderr_tail, .. } => assert!(stderr_tail.contains("Zürich"), "{stderr_tail}"),
        other => panic!("unexpected error: {other}"),
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn escaped_filter_values_reach_ffmpeg_intact() {
    if !ffmpeg_available() {
        return;
    }
    // drawtext needs a font; `metadata` is a filter that takes a free-text
    // value and fails on malformed graphs, which is what matters here.
    let graph = FilterGraph::new().node(
        FilterNode::new("metadata")
            .input("0:v")
            .arg("mode", "add")
            .arg("key", "title")
            .arg("value", r"a:b, c; [d] it's C:\x")
            .output("v"),
    );
    let dir = temp_dir("filter");
    let out = dir.join("out.mp4");
    Pipeline::new()
        .input(test_source())
        .output(Output::new(&out).filter_graph(&graph).unwrap().map("[v]"))
        .run()
        .await
        .expect("graph with awkward values parses and runs");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn probe_of_missing_file_is_a_clean_error() {
    if !ffmpeg_available() {
        return;
    }
    let err = ffdsl::probe_with("definitely-missing-file.mp4", ProbeOptions::default())
        .await
        .unwrap_err();
    assert!(
        matches!(err, FfmpegError::NonZeroExit { program: "ffprobe", .. }),
        "{err}"
    );
}
