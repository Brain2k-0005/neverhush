fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        .with_bundled_translations("lang")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("compile the interface");

    // Icon and name of the program file. `app.ico` is rendered from `app.svg`, up to 24 pixels from `app-small.svg`.
    println!("cargo:rerun-if-changed=ui/icons/app.ico");
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon_with_id("ui/icons/app.ico", "1").set("ProductName", "Neverhush").set("FileDescription", "Neverhush");
    resource.compile().expect("embed the icon");
}
