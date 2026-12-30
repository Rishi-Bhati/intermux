# Contributing to InterMux

Thanks for helping out. This guide covers the development setup, the tests and the code rules.

## Development Setup

The Python CLI and bridge use Python 3.9+ and the standard library. You need the system tools listed in the README (`iproute2`, `iptables`, `nftables`, `procps`, `util-linux`, `polkit`) to try things end to end.

```bash
git clone https://github.com/Rishi-Bhati/intermux.git
cd intermux

python3 -m venv .venv
source .venv/bin/activate

# Optional: install the package in editable mode to get the `intermux` command
pip install -e .
```

Run from source at any time with `python3 -m intermux`.

To build the Rune GUI, install Rust 1.100.0 and the desktop libraries listed in [From source](README.md#from-source). The UI has its own Cargo lockfile and target directory. The daemon and tray commands still run against `rust/Cargo.toml`.

```bash
cargo +1.100.0 build --locked --manifest-path rust/intermux-ui/Cargo.toml
cargo +1.100.0 test --locked --manifest-path rust/intermux-ui/Cargo.toml
INTERMUX_GUI=rune python3 -m intermux
```

## Running the Tests

Unit tests use only temporary directories and pure functions. They do not change system state and do not need root:

```bash
python3 -m compileall -q intermux tests
python3 -m unittest discover -s tests -t . -v
```

### Integration Test (Optional)

The namespace integration test creates a dummy interface, network namespaces and routing rules on the machine it runs on. Run it only in a virtual machine or another disposable system:

```bash
sudo -E env INTERMUX_INTEGRATION=1 python3 -m unittest tests.test_netns_integration -v
```

It is skipped unless `INTERMUX_INTEGRATION=1` is set and the process runs as root. Its teardown removes everything it created.

## Code Rules

- **Python 3.9+.** Start each module with `from __future__ import annotations`.
- **Standard library only.** Do not add third-party imports to the runtime package.
- **Absolute imports** only, for example `from intermux.system.commands import run`.
- **No `shell=True`, no `os.system`.** Every command is a list of strings.
- **No `print()` in library code.** Only `cli.py` and the `ui/` package print. Other modules log with `logging.getLogger("intermux.<module>")`.
- **Raise InterMux errors.** Use the exception types in `intermux/errors.py`. Never raise a bare `Exception`.
- **Keep the privileged side small.** Anything that runs as root belongs in the helper and must be validated in `intermux/helper/protocol.py`.
- **Docstrings** are one or two lines per public function. Add comments only where the reason is not obvious.
- **Plain text in code.** No emojis in source, log messages or command output.

## The Update File

`update.json` on `main` tells installed copies which versions are published. Every copy reads it, so change it only when the release and its files are online. The tests check that it is valid.

```json
{
  "schema": 1,
  "channels": {
    "stable": {
      "version": "3.0.0",
      "date": "2027-01-15",
      "notes_url": "https://github.com/Rishi-Bhati/intermux/releases/tag/linux-v3.0.0",
      "summary": "One plain sentence about what is new.",
      "platforms": {
        "linux": { "asset": "intermux-linux-x86_64.tar.gz", "sha256": "…" },
        "windows": { "asset": "InterMux.exe", "sha256": "…" },
        "android": { "asset": "intermux-android-3.0.0+a5-release.apk", "sha256": "…", "build": 5, "min_sdk": 29 }
      }
    },
    "beta": { }
  }
}
```

- `schema` is 1. Copies ignore a file with another number, so raise it only when old copies must stop reading the file.
- `channels` has `stable`, `beta` or both, each in the form shown for `stable`. A pre-release version is not allowed in `stable`. Copies that include betas read both and take the newest.
- `version` is spelled like `3.0.0` or `3.1.0-beta.2`.
- `notes_url` is a page under this repository's `/releases`, or on `intermux.me`. Any other link makes the whole file invalid.
- `summary` is plain text of at most 200 characters. It is optional.
- `platforms` lists where this version can be downloaded. A platform that is not listed hears nothing. `build` is Android's build number, for a new build of the same version. `min_sdk` is the lowest Android API level it runs on.
- `date`, `asset` and `sha256` are for people. InterMux does not read them.

One wrong field makes copies ignore the whole file, and they keep the last good one. The limit is 32 KB. The rules are the same in `intermux/updates.py`, `rust/intermux-ui/src/updates.rs` and the Android app (`update/Rules.kt`). All three test against `tests/data/update-vectors.json`: change a rule there first.

## Making a Change

1. Open an issue first for larger changes, so the approach can be discussed.
2. Create a branch from `main`.
3. Keep commits focused. Use short prefixes such as `feat:`, `fix:`, `docs:` or `chore:`.
4. Add or update tests for the behavior you change.
5. Make sure `compileall` and the unit tests pass before opening a pull request.
6. Describe what changed and how you tested it. For changes that touch networking, say which distribution and session type you used.

The Windows engine is in `windows/engine` (Go); its window and tray are in `rust/intermux-ui`. See [windows/README.md](windows/README.md). The Android app is in `android/` and uses the same Go engine. See [android/README.md](android/README.md).

## Reporting Security Issues

Do not open a public issue for security problems. Follow [SECURITY.md](SECURITY.md).
