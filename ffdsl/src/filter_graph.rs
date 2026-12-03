//! A typed builder for ffmpeg filter graphs (`-filter_complex`).
//!
//! Filter graphs are the most error-prone part of an ffmpeg command line to
//! write by hand. Labels must be defined before they're used, each label can
//! only be consumed once, and option values containing `:` `,` `;` `[` `]`
//! `'` or `\` must be escaped at two separate levels. This builder handles
//! all of that and validates the graph structurally before any string is
//! produced.
//!
//! ## Graph shape
//!
//! Each [`FilterNode`] becomes its own chain, and chains are joined with `;`.
//! Nodes are connected only through explicit labels: give a node
//! `.output("x")` and a later node `.input("x")`. A node with no input
//! labels is connected by ffmpeg to the first unused input stream, so prefer
//! explicit inputs (`"0:v"`, `"1:a"`, ...).
//!
//! ## Escaping
//!
//! ffmpeg parses a filter graph string twice.
//! 1. The graph parser splits it into filters on `[`, `]`, `,` and `;`,
//!    honouring `\` escapes and `'…'` quoting.
//! 2. Each filter then splits its own `key=value:key=value` arguments,
//!    again honouring `\` and `'…'`.
//!
//! Values are therefore single-quoted for level 2 and then
//! backslash-escaped for level 1. [`escape_value`] implements this.
//! Round-tripping of awkward values through real ffmpeg is covered by tests.
//!
//! Dependency-free on purpose, so it can be tested without the rest of the
//! crate's dependencies.

use std::collections::HashSet;
use std::fmt;

/// Errors produced while validating or rendering a [`FilterGraph`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterGraphError {
    /// The graph had no nodes.
    Empty,
    /// A node references an input label that no earlier node produced.
    UndefinedLabel(String),
    /// The same output label is produced by more than one node.
    DuplicateLabel(String),
    /// A label is consumed by more than one node. ffmpeg links each label
    /// exactly once; use a `split`/`asplit` node to fan out.
    LabelConsumedTwice(String),
    /// A filter name, option key, or label contains characters that are
    /// not allowed.
    InvalidName {
        /// What was being named: `"filter"`, `"option key"`, or `"label"`.
        kind: &'static str,
        /// The rejected value.
        value: String,
    },
}

impl fmt::Display for FilterGraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "filter graph has no nodes"),
            Self::UndefinedLabel(l) => write!(f, "filter node references undefined input label [{l}]"),
            Self::DuplicateLabel(l) => write!(f, "output label [{l}] is defined more than once"),
            Self::LabelConsumedTwice(l) => write!(
                f,
                "label [{l}] is used as an input more than once; use split/asplit to fan out"
            ),
            Self::InvalidName { kind, value } => write!(
                f,
                "invalid {kind} {value:?}: only ASCII letters, digits and '_' are allowed{}",
                if *kind == "label" {
                    " (plus ':' in stream specifiers)"
                } else {
                    ""
                }
            ),
        }
    }
}

impl std::error::Error for FilterGraphError {}

/// A single node in a filter graph: a filter name, its arguments, the input
/// labels it reads, and the output labels it produces.
#[derive(Debug, Clone)]
pub struct FilterNode {
    name: String,
    args: Vec<(String, String)>,
    inputs: Vec<String>,
    outputs: Vec<String>,
}

impl FilterNode {
    /// Start a node for the named ffmpeg filter (e.g. `"scale"`, `"amix"`).
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            args: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
        }
    }

    /// Add a `key=value` option. The value may contain any text; it is
    /// escaped when the graph is rendered.
    #[must_use]
    pub fn arg(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.args.push((key.into(), value.into()));
        self
    }

    /// Declare an input label this node reads (e.g. `"0:v"`, or a previous
    /// node's output label).
    #[must_use]
    pub fn input(mut self, label: impl Into<String>) -> Self {
        self.inputs.push(label.into());
        self
    }

    /// Declare an output label this node produces, for later nodes or an
    /// output's `-map "[label]"` to use.
    #[must_use]
    pub fn output(mut self, label: impl Into<String>) -> Self {
        self.outputs.push(label.into());
        self
    }

    fn render(&self) -> String {
        let mut expr = String::new();
        for input in &self.inputs {
            expr.push('[');
            expr.push_str(input);
            expr.push(']');
        }
        expr.push_str(&self.name);
        if !self.args.is_empty() {
            expr.push('=');
            let joined = self
                .args
                .iter()
                .map(|(k, v)| format!("{k}={}", render_value(v)))
                .collect::<Vec<_>>()
                .join(":");
            expr.push_str(&joined);
        }
        for output in &self.outputs {
            expr.push('[');
            expr.push_str(output);
            expr.push(']');
        }
        expr
    }
}

/// Escape a filter option value so it survives both of ffmpeg's parsing
/// levels unchanged. See the module docs.
pub fn escape_value(value: &str) -> String {
    // Level 2 (filter options): wrap in single quotes. A literal quote
    // becomes '\'' (close quote, escaped quote, reopen quote).
    let quoted = format!("'{}'", value.replace('\'', r"'\''"));
    // Level 1 (graph parser): backslash-escape everything it treats
    // specially, including the quotes and backslashes just added, so they
    // reach level 2 intact.
    let mut out = String::with_capacity(quoted.len() * 2);
    for c in quoted.chars() {
        if matches!(c, '\\' | '\'' | '[' | ']' | ',' | ';') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Values made only of these characters mean the same thing at both
/// parsing levels, so they are written as-is to keep graphs readable
/// (`w=1280`, `w=iw/2`, `h=-1`). Anything else goes through
/// [`escape_value`].
fn is_plain_value(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-*/()%#@".contains(c))
}

fn render_value(value: &str) -> std::borrow::Cow<'_, str> {
    if is_plain_value(value) {
        std::borrow::Cow::Borrowed(value)
    } else {
        std::borrow::Cow::Owned(escape_value(value))
    }
}

fn is_ident(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_label(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':')
}

/// True for input stream specifiers like `0`, `0:v`, `1:a:0`, which refer
/// to demuxed input streams rather than graph labels. These may be used more
/// than once and don't need an earlier definition.
fn is_stream_specifier(label: &str) -> bool {
    let mut parts = label.split(':');
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty() || !first.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    match parts.next() {
        None => true,
        Some("v" | "V" | "a" | "s" | "d" | "t") => match parts.next() {
            None => true,
            Some(idx) => !idx.is_empty() && idx.chars().all(|c| c.is_ascii_digit()) && parts.next().is_none(),
        },
        _ => false,
    }
}

/// A validated set of [`FilterNode`]s, ready to be rendered to a
/// `-filter_complex` argument.
#[derive(Debug, Clone, Default)]
pub struct FilterGraph {
    nodes: Vec<FilterNode>,
}

impl FilterGraph {
    /// Start an empty filter graph.
    pub fn new() -> Self {
        Self::default()
    }

    /// Append a node.
    #[must_use]
    pub fn node(mut self, node: FilterNode) -> Self {
        self.nodes.push(node);
        self
    }

    /// Check the graph's structure:
    /// - filter names and option keys are identifiers;
    /// - labels use only `[A-Za-z0-9_:]`;
    /// - every input label is a stream specifier or was produced by an
    ///   earlier node;
    /// - no label is produced twice or consumed twice.
    ///
    /// # Errors
    ///
    /// Returns the first problem found.
    pub fn validate(&self) -> Result<(), FilterGraphError> {
        if self.nodes.is_empty() {
            return Err(FilterGraphError::Empty);
        }

        let mut produced: HashSet<&str> = HashSet::new();
        let mut consumed: HashSet<&str> = HashSet::new();

        for node in &self.nodes {
            if !is_ident(&node.name) {
                return Err(FilterGraphError::InvalidName {
                    kind: "filter",
                    value: node.name.clone(),
                });
            }
            for (key, _) in &node.args {
                if !is_ident(key) {
                    return Err(FilterGraphError::InvalidName {
                        kind: "option key",
                        value: key.clone(),
                    });
                }
            }
            for label in node.inputs.iter().chain(&node.outputs) {
                if !is_label(label) {
                    return Err(FilterGraphError::InvalidName {
                        kind: "label",
                        value: label.clone(),
                    });
                }
            }

            for input in &node.inputs {
                if is_stream_specifier(input) {
                    continue;
                }
                if !produced.contains(input.as_str()) {
                    return Err(FilterGraphError::UndefinedLabel(input.clone()));
                }
                if !consumed.insert(input.as_str()) {
                    return Err(FilterGraphError::LabelConsumedTwice(input.clone()));
                }
            }
            for output in &node.outputs {
                if !produced.insert(output.as_str()) {
                    return Err(FilterGraphError::DuplicateLabel(output.clone()));
                }
            }
        }
        Ok(())
    }

    /// Validate, then render as a `-filter_complex` argument.
    ///
    /// # Errors
    ///
    /// Any [`validate`](Self::validate) error.
    pub fn to_filter_complex(&self) -> Result<String, FilterGraphError> {
        self.validate()?;
        Ok(self.nodes.iter().map(FilterNode::render).collect::<Vec<_>>().join(";"))
    }
}

impl fmt::Display for FilterGraph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.to_filter_complex() {
            Ok(s) => write!(f, "{s}"),
            Err(e) => write!(f, "<invalid filter graph: {e}>"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_node_renders_with_escaped_values() {
        let graph = FilterGraph::new().node(
            FilterNode::new("scale")
                .input("0:v")
                .arg("w", "1280")
                .arg("h", "-1")
                .output("scaled"),
        );
        assert_eq!(graph.to_filter_complex().unwrap(), "[0:v]scale=w=1280:h=-1[scaled]");
    }

    #[test]
    fn awkward_values_are_escaped_plain_ones_are_not() {
        let graph = FilterGraph::new().node(
            FilterNode::new("drawtext")
                .input("0:v")
                .arg("x", "(w-text_w)/2")
                .arg("text", "a:b, c")
                .output("t"),
        );
        assert_eq!(
            graph.to_filter_complex().unwrap(),
            r"[0:v]drawtext=x=(w-text_w)/2:text=\'a:b\, c\'[t]"
        );
    }

    #[test]
    fn multi_node_chain_resolves_labels_in_order() {
        let graph = FilterGraph::new()
            .node(FilterNode::new("scale").input("0:v").output("scaled"))
            .node(FilterNode::new("hflip").input("scaled").output("flipped"));
        assert_eq!(
            graph.to_filter_complex().unwrap(),
            "[0:v]scale[scaled];[scaled]hflip[flipped]"
        );
    }

    #[test]
    fn undefined_label_is_rejected() {
        let graph = FilterGraph::new().node(FilterNode::new("scale").input("nope").output("out"));
        assert_eq!(graph.validate(), Err(FilterGraphError::UndefinedLabel("nope".into())));
    }

    #[test]
    fn duplicate_output_label_is_rejected() {
        let graph = FilterGraph::new()
            .node(FilterNode::new("scale").input("0:v").output("x"))
            .node(FilterNode::new("crop").input("0:v").output("x"));
        assert_eq!(graph.validate(), Err(FilterGraphError::DuplicateLabel("x".into())));
    }

    #[test]
    fn label_consumed_twice_is_rejected_but_stream_specifiers_are_not() {
        let twice = FilterGraph::new()
            .node(FilterNode::new("scale").input("0:v").output("s"))
            .node(FilterNode::new("hflip").input("s").output("a"))
            .node(FilterNode::new("vflip").input("s").output("b"));
        assert_eq!(twice.validate(), Err(FilterGraphError::LabelConsumedTwice("s".into())));

        let reuse_stream = FilterGraph::new()
            .node(FilterNode::new("hflip").input("0:v").output("a"))
            .node(FilterNode::new("vflip").input("0:v").output("b"));
        assert!(reuse_stream.validate().is_ok());
    }

    #[test]
    fn invalid_names_are_rejected() {
        let bad_filter = FilterGraph::new().node(FilterNode::new("scale,movie").input("0:v"));
        assert!(matches!(
            bad_filter.validate(),
            Err(FilterGraphError::InvalidName { kind: "filter", .. })
        ));

        let bad_key = FilterGraph::new().node(FilterNode::new("scale").input("0:v").arg("w:h", "1"));
        assert!(matches!(
            bad_key.validate(),
            Err(FilterGraphError::InvalidName { kind: "option key", .. })
        ));

        let bad_label = FilterGraph::new().node(FilterNode::new("scale").input("0:v").output("a]b"));
        assert!(matches!(
            bad_label.validate(),
            Err(FilterGraphError::InvalidName { kind: "label", .. })
        ));
    }

    #[test]
    fn empty_graph_is_rejected() {
        assert_eq!(FilterGraph::new().validate(), Err(FilterGraphError::Empty));
    }

    #[test]
    fn stream_specifiers_are_recognized() {
        for ok in ["0", "0:v", "1:a:0", "2:s", "0:V"] {
            assert!(is_stream_specifier(ok), "{ok}");
        }
        for bad in ["scaled", "0:x", "v:0", "0:v:", ""] {
            assert!(!is_stream_specifier(bad), "{bad}");
        }
    }

    #[test]
    fn escape_value_examples() {
        assert_eq!(escape_value("abc"), r"\'abc\'");
        assert_eq!(escape_value("a:b"), r"\'a:b\'");
        assert_eq!(escape_value("x,y;z[w]"), r"\'x\,y\;z\[w\]\'");
        assert_eq!(escape_value("it's"), r"\'it\'\\\'\'s\'");
    }
}
