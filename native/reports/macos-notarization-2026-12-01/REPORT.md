# macOS release notarization · 2026-12-01

The tag workflow imports the release team's Developer ID identity into a
temporary signing keychain. It passes the App Store Connect Team API key to
`notarytool` from a private temporary file. The app is signed with Hardened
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
- The first live build exposed a signing-keychain lookup failure. Registering
  the temporary keychain in the user search list let the signing probe pass.
  The workflow now registers it and removes it during cleanup.
- Apple accepted one DMG submission from the local `2798fea` build signed by
  Neutron's Developer ID Application identity. The mounted app passed its
  smoke check. The final audit verified both staples, on the DMG and on the
  app extracted from the NSH-signed updater archive. The candidate used a
  disposable updater key.
- Two hosted macOS 15 runs at `e4b5752` failed with exit 133 from
  `notarytool store-credentials`. The direct API key removes that step.
  Simulated responses verified both auth paths, one submission, both staples
  and rejection handling. The runner then built and signed the DMG but
  `notarytool submit` returned no result. The release workflow selects
  Xcode 27.2, which passed a live direct-key authentication check locally,
  and checks authentication before compiling. Production packages and
  an in-place update remain unverified.
