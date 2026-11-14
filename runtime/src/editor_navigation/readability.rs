//! Native Java readable-file probe for transparent-encryption environments.
//!
//! The helper class is fixed at build time. The only runtime argument is a
//! manager-authorized unopened source path; no project content is copied into
//! the helper directory or passed on the command line.

use anyhow::{anyhow, Context as _, Result};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const HELPER_NAME: &str = "ThreadTermReadability";
const HELPER_CLASS: &[u8] = include_bytes!("readability/ThreadTermReadability.class");
const MAX_FILE_BYTES: u64 = 1024 * 1024;

pub(super) fn java_digest(
    executable: &Path,
    project_file: &Path,
    private_data: &Path,
) -> Result<String> {
    if !executable.is_absolute() || !executable.is_file() {
        return Err(anyhow!(
            "navigation_readability_failed: Java executable must be an absolute file"
        ));
    }
    if !project_file.is_absolute() {
        return Err(anyhow!(
            "navigation_readability_failed: project file must be absolute"
        ));
    }
    let metadata = fs::metadata(project_file)
        .with_context(|| format!("reading {}", project_file.display()))?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err(anyhow!(
            "navigation_readability_failed: unopened file must be a regular file up to 1 MiB"
        ));
    }
    if !private_data.is_absolute() {
        return Err(anyhow!(
            "navigation_readability_failed: private data directory must be absolute"
        ));
    }
    let classes = private_data.join("editor-navigation").join("readability");
    write_helper(&classes)?;
    let spec = crate::providers::common::CommandSpec::from_path(
        executable.to_path_buf(),
        vec![
            "-Xmx32m".into(),
            "-cp".into(),
            classes.to_string_lossy().into_owned(),
            HELPER_NAME.into(),
            project_file.to_string_lossy().into_owned(),
        ],
    )
    .map_err(|error| anyhow!("navigation_readability_failed: {}", error.message))?;
    let output = crate::providers::common::command_output(&spec, Duration::from_secs(3))
        .map_err(|error| anyhow!("navigation_readability_failed: {}", error.message))?;
    parse_digest(&output)
}

fn write_helper(classes: &Path) -> Result<()> {
    fs::create_dir_all(classes).with_context(|| format!("creating {}", classes.display()))?;
    let target = classes.join(format!("{HELPER_NAME}.class"));
    crate::workspace_services::replace_file_atomically(classes, &target, HELPER_CLASS)?;
    Ok(())
}

fn parse_digest(value: &str) -> Result<String> {
    let value = value.trim();
    if value.len() == 64 && value.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        Ok(value.to_ascii_lowercase())
    } else {
        Err(anyhow!(
            "navigation_readability_failed: Java readability helper returned an invalid digest"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_one_sha256_digest() {
        assert_eq!(parse_digest(&"ab".repeat(32)).unwrap(), "ab".repeat(32));
        for invalid in ["", "a", &"ab".repeat(31), &format!("{}!", "ab".repeat(31))] {
            assert!(parse_digest(invalid).is_err());
        }
    }

    #[test]
    fn helper_materialization_is_fixed_and_contains_no_source() {
        let temp = tempfile::tempdir().unwrap();
        write_helper(temp.path()).unwrap();
        assert_eq!(
            fs::read(temp.path().join("ThreadTermReadability.class")).unwrap(),
            HELPER_CLASS
        );
    }
}
