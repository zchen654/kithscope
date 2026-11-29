# ADR 0002: Native presentation and appearance

Date: 3 November 2026

Status: implemented across the product; tokens and themes are specified in the [UI design guide](../contributing/UI_DESIGN.md).

The native UI reuses the tested Rust
workers, query generations, UID selection and bounded log storage. No second
renderer is introduced.

Normal launch opens saved connections ([ADR 0005](0005-daily-use-connections-and-edits.md)).
Sample data appears only under explicit developer fixture variables
(`KITHSCOPE_DEVELOPER_FIXTURES`, `KITHSCOPE_FIXTURE_*`). Measurement harnesses declare
their row count. Sample data never reads kubeconfig or contacts a cluster.

## Appearance

Use semantic adaptive colour tokens and a versioned appearance preference:

- appearance: System, Light or Dark;
- a theme from a fixed set, chosen separately for light and dark;
- optional custom accent, background and foreground colours per mode;
- Reduce Motion and Reduce Transparency.

The effective appearance applies to native controls, menus and custom elements
together. Themes change navigation, selection and action colours. Health meanings
keep their own colours and text labels.

The preference file keeps unrelated valid fields. Reads are capped; writes are
atomic with owner-only permissions. Malformed or future documents stay intact,
with a local warning. Tests use temporary paths and never change machine preferences.

Appearance controls live in Settings, opened from the sidebar or Cmd+,. Moving
the controls does not add a second theme engine. Settings preserves the
investigation behind it.

## Resource pages

Update, 18 November 2026: Expand, Collapse and Back are retired. A resource
opens in its own work tab through Open in tab; the list keeps its scope and
selection. The original decision follows.

A list-first quick inspector combines with a full resource page:

- Expand covers the workspace and makes the preserved list inert.
- Collapse returns to the inspector; Back returns to the same list.
- Full-only tabs normalize to Overview on collapse.
- Escape follows surface precedence instead of competing handlers.

Logs, shells and forwards capture an immutable cluster, namespace and Pod UID,
and never follow navigation.

## Acceptance

Acceptance uses real AppKit captures and interactions in both appearances,
component and worker regressions, strict linting and release packaging.
Screenshots establish visual observations only. They do not establish
presented-frame latency, IME or VoiceOver.
