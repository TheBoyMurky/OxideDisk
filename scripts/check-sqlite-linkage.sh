#!/usr/bin/env bash
set -euo pipefail

# Keep the RustSec exception scoped to builds that use the distribution library.
features=$(cargo tree --locked --all-features --target all -e features -i libsqlite3-sys)
if [[ "$features" =~ feature\ \"(bundled|bundled-[^\"]+)\" ]]; then
    echo "A bundled SQLite build invalidates the workspace's advisory exception." >&2
    exit 1
fi
