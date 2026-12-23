# Packaged-app capture (development only)

Verifies a packaged Kithscope app natively when the session has no Screen
Recording or Accessibility permission. A small library is injected into a
**diagnostic copy** of the package with `DYLD_INSERT_LIBRARIES`. It acts on the
app's own window in process, as NSH's `nsh test --target macos` agent does:

- pictures through `cacheDisplayInRect:` (real AppKit rendering of the real
  view tree; no window frame, and compositor-only effects such as the panel
  shadow may be missing);
- mouse and key events posted to this process only;
- `clickburst` samples a pixel patch about every 8 ms after a click, measuring
  animation timelines in process (not compositor presentation timing);
  `axburst LABEL|[@]X Y W H N` does the same after clicking an element by its
  accessibility label, sampling a rectangle (`@`: offset from the click).

The executable bytes are not changed and the library is never part of a
package. The script refuses anything but a diagnostic copy (`local.kithscope.ui-fixtures.*`,
ad-hoc signed without hardened runtime) and an explicit synthetic settings file.
It never activates the app unless you send `activate`. When the window is not
key, send keyboard shortcuts with `appkey`.

For a background test on a second monitor, first verify it is connected
and not mirrored, then add `--external-display` to `capture launch`.
Check `display` for `external=true active=false visible=true` before
sending events. For an open NSH Select panel, use `popup display`,
`popup shot NAME`, `popup ax NAME` and `popup clickax LABEL`. These target
only the diagnostic process's visible NSH popup. NSH falls back to the primary display if the second is lost.

```sh
python3 native/tools/visual-review/prepare-fixture-app.py \
  --package native/artifacts/CANDIDATE --output native/artifacts/CANDIDATE-diagnostic
python3 native/tools/visual-review/visual-fixture-owners.py \
  --output native/artifacts/FIXTURE --seconds 1200          # explicit loopback fixture
native/tools/packaged-capture/capture build
native/tools/packaged-capture/capture launch \
  --app "native/artifacts/CANDIDATE-diagnostic/Kithscope UI Fixtures.app" \
  --settings /path/to/synthetic-settings.json --out /tmp/capture-run
native/tools/packaged-capture/capture send --out /tmp/capture-run \
  "reopen" "resize 1440 900" "click 108 60" "wait 0.8" "shot start"
native/tools/packaged-capture/capture stop --out /tmp/capture-run
```

Coordinates are window content points from the top left. Pictures are written
as `NAME.png` at the backing scale. The command list is documented at the top
of `src/lib.rs`. Stop the fixture and the app when done.
