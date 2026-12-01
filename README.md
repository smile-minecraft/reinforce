# Reinforce

Reinforce is a self-hostable, domain-agnostic platform for source-grounded notes,
active-recall quizzing, timed visual exams and print-grade study sheet export.
It is built for an **AI-authored, human-reviewed** workflow: agents draft content
through the CLI or MCP server, and every draft passes a deterministic validator
and human review before it is published.

> Status: `0.2.0` — native clients. On top of the `0.1.0` server, WebApp and
> CLI, this release adds offline UniFFI bindings, a 2D canvas view for notes,
> device study sync, a native SwiftUI app for iPhone and iPad, and a GPUI
> desktop reader and quiz runner. Android is planned for a later release.

## Repository layout

| Path | Purpose |
| --- | --- |
| `crates/reinforce-core` | Pure domain layer: SQLite storage, models, validator, FSRS, quiz engine |
| `crates/reinforce-desktop` | Native GPUI desktop reader and quiz runner for a local database |
| `crates/reinforce-ffi` | Synchronous UniFFI bindings for offline Swift and Kotlin clients |
| `crates/reinforce-export` | Embedded Typst PDF engine and lossless Markdown export |
| `crates/reinforce-kit` | Offline workspace CLI: workspaces, isolated root, engines, parsing and doctor |
| `crates/reinforce-server` | HTTP/WS API, embedded WebApp, MCP server and the `reinforce` CLI |
| `web/` | Touch-first WebApp (React, TypeScript, Vite, Tailwind CSS, i18n) |
| `apps/ios/` | Native offline SwiftUI app for iPhone and iPad using `reinforce-ffi` |

### Offline authoring toolkit

`reinforce-kit` turns a workspace directory into a standard bundle without a
running server. It only depends on `reinforce-core`, and every entity key gets a
deterministic UUIDv7 id derived from the workspace namespace, so re-importing the
same workspace updates rows instead of creating duplicates.

```sh
cargo run -p reinforce-kit -- init my-workspace --subject physiology
# add TOML files under content/<kind>/ and files under assets/, then:
cargo run -p reinforce-kit -- check my-workspace
cargo run -p reinforce-kit -- build my-workspace --out my-bundle
cargo run -p reinforce-server -- import my-bundle --db ./reinforce.db --blobs ./blobs --mode owner
```

A minimal card; resources use `file = "assets/fig-01.png"` and are referenced as
`$resource/fig-01`:

```toml
title = "Membrane transport"
topics = ["transport"]
status = "draft"

[[blocks]]
type = "markdown"
text = "Diffusion moves solutes down their concentration gradient."

[[blocks]]
type = "image"
resource_id = "$resource/fig-01"
alt = "Membrane cross-section"
```

`check` runs the same core validation as the server and reports every problem
with its file and field. `build` writes `bundle.jsonl` plus content-addressed
`assets/` and refuses to write into a non-empty or in-workspace directory.

Five authoring helpers cover the work around those entity files:

```sh
cargo run -p reinforce-kit -- crop --input page.png --out crop-a.png \
  --page 2 --bbox '0.1,0.1,0.6,0.6' --page-size 60x40 --json
cargo run -p reinforce-kit -- sheet --input crop-a.png --out sheet.png --columns 2 --json
cargo run -p reinforce-kit -- pins --markers markers.json \
  --base-image page.png --overlay-image page.png \
  --base-id <base-uuidv7> --overlay-id <overlay-uuidv7> --json
cargo run -p reinforce-kit -- snapshot --workspace my-workspace --out before.json --json
cargo run -p reinforce-kit -- compare --workspace my-workspace --snapshot before.json --json
```

`crop` takes a rendered page image plus its page size and `/Rotate` value; bboxes
are expressed in displayed page coordinates. `sheet` builds a labelled contact
sheet, `pins` emits a core-validated `interactive_pins` block, and
`snapshot`/`compare` guard locked fields such as `answer` during batch rewrites.
Agent-neutral guides for splitting questions, answer discipline, source
textbooks and batch rewrites live in `skills/zh-TW/` and `skills/en/`.

### Pushing a workspace

`push` sends a checked workspace to a running server as proposals; `status`
prints the same comparison without uploading or submitting anything, and
`pull-status` reports the review state and rejection notes of every proposal
this workspace submitted.

```sh
cargo run -p reinforce-kit -- login  --server https://reinforce.example   # token from stdin
cargo run -p reinforce-kit -- status --server https://reinforce.example --json
cargo run -p reinforce-kit -- push   --server https://reinforce.example --json
cargo run -p reinforce-kit -- pull-status --json
```

The token is read from `REINFORCE_TOKEN` first and from the native credential
store second (macOS Keychain, Windows Credential Manager, Linux kernel keyring).
`login` reads the token from standard input only and refuses a terminal, so it is
never an argument, a file, a log line or part of `.kit`; on a platform without a
backend the command reports it instead of writing the token somewhere else.
`logout` removes the stored entry. `--server` (or `REINFORCE_SERVER`) is
remembered in `.kit`, so later commands can omit it.

An environment token is only used for a server the caller named explicitly with
`--server` or `REINFORCE_SERVER`. A workspace can be untrusted, so an origin it
remembers may only use the credential stored for exactly that origin; otherwise
`push` fails before any request is sent. Plain HTTP is accepted only on a
loopback host, redirects are never followed and environment proxies are ignored,
so the bearer token cannot travel to another origin.

The first push compares every entity three ways: the current local file, the
content `.kit` recorded as last synced, and what the server holds now.

- Only the local side changed: the entity is sent.
- Only the server side changed: it is listed as skipped and never overwritten.
- Both changed, or the server differs with no baseline (for example after
  deleting `.kit`): exit code 4 and nothing is sent in that run.
- Identical content on both sides: nothing is sent; an identical pending
  proposal is not resubmitted.
- A pending proposal that holds different content blocks the new version: the
  run reports waiting with the proposal id until that proposal is approved or
  rejected, so an older approval can never land after a newer version.

A run uploads missing images first (the server deduplicates by SHA-256 and
rejects a token proposal that references an image whose bytes are not stored,
so `upload = false` is only for non-image material), then packs the changed
entities into proposals of about 256 KiB. Entities that reference each other
travel in one request because the server resolves references inside a batch or
against already published rows.

A single connected group may be larger than the packing target: the real limit
is the request body the server accepts (2 MiB), and a group is sent whole while
it fits, with the packed size as a target rather than a hard cap. A group above
that limit is split along its dependency order: the referenced entities go
first, and the referring ones wait for the earlier part to be approved. Only a
reference cycle larger than one request is refused, because it cannot be split
at all. A proposal must carry at least one subject-bearing entity, so a change
set with only resources or edges waits for the next subject-bearing change and
says so. A batch that references an entity whose proposal is still pending, or
one rejected and not published, is reported as waiting with the blocking
proposal ids instead of sending a request the server would reject.

A rejection is not a dead end: when any member of a rejected proposal changes,
every still-unpublished member of that proposal is sent again as one corrected
batch, because the edited entity usually references the rest of it. A rejected
proposal whose members are all unchanged is not resent automatically.

Every step is recorded in `.kit/state.json` before and after the request, under a
lock that makes a second concurrent push fail with a clear error, keyed by server
origin. An interrupted push therefore converges: a blob that already reached the
server is not duplicated, and a proposal that was submitted but whose response
was lost is recovered at the start of the next run (from this workspace's own
token; for the very first run by identical content submitted after the recorded
intent). Deleting `.kit` only loses the baseline: identical remote content is
treated as synced, different remote content is a conflict, and edges are reported
as skipped because the server exposes no endpoint that returns an edge's type and
both endpoints.

`status` reports one of `up-to-date`, `changes`, `pending`, `waiting`,
`rejected`, `skipped` (push only) or `conflict`; `up-to-date` is reserved for a
workspace with nothing open. A token that carries the `publish` permission and
belongs to a holder with reviewer rights on every subject in the batch publishes
immediately instead of waiting for review, provided review is disabled in the
server settings and every entity in the batch resolves to a subject. Without a
token the command fails with exit code 3; conflicts exit 4; check failures exit
1; usage errors exit 2.

`reinforce-kit` also keeps every generated artifact inside one *root* directory,
which may sit on a large or external drive. The root layout is:

```text
reinforce-root.toml  engines/ runtimes/ models/ cache/ workspaces/ logs/ tmp/ home/
```

```sh
cargo run -p reinforce-kit -- root init "/Volumes/Study/reinforce"  # new or empty directory
cargo run -p reinforce-kit -- root show --json                      # id, usage, free space, capabilities
cargo run -p reinforce-kit -- root use "/Volumes/Other/reinforce"   # validate and switch
cargo run -p reinforce-kit -- gc                                    # dry run: list what would be deleted
cargo run -p reinforce-kit -- gc --yes                              # delete cache/ and tmp/ contents
cargo run -p reinforce-kit -- doctor --json                         # machine and engine candidates
cargo run -p reinforce-kit -- doctor --facts facts.json             # decisions from recorded facts
```

The root remembers a `root_id` in `reinforce-root.toml`, and the small settings
file (`<platform config dir>/reinforce-kit/config.toml`, overridable with
`REINFORCE_KIT_CONFIG`) records the active path and id. `root init` creates only
the final directory: its parent must already exist, so an unmounted external
drive is never silently recreated on the internal disk. A missing drive, a
malformed manifest or a different root mounted at the same path fails with exit
code 3 and never creates directories; `root init` switches only with
`--replace`, is checked before anything is created, and the previous root is
left untouched. Stored paths are UTF-8 (non-UTF-8 roots are rejected) and are
canonicalized without the Windows `\\?\` prefix, so the settings file, JSON and
later child process arguments all carry the same plain path.

`root status` measures every section without following symbolic links or Windows
junctions, reports free space, and probes the filesystem with temporary entries
inside the root (symlink, hardlink, executable bits, case sensitivity), removing
them again afterwards. A filesystem without symlinks or executable bits cannot
host `engines/` or `runtimes/`, but `models/`, `workspaces/` and `cache/` still
work; on Windows a missing symlink privilege is reported separately and never
blocks engines.

`gc` is a dry run unless `--yes` is passed. It only empties the contents of
`cache/` and `tmp/`, never touches `engines/`, `runtimes/`, `models/`,
`workspaces/`, `logs/` or `home/`, refuses when `cache/` or `tmp/` is itself a
link, and removes links without following them, so re-running converges.

### Pinned tools and isolated runs

`tool` downloads exactly one pinned build per platform from a manifest compiled
into the binary; there is no flag, environment variable or remote file that can
add an entry, change a URL or weaken the transport rules.

```sh
cargo run -p reinforce-kit -- tool list
cargo run -p reinforce-kit -- tool install uv --yes   # prints source, size, licence first
cargo run -p reinforce-kit -- tool verify uv          # re-hashes every installed file
cargo run -p reinforce-kit -- tool run uv --offline -- --version
```

The manifest is `crates/reinforce-kit/src/tool.rs`. It currently pins uv 0.13.10
for macOS arm64/x86_64, Linux x86_64/aarch64 (GNU) and Windows x86_64, with the
archive URL, byte size and SHA-256 taken from the release's `sha256.sum` and
`dist-manifest.json`. A platform without an entry is refused with exit code 3
instead of falling back to another build.

`tool install` requires consent: pass `--yes`, or confirm the printed source,
size and licence at an interactive prompt. Without a terminal and without
`--yes` it refuses with exit code 2 before any request. Downloads are HTTPS
only; every redirect is re-checked against the same scheme rule and a fixed host
allowlist, the caller's proxy variables are ignored, a deadline and the
manifest's exact byte count are enforced, and the archive is discarded unless
the SHA-256 matches. The archive is unpacked into `tmp/` after every entry is
checked: absolute paths, `..`, Windows drive prefixes, backslashes, symbolic and
hard links, device nodes, deep nesting and oversized entries are refused as a
whole. Only then is the result renamed to `runtimes/<name>/<version>/`.

Each installation carries `install.toml` with the SHA-256 and size of every
file. `tool verify` re-hashes them, reports missing, changed and unexpected
files, and also checks that the record names this platform's pinned archive.
`tool install` replaces a damaged installation; a verified installation is
reused without downloading again, and any failure leaves no executable behind,
so re-running converges. Only the version named by the manifest is ever
executed: a `runtimes/uv/<other>/uv` left behind by hand is never on `PATH` and
never selected, and `tool run`, `env install` and `root relocate` re-verify the
pinned files after taking the root lock and refuse to run anything that does
not match.

`tool run` starts the installed tool with an empty environment. Only these
variables survive, all pointing inside the root: `HOME`/`USERPROFILE`,
`TMPDIR`/`TEMP`/`TMP`, `XDG_CACHE_HOME`/`XDG_CONFIG_HOME`/`XDG_DATA_HOME`/
`XDG_STATE_HOME`/`XDG_RUNTIME_DIR`, `UV_CACHE_DIR`, `UV_PYTHON_INSTALL_DIR`,
`UV_TOOL_DIR`, `UV_TOOL_BIN_DIR`, `UV_PYTHON_PREFERENCE=only-managed`,
`UV_NO_CONFIG`, `UV_NO_MODIFY_PATH`, `HF_HOME`, `MODELSCOPE_CACHE`,
`MINERU_HOME`, `PYTHONNOUSERSITE`, `PYTHONDONTWRITEBYTECODE`, and `PATH` made of
the pinned runtime directories plus the operating system's own directories.
`HF_HOME`, `MODELSCOPE_CACHE` and `MINERU_HOME` point into `models/`, which `gc`
never touches. Windows
additionally keeps `SystemRoot`, `WINDIR`, `SYSTEMDRIVE`, `NUMBER_OF_PROCESSORS`,
`PROCESSOR_ARCHITECTURE` and `PATHEXT`, which the system loader and runtimes
need; none of them can carry a credential. Tokens, proxy settings,
`PYTHONPATH`, `LD_*`/`DYLD_*` and `SSH_AUTH_SOCK` are never inherited. Arguments
are passed as `argv` without a shell, stdin is closed, stdout and stderr are
drained continuously with a bounded tail, and the working directory is a fresh
`tmp/run-<id>/` that is removed afterwards. A normal run keeps the root's home
but uses a uv cache inside its run directory; an offline run keeps HOME, the
temporary directories, the XDG directories and the uv cache there too, so a run
cannot change what a later online install reads.

A deadline, Ctrl-C, an output overrun or the leader exiting normally stops the
process group; descendants that created a new session are found with `ps`
snapshots taken while the run is active and are killed individually (Windows
uses a Job Object for the whole tree). That `ps` fallback is best effort: a
descendant that both escapes its group and appears after the last snapshot can
survive, and the outcome then reports `output_incomplete` instead of claiming
the whole tree was stopped. Runs are logged under `logs/` with the command
arguments and the tail of stdout and stderr; stdin, environment values and file
contents that were not printed are never recorded. `tool run` keeps this CLI's
exit-code vocabulary: a non-zero child becomes exit 1, and the child's own code
stays in the JSON `exit_code`.

`tool run` holds a shared root lock for the whole run, so `gc --yes` (exclusive
lock) refuses while a tool is running. Installs and `env` builds take the
exclusive lock, which keeps two writers from racing.

### Offline runs and the sandbox

`--offline` never silently degrades. Before an offline run the toolkit measures
the operating system's isolation by executing a probe inside it: a write inside
the run directory must succeed, while a write to a sibling inside the root, to
`reinforce-root.toml`, outside the root and a socket must all fail. Only then is
the run labelled `sandboxed`. A run may write its own `tmp/run-<id>/` and the
explicit write paths its caller passed (only environment rebuilds pass any, and
they are limited to that environment's staging directory and `cache/uv`); the
rest of the root, including `runtimes/`, is read-only.

* macOS uses `/usr/bin/sandbox-exec` with a generated profile that denies all
  network operations and every write outside the run directory (`/dev` is
  exempt). It still permits `mach-lookup`, so it is not an adversarial jail.
* Linux uses `bwrap` when it is installed and works: the system is read-only,
  only the run directory and explicit write paths are bound writable, `/run`,
  `/var/run` and `/tmp` are replaced with empty tmpfs mounts so unix sockets
  such as `docker.sock` or the ssh agent socket are unreachable, and the
  network, pid, ipc, uts and cgroup-try namespaces are unshared with all
  capabilities dropped.
* Windows has no supported mechanism in this version, so runs are `redirected`.

If the sandbox is unavailable, `--offline` fails with exit code 3. Passing
`--allow-redirected` downgrades explicitly: the environment is still redirected,
but writes and network are not restricted, and the JSON reports
`"isolation": "redirected"` (otherwise `"sandboxed"`). A successful measurement
is cached per root, sandbox, profile version and system version under
`cache/sandbox/` (outside every directory a sandboxed child may write); a
failure is not cached, so installing `bwrap` takes effect immediately. The
sandbox restricts writes and network only: reads outside the root stay allowed,
because tools must read the system's own libraries.

### Python environments

```sh
cargo run -p reinforce-kit -- env install mineru --lock mineru.lock --python 3.12.9 --yes
cargo run -p reinforce-kit -- env list
cargo run -p reinforce-kit -- env remove mineru
```

`env install` uses only the pinned `uv` from `runtimes/`, creates
`engines/<name>/` from a requirements file where every requirement carries a
SHA-256 hash, and runs `uv pip sync --require-hashes --no-build` so only wheels
are installed and no source build script runs. Backslash continuations are
joined into logical lines; a requirement without a hash is refused even when it
follows a hashed one. Only `--index-url` and `--extra-index-url` are accepted as
options, they must be HTTPS without credentials, and local paths, editable
installs, VCS and direct URL requirements are rejected. The environment is built
in a staging directory and moved into place only when it is complete. Next to it
are a copy of the lock and `environment.toml` with the lock hash, exact Python
version and uv version. The user's Python, pip and site-packages are never used.

`root relocate <path>` adopts a root the user moved: it verifies that the new
path carries the configured `root_id`, updates the settings, and rebuilds every
environment from its recorded lock with `UV_OFFLINE=1` and the root's cache,
writing only that environment's staging directory and `cache/uv`.
`workspaces/` and `models/` are never touched. A rebuild failure is listed per
environment, the settings still point at the new path, and running the same
command again retries the rebuild on the active path. While any engine
environment exists, `gc` keeps `cache/uv` (it is the only source for that
rebuild) and lists the reason; `gc --yes --include-uv-cache` is the explicit
opt-in to delete it.

### Parsing engines and the intermediate document

`parse` turns one PDF from the workspace's `sources/` directory into
`parsed/<source>/document.json` (`format = 1`) and `parsed/<source>/images/`.
Parsing is always offline: installing is the only step that may use the network.

```sh
cargo run -p reinforce-kit -- engine list
cargo run -p reinforce-kit -- engine install mineru --yes   # prints sources, sizes and licences first
cargo run -p reinforce-kit -- engine verify mineru          # re-hashes every model file and imports the package
cargo run -p reinforce-kit -- parse sources/exam.pdf        # default engine: mineru
cargo run -p reinforce-kit -- parse sources/exam.pdf --engine text-layer
cargo run -p reinforce-kit -- parse sources/exam.pdf --engine docling --ocr-mode auto
cargo run -p reinforce-kit -- parse sources/exam.pdf --engine marker --ocr-mode txt
cargo run -p reinforce-kit -- parse sources/exam.pdf --engine paddleocr-vl
cargo run -p reinforce-kit -- parse sources/exam.pdf --engine glm-ocr
cargo run -p reinforce-kit -- engine remove mineru --yes
```

Six engines are built in. `text-layer` is pure Rust and reads the text layer a
PDF already contains; a page without one is recorded with `"needs_ocr": true`
and no blocks, never as an empty success. A document in which every page needs
OCR is written but the command exits 1.

`mineru` is MinerU 4.0.10 in a pinned environment, run at its `basic` tier
(in-process layout and OCR models); the VLM tiers are not offered because they
are not verified for offline use here.

`docling` is Docling 2.154.0 in a pinned environment: it reads a text layer,
detects layout regions, rebuilds tables with the accurate TableFormer and OCRs
scanned pages with RapidOCR's PP-OCRv6 Chinese recogniser. `--ocr-mode` is
`auto` (OCR on bitmap regions, the default), `txt` (text layer only) or `ocr`
(full-page OCR). With `txt`, a page that produces no block is recorded as
needing OCR, so a scanned PDF is reported instead of silently turning into an
empty document.

`marker` is Marker 2.2.1 in a pinned environment, run in its `fast` (Indra ONNX)
pipeline. `--ocr-mode` is `auto` (`fast`, the default), `txt` (`no_ocr`) or `ocr`
(`fast` with full-page OCR forced). The `balanced` and `vllm` pipelines are not
offered: they need Surya VLM weights that are not part of the pinned set.

`paddleocr-vl` and `glm-ocr` are vision-language engines: they rasterise a page
with `pypdfium2` and read it with a pinned 0.9B model through transformers.
PaddleOCR-VL 0.9B is Baidu's NaViT + ERNIE-4.5-0.3B model (Apache-2.0);
GLM-OCR 0.9B is Z.ai's CogViT + GLM-0.5B model (MIT). They share one hashed
runtime lock, so installing either builds exactly the same wheel set, and
differ only in the pinned weights, the prompt and the transformers class. What
is *not* pinned is the two-stage layout pipeline they are usually served with
(PP-DocLayoutV2/V3 are Paddle inference programs and would mean a second
runtime), so these two engines read whole pages and report no coordinates:
every block of theirs has `"bbox": null`, split on the paragraph boundaries the
model itself reports, and a `table` or `formula` block is whatever the model
wrote as one. Both accept `dpi` (96–400, default 200) and `max_tokens`
(128–8192, default 2048) as recorded parameters. Z.ai's hosted GLM-OCR API is
refused rather than merely unused: no API key, base URL or remote option is
ever passed, a variable from `GLM_API_KEY`, `GLM_BASE_URL`, `GLM_OCR_API_KEY`,
`GLM_OCR_BASE_URL`, `ZAI_API_KEY`, `ZHIPUAI_API_KEY` or `ZHIPUAI_BASE_URL` is
rejected before a child starts, and the driver re-checks its own environment
before it loads a weight.

Docling and the two vision-language engines need `torch`, and Marker needs the
`onnxruntime` and `cryptography` wheels; none of those publishes a macOS x86_64
build, so those engines are refused on Intel Macs before anything is installed
(and `doctor` marks them unavailable with that reason). MinerU's `torch` lock
has the same limit.

`crates/reinforce-kit/fixtures/pdf/` holds four self-made Chinese samples (a
scanned PDF, a text-layer PDF with a figure, a table page and a figure page)
with the expected result of every engine on each; see the README next to them.
They are the input of the manual offline check, because the pinned engines cannot
run in CI.

The document records the source path and SHA-256, the engine name, version,
parameters and isolation level, and one entry per page from 1 with `width`,
`height` and blocks of `{kind, text, bbox, images, confidence}`. Every field the
engine did not report stays `null` (a block always carries `images`, empty when
it has none). A bounding box that is not already in `0..1` is converted with the
page size; a value outside `0..1` by at most `0.005` is treated as a rounding
error and clamped; every other invalid or degenerate box is dropped and recorded
in the document's `warnings` with the page, block index, original value and
reason. Nothing is guessed.

Images are separate files whose names (`page-0001-00.png`) are generated here,
never taken from the engine. A block lists every image it references, including
`<img src="...">` inside table or figure HTML and multiple images in one block;
the HTML is rewritten to the document-relative names. A remote, absolute or
escaping `src` is removed from the text and recorded as a warning. The writer
refuses a document that references an image it did not produce, or produces an
image no block references. Nothing outside `parsed/<source>/` is written, and
the directory is replaced atomically: the new one is staged next to it, the old
one moved aside and removed only after the rename succeeded. A `parsed/` or
`parsed/<source>` that is a symbolic link or junction is refused; `--force`
rebuilds a document directory whose `document.json` no longer parses.

Pages are parsed and cached in chunks of 40 (`--chunk-pages`). The key is the
source SHA-256, the page range, the engine version, the lock and model digest and
the parameters, so a different engine version, model set, parameter or chunk
size never reuses a stale range. Each `cache/parse/<engine>/<key>/` directory
carries a payload hash and a hash per image; a damaged or stale chunk is
discarded and only that range is parsed again. An interrupted run keeps its
finished chunks and the next run continues with the missing ones; `--force`
re-parses everything. The cache lives in the root's `cache/` and is emptied by
`gc`.

MinerU is installed from the lock compiled into the crate
(`crates/reinforce-kit/src/engine/mineru.lock`, with the exact reproducing
command and the documented exceptions at the top): it is a universal, fully
hashed lock installed wheel-only with `--require-hashes --no-build`. The lock is
resolved with `--exclude-newer 2026-10-06T00:00:00Z`, one week after MinerU
4.0.10, so every dependency is a version that existed when MinerU was released;
without it the resolver picks newer packages MinerU cannot use (docvortex 0.7.0
expects a tuple for `private_ranges` and fails on PDFs with a text layer).
`jieba` is omitted because PyPI publishes only a source archive and MinerU
imports it only in its optional doclib full-text index path, where the import is
guarded; `engine verify` imports that module to prove the omission does not
break parsing. Models are pinned at one upstream revision
(`opendatalab/MinerU-4_models_torch`, Apache-2.0): twelve files, 894,881,643
bytes, each with its size and SHA-256 compiled in. `engine install` downloads
them into temporary files and renames a file into place only after its size and
hash match. `parse` re-hashes every model file before the first chunk; a missing
or changed file is reported with exit code 3 and nothing tries to download it.
`engine verify` also reads every `site-packages/*.dist-info/METADATA`, compares
the names and versions with the ones recorded at install time and with the lock,
and reports missing, extra or version-changed distributions (a wheel swapped by
hand inside the environment is damage). The environment records that list when
it is built; a manual `pip install` inside it makes verification fail.

Docling, Marker, PaddleOCR-VL and GLM-OCR follow the same rules with their own
pinned sets. Docling's
lock (`crates/reinforce-kit/src/engine/docling.lock`) names `onnxruntime`
explicitly because `docling[standard]` does not pull it and the RapidOCR backend
needs it; its models are the layout model and the accurate TableFormer from
Hugging Face plus RapidOCR's PP-OCRv6 detection, recognition, orientation and
dictionary files from ModelScope — ten files, 397 MB, each pinned with a size and
SHA-256 at an immutable revision. Code-formula, picture-classifier and VLM
artifacts are never downloaded because the arguments never enable them. Marker's
lock (`crates/reinforce-kit/src/engine/marker.lock`) is CPU-only, with `torch`
confined to an upstream extra; its models are the 30 files of
`datalab-to/indra-ocr` at one commit (109 MB) plus the `GoNotoCurrent-Regular`
rendering font. The Indra weights are published under the AI Pubs Open RAIL-M
licence (modified), which carries use restrictions; the font is SIL OFL 1.1.
Marker's cloud services arrive as libraries and are never enabled: no
`--llm_service` is ever passed, no API key reaches the child, and every URL in
argv is refused. The two vision-language engines share one lock
(`crates/reinforce-kit/src/engine/vlm.lock`): transformers 5.24.1 on torch
2.15.0, with `torchvision` named explicitly because GLM-OCR's processor needs it
and `pypdfium2` for rasterisation. Their models are the weight file, the
configuration, the tokenizer and the chat template of one commit each — twelve
files and 1.9 GB for `PaddlePaddle/PaddleOCR-VL`, eight files and 2.6 GB for
`zai-org/GLM-OCR` — with every size and SHA-256 compiled in. No repository code
is part of the pinned set: the runtime carries both model classes, so
`trust_remote_code` is never passed.

Every child runs through the runner and the offline sandbox: argv only, no
shell, a deadline per chunk (30 minutes, 60 for Docling's CPU OCR), bounded
output, the whole process tree stopped on timeout or Ctrl-C, and a cleared
environment. Model files stay read-only for the engine; only MinerU's own
`models/mineru/models/.locks` directory, the Docling report directory and the
staging directory are writable. Each engine writes its own report into a staging
directory and this process verifies it before moving the result into `parsed/`.
Docling exits 0 even when it converts nothing, so its report has to exist and
list exactly the requested pages; that, not the exit code, decides success. On a
platform without a working sandbox, `parse` refuses unless `--allow-redirected`
is given, and the actual level is recorded in the document.

`--json` prints exactly one object on stdout; progress and human messages go to
stderr. A failing engine keeps the last twelve non-empty stderr lines and names
the full log file, instead of a single truncated line. Exit codes: 0 success, 1 a document whose pages all still need OCR, 2
usage errors (unknown engine or parameter, a source outside `sources/`,
`--ocr-mode` on `text-layer`), 3 environment errors (engine not installed,
missing model, no sandbox without `--allow-redirected`, an unreadable or
oversized PDF).

### TikZ figures

`tikz render` typesets one figure body into an SVG inside the workspace. A body
is a `tikzpicture`, a `\chemfig` call, a formula or plain text; the preamble is
not the author's business.

```sh
cargo run -p reinforce-kit -- tikz install --yes    # prints sources, sizes and licences first
cargo run -p reinforce-kit -- tikz status
cargo run -p reinforce-kit -- tikz render figures/membrane.tex   # writes assets/membrane.svg
cargo run -p reinforce-kit -- tikz render figures/membrane.tex --out assets/fig-01.svg
```

Every glyph in the SVG is a filled path, so a figure never depends on a font
installed on the machine that displays it. Text that was pure black becomes
`currentColor`, which makes the same file readable on a light and on a dark page;
any other colour is content and is copied unchanged. The root element is
transparent, and an SVG that still carried a `<text>` element, a font reference
or an external link is refused rather than written.

Installing downloads the pinned Tectonic 0.17.0 build for this platform (five
targets, each with its archive size and SHA-256 compiled in) and Noto Sans CJK TC
Regular (SIL OFL, downloaded from a commit-pinned URL so the bytes cannot change
under the pin). It then primes the offline bundle: it compiles one fixed sample
that touches every size and series of the Latin families, the maths fonts at all
three sizes, the AMS symbols, TikZ, `chemfig` and CJK text, and caches the
resulting TeX Live resources in `cache/tectonic/`. The install ends by compiling
that sample again with `--only-cached` inside the offline sandbox, so a primed
bundle is only recorded when an offline render has actually worked.

Rendering is a two-step pipeline, both steps in an isolated child process:
Tectonic compiles the wrapped document with `--untrusted` and `--only-cached`,
and the kit converts the resulting PDF into SVG itself. A body is checked before
anything runs: it may not read or write a file, run a shell command, load a
package or change how the document is parsed, and the wrapper additionally
replaces the user-facing readers (`\input`, `\include`, `\includegraphics`, …)
for the duration of the body. `\csname` and `\catcode` are refused, so a body
cannot assemble a blocked command from parts. Anything the check misses still
runs inside the sandbox, which allows writes only in the run directory and no
network at all; the deadline stops a body that never terminates together with its
whole process tree, and a platform without a working sandbox refuses to render
unless `--allow-redirected` is given (the level is recorded in the cached figure).

The wrapper loads a fixed set of libraries — `arrows.meta`, `arrows.spaced`,
`angles`, `backgrounds`, `calc`, `chains`, `decorations.markings`,
`decorations.pathmorphing`, `decorations.pathreplacing`, `fit`, `intersections`,
`math`, `matrix`, `patterns`, `plotmarks`, `positioning`, `quotes`,
`shapes.arrows`, `shapes.geometric`, `shapes.misc` — plus `amsmath`, `amssymb`,
`xcolor`, `chemfig` and `xeCJK` with the pinned CJK font for every size. Latin
text is set from single OpenType files rather than the default TeX font shapes,
so `\small` inside a picture does not need one more bundle file per size. Bold
and italic CJK fall back to the regular face (reported as a warning, because
there is no second CJK weight): use `\textbf` on Latin text, or a `tikz` node
style, when the weight matters.

A rendered figure is cached under `cache/tikz/<key>/` with its SVG and a record;
the key covers the body's SHA-256 and every pinned input that shaped it (engine
version, target and archive hash, font hash, format version). A second render of
the same body — even after the engine was removed — is served from the cache
without starting TeX. `--force` renders again and replaces the entry, and a
damaged entry (a truncated or rewritten SVG) is discarded instead of served. The
cache lives in the root and is emptied by `gc`, which also drops the primed
bundle; run `tikz install --yes` once afterwards to restore it. A body that needs
a TeX resource outside the primed set fails with a message naming that fact and
the command that fixes it, never with a silently incomplete figure.

### Machine candidates

`doctor` detects the OS, architecture, CPU brand and core count, memory and, on
macOS Apple Silicon, Metal support; on Linux and Windows it reads an NVIDIA GPU
only when `nvidia-smi` answers within a short deadline. It installs nothing and
opens no connection. Detection and decision are separate: the decision is a pure
function of a JSON facts structure, so `doctor --facts` reproduces candidates
elsewhere. Values that cannot be detected stay `null` and can only lower an
engine's tier. A root that is unavailable or whose filesystem cannot host
engines is reported and reflected in the candidates; unknown capabilities lower
MinerU to `possible` instead of guessing.

Every candidate carries `implemented`: it is `true` for all six engines, which
have parse and install commands, and the human output marks any engine without
one `(not implemented yet)` instead of listing it silently. A tier only says
whether the machine fits an engine. MinerU is recommended when memory and free
space meet the conservative thresholds in `crates/reinforce-kit/src/doctor.rs`
(a planning estimate for the measured installation, not a vendor minimum);
Docling, Marker, PaddleOCR-VL and GLM-OCR carry their own measured memory, disk
and platform thresholds, and an engine whose facts are unknown is listed as
`possible` with the reason it could not be measured.

## Development

Requirements: a recent stable Rust toolchain, Node.js 24+ and pnpm 9+.

```sh
# WebApp: build it first, the server embeds web/dist
cd web
pnpm install
pnpm build
cd ..

# Rust workspace
cargo check --workspace
cargo test --workspace
cargo run -p reinforce-server -- serve --demo   # http://127.0.0.1:2486 with sample data
```

`web/dist` is not committed. Without it the server shows a placeholder page;
run `pnpm build` in `web/` and reload. Use `pnpm dev` in `web/` for frontend
work with hot reload.

### Mobile bindings

`crates/reinforce-ffi` exposes a synchronous UniFFI API over `reinforce-core`.
Bindings are generated in library mode from the built `cdylib`; generated files
are written to `bindings/` and are not committed:

```sh
./scripts/generate-bindings.sh            # defaults to bindings/
./scripts/generate-bindings.sh /tmp/reinforce-bindings
```

The script builds `reinforce-ffi --release`, generates Swift and Kotlin sources
with `uniffi-bindgen`, and type-checks the Swift source with `swiftc` when
available. On macOS the library is `target/release/libreinforce_ffi.dylib`;
on Linux it is `target/release/libreinforce_ffi.so`.

The bindings cover the whole offline study flow, not just single reads:

```swift
let database = try LocalDatabase.openWithBlobs(databasePath: db, blobsDir: media)
let summary = try database.importBundle(bundlePath: demoBundle)
let subjects = try database.subjects()
let notes = try database.notes(subject: "physics", limit: 50)
let outline = try database.noteOutline(noteId: noteId)
let examSets = try database.examSets(subject: "physics", limit: 50)
let questions = try database.questionCards(examSetId: examSetId, limit: 100)
let neighbors = try database.neighbors(endpoint: .card(id: cardId), depth: 1)
let path = try database.resourceBlobPath(resourceId: resourceId)
```

### Device sync

Native clients sync learning records with `reinforce serve` after answering
offline. Only attempts travel: `CardScheduling` is replayed from the attempt log
on every side, so the order of uploads never changes the result.

| Endpoint | Purpose |
| --- | --- |
| `POST /api/sync/attempts` | Upload a batch (`{"attempts": [...]}`). Idempotent by attempt id; the response reports `accepted`, `duplicates` and the account's current `cursor`. |
| `GET /api/sync/attempts?cursor=N&limit=M` | Pull the account's attempts after server cursor `N`, ordered by that cursor. `limit` is a soft bound: a page always carries every row that shares the last cursor, so a caller that advances to `next_cursor` never skips one. |
| `PUT /api/sync/user-card-meta` | Upload stars, personal tags and notes; last writer wins on `updated_at`. |
| `GET /api/sync/user-card-meta` | Read every personal row of the account. |
| `GET /api/sync/content?known=<sha256>` | Published content as a `bundle.jsonl` document plus the blobs to download; `known` short-circuits an unchanged snapshot. |

Sync uses the same session cookie as the WebApp (the implicit owner in single-user
mode). Agent tokens are rejected on these endpoints, and every call is scoped to
the authenticated account: no endpoint accepts someone else's `user_id`.

```swift
let remoteUserId = "01a21714-c98d-7931-a48a-6a1d5cd348bd"
try database.bindRemoteUser(localUserId: localUserId, remoteUserId: remoteUserId)

let pending = try database.pendingSync(localUserId: localUserId, limit: 200)
// POST pending.attempts to /api/sync/attempts, then acknowledge only on 2xx:
try database.confirmUpload(localUserId: localUserId, attemptIds: ids, metaStamps: stamps)

// Pull every page and merge it; applying the same page twice is a no-op.
let merged = try database.applyRemoteBatch(
  localUserId: localUserId,
  attempts: page.attempts,
  userCardMeta: page.userCardMeta,
  nextCursor: page.nextCursor
)

// Content: write bundle_jsonl and the downloaded assets, then import.
let summary = try database.importContentSnapshot(bundleJsonl: bundle, assetsDir: assets)
```

A device profile created offline keeps its local `user_id`; `bindRemoteUser`
only records which server account it belongs to. Uploads are stamped with the
server id and pulled attempts are stored under the local profile, so both
devices end up with the same attempt set and the same FSRS numbers. Retries are
safe: `confirmUpload` is what marks a batch as sent, and `applyRemoteBatch`
deduplicates by attempt id and advances the pull cursor in one transaction.

Send `submitted_payload` back exactly as the device produced it. The server
compares the stored payload with the uploaded one and answers `409` when they
differ, so re-encoding it on the way out (for example turning `0` into `0.0`)
would turn a harmless retry into a conflict.

Pulled attempts and personal rows are recorded as already uploaded, so a device
does not echo back what it just downloaded. Content snapshots never carry the
title of a `redact` resource, and a note's canvas layout only keeps the cards
the viewer actually received.

Content snapshots follow the same `export_policy` rules as exports: `allow`
resources travel with their bytes, `redact` blocks are replaced by a notice, and
`owner_only` media plus the blocks that only exist for it never leave the
server. Blobs are downloaded through `/api/resources/{id}/blob`, which enforces
the same policy.

`importBundle` accepts a `bundle.jsonl` file or a bundle directory and copies
the `assets/` files its resource operations reference into the blob directory
under their sha256. Blobs are content-addressed and never rewritten, so
re-importing the same bundle is safe and reports `blobsWritten == 0`.
`open(path)` keeps the blob directory in `blobs/` beside the database;
`openWithBlobs` points it at an app-group or sandbox location. `resource` and
`anchor` expose media metadata, `resourceBlobPath` returns the absolute local
file to render, and `userCardMeta`/`saveUserCardMeta` keep stars, personal tags
and notes. Library lists return published content only; `examSets` reports both
the total and published question counts of each set.

### Desktop app (GPUI)

`crates/reinforce-desktop` is a native macOS window that links `reinforce-core`
directly — no server, no FFI — and reads a local `reinforce.db` plus its `blobs`
directory. It renders notes and knowledge cards in a reading room, pre-renders
math and diagrams to SVG with the embedded Typst engine, and runs all five study
modes (daily due, full exam, topic drill, practical exam, weakness drill). Every
finished session is written to the append-only attempt log and refreshes FSRS
scheduling through the same core functions the CLI uses.

It is excluded from `scripts/verify.sh` and from the Linux CI job: GPUI needs
macOS, a GUI toolkit and a full Metal toolchain, and compiling it adds several
minutes. Check it on a Mac instead:

```sh
./scripts/check-desktop.sh
```

Building GPUI requires the Metal toolchain once per Xcode installation:

```sh
xcodebuild -downloadComponent MetalToolchain   # one-time, ~840 MB
```

Run it against the demo library (the import happens before the window opens):

```sh
CARGO_BUILD_JOBS=4 cargo run -p reinforce-desktop -- \
  --db /tmp/reinforce-desktop/reinforce.db \
  --import fixtures/demo \
  --practical-exam 2026-12-20
```

Useful flags: `--db`, `--blobs`, `--cache`, `--import`, `--practical-exam
YYYY-MM-DD`, `--start reading|card:<n>|exam|daily|topic|practical|weakness` and
`--select A,C` (preselect option keys, handy for screenshots). `--help` prints
the full list.

Keyboard: `j`/`k` move through notes, `1`–`5` start a study mode, `A`–`Z` toggle
answer options, `Enter` submits (and hands in a finished paper), `Backspace`
edits a typed answer, `Esc` returns. The header shows the practical exam
countdown; the footer shows the database path, the attempt count and the keys.

Pin-locate questions require free positioning on the image; the desktop build
records a blank submission for them and leaves the coordinate input to the
touch-first WebApp.

The workspace version in the root `Cargo.toml` is the single source of truth
for every crate, the WebApp package and all documentation.

### iOS and iPadOS app (`apps/ios`)

The native SwiftUI client in `apps/ios/` supports iPhone and iPad from a single
target and runs completely offline against `reinforce-core` via UniFFI and local
SQLite. It also supports optional server sync (`Server & Sync`) using session
cookies stored in iOS Keychain, automatic foreground / reconnect sync with
offline queuing, server-rendered PDF export (`standard`, `goodnotes`,
`worksheet`) via `/api/export` and the iOS share sheet, and `reinforce://card/<id>`
/ `reinforce://question/<id>` / `reinforce://note/<id>` deep links. The Xcode
project is generated with [XcodeGen](https://github.com/yonaskolb/XcodeGen)
from `apps/ios/project.yml` and is not committed to git.

Requirements: Xcode (with an iOS Simulator runtime installed), `xcodegen`, and
`rustup` with the `aarch64-apple-ios` and `aarch64-apple-ios-sim` targets.

```sh
# 1. Build debug iOS static libraries, Swift bindings, and ReinforceFFI.xcframework
CARGO_BUILD_JOBS=4 ./scripts/build-ios-ffi.sh

# 2. Generate apps/ios/Reinforce.xcodeproj
(cd apps/ios && xcodegen generate)

# 3. Build and run unit + UI tests on an iPhone or iPad simulator
xcodebuild test \
  -project apps/ios/Reinforce.xcodeproj \
  -scheme Reinforce \
  -derivedDataPath apps/ios/build/DerivedData \
  -destination 'platform=iOS Simulator,name=iPhone 18 Pro'
```

Open `apps/ios/Reinforce.xcodeproj` in Xcode to run interactively on an iPhone
or iPad simulator (or choose any available iPhone/iPad destination listed by
`xcrun simctl list devices available`). Pass `--release` to
`./scripts/build-ios-ffi.sh` when building optimized release libraries.

### MCP server

`reinforce` ships with a built-in Model Context Protocol (MCP) server over both
stdio (for local agents) and Streamable HTTP at `/mcp` (when running
`reinforce serve`).

Available tools (32):
- **Schema**: `schema_get` returns entity fields, block types, question types,
  read-only fields, hard rules and examples that the test suite runs through the
  same validator an agent batch hits.
- **Browse & read**: `subject_group_list`, `note_list`, `note_get`,
  `exam_set_list`, `exam_set_get`, `question_list`, `question_get`,
  `question_group_get`, `question_find_similar`, `resource_list`,
  `resource_read_page`, `resource_read_content`, `card_search`, `card_get`,
  `card_get_graph`
- **Diagnosis**: `study_weakness_report`, `study_history`, `study_due_list`,
  `content_audit`
- **Uploads**: `resource_upload_begin` (preferred: a one-time URL for a larger
  file), `resource_upload` (small base64 payloads)
- **Proposals**: `proposal_validate`, `proposal_submit_batch`, `proposal_list`,
  `proposal_get`, `proposal_revise`, `proposal_withdraw`, `entity_patch`
- **Review**: `proposal_publish`, `proposal_approve`, `proposal_reject`

`resource_upload_begin` mints a short-lived URL (`POST /api/resources/upload-tickets`)
bound to the calling token and account and limited to one file of the declared
size and MIME type. The plaintext secret only ever appears in the returned URL;
the server stores its hash. Redeeming the URL (`PUT
/api/resources/upload-tickets/<ticket>`) re-resolves the bearer token, so a
revoked, disabled or narrowed token fails immediately, and the row is consumed
atomically when the upload starts so a replayed URL cannot store a second file.

Local stdio client configuration:

```json
{
  "mcpServers": {
    "reinforce": {
      "command": "/usr/local/bin/reinforce",
      "args": ["mcp", "--db", "/path/to/reinforce.db", "--blobs", "/path/to/blobs", "--agent-name", "claude"]
    }
  }
}
```

Remote Streamable HTTP configuration (in `--auth invite` mode, create a named
agent token as the owner via `POST /api/auth/agent-tokens` and pass it as a
Bearer token; proposals record `submitted_by` as `agent:<name>`):

```json
{
  "mcpServers": {
    "reinforce": {
      "url": "https://reinforce.example.org/mcp",
      "headers": {
        "Authorization": "Bearer <agent-token>"
      }
    }
  }
}
```

### Agent token permissions and review policy

A token is a user-bound credential with an explicit capability set, never a
session: the holder's live account role and subject grants still cap every
request, and a disabled or demoted account loses access immediately.

| Capability | Grants |
| --- | --- |
| `read` | Reading library content over `/mcp` and the read-only HTTP endpoints. Always present. |
| `propose` | `proposal_validate`, `proposal_submit_batch`, `proposal_revise`, `proposal_withdraw`, `entity_patch` and `POST /api/proposals`. |
| `upload` | `resource_upload`, `resource_upload_begin`, `POST /api/resources/upload` and the one-time upload URL. A contributor can reference their own upload in the next proposal even before any card links to it. |
| `publish` | `proposal_publish` and skipping review on submit, when review is disabled and the holder is a reviewer on every affected subject. |
| `study` | `study_weakness_report`, `study_history`, `study_due_list` and the study report endpoints. Only the holder's own rows are returned, filtered by the token's subject scope. |
| `review` | `proposal_approve` and `proposal_reject` with the `updated_at` the caller last saw. Only an owner may grant it. |

```sh
# Default set for an interactive agent: read, propose, upload, study.
curl -X POST https://reinforce.example.org/api/auth/agent-tokens \
  -H "Cookie: reinforce_session=..." -H 'Content-Type: application/json' \
  -d '{"name": "claude", "permissions": ["read", "propose", "upload", "study"]}'

# Narrow or widen an existing token. Permissions, name and subject group only;
# the secret never changes and review stays owner-only.
curl -X PATCH https://reinforce.example.org/api/auth/agent-tokens/<id> \
  -H "Cookie: reinforce_session=..." -H 'Content-Type: application/json' \
  -d '{"permissions": ["read", "propose", "upload", "study", "publish"]}'
```

`GET /api/settings` reports `review_required` (default `true`) and only a
non-token owner may `PUT` it. With `review_required` off, a token that holds
`publish` and is a reviewer on every affected subject applies its batch
immediately; the response reports `published` and `applied`, the proposal is
stored as approved, and every card it writes stays `unchecked`. Any batch that
cannot be graded — an unscoped entity, an unresolvable edge endpoint, an
overwrite of an existing resource, or a subject outside the token's group cap —
stays pending. Turning review off never widens what a token may touch.

Own pending proposals can be revised (`proposal_revise`, which re-runs the whole
submit gate and records the current token) or withdrawn (`proposal_withdraw`,
stored as rejected with a withdrawal note). Both need `propose`, the
`updated_at` the caller last saw, and sight of the stored proposal, so a
subject-capped token cannot touch one outside its cap. A revision moves `updated_at`, so a
reviewer holding the previous timestamp gets a conflict instead of approving
stale content. `proposal_approve` and `proposal_reject` need the `review`
capability, a token distinct from the submitter and the current `updated_at`;
ineligible, foreign or stale proposals answer without any payload. Note that
`proposal_publish` only applies a proposal the caller submitted itself.

Image material must really exist. A batch submitted, validated or revised by an
agent may only reference image resources whose bytes were uploaded first, and an
image resource row added by an agent batch must already have a stored blob.
This covers `/mcp` and token calls to `POST /api/proposals`. Browser sessions
and offline bundle imports are unaffected.

Bearer tokens are accepted only on an explicit allowlist: `/mcp`,
`POST /api/proposals`, `POST /api/resources/upload`,
`POST /api/resources/upload-tickets`, `PUT /api/resources/upload-tickets/{ticket}`,
`GET /api/proposals`, `GET /api/proposals/{id}` and the read endpoints for
notes, cards, questions, exam sets, question groups, subject groups, search,
graph neighbours, resources and anchors. Every other endpoint stays cookie-only,
so a token can never change settings, manage tokens, approve proposals from a
browser session or reach the device sync API.

## Docker deployment

The repository ships a multi-stage [`Dockerfile`](Dockerfile) and [`docker-compose.yml`](docker-compose.yml) for both local self-hosting and remote VPS deployments. The runtime image builds and embeds the WebApp (`web/dist`), installs `reinforce` under `/usr/local/bin/`, runs as a non-root `reinforce` user with data stored in `/data`, and checks `GET /api/meta` for container health.

### Local quick start

```sh
mkdir -p data
docker compose up -d --build
```

By default `docker-compose.yml` binds `127.0.0.1:2486` with `REINFORCE_AUTH=single` and persists SQLite, blobs and fonts under `./data`. Set `REINFORCE_DEMO=true` to seed sample data on startup.

### Remote VPS deployment

1. Prepare a persistent data directory owned by UID/GID `10001` (matching the container's `reinforce` user):

   ```sh
   mkdir -p data/blobs data/fonts
   sudo chown -R 10001:10001 data
   ```

2. Start the container with `REINFORCE_AUTH=invite` so the server enforces login instead of single-user mode, and keep port `2486` bound to `127.0.0.1` behind a TLS-terminating reverse proxy (Caddy, Nginx or Traefik):

   ```sh
   REINFORCE_AUTH=invite docker compose up -d --build
   docker compose logs reinforce   # read the one-time owner setup token on first boot
   ```

3. Forward HTTPS traffic from your reverse proxy to `http://127.0.0.1:2486`. The server handles both `SIGINT` and `SIGTERM` gracefully, draining in-flight requests and closing SQLite cleanly on `docker compose down` or container restarts.

### Environment variables (`reinforce serve`)

All `reinforce serve` flags can be configured through environment variables (explicit CLI flags take precedence):

| Variable | CLI flag | Container default | Purpose |
| --- | --- | --- | --- |
| `REINFORCE_HOST` | `--host` | `0.0.0.0` | Bind address (`127.0.0.1` outside Docker) |
| `REINFORCE_PORT` | `--port` | `2486` | Listen port |
| `REINFORCE_DB` | `--db` | `/data/reinforce.db` | SQLite database path |
| `REINFORCE_BLOBS` | `--blobs` | `/data/blobs` | Content-addressed media directory |
| `REINFORCE_FONTS` | `--fonts` | `/data/fonts` | Custom fonts directory for Typst PDF export |
| `REINFORCE_AUTH` | `--auth` | `single` | `single` (local) or `invite` (VPS / multi-user) |
| `REINFORCE_DEMO` | `--demo` | `false` | Set to `true` to seed the demo library on startup |

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
