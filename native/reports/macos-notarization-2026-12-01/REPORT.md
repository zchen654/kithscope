# macOS release notarization · 2026-12-01

The tag workflow imports the release team's Developer ID identity and App Store
Connect Team API key into a temporary keychain. The app is signed with Hardened
Runtime and a secure timestamp. The workflow signs and submits the DMG once.
Apple issues tickets for the DMG and its enclosed app. The workflow staples the
DMG and the identical app used for the whole-app update. The release audit
checks the team and ticket on the final DMG and the app extracted from the
updater archive.

- Workflow lint and Python syntax checks passed. Mocked notary responses
  verified a single DMG submission, both staples and both validations, and
  refusal to staple after rejection. The updater audit called the release
  validator on the extracted app and rejected a simulated missing ticket.
- The Apple silicon fixture from `a8d3211` passed the source, bundle and
  NSH-signed updater archive audit. Its DMG verified, mounted, ran the fixture
  smoke check and unmounted. The preceding development build verified the
  temporary keychain and reached the first snapshot under Hardened Runtime
  with the sole QuickJS JIT entitlement.
- Real Developer ID signing, Apple notarization, installed Gatekeeper checks and
  a Developer ID-signed update remain unverified. The remote `v0.1.2` tag still
  points to `765dcd0` and the release stays paused.
