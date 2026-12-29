---
status: complete
---
# Summary

Removed the email-activation notice from the shared confirmation template and removed its unused translations and view fields. Email sending is unchanged. Updated confirmation-page tests across four locales and existing booking tests.

Verification on a dev machine: `cargo test --locked --test i18n_public --test walking_skeleton --test self_service` passed (18 + 12 + 18 tests); `cargo fmt --check` passed. The first compilation failed for lack of disk space; rerun used a task-owned tmpfs target. Changes are uncommitted and not deployed.
