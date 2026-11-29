//! Per source file and per category: a reduction in one file cannot hide a
//! regression in another. Newly added files start at zero.
use regex::Regex;
use std::{collections::HashMap, fs, path::Path};

fn visit(root: &Path, directory: &Path, patterns: &[Regex], limits: &HashMap<&str, Vec<usize>>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            visit(root, &path, patterns, limits);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let source = fs::read_to_string(&path).unwrap();
            for (i, pattern) in patterns.iter().enumerate() {
                let limit = limits.get(name.as_str()).map_or(0, |counts| counts[i]);
                let actual = pattern.find_iter(&source).count();
                assert!(
                    actual <= limit,
                    "{name}: {pattern} grew from {limit} to {actual}; use threadterm-mac"
                );
            }
        }
    }
}

#[test]
fn product_material_literals_do_not_increase() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut limits = HashMap::new();
    for line in include_str!("material-limits.tsv").lines() {
        let mut fields = line.split_whitespace();
        limits.insert(
            fields.next().unwrap(),
            fields.map(|v| v.parse().unwrap()).collect(),
        );
    }
    let patterns = [
        r"\.rounded\s*\(\s*px\s*\(",
        r"\.shadow\s*\(",
        r"(?i)(?:0x|#)[0-9a-f]{6}(?:[0-9a-f]{2})?\b",
    ]
    .map(|s| Regex::new(s).unwrap());
    for product in ["gpui-proto", "threadterm-workbench", "threadterm-terminal"] {
        visit(root, &root.join(product).join("src"), &patterns, &limits);
    }
}
