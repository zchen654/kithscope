# Resource ages and Deployment scaling

Visible resource lists advance Age every second for the first minute using the creation timestamp already held. Retained Pod and Deployment tabs update their Age tile independently of the rest of the inspection. Older resources retain their existing display precision.

The Deployment scale sheet shows the current desired count alongside the editable target, stepper and slider. Back keeps the entered count and discards the previous dry-run. Submitting a revised count requires a fresh server dry-run and one explicit confirmation.

Mounted synthetic tests covered the pointer and keyboard slider, direct entry, returning from review, the revised dry-run payload, a single write and dismissal. A custom resource aged by one second without another list request. CronJob and Pod rows and a retained Pod tab advanced from held data. The offline UI build and workspace Clippy with warnings treated as errors passed.

The final locked offline workspace run passed all 980 enabled tests, with 55 ignored. An earlier run exposed a Deployment summary test whose synthetic creation time had saturated to zero. It now uses an explicit nonzero fixture time, with separate coverage for missing timestamps and the Unix epoch. A credential-notice test also failed in that earlier run and passed in the final suite.

A diagnostic copy of the audited macOS package showed a synthetic Deployment at 4s, 5s, 6s and 7s with the same Deployment request count at both ends. Clicking + changed the sheet’s text field and native slider from 1 to 2. The application package passed the source and bundle audit at code commit 5e8bdea. Real clusters were outside this check.
