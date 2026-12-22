//! Used from build scripts: compiles a program's UI with the shared widgets
//! (`import { .. } from "@rde/widgets.slint"`) and the translations in `lang/`.

use std::path::{Path, PathBuf};
use std::{env, fs};

pub fn compile(ui: &str) {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let translations = here.join("../../lang");
    println!("cargo::rerun-if-changed={}", translations.display());

    // Slint wants <lang>/LC_MESSAGES/<package>.po. We keep one file per language,
    // so translators see each phrase once and adding a language is one new file.
    let package = env::var("CARGO_PKG_NAME").unwrap();
    let bundle = PathBuf::from(env::var("OUT_DIR").unwrap()).join("lang");
    let _ = fs::remove_dir_all(&bundle);
    fs::create_dir_all(&bundle).unwrap();
    for entry in fs::read_dir(&translations).unwrap().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "po") {
            let dir = bundle.join(path.file_stem().unwrap()).join("LC_MESSAGES");
            fs::create_dir_all(&dir).unwrap();
            fs::copy(&path, dir.join(format!("{package}.po"))).unwrap();
        }
    }

    let config = slint_build::CompilerConfiguration::new()
        .with_edition((1, 19))
        .with_library_paths([("rde".to_string(), here.join("ui"))].into())
        .with_default_translation_context(slint_build::DefaultTranslationContext::None)
        .with_bundled_translations(bundle);
    slint_build::compile_with_config(ui, config).unwrap();
}
