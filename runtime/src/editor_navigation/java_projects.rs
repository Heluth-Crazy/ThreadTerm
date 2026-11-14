//! Host-local, canonical-project consent. No workspace launchers are executed here.
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const LOCAL_CONTENT_BUNDLE: &[u8] = include_bytes!("java_sources/threadterm-local-content.jar");

/// Materialize only application-owned code, never project contents or launchers.
pub(super) fn local_content_bundle(data: &Path) -> Result<PathBuf> {
    if !data.is_absolute() {
        return Err(anyhow!(
            "navigation_invalid_configuration: Java service data must be absolute"
        ));
    }
    fs::create_dir_all(data)?;
    let target = data.join("threadterm-local-content.jar");
    crate::workspace_services::replace_file_atomically(data, &target, LOCAL_CONTENT_BUNDLE)?;
    Ok(crate::git_read::plain_path(&target))
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ProjectPolicy {
    #[serde(default)]
    pub gradle: GradleConsent,
    #[serde(default)]
    pub maven_online: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum GradleConsent {
    #[default]
    Ask,
    Allow,
    Deny,
}

impl ProjectPolicy {
    pub(super) fn load(data: &Path, root: &Path) -> Result<Self> {
        let path = policy_path(data, root);
        let mut bytes = Vec::new();
        match fs::File::open(path) {
            Ok(file) => {
                file.take(4097).read_to_end(&mut bytes)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default())
            }
            Err(error) => return Err(error.into()),
        }
        if bytes.len() > 4096 {
            return Err(anyhow!(
                "navigation_invalid_configuration: project permission file is too large"
            ));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub(super) fn save(&self, data: &Path, root: &Path) -> Result<()> {
        let path = policy_path(data, root);
        let parent = path.parent().unwrap();
        fs::create_dir_all(parent)?;
        crate::workspace_services::replace_file_atomically(
            parent,
            &path,
            &serde_json::to_vec(self)?,
        )
    }

    pub(super) fn value(&self, root: &Path) -> Value {
        json!({"gradle":self.gradle,"mavenOnline":self.maven_online,
            "hasGradle":has_gradle(root),"hasMaven":root.join("pom.xml").is_file()})
    }

    pub(super) fn apply(&self, launch: &mut super::adapters::Launch) {
        let mut settings = launch.settings.take().unwrap_or_else(|| json!({"java":{}}));
        settings["java"]["import"]["maven"] =
            json!({"enabled":true,"offline":{"enabled":!self.maven_online}});
        settings["java"]["import"]["gradle"] = json!({"enabled":self.gradle == GradleConsent::Allow,
            "offline":{"enabled":true},"wrapper":{"enabled":false},
            "annotationProcessing":{"enabled":false},"arguments":["--max-workers=1"],
            "jvmArguments":["-Xmx512m", "-Dorg.gradle.daemon=false"]});
        settings["java"]["configuration"]["maven"] = json!({"defaultMojoExecutionAction":"ignore"});
        settings["java"]["maven"] = json!({"downloadSources":false,"updateSnapshots":false});
        // JDT's default source provider performs Central discovery even offline.
        // Give every built-in provider an explicit nonnegative priority: JDT's
        // comparator subtracts priorities, so negative values can overflow.
        settings["java"]["contentProvider"] = json!({"preferred":[
            "threadtermLocalContentProvider", "sourceContentProvider", "fernflowerContentProvider"
        ]});
        launch.initialize_options["settings"] = settings.clone();
        launch.settings = Some(settings);
    }
}

pub(super) fn has_gradle(root: &Path) -> bool {
    [
        "build.gradle",
        "build.gradle.kts",
        "settings.gradle",
        "settings.gradle.kts",
    ]
    .iter()
    .any(|name| root.join(name).is_file())
}

fn policy_path(data: &Path, root: &Path) -> PathBuf {
    let digest = hex::encode(Sha256::digest(root.to_string_lossy().as_bytes()));
    data.join("editor-navigation-policies")
        .join(format!("{digest}.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_content_bundle_contains_only_the_embedded_application_artifact() {
        let temp = tempfile::tempdir().unwrap();
        let bundle = local_content_bundle(temp.path()).unwrap();
        assert_eq!(fs::read(bundle).unwrap(), LOCAL_CONTENT_BUNDLE);
        assert!(local_content_bundle(Path::new("relative")).is_err());
    }
    #[test]
    fn project_consent_defaults_offline_and_round_trips_per_root() {
        let data = tempfile::tempdir().unwrap();
        let a = data.path().join("a");
        let b = data.path().join("b");
        assert_eq!(
            ProjectPolicy::load(data.path(), &a).unwrap().gradle,
            GradleConsent::Ask
        );
        ProjectPolicy {
            gradle: GradleConsent::Allow,
            maven_online: true,
        }
        .save(data.path(), &a)
        .unwrap();
        assert!(ProjectPolicy::load(data.path(), &a).unwrap().maven_online);
        assert!(!ProjectPolicy::load(data.path(), &b).unwrap().maven_online);
    }

    #[test]
    fn import_profile_requires_gradle_consent_and_separate_maven_network_permission() {
        let temp = tempfile::tempdir().unwrap();
        let tool = temp.path().join("java.exe");
        fs::write(&tool, "fixture").unwrap();
        let mut launch = super::super::adapters::Launch {
            spec: crate::providers::common::CommandSpec::from_path(tool, Vec::new()).unwrap(),
            environment: Vec::new(),
            initialize_options: json!({"settings":{}}),
            settings: Some(json!({"java":{"import":{},"configuration":{}}})),
            initialization_timeout: std::time::Duration::from_secs(120),
        };
        ProjectPolicy::default().apply(&mut launch);
        let settings = launch.settings.as_ref().unwrap();
        assert_eq!(
            settings.pointer("/java/import/maven/enabled"),
            Some(&json!(true))
        );
        assert_eq!(
            settings.pointer("/java/import/maven/offline/enabled"),
            Some(&json!(true))
        );
        assert_eq!(
            settings.pointer("/java/import/gradle/enabled"),
            Some(&json!(false))
        );
        ProjectPolicy {
            gradle: GradleConsent::Allow,
            maven_online: true,
        }
        .apply(&mut launch);
        let settings = launch.settings.as_ref().unwrap();
        assert_eq!(
            settings.pointer("/java/import/gradle/enabled"),
            Some(&json!(true))
        );
        assert_eq!(
            settings.pointer("/java/import/gradle/offline/enabled"),
            Some(&json!(true))
        );
        assert_eq!(
            settings.pointer("/java/import/gradle/wrapper/enabled"),
            Some(&json!(false))
        );
        assert_eq!(
            settings.pointer("/java/import/gradle/jvmArguments"),
            Some(&json!(["-Xmx512m", "-Dorg.gradle.daemon=false"]))
        );
        assert_eq!(
            settings.pointer("/java/import/gradle/arguments"),
            Some(&json!(["--max-workers=1"]))
        );
        assert_eq!(
            settings.pointer("/java/import/maven/offline/enabled"),
            Some(&json!(false))
        );
        assert_eq!(
            settings.pointer("/java/configuration/maven/defaultMojoExecutionAction"),
            Some(&json!("ignore"))
        );
    }
}
