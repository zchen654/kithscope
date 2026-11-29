//! Opt-in engine tracing only. Native presentation and input timings are separate.
struct EngineLogger;
impl log::Log for EngineLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.target() == "nsh::perf" && metadata.level() <= log::Level::Info
    }
    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("NSH_PERF {}", record.args());
        }
    }
    fn flush(&self) {}
}
static LOGGER: EngineLogger = EngineLogger;
pub fn install() -> Result<(), Box<dyn std::error::Error>> {
    log::set_logger(&LOGGER).map_err(|_| "engine logger was already initialized")?;
    log::set_max_level(log::LevelFilter::Info);
    Ok(())
}
