# macOS release notarization · 2026-12-01

The tag workflow imports the release team's Developer ID identity and App Store
Connect Team API key into a temporary keychain. The app is signed with Hardened
Runtime and a secure timestamp. Its notarized, stapled bundle goes into both the
DMG and whole-app update. The DMG has its own signature and ticket. The release
audit checks the configured team and the ticket after extracting the update.

- Workflow lint, Python syntax checks and the missing-credentials check passed.
  Mocked notary responses verified app and DMG submission order and refusal
  before stapling when Apple rejects a submission. A disposable notary profile
  was stored and deleted in a local temporary keychain.
- The Apple silicon development bundle from `01d22ce` passed its source and
  package audit. The DMG verified, mounted, reached the synthetic first snapshot
  and unmounted. A Hardened Runtime copy with the sole QuickJS JIT entitlement
  also reached the first snapshot. The release signature check rejected its
  ad-hoc signature.
- Real Developer ID signing, Apple notarization, installed Gatekeeper checks and
  a Developer ID-signed update remain unverified. The remote `v0.1.2` tag still
  points to `765dcd0` and the release stays paused.
