use std::{
    collections::HashMap,
    env,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct Root {
    pub provider: String,
    pub path: PathBuf,
    pub trees: Vec<PathBuf>,
}

pub fn roots() -> Vec<Root> {
    resolve(&env::vars().collect(), cfg!(windows))
}

pub fn resolve(vars: &HashMap<String, String>, windows: bool) -> Vec<Root> {
    let home = vars
        .get(if windows { "USERPROFILE" } else { "HOME" })
        .or_else(|| vars.get("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default();
    let at = |name: &str, default: PathBuf| {
        vars.get(name)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or(default)
    };
    let make = |provider: &str, path: PathBuf, trees: &[&str]| Root {
        provider: provider.into(),
        trees: trees.iter().map(|s| path.join(s)).collect(),
        path,
    };
    let pi = at("PI_CODING_AGENT_DIR", home.join(".pi/agent"));
    let pi_sessions = vars
        .get("PI_CODING_AGENT_SESSION_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| pi_session_setting(&pi))
        .unwrap_or_else(|| pi.join("sessions"));
    let pi_root = if pi.is_absolute() {
        pi
    } else if pi_sessions.is_absolute() {
        pi_sessions.clone()
    } else {
        pi
    };
    let data = at("XDG_DATA_HOME", home.join(".local/share"));
    let gemini = at(
        "GEMINI_HOME",
        at("GEMINI_CLI_HOME", home.clone()).join(".gemini"),
    );
    let omp_config = at("OMP_HOME", at("PI_CONFIG_DIR", home.join(".omp")));
    let omp_config = if omp_config.is_absolute() {
        omp_config
    } else {
        home.join(omp_config)
    };
    let profile = vars
        .get("OMP_PROFILE")
        .or_else(|| vars.get("PI_PROFILE"))
        .filter(|value| {
            !matches!(value.as_str(), "" | "default" | "." | "..")
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        });
    let omp_agent = match profile {
        Some(profile) => omp_config.join("profiles").join(profile).join("agent"),
        None if !vars
            .get("OMP_HOME")
            .is_some_and(|value| !value.trim().is_empty()) =>
        {
            at("PI_CODING_AGENT_DIR", omp_config.join("agent"))
        }
        None => omp_config.join("agent"),
    };
    let omp_data = if windows {
        omp_agent
    } else {
        let xdg = data.join("omp");
        let xdg = match profile {
            Some(profile) => xdg.join("profiles").join(profile),
            None => xdg,
        };
        if xdg.is_dir() {
            xdg
        } else {
            omp_agent
        }
    };
    let omp_sessions = at(
        "OMP_SESSION_DIR",
        at("PI_CODING_AGENT_SESSION_DIR", omp_data.join("sessions")),
    );
    let opencode = data.join("opencode");
    let opencode_db = opencode.join(at("OPENCODE_DB", PathBuf::from("opencode.db")));
    let agy = at("AGY_HOME", gemini.clone());
    let mut agy_trees: Vec<_> = [
        "antigravity-cli/brain",
        "antigravity/brain",
        "antigravity-ide/brain",
        "antigravity-acp/brain",
    ]
    .into_iter()
    .map(|tree| agy.join(tree))
    .collect();
    for state in ["userdata", "dev"] {
        agy_trees.push(
            at("T3CODE_HOME", home.join(".t3"))
                .join(state)
                .join("providers/antigravity"),
        );
    }
    if home.is_absolute() {
        agy_trees.push(home.join(".cc-switch/agy"));
    }
    // A missing home directory must not turn a provider default into a
    // workspace-relative path. Explicit portable roots are absolute too.
    vec![
        make(
            "claude",
            at("CLAUDE_CONFIG_DIR", home.join(".claude")),
            &["projects"],
        ),
        make(
            "codex",
            at("CODEX_HOME", home.join(".codex")),
            &["sessions", "archived_sessions"],
        ),
        make(
            "kimi",
            at("KIMI_CODE_HOME", home.join(".kimi-code")),
            &["sessions"],
        ),
        make("grok", at("GROK_HOME", home.join(".grok")), &["sessions"]),
        Root {
            provider: "opencode".into(),
            trees: vec![opencode_db.clone(), opencode.join("storage/message")],
            path: if opencode.is_absolute() {
                opencode
            } else {
                opencode_db.parent().unwrap_or(&opencode_db).to_owned()
            },
        },
        Root {
            provider: "pi".into(),
            path: pi_root,
            trees: vec![pi_sessions],
        },
        make("gemini", gemini, &["tmp"]),
        make(
            "copilot",
            at("COPILOT_HOME", home.join(".copilot")),
            &["session-state"],
        ),
        Root {
            provider: "agy".into(),
            path: agy,
            trees: agy_trees,
        },
        Root {
            provider: "omp".into(),
            path: if omp_data.is_absolute() {
                omp_data
            } else {
                omp_sessions.clone()
            },
            trees: vec![omp_sessions],
        },
        make(
            "zcode",
            at("ZCODE_HOME", home.join(".zcode")),
            &["cli/db/db.sqlite"],
        ),
        make("dsh", at("DSH_HOME", home.join(".dsh")), &["sessions"]),
        make(
            "codebuddy",
            at("CODEBUDDY_CONFIG_DIR", home.join(".codebuddy")),
            &["projects"],
        ),
        make(
            "workbuddy",
            at("WORKBUDDY_CONFIG_DIR", home.join(".workbuddy")),
            &["projects"],
        ),
        make(
            "mcode",
            at(
                "MINIMAX_DATA_DIR",
                at("MAVIS_DATA_DIR", home.join(".minimax")),
            ),
            &["v2/sqlite/runtime-state.sqlite"],
        ),
    ]
    .into_iter()
    .filter(|root| root.path.is_absolute())
    .collect()
}

fn pi_session_setting(root: &Path) -> Option<PathBuf> {
    use std::io::Read;
    let mut file = std::fs::File::open(root.join("settings.json")).ok()?;
    if file.metadata().ok()?.len() > 256 * 1024 {
        return None;
    }
    let mut raw = String::new();
    file.read_to_string(&mut raw).ok()?;
    let settings: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let path = PathBuf::from(settings.get("sessionDir")?.as_str()?);
    Some(if path.is_absolute() {
        path
    } else {
        root.join(path)
    })
}

pub fn accepted(provider: &str, path: &Path) -> bool {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let lower = name.to_ascii_lowercase();
    let stem = lower
        .trim_start_matches('.')
        .split('.')
        .next()
        .unwrap_or_default();
    if matches!(stem, "auth" | "credentials" | "tokens" | "oauth") {
        return false;
    }
    match provider {
        "kimi" => name == "wire.jsonl",
        "grok" => name == "updates.jsonl",
        "opencode" => path
            .extension()
            .is_some_and(|s| matches!(s.to_str(), Some("db" | "sqlite" | "sqlite3" | "json"))),
        "gemini" => {
            name.starts_with("session-")
                && (name.ends_with(".json") || name.ends_with(".jsonl"))
                && path
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|part| part == "chats")
        }
        "copilot" => name == "events.jsonl",
        "agy" => {
            name == "transcript_full.jsonl"
                && path
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|part| part == "logs")
                && path
                    .parent()
                    .and_then(Path::parent)
                    .and_then(Path::file_name)
                    .is_some_and(|part| part == ".system_generated")
        }
        "zcode" => name == "db.sqlite",
        "dsh" => {
            name.starts_with("session.")
                && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zstd"))
        }
        "mcode" => name == "runtime-state.sqlite",
        "codex" => name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"),
        "claude" | "pi" | "omp" | "codebuddy" | "workbuddy" => name.ends_with(".jsonl"),
        _ => false,
    }
}

pub fn buckets_reported(provider: &str) -> &'static [&'static str] {
    match provider {
        "claude" => &[
            "input",
            "cacheRead",
            "cacheWrite5m",
            "cacheWrite1h",
            "cacheWriteUnknown",
            "output",
        ],
        "opencode" | "pi" | "omp" | "kimi" | "mcode" | "zcode" | "agy" | "dsh" | "codebuddy"
        | "workbuddy" => &[
            "input",
            "cacheRead",
            "cacheWriteUnknown",
            "output",
            "reasoning",
        ],
        "gemini" | "grok" => &["input", "cacheRead", "output", "reasoning"],
        "copilot" => &["input", "cacheRead", "cacheWriteUnknown", "output"],
        "codex" => &["input", "cacheRead", "cacheWrite5m", "output", "reasoning"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_roots_and_native_overrides() {
        let temp = std::env::temp_dir().join("usage-root-fixture");
        for windows in [true, false] {
            let mut vars = HashMap::from([
                ("HOME".into(), temp.to_string_lossy().into_owned()),
                ("USERPROFILE".into(), temp.to_string_lossy().into_owned()),
            ]);
            let defaults = resolve(&vars, windows);
            assert_eq!(defaults.len(), 15);
            assert_eq!(defaults[0].path, temp.join(".claude"));
            assert_eq!(defaults[4].path, temp.join(".local/share/opencode"));
            for (provider, key) in [
                ("claude", "CLAUDE_CONFIG_DIR"),
                ("codex", "CODEX_HOME"),
                ("kimi", "KIMI_CODE_HOME"),
                ("grok", "GROK_HOME"),
                ("pi", "PI_CODING_AGENT_DIR"),
                ("copilot", "COPILOT_HOME"),
                ("agy", "AGY_HOME"),
                ("zcode", "ZCODE_HOME"),
                ("dsh", "DSH_HOME"),
                ("codebuddy", "CODEBUDDY_CONFIG_DIR"),
                ("workbuddy", "WORKBUDDY_CONFIG_DIR"),
                ("mcode", "MINIMAX_DATA_DIR"),
            ] {
                let custom = temp.join(provider);
                vars.insert(key.into(), custom.to_string_lossy().into_owned());
                assert_eq!(
                    resolve(&vars, windows)
                        .into_iter()
                        .find(|r| r.provider == provider)
                        .unwrap()
                        .path,
                    custom
                );
            }
            vars.insert(
                "GEMINI_CLI_HOME".into(),
                temp.join("redirect").to_string_lossy().into_owned(),
            );
            assert_eq!(
                resolve(&vars, windows)[6].path,
                temp.join("redirect/.gemini")
            );
        }
    }
    #[test]
    fn credentials_are_never_candidates() {
        let home = std::env::temp_dir().to_string_lossy().into_owned();
        for root in resolve(&HashMap::from([("HOME".into(), home)]), false) {
            for name in [
                "auth.json",
                ".credentials.json",
                "tokens.json",
                "OAuth.json",
                ".credentials.yaml",
            ] {
                assert!(!accepted(&root.provider, &root.path.join(name)));
            }
        }
    }

    #[test]
    fn missing_home_never_discovers_workspace_relative_defaults() {
        assert!(resolve(&HashMap::new(), true).is_empty());
    }

    #[test]
    fn explicit_pi_session_root_survives_without_a_home_directory() {
        let sessions = std::env::temp_dir().join("usage-pi-sessions");
        let roots = resolve(
            &HashMap::from([(
                "PI_CODING_AGENT_SESSION_DIR".into(),
                sessions.to_string_lossy().into_owned(),
            )]),
            true,
        );
        let pi = roots.iter().find(|root| root.provider == "pi").unwrap();
        assert_eq!(pi.trees, vec![sessions]);
    }
}
