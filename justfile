# magistr — development recipes

# All required project checks
checks: check test lint structure
    ./scripts/lint-duplication.sh
    ./scripts/machete-check.sh
    ./scripts/screenshot-check.sh
    ./scripts/release-latency-check.sh
    ./scripts/nextest-config-check.sh
    ./scripts/legacy-gui-ratchet.sh

# Compile check all targets
check:
    cargo check --workspace --all-targets

# Run tests
test:
    cargo nextest run --workspace

# Run clippy with warnings as errors
lint:
    cargo clippy --workspace --all-targets -- -D warnings

# Format code
fmt:
    cargo fmt

# Run structure lint
structure:
    ./scripts/lint-structure.sh

# Run magistr CLI
run *args:
    cargo run -- {{args}}

# Open a project in the native desktop
[positional-arguments]
desktop *args:
    node scripts/desktop.mjs open "$@"

# Create a native app package for this computer
desktop-package:
    node scripts/desktop.mjs package

install_cli := "cargo install --locked --force --path crates/magistr-cli --bin magistr"

# Install the release CLI into Cargo's configured bin directory
[unix]
install:
    {{install_cli}}

# Install the release CLI into Cargo's configured bin directory
[windows]
[extension('.cmd')]
[script('cmd.exe', '/D', '/C')]
install:
    @powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -File scripts/install-cli-windows.ps1 {{install_cli}}

# Website

# Start website dev server
www-dev:
    cd apps/website && npm run dev

# Build website
www-build:
    cd apps/website && npm run build

# Preview production build
www-preview:
    cd apps/website && npm run build && npm run preview

# Run website tests
www-test:
    cd apps/website && npm run test
