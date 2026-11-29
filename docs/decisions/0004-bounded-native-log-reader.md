# ADR 0004: Bounded native log reader

Updated 29 November 2026. Implemented in `kithscope-app/src/log_reader.rs`.

The log dock and expanded tab share a read-only NSH Editor. A bounded native
comparison found that switching wrap off and back on in the stock Editor
moved the reader to another record. The application retains the logical UTF-16
character at the top, its intra-row offset and horizontal position. After a
change in wrap or dock size it restores that location against committed scroll
geometry. When a page shifts, a retained record ID identifies the same record.

The worker owns the retained stream, filters, search and export. The display
page is limited to 100 records and 32 KiB. A selection freezes the page and its
decorations while ingestion continues. Follow reveals the end, including the
last wrapped row. A source or explicit page reset clears selection and the old
anchor. The workspace validates reader events against the displayed revision
and current service request.

Display-only Editor rows place Pod changes among source records. Hanging
indents use the measured width of the structured prefix, up to half the reader
width. Copy and export contain source text. A small macOS accessibility
component exposes the “Pod changes” VoiceOver rotor. The earlier TextKit reader
is a development fixture used as a comparison in native Mac tests.

The platform-independent reader implementation has native verification on
macOS. Windows, Linux and spoken VoiceOver need separate runs.
