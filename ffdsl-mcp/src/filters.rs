//! `ffmpeg_list_filters`: what the local ffmpeg build offers, and which of
//! those filters this server lets a raw `filter_complex` use.
//!
//! The list comes from `ffmpeg -hide_banner -filters`, so it reflects the
//! installed build (frei0r, LADSPA, vid.stab, ... only appear when compiled
//! in). Each filter is matched against [`ALLOWED_FILTERS`]; blocked ones get
//! a reason, so the model can explain why and suggest an allowed alternative.
//! GPU filters (`scale_vulkan`, `scale_qsv`, ...) count as allowed when
//! their GPU type passed the test run in `hw.rs`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::hw::{self, HwFamily, HwStatus};
use crate::policy::ALLOWED_FILTERS;

/// Run `ffmpeg -hide_banner -filters` and return its stdout.
///
/// # Errors
///
/// A message if ffmpeg can't be started or exits unsuccessfully.
pub fn ffmpeg_filters_output() -> Result<String, String> {
    let mut command = std::process::Command::new(ffdsl::FFMPEG);
    command.args(["-hide_banner", "-filters"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|e| format!("could not start {}: {e}", ffdsl::FFMPEG))?;
    if !output.status.success() {
        return Err(format!(
            "{} -filters failed: {}",
            ffdsl::FFMPEG,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Filters that read or write files named in their options.
const FILE_ACCESS: &[&str] = &[
    "movie",
    "amovie",
    "metadata",
    "ametadata",
    "sendcmd",
    "asendcmd",
    "subtitles",
    "ass",
    "lut3d",
    "lut1d",
    "curves",
    "vidstabdetect",
    "vidstabtransform",
    "psnr",
    "ssim",
    "libvmaf",
    "signature",
    "dnn_processing",
    "dnn_classify",
    "dnn_detect",
    "sr",
    "derain",
    "dctdnoiz",
    "afir",
    "arnndn",
    "coreimage",
    "coreimagesrc",
    "ocr",
    // ffmpeg 9.1: OpenColorIO, reads a config file (`config`, `filetransform`).
    "ocio",
];

/// Filters that load native plugin code by name.
const NATIVE_PLUGINS: &[&str] = &["frei0r", "frei0r_src", "ladspa", "lv2", "ladspa_src", "lv2_src"];

/// Filters that talk to the network.
const NETWORK: &[&str] = &["zmq", "azmq"];

/// Parameters for `ffmpeg_list_filters`.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct ListFiltersRequest {
    /// Only filters whose name or description contains this text
    /// (case-insensitive), e.g. "blur", "colour", "echo".
    #[serde(default)]
    pub query: Option<String>,
    /// Which filters to return: `allowed` (usable in filter_complex here),
    /// `blocked`, or `all`. Default: `all` with a query, otherwise
    /// `allowed`.
    #[serde(default)]
    pub status: Option<FilterStatus>,
}

/// Allowed/blocked selector for [`ListFiltersRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FilterStatus {
    /// Usable in `filter_complex` on this server.
    Allowed,
    /// Present in ffmpeg but refused by this server.
    Blocked,
    /// Both.
    All,
}

/// One filter from `ffmpeg -filters`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FilterInfo {
    pub name: String,
    /// Inputs and outputs as ffmpeg prints them: `V->V`, `A->A`, `VV->V`,
    /// `|->V` (source), `N` (dynamic).
    pub io: String,
    pub description: String,
    /// Usable in `filter_complex` on this server.
    pub allowed: bool,
    /// Why it is refused, when it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
}

/// What the server knows about GPU support, for marking GPU filters.
#[derive(Debug, Clone, Default)]
pub struct HwView {
    /// `FFDSL_HW_FILTERS=off`.
    pub off: bool,
    /// Test-run results per GPU type (empty if not tested).
    pub statuses: Vec<HwStatus>,
}

impl HwView {
    fn available(&self) -> Vec<HwFamily> {
        if self.off {
            return Vec::new();
        }
        self.statuses.iter().filter(|s| s.available).map(|s| s.family).collect()
    }
}

/// The `ffmpeg_list_filters` result.
#[derive(Debug, Clone, Serialize)]
pub struct FilterList {
    /// Filters in the installed ffmpeg build.
    pub ffmpeg_filter_count: usize,
    /// How many of those this server allows.
    pub allowed_count: usize,
    /// Whether raw `filter_complex` is enabled at all.
    pub filter_complex_enabled: bool,
    /// Allowlisted names that this ffmpeg build doesn't have.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allowlisted_but_missing: Vec<&'static str>,
    /// GPU types and whether each passed the test run (GPU filters of a
    /// passing type are allowed).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hardware: Vec<HwStatus>,
    /// The filters matching the request.
    pub filters: Vec<FilterInfo>,
    pub note: String,
}

fn is_source_or_sink(io: &str) -> bool {
    io.starts_with('|') || io.ends_with('|')
}

/// Whether a filter outside the allowlist is usable as a GPU filter.
fn gpu_allowed(name: &str, io: &str, hw: &HwView) -> bool {
    !is_source_or_sink(io) && hw::hw_allowed(name, &hw.available()) == Some(true)
}

/// Why a filter that isn't allowed is refused.
fn blocked_reason(name: &str, io: &str, hw: &HwView) -> String {
    let fixed = if NATIVE_PLUGINS.contains(&name) {
        "loads native plugin code by name"
    } else if NETWORK.contains(&name) {
        "opens a network socket"
    } else if FILE_ACCESS.contains(&name) {
        "reads or writes files named in its options"
    } else if let Some(why) = hw::never_reason(name) {
        why
    } else if is_source_or_sink(io) {
        "source or sink filter (generates or consumes streams; not usable in a transform graph)"
    } else if hw::HW_HELPERS.contains(&name) || hw::family_of(name).is_some() {
        if hw.off {
            return "GPU filter; GPU filters are turned off on this server (FFDSL_HW_FILTERS=off)".into();
        }
        return match hw::family_of(name) {
            Some(f) => format!(
                "needs {} GPU support, which didn't pass the test run on this computer",
                f.name()
            ),
            None => "GPU upload/download helper; usable once a GPU type passes the test run here".into(),
        };
    } else {
        "not reviewed yet (add it to ALLOWED_FILTERS in policy.rs if it only transforms streams)"
    };
    fixed.to_string()
}

/// Parse the output of `ffmpeg -hide_banner -filters`.
///
/// Data lines look like ` TS scale  V->V  Scale the input video size.`:
/// flags, name, io, description. The legend above the `------` line is
/// skipped.
pub fn parse_filters(output: &str, hw: &HwView) -> Vec<FilterInfo> {
    output
        .lines()
        .skip_while(|line| !line.trim_start().starts_with("---"))
        .skip(1)
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let _flags = parts.next()?;
            let name = parts.next()?;
            let io = parts.next()?;
            let description = parts.collect::<Vec<_>>().join(" ");
            let allowed = ALLOWED_FILTERS.contains(&name) || gpu_allowed(name, io, hw);
            Some(FilterInfo {
                name: name.to_string(),
                io: io.to_string(),
                description,
                allowed,
                blocked_reason: (!allowed).then(|| blocked_reason(name, io, hw)),
            })
        })
        .collect()
}

/// Select and summarise `all` (every filter in the build) for `req`.
pub fn select(all: Vec<FilterInfo>, req: &ListFiltersRequest, filter_complex_enabled: bool, hw: &HwView) -> FilterList {
    let ffmpeg_filter_count = all.len();
    let allowed_count = all.iter().filter(|f| f.allowed).count();
    let allowlisted_but_missing = ALLOWED_FILTERS
        .iter()
        .copied()
        .filter(|name| !all.iter().any(|f| f.name == *name))
        .collect();

    let query = req.query.as_deref().map(str::to_lowercase).filter(|q| !q.is_empty());
    let status = req.status.unwrap_or(if query.is_some() {
        FilterStatus::All
    } else {
        FilterStatus::Allowed
    });
    let filters: Vec<FilterInfo> = all
        .into_iter()
        .filter(|f| match status {
            FilterStatus::Allowed => f.allowed,
            FilterStatus::Blocked => !f.allowed,
            FilterStatus::All => true,
        })
        .filter(|f| {
            query.as_ref().is_none_or(|q| {
                f.name.to_lowercase().contains(q.as_str()) || f.description.to_lowercase().contains(q.as_str())
            })
        })
        .collect();

    let mut note = format!(
        "{} filters match. Allowed filters work in filter_complex; blocked ones need a change to \
         ALLOWED_FILTERS in ffdsl-mcp/src/policy.rs and a rebuild.",
        filters.len()
    );
    let gpu: Vec<&str> = hw.available().iter().map(|f| f.name()).collect();
    if !gpu.is_empty() {
        note.push_str(&format!(
            " GPU filters work for: {} (see `hardware`). Wrap them as \
             `[0:v]format=nv12,hwupload,<gpu filter>,hwdownload,format=nv12[v]`; the server creates the device. \
             One GPU type per graph.",
            gpu.join(", ")
        ));
    }
    if !filter_complex_enabled {
        note.push_str(" filter_complex is disabled on this server (FFDSL_ALLOW_FILTER_COMPLEX), so only the named effects are usable.");
    }
    if req.query.is_none() && status == FilterStatus::Allowed {
        note.push_str(" Pass a query or status=blocked to search the rest of the build.");
    }

    FilterList {
        ffmpeg_filter_count,
        allowed_count,
        filter_complex_enabled,
        allowlisted_but_missing,
        hardware: hw.statuses.clone(),
        filters,
        note,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "Filters:
  T.. = Timeline support
  .S. = Slice threading
  A = Audio input/output
  V = Video input/output
  N = Dynamic number and/or type of input/output
  | = Source or sink filter
  ------
 TS aecho             A->A       Add echoing to the audio.
 TS curves            V->V       Adjust components curves.
 T. frei0r            V->V       Apply a frei0r effect.
 .S xfade             VV->V      Cross fade one video with another video.
 .. amovie            |->N       Read audio from a movie source.
 .. nullsrc           |->V       Null video source, return unprocessed video frames.
 TS rgbashift         V->V       Shift RGBA.
";

    /// GPU rows, as in ffmpeg 9.1 builds.
    const GPU_SAMPLE: &str = "  ------
 .. scale_vulkan      V->V       Scale Vulkan video.
 .. scale_cuda        V->V       GPU accelerated video resizer
 .. hwupload          V->V       Upload a normal frame to a hardware frame
 .. program_opencl    N->V       Filter video using an OpenCL program
 .. color_vulkan      |->V       Generate a constant color (Vulkan)
";

    fn gpu_view(available: &[HwFamily], off: bool) -> HwView {
        HwView {
            off,
            statuses: HwFamily::ALL
                .into_iter()
                .map(|family| HwStatus {
                    family,
                    available: available.contains(&family),
                    detail: "test".into(),
                })
                .collect(),
        }
    }

    #[test]
    fn gpu_filters_follow_the_test_run() {
        let vk = parse_filters(GPU_SAMPLE, &gpu_view(&[HwFamily::Vulkan], false));
        assert!(find(&vk, "scale_vulkan").allowed);
        assert!(find(&vk, "hwupload").allowed);
        let cuda = find(&vk, "scale_cuda");
        assert!(!cuda.allowed);
        assert!(cuda.blocked_reason.as_deref().unwrap().contains("cuda GPU support"));
        // Never: code from files, and sources, even with every GPU type.
        let all = parse_filters(GPU_SAMPLE, &gpu_view(&HwFamily::ALL, false));
        assert!(find(&all, "program_opencl")
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("kernel"));
        assert!(!find(&all, "color_vulkan").allowed);
        // Off overrides the test results.
        let off = parse_filters(GPU_SAMPLE, &gpu_view(&HwFamily::ALL, true));
        assert!(off.iter().all(|f| !f.allowed));
        assert!(find(&off, "scale_vulkan")
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("FFDSL_HW_FILTERS=off"));
        // The listing reports the GPU types and how to use them.
        let out = select(
            vk,
            &ListFiltersRequest::default(),
            true,
            &gpu_view(&[HwFamily::Vulkan], false),
        );
        assert_eq!(out.hardware.len(), HwFamily::ALL.len());
        assert!(out.note.contains("hwupload") && out.note.contains("vulkan"));
    }

    fn find<'a>(list: &'a [FilterInfo], name: &str) -> &'a FilterInfo {
        list.iter().find(|f| f.name == name).expect(name)
    }

    #[test]
    fn parses_rows_after_the_legend() {
        let list = parse_filters(SAMPLE, &HwView::default());
        assert_eq!(list.len(), 7);
        let xfade = find(&list, "xfade");
        assert_eq!(xfade.io, "VV->V");
        assert_eq!(xfade.description, "Cross fade one video with another video.");
        assert!(xfade.allowed);
        assert_eq!(xfade.blocked_reason, None);
    }

    #[test]
    fn blocked_filters_explain_why() {
        let list = parse_filters(SAMPLE, &HwView::default());
        assert!(find(&list, "curves")
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("files"));
        assert!(find(&list, "frei0r")
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("native"));
        assert!(find(&list, "amovie")
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("files"));
        assert!(find(&list, "nullsrc")
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("source"));
        assert!(find(&list, "rgbashift")
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("not reviewed"));
        // New in ffmpeg 9.1: names config/LUT files in its options.
        let none = HwView::default();
        assert!(blocked_reason("ocio", "V->V", &none).contains("files"));
        assert!(blocked_reason("lcevc", "V->V", &none).contains("not reviewed"));
        assert!(ALLOWED_FILTERS.contains(&"latticepal") && ALLOWED_FILTERS.contains(&"gainmap"));
    }

    #[test]
    fn defaults_to_allowed_without_a_query() {
        let out = select(
            parse_filters(SAMPLE, &HwView::default()),
            &ListFiltersRequest::default(),
            true,
            &HwView::default(),
        );
        assert_eq!(out.ffmpeg_filter_count, 7);
        assert_eq!(out.allowed_count, 2);
        assert!(out.filters.iter().all(|f| f.allowed));
        assert!(out.allowlisted_but_missing.contains(&"scale"));
    }

    #[test]
    fn query_searches_everything_case_insensitively() {
        let req = ListFiltersRequest {
            query: Some("SHIFT".into()),
            status: None,
        };
        let out = select(
            parse_filters(SAMPLE, &HwView::default()),
            &req,
            true,
            &HwView::default(),
        );
        assert_eq!(out.filters.len(), 1);
        assert_eq!(out.filters[0].name, "rgbashift");
        assert!(!out.filters[0].allowed);
    }

    #[test]
    fn status_blocked_lists_only_refused_filters() {
        let req = ListFiltersRequest {
            query: None,
            status: Some(FilterStatus::Blocked),
        };
        let out = select(
            parse_filters(SAMPLE, &HwView::default()),
            &req,
            false,
            &HwView::default(),
        );
        assert_eq!(out.filters.len(), 5);
        assert!(out.note.contains("disabled"));
    }

    /// Drives the real ffmpeg; passes trivially if it isn't on `PATH`.
    #[test]
    fn parses_the_installed_ffmpeg() {
        let Ok(text) = ffmpeg_filters_output() else { return };
        let out = select(
            parse_filters(&text, &HwView::default()),
            &ListFiltersRequest::default(),
            true,
            &HwView::default(),
        );
        assert!(
            out.ffmpeg_filter_count > 100,
            "only {} filters parsed",
            out.ffmpeg_filter_count
        );
        assert!(out.allowed_count > 50);
        assert!(out.filters.iter().any(|f| f.name == "xfade"));
    }

    #[test]
    fn every_known_risky_filter_is_off_the_allowlist() {
        for name in FILE_ACCESS.iter().chain(NATIVE_PLUGINS).chain(NETWORK) {
            assert!(
                !ALLOWED_FILTERS.contains(name),
                "{name} is allowlisted but touches files/code/network"
            );
        }
    }
}
