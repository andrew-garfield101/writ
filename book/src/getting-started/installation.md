# Installation

Writ can be installed through several package managers. Choose whichever fits your toolchain.

## Python (PyPI)

The fastest way to get started. The package holds both the CLI and the Python SDK.

```bash
pipx install writ-vcs
```

`pipx` installs writ as a tool in its own environment and puts the `writ` command on your PATH. A stock Ubuntu 24.04 has no `pip` at all and refuses `pip install` outside a virtual environment (PEP 668); `sudo apt install pipx`, then `pipx ensurepath` and a new shell, gets past both. On a Mac, `brew install pipx`.

For the Python SDK, or inside a virtual environment, use pip:

```bash
python3 -m venv .venv && . .venv/bin/activate
pip install writ-vcs
```

Either way the `writ` command is available in your terminal; with the pip install, `import writ` works in that environment too.

## Rust (Cargo)

Build the CLI from source. Requires the Rust toolchain.

```bash
cargo install --path crates/writ-cli
```

Writ is not published to crates.io, so run this from a clone of the repository. The crates named `writ` and `writ-cli` on crates.io are other projects: `cargo install writ` does not install this tool.

## Homebrew (macOS and Linux)

Installs the CLI from the writ tap, with prebuilt binaries for Apple silicon and Intel Macs and for Linux on x86_64 and ARM64.

```bash
brew install andrew-garfield101/writ/writ
```

Upgrade with `brew upgrade writ`. The tap is updated by the release pipeline after each version is published. Homebrew installs the CLI only; for `import writ` in Python, install from PyPI as well.

## From Source

Clone the repository and build:

```bash
git clone https://github.com/andrew-garfield101/writ.git
cd writ
cargo build --release
```

The binary will be at `target/release/writ`. Add it to your PATH or copy it somewhere convenient.

For the Python bindings:

```bash
cd crates/writ-py
python3 -m venv .venv && source .venv/bin/activate
pip install maturin
maturin develop
```

## Verify Installation

```bash
writ --version
# prints the installed version, for example: writ 0.4.5

writ --help
# Shows all available commands
```

## Removing Writ

Writ has two layers: **per project** setup and the **system install**. Remove either or both depending on what you need.

### Remove writ from a project

```bash
writ uninit --force
```

This removes `.writ/`, framework hooks (CLAUDE.md markers, slash commands, settings.json permissions), and the `.gitignore` entry. Your source code, git history, and other config are never touched.

Use `--keep-writignore` if you want to preserve your `.writignore` file.

### Remove writ from your system

Depends on how you installed it:

```bash
# PyPI
pip uninstall writ-vcs -y

# Cargo
cargo uninstall writ

# Homebrew
brew uninstall writ

# From source — remove the binary you added to PATH
rm /path/to/writ
```

After uninstalling, optionally remove global config:

```bash
rm -rf ~/.writ/
```

This is a small config directory. Removing it is safe and has no effect on your projects or git history.

## Next Steps

Head to the [Quickstart](quickstart.md) to set up writ in a project and create your first seal.
