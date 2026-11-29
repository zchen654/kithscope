# Deployment scale

The Scale sheet opens at the current desired replica count. The number stays
editable, and the − and + buttons change it by one within Kubernetes' replica
limits. Review becomes available when the count is valid and has changed.
Kubernetes acceptance closes the sheet and triggers the existing resource
refresh. Failed and uncertain submissions remain visible for inspection.

Mounted NSH tests against the synthetic TLS API checked the stepper at zero
and at the upper limit, direct input, one server dry-run before one write,
automatic dismissal on acceptance, refusal after a UID change, and an unknown
write outcome without a retry. The offline TSX build and workspace Clippy
with warnings treated as errors passed. Native Finder-launched interaction
was not exercised.

The locked offline release app run passed 587 tests and failed two unrelated
UI tests (workload event selection and log-reader lifetime). Both passed on
a serial rerun. The core and Kubernetes release suites passed all 389 enabled
tests. Two earlier debug workspace runs each had four failures outside the
scale flow. The scale regressions passed in both profiles.
