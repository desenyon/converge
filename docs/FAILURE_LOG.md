# Development evidence

The first offline dependency resolution rejected a withdrawn pin-project-lite release. Fresh resolution selected 0.2.19. The initial binary failed all six workflow tests. The next two tests also failed before implementation. The first build exposed SQLite integer binding errors, corrected with signed integers at the adapter boundary.

Three added tests failed on recipe ordering, scope and structured CLI errors. Two further tests reproduced missing drift paths and missing failure categories. The workspace fixture identified duplicate Cargo steps and incorrect lock ownership. Each received a targeted fix. The first lint pass flagged a protocol fallback pattern and nested YAML detection. Both were corrected.

The example smoke test was first launched while the release build was still linking. It passed after the binary was available. See CURRENT_STATE for final results.

The package audit found an advisory affecting the bundled SQLite dependency. Updating rusqlite to 0.41.1 selected libsqlite3-sys 0.39.1 and the subsequent audit passed. The rewritten CLI originally had no license. Cargo Deny now recognizes MITNC-1.0 through a file hash and a crate-specific exception.

The first k3d image import reported success despite an internal missing digest. Explicit platform selection and a direct import into the disposable node fixed the missing image. A dynamic API port of zero was written literally to kubeconfig, so the test wrapper now selects an available loopback port first.

The first paired archive comparison detected AppleDouble metadata files in the Linux staging tree. The clean staging pass excludes those files and checks both source fingerprints before handoff.
