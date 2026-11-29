fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui");
    std::fs::create_dir_all(root.join(".nsh"))?;
    let sets = vec![
        kithscope_app::tsx::base_registry(),
        kithscope_app::tsx::registry(),
    ];
    let undocumented = sets
        .iter()
        .flat_map(|set| set.undocumented())
        .collect::<Vec<_>>();
    if !undocumented.is_empty() {
        return Err(format!("Undocumented native exports: {}", undocumented.join(", ")).into());
    }
    let description = nsh_core::element::description::Description::of(&sets);
    std::fs::write(
        root.join(".nsh/native-description.json"),
        description.to_json(),
    )?;
    Ok(())
}
