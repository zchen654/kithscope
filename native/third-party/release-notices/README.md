# Source-bound release notices

`native/scripts/collect-release-notices.py` reads the pinned, offline production
`kithscope-app` normal/build Cargo tree for `aarch64-apple-darwin`. That tree selects
packages; workspace-wide Cargo metadata can activate extra dev/other-root features
and is used only for selected package facts. A normal/build-edge traversal checks
reachability without using that overinclusive metadata closure as membership.
Build-time crates are included explicitly; this is not a claim every source file
is linked into the executable. Optional checksum-reviewed Helm remains external.

The collector verifies registry archives against Cargo.lock and compares collected
license/notice and manifest/VCS bytes against those archives. It preserves all
existing license, copyright and notice documents, including nested vendored
notices and NSH font notices. Texts are deduplicated by SHA256, while every source
association remains in the canonical inventory. Conservative source collection
can include inactive vendored material. NSH's shared Apache text and prepared-tree
provenance, checksum-bound QuickJS engine copyright, and checked-in Lucide/Feather
license/SVG hashes are explicit. No undeclared Lucide version or QuickJS submodule
revision is inferred.

`SUPPLEMENTS.json` records exact published crate VCS commits, workspace paths,
source URLs and notice SHA256 values for source archives that omit standalone
license files. `texts/` contains the original bytes fetched from those immutable
upstream revisions. Packaging performs **no network fetch**. Unknown external
license metadata, changed archives/notices, ambiguous sources, unresolved notice
texts and unsafe paths fail or remain explicitly reported; the packager refuses
unresolved notice texts.

Two upstream omissions use factual, reviewed fallbacks:

- `hexf-parse 0.2.1` declares CC0-1.0. Its recorded upstream commit contains no
  standalone license file. CC0 is declared in the checksum-bound Cargo manifest
  and metadata, not the README. The original README and Creative Commons'
  official CC0 1.0 legal text are included with their hashes.
- `mac 0.1.1` has no published VCS record and its upstream tag has no standalone
  license file. Official tag `0.1.1` resolves to the recorded immutable commit;
  all twelve published source/manifest/README files match that commit exactly.
  The original README's author and MIT/Apache declaration and Apache's official
  version2.0 text are included. Byte equality establishes source correspondence,
  not the publisher's historical build process. No copyright was invented.

The three private first-party Kithscope crates inherit the workspace’s Apache-2.0 declaration. The inventory records the resolved license for each crate. Original declared
license expressions are preserved, including historical slash expressions. This
is a factual development-package inventory, **not legal-compliance certification**
or a newly granted license. The packager binds the collector and supplement files
in source inputs, re-collects after compilation to reject drift, bundles notices
under `Contents/Resources/ThirdParty`, and records canonical inventory/input hashes
in build inputs and package manifest. Every bundle file is then covered by the
existing package/signature/ZIP audit.

Offline reproduction (fresh output directory, no build or package):

```
python3 native/scripts/collect-release-notices.py --output-dir /tmp/kithscope-notices-unique
python3 -W error::ResourceWarning native/scripts/test_collect_release_notices.py
python3 -O -W error::ResourceWarning native/scripts/test_collect_release_notices.py
```
