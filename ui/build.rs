//! Turns `locales/vi.json` into the lookup `src/i18n.rs` includes.

use std::collections::BTreeMap;
use std::fmt::Write;

fn main() {
    let path = "../locales/vi.json";
    println!("cargo::rerun-if-changed={path}");
    let text = std::fs::read_to_string(path).expect("locales/vi.json");
    let pairs: BTreeMap<String, String> =
        serde_json::from_str(&text).expect("a flat object of strings");
    let mut out = String::from("fn vi(en: &str) -> Option<&'static str> {\n    Some(match en {\n");
    for (en, vi) in &pairs {
        writeln!(out, "        {en:?} => {vi:?},").unwrap();
    }
    out +=
        "        _ => return None,\n    })\n}\n#[cfg(test)]\nstatic PAIRS: &[(&str, &str)] = &[\n";
    for pair in &pairs {
        writeln!(out, "    {pair:?},").unwrap();
    }
    out += "];\n";
    let dir = std::env::var("OUT_DIR").expect("set by cargo");
    std::fs::write(format!("{dir}/vi.rs"), out).expect("write vi.rs");
}
