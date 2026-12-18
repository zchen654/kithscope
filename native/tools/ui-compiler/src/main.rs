fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui");
    let text = std::fs::read_to_string(root.join(".nsh/native-description.json"))?;
    let sets = nsh_core::element::description::Description::from_json(&text)?.sets;
    let bundle = nsh_bundler::bundle(&nsh_bundler::BundleOptions {
        entry: root.join("Workspace.tsx"),
        minify: true,
        split: false,
        ui_sets: sets.clone(),
        ..Default::default()
    })?;
    assert!(
        bundle.chunks.is_empty(),
        "embedded workspace must be one bytecode module"
    );
    let js = bundle.code;
    let bytecode = nsh_js::compile_bytecode_with(&js, true, &sets)?;
    // The app embeds this file. Rewriting identical bytes forces a release relink.
    let output = root.join("Workspace.qbc");
    if std::fs::read(&output).ok().as_deref() != Some(bytecode.as_slice()) {
        std::fs::write(output, bytecode)?;
    }
    let mut definitions = nsh_js::type_definitions(&sets);
    definitions.extend(nsh_bundler::type_definitions());
    definitions.push((
        "nsh/tokens.d.ts".into(),
        nsh_bundler::tokens_declaration(&nsh_bundler::theme_tokens(&root)?),
    ));
    definitions.push((
        "nsh/translations.d.ts".into(),
        nsh_bundler::translations_declaration(&nsh_i18n::read_translations(&root)?),
    ));
    for (name, body) in definitions {
        let path = root.join(".nsh/types").join(&name);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, &body)?;
        if name == "kithscope/workspace.d.ts" {
            std::fs::write(
                root.join("native.d.ts"),
                body.replace("\"../nsh/types\"", "\"nsh\""),
            )?;
        }
    }
    std::fs::write(root.join(".nsh/tsconfig.json"), nsh_bundler::TSCONFIG_BASE)?;
    Ok(())
}
