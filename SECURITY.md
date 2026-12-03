# Security policy

FFDSL lets an AI model run ffmpeg on your computer, so its safety rules
matter. Reports are welcome.

## Supported versions

Only the latest release of each crate gets fixes.

| Crate | Supported |
|---|---|
| `ffdsl-mcp` | latest `ffdsl-mcp-v*` tag |
| `ffdsl` | latest `ffdsl-v*` tag |

## Reporting a vulnerability

Please **don't open a public issue** for a security problem. Instead:

- use GitHub's **Report a vulnerability** button on the repository's
  *Security* tab (private vulnerability reporting), or
- email **ps@forenxics.com** with "FFDSL security" in the subject.

Include the version you built (the tag or commit), your OS, the ffmpeg
version (first line of `ffmpeg -version`), the request or
steps that show the problem, and what you expected to happen. You will get
an acknowledgement within a week, and a fix or an explanation as soon as
practical. Once a fix is released you'll be credited in the changelog
unless you prefer not to be.

## What counts

The design and its limits are in the
[Security model](ffdsl-mcp/README.md#security-model) and
[Settings](ffdsl-mcp/README.md#settings). Examples of what we want to hear
about:

- a tool reading or writing a file outside the allowed folders, a non-media
  file, or an existing file without `overwrite: true`;
- reaching the network, a URL or another protocol while URL inputs are off;
- a `filter_complex` graph, effect, plugin name or other field that makes
  ffmpeg read, write or load something the server didn't choose;
- changing a protected setting through `ffmpeg_settings_change` without a
  valid authenticator code, reusing a code, or getting past the lockout;
- an approval window that shows something different from the change that
  is applied;
- a component download that installs without matching its pinned hash.

Out of scope, as documented limits:

- another tool with general shell or file access as you (a different MCP
  server, computer use) editing `settings.env` directly;
- crafted media inside an allowed folder that refers ffmpeg to other files
  in allowed folders (see *Residual risk*);
- bugs in ffmpeg itself, which should go to the
  [ffmpeg project](https://ffmpeg.org/security.html).
