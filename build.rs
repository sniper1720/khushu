use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn has_tool(name: &str) -> bool {
    Command::new(name)
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn build_catalogs(locale_dir: &Path, require_merged_translations: bool) {
    let catalog_entries = fs::read_dir("po").unwrap_or_else(|error| {
        panic!("failed to read translation catalogs: {error}");
    });

    for catalog_entry in catalog_entries {
        let path = catalog_entry
            .unwrap_or_else(|error| {
                panic!("failed to read translation catalog entry: {error}");
            })
            .path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("po") {
            continue;
        }

        let catalog_stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_else(|| panic!("translation catalog has no UTF-8 name: {}", path.display()));
        let name_parts: Vec<&str> = catalog_stem.split('.').collect();
        let (domain, language) = match name_parts.as_slice() {
            [language] => ("khushu", *language),
            [domain, language] => (*domain, *language),
            _ => panic!("unexpected translation catalog name: {catalog_stem}"),
        };

        if language == "pot" || catalog_stem.ends_with(".pot") {
            continue;
        }

        let catalog_path = locale_dir
            .join(language)
            .join("LC_MESSAGES")
            .join(format!("{domain}.mo"));
        let requirement = if require_merged_translations && domain == "gtk40" {
            "1"
        } else {
            "0"
        };
        let status = Command::new("sh")
            .arg("po/build-catalog.sh")
            .arg(&path)
            .arg(domain)
            .arg(language)
            .arg(&catalog_path)
            .arg(requirement)
            .status()
            .unwrap_or_else(|error| {
                panic!("failed to run catalog builder for {domain}/{language}: {error}");
            });

        if !status.success() {
            panic!("catalog build failed for {domain}/{language}");
        }
    }
}

fn main() {
    println!("cargo::rerun-if-changed=data/");
    println!("cargo::rerun-if-changed=po/");
    for variable in [
        "KHUSHU_REQUIRE_MERGED_TRANSLATIONS",
        "LOCALEDIR",
        "SNAP",
        "SNAPCRAFT_GNOME_SDK",
    ] {
        println!("cargo::rerun-if-env-changed={variable}");
    }

    if !Path::new("data/khushu.gresource.xml").exists() {
        panic!(
            "CRITICAL: data/khushu.gresource.xml not found! Current dir: {:?}",
            env::current_dir()
        );
    }

    glib_build_tools::compile_resources(
        &["data"],
        "data/khushu.gresource.xml",
        "khushu-resources.gresource",
    );

    // Meson builds and installs catalogs. Direct Cargo builds generate them in OUT_DIR.
    if env::var_os("LOCALEDIR").is_some() {
        return;
    }

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    let locale_dir = out_dir.join("locale");
    fs::create_dir_all(&locale_dir).expect("failed to create the catalog output directory");
    println!("cargo::rustc-env=LOCALEDIR={}", locale_dir.display());

    let require_merged_translations =
        env::var("KHUSHU_REQUIRE_MERGED_TRANSLATIONS").is_ok_and(|value| value == "1");
    if !has_tool("msgfmt") {
        if require_merged_translations {
            panic!("merged translations require gettext, but msgfmt is missing");
        }
        println!(
            "cargo::warning=msgfmt not found. Is gettext installed? Skipping .po compilation."
        );
        return;
    }

    build_catalogs(&locale_dir, require_merged_translations);
}
