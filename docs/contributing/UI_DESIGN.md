# Native workspace design contract

This guide describes the appearance and interaction of Kithscope on macOS. See the
[current screenshots](../media/) and the [backend coverage table](../../native/frontend-coverage.json).

## App icon

**Glass Beacon**: an emerald lighthouse with an ivory stripe sends one warm beam
across a frosted glass tile. The approved artwork and its macOS, Windows and Linux
exports are in `native/assets/app-icon/`; the macOS package bundles `Kithscope.icns`.

## Principles

- **Task.** Find a failing Pod or Deployment, inspect its conditions, Events and
  ownership, open a full resource page, edit and apply YAML safely, read current
  or previous logs, open a shell and forward a port.
- **Ownership.** Rust owns accepted target identity, workers, I/O and retained
  data. TSX owns workspace composition. A read model mirrors its owner's state and
  never becomes a second writer.
- **Captured targets.** Browsing context and session context are separate. Tabs,
  drafts, logs, shells and forwards keep their original connection, namespace,
  kind, name and UID. Browsing changes never retarget them. A replacement UID
  never inherits an old tab, draft or session.
- **Agreement.** A rejected navigation command leaves tab selection and the
  visible surface in agreement.
- **Explicit network.** Choosing a context, discovery, editing and opening or
  closing Settings never connect. Opening details never runs a shell. No action
  runs as part of a live-cluster UI audit.
- **Real controls only.** No decorative fixture routes, cards, charts or
  unsupported operation controls. Missing capabilities are not menu items.
- **Stable values.** Background refreshes never blank or flicker known values.
  An open inspector is built per resource (UID): row updates (metrics, watch
  events) change its live header in place and never rebuild its content, so
  scroll, find text, shown values and selection stay. A refresh of the same
  resource, including its Refresh button, keeps every section's values until
  that section's new read lands (revealed Secret values hide again). Every
  inspector follows its row: when the watched object's resourceVersion changes
  (a metrics sample never changes it), its content is read again the same way,
  at most every 5 seconds per resource with one trailing read. The Pods and
  Deployments inspector waits for a read in flight to land; a generic one does
  not follow while an edit is open, and its revealed values hide again. A re-read that
  fails keeps the values under its reason in warning ink.

## Window and chrome

**Layers.**
- The window shows the system's behind-window sidebar material.
- The sidebar floats on it as a glass panel with 12pt corners, inset 6pt. It uses
  Liquid Glass on macOS 26 and later, and a blur over the translucent `glass` role
  earlier. Light glass is an 88% fill, so the sidebar stays light over any
  wallpaper. The window buttons sit inside it, 14pt from its edge (window
  offset 20pt, 15pt), clear of its corner.
- The sidebar's resize handle runs along its straight edge (12pt clear of each
  corner) and shows a 2pt accent line only while hovered, dragged or moved by
  keyboard. Group kinds are indented with no guide line.
- Content sits on one inset panel: 12pt radius, hairline, soft shadow, inset 6pt.
- Inspectors (14pt radius) and the utility pane (12pt) are raised cards above it.
  Menus and popovers keep their own surface.
- Glass is for navigation chrome only, never under tables, YAML, logs or
  terminals.
- The list header is opaque, on the table's own background with one hairline
  under it: no separate band against the scope header above. NSH's DataTable has
  no top content inset, so rows cannot scroll beneath a glass header.
- Scope bars (namespace and search) and Settings groups are raised with a
  hairline and a soft shadow, like the window's other cards.
- The system's Reduce Transparency makes materials and glass opaque. The app's
  Reduce transparency preference draws the sidebar, tab bar and menus solid and
  replaces the window material with the sidebar colour.

**Title lane.** The 44pt native title-bar lane is reserved geometry. Over the
sidebar it holds only the window buttons (30pt, draggable); in full screen,
where the system hides them, it shrinks to 2pt. Work tabs share the lane above
the content panel.

**Cluster library.**
- On a normal launch the sidebar shows the app mark, All clusters, Favorites,
  Recent and providers present in the library. Counts follow local changes.
  Settings and Help stay at the foot. Return to workspace appears while
  a connection or retained work is available.
- Put Import kubeconfig and Connect to cloud side by side. Each is a direct
  40pt action. In the empty state, move the pair to the center under a small
  cluster mark. Omit that illustration once a cluster exists.
- Search (⌘K or ⌘F) matches names, providers, accounts, regions, contexts, sources
  and identities. Recent, Name and Provider sort the matches. With no query
  the All clusters list pins favorites above the other rows. Recent holds the
  last five successful connections. A star toggles the favorite in place.
- Selection changes only the detail pane. ↑ and ↓ move the selection while
  searching. Return or Connect starts a connection. The action reads Switch
  cluster while another is active. A live selection offers the return path.
  Below 745pt of content, show list and details in turn with a back arrow.
- Detail shows the cluster, API, authentication and initial namespace. A file
  shows Kubeconfig user, credential type, file and available certificate or
  plugin details. Truncate long paths to the last components, with the full
  path in a tooltip. A command shows its CLI profile, context or configuration.
  A browser account is labelled Last signed in as when inactive. Kubernetes
  user is independent and requires an accepted identity response.
- Import (⌘O) and file drop lead to a context preview. Mark existing contexts,
  let people deselect new ones and apply the selection together. Reading a
  file does not execute its plugins or connect.
- Connect to cloud offers All, No CLI and Existing CLI. A filtered choice
  opens the specific method directly. Show the exact command and the program
  path before execution. Separate cluster discovery from credential approval.
  Keep Remember opt-in and warn about first-use TKE certificate issuance.
  Browser sign-in opens the system browser after the provider review.

**Connected switcher.**
- A 50pt card under the title lane shows a provider tile or cluster glyph,
  name, state dot, location where available and an up-down chevron. Success
  means Live, warning means Limited access, danger means connection failed.
- The searchable popup starts 4pt below the card and is at least 378pt wide.
  Group the current connection first, then up to three recent connections,
  then the rest by source. A check identifies the current cluster. Other rows
  show a star for favorites and the last connection time when available.
  Include the file or context when other fields are ambiguous. Keep All
  clusters, Manage connections and Disconnect fixed below a scrollable list.
  Opening the popup refreshes remembered files.
- Cluster state reflects accepted connection evidence, independent of list
  loading. A healthy epoch stays Live through namespace and type loading. Known
  authentication or transport failures stay visible until new evidence arrives.
  Connection progress or failure never adds a row or moves navigation.

**Sidebar.**
- Width starts at 224pt. Pointer or keyboard resizing keeps it between 200 and
  440pt, and a completed resize is remembered. It is bounded to leave 640pt of
  content where the window allows.
- Order: Overview, resource groups, All resource types, Helm releases. The
  footer holds Forwards (only once forwards exist) and Settings. A verified
  update offer adds one 28pt circular button immediately after Settings and
  before Open Terminal, available for file-backed connections. The button stays in
  place during download and restart. There are no session entries.
- The available update shows a download arrow on pale accent with the tooltip
  “Version {version} is available”. Activate it to download. The same button
  draws a circular progress ring from received bytes and shows “Downloading ·
  {percent}%” once the total is known. A verified download changes it to a
  restart arrow on solid accent and shows “Restart to update”. Activate it to
  install and restart. Hover and keyboard focus show the tooltip. The button
  is absent while checking and when the app is current. Download and install
  failures show a dismissible notice with access to the release DMG.
- Top-level rows (Overview, the groups, All resource types, Settings) are medium
  weight; nested items are regular. An open group's name is semibold, with a
  hairline under its icon that ties its kinds to it. The selected destination is
  semibold on the selection tint.
- A first connection opens Cluster so Nodes and the other cluster-wide
  destinations are visible. Keep manual group choices. All resource types
  filters by All, Cluster-wide or Namespaced. Search and scope apply before
  paging and leave the sidebar groups and their paging independent.
- Standard resource destinations are visible before API discovery. Discovery
  verifies their served API descriptors and capabilities; unsupported or
  unverified entries stay disabled with a reason.
- Preferred versions share one destination. Duplicate kind names carry their API
  version or group.
- Built-in navigation is independent of catalogue pagination. Custom types
  populate dynamically without displacing it. Empty custom-resource guidance
  states the connection or discovery state once.
- The catalogue belongs to the accepted connection epoch, not the current list
  generation. Switching kind or namespace keeps sidebar rows, identifiers and
  expanded groups. Refresh types runs discovery explicitly.

**Sidebar counts.**
- Pods, Deployments and every generic kind show the list's unfiltered size in
  the namespace scope. Search, status filter and Needs attention are ignored.
- Pods and Deployments are both live. Every other sidebar kind (and up to 64
  custom kinds) is counted in the background after connecting and after a
  scope change, one `limit=1` request at a time on the connection's background
  lane, then again every minute. A kind that can't be counted (denied, or a
  server without remaining-item counts) shows no count until visited.
- Pods adds a badge with the Needs attention count, so the two always agree.
- Every count draws the same way: the newer of the live list, the last visit
  and the background count, replaced in place when a newer one arrives. No
  count is dimmed or marked by age.
- The list header's count badge follows the same rule: while a kind's first
  list loads it shows that kind's background count (when counted in the same
  scope), otherwise no badge. It never reads "Loading".
- Counts are kept per connection (and per namespace scope for generic kinds) and
  never shown before a list or count has loaded.

**Work tabs.**
- Tabs are 28pt pills inside one 32pt glass capsule (2pt padding), centred in
  the 44pt lane with 6pt above and below. The selected tab sits on one pill: a
  fill (`raised`; the window colour on the solid strip of Reduce transparency)
  and a hairline, with no shadow.
- That pill is the strip's native indicator: on a switch it travels to the new
  tab, x and width together, and rests there; nothing else appears or fades.
  It clips, so its hairline is the layer's own border and follows the frame. A
  stroke or shadow is a sublayer that keeps its old shape mid-travel (square
  boxes), and a clipping layer drops its own shadow. It lands at once on first
  show, on return from a page and when the strip lays out again (a tab opens or
  closes, the window resizes). Under Reduce motion nothing travels and the
  selected tab draws the same pill.
- Every title has the same weight (12pt medium; muted when not selected), so
  selection never changes a tab's width.
- Middle-click anywhere on a tab to close it through the same action as ×.
  Closing a background tab preserves selection. Draft and live shell safeguards
  still apply. Other auxiliary buttons do not close tabs.
- The close button shows on the selected, hovered or keyboard-focused tab, as
  in Chrome. Titles are left-aligned 12pt from the pill's edge (there is no
  favicon lane); the close button fades in over the 24pt trailing padding, so
  tabs never change width or shift under the pointer.
- The strip has no scrollbar. Overflowing tabs scroll inside the capsule beside
  an overflow button that lists every open tab, the one on screen checked; the
  edges fade, and a newly selected tab scrolls into view without undoing the
  user's own scrolling.
- Each log source (a Pod's container, or a workload's Pods) has a Logs tab of
  its own, named for it ("Logs · checkout-api-…"; its tooltip adds the kind,
  context and namespace). Every tab keeps its session running on its original
  connection and target; selecting one shows its buffer, follow state and
  search as they were left. Opening an open source again selects its tab;
  choosing its other instance restarts it there. At most four sessions run:
  opening a fifth ends the one shown least recently, with its tab. Closing a
  tab ends its session only.
- Every list kind has a tab of its own (Pods, Deployments and each generic
  kind; Resource types is one more). Opening a kind that has a tab selects it;
  returning keeps its query and its position in the current namespace scope.
  A scope change resets the list position. A new connection closes the generic
  kinds' tabs, whose kinds belong to the old one.
- Tabs stay in the order they opened; a new one joins at the end. Closing the
  selected tab selects its right-hand neighbour, or the left one when it was
  last: the neighbour shows first, then the tab closes.
- The strip is one tab list: Tab enters it at the selected tab, ← and → select
  the neighbours. Focus rings show for keyboard focus only.
- An edited draft shows a dot in its tab. Drafts are tabs like the others for
  the keyboard, the overflow menu and closing the final tab, and show even with
  no other tab open. Choosing the list or a resource page while a resource
  draft shows keeps the draft in its tab.
- A tab reads as selected only while its surface is on screen: none under
  Settings, Forwards or Helm, and never two at once.

**Surfaces.**
- Overview is the base surface and has no tab. Launch shows Overview with an
  empty tab strip.
- Every other browsing or work surface names itself in a selected tab: every
  list kind (Pods, Deployments and each generic kind) and "Resource types",
  resource pages, Logs, shell sessions and drafts.
- Settings, Forwards and Helm releases are pages, not tabs. They replace the content panel and
  are selected in the sidebar. The tab behind them never changes.
- Returning to a tab preserves its filters, selection and scroll.

**Go to.** ⌘P (File › Go to…) opens one 620pt field on the popover surface near
the top of the content panel, with the connection name at its trailing edge. Esc,
a press outside or going anywhere else closes it. Its rows are made when it
opens and filtered as you type; they do not change while it is open.
- Empty, it lists Recent (the last 20 resources inspected on this connection,
  newest first, kept between launches), then Kinds, then Actions.
- Typing matches names, kinds, plurals and kubectl short names (`deploy`, `sts`,
  `cm`), custom kinds and New <Kind> actions. Kinds also match API groups,
  versions such as `apps/v1` and qualified names such as `deployments.apps`.
  Recent resources match `namespace/name` and `Kind/name`. Long connection
  names and metadata truncate with full text on hover to keep the field and
  result names usable. Filtering stays local to the current connection.
- Return opens a recent resource in its own tab on its original UID. A resource
  that is gone says so on its page and leaves Recent. A kind opens its list.
- Actions: New resource…, Overview, Helm releases, Install chart… (opens the
  sheet once Helm can install), All resource types, Forwards (once forwards
  exist), Settings, Connect to each other saved connection, Manage
  connections….

**Open Terminal.** ⌃` (File › Open Terminal), the terminal button right of
Settings at the foot of the sidebar on a file connection, or Go to. It opens the
user's terminal app on the connection's context, in the namespace on screen (a
resource tab's, a generic list scoped to one namespace, or the Pods and
Deployments scope when it is one), else the context's own. Go to › Copy
KUBECONFIG export copies the same setup for a shell that is already open.
- The app is Settings › Shell & logs › Terminal. Automatic is the app macOS opens
  the session script with when that is a supported third-party terminal, else
  the first installed of Ghostty, iTerm2, WezTerm, kitty and Alacritty, else
  Terminal. Warp cannot run a command and is not offered.
- Launch goes through `/usr/bin/open` (no AppleScript, no Automation
  permission): `open -n -b ‹id› --args -e ‹script›` for Ghostty and Alacritty,
  `open -b ‹id› ‹script›` for iTerm2, WezTerm, kitty and Terminal. Ghostty may
  ask before it runs the command; that prompt is Ghostty's own. A failed open
  reads "‹App› could not open."
- Each terminal gets a private kubeconfig with its context, namespace, accepted
  API URL and TLS settings. Regenerating the connection file cannot retarget an
  open shell. A guard context precedes the session-local link to the original
  credential source. Removing the session overlay disables its default target.
- zsh, bash and fish set `KUBECONFIG` again after the user's startup files.
- A context on a known provider's plugin also gets the plugin's account and
  its configured non-secret selectors, set again after startup files and in
  the export: `AWS_PROFILE` (and `AWS_CONFIG_FILE`,
  `AWS_SHARED_CREDENTIALS_FILE`, `AWS_REGION` or the plugin's `--region`,
  `AWS_DEFAULT_REGION`, `AWS_SDK_LOAD_CONFIG`), `OCI_CLI_PROFILE`
  (`OCI_CLI_CONFIG_FILE`, `OCI_CLI_REGION`), `ALIBABA_CLOUD_PROFILE`
  (`ALIBABA_CLOUD_REGION_ID`), `TCCLI_PROFILE` (`TENCENTCLOUD_REGION`),
  `DIGITALOCEAN_CONTEXT`, `AZURE_CONFIG_DIR`, `CLOUDSDK_CONFIG`,
  `CLOUDSDK_ACTIVE_CONFIG_NAME`, `CLOUDSDK_CORE_PROJECT`, `TELEPORT_PROXY`,
  `TELEPORT_HOME`. Never a key, secret or token. The banner names the account
  ("Kithscope · ‹name› · ‹context› · AWS profile ‹p›").
- A context that now points at a different API server than the connection is
  refused. Failures, and a copy, show in one dismissible notice at the bottom of
  the content panel; a copy notice leaves after four seconds.
- The shell is the user's: Kithscope does not limit what it can do.

**Closing.**
- ⌘W closes Settings, Forwards or Helm releases when one is open, otherwise the
  active tab.
- Closing the final tab (⌘W, middle-click or its close button) returns to Overview, the base
  surface, which has no tab. ⌘W on Overview with no tab open hides the window
  through its `WindowRef`.
- The red window button hides the window with all tabs intact; a Dock click
  (`reopen`) shows it again. ⌘Q quits.
- A hidden window's contents leave the accessibility tree. Retained view nodes
  are not interactive while hidden.

## Foundations

### Colour and themes

- **Roles.** Themes carry semantic light and dark roles. Surface, foreground,
  line, border, input, selection, hover, focus, warning, danger and success stay
  distinct. Every theme also derives `success-surface`, `neutral-surface` and
  `glass`. Rust (`appearance.rs`) and TSX consume the same semantic tokens; data
  colours stay data.
- **Use.** Fields and switches use `input`. Outlined buttons and chrome edges use
  `border`. Separators use `line`. The accent marks the one primary action,
  selection and the selected tab, never a status.
- **Contrast.** Text pairs reach WCAG 4.5:1 and non-text indicators 3:1 in every
  theme and mode. Indicators include status dots, the focus ring, the selected
  underline and field and switch boundaries. `native/tools/visual-review/contrast.py`
  checks the stored themes.
- **Themes.** Twelve:
  - Kithscope's own: Default, Graphite, Ocean, Rose, Amber.
  - Open palettes: Catppuccin, Solarized, Gruvbox, Rose Pine, Nord, Tokyo Night,
    Dracula. Every theme offers light and dark: Dracula, Nord and Tokyo Night
    take their own published light variants (Alucard, Snow Storm, Day).
- **Default theme.** Near-neutral cool greys with an emerald accent (light
  `#0b7a54`, dark `#43d29b`).
- **Mode.** System, Light and Dark are independent of the theme. Each mode keeps
  its own theme and colour overrides. A mode a theme lacks shows Default. A
  retired saved theme loads as Default.
- **Custom colours.** Accent, background and foreground per mode. Related surfaces
  and readable semantic roles derive from them. Foreground and background changes
  validate readable contrast before applying.
- **Fonts** are platform defaults.

### Type

System UI face. One scale, implemented once as Rust `presentation::TextStyle`
(`typography.rs`) and TSX `font` (`ui/components/Controls.tsx`).

| Style | Size / line | Weight | Use |
|---|---|---|---|
| display | 20 / 26 | Semibold | Page titles: Logs, resource page, Edit / Review change |
| title | 15 / 20 | Semibold | List header title, inspector resource name |
| section | 13 / 18 | Semibold | Section headings |
| body | 13 / 18 | Regular | Table cells, values, control labels, notices |
| bodyStrong | 13 / 18 | Medium | Notice and banner titles, container names |
| caption | 12 / 16 | Regular | Secondary lines, fact labels, status text, tabs |
| label | 12 / 16 | Medium | Selected tab, status pills, emphasised caption |
| meta | 11 / 14 | Regular | Count badges, session context, shortcut hints |
| code | 12 / 18 | Regular, monospaced | YAML, diffs, logs, identifiers (UID, image, resource version) |

- Outside the scale: the Overview title (26pt bold), Settings and Forwards page
  headers (17pt semibold) and Overview key numbers (34pt).
- Stress is weight, never colour alone.
- Counts, ages, restarts and ready ratios use tabular figures in the system face.

### Space and shape

- 4pt scale with 2 and 6 fine steps.
- Gutter 20 (headers, lists, pages, editor). Inspector spine 16.
- Section rhythm: 24pt heading lane, 12 below it, 28 after a section.
- Header 48, controls 30, rows 38.
- Radii: 7pt controls, 8pt supporting surfaces, 11pt Settings and Forwards cards,
  12pt panels and menus, 14pt inspectors.
- Rows give names room first: a truncating text in a row needs `shrink` (and
  `min-w-0`), because views default to `flexShrink: 0`. Without it the text
  keeps its full width and pushes trailing controls out of the row. Secondary
  columns (a namespace beside a name) shrink before the name, which keeps a
  minimum.

### Icons

Lucide, one stroke weight. 16pt in navigation and controls, 14pt in compact
outlined actions, 12pt in icon buttons and menus. One glyph per meaning:

| Meaning | Glyph |
|---|---|
| Overview | `layout-dashboard` |
| Pods, containers | `box` |
| Deployments | `layers` |
| Namespace scope | `folder` |
| Configuration | `sliders-horizontal` |
| Settings | `settings` |
| Appearance | `palette` |
| Help | `circle-help` |
| About | `info` |
| Connections, cluster | `server` |
| Logs | `logs` |
| Current logs | `file-text` |
| Previous logs | `history` |
| Shell | `square-terminal` |
| Forwards | `arrow-left-right` |
| Open in tab | `maximize-2` |
| Related | `arrow-right` |
| Refresh | `refresh-cw` |
| Discover | `compass` |
| Failure | `triangle-alert` |
| Current choice | `check` |

### Controls

- One compact control system on NSH base semantics, with restrained functional
  elevation.
- One primary variant: the single action a surface is for, filled with the
  accent. One destructive variant: danger text, danger-surface hover. Everything
  else is plain.
- Focus uses the hover fill plus the ring, never the selection fill.
- Every fixed-height action has a full-height content lane that centres text and
  icons vertically. Text-only actions centre horizontally; icon and label actions
  centre their group. Navigation, menu items and picker rows share a leading edge.
- Hover, focus, selected and disabled states never move a label or change the hit
  rectangle.
- Shared controls carry their own semantic foreground, including selected states
  and primary actions.
- Menu triggers carry a chevron. The current choice in a popup has a leading
  check.
- Menu actions use the shared native `menu_action` style in native and generic
  lists, including disabled and focused states.
- Switch rows span their card, so hover fills the strip.
- Scroll indicators sit at the edges of their actual scroll owners. Longer
  content stays reachable, never clipped into an unscrollable inspector or page.

**Menus and popovers.** Choice popups, row menus, pickers and log toolbar menus
share one frosted surface: Liquid Glass where available, a blur otherwise, a 95%
`popover` fill, 12pt corners and a deep shadow. The fill keeps text at 4.5:1 over
any background. With Reduce transparency they draw solid.
- Every list row and menu action is one shape (Rust `presentation::MENU_ITEM`,
  TSX `MENU_ITEM`, native `menu_action`): 30pt tall, 8pt inset, 6pt corners,
  12pt text, the hover fill for both pointer and keyboard focus. Choice lists
  add a 12pt leading check column; action menus have none. Two-line rows (the
  context picker, Go to) grow from the same inset and corners.
- Rows fade in with the menu (120 ms), so a first open never shows a frame of
  unplaced content.

### Status

- Every status is a tinted pill: a 6pt dot and the words in one tone over a 12%
  wash of that tone (Rust `presentation::status_text`, TSX `StatusText`). Colour
  is never the only signal.
- One classifier (Rust `classify_status`, TSX `statusTone`) colours every surface
  that names a status: list rows, headers, banners, container cards, conditions
  and Overview.
  - Healthy terminal states (Completed, Succeeded) are success.
  - Unknown, unreported and Scaled to 0 are muted.
  - Unrecognised reasons are failures.

## Overview

- **Entry.** The library handles startup. Disconnect returns to it. A retained
  workspace without a browsing connection offers All clusters.
- **Connected.** Put the cluster name, namespace picker and Browse Pods in
  the header. The Overview shortcut in the title lane stays beside work tabs.
  Readiness cards open the associated resources where available.
- **Node usage.** Up to five nodes show CPU and memory as a percentage of
  allocatable. Match metrics by UID or the resource creation and sample
  times. Keep known values on a failed refresh and mark them stale. Missing
  values use a dash. Node, CPU and Memory sort across all loaded nodes before
  the card takes five. Rank by the unrounded share of allocatable. Positive
  shares below 1% read `<1%`. A reported zero reads `0%`. View all opens
  Nodes, where usage sorts by cores or bytes.
- **Cluster details.** Show available provider, region, version, API server
  and Kubernetes user. Cluster-wide resources opens the catalogue with that
  scope selected.
- **Key numbers.** Four cards in one row, all the same height:
  - Nodes: ready of total, then "N cordoned" or "All schedulable";
  - Pods: ready of those not completed, then "N completed · M in scope";
  - Deployments: available of total, then "N not available" or "All available";
  - Needs attention: active Pod issues plus every Node, Deployment and
    HorizontalPodAutoscaler the Needs attention card would name (danger tone
    when any), then recovered Pods.
  Values are 28pt tabular. Unknown stays a word, distinct from zero. All four
  cards hold their places from the first frame: a quiet dash until the answer
  arrives, which fades in over 180 ms (none with Reduce motion); a list the
  cluster denies reads "—" with "Not readable". The page is never replaced by a
  loading card; an unreadable Pods list adds one notice above the cards.
- **Cards.** A second row at one height:
  - Needs attention: the one list of what is wrong now, in the scope, with a
    fixed namespace column and a status pill: Nodes not Ready ("Not ready");
    up to five Pods, active first; Deployments with fewer available replicas
    than desired ("Not available"), a
    ReplicaFailure ("Replica failure") or Progressing=False ("Not
    progressing"); HorizontalPodAutoscalers with AbleToScale or ScalingActive
    False ("Cannot scale"; autoscaling/v2 when served). Rows besides Pods read
    "Kind name" and carry a second line: the failing condition's message, else
    the object's newest warning as "reason · message", truncated with the full
    text as its tooltip. Previous and Next page through eight non-Pod issues at a time. Pods
    open into their inspector; other rows open their resource in a tab on the
    same connection after reading it by UID. A kind that is not served or not
    readable names nothing, without a notice; a failed read keeps the last
    rows.
  - Recent warnings: the last hour's Warning events in the scope, grouped by
    reason and object UID (reason pill, "Kind name", "×count · age", then namespace
    and latest message), newest five, leaving out every warning about an object
    Needs attention names. The header counts the remaining distinct warnings
    ("N in the last hour"), not their occurrences; an Events button opens the
    Events list. When every warning is about a named object it reads "All under
    Needs attention"; "No warnings in the last hour." only when there are none.
    It stays shown, under the notice, when the Pods list itself is unavailable;
    a denied or failed read says so.
  - Namespaces: Pods in each of the largest groups, with bars. With Recent
    warnings beside Needs attention it moves to its own row, so issue names
    keep their room.
- **Pod resource usage:** bounded CPU and memory rankings of reported Pods, with
  explicit units. Bars scale against the series maximum. The subtitle is
  "‹n› reported Pod samples".
- **Refresh.** Overview always summarizes Pods: opened after Deployments it
  returns the browser to the Pods list (its cached rows come back at once). The
  last Pods answer for this connection and scope stays on screen while a new one
  loads; nothing blanks. Nodes, Deployments, HorizontalPodAutoscalers and
  Warning events are read every 15 s, only while Overview is shown, as one-shot
  GET lists off the UI thread: they never take one of a connection's 16 watches
  or 3 list slots. A new connection or scope drops the previous answers.
- Usage never implies capacity percentages or historical coverage. Missing,
  denied, stale and empty metrics stay explicit. Unrequested metrics are omitted.
  No monitoring stack is installed.
- All values and actions come from Rust.

## Lists

Native lists (Pods, Deployments) and the generic resource workflow share the
rules below unless stated.

**Scope header.** One 48pt row on the 20pt gutter.
- A fixed 222pt title-and-count lane. The count badge sits 8pt after the title and
  hugs its value with 6pt padding; the rest of the lane is empty. A long title
  truncates before the badge. Namespace and search keep their position across
  titles and count states.
- The count is tabular and uncapped. While a kind's first list loads the badge
  shows its background count when one is known for the same scope, else no
  badge; it never reads "Loading". A failed list reads "Count unknown".
  Relists keep the last known value.
- One joined scope pill follows, identical on native and generic lists (Rust
  `presentation::SCOPE_BAR`, TSX `SCOPE_BAR`): 30pt, 9pt radius, card fill,
  hairline border, soft shadow; the namespace field (folder glyph, 184pt), a 1pt
  divider, then search ("Search ‹kind›…  ⌘K"). Cluster-scoped kinds show a muted
  "Cluster-scoped" in place of the namespace field. Tools sit at the trailing
  edge. The scope group reserves room for
  them at compact desktop sizes.
- The Pods header carries the All / Needs attention switch with the attention
  count. One raised thumb slides between the options.
- Status filters mark the current value with a leading check and show how many
  rows in scope have each status. They offer only statuses some row has, plus the
  current choice. The Deployments filter offers Scaled to 0.
- A background refresh shows one 2pt accent line under the header.
- Healthy progress has no list footer. Connection state is in the sidebar's connection card,
  loading in the header, errors and stale-data notices above the list.

**Namespace picker.** All namespaced lists follow the same selection for the
connection, using one bounded, searchable multi-selection picker. Cluster-scoped
lists show a static scope. The latest selection is remembered per context.
- A click, the chevron, typing or ↓ opens it; focus alone (Tab, ⌘K, a restored
  focus) never does. Typing filters. Enter commits one, Space toggles, Escape
  dismisses.
- Checkbox edits apply after a 150ms quiet period, coalescing quick changes.
  Checkmarks respond at once; choosing a name selects only it at once. There is no
  Apply or Cancel.
- Namespace names stay in alphabetical order, including an exact name entered
  manually. Checking or unchecking a name keeps its row in place.
- Dismissal flushes the latest choice and releases focus without clearing the
  resource search.
- All checks every namespace. Explicit selections are bounded to 32.
- The footer appears only for a shortened list or a selection limit.
- The open action is idempotent, including when native focus arrives before
  pointer release.

**Search fields.** Resource search, catalogue search and small filter fields
release editing on any outside press, including blank background, without
consuming the destination action or clearing the query. Escape also releases the
field. A placeholder is not reconfigured while its native editor is active.

**Tables.**
- Tables reserve a 20pt trailing content gutter inside their scroll area, beyond
  row actions. The native scrollbar stays at the panel edge.
- Table and header reserve one 3pt leading lane. Attention rows colour it, so no
  cell shifts.
- Resizable headers have a thin divider at the trailing edge. Hovering the
  drag area shows a horizontal resize cursor and highlights the divider.
  Both stay active through the drag. Action and scrollbar gutters stay fixed.
  Sorting and refresh keep widths. A viewport or visible-column change may
  recalculate them.
- Click anywhere on a sortable title, including its chevrons, to sort the
  entire filtered list and return to the first row. CPU, Memory and Restarts
  start highest first. Other columns start ascending. A second click reverses
  the order, and a third restores the list default (newest first for Events).
  The active chevron marks direction. The resize grip only resizes.
- Use numeric quantities across unit boundaries. Reported zero is a value.
  Missing readings follow measured rows in either direction. A refresh
  preserves the selected UID and reapplies the order. Each list remembers
  its own selection of column and direction while browsing.
- Name's default width is capped at 320pt (native) and 240pt (generic). Node can
  take extra space.
- Deployments have a Status column in words and tone, like Pods. A Deployment
  with zero desired replicas reads "Scaled to 0" and never needs attention.
- Generic rows carry the same "…" actions column as Pods.
- Pods show live CPU and Memory usage from metrics-server once it answers for
  the scope: `250m`, then cores (`1.25`); MiB, then GiB (`1.2 GiB`). Both sort.
  A Pod without a sample reads "—". Denied or missing metrics hide the columns.
  New samples replace values in place every 15 seconds; a refresh never blanks
  them. A sample naming another UID is never applied to a replaced Pod.
- Deployments show the summed usage of the Pods their `matchLabels` select, in
  the same columns and in the inspector's Usage section (CPU, Memory). A
  Deployment selecting by expressions, or with no reporting Pod, reads "—" and
  has no Usage section.
- Usage for Nodes and workloads is read only while the generic list is shown.
  A scope change keeps the columns; rows the earlier samples do not cover read
  "—" until the new read lands.
- StatefulSets, DaemonSets, ReplicaSets and Jobs show the summed usage of the
  Pods their `matchLabels` select, as Deployments do, in the list and in a Usage
  section leading the inspector's Overview. Selecting by expressions, or no
  reporting Pod, reads "—".
- Nodes show CPU and Memory as usage and its share of allocatable (`1.25 · 31%`,
  `2.0 GiB · 25%`), read every 15 seconds while the list is shown; their own
  columns follow (Cluster lists). Denied or missing metrics hide the usage
  columns; a failed refresh keeps the values.
- A Node's Overview leads with Usage: CPU and Memory against allocatable
  (`1.25 of 4.00 · 31%`), read every 15 seconds while shown. A stale sample or
  failed refresh keeps the values in the warning tone with "Stale sample".
- Kinds without runtime health (Secrets, ConfigMaps, RBAC, other configuration,
  identity and policy resources) omit the health column. They never show a
  manufactured Unknown or a missing-health warning.

**Per-kind columns.** A generic list shows the columns that matter for its kind
instead of one Details summary (Rust `kithscope_kube::columns`, one registry line
and one cells function per kind; see the module's recipe).
- Order: Name, Namespace (namespaced kinds), Status (kinds with health),
  CPU/Memory (where usage applies), the kind's own columns, Age, then the
  row's "…". A kind without columns keeps Details before Age.
- Age is every generic list's: `45s`, `5m`, `3h`, `12d` as on Pods,
  right-aligned, sorted by creation time (ascending is youngest first).
- Relative times (Age, every "ago", Last seen, a running Job's Duration, Pods'
  `12 (3m ago)` restarts, Overview's warning ages) share that one rule and
  advance on their own while shown: the shown page re-formats from the rows
  it holds, with no request, when its first time next reads differently.
  Ages under a minute advance every second. Older ages coalesce nearby changes
  within 30 s. Running Job durations keep their 5 s cadence while showing seconds. Rows keep
  their selection, scroll position and open menu; a hidden list or Overview
  does not tick and catches up when shown again.
- Cells are computed where rows are built, off the UI thread, and bounded to
  256 characters; long values truncate and read in full in the inspector. A
  missing value reads a muted "—" and sorts last in both directions.
- A cell whose own value warns draws its text in the warning or danger tone
  (the same colours as status and facts; no fill, icon or extra words). A
  missing value is never toned, and the Status column keeps the row's health,
  so a cell is toned only where that column does not already say it:
  - Role and ClusterRole: Resources or Verbs holding `*`, warning.
  - ResourceQuota: Usage from 90%, warning; at or over the limit, danger.
  - Event: Type and Reason of a Warning event, warning.
  - Node: Conditions when Ready is False or Unknown, danger; else Cordoned
    or a pressure, warning.
  - PersistentVolume: Phase Failed, danger; Pending, warning.
  - PersistentVolumeClaim: Volume of a Lost claim, danger.
  - CertificateSigningRequest: Condition Denied or Failed, danger.
  - A failed Job is told by its Status column alone.
  A toned cell reads its tone from the row shown in its slot, and only while
  that row's text there matches the cell.
- Every per-kind column sorts: by its field, or by a computed key (numbers
  and IPv4 addresses by value). Count-like columns align at the end.
- Widths: preferred widths when they fit, the rest to the last growing
  column; then columns shrink towards their titles' width (title and sort
  control), so wide columns give way first; then the least important columns
  shrink towards 64pt first; then the least important columns hide, so no
  horizontal scroller appears at desktop widths, with or without the
  inspector. A kind change gives the table its own column set.
- List snapshots drop annotations except the short flags a column reads
  (`columns::LIST_ANNOTATIONS`).

**Networking lists.**
- Services: Type, Cluster IP ("Headless" for `None`; dual-stack lists both),
  External (load balancer IPs or hostnames, external IPs, an ExternalName's
  name; "Pending" for a LoadBalancer without an address), Ports
  (`80:31080/TCP→8080`, the target only when it differs), Selector
  (`app=web, tier=fe`).
- Ingresses: Class (or the legacy annotation), Hosts (`*` for a rule without a
  host), Address, Ports (`80`, or `80, 443` with TLS).
- EndpointSlices: Service, Address type, Ready (`2/3`; an unset ready
  condition counts as ready), Ports (`8080/TCP`, `Any/UDP`).
- Endpoints: Ready (`2/3` addresses), Endpoints (ready `ip:port`, as kubectl,
  the first three then `+N`).
- NetworkPolicies: Pod selector ("All Pods" when empty), Policy types (the API
  default when unset), Rules (`2 ingress · Deny all egress`, `Allow all
  ingress`).
- Ingress classes: Controller, Default (Yes or No), Parameters (`Kind name ·
  namespace`).

<!-- Workloads lists -->
**Workloads lists.** Pods and Deployments keep their native columns.
- ReplicaSets: Ready (`2/3`), Owner (the Deployment's name, or `Kind name`),
  Images (distinct, the first two then `+N`).
- StatefulSets: Ready, Service, Update strategy (`RollingUpdate · partition
  2`, `OnDelete`), Images.
- DaemonSets: Ready (`3/4` of desired), Up-to-date, Available, Node selector
  (`kubernetes.io/os=linux`).
- Jobs: Completions (`3/5`; a work queue `1/1 of 3`), Duration (`2m 3s`, to
  now while active), Owner (the CronJob's name).
- CronJobs: Schedule (`Every 5 min`, `Hourly at :15`, `Daily 02:30`,
  `Mon–Fri 09:00` when that is exact, else the expression), Suspend, Active,
  Last schedule and Last successful (`5m ago`; ascending is most recent first).
- Status: ReplicaSets, StatefulSets and DaemonSets read their rollout, with
  `2 / 3 ready` and the failing condition's reason or Paused beside it. Jobs
  read Completed, Unhealthy (`Failed · BackoffLimitExceeded`), Suspended or
  Progressing (`Running · 1 active`, `Pending`). CronJobs have no health.

<!-- Configuration lists -->
**Configuration lists.**
- ConfigMaps: Keys (data and binaryData), Size (`1.5 KiB`, sorted by bytes),
  Immutable (Yes or No). List snapshots keep only the key count and total
  bytes, never a key name or value.
- Secrets: Type (`Opaque`, `tls`, `dockerconfigjson`: the `kubernetes.io/`
  prefix dropped), Keys, Immutable. No sizes or values in the list.
- Horizontal Pod autoscalers: Status from AbleToScale and ScalingActive,
  Target (`Deployment/web`), Metrics (`cpu 91%/70%, memory 128Mi/256Mi +1`,
  `?` for a reading not reported; sorted by the metric nearest or past its
  target), Replicas (`3 · 2–10`, `3→5 · 2–10` while scaling; sorted by current).
- Pod disruption budgets: Min available, Max unavailable (numbers before
  percentages), Allowed disruptions, Healthy (`1/2` current of desired),
  Selector ("All Pods" for an empty one).
- Resource quotas: Usage (the most used resource, `requests.cpu 3800m/4 ·
  95%`, sorted by share), Resources (how many are limited), Scope (scopes or
  the scope selector's expressions).
- Limit ranges: Types (`Container, Pod, PVC`), Default limits (the Container
  defaults), Max (each resource's first maximum).

<!-- Storage lists -->
**Storage lists.**
- PersistentVolumeClaims: Status (Bound healthy, Pending progressing, Lost
  unhealthy), Capacity (bound capacity, the request while pending, `10Gi →
  20Gi` while an expansion is pending, `5Gi (1Gi requested)` when larger;
  sorted by size), Access modes (`RWO`, `ROX`, `RWX`, `RWOP`; bound modes
  first), Storage class, Volume, Volume mode (`Filesystem` when unset).
- PersistentVolumes: Status, Capacity, Access modes, Reclaim policy, Phase
  (Available, Bound, Released, Failed), Claim (`namespace/name`), Storage
  class, Source (the CSI driver, `NFS server:/path`, `Local /path`, `Host
  path /path`, else the source's name).
- Storage classes: Provisioner, Reclaim policy and Binding mode (API defaults
  `Delete` and `Immediate` when unset), Expansion and Default (Yes or No; the
  beta default annotation counts).
- Volume attachments: Status, Attacher, PV (`Inline` for an inline spec),
  Node, Attached (Yes, No, or Attach error / Detach error).
- CSI drivers: Attach required, Pod info on mount, Storage capacity, FS group
  policy, Modes, with the API defaults when unset.
- CSI nodes: Drivers (names, the first three then `+N`; sorted by count).

<!-- Access control lists -->
**Access control lists.**
- ServiceAccounts: Secrets (count), Pull secrets (names, the first two then
  `+N`), Automount (Yes unless the account turns it off).
- Roles and ClusterRoles: Rules (count), Resources (the most often named
  first, group-qualified as kubectl does: `pods, deployments.apps +4`; `*`
  leads; non-resource URLs count), Verbs (`get, list, watch` in kubectl's
  order, or `*`). Resources and Verbs sort by breadth, `*` broadest.
  ClusterRoles add Aggregation (Yes or No).
- RoleBindings and ClusterRoleBindings: Role (`ClusterRole/view`), Subjects
  (`User alice, Group devs +2`; a ServiceAccount from another namespace reads
  `ServiceAccount ns/name`), sorted by how many subjects there are.

<!-- Cluster lists -->
**Cluster lists.**
- Nodes: Status, CPU and Memory as before, then Conditions (`Ready`, `Not ready`
  or `Unknown`, then `Cordoned` and any True pressure or `NetworkUnavailable`;
  sorts healthy first), Roles (from `node-role.kubernetes.io/*` labels),
  Instance type and Zone (the well-known `node.kubernetes.io/instance-type` and
  `topology.kubernetes.io/zone` labels, beta names as fallback), Version
  (kubelet, sorted by number), Internal IP, Taints (count), Allocatable
  (`3.5 CPU · 15.5 GiB`) and OS/arch.
- Namespaces: Status, then Labels (`team=a`, without
  `kubernetes.io/metadata.name`).
- Events: Type, Reason, Object (`Pod/web-1`), Message (one line), Count (when
  reported) and Last seen (`5m`, from the series, last timestamp or event
  time). A first visit starts newest first.
- Priority classes: Value (by number), Global default, Preemption, Description
  (first line).
- Runtime classes: Handler, Overhead (`cpu 250m · memory 120Mi`), Node selector.
- API services: Status, then Service (`kube-system/metrics-server`, a port
  other than 443, or Local), Available as kubectl (`False (MissingEndpoints)`;
  sorts unavailable first), Group/version.
- Certificate signing requests: Signer, Requestor, Condition (`Pending`,
  `Approved, Issued`, `Denied`; Pending sorts first), Usages. No health Status.
- Mutating and validating webhooks (the Cluster group): Webhooks (count),
  Failure policy (each distinct one; Fail when unset), Endpoint
  (`kube-system/svc:9443/path` or the URL, two then `+N`), Targets (resources
  the rules name, four then `+N`). Their page has one section per webhook
  (Endpoint opens its Service; Failure and match policy, Side effects,
  Timeout, Reinvocation, Namespace and Object selectors, Review versions) and
  one Rules table led by the webhook's name.
- Admission policies: Failure policy, Param kind, Validations (count),
  Targets; the page lists Validations (Expression, Message, Reason) and
  Resource rules, and warns when type checking reported warnings. Admission
  policy bindings: Policy (opens it), Actions (Deny sorts first), Param.

<!-- Custom resources lists -->
**Custom resources lists.**
- CustomResourceDefinitions: Kind, Group, Versions (`v2 (storage), v1
  (deprecated), v0 (not served)`, sorted by the storage version), Scope;
  Status follows the Established condition.
- A custom kind shows the printer columns its definition declares for the
  listed version, as kubectl does, instead of Details: standard columns, then
  wide ones, at most six, in declared order; name, namespace and creation
  time are left out (Age is every list's). Integers and numbers sort by value
  and align at the end; booleans read Yes or No; dates read as an age (`3h`)
  and sort like Age; the first match of a path counts, as in kubectl.
- The definition is read once per type and discovery
  (`customresourcedefinitions/<plural>.<group>`), while the list loads. A
  kind without one (or none readable, denied, or only Age) keeps Details.
  Argo CD Applications and Flux kinds keep their Status and Details.
- Paths read: `.a.b`, `['a.b']`, `[0]`, `[-1]`, `[*]` and filters such as
  `[?(@.type=="Ready")]`; a column with another path is left out.


**Stable lists.**
- Returning to a kind shows its last complete rows and count at once; the live
  list replaces them in place. The cache holds the last few kinds per connection
  and scope and is dropped on a connection change.
- Cached rows are display only. Their targets keep the old generation, so guarded
  commands reject them until the list is current.
- Known rows are never faded or disabled while a newer list arrives: they stay
  at full strength and interactive, with only the 2pt accent line under the
  header. No watch-tick animation, artificial wait or repeated reconnect label.
- The previously shown generic list stays subscribed after you leave it (one
  list, one connection, up to 20,000 objects): returning to it reuses its live
  rows and generation with no reload.
- When a row with the same UID changes status, it shows a wash of the new tone
  that steps down (16%, 10%, 5%) and clears after about 1.8s
  (`surface_motion::StatusTransitions`). First sight, re-sorting, paging,
  unchanged watch ticks and a new scope or connection epoch never trigger it.
- The generic list remembers the selected UID within a generation. A later page
  that publishes it again restores the selection; a page that does not hold it
  does not clear it.
- An API without watch support is polled quietly every 15 seconds. That is a
  healthy state, with the same Refresh action.

**Failure notice.** A list whose watch or list failed shows one inset notice
above its rows.
- Content: a title (its first sentence), the detail, and how far to trust the
  rows (last confirmed time, or never confirmed).
- Tone: warning while rows are still shown, matching Limited access; danger only
  when no rows could be loaded.
- Native and generic lists title it the same way ("Cannot watch deployments").
- Beside an open inspector it wraps within the list's resized width.
- Real list and watch permission errors and stale-data trust stay visible.

**Row actions.**
- Right-click, "…" and Shift-F10 open the same supported action model for the
  discovered API resource.
- "…" acts on that row's captured target and leaves the preview as it was.
- While its menu is open, the row keeps a 2pt inset accent ring, distinct from the
  selection fill.
- Menus use arrows, Home, End and Escape. Dismissal restores focus to the
  initiating control.
- Scale, rollout Restart, Roll back, Run now, Cordon/Uncordon, Drain,
  Suspend/Resume and Delete keep the original connection, namespace and UID and
  require a separate reviewed submission (server dry run, then one submit). Row
  actions keep their generation and UID checks. A generic inspector's and
  resource tab's header has the same actions in a "…" menu (Resource actions),
  acting on the shown resource's original target.
  - Choosing an operation with no options starts its server dry-run. The review identifies its target and consequence. Details shows the UID. Kubernetes acceptance closes the sheet and displays a brief receipt.
  - Scale shows the current desired count beside the editable count. Drag the
    slider, type a count, or use − and + to change it by one. Review the
    server dry-run, then choose “Scale to <admitted count>”. Show both counts when admission changes the request. When the response omits the count, say so. Back keeps the input and discards its review.
    Acceptance closes the sheet. A failed or uncertain submission stays visible.
  - Roll back (Deployments) lists earlier revisions newest first, each with its
    images. Scroll or page through history with the footer in reach. The review shows the admitted Pod template changes and protects sensitive values.
  - Run now (CronJobs) proposes `{name}-manual-{yyyymmddhhmm}`, editable, and
    creates one Job from the template.
  - Cordon or Uncordon (Nodes) follows the Node's current state.
  - Drain (Nodes) sits beside Cordon or Uncordon and opens the same dialog:
    "Drain <node>", "Node · <context>".
    - Options: "Skip DaemonSet Pods" (on), "Evict Pods without a controller"
      and "Delete emptyDir data" (off). The primary is "Review drain".
    - Review reads the Node and its Pods off the UI thread with a dry-run
      cordon: "Cordons the Node" or "Already cordoned", "Evicts N Pods" (at most
      50 rows, then "+N more"), "Skips N" with each reason, and blockers in the
      warning tone. Any blocker disables Drain; Back returns to the options.
      More than 1000 Pods on the Node is refused.
    - Drain is destructive and starts one
      session: a cordon, then one eviction per reviewed Pod, in order.
      "Evicted 3 of 7 · 2 terminated" heads one line per Pod updating in place:
      Waiting, Evicting, Evicted, Terminated, Blocked by a disruption budget,
      Unknown, Not evicted. Pods found after review are listed under "Needs a
      new review" and are not evicted.
    - Stop aborts the session; it never forces or deletes, and an eviction in
      flight reads Unknown. Errors keep the dialog open with the reason and
      never resubmit. The end reads "Drained" or "Stopped", with Done.
    - Closing the dialog or a change of the app's connection ends the session;
      events from an ended session are ignored.

**All resource types.** A navigation destination showing the retained catalogue.
Its search covers the complete catalogue by name, kind and API group without
filtering the sidebar. Results are bounded to 128; a larger set asks the user to
refine the query.

## Inspectors and resource pages

**Inspector frame.**
- A row previews in an independent inspector: 440pt wide initially, 360pt
  minimum, 8pt outer inset, raised card with hairline and elevation, and a 16pt
  content spine. A background strip masks the table's trailing gutter.
- It starts 8pt below the 48pt scope header, so namespace, search and tools stay
  reachable while it is open.
- Native and generic inspectors share one anatomy:
  - the resource name (title style) with Open in tab and Close beside it;
  - the identity line, "Kind · context / namespace";
  - status;
  - section tabs.
- Header, status and section tabs stay fixed while content scrolls.
- Beside the status pill, a Pod names restarts and node, a Deployment names ready
  over desired, and a generic resource with reported health repeats its row
  summary. A kind without health gets no extra line.

**Section tabs.** NSH Tabs/Tab behaviour, transparent backgrounds and one 2pt
underline that slides to the selection. Only unselected tabs change colour on
hover. Generic inspectors have five tabs (Overview, Events, YAML, Schema,
Related), six with Data when the kind supports it. In an inspector the gap is
12pt for four or five tabs and 6pt for six, so every tab fits 360pt; pages and
three-tab inspectors use 22pt. The
Events tab shows its count in a pill once loaded, in the inspector and on the
full page.

**Identity.**
- Identity lines and the editor's target line name the kubeconfig context, the
  exact target. Browsing chrome (title lane, Overview, Connections) names the
  saved connection.
- Endpoints are never shown in identity lines.
- Open in tab keeps the original connection, namespace, kind, name and UID.

**Sections.**
- Detail sections are open by default inside the page scroll. No full-width
  Expand buttons.
- Facts use short labels in a 128pt lane beside wrapping values. Grouped facts use
  headings and horizontal separators, with no nested left rule or partial boxes.
  Container and volume facts are grouped once under their names.
- API paths belong in search results or YAML, never in breadcrumb labels.
- Built-in kinds show useful summaries instead of raw Spec/Status dumps. Custom
  types keep the bounded structural fallback.
- **Conditions** list failing ones first, in their tone with a dot and their
  reason. A failing condition's message stays inside its row.
- Pods and Deployments always show Conditions and Related resources, with "No
  conditions reported" or "No related resources reported" when empty. Kinds
  without runtime health omit empty Conditions and show their configuration
  facts. Generic inspectors and pages show applicable operational status beneath
  the identity line.
- **Events** are cards for the original UID, newest first. A workload's
  (Deployment, StatefulSet, DaemonSet, ReplicaSet, Job, CronJob) also hold its
  owned objects' Events, resolved through controller UIDs (Deployment →
  ReplicaSets → Pods, CronJob → Jobs → Pods): at most 11 ReplicaSets or Jobs
  (ready, then newest) and 16 Pods (newest), one `involvedObject.uid` read
  each. Such a card names its object (`Pod web-7d9c-x2h8n`) under its type;
  the count pill counts the merged set. A denied or bounded owned read leaves
  one warning line above the rest ("Some Pod events could not be read").
  Generic inspectors and pages draw the same cards and count pill for every
  kind; an owned card's object name opens it on the same connection, and a
  failure to open stays on the card. Card times advance while shown.
- **Related resources** follow Conditions and open the related original on the
  inspected resource's captured connection.
- **Issue banner.** Takes the tone of the resource's classified status and names
  the failing part and the next step. A container's own failure wins over the
  Pod's Ready condition, for example "Container api keeps crashing · Restarted 12
  times · last exit 1 (Error). Open Previous logs …", or an image that cannot be
  pulled, or a container that cannot start.

**Workload order.**
- Deployment: Rollout, Pod template containers, related Pods and ReplicaSets,
  then Conditions. Rollout names desired, ready, updated, available, revision and
  a one-line strategy (`RollingUpdate · max surge 25% · max unavailable 25%`).
  Paused appears only when true.
- Pod: Containers, Conditions, Related.
- Then, for every workload: Environment, Mounts, Volumes, Scheduling and
  security, Controller options, Configuration and observations, Container
  details, Metadata.

**Named resources and selectors.**
- A fact or table cell naming another resource opens it on the inspected
  resource's connection: a fact as an outlined control with an arrow, a table
  cell from the control under the selected cell. It is resolved by name (and
  UID when known); a failure (not found, replaced, denied) stays beside it in
  the warning tone.
- Selectors and label sets are chips, one `key=value` (or expression) each.
- The native Pod and Deployment inspector and resource page draw the same
  controls and chips and open the target in its own tab, which comes to the
  front. A Pod links its Node, Service account, Priority class, the
  ConfigMaps, Secrets and claims its volumes and environment name, and each
  owner in its UID-checked controller chain (`ReplicaSet web-6d4f →
  Deployment web`, one control each). Related resources use the same control.
  The resource page opens on its own captured connection; a failure stays
  beside the link until the page refreshes.
- Every workload's detail page (generic or native) links the same volume and
  environment sources: a claim, ConfigMap or Secret volume, projected
  ConfigMap and Secret sources, `secretKeyRef`, `configMapKeyRef` and
  `envFrom`, by name in the workload's namespace. Only names are read.
- A detail table cell whose value warns draws in the warning or danger text
  colour, as its list cell does (no fill, icon or extra words).

**Networking order.** Summary facts, then the main tables, then Conditions,
Related and Metadata. No explanatory notes; "—" for an absent value.
- Service: Routing (Type, Cluster IP, IP families, Load balancer with
  "Pending" in the warning tone, External name, External IPs, Selector chips,
  Session affinity with its timeout, External traffic policy and Health check
  node port for NodePort and LoadBalancer, then Internal traffic policy,
  Load balancer class and published not-ready addresses only when set);
  Ports (Name, Port, Target, Protocol, Node port, and Application when any
  port names one); Endpoints: "2 of 3" ready (warning when not all are, or
  "No endpoints" for a selector), with Address, Ready, Pod and Node, read
  once with the Overview as a GET of the Service's EndpointSlices; a denied
  read says so; omitted for ExternalName or without EndpointSlices.
- Ingress: Routing (Class, which opens the IngressClass, or the annotation;
  Address; Default backend, which opens its Service); Rules (Host, Path, Path
  type, Backend `service:port` opening the Service); TLS (Hosts, Secret
  opening the Secret).
- EndpointSlice: Slice (Service, which opens it; Address type; Ready "1 of 2";
  Managed by); Endpoints (Address, Ready, Serving, Terminating, Pod, Node,
  Zone; Pod and Node open); Ports.
- NetworkPolicy: Policy (Applies to as chips or "All Pods in namespace";
  Policy types; Ingress and Egress as "Denies all ingress" in the warning
  tone, "Allows all egress", "2 rules" or "Not restricted"); Ingress rules
  (From, Ports) and Egress rules (To, Ports), one row per rule: peers read
  "Pods app=api", "Namespaces team=a · Pods app=db", "10.0.0.0/8 except
  10.1.0.0/16", "All Pods in namespace"; ports `5432/TCP`, `8000–8080/UDP`.
- IngressClass: Class (Controller, Default, Parameters, Parameters group).

<!-- Workloads order -->
**Workloads order.** As Networking: summary facts, the main tables,
Conditions, Related, then Environment, Mounts, Volumes, Scheduling and
security, Controller options (only settings not in the summary),
Configuration and observations, Container details and Metadata. "Ready" reads
`2 of 3`, in the warning tone while fewer are ready. "Controlled by" opens the
owner by name and UID. Timestamps read `2026-11-13T01:00:00Z · 5m ago`.
- Containers (Container, Image, Ports, Requests, Limits; a Pod adds Ready
  `No · CrashLoopBackOff` and Restarts) and Probes (Container, Probe, Check,
  Target, Delay, Every) follow every workload's summary. The native Pod and
  Deployment inspector and page draw container cards instead.
- Pod: Runtime (Phase, Containers ready, Node opening the Node, Pod IP, Host
  IP, QoS class, Controlled by, Service account and Priority class opening
  theirs, Started).
- Deployment: Rollout (Desired, Ready, Updated, Available, Revision,
  Strategy, Paused only when true, Selector chips, Minimum ready when set).
- ReplicaSet: Replicas (Desired, Ready, Available, Controlled by, Revision,
  Selector, Minimum ready).
- StatefulSet: Rollout (Desired, Ready, Updated, Available, Revision
  `db-6d4f → db-7a1c` in the warning tone mid-rollout, Service opening it,
  Update strategy, Pod management, First ordinal, Claim retention, Selector);
  Volume claim templates (Name, Storage class opening it, Size, Access modes).
- DaemonSet: Rollout (Desired, Current, Ready, Updated, Available,
  Misscheduled in the warning tone when any, Update strategy, Node selector
  and Selector chips); Tolerations (Key, "All" for an empty key; Operator;
  Value; Effect).
- Job: status Complete, Failed, Suspended, Running or Pending; Execution
  (Completions `3 of 5`, Parallelism, Active, Failed in the warning tone when
  any, Backoff limit, Started, Completed, Duration, Controlled by opening the
  CronJob, then Completion mode when Indexed, Active deadline and TTL after
  finished when set).
- CronJob: Schedule (Schedule, Runs, Time zone, Next run in the CronJob's
  time zone or "—" without one, Suspended in the warning tone when Yes,
  Concurrency, Last scheduled, Last successful, History limits, Starting
  deadline when set); Active Jobs, each opening its Job.

<!-- Configuration order -->
**Configuration order.** As Networking: summary facts, tables, Conditions,
Related, Metadata; no explanatory notes; "—" for an absent value. Tables keep
to three or four columns so the inspector shows every value.
- ConfigMap: Configuration (Keys, Size, Immutable); Keys (Key, Size, and
  Field when any key is binaryData). Values are revealed one key at a time in
  Data; consumer Pods are in Related.
- Secret: Configuration (Type, Keys, Immutable); Keys (Key, Size).
- HorizontalPodAutoscaler: Scaling (Target, which opens it; Replicas `3 → 5`
  while scaling; Min and Max replicas; Last scaled); Metrics (Metric with its
  source when not a Resource, `requests · Ingress main`; Current; Target),
  paired by identity, never by position; Behavior (Direction, Stabilization,
  Policies `Min: Percent 50% per 60s`) when set.
- PodDisruptionBudget: Budget (Min available or Max unavailable; Allowed
  disruptions, warning at 0 with expected Pods; Healthy "1 of 2", warning
  when short; Expected Pods; Selector chips, "All Pods in namespace" or "No
  Pods"; Unhealthy Pod eviction; Disrupted Pods when any).
- ResourceQuota: Quota (Near or at limit, in the warning tone, naming every
  resource at 90% or more; Scopes; Scope selector), then Usage (Resource,
  Used / hard, % used), most used first; Used / hard and % used in the
  warning tone from 90% and the danger tone at or over the limit, as the
  list's Usage cell.
- LimitRange: one table per type (Container limits, Pod limits, PVC limits):
  a row per constraint set (Min, Max, Default request, Default limit, Max
  limit/request), a column per resource.

<!-- Storage order -->
**Storage order.** As Networking: summary facts, tables, Conditions, Related,
Metadata; "—" for an absent value, API defaults where the API fills them in.
- PersistentVolumeClaim: Claim (Requested, Capacity, Access modes, Storage
  class opening the StorageClass or "None" for an explicit empty class,
  Volume mode, Volume opening the PersistentVolume; then Data source opening
  a PersistentVolumeClaim or VolumeSnapshot, Selector chips, Volume
  attributes class and Resize, the last in the warning tone when it failed,
  only when set). Consumer Pods are under Related.
- PersistentVolume: Volume (Capacity, Access modes, Reclaim policy, Storage
  class, Volume mode, Claim `namespace/name` opening the claim by UID, Node
  when the affinity pins one hostname, Reason and Message in the warning
  tone when Failed, Mount options); Source (Type, then for CSI the Driver
  opening the CSIDriver, Volume handle, Filesystem, Attributes chips and
  the Secrets it names; for NFS Server and Path; for host and local volumes
  the Path; other sources their fields); Node affinity (one chip fact per
  term, `zone in (a, b)`).
- StorageClass: Class (Provisioner, opening its CSIDriver unless in-tree;
  Default, "Yes (beta annotation)" when only the beta annotation says so;
  Reclaim policy; Binding mode; Expansion; Mount options when set);
  Parameters (Parameter, Value; a literal `…-secret-name` with its
  `…-secret-namespace` opens the Secret); Allowed topologies (chip terms).
- VolumeAttachment: the page status reads Attached, Not attached or the
  error; Attachment (Attacher opening the CSIDriver, Persistent volume
  opening it or `Inline · driver`, Node, Attached, Attach and Detach errors
  in the warning tone); Attachment metadata (Key, Value).
- CSIDriver: Driver (Attach required, Pod info on mount, Storage capacity,
  Requires republish, FS group policy, Lifecycle modes; SELinux mount, Token
  requests and Allocatable update period when set).
- CSINode: Node (the Node, which opens; Drivers count); Drivers (Driver
  opening the CSIDriver, Node ID, Topology keys, Volume limit).

<!-- Access control order -->
**Access control order.** As Networking. The bindings that grant a role or a
ServiceAccount are under Related.
- ServiceAccount: Account (Automount token); Secrets (Name, which opens the
  Secret; Use: Image pull or Mountable).
- Role and ClusterRole: Role (Rules count; All verbs in the warning tone when a
  rule grants `*` verbs on `*` resources or non-resource URLs, e.g. "All
  resources · All non-resource URLs"; for a ClusterRole, Aggregates as selector
  chips and Aggregated into from its `aggregate-to-*` labels); Rules (API
  groups with `core` for `""`, Resources, Resource names, Verbs, and
  Non-resource URLs when any rule names one). Resources, Verbs and
  Non-resource URLs holding `*` are in the warning tone, as the list's cells.
- RoleBinding and ClusterRoleBinding: Binding (Role `ClusterRole/view`, which
  opens it); Subjects (Kind, Name, Namespace; a ServiceAccount opens, and one
  without a namespace in a RoleBinding is in the binding's namespace, as the
  authorizer reads it).

<!-- Cluster order -->
**Cluster order.**
- Node: status `Ready · Cordoned` (warning) or `Not ready` (danger); Node
  (Roles, Scheduling with Cordoned in the warning tone, Version, each address,
  Pod CIDR and Provider ID when set, Labels chips); System (OS image, Kernel,
  Container runtime, OS/arch); Capacity (Resource, Capacity, Allocatable; CPU,
  memory, Pods and ephemeral storage first); Taints (Key, Value, Effect).
  Usage leads as before; Related lists assigned Pods.
- Namespace: Namespace (Labels chips, Finalizers, Deletion requested in the
  warning tone), each only when set; Related counts its Pods, Deployments,
  Services, claims, quotas and limit ranges.
- Event: status is its Type (Warning in the warning tone); Event (Reason,
  Object opening the object it is about, Field, Message, Count, First seen,
  Last seen, Source `kubelet · node`, Action and Related object when set).
- PriorityClass: Priority class (Value, Global default, Preemption,
  Description).
- RuntimeClass: Runtime class (Handler, Overhead, Node selector chips);
  Tolerations (Key, Operator, Value, Effect).
- APIService: status `Available` or `Unavailable · Reason`; API service (Group,
  Version, Service opening the Service or Local, Group and Version priority,
  TLS verification "Skipped" in the warning tone when skipped).
- CertificateSigningRequest: status `Pending`, `Approved · Issued` or `Denied`;
  Request (Signer, Requestor, Groups, Usages, Requested duration, Certificate
  Issued or Not issued). The request and certificate bytes stay in YAML.

<!-- Custom resources order -->
**Custom resources order.**
- CustomResourceDefinition: Definition (Kind, Group, Scope, Plural, Singular,
  Short names, Categories, Storage version; Stored versions in the warning
  tone while objects wait for a storage migration; Conversion, Webhook
  Service opening the Service, Webhook URL); Versions (Version, Served,
  Storage, Deprecated with its warning); Printer columns (Column, Type,
  JSONPath, Priority, with Version when several versions declare them).
  Schemas are in Schema, the whole definition in YAML.
- A custom resource: Summary, the server's values for its printer columns
  (standard, then wide; Age is in Metadata; a failed read says so in the
  warning tone), then the generic fields: reported status, Conditions,
  Specification and Status trees, Metadata.


**Containers.**
- The heading places quiet Logs and Shell actions beside the name, and Attach
  when the spec keeps stdin open. Status and restart count share the secondary
  row; the full state and start time are in its tooltip.
- The status names a waiting or terminated reason (CrashLoopBackOff, Completed)
  in the shared tone, so the card agrees with the row.
- Current logs opens the reader directly through the guarded command. Previous
  logs appears when a previous instance exists. Both keep the explicit container
  and instance. The Pods row menu offers Previous logs too, for the container
  whose last instance ended most recently.
- Image references and digests wrap in full, up to three and two lines, with
  Copy and no hover overlay.
- Resource, Request and Limit columns keep quantities and absent values distinct.
  With live metrics, Usage sits before Request. Memory at or over its limit is
  danger and within 10% of it warning; CPU at its limit is warning (throttled).
  Usage updates in place.
- Probes are one table (Probe, Check, Delay, Every, Timeout), with the check kind
  as a small tag beside its target.
- A template container has no tooltip, and its state reads "Pod template".

**Usage history.** When the connection has a Prometheus, the Usage section of a
Pod, a workload (Deployment, StatefulSet, DaemonSet, ReplicaSet, Job: the Pods its
`matchLabels` select now, at most 200) and a Node shows CPU and memory over time.
A Pod's Overview then leads with it.
- **Header.** "Usage", "· stale" in the warning tone after a failed read, and a
  1h | 6h | 24h control on the right. 1h first; the choice holds for the session.
- **Charts.** CPU, then Memory: a 1.5pt line over a 14% area fill, 84pt tall,
  full width. CPU uses the primary; Memory the blue `code` role, or the primary
  at another shade where a theme's `code` shares its hue. A dashed warning rule
  marks the limit: a Pod's, or a workload's summed limits when every Pod has one.
  A muted top value sits at the top-left and the range's start and end times
  beneath (24h names their days). No legend.
- **Line above each chart.** "CPU  250m now" (metrics-server's sample, else the
  last one) and, muted on the right, "limit 500m · peak 410m". Hovering replaces
  "now" with the value and time under the pointer. Units follow the lists'.
- **Motion and VoiceOver.** New samples and a moved scale glide over 240ms; the
  hover's cross line fades in and out (120ms, 100ms) and follows the pointer at
  once; keyboard steps spring to the next sample. Reduce Motion shows each change
  at once. VoiceOver hears the chart's name and, as its value, the same reading
  as the line above (the hovered sample, else now).
- **Reads.** Steps of 30s, 2m and 5m; at most 2000 samples a series. Read again
  every 60s while shown. One query pair in flight per inspector, cancelled when
  it closes or its target, range or connection changes; an answer for an earlier
  one is dropped. Earlier ranges show at once on return.
- **Absent.** Without Prometheus, with Usage history Off, or when it fails before
  answering, the section is exactly as without history (a Pod has none). A
  failure after a chart keeps it, marked stale. No note explains the absence.
- **Source.** Looked for once per connection, on first need and off the UI
  thread: read-only Service lists in monitoring, prometheus, kube-prometheus,
  observability and default for prometheus-operated, prometheus-server,
  kube-prometheus-stack-prometheus, prometheus-k8s or prometheus (in that
  order). The first that answers a range query through the API service proxy
  is used. Queries read cadvisor's `container_cpu_usage_seconds_total` (rate
  over 5m) and `container_memory_working_set_bytes`; names are escaped.

**Protected values.**
- Environment is its own section, grouped by container.
- Literal environment values, commands and arguments stay in Rust and read Hidden
  until Show values. One press shows every such value for that selection or page,
  in monospace and selectable. Hide values restores the protected projection.
- Nothing is fetched: values come from the same UID-checked object. Secret and
  ConfigMap references name their source (`Secret creds / token`) and are not
  resolved.
- A newly inspected resource starts hidden. A resource page keeps its choice
  across Refresh. The generic workflow has no toggle and points to YAML.
- Secret and ConfigMap Data list one row per key with Reveal/Hide and Copy value.
  Only the deliberately revealed value enters a compact native area, without find
  toolbar or line numbers. Other values stay masked. Route changes clear the
  reveal.

**Resource pages.** An expanded resource opens as a page of Kithscope Glass cards.
- Header: kind · context / namespace above the name; the status pill beside it;
  the kind's actions on the right (a Pod's Logs and Shell, a Deployment's Logs,
  Edit, Refresh; generic kinds their reviewed actions).
- Summary strip under the header: four or five figures in tiles, a label above a
  20pt tabular value. A Pod shows Ready (one dot per container), Restarts, Age,
  Node (opens it; Pod IP and QoS beneath) and live CPU · Memory when metrics
  answer. A Deployment shows Ready (one dot per replica), Up to date (revision
  beneath), Strategy (surge and unavailable beneath), Image and Age. Generic
  kinds show their primary section's first facts and their port count. A figure
  the object does not report is left out, not shown as a dash.
- From 1000pt of content width a 340pt rail sits beside the main column; narrower
  pages stack it below.
- Main column (Pod, Deployment): a Deployment's Rollout (one segmented bar,
  ready green, unavailable red, the rest amber, with a numeric legend) and its
  Pods (one row each, opening the Pod); Containers (one block per container:
  name, init or ephemeral badge, status, restarts and its actions; image with
  Copy; CPU and memory as bars against the limit, usage filling when reported,
  else the request, with a tick at the request; ports with Forward; probes);
  Conditions as tiles with a check or cross, at least 240pt wide so a long
  condition name stays whole; Details, the remaining fields under Find fields
  or values.
- Long values (names, images, labels, links) truncate within their tile, chip
  or row; titles wrap. Nothing runs past its card.
- Rail (Pod, Deployment): Relationships, the owner chain down to this object
  (highlighted) and, under a hairline, its Node or its Pods with a health dot;
  Recent events (three newest, All N opens Events); Labels as chips; Identity
  (UID, created, context).
- Generic pages: Ports and Details in the main column; Relationships and
  Identity in the rail. Relationships load with the page's Overview (not in
  the inspector): owners, child Pods, bindings, endpoints and other Related
  entries, the first ten, then All N opens Related.

**YAML.**
- The YAML section owns Copy and Edit, in native and generic inspectors.
- The read-only viewer fills its inspector or page, numbers its lines and wraps
  long values; a continuation row has an empty gutter. Copy uses the complete
  native document.
- Find fields read "Find in document" for YAML/JSON, drafts and review, and "Find
  in logs" in the log reader. Individual data-key values have no find toolbar.
  Find fields and edit actions share the app's field and control styles.

## Editing

- Apply keeps its guarded workflow. The edit page names its state: "Edit
  resource", then "Review change".
- An "Edited" marker beside the title and a dot on the Draft tab show local
  changes.
- One progressive primary: Validate & review, then Apply reviewed change. Native
  Validate & review is disabled until the draft differs; a generic format
  conversion is itself reviewable.
- Review restates the target ("Apply replaces Pod … in … on …; the server
  rechecks its UID and version") and summarises changed lines Before → After
  above the diff. The generic editor compares the original object with the server
  dry-run response and keeps the exact submitted request available.
- The diff drops file headers and words each hunk heading ("Line 5 · 1 line
  removed, 1 added") without numbering diff rows. "Show exact submitted YAML"
  shows the exact body with its own line numbers. Review toggles fit their label.
- A server rejection shows the server's reason, bounded to one plain line.
- Discard draft asks before losing local changes. Reload from cluster keeps local
  edits as a retained copy, so it does not ask.
- A kept draft has a closable Draft tab. Closing a clean draft discards it;
  closing an edited one reopens it with the discard question.

**New resource.** ⌘N, File › New Resource…, Go to, or the **+** in a list
header (shown only where the cluster allows create).
- From a list it starts that kind in the list's namespace when the scope is one
  namespace, else `default`; elsewhere a ConfigMap. Common kinds start from a
  short template; other kinds from apiVersion, kind and metadata.
- The draft is a tab ("New Deployment") and keeps its connection. One draft is
  kept at a time: an open edit draft is shown instead.
- Validate & review resolves the type from apiVersion and kind on the draft's
  cluster and runs a server dry-run create. A namespaced kind without
  `metadata.namespace` takes the draft's namespace.
- Review states "Create <Kind> <name> in <namespace> on <connection>", lists the
  fields the server filled in, and diffs the submitted object against the
  dry-run result.
- Create submits once, closes the draft and opens the new resource in a tab. An
  unknown outcome offers "Check whether it was created" and never resubmits.
  Every unknown write outcome names its cause first: the server's HTTP code,
  an unreadable response, the client's own refusal, or a lost or timed-out
  response.

## Logs

**Reader.**
- One persistent native reader moves between the dock and a closable work tab.
  Changing presentation does not reconnect ingestion or replace the selected
  text.
- The reader shows the selected session. Opening a dock adds that session's
  tab inactive; expanding selects it. Logs with no session is its own empty
  tab and reserves no dock space; a session opened next takes its place.
- Logs and Shell share one utility position. Showing one keeps the other without
  stacking panes.
- The reader names the chosen container and keeps its original cluster,
  namespace, Pod UID and instance. Browsing never retargets it.

**Header and toolbar.**
- Header: target, Export, expansion, Stop and one Close ×. Target, expansion and
  page navigation are icons; Export and Stop are outlined icon-and-label
  commands.
- Hide, Stop and Close stay different. Stop ends ingestion; Pause leaves it
  running.
- Stop becomes Resume (`Resume log stream`, play icon) once a live session of
  the current instance has stopped, ended or failed and still holds its
  original connection. Resume continues the session in place, keeping its
  buffer, search, follow and tab: its streams start again on the original
  connection and Pod UID (a workload's checked Pods) from the newest kept
  line's second, catching up at most Live's 1,000-line tail. Lines already
  kept are not repeated; the first new one is preceded by `<pod> resumed`, or
  `<pod> resumed · earlier lines skipped` when the tail cut the gap. A Pod
  deleted or replaced shows that error and is never attached. A workload with
  no checked Pod present (on the first read after Resume) ends again; a Pod
  that joins later starts plainly. Previous, time windows and a finished or
  gone Pod keep Stop, disabled once nothing streams.
- A Pod's live stream that ends while the Pod is present (a container
  restart) starts again as a workload Pod's does (below), marked
  `<pod> restarted`, and Stop stays while it waits. A Pod that has finished
  (Succeeded or Failed) is not followed again. A container that will not run
  again (a completed init or ephemeral container; restartPolicy Never, or
  OnFailure after exit 0) ends with Resume, as does a stream left after
  failing five restarts in a row.
- Toolbar: source and instance, a bounded find field with Regex, level filter,
  Time, Display and Pause/Resume.
- Current and Previous are one two-segment switch that always shows which
  instance the reader follows.
- Level choices include individual severities, warnings and errors, and Unknown.
  A filtered view offers Context to restore surrounding records.

**Sources.**
- The source picker marks the current container. Single-container Pods do not
  offer the multi-container command.
- Combine logs uses checkbox rows with visible checks and a primary Show combined
  logs action; it needs 2–8 sources.
- When logs are combined, the trigger names the active container count and its
  single-container menu marks no single choice.
- Combined-source ordering is described under the original-target info.

**Workload logs.**
- A Deployment, StatefulSet, DaemonSet, ReplicaSet or Job opens every Pod's
  lines in the same reader, in time order. Entry points: the Logs action on
  native Deployment rows and their row menu; Logs in generic workload row
  menus; and an outlined Logs command in every workload inspector (under the
  section tabs) and on its resource page (the native Deployment page's header).
  Each opens the same session: native rows and the native inspector in the
  dock, the others in its Logs tab.
- Pods resolve through the workload's UID-owned chain (ReplicaSets for a
  Deployment), never by label alone. The session keeps its cluster, namespace
  and workload UID.
- Header: `Logs · <namespace> / <Kind> <name>`. The footer counts Pods
  (`Streaming · 3 Pods`, or `1 of 3 Pods` while one is shown alone).
- Each Pod keeps one of six tints everywhere it appears; tints cycle by Pod
  order and stay clear of the level and status colours (light `#7b4bd1`
  `#0f7a84` `#a8407f` `#5e7413` `#56677a` `#8b5a2b`; dark `#bf9bff` `#5fd0d8`
  `#f08cc8` `#b9d66a` `#a9b7c8` `#d9a777`, `appearance::pod_tint`).
- Structured mode puts a fixed-width Pod lane between timestamp and level: the
  short name (after the last `-`) in its tint. Clicking it shows only that Pod
  (`Only x2h8n ×` in the toolbar). Raw adds nothing. Export keeps each line's
  full Pod name.
- The Sources menu replaces the container picker: Pods with checks (unchecked
  Pods' lines hide; streaming follows the checks), tint dot, name with the
  tinted short suffix and status; the container every Pod shares (first app
  container by default); Follow new Pods (on by default).
- At most eight Pods stream, ready ones first. A larger workload says
  `8 of 12 Pods` in warning ink; the menu caption says `8 of 12 streamed`, and
  checking a ninth needs one unchecked first.
- Following re-reads the workload's Pods on a bounded cadence. A new Pod joins
  (`<pod> started`); a deleted one leaves (`<pod> deleted`) and its lines stay.
- A checked Pod's live stream that ends while the Pod is present (a container
  restart) starts again after 1 s, 2 s, 5 s, 10 s and 30 s, then every 30 s
  while the container may run again (a crash loop keeps being followed); new
  lines reset the wait, and a changed Pod status retries at once. A stream
  that fails five restarts in a row is left (a changed Pod status tries once
  more). Lines
  already kept are not repeated; the first new one is preceded by
  `<pod> restarted`. Unchecked or deleted Pods, containers that will not run
  again, Stop, a new session, Previous and time windows do not restart.
- Markers (workload and single-Pod sessions) sit in the reader at their time,
  between the lines around it: one Editor row with the Pod name in its tint (a
  single Pod's in the first tint; combined containers name `pod/container`),
  the verb in muted ink and a faint rule to the edge. They are drawn in space
  the page leaves, never text: selection, copy and export skip them. A page
  shows the markers that fall within it (a newest page also those after its
  last line); Only shows that Pod's.
  VoiceOver reaches each as static text (`<pod> <verb>`, its row's frame)
  among the reader's children at its place, and through the reader's
  "Pod changes" rotor.

**Reading.**
- While lines arrive, the reader shows a new page at most five times a second;
  controls, search and follow answer on the next update.
- Structured is the default mode. Recognised Rails/Ruby Logger and JSON records
  use one compact timestamp, an explicit coloured level and the message. Leading
  plain levels and recognised Redis prefixes use the same level lane.
- Request IDs, PID and JSON fields stay copyable in quieter ink. Unknown messages
  stay literal. Structured rows have no record-ID gutter.
- Raw preserves the source layout. Retained data and export are never changed.
- The Editor measures each metadata prefix so wrapped lines align with the message
  lane, bounded to half the reader width.
- Level colours: informational uses code ink, warning uses warning, error and
  fatal use danger, debug, trace and secondary metadata use muted. Unknown prose
  is neutral.
- Selection and copy are native. A selection freezes its displayed page while
  bounded ingestion continues.

**Display.** Compact left-aligned Wrap and Timeline checkboxes, Structured/Raw
segments and Off/UTC/Local timestamp segments. Timeline is off initially;
enabling it in a dock raises the dock to a useful minimum height.

**Time.**
- Finite recent lookbacks through 24h, and explicit date/time entry in Local or
  UTC (an explicit offset overrides it).
- Jump in loaded logs (Enter) and Load from time. Invalid or ambiguous local
  times stay in the form with recovery text.
- A time request keeps the original connection, Pod UID, container and instance,
  and cancels the previous request.
- Loading history replaces the buffer. Live tail returns to the live request.
- A containing-second server request plus exact local filtering keeps fractional
  start precision.

**Timeline.**
- The histogram counts only loaded, matching, timestamped records. Coverage and
  the unknown-timestamp count are explicit. Empty bins have no bars.
- Clicking a non-empty bin jumps to its first matching instant.
- Full loaded coverage is also shown in Time when the histogram is hidden.
- A selected interval never claims archive or complete server history.

**Footer and text.**
- A compact footer carries stream state, displayed record range, loaded count,
  non-zero unread or selection state, and Older/Newer/Latest.
- When all retained lines are shown, the status line says so instead of leaving
  Older and Newer dimmed without a reason.
- A finished stream says it is at its end instead of offering to pause.
- Reader text contains only source records and explicit per-record truncation
  disclosures. Loss, byte limits, invalid filters and navigation misses stay
  outside the selectable text.

**Defaults.** Settings › Shell & logs sets whether logs start unwrapped and
whether timestamps are hidden by default.

## Shells

**Pane.**
- Shell from a Pod row or container heading opens directly in the resizable
  bottom utility pane, an inset raised card, collapsed or expanded. No tutorial
  or setup page.
- A 40pt toolbar names the Pod and its original cluster / namespace, then the
  container and shell selectors, lifecycle state, Expand/Collapse and Close. The
  container picker sizes to its name, up to 320pt.
- Expand/Collapse keeps the worker and output. The work tab reopens the same
  session expanded; ordinary browsing collapses it.
- Close ends the transport and removes that session, including the last shell.

**Sessions.**
- A fresh inventory selects a running annotated default container, otherwise a
  running regular container, then an available running init or ephemeral
  container.
- Auto runs one fixed `/bin/sh -c` bootstrap that finds Bash, Ash or Sh and
  `exec`s the first available. Settings › Shell & logs sets the default shell
  (Auto, Bash, Ash, Sh) and the terminal text size (12, 13, 15).
- A shell's exit never launches another. A shell that exits cleanly (`exit`,
  Ctrl-D, status 0) closes its session and tab, like Close; an unsuccessful exit
  stays with its status, output and Retry. Transport failures never retry; Retry
  is explicit. Changing shell or container creates a separate captured session.
- At most four sessions. Each keeps its original connection, Pod UID and
  container through browsing changes and window hiding.
- Output cannot rename target chrome or access the clipboard.

**Ending a running shell.**
- The workspace asks in the app: a confirmation drawn in the frame of the key,
  under the tab strip, with no system sheet, dimmed window or animation.
- Return or ⌘W again ends the session; Esc or Cancel keeps it. The terminal keeps
  the keyboard, because the confirmation's keys are native bindings that outrank
  the workspace's own.
- When the remote side does not confirm its exit within the grace period, the
  message strip says: "The shell on ‹Pod› closed without confirming its exit.
  Anything it started may still be running."

**Input.**
- Input belongs only to the visible, running terminal while it has native focus.
  Tab and Escape reach the remote program.
- ⌘Escape focuses the toolbar. ⌘W from the terminal closes its session.
- Native text input keeps composition local until commit. Raw printable repeats
  in the terminal bypass the macOS press-and-hold picker without changing
  ordinary fields or system defaults. Special-key bindings accept native repeats.
- Terminal text uses code typography and program-requested ANSI colours.

**Output.** The worker publishes at once when nothing was published in the last
frame and coalesces bursts to one publish per frame. Each publish wakes the view
directly, with no polling timer. Shell metadata reaches TSX only when it changes.

**Attach.** `kubectl attach -i` in the same pane and work-tab model.
- Attach sits beside Shell on the inspector's container row, the resource tab's
  container heading and the Pods row menu. It appears only for a container whose
  spec has `stdin: true` (the row menu: when a running container has it), and is
  disabled while the container is not running.
- The tab reads "Attach · ‹Pod›". The toolbar names the container (a choice of
  running stdin containers) and target as Shell does; there is no shell picker.
  It shows "Attached", then "Detached" once ended, or "Pod replaced".
- It runs no command and Ctrl-C goes to the process. Stop detaches: the stream
  closes with no interrupt, end of input or closed stdin, and the tab stays with
  Reattach. Close and ⌘W detach without asking.
- A container with `tty: true` gets the terminal with resize. Without a TTY it is
  a line stream in the same pane: input is edited and echoed locally and sent a
  line at a time, output newlines start a row, and no size is sent.
- The session keeps its original cluster, Pod UID and container; a replaced Pod
  ends it. Each Attach is its own session.

## GitOps

Argo CD Applications (`argoproj.io`) and Flux Kustomizations, HelmReleases,
GitRepositories, OCIRepositories, HelmRepositories and Buckets
(`*.toolkit.fluxcd.io`) are generic custom-resource lists with their own status.

**Rows.**
- Argo CD: Status is `status.health.status` (Degraded reads Unhealthy; Missing
  and Suspended keep their names). Details reads "Synced · <short revision>",
  "OutOfSync · …", "Syncing · …" or "Sync failed · …".
- Flux: Status follows the Ready condition (True Healthy, False Unhealthy,
  Unknown or Reconciling Progressing); `spec.suspend` reads Suspended. Details
  reads "<revision> · <Ready message, first sentence>" or "Suspended".
- A Git SHA shows 7 characters; a Flux `<ref>@sha1:<sha>` keeps its ref.

**Inspector Overview.** The status pill repeats the row's health. Then:
- Sync (Argo CD): Sync, Health, Revision (full, selectable), Target revision,
  Operation (phase and first sentence of its message) and Last sync.
- Reconciliation (Flux): Ready (status and reason), Revision, Suspended,
  Reconciling (only while true) and Last reconcile.
- The printer columns these repeat are dropped; Conditions follow as usual.
- Managed resources, from Argo CD's `status.resources` or Flux's inventory:
  "Kind / name" buttons with namespace and Argo CD's per-resource sync and
  health. Pressing one reads its current UID on the same connection and opens
  it, like Related. A kind the cluster does not serve stays disabled with "Not
  served by this cluster". At most 500 are listed; more reads "First 500 of N".

**Actions.** In the row menu and the header's Resource actions, through the
shared reviewed dialog:
- Argo CD: Sync… (option Prune, off; the Application's own target revision) and
  Refresh… (option Hard refresh).
- Flux: Reconcile…, and Suspend… or Resume… following the row's current state.
- Review prepares the UID- and resourceVersion-tested JSON patch and dry-runs
  it; the review shows its summary ("Request Argo CD sync · Prune"). The primary
  is Sync, Refresh, Reconcile, Suspend or Resume, and submits once. A failure keeps the dialog with the reason and
  offers no second submit.

## Helm releases

A sidebar item after All resource types opens a page (not a tab), like Forwards.
Its count is the number of failed releases, in the danger tone, when there are any.

**First use.** Helm runs only after approval: the page shows the binary it found
(Homebrew, `/usr/local/bin` or `/usr/bin`) with its SHA-256 and a Use Helm button.
The approval is kept beside the settings; a changed file asks again. Without a
binary the page says where it looked and offers Look again.

**List.** Releases in the Pods and Deployments scope when it is one namespace,
else in all namespaces: name, namespace (all namespaces only), chart, app
version, revision, status pill and updated. A failed refresh keeps the rows and
says so above them.

**Inspector.** A 480pt panel beside the list with Overview, Values, History and
Manifest tabs; nothing loads until its tab opens.
- Overview: status, revision, chart, app version, updated, first deployed and
  description, then the release notes, then Roll back… and Uninstall….
- Values: User-supplied or All values. Keys that look secret (password, token,
  secret, key, credential) read ••••• until Show values; showing resets with
  the release. A sensitive key hides its entire mapping or sequence. Manifest
  masks Kubernetes Secret values and drops last-applied annotations, including
  in resource lists. Unreadable manifests stay hidden.
- History: newest first; every revision but the current one has Roll back.

**Changes.** A card at the top of the inspector reviews one change before a
single submit:
- Roll back states the revision it leaves and the one it restores (chart and app
  version) and the revision Helm will record. Its primary is Roll back.
- Uninstall lists what it deletes by kind and count, with Delete history (the
  default) or Keep history. Its destructive button names the release.
- Both actions show the live-to-admitted object diff and pin chart members by
  UID and version. An existing object must carry Helm's managed-by label
  and the release's name and namespace annotations before it can be reviewed.
  A changed target needs a fresh review. Release hooks for
  the requested rollback or delete event that require a separate write sequence
  prevent submission.
- A failure keeps the card with the reason and is never resubmitted.

**Install and upgrade.** Install chart… in the page header (enabled while Helm
is approved and listing) opens a 680pt sheet, the shared dialog sheet (14pt corners, hairline border,
soft shadow). Title "Install chart", the connection
name below it, then three step pills: 1. Chart, 2. Release & values, 3. Review.
Cancel closes it; Back returns a step; one primary advances.
- Chart: a segmented control, Repositories | OCI reference | Local package.
  - Repositories: Search charts, then results as `repo/chart`, a one-line
    description, chart version and app version (at most 200 charts; "First 200
    charts" when there are more). Choosing one enables Version, its versions
    newest first.
  - OCI reference: an `oci://…` reference and a version, with a quiet Sign in…
    beside them. Under them one line, "Registries:", names each registry signed
    in to with Sign out.
  - Local package: Choose file… picks a `.tgz`; its path shows beside it.
  - Continue pulls or imports the chart off the UI thread ("Pulling chart…").
- Release & values: Release name (defaults to the chart's name) and Namespace
  (the list's namespace, else `default`), checked as Helm checks them; the
  chart's default values (`helm show values`) in the native editor, at most
  1 MiB. Review install runs the server dry run; a failure stays on this step
  with Helm's reason.
- Review: chart and version, app version, a 12-character SHA-256, "<release> in
  <namespace> on <connection>", the Kubernetes admission result, resource
  counts, a field-level diff of live and admitted resources, and chart notes.
  Secret and ConfigMap values are masked. A changed render requires a fresh
  review, as does a write to an object whose live identity or version changed.
  The primary reads "Install <release> on <connection>" and submits once. A
  failure keeps the sheet open with the reason and "It was not resubmitted". Success closes the sheet,
  lists again and opens the new release.

Upgrade… in the inspector's Overview, before Roll back…, opens the same sheet
titled "Upgrade <release>". Step 1 searches for the release's chart by name and
chooses its newest version; when no repository has it, the sheet opens on OCI
reference. Values start from the release's user-supplied values. The editor
masks sensitive fields and masks an entire sequence if an entry has a sensitive
field. Unrelated edits preserve the original hidden values. Show sensitive
values allows editing those fields. Hide sensitive values masks them again.
Name and namespace are fixed. Review states Chart and App version as from → to, and the
primary reads "Upgrade <release> on <connection>".

**Repositories.** Under the search results one line lists the repository names,
with Manage… and Update. Manage… opens a small list: each repository's name and
URL with Remove, and Repository name, Repository URL (`https://`) and Add. Adding
fetches the repository's index; changed repositories search again. Repositories
live in Kithscope's private Helm configuration for the connection (never the user's
own `repositories.yaml`). Their names and URLs, never credentials, are kept
beside the settings (`helm-repositories.json`) and added back when Helm starts.

**Registry sign-in.** When Continue's OCI pull is refused for credentials
(Helm's status phrases: 401/403, unauthorized, basic credential not found,
requested access to the resource is denied, authentication required; never a
word of the echoed reference or a local error), Helm's reason shows with "Sign
in to <host>", the host from `oci://host[:port]/…` in lower case; pulls send
the host in lower case too, as Helm matches credentials by exact host. That control, or Sign
in…, opens a card in the chart step (no new window): Registry (prefilled,
editable), Username, Password, Cancel and Sign in ("Signing in…" while Helm
runs, off the UI thread). Continue waits while the card is open. The password is
a native masked field owned by Rust: it never enters QuickJS, goes to Helm on
standard input, and is overwritten once Helm has read it; the field is empty
after every attempt. A failure keeps the card with Helm's reason, the password
masked should it appear. Success closes the card, lists the registry, and pulls
again when a refused pull asked and the reference and version are still the
refused ones (otherwise Continue pulls). Helm keeps the credentials in the connection's
private Helm workspace (`registry.json`, mode 0600, in a 0700 directory, removed
when Helm stops for the connection); signing in lasts for that connection's
Helm session. "Registries:" names hosts (Docker Hub's key
`https://index.docker.io/v1/` as docker.io); Sign out runs `helm registry
logout` for each of Helm's keys for that host (`docker.io` for Docker Hub's,
any other key exactly as Helm wrote it).

## One cluster at a time

The workspace browses one connection at a time; the sidebar's connection card
switches it. Lists, Overview and actions never span clusters.

## Port forwarding

Forwards start where the resource is, never on a page of their own.

**Ports in place.**
- Each declared TCP port in a Pod, Deployment, StatefulSet or Service inspector,
  and in a resource tab's containers, is a row with Forward, and ⌄ to choose the
  local port: one split control, a hairline between the two in one outline. A
  tab forwards on its own retained connection and target.
- UDP ports are not offered.
- While a port forwards, its row shows the address (opens it in the browser), the
  connection count, Copy and Stop.
- A failure stays on the row in the danger tone, in Kubernetes terms.

**Local ports.** Forward uses the remote port, or a free one when that is taken.
A port the user chose is never replaced; a busy one is refused in place.

**Keyboard.** ⌥⌘F puts the visible Ports under the keyboard: ↑↓ choose, Return
forwards, Esc returns to the list. The header names those keys while the mode
lasts. The row menu's "Forward port…" opens the inspector in this mode.

**Replaced Pods.** A replaced Pod stops its forward, which says so. Nothing
follows the new Pod; starting again is explicit.

**Forwards page.**
- A page like Settings, opened from the sidebar footer item. The item appears
  once forwards exist and shows the running count with a success dot, or a danger
  dot when a forward failed.
- Running forwards show address, target, via Pod, cluster and namespace,
  connections, Copy and Stop. Failed forwards offer Forward again and Remove.
  Recent forwards offer Start. A Recent forward saved by an earlier launch
  starts only while its own connection (kubeconfig and context) is live; until
  then Start is disabled. It finds the resource again by name, and says so in
  the row when it is gone.
- Stop all appears when more than one forward runs. The page has no New button.

**Bounds.** At most 8 forwards. Each binds loopback only and allows 8
connections. Recent keeps 8, saved beside the settings (`forwards.json`);
forwards running at quit come back in Recent.

## Settings

**Page.**
- ⌘, or Settings opens a utility page with its own sidebar. The workspace
  tabs and navigation stay out of the focus order. Close settings or ⌘W
  returns to the previous surface. Clusters goes directly to the library.
- Keep the selected section and unfinished connection fields across visits.
  Preferences update in place without replaying a page entrance.
- Group Connections, Appearance and Shell & logs under Preferences. Group
  Help and About under Kithscope. A single header carries the 24pt section
  title and close control. The content column is at most 868pt wide.

**Appearance.**
- Color mode: one row with three 80pt tiles (System, Light, Dark).
- Theme: the current theme's name, and every theme the mode supports as a chip,
  named on hover.
- Customize colors: one row ("Edit…") that opens the colour rows in place and
  names the mode it edits. It opens by itself when the mode already has custom
  colours. Each colour row opens a native ColorPicker popover with area, hue, hex
  field, Apply and Use theme color. Reset colors clears the mode's overrides.
- Window: Reduce transparency, Reduce motion.
- With colours closed, the section fits without scrolling.

**Shell & logs.** Default shell, terminal text size, Terminal (Open Terminal's
app), and the two log defaults. Terminal is a select: "Automatic (‹app›)", named
once detection finishes off the UI thread, then each installed supported
terminal. A saved choice that is no longer installed shows and acts as
Automatic.

**Connections.**
- Keep both add actions in the header. Group cloud targets by account, then
  show kubeconfig sources and trusted commands. Expand a source to view its
  contexts. File paths abbreviate the home directory. Reload reads the file
  again. Remove forgets it locally and leaves its contents unchanged.
- Only Use ~/.kube/config opts in to the default path. A typed path has its
  own Add action. Larger collections offer Find a context.
- A row offers Connect or Disconnect, plus Edit. Show file read errors and
  certificate warnings near the affected source.
- Detail line: the context when it differs from the name (not for EKS ARNs),
  the namespace when one is set, region and account for an EKS ARN or else the
  API server's host and port, and the credential plugin's command with up to
  two positional words ("aws eks get-token"). Flag values are never shown.
- A certificate user whose client certificate expires within a week, or has
  expired, shows a caption line in warning colour under it: "Certificate
  expires in 5 h", "… in 3 days", "Certificate expired 2026-11-19" (temporary
  ACK kubeconfigs last 30 minutes to 3 days). Only the certificate is read,
  never the key, when the file is read.
- Name: the user's name for it, else the EKS ARN's cluster, the GKE context's
  cluster, or the context.
- Edit opens a sheet with name, initial namespace and usage history.
  Hide moves a file context under the hidden count. Show reverses it.
  Removing a saved cloud connection requires confirmation.
- **Flavour badges.** Text in a provider tint, never a logo: EKS, AKS, GKE,
  ACK, TKE, DO, LKE, OKE, OCP, and kind, k3d, mini, DD, RD, Orb for local
  clusters. Read from the kubeconfig (API host suffix, credential plugin,
  well-known context names such as TKE's `cls-…`) and, after a connection,
  from the server's version (as `-aliyun`, `-tke.`, `-eks-`, `-gke.`), which is
  remembered for that context.
- A context that signs in through a credential plugin (`exec`) shows a review
  sheet over the current page before the plugin first runs: its flavour tile,
  "Allow credential plugin?", the connection's name and context, API server, then Command
  (resolved path), Arguments (values after token, password, secret, key or
  credential flags read "•••") and Environment (names only), in code type where
  literal. "Remember for this command" (on by default) keeps the approval
  bound to the executable's digest, arguments, environment and cluster
  transport, including CA bytes and effective proxy (ADR 0011); a
  remembered plugin connects without the sheet until any of them change.
  Allow and connect is primary; Cancel leaves the connection disconnected.
  Trusted commands offers Review, Forget and Forget all. A plugin with `interactiveMode: Always` reads Allow
  and sign in instead, and connects only once the sign-in sheet succeeds.
- **Sign-in sheet.** One modal sheet at a time on the popover surface: 520pt
  wide, 14pt radius, hairline border, soft shadow, like the other dialogs.
  Title "Sign in to ‹saved connection name›"; subtitle the executable's file
  name and first subcommand, past leading options and their values, in code
  type ("kubelogin · get-token", "aws · eks").
  - While the running command's output since the last answer names an https
    URL, a raised card reads
    "Open this page and enter the code" ("Open this page" without a code): the
    code (`K7Q4-9XWD`, or the token after "code") large in monospace, the URL
    in small monospace, then a compact row. Copy code and open is primary: it
    copies the code and opens the page (http/https only). Copy link and Copy
    code are compact outlined. Without a code, Open is primary.
  - The raw output (the plugin's stderr; a provider sign-in's stdout and
    stderr; the newest 16 KiB and 200 lines), wrapping and selectable, in a
    muted code block. Once a URL or code was found it folds behind a compact
    Show output / Hide output control; otherwise it shows directly.
  - While the plugin runs: a masked single-line field and Send, which writes
    the line and a newline to the plugin's stdin. The field's accessible name
    is the question waiting for its answer, else "Sign-in input". The typed
    text stays in Rust and is never shown, logged or kept; Send adds the newline a terminal would echo, so the next
    output starts its own line. A question still waiting for its answer
    (a last line ending in ":" or "?") shows as asked in the output: a URL in
    it, or a bracketed default `[https://…]` anywhere, is not the sign-in
    page. A question after a device code is the next step (the code is
    entered in the browser): the card leaves while it asks; a page with no
    code (gcloud's "Enter authorization code:") stays. A provider sign-in
    has no field, except `aliyun
    configure` and `oci session authenticate`, which may ask for values (Send
    with nothing typed keeps the default in brackets).
  - While anything runs: a quiet waiting line with a short indeterminate bar,
    "Waiting for the browser…" once a URL was found, else "Waiting for
    ‹executable›…".
  - Cancel kills the command and closes; nothing connects. Success closes the
    sheet and the connection's lists load again. A failure reads "Sign-in
    failed: ‹first line›" with Cancel and Try again. A command still running
    after 10 minutes is stopped: "Stopped ‹executable› after 10 minutes
    without finishing." with Try again. The URL card leaves with it.
  - **Provider recovery.** A failed plugin of a known provider (`aws eks
    get-token`, Azure `kubelogin`, `gke-gcloud-auth-plugin`, `oci ce cluster
    generate-token`, `doctl … exec-credential`, `tsh kube credentials`,
    int128 `kubelogin`/Pinniped, `rancher token`, `ack-ram-tool
    credential-plugin`, `tke-cam-tool exec-cred`) names the provider, its
    profile or context when the plugin sets one, and the failure: "Sign-in
    failed: AWS profile ‹p›: SSO session expired.", "Azure: Not signed in.",
    "DigitalOcean context ‹c›: Not signed in.". The failures are SSO session
    expired (Alibaba: CloudSSO sign-in expired), Login session expired
    (Alibaba: OAuth sign-in expired), Sign-in expired, Not signed in, Sign-in
    required, MFA required, No credentials, Not in the config,
    credential_process failed, Credentials expired, Credentials invalid,
    ‹az|gcloud› not found, Application default credentials missing, TLS
    verification failed, Cannot reach ‹provider›, and EKS rejected the token
    (`aws eks get-token` signs locally, so expired keys surface as a 401). A
    plugin stopped at its 30-second limit while it waited for a device code
    or browser reads Sign-in required.
  - When a provider command can fix it, a raised card shows the exact command
    in monospace: `aws sso login --profile ‹p›`; `aws login --profile ‹p›
    --region ‹r›`; `aws sts get-caller-identity --output json --profile ‹p›
    --region ‹r›` for a rejected token; `az login [--tenant ‹t›]` for Azure's
    `azurecli` mode; `gcloud auth login`, or `gcloud auth application-default
    login` for a plugin on application default credentials (gcloud beside the
    plugin, else found); `oci session authenticate
    --profile-name ‹p› --region ‹r›`; `tsh login --proxy=‹proxy›`; `aliyun
    configure --mode CloudSSO|OAuth --profile ‹p›` or `aliyun configure sso
    login --profile ‹p›`; `tccli auth login --profile ‹p›` or `tccli sso login
    --profile ‹token profile›`. A profile, tenant or other value is passed on
    only when a shell reads it the same (letters, digits and `._-@:/+=,%~`,
    no leading `-` or `@`); a named AWS profile that is not offers no command
    rather than the default profile's. Then "Environment: ‹names›" when the
    plugin configures any: all of it for the plugin's own CLI (`aws`, `oci`,
    `tsh`), only the provider's own settings and proxies for another
    (`AZURE_*`, `CLOUDSDK_*`, `ALIBABA_CLOUD_*`/`ALIYUN_*`, `TENCENTCLOUD_*`).
    A provider CLI that is missing adds its reason to the failure ("az was not
    found. Install it, then try again."). Then a Remember
    checkbox (hidden when already remembered). Sign in with ‹provider› or
    Check AWS credentials is primary and is the approval; Try again is not
    shown. A sign-in runs the command (the CLI opens the browser; its URL and
    code reach the card above as it prints them), then the plugin again. A
    check that AWS accepts reads "AWS accepts profile ‹p›." in body colour
    with the identity in the output and Try again; a failed check reads like
    any failure, and once a later check passes the plugin runs again.
  - A certificate-only user (no token, password or plugin as well) whose
    client certificate has expired connects as usual: the API server's 401
    then reads "Client certificate expired on ‹YYYY-MM-DD HH:MM› UTC."
    (managed clusters such as ACK and TKE hand out certificate kubeconfigs),
    so the server's clock decides, not the Mac's; a 401 after it expires
    mid-session reads the same.
  - Failures without a command or an interactive run (keys, config, a missing
    CLI, TLS, DigitalOcean's `doctl auth init`, a rejected token) add Open
    Terminal beside Try again: the connection's terminal, with the plugin's
    account exported (see Open Terminal). The sheet stays. It is offered only for
    the connected context's own sheet, never for one signing in to connect.
  - Switching or disconnecting the connection cancels it; late output from an
    old command is ignored.
- When a connection's requests fail authentication and its plugin can take
  input (`IfAvailable` or `Always`), the list's "authentication failed" notice
  has a Sign in button that opens the same sheet for that connection. A
  provider failure picks its own compact outlined buttons instead, whatever
  the plugin's mode: Sign in with ‹provider› and Try again when a provider
  command fixes it (with a remembered approval it runs at once; Try again is
  for a sign-in done in a shell); Check AWS credentials and Open Terminal (EKS
  rejected the token); Sign in (Sign-in required: the plugin's own device
  code or browser on the sheet); Enter MFA code (an AWS MFA role); Try again
  (Cannot reach ‹provider›); otherwise Open Terminal and Try again. Try again
  runs the plugin on the sheet even within its failure cooldown. The
  notice's Open Terminal is named "Open Terminal for sign-in" for VoiceOver,
  apart from the toolbar's.
  Overview's "Pods unavailable" notice carries the same buttons, since a new
  connection lands there.
  When the first answer of a plugin just approved or remembered for this
  connect needs a sign-in (Sign in with ‹provider›, or the plugin's own Sign
  in), that sheet opens by itself; its command still runs only on its own
  approval. Cancelled, the notice keeps the offer and the sheet does not open
  again until the next connect.
- Namespace choices that failed for a reason other than RBAC (Forbidden, Not
  found) load again as soon as a list reads again (Ready or Degraded), so a
  sign-in clears their notice; otherwise after 5 s, doubling to a minute, and
  never sooner than a 429 asks.
- An approval lasts for the app session unless remembered, and is bound to the
  exact plugin; a changed plugin asks again. A missing or unusable plugin
  reports in the page's status line.
- Usage history is set in the connection row's inline editor (Settings ›
  Connections): Auto, which names the Prometheus found
  (`monitoring/prometheus-operated:web`) or "None found", or Off. It is saved
  with that context's preferences.

**Help.** Help › Kithscope Help (⌘/) opens Settings › Help.
- Short task guides: connect, find a failing Pod, read logs, open a Pod shell,
  change a resource safely, access denied, other resource types. Each names the
  controls it uses in their exact words.
- Every keyboard shortcut follows.
- A search field filters guides and shortcuts, with Clear search and an empty
  result state.
- Help distinguishes local drafts, server dry-run validation and Apply.

**About.** Use Kithscope as the desktop application name. Settings › About uses a single
“About Kithscope” heading, installed version, author credit, and underlined
repository and license links. Mac builds with a configured updater also show
a manual check and share the title bar’s download and restart state.
The macOS application menu opens the standard About panel with the same credits.
On Linux and Windows, open About from the Settings sidebar.

**Mac installer.** An engraved lighthouse and nautical chart fill the Finder window.
Beneath the drag instruction, a dashed red route points from the app on the left
to Applications on the right. Both are ordinary Finder items with readable names.

## Keyboard and accessibility

- Controls with a shortcut name it in their tooltip (Settings, tab close) or
  placeholder (⌘K search).
- Tabs: ⌘1–⌘8 select by position in the strip, ⌘9 the last, ⌘⇧] and ⌘⇧[ the
  next and previous (wrapping).
- Inactive layers stay mounted to keep forms, drafts and scroll. Keep them out
  of the focus order and accessibility tree with `InertWhen` and
  `accessibilityElementsHidden`. Use `hidden` except for the native pane behind
  Overview, where `invisible` preserves the table viewport for the return trip.
- While an inspector is open, the row buttons it covers leave the focus order;
  the row menu and Shift-F10 still reach them. Zero-size menu anchors are never
  focus stops.
- Every focus stop has a label. Text inputs label their native field, not only
  the view around it (an Kithscope patch to the pinned NSH tree, recorded in
  `dependencies/nsh-0.10`). Sort buttons take their column's title
  (the same patch); column resize handles are hidden from assistive
  technologies. Exceptions: NSH DataTable's own Tab stop and its rows (read by
  their cell text).
- Static text keeps its content as its accessible value. Tests find such text by
  `test_id`, never by an accessibility label that VoiceOver would read instead.
- Status dots have text beside them or in the accessible name.
- Marked IME text never filters a list; committed text does.

## Motion

| Surface | Enter | Exit | Travel | Reduce Motion |
|---|---|---|---|---|
| Inspector (native and generic) | 180 ms ease-out opacity, spring travel | 100 ms ease-in | 16pt from the trailing edge | immediate |
| Log dock | 180 ms ease-out opacity, spring travel | 100 ms ease-in | 8pt rise | immediate |
| Edit page | 160 ms ease-out opacity, spring travel | 100 ms ease-in | 6pt | immediate |
| Menus and popups | 120 ms fade | 100 ms fade | 3pt | immediate |
| Controls (hover, press colour) | 120 ms | 120 ms | none | none |
| Disclosure chevron | 150 ms rotate | 150 ms | 90° | none |
| Settings section | 120 ms fade | none | none | none |
| Work tab pill | native spring (280 ms response, damping 0.85); placed at once on first show and on re-layout | — | to the new tab, width with it | drawn on the selected tab |
| Section underline | native spring (280 ms response, damping 0.85) on a selection change; placed at once on first show and on re-layout | — | to the new item, width with it | drawn on the selected item |
| Pods switch thumb | 300 ms spring-like slide | — | to the new item; width follows | snap |
| Scope change | none: rows stay at full strength; accent line while refreshing | none | none | none |
| Row status change | tone wash 16% → 10% → 5%, about 1.8 s | — | none | not shown |
| Shell end confirmation | none | none | none | none |
| Opening and closing work tabs (the pill travels as above), watch refresh, sorting, paging | none | none | none | none |

- Durations and travel are named once: `presentation::motion` and TSX `motion`.
- The surface spring is lightly underdamped (stiffness 260, damping 24).
- Inspectors keep their presentation through the 100 ms exit but become
  inaccessible and non-interactive immediately. Outside menu clicks and editor
  dismissal stay immediate. Reopening never exposes an obsolete exiting surface.
- Reduce motion's own switch animates both ways. The sidebar reads Reduce motion
  untracked for its groups' reveal, so changing it does not replay open groups.

## Copy

- Users know Kubernetes. Text appears only where it changes what the user can
  do, or for denied, truncated, stale or failed data.
- No explanatory or disclaimer notes, restating captions or tooltips, or section
  introductions.
- Status and unavailable values read as words ("Unknown", "Count unknown"),
  never colour alone. A loading count shows no badge rather than "Loading".
- Failures use Kubernetes terms.

## Verification boundary

- NSH component tests prove event, state and lifetime contracts. They do not
  prove native appearance, native selection, physical IME, spoken VoiceOver or
  presentation performance.
- `native/tools/packaged-capture` inspects the real accessibility tree and Tab order in
  process (`ax`, `focus`) and drives composition through `NSTextInputClient`
  (`ime`, `imecommit`). `clickburst` timelines are measured samples, never
  presented-frame performance.
- Review packaged builds at 1280×720 and 1440×900, light and dark: Settings and
  Connections, investigation, inspector and full page, YAML review and recovery,
  dock and tab logs, shells and forwards.
- Spoken VoiceOver, a physical input method with its candidate window, held-key
  timing, emoji grapheme widths, full terminal conformance and presented-frame
  performance need separate real-platform checks.
- Motion values are authored settings, not measurements.
