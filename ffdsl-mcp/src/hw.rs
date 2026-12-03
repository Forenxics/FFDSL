//! Hardware (GPU) filters: allowed in a raw `filter_complex` only when this
//! computer can actually run them.
//!
//! ffmpeg builds often include filters for several GPU APIs (`scale_cuda`,
//! `scale_vulkan`, `scale_qsv`, ...), but only some work on a given machine.
//! Each API ("family") is tested once by running a tiny real graph —
//! `hwupload` → a scaling/blur filter of that family → `hwdownload` — with
//! the same device setup the server uses for requests. A family is
//! available only if that run succeeds, so "has the hardware", "has the
//! driver" and "works the way the server invokes it" are all checked
//! together. (A device that initialises is not enough: on Intel GPUs
//! `scale_d3d11` only accepts frames from hardware decoding and fails on
//! uploaded frames.)
//!
//! When a request's graph uses filters of an available family, the server
//! adds `-init_hw_device <type>=ffdsl_hw -filter_hw_device ffdsl_hw`, so
//! `hwupload`/`hwdownload` in the graph use that device. One family per
//! graph.
//!
//! Filters that load GPU code from files (`program_opencl`, `openclsrc`,
//! `xfade_opencl`'s custom kernels, `libplacebo`'s shaders) are never
//! allowed, whatever the hardware.

use std::sync::OnceLock;
use std::time::Duration;

use ffdsl::{FfmpegError, Input, Output, Pipeline, RunOptions};
use serde::Serialize;

/// A GPU API that ffmpeg filters can run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HwFamily {
    /// NVIDIA CUDA (`*_cuda`, `*_npp`, `hwupload_cuda`).
    Cuda,
    /// Vulkan, any vendor (`*_vulkan`).
    Vulkan,
    /// OpenCL, any vendor (`*_opencl`).
    OpenCl,
    /// Intel Quick Sync (`*_qsv`).
    Qsv,
    /// VA-API, Linux (`*_vaapi`).
    Vaapi,
    /// Direct3D 11, Windows (`*_d3d11`).
    D3d11,
    /// Direct3D 12, Windows (`*_d3d12`).
    D3d12,
    /// AMD AMF (`*_amf`).
    Amf,
    /// Apple VideoToolbox (`*_videotoolbox`, `*_vt`).
    VideoToolbox,
}

impl HwFamily {
    /// Every family, in the order they are tested and reported.
    pub const ALL: [HwFamily; 9] = [
        HwFamily::Cuda,
        HwFamily::Vulkan,
        HwFamily::OpenCl,
        HwFamily::Qsv,
        HwFamily::Vaapi,
        HwFamily::D3d11,
        HwFamily::D3d12,
        HwFamily::Amf,
        HwFamily::VideoToolbox,
    ];

    /// Short name, as used in `FFDSL_HW_FILTERS` and in messages.
    pub fn name(self) -> &'static str {
        match self {
            HwFamily::Cuda => "cuda",
            HwFamily::Vulkan => "vulkan",
            HwFamily::OpenCl => "opencl",
            HwFamily::Qsv => "qsv",
            HwFamily::Vaapi => "vaapi",
            HwFamily::D3d11 => "d3d11",
            HwFamily::D3d12 => "d3d12",
            HwFamily::Amf => "amf",
            HwFamily::VideoToolbox => "videotoolbox",
        }
    }

    /// The device type for ffmpeg's `-init_hw_device`.
    pub fn device_type(self) -> &'static str {
        match self {
            HwFamily::D3d11 => "d3d11va",
            HwFamily::D3d12 => "d3d12va",
            other => other.name(),
        }
    }

    fn suffixes(self) -> &'static [&'static str] {
        match self {
            HwFamily::Cuda => &["_cuda", "_npp"],
            HwFamily::Vulkan => &["_vulkan"],
            HwFamily::OpenCl => &["_opencl"],
            HwFamily::Qsv => &["_qsv"],
            HwFamily::Vaapi => &["_vaapi"],
            HwFamily::D3d11 => &["_d3d11"],
            HwFamily::D3d12 => &["_d3d12"],
            HwFamily::Amf => &["_amf"],
            HwFamily::VideoToolbox => &["_videotoolbox", "_vt"],
        }
    }

    /// The family filter used in the test run.
    fn test_filter(self) -> &'static str {
        match self {
            HwFamily::Cuda => "scale_cuda=w=64:h=36",
            HwFamily::Vulkan => "scale_vulkan=w=64:h=36",
            HwFamily::OpenCl => "avgblur_opencl",
            HwFamily::Qsv => "scale_qsv=w=64:h=36",
            HwFamily::Vaapi => "scale_vaapi=w=64:h=36",
            HwFamily::D3d11 => "scale_d3d11=width=64:height=36",
            HwFamily::D3d12 => "scale_d3d12=w=64:h=36",
            HwFamily::Amf => "vpp_amf",
            HwFamily::VideoToolbox => "scale_vt=w=64:h=36",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        HwFamily::ALL
            .into_iter()
            .find(|f| f.name() == s || f.device_type() == s)
    }
}

/// Upload/download helpers: allowed when the graph also uses filters of an
/// available family (they act on that family's device).
pub const HW_HELPERS: &[&str] = &["hwupload", "hwdownload", "hwmap"];

/// Hardware filters that are never allowed, with the reason.
pub const NEVER: &[(&str, &str)] = &[
    ("program_opencl", "runs OpenCL kernel code loaded from a file"),
    ("openclsrc", "runs OpenCL kernel code loaded from a file"),
    ("xfade_opencl", "can run a custom OpenCL kernel loaded from a file"),
    ("libplacebo", "can load shader code and LUTs from files"),
    (
        "color_vulkan",
        "source filter (generates video; not usable in a transform graph)",
    ),
    (
        "vsrc_amf",
        "source filter (generates video; not usable in a transform graph)",
    ),
];

/// Why `name` is never allowed, if it is one of [`NEVER`].
pub fn never_reason(name: &str) -> Option<&'static str> {
    NEVER.iter().find(|(n, _)| *n == name).map(|(_, why)| *why)
}

/// The GPU family a filter belongs to (`None` for software filters and for
/// the generic [`HW_HELPERS`]).
pub fn family_of(name: &str) -> Option<HwFamily> {
    if name == "hwupload_cuda" {
        return Some(HwFamily::Cuda);
    }
    HwFamily::ALL
        .into_iter()
        .find(|f| f.suffixes().iter().any(|s| name.len() > s.len() && name.ends_with(s)))
}

/// Name of the device the server creates for hardware graphs.
pub const DEVICE_NAME: &str = "ffdsl_hw";

/// Global ffmpeg arguments that create the family's device and make it the
/// one `hwupload` uses. They go before the inputs.
pub fn device_args(family: HwFamily) -> [(&'static str, String); 2] {
    [
        ("-init_hw_device", format!("{}={DEVICE_NAME}", family.device_type())),
        ("-filter_hw_device", DEVICE_NAME.to_string()),
    ]
}

/// `FFDSL_HW_FILTERS`: which families may be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HwSetting {
    /// Every family that passes the test run (default).
    Auto,
    /// No hardware filters.
    Off,
    /// Only these families, and only if they pass the test run.
    Only(Vec<HwFamily>),
    /// Tests only: treat these families as available without running
    /// ffmpeg.
    #[cfg(test)]
    Assume(Vec<HwFamily>),
}

impl HwSetting {
    /// Parse `auto`, `off`, or a comma-separated family list such as
    /// `vulkan,qsv`.
    ///
    /// # Errors
    ///
    /// A message naming an unknown family.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "auto" | "1" | "on" | "true" | "yes" => Ok(HwSetting::Auto),
            "off" | "0" | "false" | "no" | "none" => Ok(HwSetting::Off),
            list => list
                .split(',')
                .filter(|s| !s.trim().is_empty())
                .map(|s| {
                    HwFamily::parse(s).ok_or_else(|| {
                        format!(
                            "FFDSL_HW_FILTERS: unknown hardware type {:?} (use auto, off, or a list of: {})",
                            s.trim(),
                            HwFamily::ALL.map(HwFamily::name).join(", ")
                        )
                    })
                })
                .collect::<Result<Vec<_>, _>>()
                .map(HwSetting::Only),
        }
    }

    /// Whether the setting lets `family` be tested at all.
    fn permits(&self, family: HwFamily) -> bool {
        match self {
            HwSetting::Auto => true,
            HwSetting::Off => false,
            HwSetting::Only(list) => list.contains(&family),
            #[cfg(test)]
            HwSetting::Assume(list) => list.contains(&family),
        }
    }

    /// For the policy summary.
    pub fn describe(&self) -> String {
        match self {
            HwSetting::Auto => "auto (GPU types that pass a test run)".into(),
            HwSetting::Off => "off".into(),
            HwSetting::Only(list) => format!(
                "only {} (if they pass a test run)",
                list.iter().map(|f| f.name()).collect::<Vec<_>>().join(", ")
            ),
            #[cfg(test)]
            HwSetting::Assume(list) => format!("assumed {list:?}"),
        }
    }
}

/// The test result for one family.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HwStatus {
    pub family: HwFamily,
    pub available: bool,
    /// `"ok"`, why it isn't available (ffmpeg's error), or `"disabled by
    /// FFDSL_HW_FILTERS"`.
    pub detail: String,
}

/// How long one family's test run may take.
const TEST_TIMEOUT: Duration = Duration::from_secs(20);

/// The test run for `family`.
fn test_pipeline(family: HwFamily) -> Pipeline {
    let mut pipeline = Pipeline::new();
    for (flag, value) in device_args(family) {
        pipeline = pipeline.global_arg(flag, value);
    }
    pipeline
        .input(Input::new("testsrc2=s=128x72:d=0.2").raw_arg("-f", "lavfi"))
        .output(
            Output::new("-")
                .filter_complex(format!(
                    "[0:v]format=nv12,hwupload,{},hwdownload,format=nv12[v]",
                    family.test_filter()
                ))
                .map("[v]")
                .raw_arg("-f", "null"),
        )
}

/// The most specific line of an ffmpeg error, shortened: generic lines
/// ("Error parsing global options", "Conversion failed", ...) are skipped,
/// and a `[CUDA @ 0x…] ` prefix becomes `CUDA: `.
fn summarise(stderr: &str) -> String {
    const GENERIC: &[&str] = &[
        "Error parsing global options",
        "Error opening output",
        "Error while filtering",
        "Conversion failed",
        "Nothing was written",
        "Exiting",
    ];
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let specific = lines.iter().find(|l| {
        let body = l.split_once("] ").map_or(**l, |(_, rest)| rest);
        !GENERIC.iter().any(|g| body.starts_with(g)) && !l.starts_with("[out#")
    });
    let line = specific.or(lines.last()).copied().unwrap_or("test run failed");
    let line = match line.strip_prefix('[').and_then(|rest| rest.split_once("] ")) {
        Some((component, message)) => {
            let component = component.split(" @ ").next().unwrap_or(component);
            format!("{component}: {message}")
        }
        None => line.to_string(),
    };
    line.chars().take(200).collect()
}

fn short_error(e: &FfmpegError) -> String {
    match e {
        FfmpegError::NonZeroExit { stderr_tail, .. } => summarise(stderr_tail),
        other => summarise(&other.to_string()),
    }
}

fn test_family(family: HwFamily) -> HwStatus {
    let options = RunOptions {
        timeout: Some(TEST_TIMEOUT),
    };
    match test_pipeline(family).run_blocking(&options, |_| {}) {
        Ok(_) => HwStatus {
            family,
            available: true,
            detail: "ok".into(),
        },
        Err(e) => HwStatus {
            family,
            available: false,
            detail: short_error(&e),
        },
    }
}

static DETECTED: OnceLock<Vec<HwStatus>> = OnceLock::new();

/// Test every GPU family (once per process; later calls return the cached
/// result, and concurrent callers wait for the first), then apply `setting`.
/// Restart the server after installing a GPU driver.
pub fn detect(setting: &HwSetting) -> Vec<HwStatus> {
    #[cfg(test)]
    if let HwSetting::Assume(list) = setting {
        // Not cached: tests use different assumptions.
        return HwFamily::ALL
            .into_iter()
            .map(|family| HwStatus {
                family,
                available: list.contains(&family),
                detail: "assumed".into(),
            })
            .collect();
    }
    // Every family is tested (once), whatever the setting, so a changed
    // FFDSL_HW_FILTERS applies without a restart; the setting then
    // filters the results.
    let tested = DETECTED.get_or_init(|| HwFamily::ALL.into_iter().map(test_family).collect());
    tested
        .iter()
        .map(|s| {
            if setting.permits(s.family) {
                s.clone()
            } else {
                HwStatus {
                    family: s.family,
                    available: false,
                    detail: "disabled by FFDSL_HW_FILTERS".into(),
                }
            }
        })
        .collect()
}

/// The families that passed (see [`detect`]).
pub fn available(setting: &HwSetting) -> Vec<HwFamily> {
    if *setting == HwSetting::Off {
        return Vec::new();
    }
    detect(setting)
        .iter()
        .filter(|s| s.available)
        .map(|s| s.family)
        .collect()
}

/// Whether `name` (a hardware filter or helper) may be used given the
/// `available` families. `None` means `name` isn't a hardware filter at
/// all.
pub fn hw_allowed(name: &str, available: &[HwFamily]) -> Option<bool> {
    if never_reason(name).is_some() {
        return Some(false);
    }
    if HW_HELPERS.contains(&name) {
        return Some(!available.is_empty());
    }
    family_of(name).map(|f| available.contains(&f))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families_from_names() {
        assert_eq!(family_of("scale_vulkan"), Some(HwFamily::Vulkan));
        assert_eq!(family_of("hwupload_cuda"), Some(HwFamily::Cuda));
        assert_eq!(family_of("scale_npp"), Some(HwFamily::Cuda));
        assert_eq!(family_of("scale_d3d12"), Some(HwFamily::D3d12));
        assert_eq!(family_of("transpose_vt"), Some(HwFamily::VideoToolbox));
        assert_eq!(family_of("vpp_qsv"), Some(HwFamily::Qsv));
        assert_eq!(family_of("scale"), None);
        assert_eq!(family_of("hwupload"), None);
        assert_eq!(family_of("_vulkan"), None);
    }

    #[test]
    fn settings_parse() {
        assert_eq!(HwSetting::parse("auto"), Ok(HwSetting::Auto));
        assert_eq!(HwSetting::parse(""), Ok(HwSetting::Auto));
        assert_eq!(HwSetting::parse("off"), Ok(HwSetting::Off));
        assert_eq!(
            HwSetting::parse("Vulkan, d3d12va"),
            Ok(HwSetting::Only(vec![HwFamily::Vulkan, HwFamily::D3d12]))
        );
        assert!(HwSetting::parse("vulcan").unwrap_err().contains("vulcan"));
    }

    #[test]
    fn device_args_and_test_graph() {
        let [(a, b), (c, d)] = device_args(HwFamily::D3d12);
        assert_eq!(
            (a, b.as_str(), c, d.as_str()),
            ("-init_hw_device", "d3d12va=ffdsl_hw", "-filter_hw_device", "ffdsl_hw")
        );
        let argv = test_pipeline(HwFamily::Vulkan).argv();
        let pos = |s: &str| argv.iter().position(|a| a == s).unwrap();
        assert!(pos("-init_hw_device") < pos("-i"));
        assert!(argv
            .iter()
            .any(|a| a.contains("hwupload,scale_vulkan=w=64:h=36,hwdownload")));
    }

    #[test]
    fn errors_are_summarised_to_the_cause() {
        let cuda = "[CUDA @ 0000015c6c6e2000] Cannot load nvcuda.dll\nDevice creation failed: -1313558101.\nFailed to set value 'cuda=ffdsl_hw' for option 'init_hw_device': Unknown error occurred\nError parsing global options: Unknown error occurred";
        assert_eq!(summarise(cuda), "CUDA: Cannot load nvcuda.dll");
        let d3d11 = "[AVHWFramesContext @ 0000026890f48500] Unsupported pixel format: (null)\n[out#0/null @ 000001c6] Nothing was written into output file";
        assert_eq!(summarise(d3d11), "AVHWFramesContext: Unsupported pixel format: (null)");
        assert_eq!(summarise("Conversion failed!"), "Conversion failed!");
        assert_eq!(summarise(""), "test run failed");
    }

    #[test]
    fn never_allowed_whatever_the_hardware() {
        let all = HwFamily::ALL.to_vec();
        for (name, _) in NEVER {
            assert_eq!(hw_allowed(name, &all), Some(false), "{name}");
        }
        assert_eq!(hw_allowed("scale_vulkan", &all), Some(true));
        assert_eq!(hw_allowed("scale_vulkan", &[HwFamily::Qsv]), Some(false));
        assert_eq!(hw_allowed("hwupload", &[]), Some(false));
        assert_eq!(hw_allowed("hwupload", &[HwFamily::Qsv]), Some(true));
        assert_eq!(hw_allowed("scale", &all), None);
    }

    /// Runs the real test on this computer's ffmpeg. Whatever the GPU, every
    /// family gets a status, and an available one really runs.
    #[test]
    fn detection_reports_every_family() {
        if std::process::Command::new(ffdsl::FFMPEG)
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let statuses = detect(&HwSetting::Auto);
        assert_eq!(statuses.len(), HwFamily::ALL.len());
        for s in statuses {
            assert!(!s.detail.is_empty());
            eprintln!("{:<13} {:<5} {}", s.family.name(), s.available, s.detail);
        }
    }
}
