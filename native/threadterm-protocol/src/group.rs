use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub struct SessionGroup {
    pub id: String,
    pub handle: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupSummary {
    pub id: String,
    pub title: String,
    pub project_id: Option<String>,
    pub worktree_path: Option<String>,
    pub updated_at: String,
    pub members: Vec<GroupMember>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    #[serde(flatten)]
    pub summary: GroupSummary,
    pub cwd: String,
    pub revision: u64,
    pub messages: Vec<GroupMessage>,
    #[serde(default)]
    pub last_recipients: Vec<String>,
    #[serde(default)]
    pub archived: bool,
    pub files_check: Option<FilesCheck>,
    pub before: Option<String>,
    #[serde(default)]
    pub has_more: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FilesCheck {
    pub state: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupMember {
    pub session_id: String,
    pub provider: String,
    pub handle: String,
    pub state: String,
    // Omitted on catalog summaries.
    pub mode: Option<String>,
    pub read_only: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupMessage {
    pub id: String,
    pub author: String,
    pub body: String,
    pub created_at: String,
    pub session_id: Option<String>,
    pub handle: Option<String>,
    pub reply_to: Option<String>,
    #[serde(default)]
    pub deliveries: Vec<GroupDelivery>,
    #[serde(default)]
    pub references: Vec<GroupReference>,
    pub outputs: Option<GroupOutputs>,
    #[serde(default)]
    pub suggestions: Vec<Suggestion>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Suggestion {
    pub handle: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct GroupReference {
    pub title: String,
    pub bytes: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupDelivery {
    pub session_id: String,
    pub handle: String,
    pub state: String,
    pub error: Option<String>,
    pub started_at: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GroupOutputs {
    pub files: Vec<String>,
    pub urls: Vec<String>,
    pub changed: Vec<String>,
    pub changed_details: Option<Vec<ChangedFile>>,
    pub possibly_changed: Vec<String>,
    pub changed_incomplete: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    pub status: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Prerequisites {
    pub providers: Vec<ProviderCheck>,
    pub git: GitCheck,
    pub folder: Option<FolderCheck>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct GitCheck {
    pub found: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FolderCheck {
    pub repository: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCheck {
    pub provider: String,
    pub usable: bool,
    pub reason: Option<String>,
    pub fix: Option<ProviderFix>,
    pub read_only: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ProviderFix {
    pub kind: String,
    pub text: String,
    pub homepage: Option<String>,
}
