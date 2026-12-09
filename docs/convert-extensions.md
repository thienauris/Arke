# Convert files: engines and extension commands

Ported from Atlas File Manager (AGPL-3.0, <https://github.com/neondeex/atlas-filemanager>).

## Engines installed from the panel

When a format needs an engine Arke can install, the panel offers it ("Install Opus · 1.4 MiB").
Two are built in, each pinned to an exact URL, size and SHA-256 (`crates/convert/src/engines.rs`):
Opus (`opusenc`, BSD) and Pandoc (GPL-2.0-or-later). A download that differs in size or hash is
thrown away; nothing is installed unless it unpacks completely.

They go to `ARKE_TOOLS_DIR` when that is set, else `D:\Arke\engines` when there is a D: drive,
else `%LOCALAPPDATA%\Arke\engines`. Other engines (ImageMagick, FFmpeg, Ghostscript, ...) are used
when found in `ARKE_TOOLS_DIR`, a `tools` folder beside `arke.exe`, or `PATH`.

## Commands on the Actions side

`%LOCALAPPDATA%\Arke\extensions\<name>\extension.toml` can add sectors to the Actions wheel:

```toml
id = "my-tools"
name = "My tools"

[[commands]]
id = "grayscale"
title = "Grayscale"
ring = true                       # the opt-in: without it the command is not on the wheel
requires = ["magick"]             # the programs it may run; all must be found
accepts = { extensions = ["png", "jpg"] }   # or dirs = true, or any = true
per_file = true                   # once per file (default) or once for the whole selection
run = "magick {input} -colorspace Gray {output}"

[[commands.prompts]]
name = "size"                     # used as {prompt:size}
label = "Size"
default = "50%"
```

The command line is split on spaces and each part is filled in on its own: `{input}`, `{dir}`,
`{stem}`, `{ext}`, `{output}` (`<dir>/<stem>_out.<ext>`) and `{prompt:NAME}`. No shell runs, and the
program must be one of `requires`. A `[[tools]]` entry (`name`, `path` relative to the folder)
supplies a program that ships with the extension.
