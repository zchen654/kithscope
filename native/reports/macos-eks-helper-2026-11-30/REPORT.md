# macOS EKS credential helper · 2026-11-30

The verified launch copy now finds the official macOS AWS CLI's adjacent runtime files, including in custom install directories. Approval still binds to the SHA-256 of the launcher. Connect rereads the selected kubeconfig and can use existing AWS credentials without opening the sign-in sheet.

- Reproduced the reported PyInstaller loader error with the signed AWS CLI 2.42.6 macOS package. The regression test failed before the fix and passed after it. The real CLI returned an EKS `ExecCredential` through Kithscope's approved launch path with an isolated profile and synthetic credentials.
- In the development checkout, workspace tests passed (982 passed, 55 opt-in tests skipped), including the headless connection and sign-in component tests and the approved-launcher replacement test.
- In the same checkout, strict workspace Clippy and formatting for the changed files passed. Workspace rustfmt reported existing differences in `ui_tests.rs`, `workload_logs_tests.rs` and `dynamic.rs`.
- The Apple silicon app and ZIP built in the development checkout. The package audit verified the ad-hoc signature, committed inputs, production dependencies and ZIP payload.
- On the public PR branch, all 39 authentication tests and the verified-launcher replacement test passed.
- Live EKS authentication and the native sign-in sheet remain unverified.
