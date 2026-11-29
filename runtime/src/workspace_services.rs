//! Scoped filesystem helpers.  The dispatcher supplies a canonical, registered root;
//! no UI path is ever used as an operating-system path directly.
use crate::db::Database;
use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::Utc;
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs,
    io::{ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

pub const MAX_DOCUMENT_BYTES: usize = 1024 * 1024;
/// The text payload is deliberately well below the 6 MiB response budget, including JSON escaping.
pub const MAX_FILE_WINDOW_BYTES: usize = 256 * 1024;
const FILE_WINDOW_LOOKAROUND_BYTES: u64 = 8 * 1024;
pub(crate) const MAX_IMAGE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_FILE_REFERENCE_PATH_BYTES: usize = 16 * 1024;
const MAX_FILE_REFERENCE_POSITION: u32 = 1_000_000;
/// A JVM stack frame names only the file (`UserController.java`), so a bounded
/// search of the session's source roots turns it into a readable path.
const MAX_SOURCE_SEARCH_SEGMENTS: usize = 64;
const MAX_SOURCE_SEARCH_BASES: usize = 256;
/// One directory read is capped too, so a folder with tens of thousands of entries
/// cannot stall a hover before the base cap or the deadline is reached.
const MAX_SOURCE_SEARCH_ENTRIES: usize = 1024;
/// A whole walk, enumeration included. Windows spends ~30-50 us on one `is_file` miss,
/// so a 200-module tree needs ~150 ms; the result is then cached by the renderer.
const SOURCE_SEARCH_BUDGET: Duration = Duration::from_millis(150);
/// `.git`, `.gradle` and every other hidden directory are skipped by the leading dot.
const SOURCE_SEARCH_SKIPPED: [&str; 5] = ["node_modules", "target", "build", "out", "bin"];
/// Worktree Git work runs outside the database lock under this deadline; a
/// repository's checkout hooks may legitimately take minutes.
const WORKTREE_TIMEOUT: Duration = Duration::from_secs(300);
const CREATE_WORKTREE: &str = "worktree.create";
const REMOVE_WORKTREE: &str = "worktree.remove";
const RELOCATE_WORKTREE: &str = "worktree.relocate";

pub fn initialize(db: &Database) -> Result<()> {
    crate::external_files::initialize(db)?;
    db.transaction(|tx| { tx.execute_batch("CREATE TABLE IF NOT EXISTS drafts (id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE, worktree_path TEXT NOT NULL DEFAULT '', path TEXT NOT NULL, content TEXT NOT NULL, base_fingerprint TEXT NOT NULL, revision INTEGER NOT NULL, updated_at TEXT NOT NULL, UNIQUE(project_id,worktree_path,path)); CREATE TABLE IF NOT EXISTS workspaces (id TEXT PRIMARY KEY, name TEXT NOT NULL, project_id TEXT REFERENCES projects(id) ON DELETE SET NULL, worktree_path TEXT, revision INTEGER NOT NULL, layout TEXT NOT NULL, updated_at TEXT NOT NULL); CREATE TABLE IF NOT EXISTS worktrees (id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE, path TEXT NOT NULL UNIQUE, branch TEXT, head TEXT NOT NULL, is_main INTEGER NOT NULL, locked INTEGER NOT NULL DEFAULT 0); CREATE TABLE IF NOT EXISTS worktree_intents (operation_id TEXT PRIMARY KEY, method TEXT NOT NULL, project_id TEXT NOT NULL, path TEXT NOT NULL, branch TEXT, created_at TEXT NOT NULL);")?; let columns:Vec<String>={let mut s=tx.prepare("PRAGMA table_info(drafts)")?;let values=s.query_map([],|r|r.get(1))?.collect::<rusqlite::Result<_>>()?;values};if !columns.iter().any(|x|x=="worktree_path"){tx.execute_batch("ALTER TABLE drafts RENAME TO drafts_legacy; CREATE TABLE drafts (id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE, worktree_path TEXT NOT NULL DEFAULT '', path TEXT NOT NULL, content TEXT NOT NULL, base_fingerprint TEXT NOT NULL, revision INTEGER NOT NULL, updated_at TEXT NOT NULL, UNIQUE(project_id,worktree_path,path)); INSERT INTO drafts(id,project_id,worktree_path,path,content,base_fingerprint,revision,updated_at) SELECT id,project_id,'',path,content,base_fingerprint,revision,updated_at FROM drafts_legacy; DROP TABLE drafts_legacy;")?;} Ok(()) })?;
    // A worktree intent left by a crash is reconciled against the filesystem
    // once at startup, never by repeating the Git effect. A failure here must
    // not block startup: the intent stays for the next attempt.
    if let Err(error) = reconcile_worktree_intents(db) {
        eprintln!("Worktree intents could not be reconciled: {error}");
    }
    Ok(())
}

#[allow(clippy::possible_missing_else)]
pub fn dispatch(db: &Database, method: &str, params: &Value) -> Result<Option<Value>> {
    if !matches!(
        method,
        "filesystem.list"
            | "filesystem.read"
            | "filesystem.readWindow"
            | "filesystem.image"
            | "filesystem.write"
            | "draft.list"
            | "draft.put"
            | "draft.delete"
            | "workspace.save"
            | "workspace.delete"
            | "git.status"
            | "git.diff"
            | "worktree.list"
            | "worktree.branches"
            | "worktree.relocate"
            | "worktree.create"
            | "worktree.remove"
    ) {
        return Ok(None);
    }
    let object = params
        .as_object()
        .ok_or_else(|| anyhow!("invalid_request"))?;
    let operation = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("invalid_request"))
    };
    // Git reads resolve their root in a short transaction and run git after it. Inside the
    // transaction the git process held the runtime's single connection, so every other
    // request (terminal.read, output persistence, other clients) waited for `git status`.
    if matches!(method, "git.status" | "git.diff" | "worktree.branches") {
        let project_id = object
            .get("projectId")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("invalid_request"))?;
        let worktree_path = object.get("worktreePath").and_then(Value::as_str);
        let root = db.transaction(|tx| root_for(tx, project_id, worktree_path))?;
        let result = match method {
            "git.status" => git_status(&root)?,
            "git.diff" => {
                let path = object
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("invalid_path"))?;
                let staged = object
                    .get("staged")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| anyhow!("invalid_request"))?;
                git_diff(&root, path, staged)?
            }
            _ => branches(&root)?,
        };
        return Ok(Some(result));
    }
    // `worktree.list` refreshes the registrations from Git, so that read runs
    // outside the database lock like the other Git reads (F24 follow-up).
    if method == "worktree.list" {
        let project_id = object
            .get("projectId")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("invalid_request"))?;
        let worktree_path = object.get("worktreePath").and_then(Value::as_str);
        let root = db.transaction(|tx| root_for(tx, project_id, worktree_path))?;
        let raw = git_bounded(
            &root,
            &["worktree", "list", "--porcelain"],
            crate::git_read::LOCAL_TIMEOUT,
        )
        .unwrap_or_default();
        return Ok(Some(db.transaction(|tx| {
            reconcile_worktrees(tx, project_id, &root, &raw)
        })?));
    }
    // A relocation rebinds durable rows once Git confirmed the new location; the
    // Git read itself never runs inside the database lock.
    if method == RELOCATE_WORKTREE {
        return Ok(Some(relocate_worktree(db, object, method)?));
    }
    // Worktree mutations record an intent, run Git outside the database lock and
    // commit the result (F10): a slow hook never freezes unrelated persistence.
    if matches!(method, CREATE_WORKTREE | REMOVE_WORKTREE) {
        return Ok(Some(mutate_worktree(db, method, object)?));
    }
    // A window may require a disk seek; only root lookup belongs in the short DB transaction.
    if method == "filesystem.readWindow" {
        let project_id = object.get("projectId").and_then(Value::as_str).ok_or_else(|| anyhow!("invalid_request"))?;
        let worktree_path = object.get("worktreePath").and_then(Value::as_str);
        let root = db.transaction(|tx| root_for(tx, project_id, worktree_path))?;
        let path = object.get("path").and_then(Value::as_str).ok_or_else(|| anyhow!("invalid_path"))?;
        let offset = object.get("offset").and_then(Value::as_u64).ok_or_else(|| anyhow!("invalid_request"))?;
        let max_bytes = object.get("maxBytes").map(|value| value.as_u64().ok_or_else(|| anyhow!("invalid_request"))).transpose()?;
        let change_token = object.get("changeToken").map(|value| value.as_str().ok_or_else(|| anyhow!("invalid_request"))).transpose()?;
        let window = read_window_document(&root, path, offset, max_bytes, change_token)?;
        return Ok(Some(json!({"content":window.content,"start":window.start,"end":window.end,"size":window.size,"changeToken":window.change_token,"startsMidLine":window.starts_mid_line,"endsMidLine":window.ends_mid_line})));
    }
    let result = db.transaction(|tx| {
        let project_id = object.get("projectId").and_then(Value::as_str);
        let worktree_path = object.get("worktreePath").and_then(Value::as_str);
        let root = |id: &str| root_for(tx, id, worktree_path);
        // Only a worktree write (an editor save) publishes a Git-shaped change; drafts, workspaces
        // and worktree registrations change ThreadTerm's own rows instead.
        let scope = project_id.map(|id| (id, worktree_path));
        match method {
            "filesystem.list" => { let root = root(project_id.ok_or_else(|| anyhow!("invalid_request"))?)?; let relative=object.get("path").and_then(Value::as_str).ok_or_else(||anyhow!("invalid_path"))?; let dir=scoped_path(&root,relative,true)?; let mut entries=Vec::new(); for item in fs::read_dir(dir)? { let item=item?; let meta=item.file_type()?; let mut entry=serde_json::Map::new(); entry.insert("name".into(),json!(item.file_name().to_string_lossy())); entry.insert("path".into(),json!(if relative.is_empty(){item.file_name().to_string_lossy().to_string()}else{format!("{relative}/{}",item.file_name().to_string_lossy())})); entry.insert("kind".into(),json!(if meta.is_dir(){"directory"}else if meta.is_symlink(){"symlink"}else{"file"})); if let Ok(metadata)=item.metadata(){entry.insert("size".into(),json!(metadata.len()));} entries.push(Value::Object(entry)); } Ok(json!(entries)) }
            "filesystem.read" => { let root=root(project_id.ok_or_else(||anyhow!("invalid_request"))?)?; let path=object.get("path").and_then(Value::as_str).ok_or_else(||anyhow!("invalid_path"))?; let resolved=scoped_path(&root,path,true)?; let (fingerprint,content)=read_document(&root,path)?; let meta=fs::metadata(resolved)?; Ok(json!({"path":path,"content":content,"fingerprint":fingerprint,"readonly":meta.permissions().readonly(),"size":meta.len(),"modifiedAt":Utc::now().to_rfc3339()})) }
            "filesystem.image" => { let root=root(project_id.ok_or_else(||anyhow!("invalid_request"))?)?; let path=object.get("path").and_then(Value::as_str).ok_or_else(||anyhow!("invalid_path"))?; let (mime,data)=read_image(&root,path)?; Ok(json!({"mime":mime,"data":BASE64.encode(data)})) }
            "filesystem.write" => { let op=operation("operationId")?; if let Some(value)=idempotent(tx,op)? { return Ok(value); } let pending:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM external_operations WHERE id=?)",[op],|row|row.get(0))?; if pending{return Err(anyhow!("operation_outcome_unknown"));} let root=root(project_id.ok_or_else(||anyhow!("invalid_request"))?)?; let path=object.get("path").and_then(Value::as_str).ok_or_else(||anyhow!("invalid_path"))?; let content=object.get("content").and_then(Value::as_str).ok_or_else(||anyhow!("invalid_content"))?; let expected=object.get("expectedFingerprint").and_then(Value::as_str).ok_or_else(||anyhow!("invalid_request"))?; let (fingerprint,content)=write_document(&root,path,content,expected)?; crate::group_chat::editor_saved(tx,&root.to_string_lossy(),path)?; complete(tx,op,method,&json!({"path":path,"content":content,"fingerprint":fingerprint,"readonly":false,"size":content.len(),"modifiedAt":Utc::now().to_rfc3339()}),scope) }
            "draft.list" => { let id=project_id.ok_or_else(||anyhow!("invalid_request"))?; if worktree_path.is_some(){root_for(tx,id,worktree_path)?;} let scope=worktree_path.unwrap_or(""); let mut stmt=tx.prepare("SELECT id,project_id,worktree_path,path,content,base_fingerprint,revision,updated_at FROM drafts WHERE project_id=? AND worktree_path=? ORDER BY updated_at")?; let rows=stmt.query_map(params![id,scope],|r| Ok(json!({"id":r.get::<_,String>(0)?,"projectId":r.get::<_,String>(1)?,"worktreePath":r.get::<_,String>(2)?,"path":r.get::<_,String>(3)?,"content":r.get::<_,String>(4)?,"baseFingerprint":r.get::<_,String>(5)?,"revision":r.get::<_,i64>(6)?,"updatedAt":r.get::<_,String>(7)?})))?; Ok(json!(rows.collect::<rusqlite::Result<Vec<_>>>()?)) }
            "draft.put" => { let id=project_id.ok_or_else(||anyhow!("invalid_request"))?; if worktree_path.is_some(){root_for(tx,id,worktree_path)?;} let scope=worktree_path.unwrap_or(""); let path=object.get("path").and_then(Value::as_str).ok_or_else(||anyhow!("invalid_path"))?; let content=object.get("content").and_then(Value::as_str).ok_or_else(||anyhow!("invalid_content"))?; if content.len()>MAX_DOCUMENT_BYTES||content.as_bytes().contains(&0){return Err(anyhow!("invalid_content"))} let expected=object.get("expectedRevision").and_then(Value::as_i64).ok_or_else(||anyhow!("invalid_request"))?; let op=operation("operationId")?; if let Some(value)=idempotent(tx,op)? {return Ok(value)} let current:Option<(String,i64)>=tx.query_row("SELECT id,revision FROM drafts WHERE project_id=? AND worktree_path=? AND path=?",params![id,scope,path],|r|Ok((r.get(0)?,r.get(1)?))).optional()?; if current.as_ref().map(|x|x.1).unwrap_or(0)!=expected{return Err(anyhow!("revision_conflict"))} let draft_id=current.map(|x|x.0).unwrap_or_else(||uuid::Uuid::new_v4().to_string()); let revision=expected+1; let base=object.get("baseFingerprint").and_then(Value::as_str).ok_or_else(||anyhow!("invalid_request"))?; let now=Utc::now().to_rfc3339(); tx.execute("INSERT INTO drafts(id,project_id,worktree_path,path,content,base_fingerprint,revision,updated_at) VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(project_id,worktree_path,path) DO UPDATE SET content=excluded.content,base_fingerprint=excluded.base_fingerprint,revision=excluded.revision,updated_at=excluded.updated_at",params![draft_id,id,scope,path,content,base,revision,now])?; complete(tx,op,method,&json!({"id":draft_id,"projectId":id,"worktreePath":scope,"path":path,"content":content,"baseFingerprint":base,"revision":revision,"updatedAt":now}),None) }
            "draft.delete"|"workspace.delete" => { let id=object.get("id").and_then(Value::as_str).ok_or_else(||anyhow!("invalid_request"))?; let expected=object.get("expectedRevision").and_then(Value::as_i64).ok_or_else(||anyhow!("invalid_request"))?; let op=operation("operationId")?; if let Some(value)=idempotent(tx,op)?{return Ok(value)} let table=if method=="draft.delete"{"drafts"}else{"workspaces"}; let revision:i64=tx.query_row(&format!("SELECT revision FROM {table} WHERE id=?"),[id],|r|r.get(0))?; if revision!=expected{return Err(anyhow!("revision_conflict"))} tx.execute(&format!("DELETE FROM {table} WHERE id=?"),[id])?; complete(tx,op,method,&Value::Null,None) }
            "workspace.save" => { let op=operation("operationId")?; if let Some(value)=idempotent(tx,op)?{return Ok(value)} let id=object.get("id").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(||uuid::Uuid::new_v4().to_string()); let expected=object.get("expectedRevision").and_then(Value::as_i64).ok_or_else(||anyhow!("invalid_request"))?; let existing:Option<i64>=tx.query_row("SELECT revision FROM workspaces WHERE id=?",[&id],|r|r.get(0)).optional()?; if existing.unwrap_or(0)!=expected{return Err(anyhow!("revision_conflict"))} let name=object.get("name").and_then(Value::as_str).ok_or_else(||anyhow!("invalid_request"))?; let layout=object.get("layout").ok_or_else(||anyhow!("invalid_request"))?; validate_layout(layout)?; /* The side-bar browser's tabs: absent keeps the stored list, an array replaces it. */ let panel_tabs=match object.get("panelTabs"){Some(tabs)=>Some(validate_panel_tabs(tabs)?),None=>None}; let project=object.get("projectId").and_then(Value::as_str); let worktree=object.get("worktreePath").and_then(Value::as_str); if let Some(project)=project{root_for(tx,project,worktree)?;}else if worktree.is_some(){return Err(anyhow!("invalid_request"))} let next=expected+1; let now=Utc::now().to_rfc3339(); tx.execute("INSERT INTO workspaces(id,name,project_id,worktree_path,revision,layout,updated_at,panel_tabs) VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET name=excluded.name,project_id=excluded.project_id,worktree_path=excluded.worktree_path,revision=excluded.revision,layout=excluded.layout,updated_at=excluded.updated_at,panel_tabs=COALESCE(excluded.panel_tabs,workspaces.panel_tabs)",params![id,name,project,worktree,next,serde_json::to_string(layout)?,now,panel_tabs.as_ref().map(serde_json::to_string).transpose()?])?; let mut value=serde_json::Map::new(); value.insert("id".into(),json!(id)); value.insert("name".into(),json!(name)); value.insert("revision".into(),json!(next)); value.insert("layout".into(),layout.clone()); if let Some(tabs)=&panel_tabs{value.insert("panelTabs".into(),tabs.clone());} if let Some(project)=project{value.insert("projectId".into(),json!(project));} if let Some(worktree)=worktree{value.insert("worktreePath".into(),json!(worktree));} complete(tx,op,method,&Value::Object(value),None) }
            _ => unreachable!()
        }
    })?;
    Ok(Some(result))
}

fn closest_roots_for_cwd(
    db: &Database,
    cwd: &str,
) -> Result<Vec<(String, PathBuf, String)>> {
    let cwd = Path::new(cwd)
        .canonicalize()
        .map_err(|_| anyhow!("invalid_cwd"))?;
    let roots = db.transaction(|tx| {
        let mut statement = tx.prepare(
            "SELECT id,path,'project' FROM projects UNION ALL SELECT project_id,path,'worktree' FROM worktrees",
        )?;
        let roots = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(roots)
    })?;
    let mut closest_depth = 0usize;
    let mut closest: Vec<(String, PathBuf, String)> = Vec::new();
    for (candidate_project, candidate_path, kind) in roots {
        let Ok(candidate) = Path::new(&candidate_path).canonicalize() else {
            continue;
        };
        if !path_is_within(&cwd, &candidate)? {
            continue;
        }
        let depth = lexical_components(&candidate)?.len();
        if depth > closest_depth {
            closest_depth = depth;
            closest.clear();
            closest.push((candidate_project, candidate, kind));
        } else if depth == closest_depth {
            closest.push((candidate_project, candidate, kind));
        }
    }
    if closest.is_empty() {
        return Err(anyhow!("cwd_not_in_registered_project"));
    }
    Ok(closest)
}

fn closest_project_roots(closest: &[(String, PathBuf, String)]) -> Vec<(String, PathBuf)> {
    // A nested registered project wins over another project's worktree at
    // the same path. Duplicate string forms of one directory are the same
    // project choice, not an ambiguity.
    let project_matches: Vec<(String, PathBuf)> = closest
        .iter()
        .filter(|(_, _, kind)| kind == "project")
        .map(|(id, path, _)| (id.clone(), path.clone()))
        .collect();
    if project_matches.is_empty() {
        closest
            .iter()
            .map(|(id, path, _)| (id.clone(), path.clone()))
            .collect()
    } else {
        project_matches
    }

}

/// Resolves an existing cwd to its closest registered project/worktree root.
/// The closest root wins so nested registered projects cannot be attributed to
/// an outer project selected by a stale client.
pub fn workspace_root_for_cwd(db: &Database, project_id: &str, cwd: &str) -> Result<PathBuf> {
    let closest = closest_roots_for_cwd(db, cwd)?;
    let allowed = closest_project_roots(&closest);
    let Some((_, root)) = allowed.iter().find(|(id, _)| id == project_id) else {
        return Err(anyhow!("selected_project_mismatch"));
    };
    Ok(root.clone())
}

/// Finds the project that uniquely owns the closest registered root for cwd.
pub fn project_for_cwd(db: &Database, cwd: &str) -> Result<Option<String>> {
    let closest = match closest_roots_for_cwd(db, cwd) {
        Ok(closest) => closest,
        Err(error) if error.to_string() == "cwd_not_in_registered_project" => return Ok(None),
        Err(error) => return Err(error),
    };
    let allowed = closest_project_roots(&closest);
    let projects = allowed
        .into_iter()
        .map(|(id, _)| id)
        .collect::<HashSet<_>>();
    Ok((projects.len() == 1)
        .then(|| projects.into_iter().next().expect("one project")))
}

/// Resolve a renderer-provided file candidate against the source session's
/// persisted launch cwd and its closest currently registered root. This is a
/// navigation lookup only: callers still use `filesystem.read` or
/// `filesystem.image`, which repeat the scoped containment and content checks.
pub fn resolve_file_reference(
    db: &Database,
    session_id: &str,
    path: &str,
    line: Option<u32>,
    column: Option<u32>,
) -> Result<Value> {
    resolve_file_reference_with_source_search(db, session_id, path, line, column, false)
}

/// With `source_search`, `path` is a package-relative JVM source file
/// (`com/example/Foo.java`) that is found by searching the session's source
/// roots instead of the launch cwd. The found file then takes exactly the same
/// canonicalise, containment, kind and image-size checks as a literal path.
pub fn resolve_file_reference_with_source_search(
    db: &Database,
    session_id: &str,
    path: &str,
    line: Option<u32>,
    column: Option<u32>,
    source_search: bool,
) -> Result<Value> {
    validate_file_reference_input(path, line, column)?;
    let scope = session_file_scope(db, session_id)?;
    let project_id = &scope.project_id;
    let root = &scope.root;
    let requested = if source_search {
        search_source_roots(&scope, path)?
    } else {
        Some(scope.candidate(path)?)
    };
    let candidate = requested
        .ok_or_else(|| anyhow!("file_reference_not_found"))?
        .canonicalize()
        .map_err(|_| anyhow!("file_reference_not_found"))?;
    if !path_is_within(&candidate, root)? {
        return Err(anyhow!("file_reference_outside_scope"));
    }
    let metadata = fs::metadata(&candidate).map_err(|_| anyhow!("file_reference_not_found"))?;
    if !metadata.is_file() {
        return Err(anyhow!("file_reference_not_file"));
    }
    let relative = relative_path_string(root, &candidate)?;
    let extension = candidate
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    let supported_image_extension = extension
        .as_deref()
        .is_some_and(|extension| matches!(extension, "png" | "jpg" | "jpeg" | "gif" | "webp"));
    if extension.as_deref().is_some_and(|extension| {
        matches!(
            extension,
            "avif" | "bmp" | "heic" | "heif" | "ico" | "tif" | "tiff"
        )
    }) {
        return Err(anyhow!("unsupported_image"));
    }
    let mut prefix = [0u8; 12];
    let read = fs::File::open(&candidate)
        .and_then(|mut file| file.read(&mut prefix))
        .map_err(|_| anyhow!("file_reference_not_found"))?;
    let detected_image = image_mime(&prefix[..read]).is_some();
    if supported_image_extension && !detected_image {
        return Err(anyhow!("unsupported_image"));
    }
    let kind = if detected_image {
        if metadata.len() > MAX_IMAGE_BYTES {
            return Err(anyhow!("image_too_large"));
        }
        "image"
    } else {
        // Resolution locates the file; content readers enforce their own budgets.
        "text"
    };

    let mut value = serde_json::Map::new();
    value.insert("projectId".into(), json!(project_id));
    value.insert(
        "worktreePath".into(),
        json!(root
            .to_str()
            .ok_or_else(|| anyhow!("file_reference_invalid_path"))?),
    );
    value.insert("path".into(), json!(relative));
    value.insert("kind".into(), json!(kind));
    if let Some(line) = line {
        value.insert("line".into(), json!(line));
    }
    if let Some(column) = column {
        value.insert("column".into(), json!(column));
    }
    Ok(Value::Object(value))
}

pub(crate) struct SessionFileScope {
    pub project_id: String,
    pub root: PathBuf,
    cwd: PathBuf,
    relative_requires_absolute: bool,
}

pub(crate) fn session_file_scope(db: &Database, session_id: &str) -> Result<SessionFileScope> {
    let session = db
        .session_by_id(session_id)?
        .ok_or_else(|| anyhow!("file_reference_session_not_found"))?;
    let config = crate::session_configs::read(db, session_id)?
        .ok_or_else(|| anyhow!("file_reference_config_missing"))?;
    let project_id = session
        .project_id
        .as_deref()
        .ok_or_else(|| anyhow!("file_reference_project_missing"))?;
    if config.launch.project_id.as_deref() != Some(project_id)
        || config.launch.provider != session.provider
        || config.launch.mode != session.mode
    {
        return Err(anyhow!("file_reference_scope_mismatch"));
    }
    let cwd = Path::new(&config.launch.cwd);
    if !cwd.is_absolute() || !cwd.is_dir() {
        return Err(anyhow!("file_reference_cwd_unavailable"));
    }
    let root = workspace_root_for_cwd(db, project_id, &config.launch.cwd)
        .map_err(|_| anyhow!("file_reference_scope_mismatch"))?
        .canonicalize()
        .map_err(|_| anyhow!("file_reference_scope_mismatch"))?;
    if let Some(session_root) = session.worktree_path.as_deref() {
        let session_root = Path::new(session_root)
            .canonicalize()
            .map_err(|_| anyhow!("file_reference_scope_mismatch"))?;
        if !same_lexical_path(&session_root, &root)? {
            return Err(anyhow!("file_reference_scope_mismatch"));
        }
    }

    Ok(SessionFileScope {
        project_id: project_id.to_owned(),
        root,
        cwd: cwd.to_path_buf(),
        // A Quick Launch run's cwd is fixed by the run, so its relative output (`--> src/main.rs:10:5`)
        // resolves like any other session's. A plain shell/custom terminal may have `cd`'d elsewhere,
        // which is why its relative references stay refused.
        relative_requires_absolute: session.run.is_none()
            && matches!(session.provider.as_str(), "shell" | "custom"),
    })
}

impl SessionFileScope {
    pub(crate) fn candidate(&self, path: &str) -> Result<PathBuf> {
        let requested = Path::new(path);
        if !requested.is_absolute()
            && requested
                .components()
                .any(|component| matches!(component, Component::Prefix(_) | Component::RootDir))
        {
            return Err(anyhow!("file_reference_invalid_path"));
        }
        if !requested.is_absolute() && self.relative_requires_absolute {
            return Err(anyhow!("file_reference_relative_requires_absolute"));
        }
        Ok(if requested.is_absolute() {
            requested.to_path_buf()
        } else {
            self.cwd.join(requested)
        })
    }
}

fn validate_file_reference_input(path: &str, line: Option<u32>, column: Option<u32>) -> Result<()> {
    if path.is_empty()
        || path.len() > MAX_FILE_REFERENCE_PATH_BYTES
        || path.contains('\0')
        || has_forbidden_colon(path)
        || looks_like_uri(path)
    {
        return Err(anyhow!(if looks_like_uri(path) {
            "file_reference_uri"
        } else {
            "file_reference_invalid_path"
        }));
    }
    if line.is_some_and(|value| value == 0 || value > MAX_FILE_REFERENCE_POSITION)
        || column.is_some_and(|value| value == 0 || value > MAX_FILE_REFERENCE_POSITION)
    {
        return Err(anyhow!("file_reference_invalid_position"));
    }
    Ok(())
}

fn has_forbidden_colon(path: &str) -> bool {
    let (drive_path, offset) = path
        .strip_prefix(r"\\?\")
        .or_else(|| path.strip_prefix("//?/"))
        .map_or((path, 0), |plain| (plain, 4));
    let drive_colon = drive_path
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        && drive_path.as_bytes().get(1) == Some(&b':');
    path.char_indices()
        .any(|(index, character)| character == ':' && !(drive_colon && index == offset + 1))
}

fn looks_like_uri(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    let Some(colon) = path.find(':') else {
        return false;
    };
    colon > 0
        && path[..colon].bytes().enumerate().all(|(index, byte)| {
            byte.is_ascii_alphanumeric() || (index > 0 && matches!(byte, b'+' | b'-' | b'.'))
        })
}

/// A source-search path is a package directory plus a JVM source file name:
/// relative, forward slashes, Java identifiers, nothing else.
fn validate_source_search_path(path: &str) -> Result<()> {
    let invalid = || anyhow!("file_reference_invalid_path");
    if path.contains('\\') || path.len() > MAX_FILE_REFERENCE_PATH_BYTES {
        return Err(invalid());
    }
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() > MAX_SOURCE_SEARCH_SEGMENTS {
        return Err(invalid());
    }
    let Some((file, directories)) = segments.split_last() else {
        return Err(invalid());
    };
    if directories
        .iter()
        .any(|segment| !is_java_identifier(segment))
    {
        return Err(invalid());
    }
    let Some((stem, extension)) = file.rsplit_once('.') else {
        return Err(invalid());
    };
    if !is_java_identifier(stem)
        || !matches!(
            extension.to_ascii_lowercase().as_str(),
            "java" | "kt" | "kts" | "scala" | "groovy"
        )
    {
        return Err(invalid());
    }
    Ok(())
}

fn is_java_identifier(value: &str) -> bool {
    let mut characters = value.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || matches!(first, '_' | '$'))
        && characters
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '$'))
}

/// The first existing file wins: the session cwd, the root, then every module
/// directory, then their children. The walk is bounded in time, bases and entries,
/// and each base is probed as soon as it is discovered, so a hit early in the order
/// never pays for the rest of the tree.
fn search_source_roots(scope: &SessionFileScope, path: &str) -> Result<Option<PathBuf>> {
    validate_source_search_path(path)?;
    let relatives = source_search_relatives(path);
    let mut search = SourceSearch::new();
    let found = search.walk(&scope.root, &scope.cwd, |base| {
        for relative in &relatives {
            let candidate = base.join(relative);
            if !candidate.is_file() {
                continue;
            }
            // A junction or symlink below a base can point outside the root: skip that hit and keep
            // looking, so one escaping link cannot fail an otherwise resolvable frame.
            let Ok(canonical) = candidate.canonicalize() else {
                continue;
            };
            if !matches!(path_is_within(&canonical, &scope.root), Ok(true)) {
                continue;
            }
            return Some(canonical);
        }
        None
    });
    Ok(found)
}

/// The source roots that can hold this file: its own language first, then the
/// generic fallbacks. A `.java` file never lives under `src/main/kotlin`, so the
/// other languages cost nothing.
fn source_search_relatives(path: &str) -> Vec<String> {
    let language = match path.rsplit('.').next().map(str::to_ascii_lowercase) {
        Some(extension) if extension == "java" => Some("java"),
        Some(extension) if matches!(extension.as_str(), "kt" | "kts") => Some("kotlin"),
        Some(extension) if extension == "scala" => Some("scala"),
        Some(extension) if extension == "groovy" => Some("groovy"),
        _ => None,
    };
    let mut relatives = Vec::with_capacity(4);
    if let Some(language) = language {
        relatives.push(format!("src/main/{language}/{path}"));
        relatives.push(format!("src/test/{language}/{path}"));
    }
    relatives.push(format!("src/{path}"));
    relatives.push(path.to_owned());
    relatives
}

/// A bounded, deadline-aware walk of the session's module directories. The clock
/// starts before the first directory is read and is re-checked inside every loop,
/// so a root like `D:/` or a huge `vendor/` cannot cost seconds per hover.
struct SourceSearch {
    deadline: Instant,
    /// Directories whose entries were read; a seam for the bounds test.
    enumerated_directories: usize,
    /// Directory entries examined; a seam for the bounds test.
    examined_entries: usize,
    bases: Vec<PathBuf>,
    seen: HashSet<String>,
}

impl SourceSearch {
    fn new() -> Self {
        Self {
            deadline: Instant::now() + SOURCE_SEARCH_BUDGET,
            enumerated_directories: 0,
            examined_entries: 0,
            bases: Vec::with_capacity(MAX_SOURCE_SEARCH_BASES),
            seen: HashSet::new(),
        }
    }

    fn expired(&self) -> bool {
        Instant::now() > self.deadline
    }

    fn full(&self) -> bool {
        self.bases.len() >= MAX_SOURCE_SEARCH_BASES
    }

    fn stopped(&self) -> bool {
        self.full() || self.expired()
    }

    /// cwd → root → every child directory (sorted) → their children, probing each
    /// base as it is reached. Stops at the first hit, the base cap or the deadline.
    fn walk<F>(&mut self, root: &Path, cwd: &Path, mut visit: F) -> Option<PathBuf>
    where
        F: FnMut(&Path) -> Option<PathBuf>,
    {
        for base in [cwd, root] {
            if let Some(hit) = self.probe(base, &mut visit) {
                return Some(hit);
            }
        }
        let children = self.children(root);
        for child in &children {
            if let Some(hit) = self.probe(child, &mut visit) {
                return Some(hit);
            }
        }
        for child in &children {
            for grandchild in self.children(child) {
                if let Some(hit) = self.probe(&grandchild, &mut visit) {
                    return Some(hit);
                }
            }
        }
        None
    }

    /// Probes one base unless the walk has already stopped or the base repeats.
    fn probe<F>(&mut self, candidate: &Path, visit: &mut F) -> Option<PathBuf>
    where
        F: FnMut(&Path) -> Option<PathBuf>,
    {
        if self.stopped() || !self.push(candidate) {
            return None;
        }
        visit(candidate)
    }

    /// Records a base; `false` when the cap is reached or the base was already seen.
    fn push(&mut self, candidate: &Path) -> bool {
        if self.full() {
            return false;
        }
        if !self.seen.insert(candidate.to_string_lossy().to_lowercase()) {
            return false;
        }
        self.bases.push(candidate.to_path_buf());
        true
    }

    /// Child directories in name order, bounded by entries per directory and by the
    /// deadline. Junctions are followed on purpose: `search_source_roots` decides
    /// containment per hit, so one escape cannot hide a later real module.
    fn children(&mut self, directory: &Path) -> Vec<PathBuf> {
        if self.stopped() {
            return Vec::new();
        }
        self.enumerated_directories += 1;
        let Ok(entries) = fs::read_dir(directory) else {
            return Vec::new();
        };
        let mut examined = 0usize;
        let mut children: Vec<(String, PathBuf)> = Vec::new();
        for entry in entries {
            if examined >= MAX_SOURCE_SEARCH_ENTRIES || self.expired() {
                break;
            }
            examined += 1;
            self.examined_entries += 1;
            let Ok(entry) = entry else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.')
                || SOURCE_SEARCH_SKIPPED
                    .iter()
                    .any(|skipped| name.eq_ignore_ascii_case(skipped))
            {
                continue;
            }
            // `file_type()` comes from the directory read itself; only a reparse point (a junction
            // or a directory symlink) needs a metadata call to learn it is a directory.
            let path = entry.path();
            let is_directory = match entry.file_type() {
                Ok(kind) if kind.is_dir() => true,
                Ok(kind) if kind.is_symlink() => {
                    fs::metadata(&path).is_ok_and(|metadata| metadata.is_dir())
                }
                _ => false,
            };
            if !is_directory {
                continue;
            }
            children.push((name, path));
        }
        children.sort_by(|left, right| left.0.cmp(&right.0));
        children.into_iter().map(|(_, path)| path).collect()
    }
}

pub(crate) fn relative_path_string(root: &Path, path: &Path) -> Result<String> {
    let root = lexical_components(root)?;
    let path = lexical_components(path)?;
    if path.len() <= root.len()
        || !path
            .iter()
            .zip(&root)
            .all(|((path_key, _), (root_key, _))| path_key == root_key)
    {
        return Err(anyhow!("file_reference_outside_scope"));
    }
    path.into_iter()
        .skip(root.len())
        .map(|(_, component)| {
            component
                .into_string()
                .map_err(|_| anyhow!("file_reference_invalid_path"))
        })
        .collect::<Result<Vec<_>>>()
        .map(|components| components.join("/"))
}

/// The durable facts a relocation is planned from. Every guard is read here and
/// read again inside the commit transaction, so a session that starts while Git
/// runs still refuses the rebinding.
struct RelocatePlan {
    project: String,
    old_path: String,
    branch: Option<String>,
    old_head: String,
    is_main: i64,
    locked: i64,
    target: PathBuf,
    target_text: String,
}

fn relocate_plan(tx: &Transaction<'_>, id: &str, path: &str) -> Result<RelocatePlan> {
    let (project, old_path, branch, old_head, is_main, locked): (
        String,
        String,
        Option<String>,
        String,
        i64,
        i64,
    ) = tx
        .query_row(
            "SELECT project_id,path,branch,head,is_main,locked FROM worktrees WHERE id=?",
            [id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .map_err(|_| anyhow!("worktree_not_registered"))?;
    if Path::new(&old_path).exists() {
        return Err(anyhow!("worktree_not_missing"));
    }
    let sessions = scoped_sessions(tx, &project, &old_path)?;
    if sessions
        .iter()
        .any(|(_, status, read_only)| !read_only && is_live_status(status))
    {
        return Err(anyhow!("worktree_running_session"));
    }
    let target = Path::new(path)
        .canonicalize()
        .map_err(|_| anyhow!("invalid_path"))?;
    let target_text = target.to_string_lossy().to_string();
    let conflict: Option<String> = tx
        .query_row(
            "SELECT id FROM worktrees WHERE path=?",
            [&target_text],
            |row| row.get(0),
        )
        .optional()?;
    if conflict.as_deref().is_some_and(|other| other != id) {
        return Err(anyhow!("worktree_already_registered"));
    }
    Ok(RelocatePlan {
        project,
        old_path,
        branch,
        old_head,
        is_main,
        locked,
        target,
        target_text,
    })
}

/// A relocation only reads Git: the directory was moved before the request, so
/// Git confirms the new location and one transaction rebinds the durable rows
/// afterwards. Git therefore never runs while the database connection is
/// locked, and an interrupted call leaves nothing half written: it is retried.
fn relocate_worktree(
    db: &Database,
    object: &serde_json::Map<String, Value>,
    method: &str,
) -> Result<Value> {
    let id = required_string(object, "id")?;
    let path = required_string(object, "path")?;
    let operation_id = required_string(object, "operationId")?;
    if let Some(value) = db.operation(operation_id)? {
        return Ok(value);
    }
    // Reserve: the registration, its repository root and every durable guard
    // commit before Git runs.
    let (root, plan) = db.transaction(|tx| {
        let plan = relocate_plan(tx, id, path)?;
        let root = root_for(tx, &plan.project, None)?;
        Ok((root, plan))
    })?;
    // Execute outside the database lock, one mutation or relocation per
    // repository.
    let new_head = {
        let gate = repository_gate(&root);
        let _gate = gate.lock().map_err(|_| anyhow!("worktree lock poisoned"))?;
        let known = git_bounded(
            &root,
            &["worktree", "list", "--porcelain"],
            crate::git_read::LOCAL_TIMEOUT,
        )?;
        if !known.lines().any(|line| {
            line.strip_prefix("worktree ").is_some_and(|candidate| {
                Path::new(candidate).canonicalize().ok().as_ref().is_some_and(
                    |candidate| same_lexical_path(candidate, &plan.target).unwrap_or(false),
                )
            })
        }) {
            return Err(anyhow!("worktree_not_project_member"));
        }
        git_bounded(
            &plan.target,
            &["rev-parse", "HEAD"],
            crate::git_read::LOCAL_TIMEOUT,
        )
        .map(|head| head.trim().to_owned())
        .unwrap_or_else(|_| plan.old_head.clone())
    };
    // Commit: the guards are re-read together with the rebinding.
    db.transaction(|tx| relocate_commit(tx, id, path, &plan, &new_head, operation_id, method))
}

fn relocate_commit(
    tx: &Transaction<'_>,
    id: &str,
    path: &str,
    planned: &RelocatePlan,
    new_head: &str,
    operation_id: &str,
    method: &str,
) -> Result<Value> {
    let plan = relocate_plan(tx, id, path)?;
    if plan.old_path != planned.old_path {
        // Another relocation won while Git ran; rebinding from a stale source
        // would move the wrong rows.
        return Err(anyhow!("operation_outcome_unknown"));
    }
    tx.execute(
        "UPDATE worktrees SET path=?,branch=?,head=? WHERE id=?",
        params![&plan.target_text, plan.branch.as_deref(), new_head, id],
    )?;
    rebind_scoped_rows(tx, "drafts", &plan.project, &plan.old_path, &plan.target_text)?;
    rebind_scoped_rows(
        tx,
        "workspaces",
        &plan.project,
        &plan.old_path,
        &plan.target_text,
    )?;
    for (session_id, _, _) in scoped_sessions(tx, &plan.project, &plan.old_path)? {
        let session_path: String = tx.query_row(
            "SELECT worktree_path FROM sessions WHERE id=?",
            [&session_id],
            |row| row.get(0),
        )?;
        if let Some(rebased) = rebase_descendant(
            Path::new(&session_path),
            Path::new(&plan.old_path),
            &plan.target,
        )? {
            tx.execute(
                "UPDATE sessions SET worktree_path=? WHERE id=?",
                params![rebased.to_string_lossy(), session_id],
            )?;
        }
    }
    let launch_configs = {
        let mut statement = tx.prepare(
            "SELECT c.session_id,c.cwd FROM session_launch_configs c JOIN sessions s ON s.id=c.session_id WHERE s.project_id=?",
        )?;
        let rows = statement
            .query_map([&plan.project], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    for (session_id, cwd) in launch_configs {
        if let Some(rebased) =
            rebase_descendant(Path::new(&cwd), Path::new(&plan.old_path), &plan.target)?
        {
            tx.execute(
                "UPDATE session_launch_configs SET cwd=? WHERE session_id=?",
                params![rebased.to_string_lossy(), session_id],
            )?;
        }
    }
    complete(
        tx,
        operation_id,
        method,
        &worktree_json(
            id,
            &plan.project,
            &plan.target_text,
            plan.branch.as_deref(),
            new_head,
            plan.is_main != 0,
            plan.locked != 0,
        ),
        None,
    )
}

/// A reserved worktree mutation. The identity and the intent are durable before
/// Git runs, so a crash between the effect and its receipt is reconciled at the
/// next startup instead of repeating the effect.
struct WorktreeIntent {
    operation_id: String,
    method: String,
    project_id: String,
    path: String,
    branch: Option<String>,
}

fn mutate_worktree(
    db: &Database,
    method: &str,
    object: &serde_json::Map<String, Value>,
) -> Result<Value> {
    let operation_id = required_string(object, "operationId")?;
    // A completed receipt is replayed before any preflight reads mutable state:
    // a retry after a lost response is the same operation even when the branch,
    // the worktree list or the target directory changed since.
    if let Some(value) = db.operation(operation_id)? {
        db.bind_operation(operation_id, method, &Value::Object(object.clone()))?;
        return Ok(value);
    }
    if method == CREATE_WORKTREE {
        create_worktree(db, object, method, operation_id)
    } else {
        remove_worktree(db, object, method)
    }
}

fn create_worktree(
    db: &Database,
    object: &serde_json::Map<String, Value>,
    method: &str,
    operation_id: &str,
) -> Result<Value> {
    let project_id = required_string(object, "projectId")?;
    let path = required_string(object, "path")?;
    let branch = required_string(object, "branch")?;
    let create_branch = object
        .get("createBranch")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let start_point = object
        .get("startPoint")
        .map(|value| value.as_str().ok_or_else(|| anyhow!("invalid_request")))
        .transpose()?;
    if start_point.is_some_and(|value| value.is_empty() || value.starts_with('-') || value.chars().count() > 255)
    {
        return Err(anyhow!("invalid_request"));
    }
    if start_point.is_some() && !create_branch {
        return Err(anyhow!("invalid_request"));
    }
    let target = PathBuf::from(path);
    if !target.is_absolute()
        || target.exists()
        || target
            .parent()
            .and_then(|parent| parent.canonicalize().ok())
            .is_none()
    {
        return Err(anyhow!("invalid_path"));
    }
    // Resolve a user-facing ref before reserving its operation. A failed lookup
    // must remain retryable, and an object ID avoids Git inferring an upstream
    // from a remote-tracking ref when it creates the new branch.
    let root = db.transaction(|tx| root_for(tx, project_id, None))?;
    let resolved_start = if let Some(start) = start_point {
        let spec = format!("{start}^{{commit}}");
        crate::git_read::run_git(&root, &["rev-parse", "--verify", "--quiet", &spec], &[], None, WORKTREE_TIMEOUT)
            .map(|stdout| String::from_utf8_lossy(&stdout).trim().to_owned())
            .map_err(|_| anyhow!("start_point_not_found"))
            .map(Some)?
    } else {
        None
    };
    db.bind_operation(operation_id, method, &Value::Object(object.clone()))?;
    let intent = WorktreeIntent {
        operation_id: operation_id.to_owned(),
        method: method.to_owned(),
        project_id: project_id.to_owned(),
        path: path.to_owned(),
        branch: Some(branch.to_owned()),
    };
    // Reserve the durable intent in one short transaction.
    db.transaction(|tx| {
        tx.execute(
            "INSERT OR IGNORE INTO worktree_intents(operation_id,method,project_id,path,branch,created_at) VALUES(?,?,?,?,?,?)",
            params![intent.operation_id, intent.method, intent.project_id, intent.path, intent.branch, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    })?;
    if !db.claim_external_operation(operation_id)? {
        return reconcile_worktree(db, &intent)?.ok_or_else(|| anyhow!("operation_outcome_unknown"));
    }
    // Execute outside the database lock, one mutation per repository.
    let lock = repository_gate(&root);
    let _gate = lock.lock().map_err(|_| anyhow!("worktree lock poisoned"))?;
    let mut args = vec!["worktree", "add"];
    if create_branch {
        args.extend(["--no-track", "-b", branch]);
    }
    args.push(path);
    if !create_branch {
        args.push(branch);
    }
    if let Some(start) = resolved_start.as_deref() {
        args.push(start);
    }
    let executed = crate::git_read::run_git(&root, &args, &[], None, WORKTREE_TIMEOUT).map(|_| ());
    drop(_gate);
    match executed {
        Ok(()) => finish_worktree_creation(db, &intent),
        Err(error) => match reconcile_worktree(db, &intent)? {
            // The command may have completed before its deadline, or spent its
            // time in a hook after the worktree already existed.
            Some(value) => Ok(value),
            None => {
                discard_worktree_intent(db, &intent)?;
                Err(error)
            }
        },
    }
}

/// One mutation at a time per repository; persistence is never serialized on it.
fn repository_gate(root: &Path) -> Arc<Mutex<()>> {
    static GATES: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let key = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let gates = GATES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut gates = gates
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Arc::clone(gates.entry(key).or_default())
}

fn finish_worktree_creation(db: &Database, intent: &WorktreeIntent) -> Result<Value> {
    let target = Path::new(&intent.path)
        .canonicalize()
        .context("canonicalizing worktree")?
        .to_string_lossy()
        .to_string();
    let head = crate::git_read::run_git(
        Path::new(&target),
        &["rev-parse", "HEAD"],
        &[],
        None,
        WORKTREE_TIMEOUT,
    )
    .map(|stdout| String::from_utf8_lossy(&stdout).trim().to_owned())
    .unwrap_or_default();
    db.transaction(|tx| {
        let id = upsert_worktree(
            tx,
            &intent.project_id,
            &target,
            intent.branch.as_deref(),
            &head,
            false,
            false,
        )?;
        let value = worktree_json(
            &id,
            &intent.project_id,
            &target,
            intent.branch.as_deref(),
            &head,
            false,
            false,
        );
        tx.execute(
            "DELETE FROM worktree_intents WHERE operation_id=?",
            [&intent.operation_id],
        )?;
        complete(tx, &intent.operation_id, &intent.method, &value, None)
    })
}

fn finish_worktree_removal(db: &Database, intent: &WorktreeIntent) -> Result<Value> {
    db.transaction(|tx| {
        tx.execute(
            "DELETE FROM git_undo WHERE project_id=? AND worktree_path=?",
            params![intent.project_id, intent.path],
        )?;
        tx.execute(
            "DELETE FROM worktrees WHERE project_id=? AND path=?",
            params![intent.project_id, intent.path],
        )?;
        tx.execute(
            "DELETE FROM worktree_intents WHERE operation_id=?",
            [&intent.operation_id],
        )?;
        complete(tx, &intent.operation_id, &intent.method, &Value::Null, None)
    })
}

fn discard_worktree_intent(db: &Database, intent: &WorktreeIntent) -> Result<()> {
    db.transaction(|tx| {
        tx.execute(
            "DELETE FROM worktree_intents WHERE operation_id=?",
            [&intent.operation_id],
        )?;
        tx.execute(
            "DELETE FROM external_operations WHERE id=?",
            [&intent.operation_id],
        )?;
        Ok(())
    })
}

/// Resolves a reserved intent against the filesystem: either the effect is
/// visible, in which case its receipt is committed, or nothing happened.
fn reconcile_worktree(db: &Database, intent: &WorktreeIntent) -> Result<Option<Value>> {
    let Ok(root) = db.transaction(|tx| root_for(tx, &intent.project_id, None)) else {
        // The project is gone; there is no Git scope left to reconcile against.
        return Ok(None);
    };
    let path = Path::new(&intent.path);
    let listed = path.exists() && listed_worktree(&root, path)?;
    if intent.method == REMOVE_WORKTREE {
        return if listed {
            Ok(None)
        } else {
            finish_worktree_removal(db, intent).map(Some)
        };
    }
    if !listed {
        return Ok(None);
    }
    finish_worktree_creation(db, intent).map(Some)
}

fn listed_worktree(root: &Path, target: &Path) -> Result<bool> {
    let raw = crate::git_read::run_git(
        root,
        &["worktree", "list", "--porcelain"],
        &[],
        None,
        WORKTREE_TIMEOUT,
    )?;
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let target = target.canonicalize().unwrap_or_else(|_| target.to_path_buf());
    for block in raw.split("\n\n") {
        let Some(listed) = block
            .lines()
            .find_map(|line| line.strip_prefix("worktree "))
        else {
            continue;
        };
        let listed = Path::new(listed);
        let listed = listed
            .canonicalize()
            .unwrap_or_else(|_| listed.to_path_buf());
        if same_lexical_path(&listed, &target).unwrap_or(false) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn reconcile_worktree_intents(db: &Database) -> Result<()> {
    let intents = db.transaction(|tx| {
        let mut statement = tx.prepare(
            "SELECT operation_id,method,project_id,path,branch FROM worktree_intents ORDER BY created_at",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(WorktreeIntent {
                operation_id: row.get(0)?,
                method: row.get(1)?,
                project_id: row.get(2)?,
                path: row.get(3)?,
                branch: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    })?;
    for intent in intents {
        match reconcile_worktree(db, &intent) {
            Ok(Some(_)) => {}
            Ok(None) => discard_worktree_intent(db, &intent)?,
            Err(error) => eprintln!(
                "Worktree intent {} is still unresolved: {error}",
                intent.operation_id
            ),
        }
    }
    Ok(())
}

fn remove_worktree(
    db: &Database,
    object: &serde_json::Map<String, Value>,
    method: &str,
) -> Result<Value> {
    let operation_id = required_string(object, "operationId")?;
    let id = required_string(object, "id")?;
    db.bind_operation(operation_id, method, &Value::Object(object.clone()))?;
    // Reserve: every guard that reads durable state and the intent itself commit
    // in one short transaction, before Git runs.
    let intent = db.transaction(|tx| {
        let (project, path, is_main, locked, branch): (String, String, i64, i64, Option<String>) = tx
            .query_row(
                "SELECT project_id,path,is_main,locked,branch FROM worktrees WHERE id=?",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            )
            .map_err(|_| anyhow!("worktree_not_registered"))?;
        if is_main != 0 {
            return Err(anyhow!("worktree_main"));
        }
        if locked != 0 {
            return Err(anyhow!("worktree_locked"));
        }
        if scoped_sessions(tx, &project, &path)?
            .iter()
            .any(|(_, status, read_only)| !read_only && is_live_status(status))
        {
            return Err(anyhow!("worktree_running_session"));
        }
        if has_scoped_rows(tx, "drafts", &project, &path)? {
            return Err(anyhow!("worktree_unsaved_drafts"));
        }
        if has_scoped_rows(tx, "workspaces", &project, &path)? {
            return Err(anyhow!("worktree_saved_workspace"));
        }
        let intent = WorktreeIntent {
            operation_id: operation_id.to_owned(),
            method: method.to_owned(),
            project_id: project,
            path,
            branch,
        };
        tx.execute(
            "INSERT OR IGNORE INTO worktree_intents(operation_id,method,project_id,path,branch,created_at) VALUES(?,?,?,?,?,?)",
            params![intent.operation_id, intent.method, intent.project_id, intent.path, intent.branch, Utc::now().to_rfc3339()],
        )?;
        Ok(intent)
    })?;
    let root = db.transaction(|tx| root_for(tx, &intent.project_id, None))?;
    if !db.claim_external_operation(operation_id)? {
        // An execution without a receipt was interrupted: reconcile the recorded
        // intent instead of repeating the removal.
        return reconcile_worktree(db, &intent)?.ok_or_else(|| anyhow!("operation_outcome_unknown"));
    }
    // Execute outside the database lock, one mutation per repository.
    let lock = repository_gate(&root);
    let _gate = lock.lock().map_err(|_| anyhow!("worktree lock poisoned"))?;
    let executed = (|| -> Result<()> {
        let dirty = crate::git_read::run_git(
            Path::new(&intent.path),
            &["status", "--porcelain"],
            &[],
            None,
            WORKTREE_TIMEOUT,
        )?;
        if !String::from_utf8_lossy(&dirty).trim().is_empty() {
            return Err(anyhow!("worktree_dirty"));
        }
        crate::git_read::run_git(
            &root,
            &["worktree", "remove", "--", &intent.path],
            &[],
            None,
            WORKTREE_TIMEOUT,
        )?;
        Ok(())
    })();
    drop(_gate);
    match executed {
        Ok(()) => finish_worktree_removal(db, &intent),
        Err(error) => match reconcile_worktree(db, &intent)? {
            // The removal may have completed before its deadline or a hook failed
            // after the directory was already gone.
            Some(value) => Ok(value),
            None => {
                discard_worktree_intent(db, &intent)?;
                Err(error)
            }
        },
    }
}

fn required_string<'a>(object: &'a serde_json::Map<String, Value>, key: &str) -> Result<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("invalid_request"))
}

fn is_live_status(status: &str) -> bool {
    matches!(status, "starting" | "running" | "idle" | "waiting")
}

fn scoped_sessions(
    tx: &Transaction<'_>,
    project_id: &str,
    root: &str,
) -> Result<Vec<(String, String, bool)>> {
    let mut statement = tx.prepare(
        "SELECT id,worktree_path,status,read_only FROM sessions WHERE project_id=? AND worktree_path IS NOT NULL",
    )?;
    let rows = statement
        .query_map([project_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, bool>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .filter_map(|(id, path, status, read_only)| {
            match stored_scope_is_within(Path::new(&path), Path::new(root)) {
                Ok(true) => Some(Ok((id, status, read_only))),
                Ok(false) => None,
                Err(error) => Some(Err(error)),
            }
        })
        .collect()
}

fn scoped_row_ids(
    tx: &Transaction<'_>,
    table: &str,
    project_id: &str,
    root: &str,
) -> Result<Vec<String>> {
    debug_assert!(matches!(table, "drafts" | "workspaces"));
    let mut statement = tx.prepare(&format!(
        "SELECT id,worktree_path FROM {table} WHERE project_id=? AND worktree_path IS NOT NULL"
    ))?;
    let rows = statement
        .query_map([project_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .filter_map(
            |(id, path)| match stored_scope_is_within(Path::new(&path), Path::new(root)) {
                Ok(true) => Some(Ok(id)),
                Ok(false) => None,
                Err(error) => Some(Err(error)),
            },
        )
        .collect()
}

fn has_scoped_rows(
    tx: &Transaction<'_>,
    table: &str,
    project_id: &str,
    root: &str,
) -> Result<bool> {
    Ok(!scoped_row_ids(tx, table, project_id, root)?.is_empty())
}

fn rebind_scoped_rows(
    tx: &Transaction<'_>,
    table: &str,
    project_id: &str,
    old_root: &str,
    new_root: &str,
) -> Result<()> {
    for id in scoped_row_ids(tx, table, project_id, old_root)? {
        tx.execute(
            &format!("UPDATE {table} SET worktree_path=? WHERE id=?"),
            params![new_root, id],
        )?;
    }
    Ok(())
}

fn rebase_descendant(path: &Path, old_root: &Path, new_root: &Path) -> Result<Option<PathBuf>> {
    let root = lexical_components(old_root)?;
    // A stored path that is empty or relative is not below any worktree; an absolute
    // one that cannot be read still fails the relocation.
    if !path.is_absolute() {
        return Ok(None);
    }
    let path = lexical_components(path)?;
    if path.len() < root.len()
        || !path
            .iter()
            .zip(&root)
            .all(|((path_key, _), (root_key, _))| path_key == root_key)
    {
        return Ok(None);
    }
    let mut rebased = new_root.to_path_buf();
    for (_, component) in path.into_iter().skip(root.len()) {
        rebased.push(component);
    }
    Ok(Some(rebased))
}

/// A stored scope (a draft, workspace or session `worktree_path`) that is empty or
/// relative is a project-level row: it belongs to the project, not to any worktree,
/// so it neither blocks nor is rebound by a worktree operation. An absolute scope
/// that cannot be compared still fails the operation, so a guard never skips a row
/// it could not check.
fn stored_scope_is_within(path: &Path, root: &Path) -> Result<bool> {
    if !path.is_absolute() {
        return Ok(false);
    }
    path_is_within(path, root)
}

pub(crate) fn path_is_within(path: &Path, root: &Path) -> Result<bool> {
    let path = lexical_components(path)?;
    let root = lexical_components(root)?;
    Ok(path.len() >= root.len()
        && path
            .iter()
            .zip(&root)
            .all(|((path_key, _), (root_key, _))| path_key == root_key))
}

fn same_lexical_path(left: &Path, right: &Path) -> Result<bool> {
    let left = lexical_components(left)?;
    let right = lexical_components(right)?;
    Ok(left.len() == right.len()
        && left
            .iter()
            .zip(&right)
            .all(|((left_key, _), (right_key, _))| left_key == right_key))
}

fn lexical_components(path: &Path) -> Result<Vec<(String, OsString)>> {
    #[cfg(windows)]
    let path = {
        let text = path.to_string_lossy().replace('/', "\\");
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{rest}"))
        } else if let Some(rest) = text.strip_prefix(r"\\?\") {
            PathBuf::from(rest)
        } else {
            PathBuf::from(text)
        }
    };
    #[cfg(not(windows))]
    let path = path.to_path_buf();
    if !path.is_absolute() {
        return Err(anyhow!("invalid_path"));
    }
    let mut output = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => return Err(anyhow!("invalid_path")),
            _ => {
                let original = component.as_os_str().to_os_string();
                #[cfg(windows)]
                let key = original.to_string_lossy().to_lowercase();
                #[cfg(not(windows))]
                let key = original.to_string_lossy().to_string();
                output.push((key, original));
            }
        }
    }
    Ok(output)
}

pub(crate) fn root_for(
    tx: &Transaction<'_>,
    id: &str,
    worktree_path: Option<&str>,
) -> Result<PathBuf> {
    if let Some(path) = worktree_path {
        let canonical = Path::new(path)
            .canonicalize()
            .map_err(|_| anyhow!("worktree_not_registered"))?;
        let canonical = canonical.to_string_lossy().to_string();
        let project_root: String =
            tx.query_row("SELECT path FROM projects WHERE id=?", [id], |row| {
                row.get(0)
            })?;
        let project_canonical = Path::new(&project_root)
            .canonicalize()
            .map_err(|_| anyhow!("invalid_project_root"))?;
        if canonical == project_canonical.to_string_lossy() {
            return Ok(project_canonical);
        }
        let registered: Option<String> = tx
            .query_row(
                "SELECT path FROM worktrees WHERE project_id=? AND path=?",
                params![id, canonical],
                |r| r.get(0),
            )
            .optional()?;
        return registered
            .map(PathBuf::from)
            .ok_or_else(|| anyhow!("worktree_not_registered"));
    }
    let path: String = tx.query_row("SELECT path FROM projects WHERE id=?", [id], |r| r.get(0))?;
    Ok(PathBuf::from(path))
}
/// Validates the persisted workspace-pane tree used by both saved workspaces
/// and workspace layouts.
/// Same rule as the protocol's `isWebPreviewUrl`: absolute http(s) with a host, at most 2048 characters.
fn valid_web_url(url: &str) -> bool {
    !url.is_empty()
        && url.encode_utf16().count() <= 2048
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
        && reqwest::Url::parse(url).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https") && url.host_str().is_some_and(|host| !host.is_empty())
        })
}

/// The side-bar browser's open pages, saved with the workspace so a page there can be shared with agents
/// exactly like a page tab in the layout. At most 20, each `{id, url, title?}`: the id is the panel's own
/// `workspace-browser:<uuid>`, the page an http(s) URL, the title bounded like a web tab's.
pub fn validate_panel_tabs(tabs: &Value) -> Result<Value> {
    let invalid = || anyhow!("invalid_workspace_panel_tabs");
    let list = tabs.as_array().filter(|list| list.len() <= 20).ok_or_else(invalid)?;
    let mut ids = HashSet::new();
    for tab in list {
        let tab = tab.as_object().ok_or_else(invalid)?;
        if tab.keys().any(|key| !matches!(key.as_str(), "id" | "url" | "title")) {
            return Err(invalid());
        }
        let id = tab.get("id").and_then(Value::as_str).ok_or_else(invalid)?;
        let uuid = id.strip_prefix("workspace-browser:").ok_or_else(invalid)?;
        if uuid::Uuid::parse_str(uuid).is_err() || !ids.insert(id.to_owned()) {
            return Err(invalid());
        }
        if !tab.get("url").and_then(Value::as_str).is_some_and(valid_web_url) {
            return Err(invalid());
        }
        if tab.get("title").is_some_and(|title| {
            !title.as_str().is_some_and(|title| title.len() <= 512 && !title.chars().any(char::is_control))
        }) {
            return Err(invalid());
        }
    }
    Ok(tabs.clone())
}

pub fn validate_layout(layout: &Value) -> Result<()> {
    fn valid_external_path(path: &str) -> bool {
        if path.len() > 16 * 1024 || path.chars().any(char::is_control) {
            return false;
        }
        let bytes = path.as_bytes();
        let drive = bytes.first().is_some_and(u8::is_ascii_alphabetic)
            && bytes.get(1) == Some(&b':')
            && bytes.get(2).is_some_and(|c| matches!(c, b'\\' | b'/'));
        let unc = path.strip_prefix(r"\\").is_some_and(|rest| {
            let mut parts = rest.split(['\\', '/']);
            parts.next().is_some_and(|part| !part.is_empty())
                && parts.next().is_some_and(|part| !part.is_empty())
        });
        path.starts_with('/') || drive || unc
    }
    fn visit(
        node: &Value,
        depth: usize,
        panes: &mut usize,
        ids: &mut HashSet<String>,
    ) -> Result<()> {
        if depth > 4 {
            return Err(anyhow!("invalid_workspace_layout"));
        }
        let node = node
            .as_object()
            .ok_or_else(|| anyhow!("invalid_workspace_layout"))?;
        let id = node
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| anyhow!("invalid_workspace_layout"))?;
        if !ids.insert(id.to_owned()) {
            return Err(anyhow!("invalid_workspace_layout"));
        }
        match node.get("kind").and_then(Value::as_str) {
            Some("split") => {
                let ratio = node
                    .get("ratio")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| anyhow!("invalid_workspace_layout"))?;
                if !matches!(
                    node.get("direction").and_then(Value::as_str),
                    Some("horizontal" | "vertical")
                ) || !(0.1..=0.9).contains(&ratio)
                {
                    return Err(anyhow!("invalid_workspace_layout"));
                }
                visit(
                    node.get("first")
                        .ok_or_else(|| anyhow!("invalid_workspace_layout"))?,
                    depth + 1,
                    panes,
                    ids,
                )?;
                visit(
                    node.get("second")
                        .ok_or_else(|| anyhow!("invalid_workspace_layout"))?,
                    depth + 1,
                    panes,
                    ids,
                )
            }
            Some("pane") => {
                *panes += 1;
                let tabs = node
                    .get("tabs")
                    .and_then(Value::as_array)
                    .filter(|tabs| tabs.len() <= 100)
                    .ok_or_else(|| anyhow!("invalid_workspace_layout"))?;
                if *panes > 4 {
                    return Err(anyhow!("invalid_workspace_layout"));
                }
                let mut tab_ids = HashSet::new();
                for tab in tabs {
                    let tab = tab
                        .as_object()
                        .ok_or_else(|| anyhow!("invalid_workspace_layout"))?;
                    let tab_id = tab
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty())
                        .ok_or_else(|| anyhow!("invalid_workspace_layout"))?;
                    if !tab_ids.insert(tab_id) {
                        return Err(anyhow!("invalid_workspace_layout"));
                    }
                    if let Some(external_id) = tab.get("externalId") {
                        let valid = external_id.as_str().is_some_and(|id| {
                            !id.is_empty() && id.encode_utf16().count() <= 256
                                && !id.chars().any(char::is_control)
                        });
                        if !valid
                            || !matches!(tab.get("kind").and_then(Value::as_str), Some("file" | "preview"))
                            || tab.contains_key("staged")
                            || !tab.get("path").and_then(Value::as_str).is_some_and(valid_external_path)
                        {
                            return Err(anyhow!("invalid_workspace_layout"));
                        }
                    }
                    match tab.get("kind").and_then(Value::as_str) {
                        Some("session")
                            if tab
                                .get("sessionId")
                                .and_then(Value::as_str)
                                .is_some_and(|id| !id.is_empty()) => {}
                        Some("file" | "diff" | "preview")
                            if tab
                                .get("projectId")
                                .and_then(Value::as_str)
                                .is_some_and(|id| !id.is_empty())
                                && tab
                                    .get("path")
                                    .and_then(Value::as_str)
                                    .is_some_and(|path| !path.is_empty()) =>
                        {
                            if let Some(owner) = tab.get("ownerSessionId") {
                                let valid = owner.as_str().is_some_and(|owner| {
                                    !owner.is_empty()
                                        && owner.encode_utf16().count() <= 256
                                        && !owner.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}')
                                });
                                if !valid {
                                    return Err(anyhow!("invalid_workspace_layout"));
                                }
                            }
                        }
                        // An independent tab: owned views are reached only through a file header.
                        Some("web")
                            if tab.get("url").and_then(Value::as_str).is_some_and(valid_web_url)
                                && tab.get("ownerSessionId").is_none() =>
                        {
                            if tab.get("title").is_some_and(|title| {
                                !title.as_str().is_some_and(|title| {
                                    title.len() <= 512 && !title.chars().any(char::is_control)
                                })
                            }) {
                                return Err(anyhow!("invalid_workspace_layout"));
                            }
                        }
                        Some("roundtable" | "group")
                            if tab.get(if tab.get("kind").and_then(Value::as_str)==Some("group") {"groupId"}else{"roundtableId"}).and_then(Value::as_str).is_some_and(|id| {
                                !id.is_empty() && id.encode_utf16().count() <= 256
                            }) && tab.get("title").and_then(Value::as_str).is_some_and(|title| {
                                title.len() <= 512 && !title.chars().any(char::is_control)
                            }) && tab.get("ownerSessionId").is_none() => {}
                        Some("map")
                            if tab.get("sessionId").and_then(Value::as_str).is_some_and(|id| {
                                !id.is_empty() && id.encode_utf16().count() <= 256
                            }) && tab.get("ownerSessionId").is_none() => {}
                        // One Usage page per window; an independent tab with no owner.
                        Some("usage")
                            if tab.get("projectId").is_none_or(|project| {
                                project.as_str().is_some_and(|id| {
                                    !id.is_empty() && id.encode_utf16().count() <= 256
                                })
                            }) && tab.get("ownerSessionId").is_none() => {}
                        Some("history")
                            if tab
                                .get("projectId")
                                .and_then(Value::as_str)
                                .is_some_and(|id| !id.is_empty())
                                && tab.get("path").is_none_or(|path| {
                                    path.as_str().is_some_and(|path| !path.is_empty())
                                }) => {}
                        Some("review")
                            if ["projectId", "path", "sessionId", "checkpointId"]
                                .iter()
                                .all(|key| {
                                    tab.get(*key)
                                        .and_then(Value::as_str)
                                        .is_some_and(|value| !value.is_empty())
                                })
                                && tab.get("toCheckpointId").is_none_or(|value| {
                                    value.as_str().is_some_and(|value| !value.is_empty())
                                }) => {}
                        _ => return Err(anyhow!("invalid_workspace_layout")),
                    }
                }
                match node.get("activeTabId") {
                    Some(Value::Null) => Ok(()),
                    Some(Value::String(id)) if tab_ids.contains(id.as_str()) => Ok(()),
                    _ => Err(anyhow!("invalid_workspace_layout")),
                }
            }
            _ => Err(anyhow!("invalid_workspace_layout")),
        }
    }
    visit(layout, 0, &mut 0, &mut HashSet::new())
}
fn branches(root: &Path) -> Result<Value> {
    let current = git_bounded(root, &["branch", "--show-current"], crate::git_read::LOCAL_TIMEOUT)
        .unwrap_or_default();
    let raw=git_bounded(root,&["for-each-ref","--format=%(refname:short)%00%(upstream:short)%00%(objectname)%00%(subject)%00%(committerdate:iso-strict)","refs/heads"],crate::git_read::LOCAL_TIMEOUT)?;
    let rows=raw.lines().filter_map(|line|{let mut p=line.split('\0');let name=p.next()?.to_owned();let upstream=p.next().filter(|v|!v.is_empty()).map(str::to_owned);let id=p.next()?.to_owned();let subject=p.next()?.to_owned();let committed_at=p.next()?.to_owned();let mut value=json!({"name":name,"current":name==current,"lastCommit":{"id":id,"subject":subject,"committedAt":committed_at}});if let Some(upstream)=upstream {value["upstream"]=json!(upstream);}Some(value)}).collect::<Vec<_>>();
    Ok(json!(rows))
}
fn worktree_json(
    id: &str,
    project_id: &str,
    path: &str,
    branch: Option<&str>,
    head: &str,
    is_main: bool,
    locked: bool,
) -> Value {
    json!({"id":id,"projectId":project_id,"path":path,"branch":branch,"head":head,"isMain":is_main,"locked":locked,"missing":!Path::new(path).exists()})
}
fn upsert_worktree(
    tx: &Transaction<'_>,
    project_id: &str,
    path: &str,
    branch: Option<&str>,
    head: &str,
    is_main: bool,
    locked: bool,
) -> Result<String> {
    let id = tx
        .query_row(
            "SELECT id FROM worktrees WHERE project_id=? AND path=?",
            params![project_id, path],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    tx.execute("INSERT INTO worktrees(id,project_id,path,branch,head,is_main,locked) VALUES(?,?,?,?,?,?,?) ON CONFLICT(path) DO UPDATE SET project_id=excluded.project_id,branch=excluded.branch,head=excluded.head,is_main=excluded.is_main,locked=excluded.locked",params![&id,project_id,path,branch,head,i64::from(is_main),i64::from(locked)])?;
    Ok(id)
}
/// A worktree path compared the way Windows compares folders: no `\\?\` prefix, backslashes, no trailing separator,
/// any case.
fn worktree_path_key(path: &str) -> String {
    let path = path.replace('/', "\\");
    let path = match (path.strip_prefix(r"\\?\UNC\"), path.strip_prefix(r"\\?\")) {
        (Some(rest), _) => format!(r"\\{rest}"),
        (None, Some(rest)) => rest.to_owned(),
        (None, None) => path.clone(),
    };
    path.trim_end_matches('\\').to_lowercase()
}
/// The path this project already records for the folder `path` names, if any.
pub(crate) fn known_worktree_path(tx: &Transaction<'_>, project_id: &str, path: &str) -> Result<Option<String>> {
    let key = worktree_path_key(path);
    let mut statement = tx.prepare("SELECT path FROM worktrees WHERE project_id=? ORDER BY rowid")?;
    let rows = statement.query_map([project_id], |row| row.get::<_, String>(0))?;
    for row in rows {
        let known = row?;
        if worktree_path_key(&known) == key {
            return Ok(Some(known));
        }
    }
    Ok(None)
}
fn reconcile_worktrees(tx: &Transaction<'_>, project_id: &str, root: &Path, raw: &str) -> Result<Value> {
    let canonical_root = root
        .canonicalize()
        .unwrap_or_else(|_| root.to_path_buf())
        .to_string_lossy()
        .to_string();
    for block in raw.split("\n\n").filter(|block| !block.trim().is_empty()) {
        let Some(path) = block
            .lines()
            .find_map(|line| line.strip_prefix("worktree "))
        else {
            continue;
        };
        let path = match Path::new(path).canonicalize() {
            Ok(canonical) => canonical.to_string_lossy().to_string(),
            // Git still lists a worktree whose folder was deleted ("prunable"), in its own spelling of the path. Keep
            // the row the folder already has (recorded canonically while it existed) rather than adding a second row
            // for the same folder, which the sidebar showed as the same deleted branch twice.
            Err(_) => known_worktree_path(tx, project_id, path)?.unwrap_or_else(|| path.to_owned()),
        };
        let branch = block
            .lines()
            .find_map(|line| line.strip_prefix("branch refs/heads/"));
        let head = block
            .lines()
            .find_map(|line| line.strip_prefix("HEAD "))
            .unwrap_or("");
        let is_main = path == canonical_root;
        upsert_worktree(
            tx,
            project_id,
            &path,
            branch,
            head,
            is_main,
            block
                .lines()
                .any(|line| line == "locked" || line.starts_with("locked ")),
        )?;
    }
    let mut statement=tx.prepare("SELECT id,path,branch,head,is_main,locked FROM worktrees WHERE project_id=? ORDER BY is_main DESC,path")?;
    let rows = statement.query_map([project_id], |row| {
        let id: String = row.get(0)?;
        let path: String = row.get(1)?;
        let branch: Option<String> = row.get(2)?;
        let head: String = row.get(3)?;
        let is_main = row.get::<_, i64>(4)? != 0;
        let locked = row.get::<_, i64>(5)? != 0;
        Ok(worktree_json(
            &id,
            project_id,
            &path,
            branch.as_deref(),
            &head,
            is_main,
            locked,
        ))
    })?;
    Ok(json!(rows.collect::<rusqlite::Result<Vec<_>>>()?))
}

fn idempotent(tx: &Transaction<'_>, id: &str) -> Result<Option<Value>> {
    let raw: Option<String> = tx
        .query_row("SELECT result FROM operations WHERE id=?", [id], |r| {
            r.get(0)
        })
        .optional()?;
    raw.map(|x| serde_json::from_str(&x).map_err(Into::into))
        .transpose()
}
/// Records a completed operation and publishes one `state.changed`. `scope` is the worktree the
/// operation changed on disk (open Source Control and Agent-changes panels refresh from it) and
/// `None` for receipts that only touch ThreadTerm's own rows.
fn complete(
    tx: &Transaction<'_>,
    id: &str,
    method: &str,
    value: &Value,
    scope: Option<(&str, Option<&str>)>,
) -> Result<Value> {
    tx.execute(
        "INSERT INTO operations(id,method,result,created_at) VALUES(?,?,?,?)",
        params![
            id,
            method,
            serde_json::to_string(value)?,
            Utc::now().to_rfc3339()
        ],
    )?;
    let data = match scope {
        Some((project_id, worktree)) => serde_json::to_string(&json!({
            "kind":"git",
            "projectId":project_id,
            "worktreePath":worktree,
        }))?,
        None => "{}".to_owned(),
    };
    tx.execute(
        "INSERT INTO outbox(event,data,created_at) VALUES('state.changed',?,?)",
        params![data, Utc::now().to_rfc3339()],
    )?;
    Ok(value.clone())
}

pub fn scoped_path(root: &Path, relative: &str, must_exist: bool) -> Result<PathBuf> {
    if relative.contains('\0') || Path::new(relative).is_absolute() {
        return Err(anyhow!("invalid_path"));
    }
    let path = Path::new(relative);
    if path.components().any(|part| {
        matches!(
            part,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return Err(anyhow!("invalid_path"));
    }
    let root = root
        .canonicalize()
        .context("canonicalizing registered root")?;
    let candidate = root.join(path);
    if must_exist {
        let canonical = candidate
            .canonicalize()
            .context("canonicalizing requested path")?;
        if !canonical.starts_with(&root) {
            return Err(anyhow!("path_escape"));
        }
        return Ok(canonical);
    }
    // Canonicalize the parent to reject junction/symlink escapes before creating a file.
    let parent = candidate
        .parent()
        .ok_or_else(|| anyhow!("invalid_path"))?
        .canonicalize()?;
    if !parent.starts_with(&root) {
        return Err(anyhow!("path_escape"));
    }
    Ok(parent.join(
        candidate
            .file_name()
            .ok_or_else(|| anyhow!("invalid_path"))?,
    ))
}

pub fn read_image(root: &Path, relative: &str) -> Result<(&'static str, Vec<u8>)> {
    let path = scoped_path(root, relative, true)?;
    let metadata = fs::metadata(&path)?;
    if metadata.len() > MAX_IMAGE_BYTES {
        return Err(anyhow!("image_too_large"));
    }
    let bytes = fs::read(path)?;
    let mime = image_mime(&bytes).ok_or_else(|| anyhow!("unsupported_image"))?;
    Ok((mime, bytes))
}

pub(crate) fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

pub fn read_document(root: &Path, relative: &str) -> Result<(String, String)> {
    let path = scoped_path(root, relative, true)?;
    // Bound the actual read as well as the initial file identity: a file can grow
    // after metadata is observed, and preview reads must never load that growth whole.
    let file = fs::File::open(&path)?;
    if file.metadata()?.len() > MAX_DOCUMENT_BYTES as u64 { return Err(anyhow!("file_too_large")); }
    let mut bytes = Vec::with_capacity(MAX_DOCUMENT_BYTES + 1);
    file.take((MAX_DOCUMENT_BYTES + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_DOCUMENT_BYTES { return Err(anyhow!("file_too_large")); }
    if bytes.contains(&0) {
        return Err(anyhow!("binary_file"));
    }
    let content = String::from_utf8(bytes).map_err(|_| anyhow!("binary_file"))?;
    Ok((fingerprint(content.as_bytes()), content))
}

#[derive(Debug, PartialEq, Eq)]
pub struct FileWindow {
    pub content: String,
    pub start: u64,
    pub end: u64,
    pub size: u64,
    pub change_token: String,
    pub starts_mid_line: bool,
    pub ends_mid_line: bool,
}

pub fn read_window_document(root: &Path, relative: &str, offset: u64, max_bytes: Option<u64>, expected_change_token: Option<&str>) -> Result<FileWindow> {
    let path = scoped_path(root, relative, true).map_err(|error| {
        if error.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == ErrorKind::NotFound) { anyhow!("file_not_found") } else { error }
    })?;
    read_window_path(&path, offset, max_bytes, expected_change_token)
}

/// Reads one text window through an already-authorized path. Callers own scoping;
/// this function provides bounded I/O and a size/mtime version fence.
pub fn read_window_path(path: &Path, offset: u64, max_bytes: Option<u64>, expected_change_token: Option<&str>) -> Result<FileWindow> {
    let limit = max_bytes.unwrap_or(MAX_FILE_WINDOW_BYTES as u64);
    if limit < 4 { return Err(anyhow!("invalid_request")); }
    let limit = limit.min(MAX_FILE_WINDOW_BYTES as u64);
    let mut file = fs::File::open(path).map_err(window_io_error)?;
    let before = file.metadata().map_err(window_io_error)?;
    if !before.is_file() { return Err(anyhow!("file_not_file")); }
    let token = file_change_token(&before)?;
    if expected_change_token.is_some_and(|expected| expected != token) { return Err(anyhow!("file_changed")); }
    let size = before.len();
    if offset >= size {
        return Ok(FileWindow { content: String::new(), start: size, end: size, size, change_token: token, starts_mid_line: false, ends_mid_line: false });
    }
    let requested = offset.min(size);
    let read_start = requested.saturating_sub(FILE_WINDOW_LOOKAROUND_BYTES);
    let payload_end = requested.saturating_add(limit).min(size);
    // Four bytes are enough to recognize a trailing UTF-8 scalar or CRLF without
    // adding any bytes to the returned content.
    let read_end = payload_end.saturating_add(4).min(size);
    let mut bytes = vec![0; (read_end - read_start) as usize];
    file.seek(SeekFrom::Start(read_start)).map_err(window_io_error)?;
    file.read_exact(&mut bytes).map_err(window_io_error)?;

    let requested_index = (requested - read_start) as usize;
    let file_end_index = (size - read_start) as usize;
    let line_start = bytes[..requested_index].iter().rposition(|byte| *byte == b'\n').map(|index| index + 1);
    let mut start_index = line_start.unwrap_or(requested_index);
    // A short caller limit must still advance past its requested offset. The normal
    // 256 KiB path has an 8 KiB lookaround, so retaining a preceding line is safe.
    if requested_index.saturating_sub(start_index) > limit as usize / 2 { start_index = requested_index; }
    advance_past_split_utf8_scalar(&bytes, &mut start_index)?;
    if start_index > 0 && start_index < bytes.len() && bytes[start_index - 1] == b'\r' && bytes[start_index] == b'\n' { start_index -= 1; }
    let tail_request = requested.saturating_add(limit) >= size;
    let (mut start_index, mut end_index, mut line_end) = if tail_request {
        // Never move a sequential next request forward: that would skip text. For
        // an explicit End jump use the final bounded fragment if its prior line
        // boundary is outside the last-window budget.
        let floor = file_end_index.saturating_sub(limit as usize);
        (start_index.max(floor), file_end_index, None)
    } else {
        let desired_end = start_index.saturating_add(limit as usize).min(bytes.len());
        let line_end = bytes[start_index..desired_end].iter().rposition(|byte| *byte == b'\n').map(|index| start_index + index + 1);
        (start_index, line_end.unwrap_or(desired_end), line_end)
    };
    advance_past_split_utf8_scalar(&bytes, &mut start_index)?;
    if start_index > 0 && start_index < bytes.len() && bytes[start_index - 1] == b'\r' && bytes[start_index] == b'\n' {
        if end_index.saturating_sub(start_index) >= limit as usize { start_index += 1; } else { start_index -= 1; }
    }
    if end_index < bytes.len() && end_index > start_index && bytes[end_index - 1] == b'\r' && bytes[end_index] == b'\n' { end_index -= 1; }
    let content_bytes = match std::str::from_utf8(&bytes[start_index..end_index]) {
        Ok(content) => content,
        Err(error) if error.error_len().is_none() && read_start + (end_index as u64) < size => {
            end_index = start_index + error.valid_up_to();
            std::str::from_utf8(&bytes[start_index..end_index]).expect("valid UTF-8 prefix")
        }
        Err(_) => return Err(anyhow!("binary_file")),
    };
    if content_bytes.as_bytes().contains(&0) { return Err(anyhow!("binary_file")); }
    let content = content_bytes.to_owned();
    let start = read_start + start_index as u64;
    let end = read_start + end_index as u64;
    if file_change_token(&fs::metadata(path).map_err(window_io_error)?)? != token { return Err(anyhow!("file_changed")); }
    line_end = line_end.filter(|line_end| *line_end == end_index);
    let starts_mid_line = start > 0 && (start_index == 0 || bytes[start_index - 1] != b'\n');
    Ok(FileWindow { content, start, end, size, change_token: token, starts_mid_line, ends_mid_line: end < size && line_end.is_none() })
}

/// The size + nanosecond mtime version fence, shared with the sheet host so the two
/// cannot drift (`design.md` §2).
pub(crate) fn file_change_token(metadata: &fs::Metadata) -> Result<String> {
    let modified = metadata.modified()?.duration_since(std::time::UNIX_EPOCH).map_err(|_| anyhow!("file_unavailable"))?;
    Ok(format!("{}:{}:{}", metadata.len(), modified.as_secs(), modified.subsec_nanos()))
}

fn window_io_error(error: std::io::Error) -> anyhow::Error {
    anyhow!(match error.kind() {
        ErrorKind::NotFound => "file_not_found",
        ErrorKind::UnexpectedEof => "file_changed",
        _ => "file_unavailable",
    })
}

/// If a requested byte falls inside a valid scalar, advance to its next boundary.
/// A stray continuation byte is binary data; never silently skip it.
fn advance_past_split_utf8_scalar(bytes: &[u8], start: &mut usize) -> Result<()> {
    if *start >= bytes.len() || bytes[*start] & 0b1100_0000 != 0b1000_0000 { return Ok(()); }
    let mut leader = *start;
    while leader > 0 && bytes[leader] & 0b1100_0000 == 0b1000_0000 { leader -= 1; }
    let width = match bytes.get(leader).copied() {
        Some(0b1100_0000..=0b1101_1111) => 2,
        Some(0b1110_0000..=0b1110_1111) => 3,
        Some(0b1111_0000..=0b1111_0111) => 4,
        _ => return Err(anyhow!("binary_file")),
    };
    let end = leader.saturating_add(width);
    if end <= *start || end > bytes.len() || std::str::from_utf8(&bytes[leader..end]).is_err() { return Err(anyhow!("binary_file")); }
    *start = end;
    Ok(())
}

pub fn write_document(
    root: &Path,
    relative: &str,
    content: &str,
    expected: &str,
) -> Result<(String, String)> {
    if content.len() > MAX_DOCUMENT_BYTES || content.as_bytes().contains(&0) {
        return Err(anyhow!("invalid_content"));
    }
    let path = scoped_path(root, relative, true)?;
    if fs::metadata(&path)?.permissions().readonly() {
        return Err(anyhow!("readonly_file"));
    }
    let existing = fs::read(&path)?;
    if fingerprint(&existing) != expected {
        return Err(anyhow!("file_conflict"));
    }
    replace_file_atomically(root, &path, content.as_bytes())?;
    Ok((fingerprint(content.as_bytes()), content.to_owned()))
}

/// A link, junction or other reparse point at `path` itself; its target is never
/// resolved here.
fn is_link(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    false
}

/// Creates a random temp file in `directory` exclusively, so a name that already
/// exists (a planted file, link or junction) is never reused or followed.
fn create_temporary_file(directory: &Path) -> Result<(fs::File, PathBuf)> {
    let mut collision = None;
    for _ in 0..8 {
        let path = directory.join(format!(".threadterm-{}.tmp", uuid::Uuid::new_v4()));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => collision = Some(error),
            Err(error) => return Err(error.into()),
        }
    }
    Err(collision.map_or_else(|| anyhow!("path_escape"), Into::into))
}

/// Best effort: make a rename durable on platforms that sync directories.
fn sync_directory(directory: &Path) {
    #[cfg(unix)]
    let _ = fs::File::open(directory).and_then(|handle| handle.sync_all());
    #[cfg(not(unix))]
    let _ = directory;
}

/// Atomically replaces `target` with `bytes` through a random sibling temp file
/// (F24). A link or junction planted at a predictable temp name cannot redirect
/// the write: the temp is created exclusively, neither it nor the target may be
/// a link, and the parent is canonicalized again after creation and before the
/// rename.
///
/// On failure only the temp file this call created is removed; the target keeps
/// its old content.
pub(crate) fn replace_file_atomically(root: &Path, target: &Path, bytes: &[u8]) -> Result<()> {
    let root = root.canonicalize()?;
    let parent = target
        .parent()
        .ok_or_else(|| anyhow!("invalid_path"))?;
    let directory = parent.canonicalize().map_err(|_| anyhow!("invalid_path"))?;
    if !path_is_within(&directory, &root)? {
        return Err(anyhow!("path_escape"));
    }
    if let Ok(metadata) = fs::symlink_metadata(target) {
        // Rename replaces a link rather than following it, but content must never
        // travel through a link or junction on the way in.
        if is_link(&metadata) || !metadata.is_file() {
            return Err(anyhow!("path_escape"));
        }
    }
    let (mut file, temporary) = create_temporary_file(&directory)?;
    let result = (|| -> Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // The directory must still be the one verified above: a junction swapped
        // in while the bytes were written would move the rename out of the root.
        let current = parent.canonicalize().map_err(|_| anyhow!("path_escape"))?;
        if !same_lexical_path(&current, &directory)? {
            return Err(anyhow!("path_escape"));
        }
        let expected = directory.join(
            temporary
                .file_name()
                .ok_or_else(|| anyhow!("path_escape"))?,
        );
        let resolved = temporary
            .canonicalize()
            .map_err(|_| anyhow!("path_escape"))?;
        if !same_lexical_path(&resolved, &expected)? {
            return Err(anyhow!("path_escape"));
        }
        // Rename is atomic when both paths share the same parent directory.
        fs::rename(&temporary, target)?;
        sync_directory(&directory);
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Runs Git outside the database lock with a bounded deadline. Errors keep the
/// `git_failed: <stderr>` shape of [`git`].
fn git_bounded(root: &Path, arguments: &[&str], timeout: Duration) -> Result<String> {
    crate::git_read::run_git(root, arguments, &[], None, timeout)
        .map(|stdout| String::from_utf8_lossy(&stdout).into_owned())
}

pub fn git(root: &Path, arguments: &[&str]) -> Result<String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(root).args(arguments);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().context("launching git")?;
    if !output.status.success() {
        return Err(anyhow!(
            "git_failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout).map_err(Into::into)
}

/// Git state is meaningful only for a verified worktree. A non-repository must
/// remain unavailable rather than impersonating a clean branch with zero counts.
pub fn git_status(root: &Path) -> Result<Value> {
    let reader = crate::git_selected_commit::GitStatusReader::new(root)?;
    use crate::git_selected_commit::joined;
    // Every Git call here is a read, and each one is a separate process (40–80 ms on Windows). Calls that do not
    // need each other's answer run side by side; their results are then checked in the original order, so the
    // returned status and every error are the ones the sequential reads gave (perf 11-18: 0.77 s → see progress).
    let (inside, operation) = std::thread::scope(|scope| {
        let operation = scope.spawn(|| git_operation(&reader, root));
        let inside = reader.read(&["rev-parse", "--is-inside-work-tree"]);
        (inside, joined(operation))
    });
    let inside = inside.map_err(|_| anyhow!("git_unavailable"))?;
    if inside.trim() != "true" {
        return Err(anyhow!("git_unavailable"));
    }
    let operation = operation?;
    for _ in 0..3 {
        // The fence: a snapshot before the reads, the identity after them.
        let selected_snapshot = reader.snapshot()?;
        let (branch, upstream, prefix, porcelain) = std::thread::scope(|scope| {
            // symbolic-ref works for an unborn branch; detached HEAD has no branch name.
            let branch = scope.spawn(|| reader.read(&["symbolic-ref", "--quiet", "--short", "HEAD"]).ok());
            let upstream = scope.spawn(|| {
                let upstream = reader
                    .read(&[
                        "rev-parse",
                        "--abbrev-ref",
                        "--symbolic-full-name",
                        "@{upstream}",
                    ])
                    .ok();
                let counts = upstream
                    .is_some()
                    .then(|| reader.read(&["rev-list", "--left-right", "--count", "@{upstream}...HEAD"]));
                (upstream, counts)
            });
            // Porcelain paths are repository-relative; the registered root may be a
            // subdirectory, so keep only entries below it and make them root-relative.
            let prefix = scope.spawn(|| reader.read(&["rev-parse", "--show-prefix"]));
            let porcelain = reader.read(&["status", "--porcelain=v1", "-z", "--untracked-files=all"]);
            (joined(branch), joined(upstream), joined(prefix), porcelain)
        });
        let (upstream, counts) = upstream;
        let (ahead, behind) = if let Some(counts) = counts {
            let counts = counts?;
            let values = counts
                .split_whitespace()
                .map(str::parse::<i64>)
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|_| anyhow!("git_failed"))?;
            if values.len() != 2 {
                return Err(anyhow!("git_failed"));
            }
            (values[1], values[0])
        } else {
            (0, 0)
        };
        let prefix = prefix?;
        let prefix = prefix.trim_end_matches(['\r', '\n']);
        let porcelain = porcelain?;
        let mut fields = porcelain.split('\0');
        let mut changes = Vec::new();
        while let Some(record) = fields.next() {
            if record.len() < 4 {
                continue;
            }
            let index = &record[..1];
            let worktree = &record[1..2];
            // -z renames are "XY new\0old\0" for either column (e.g. "RM").
            let original = if matches!(index, "R" | "C") || matches!(worktree, "R" | "C") {
                fields.next()
            } else {
                None
            };
            let Some(path) = crate::git_read::strip_prefix(prefix, &record[3..]) else {
                continue;
            };
            let mut change = serde_json::Map::new();
            change.insert("path".into(), json!(path));
            if let Some(original) =
                original.and_then(|value| crate::git_read::strip_prefix(prefix, value))
            {
                change.insert("originalPath".into(), json!(original));
            }
            change.insert("indexStatus".into(), json!(index));
            change.insert("worktreeStatus".into(), json!(worktree));
            change.insert("untracked".into(), json!(record.starts_with("??")));
            changes.push(Value::Object(change));
        }
        let after = reader.identity()?;
        if selected_snapshot["head"] != after["head"]
            || selected_snapshot["indexFingerprint"] != after["indexFingerprint"]
        {
            continue;
        }
        let mut status = serde_json::Map::new();
        status.insert("branch".into(), json!(branch.as_deref().map(str::trim)));
        status.insert("upstream".into(), json!(upstream.as_deref().map(str::trim)));
        status.insert("ahead".into(), json!(ahead));
        status.insert("behind".into(), json!(behind));
        status.insert("changes".into(), json!(changes));
        status.insert("selectedCommit".into(), selected_snapshot);
        if let Some(operation) = operation.clone() { status.insert("operation".into(), operation); }
        return Ok(Value::Object(status));
    }
    Err(anyhow!("git_status_changed"))
}

fn git_operation(reader: &crate::git_selected_commit::GitStatusReader, root: &Path) -> Result<Option<Value>> {
    let paths = reader.read(&["rev-parse", "--git-path", "MERGE_HEAD", "--git-path", "rebase-merge", "--git-path", "rebase-apply", "--git-path", "CHERRY_PICK_HEAD", "--git-path", "REVERT_HEAD"])?
        .lines().map(PathBuf::from).map(|path| if path.is_absolute() { path } else { root.join(path) }).collect::<Vec<_>>();
    if paths.len() != 5 { return Err(anyhow!("git_failed")); }
    let present = |index: usize| paths[index].exists();
    let head = |index: usize| fs::read_to_string(&paths[index]).ok().and_then(|value| value.lines().next().map(str::to_owned)).filter(|value| !value.is_empty());
    if present(0) {
        let mut operation = serde_json::Map::new();
        operation.insert("kind".into(), json!("merge"));
        if let Some(head) = head(0) { operation.insert("head".into(), json!(head)); }
        if let Ok(file) = fs::File::open(paths[0].parent().unwrap_or(root).join("MERGE_MSG")) {
            let mut message = Vec::with_capacity(4096);
            let _ = file.take(4096).read_to_end(&mut message);
            if let Some(message) = merge_message(&message) {
                operation.insert("message".into(), json!(message));
            }
        }
        return Ok(Some(Value::Object(operation)));
    }
    if present(1) || present(2) { return Ok(Some(json!({"kind":"rebase"}))); }
    for (index, kind) in [(3, "cherry-pick"), (4, "revert")] {
        if present(index) {
            let mut operation = serde_json::Map::new();
            operation.insert("kind".into(), json!(kind));
            if let Some(head) = head(index) {
                if matches!(head.len(), 40 | 64) && head.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    if let Ok(subject) = reader.read(&["log", "-1", "--format=%s", &head, "--"]) {
                        operation.insert("message".into(), json!(subject.trim_end_matches(['\r', '\n'])));
                    }
                }
                operation.insert("head".into(), json!(head));
            }
            return Ok(Some(Value::Object(operation)));
        }
    }
    Ok(None)
}

/// The 4 KiB read may end inside a UTF-8 code point. Trim only that incomplete
/// suffix; malformed bytes elsewhere are not silently replaced in the commit box.
fn merge_message(bytes: &[u8]) -> Option<String> {
    match std::str::from_utf8(bytes) {
        Ok(message) => Some(message.to_owned()),
        Err(error)
            if error.error_len().is_none()
                && bytes.len().saturating_sub(error.valid_up_to()) <= 3 => {
            std::str::from_utf8(&bytes[..error.valid_up_to()])
                .ok()
                .map(str::to_owned)
        }
        Err(_) => None,
    }
}

/// staged=false compares the index with the working file (editable side);
/// staged=true compares HEAD with the index. A missing side is empty text.
pub fn git_diff(root: &Path, path: &str, staged: bool) -> Result<Value> {
    crate::git_read::validate_relative(path)?;
    crate::git_read::repo_prefix(root)?;
    let target = scoped_path(root, path, false)?;
    let worktree = match fs::symlink_metadata(&target) {
        Ok(meta) if meta.is_file() => {
            // Re-check containment of an existing file through its canonical target.
            let target = scoped_path(root, path, true)?;
            if fs::metadata(&target)?.len() as usize > MAX_DOCUMENT_BYTES {
                return Err(anyhow!("file_too_large"));
            }
            Some(fs::read(target)?)
        }
        Ok(_) => return Err(anyhow!("file_reference_not_file")),
        Err(_) => None,
    };
    let unmerged = !git(root, &["ls-files", "-u", "-z", "--", path])?.is_empty();
    let index = if unmerged {
        None
    } else {
        crate::git_read::read_blob(root, "", path)?
    };
    let (old, new) = if staged {
        (
            crate::git_read::read_blob(root, "HEAD", path)?,
            index.clone(),
        )
    } else if unmerged {
        (
            crate::git_read::read_blob(root, "HEAD", path)?,
            worktree.clone(),
        )
    } else {
        (index.clone(), worktree.clone())
    };
    let fingerprint_value = fingerprint(worktree.as_deref().unwrap_or_default());
    let index_fingerprint = index.as_deref().map(fingerprint);
    let deleted = new.is_none();
    let old_text = crate::git_read::text_of(old.as_deref().unwrap_or_default());
    let new_text = crate::git_read::text_of(new.as_deref().unwrap_or_default());
    Ok(match (old_text, new_text) {
        (Some(old), Some(new)) => {
            json!({"path":path,"staged":staged,"oldText":old,"newText":new,"binary":false,"fingerprint":fingerprint_value,"indexFingerprint":index_fingerprint,"deleted":deleted})
        }
        _ => {
            json!({"path":path,"staged":staged,"oldText":"","newText":"","binary":true,"fingerprint":fingerprint_value,"indexFingerprint":index_fingerprint,"deleted":deleted})
        }
    })
}

pub fn fingerprint(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    fn file_reference_session(
        db: &Database,
        project_id: &str,
        cwd: &Path,
        provider: &str,
        operation_id: &str,
    ) -> crate::domain::Session {
        crate::session_configs::initialize(db).unwrap();
        let session = db
            .create_session(crate::db::CreateSession {
                project_id: Some(project_id),
                title: None,
                provider,
                mode: "chat",
                native_id: None,
                operation_id,
            })
            .unwrap();
        let root = workspace_root_for_cwd(db, project_id, cwd.to_str().unwrap()).unwrap();
        db.bind_session(&session.id, Some(root.to_str().unwrap()), None)
            .unwrap();
        crate::session_configs::save_new(
            db,
            &session.id,
            &crate::session_configs::LaunchSpec {
                provider: provider.into(),
                mode: "chat".into(),
                cwd: cwd.to_string_lossy().into_owned(),
                project_id: Some(project_id.into()),
                title: None,
                executable: None,
                args: Vec::new(),
            },
            None,
        )
        .unwrap();
        db.session_by_id(&session.id).unwrap().unwrap()
    }

    #[test]
    fn resolves_session_scoped_relative_absolute_text_and_image_references() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        let cwd = root.join("src");
        fs::create_dir_all(&cwd).unwrap();
        fs::write(root.join("中文 空格.md"), "# hello").unwrap();
        fs::write(root.join("page.html"), "<p>source only</p>").unwrap();
        fs::write(root.join("vector.svg"), "<svg/>").unwrap();
        fs::write(root.join("large.txt"), vec![b'x'; MAX_DOCUMENT_BYTES + 1]).unwrap();
        fs::write(root.join("pixel.png"), b"\x89PNG\r\n\x1a\nfixture").unwrap();
        fs::write(root.join("extensionless"), b"GIF89afixture").unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(root.to_str().unwrap(), Some("repo"), "resolve-project")
            .unwrap();
        let session = file_reference_session(&db, &project.id, &cwd, "codex", "resolve-session");

        let relative =
            resolve_file_reference(&db, &session.id, "../中文 空格.md", Some(7), Some(3)).unwrap();
        assert_eq!(relative["projectId"], project.id);
        assert_eq!(relative["path"], "中文 空格.md");
        assert_eq!(relative["kind"], "text");
        assert_eq!(relative["line"], 7);
        assert_eq!(relative["column"], 3);
        assert_eq!(
            resolve_file_reference(
                &db,
                &session.id,
                root.join("pixel.png").to_str().unwrap(),
                None,
                None,
            )
            .unwrap()["kind"],
            "image"
        );
        assert_eq!(
            resolve_file_reference(&db, &session.id, "../extensionless", None, None).unwrap()
                ["kind"],
            "image"
        );
        for path in ["../page.html", "../vector.svg", "../large.txt"] {
            assert_eq!(
                resolve_file_reference(&db, &session.id, path, None, None).unwrap()["kind"],
                "text"
            );
        }
        assert_eq!(read_document(&root, "large.txt").unwrap_err().to_string(), "file_too_large");
        let column_only =
            resolve_file_reference(&db, &session.id, "../page.html", None, Some(6)).unwrap();
        assert!(column_only.get("line").is_none());
        assert_eq!(column_only["column"], 6);
    }

    #[test]
    fn rejects_untrusted_or_unresolvable_file_references() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        let cwd = root.join("nested");
        let outside = temp.path().join("outside.txt");
        fs::create_dir_all(&cwd).unwrap();
        fs::write(&outside, "outside").unwrap();
        fs::write(root.join("inside.txt"), "inside").unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(root.to_str().unwrap(), Some("repo"), "reject-project")
            .unwrap();
        let session = file_reference_session(&db, &project.id, &cwd, "codex", "reject-session");

        for (path, line, column, expected) in [
            ("https://example.com/a.rs", None, None, "file_reference_uri"),
            ("file:///C:/work/a.rs", None, None, "file_reference_uri"),
            (
                "../inside.txt:alternate",
                None,
                None,
                "file_reference_invalid_path",
            ),
            ("missing.txt", None, None, "file_reference_not_found"),
            (".", None, None, "file_reference_not_file"),
            ("../..", None, None, "file_reference_outside_scope"),
            (
                "../inside.txt",
                Some(0),
                None,
                "file_reference_invalid_position",
            ),
            (
                "../inside.txt",
                Some(1_000_001),
                None,
                "file_reference_invalid_position",
            ),
            (
                "../inside.txt",
                None,
                Some(0),
                "file_reference_invalid_position",
            ),
        ] {
            assert_eq!(
                resolve_file_reference(&db, &session.id, path, line, column)
                    .unwrap_err()
                    .to_string(),
                expected
            );
        }
        assert_eq!(
            resolve_file_reference(&db, &session.id, outside.to_str().unwrap(), None, None,)
                .unwrap_err()
                .to_string(),
            "file_reference_outside_scope"
        );
        assert_eq!(
            resolve_file_reference(&db, &session.id, "bad\0path", None, None)
                .unwrap_err()
                .to_string(),
            "file_reference_invalid_path"
        );
        assert_eq!(
            resolve_file_reference(&db, &session.id, &"x".repeat(16 * 1024 + 1), None, None)
                .unwrap_err()
                .to_string(),
            "file_reference_invalid_path"
        );
    }

    #[test]
    fn relative_references_do_not_guess_shell_cwd_but_absolute_paths_still_resolve() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("shell.txt"), "shell").unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(root.to_str().unwrap(), Some("repo"), "shell-project")
            .unwrap();
        let session = file_reference_session(&db, &project.id, &root, "shell", "shell-session");
        assert_eq!(
            resolve_file_reference(&db, &session.id, "shell.txt", None, None)
                .unwrap_err()
                .to_string(),
            "file_reference_relative_requires_absolute"
        );
        assert_eq!(
            resolve_file_reference(
                &db,
                &session.id,
                root.join("shell.txt").to_str().unwrap(),
                None,
                None,
            )
            .unwrap()["path"],
            "shell.txt"
        );
    }

    #[test]
    fn identical_relative_names_remain_bound_to_the_source_worktree() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        let first = root.join("tree-one");
        let second = root.join("tree-two");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(first.join("same.txt"), "one").unwrap();
        fs::write(second.join("same.txt"), "two").unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(root.to_str().unwrap(), Some("repo"), "trees-project")
            .unwrap();
        db.transaction(|tx| {
            for (id, path) in [("tree-one", &first), ("tree-two", &second)] {
                tx.execute(
                    "INSERT INTO worktrees(id,project_id,path,branch,head,is_main,locked) VALUES(?,?,?,'main','head',0,0)",
                    params![id, project.id, path.to_string_lossy()],
                )?;
            }
            Ok(())
        })
        .unwrap();
        let first_session =
            file_reference_session(&db, &project.id, &first, "codex", "tree-session-one");
        let second_session =
            file_reference_session(&db, &project.id, &second, "codex", "tree-session-two");
        let first_result =
            resolve_file_reference(&db, &first_session.id, "same.txt", None, None).unwrap();
        let second_result =
            resolve_file_reference(&db, &second_session.id, "same.txt", None, None).unwrap();
        assert_eq!(first_result["path"], "same.txt");
        assert_eq!(second_result["path"], "same.txt");
        assert_ne!(first_result["worktreePath"], second_result["worktreePath"]);
        assert_eq!(
            first_result["worktreePath"],
            first.canonicalize().unwrap().to_string_lossy().as_ref()
        );
        assert_eq!(
            second_result["worktreePath"],
            second.canonicalize().unwrap().to_string_lossy().as_ref()
        );
    }

    #[test]
    fn resolver_requires_a_project_and_a_trusted_launch_config() {
        let temp = tempfile::tempdir().unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        crate::session_configs::initialize(&db).unwrap();
        let unconfigured = db
            .create_session(crate::db::CreateSession {
                project_id: None,
                title: None,
                provider: "codex",
                mode: "chat",
                native_id: None,
                operation_id: "unconfigured",
            })
            .unwrap();
        assert_eq!(
            resolve_file_reference(&db, &unconfigured.id, "a.txt", None, None)
                .unwrap_err()
                .to_string(),
            "file_reference_config_missing"
        );
        crate::session_configs::save_new(
            &db,
            &unconfigured.id,
            &crate::session_configs::LaunchSpec {
                provider: "codex".into(),
                mode: "chat".into(),
                cwd: temp.path().to_string_lossy().into_owned(),
                project_id: None,
                title: None,
                executable: None,
                args: Vec::new(),
            },
            None,
        )
        .unwrap();
        assert_eq!(
            resolve_file_reference(&db, &unconfigured.id, "a.txt", None, None)
                .unwrap_err()
                .to_string(),
            "file_reference_project_missing"
        );
        assert_eq!(
            resolve_file_reference(&db, "missing", "a.txt", None, None)
                .unwrap_err()
                .to_string(),
            "file_reference_session_not_found"
        );
    }

    #[test]
    fn canonical_containment_rejects_a_link_outside_the_registered_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        let outside = temp.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), "secret").unwrap();
        let link = root.join("escape");
        #[cfg(windows)]
        {
            let status = Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(&outside)
                .status()
                .unwrap();
            assert!(status.success(), "junction fixture must be created");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(root.to_str().unwrap(), Some("repo"), "link-project")
            .unwrap();
        let session = file_reference_session(&db, &project.id, &root, "codex", "link-session");
        assert_eq!(
            resolve_file_reference(&db, &session.id, "escape/secret.txt", None, None)
                .unwrap_err()
                .to_string(),
            "file_reference_outside_scope"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_drive_unc_and_verbatim_paths_are_not_misclassified_as_uris() {
        for path in [
            r"D:\Repo\中文 空格\file.rs",
            r"\\server\share\Repo\file.rs",
            r"\\?\D:\Repo\file.rs",
            r"\\?\UNC\server\share\Repo\file.rs",
        ] {
            assert!(!looks_like_uri(path), "{path}");
        }
        assert_eq!(
            lexical_components(Path::new(r"\\server\share\Repo\file.rs")).unwrap(),
            lexical_components(Path::new(r"\\?\UNC\server\share\Repo\file.rs")).unwrap()
        );
        assert_eq!(
            lexical_components(Path::new(r"D:\Repo\file.rs")).unwrap(),
            lexical_components(Path::new(r"\\?\D:\Repo\file.rs")).unwrap()
        );
    }
    #[test]
    fn reports_non_repository_git_status_as_unavailable() {
        let temp = tempfile::tempdir().unwrap();
        assert!(git_status(temp.path())
            .unwrap_err()
            .to_string()
            .contains("git_unavailable"));
    }
    #[test]
    fn rejects_parent_and_junction_escape() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("safe.txt"), "one").unwrap();
        assert!(scoped_path(temp.path(), "../safe.txt", true).is_err());
        assert!(scoped_path(temp.path(), "safe.txt", true).is_ok());
    }
    #[test]
    fn fences_write_by_fingerprint() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("a.txt"), "one").unwrap();
        let (fingerprint, _) = read_document(temp.path(), "a.txt").unwrap();
        fs::write(temp.path().join("a.txt"), "changed").unwrap();
        assert!(write_document(temp.path(), "a.txt", "two", &fingerprint).is_err());
    }

    /// A file link where the old code put its predictable temp file (a hard link
    /// on Windows, a symlink elsewhere) must not receive the content.
    fn link_file(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        fs::hard_link(target, link).unwrap();
    }

    /// A directory junction (Windows) or directory symlink (elsewhere).
    #[allow(dead_code)]
    fn link_directory(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            // Junctions need no privilege, unlike symlinks.
            let status = Command::new("cmd")
                .arg("/c")
                .arg("mklink")
                .arg("/J")
                .arg(link)
                .arg(target)
                .output()
                .unwrap()
                .status;
            assert!(status.success(), "creating the junction failed");
        }
    }

    fn temporary_leftovers(directory: &Path) -> Vec<String> {
        fs::read_dir(directory)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.starts_with(".threadterm-"))
            .collect()
    }

    /// F24: the old save wrote `<name>.threadterm-<pid>` next to the target with
    /// an ordinary `fs::write`, so a link planted at that name redirected it.
    #[test]
    fn a_link_planted_at_the_old_temp_name_cannot_redirect_the_write() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        let outside = temp.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(root.join("notes.md"), "one").unwrap();
        fs::write(outside.join("planted.txt"), "outside").unwrap();
        let (expected, _) = read_document(&root, "notes.md").unwrap();
        let planted = root.join(format!("notes.threadterm-{}", std::process::id()));
        link_file(&outside.join("planted.txt"), &planted);

        let (_, content) = write_document(&root, "notes.md", "two", &expected).unwrap();
        assert_eq!(content, "two");
        assert_eq!(fs::read_to_string(root.join("notes.md")).unwrap(), "two");
        assert_eq!(
            fs::read_to_string(outside.join("planted.txt")).unwrap(),
            "outside",
            "the planted link received the saved content"
        );
        assert!(temporary_leftovers(&root).is_empty());
    }

    /// A junction planted at the old temp name must neither break nor redirect a
    /// save.
    #[cfg(windows)]
    #[test]
    fn a_junction_at_the_old_temp_name_cannot_redirect_the_write() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        let outside = temp.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(root.join("notes.md"), "one").unwrap();
        let (expected, _) = read_document(&root, "notes.md").unwrap();
        let planted = root.join(format!("notes.threadterm-{}", std::process::id()));
        link_directory(&outside, &planted);

        write_document(&root, "notes.md", "two", &expected).unwrap();
        assert_eq!(fs::read_to_string(root.join("notes.md")).unwrap(), "two");
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        assert!(fs::symlink_metadata(&planted)
            .map(|metadata| is_link(&metadata))
            .unwrap_or(false));
        assert!(temporary_leftovers(&root).is_empty());
    }

    /// A target that is itself a link is refused instead of being written through.
    /// A Windows symlink needs a privilege the test runner may not have; the
    /// refusal is skipped when the link cannot be created at all.
    #[test]
    fn a_linked_target_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        let outside = temp.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("real.txt"), "outside").unwrap();
        let linked = root.join("linked.md");
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.join("real.txt"), &linked).unwrap();
        #[cfg(windows)]
        if std::os::windows::fs::symlink_file(outside.join("real.txt"), &linked).is_err() {
            // Developer Mode / the symlink privilege is unavailable here.
            return;
        }

        let error = replace_file_atomically(&root, &linked, b"two").unwrap_err();
        assert_eq!(error.to_string(), "path_escape");
        assert_eq!(
            fs::read_to_string(outside.join("real.txt")).unwrap(),
            "outside"
        );
        assert!(temporary_leftovers(&root).is_empty());
    }

    /// F24: `with_extension` gave `a.md` and `a.txt` the same temp name, so two
    /// concurrent saves clobbered each other's temp file.
    #[test]
    fn concurrent_saves_never_share_a_temporary_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        fs::write(root.join("a.md"), "md-0").unwrap();
        fs::write(root.join("a.txt"), "txt-0").unwrap();
        for round in 1..=200 {
            let (md, _) = read_document(&root, "a.md").unwrap();
            let (txt, _) = read_document(&root, "a.txt").unwrap();
            let expected_md = format!("md-{round}");
            let expected_txt = format!("txt-{round}");
            std::thread::scope(|scope| {
                let markdown = {
                    let root = &root;
                    let expected_md = &expected_md;
                    scope.spawn(move || write_document(root, "a.md", expected_md, &md))
                };
                let text = {
                    let root = &root;
                    let expected_txt = &expected_txt;
                    scope.spawn(move || write_document(root, "a.txt", expected_txt, &txt))
                };
                markdown.join().unwrap().unwrap();
                text.join().unwrap().unwrap();
            });
            assert_eq!(
                fs::read_to_string(root.join("a.md")).unwrap(),
                expected_md,
                "a concurrent save overwrote a.md"
            );
            assert_eq!(
                fs::read_to_string(root.join("a.txt")).unwrap(),
                expected_txt,
                "a concurrent save overwrote a.txt"
            );
        }
        assert!(temporary_leftovers(&root).is_empty());
    }

    /// A failed rename keeps the old content and leaves no temp file behind.
    /// Windows refuses to replace a read-only target with a rename; elsewhere the
    /// same failure is produced by a target inside a read-only directory.
    #[test]
    fn a_failed_rename_leaves_the_target_intact_and_no_temporary_file_behind() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("doc.md"), "old").unwrap();
        #[cfg(windows)]
        {
            let mut permissions = fs::metadata(root.join("doc.md")).unwrap().permissions();
            permissions.set_readonly(true);
            fs::set_permissions(root.join("doc.md"), permissions).unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&root, fs::Permissions::from_mode(0o555)).unwrap();
        }

        assert!(replace_file_atomically(&root, &root.join("doc.md"), b"new").is_err());
        assert_eq!(fs::read_to_string(root.join("doc.md")).unwrap(), "old");
        assert!(temporary_leftovers(&root).is_empty(), "a temp file was left behind");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        }
        #[cfg(windows)]
        {
            let mut permissions = fs::metadata(root.join("doc.md")).unwrap().permissions();
            permissions.set_readonly(false);
            fs::set_permissions(root.join("doc.md"), permissions).unwrap();
        }
    }
    #[test]
    fn real_git_temp_repository() {
        let temp = tempfile::tempdir().unwrap();
        git(temp.path(), &["init"]).unwrap();
        assert!(git(temp.path(), &["status", "--porcelain"])
            .unwrap()
            .is_empty());
    }
    #[test]
    fn git_status_snapshot_keeps_partial_changes_and_space_prefixed_scope() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        git(root, &["init"]).unwrap();
        git(root, &["config", "user.email", "tests@threadterm.invalid"]).unwrap();
        git(root, &["config", "user.name", "ThreadTerm Tests"]).unwrap();
        let nested = root.join(" leading space");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("partial.txt"), "base\n").unwrap();
        fs::write(root.join("outside.txt"), "base\n").unwrap();
        git(root, &["add", "."]).unwrap();
        git(root, &["commit", "-m", "base"]).unwrap();
        fs::write(nested.join("partial.txt"), "staged\n").unwrap();
        git(root, &["add", "."]).unwrap();
        fs::write(nested.join("partial.txt"), "unstaged remainder\n").unwrap();
        fs::write(root.join("outside.txt"), "outside change\n").unwrap();
        let before = fs::read(root.join(".git/index")).unwrap();
        let status = git_status(&nested).unwrap();
        let changes = status["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0]["path"], "partial.txt");
        assert_eq!(changes[0]["indexStatus"], "M");
        assert_eq!(changes[0]["worktreeStatus"], "M");
        assert_eq!(status["selectedCommit"]["head"]["oid"], git(root, &["rev-parse", "HEAD"]).unwrap().trim());
        let staged_entries = git(root, &["ls-files", "--stage", "-z"]).unwrap();
        assert_eq!(status["selectedCommit"]["indexFingerprint"], hex::encode(Sha256::digest(staged_entries.as_bytes())));
        assert!(status["selectedCommit"]["supported"].is_boolean());
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), before);
    }
    #[test]
    fn git_status_reports_and_clears_a_bounded_merge_operation_in_a_linked_worktree() {
        let temp = tempfile::tempdir().unwrap(); let root = temp.path().join("main"); fs::create_dir(&root).unwrap();
        git(&root, &["init"]).unwrap(); git(&root, &["config", "user.email", "tests@threadterm.invalid"]).unwrap(); git(&root, &["config", "user.name", "ThreadTerm Tests"]).unwrap();
        fs::write(root.join("a.txt"), "base\n").unwrap(); git(&root, &["add", "a.txt"]).unwrap(); git(&root, &["commit", "-m", "base"]).unwrap();
        git(&root, &["checkout", "-b", "topic"]).unwrap(); fs::write(root.join("a.txt"), "topic\n").unwrap(); git(&root, &["commit", "-am", "topic"]).unwrap();
        git(&root, &["checkout", "master"]).unwrap(); fs::write(root.join("a.txt"), "main\n").unwrap(); git(&root, &["commit", "-am", "main"]).unwrap();
        let linked = temp.path().join("linked"); git(&root, &["worktree", "add", linked.to_str().unwrap(), "topic"]).unwrap(); assert!(git(&linked, &["merge", "master"]).is_err());
        let message = git(&linked, &["rev-parse", "--git-path", "MERGE_MSG"]).unwrap(); let message = PathBuf::from(message.trim()); let message = if message.is_absolute() { message } else { linked.join(message) }; fs::write(&message, "x".repeat(5000)).unwrap();
        let status = git_status(&linked).unwrap(); assert_eq!(status["operation"]["kind"], "merge"); assert!(status["operation"]["head"].is_string()); assert_eq!(status["operation"]["message"].as_str().unwrap().len(), 4096);
        fs::write(&message, format!("{}é", "x".repeat(4095))).unwrap();
        assert_eq!(git_status(&linked).unwrap()["operation"]["message"], "x".repeat(4095));
        git(&linked, &["merge", "--abort"]).unwrap(); assert!(git_status(&linked).unwrap().get("operation").is_none());
        for (marker, kind, directory) in [("rebase-merge", "rebase", true), ("CHERRY_PICK_HEAD", "cherry-pick", false), ("REVERT_HEAD", "revert", false)] {
            let marker_path = git(&linked, &["rev-parse", "--git-path", marker]).unwrap();
            let marker_path = PathBuf::from(marker_path.trim()); let marker_path = if marker_path.is_absolute() { marker_path } else { linked.join(marker_path) };
            if directory { fs::create_dir(&marker_path).unwrap(); } else { fs::write(&marker_path, "deadbeef\n").unwrap(); }
            assert_eq!(git_status(&linked).unwrap()["operation"]["kind"], kind);
            if directory { fs::remove_dir(&marker_path).unwrap(); } else { fs::remove_file(&marker_path).unwrap(); }
        }
    }
    #[test]
    fn worktree_and_branch_payloads_preserve_nullable_and_optional_fields() {
        let detached = worktree_json(
            "worktree",
            "project",
            "C:\\missing",
            None,
            "head",
            false,
            false,
        );
        assert!(detached["branch"].is_null());
        let temp = tempfile::tempdir().unwrap();
        git(temp.path(), &["init"]).unwrap();
        git(
            temp.path(),
            &["config", "user.email", "tests@threadterm.invalid"],
        )
        .unwrap();
        git(temp.path(), &["config", "user.name", "ThreadTerm Tests"]).unwrap();
        fs::write(temp.path().join("README.md"), "initial").unwrap();
        git(temp.path(), &["add", "README.md"]).unwrap();
        git(temp.path(), &["commit", "-m", "initial"]).unwrap();
        let rows = branches(temp.path()).unwrap();
        assert!(rows
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("upstream").is_none()));
    }
    #[test]
    fn cwd_root_resolution_selects_the_closest_registered_project() {
        let temp = tempfile::tempdir().unwrap();
        let outer = temp.path().join("outer");
        let nested = outer.join("nested");
        let cwd = nested.join("src");
        fs::create_dir_all(&cwd).unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let outer_project = db
            .add_project(outer.to_str().unwrap(), Some("outer"), "outer-project")
            .unwrap();
        let nested_project = db
            .add_project(nested.to_str().unwrap(), Some("nested"), "nested-project")
            .unwrap();
        assert_eq!(
            workspace_root_for_cwd(&db, &nested_project.id, cwd.to_str().unwrap()).unwrap(),
            nested.canonicalize().unwrap()
        );
        assert!(
            workspace_root_for_cwd(&db, &outer_project.id, cwd.to_str().unwrap())
                .unwrap_err()
                .to_string()
                .contains("selected_project_mismatch")
        );
    }
    #[test]
    fn cwd_root_resolution_accepts_duplicate_path_spellings_of_the_same_directory() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let first = db
            .add_project(root.to_str().unwrap(), Some("first"), "dup-a")
            .unwrap();
        let spelled = format!("{}{}", root.to_str().unwrap(), std::path::MAIN_SEPARATOR);
        let second = db.add_project(&spelled, Some("second"), "dup-b").unwrap();
        let canonical = root.canonicalize().unwrap();
        assert_eq!(
            workspace_root_for_cwd(&db, &first.id, root.to_str().unwrap()).unwrap(),
            canonical
        );
        assert_eq!(
            workspace_root_for_cwd(&db, &second.id, root.to_str().unwrap()).unwrap(),
            canonical
        );
    }
    #[test]
    fn cwd_root_resolution_lets_a_worktree_own_a_path_without_a_nested_project() {
        let temp = tempfile::tempdir().unwrap();
        let outer = temp.path().join("outer");
        let nested = outer.join("nested");
        fs::create_dir_all(&nested).unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let outer_project = db
            .add_project(outer.to_str().unwrap(), Some("outer"), "outer-wt")
            .unwrap();
        db.transaction(|tx| {
            tx.execute(
                "INSERT INTO worktrees(id,project_id,path,branch,head,is_main,locked) VALUES('wt',?,?, 'main','head',0,0)",
                params![outer_project.id, nested.to_str().unwrap()],
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            workspace_root_for_cwd(&db, &outer_project.id, nested.to_str().unwrap()).unwrap(),
            nested.canonicalize().unwrap()
        );
        assert_eq!(
            project_for_cwd(&db, nested.to_str().unwrap()).unwrap(),
            Some(outer_project.id)
        );
    }
    #[test]
    fn project_for_cwd_uses_the_unique_closest_project() {
        let temp = tempfile::tempdir().unwrap();
        let outer = temp.path().join("outer");
        let nested = outer.join("nested");
        let outside = temp.path().join("outside");
        fs::create_dir_all(nested.join("src")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let outer_project = db
            .add_project(outer.to_str().unwrap(), Some("outer"), "attribution-outer")
            .unwrap();
        db.transaction(|tx| {
            tx.execute(
                "INSERT INTO worktrees(id,project_id,path,branch,head,is_main,locked) VALUES('attribution-wt',?,?, 'main','head',0,0)",
                params![outer_project.id, nested.to_str().unwrap()],
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            project_for_cwd(&db, nested.join("src").to_str().unwrap()).unwrap(),
            Some(outer_project.id.clone())
        );
        let nested_project = db
            .add_project(nested.to_str().unwrap(), Some("nested"), "attribution-nested")
            .unwrap();
        assert_eq!(
            project_for_cwd(&db, nested.join("src").to_str().unwrap()).unwrap(),
            Some(nested_project.id)
        );
        assert_eq!(
            project_for_cwd(&db, outside.to_str().unwrap()).unwrap(),
            None
        );
        let spelled = format!("{}{}", nested.to_str().unwrap(), std::path::MAIN_SEPARATOR);
        db.add_project(&spelled, Some("duplicate"), "attribution-duplicate")
            .unwrap();
        assert_eq!(
            project_for_cwd(&db, nested.to_str().unwrap()).unwrap(),
            None
        );
        assert_eq!(
            project_for_cwd(&db, outer.to_str().unwrap()).unwrap(),
            Some(outer_project.id)
        );
    }
    #[test]
    fn project_for_cwd_rejects_ambiguous_worktree_roots() {
        let temp = tempfile::tempdir().unwrap();
        let first_root = temp.path().join("first");
        let second_root = temp.path().join("second");
        let worktree = temp.path().join("worktree");
        fs::create_dir_all(&first_root).unwrap();
        fs::create_dir_all(&second_root).unwrap();
        fs::create_dir_all(&worktree).unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let first = db
            .add_project(first_root.to_str().unwrap(), Some("first"), "ambiguous-first")
            .unwrap();
        let second = db
            .add_project(second_root.to_str().unwrap(), Some("second"), "ambiguous-second")
            .unwrap();
        let alternate = format!("{}{}", worktree.to_str().unwrap(), std::path::MAIN_SEPARATOR);
        db.transaction(|tx| {
            tx.execute(
                "INSERT INTO worktrees(id,project_id,path,branch,head,is_main,locked) VALUES('ambiguous-wt-1',?,?, 'main','head',0,0)",
                params![first.id, worktree.to_str().unwrap()],
            )?;
            tx.execute(
                "INSERT INTO worktrees(id,project_id,path,branch,head,is_main,locked) VALUES('ambiguous-wt-2',?,?, 'main','head',0,0)",
                params![second.id, alternate],
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(project_for_cwd(&db, worktree.to_str().unwrap()).unwrap(), None);
        assert!(project_for_cwd(&db, &worktree.join("missing").to_string_lossy()).is_err());
    }
    #[test]
    fn dispatch_fences_files_and_revisions() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("a.txt"), "one").unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(temp.path().to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let read = dispatch(
            &db,
            "filesystem.read",
            &json!({"projectId":project.id,"path":"a.txt"}),
        )
        .unwrap()
        .unwrap();
        let fp = read["fingerprint"].as_str().unwrap();
        let write=dispatch(&db,"filesystem.write",&json!({"projectId":project.id,"path":"a.txt","content":"two","expectedFingerprint":fp,"operationId":"write-op"})).unwrap().unwrap();
        assert_eq!(write["content"], "two");
        // F16: an editor save is a worktree change the side bar's Git status must hear about once.
        let event = db
            .transaction(|tx| {
                tx.query_row(
                    "SELECT data FROM outbox ORDER BY seq DESC LIMIT 1",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .map_err(Into::into)
            })
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&event).unwrap(),
            json!({"kind":"git","projectId":project.id,"worktreePath":null})
        );
        assert!(dispatch(&db,"filesystem.write",&json!({"projectId":project.id,"path":"a.txt","content":"three","expectedFingerprint":fp,"operationId":"stale-write"})).is_err());
        let draft=dispatch(&db,"draft.put",&json!({"projectId":project.id,"path":"a.txt","content":"draft","baseFingerprint":"x","expectedRevision":0,"operationId":"draft-op"})).unwrap().unwrap();
        assert_eq!(draft["revision"], 1);
        assert!(dispatch(&db,"draft.put",&json!({"projectId":project.id,"path":"a.txt","content":"bad","baseFingerprint":"x","expectedRevision":0,"operationId":"draft-stale"})).is_err());
        assert!(dispatch(
            &db,
            "draft.list",
            &json!({"projectId":project.id,"worktreePath":temp.path().join("a.txt").to_string_lossy()})
        )
        .is_err());
        let entries = dispatch(
            &db,
            "filesystem.list",
            &json!({"projectId":project.id,"path":""}),
        )
        .unwrap()
        .unwrap();
        assert!(entries
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| !entry.get("size").is_some_and(Value::is_null)));
        fs::write(temp.path().join("pixel.png"), b"\x89PNG\r\n\x1a\nfixture").unwrap();
        let image = dispatch(
            &db,
            "filesystem.image",
            &json!({"projectId":project.id,"path":"pixel.png"}),
        )
        .unwrap()
        .unwrap();
        assert_eq!(image["mime"], "image/png");
        assert!(dispatch(
            &db,
            "filesystem.image",
            &json!({"projectId":project.id,"path":"a.txt"})
        )
        .is_err());
        assert!(dispatch(
            &db,
            "filesystem.image",
            &json!({"projectId":project.id,"path":"../pixel.png"})
        )
        .is_err());
        let layout = json!({"kind":"pane","id":"p","tabs":[],"activeTabId":null});
        let workspace=dispatch(&db,"workspace.save",&json!({"name":"main","projectId":project.id,"worktreePath":temp.path().to_string_lossy(),"layout":layout,"expectedRevision":0,"operationId":"workspace-op"})).unwrap().unwrap();
        assert_eq!(workspace["revision"], 1);
        assert_eq!(workspace["projectId"], project.id);
        assert_eq!(
            workspace["worktreePath"].as_str(),
            Some(temp.path().to_string_lossy().as_ref())
        );
        assert!(dispatch(&db,"workspace.save",&json!({"id":workspace["id"],"name":"main","layout":workspace["layout"],"expectedRevision":0,"operationId":"workspace-stale"})).is_err());
    }
    #[test]
    fn validates_the_same_workspace_bounds_as_the_protocol() {
        let valid = json!({"kind":"split","id":"root","direction":"horizontal","ratio":0.5,"first":{"kind":"pane","id":"left","tabs":[{"id":"session","kind":"session","sessionId":"s"}],"activeTabId":"session"},"second":{"kind":"pane","id":"right","tabs":[{"id":"file","kind":"file","projectId":"p","path":"src/lib.rs"}],"activeTabId":"file"}});
        assert!(validate_layout(&valid).is_ok());
        let duplicate_ids = json!({"kind":"split","id":"same","direction":"horizontal","ratio":0.5,"first":{"kind":"pane","id":"same","tabs":[],"activeTabId":null},"second":{"kind":"pane","id":"right","tabs":[],"activeTabId":null}});
        assert!(validate_layout(&duplicate_ids).is_err());
        let invalid_tab = json!({"kind":"pane","id":"p","tabs":[{"id":"file","kind":"file","projectId":"p","path":""}],"activeTabId":"file"});
        assert!(validate_layout(&invalid_tab).is_err());
        let map_layout = |tab: Value| json!({"kind":"pane","id":"p","tabs":[tab],"activeTabId":"map"});
        for session_id in ["s".to_owned(), "x".repeat(256), "😀".repeat(128)] {
            assert!(validate_layout(&map_layout(json!({"id":"map","kind":"map","sessionId":session_id}))).is_ok());
        }
        for tab in [
            json!({"id":"map","kind":"map"}),
            json!({"id":"map","kind":"map","sessionId":""}),
            json!({"id":"map","kind":"map","sessionId":42}),
            json!({"id":"map","kind":"map","sessionId":null}),
            json!({"id":"map","kind":"map","sessionId":"x".repeat(257)}),
            json!({"id":"map","kind":"map","sessionId":"😀".repeat(129)}),
            json!({"id":"map","kind":"map","sessionId":"s","ownerSessionId":"s"}),
            json!({"id":"map","kind":"map","sessionId":"s","ownerSessionId":null}),
            json!({"id":"map","kind":"unknown","sessionId":"s"}),
        ] {
            assert!(validate_layout(&map_layout(tab.clone())).is_err(), "{tab}");
        }
    }
    #[test]
    fn roundtable_tabs_match_the_protocol_without_an_owner() {
        let layout = |tab: Value| json!({"kind":"pane","id":"p","tabs":[tab],"activeTabId":"rt"});
        for (id, title) in [("room".to_owned(), "Roundtable".to_owned()), ("😀".repeat(128), "圆桌".repeat(85)), ("x".repeat(256), "x".repeat(512))] {
            assert!(validate_layout(&layout(json!({"id":"rt","kind":"roundtable","roundtableId":id,"title":title}))).is_ok());
        }
        for tab in [
            json!({"id":"rt","kind":"roundtable","title":"Room"}),
            json!({"id":"rt","kind":"roundtable","roundtableId":"","title":"Room"}),
            json!({"id":"rt","kind":"roundtable","roundtableId":"x".repeat(257),"title":"Room"}),
            json!({"id":"rt","kind":"roundtable","roundtableId":"room","title":"x".repeat(513)}),
            json!({"id":"rt","kind":"roundtable","roundtableId":"room","title":"bad\nlabel"}),
            json!({"id":"rt","kind":"roundtable","roundtableId":"room","title":"Room","ownerSessionId":null}),
        ] {
            assert!(validate_layout(&layout(tab.clone())).is_err(), "{tab}");
        }
    }
    #[test]
    fn usage_tabs_are_independent_and_carry_only_an_optional_bounded_project() {
        let layout = |tab: Value| json!({"kind":"pane","id":"p","tabs":[tab],"activeTabId":"u"});
        for tab in [
            json!({"id":"u","kind":"usage"}),
            json!({"id":"u","kind":"usage","projectId":"project-a"}),
            json!({"id":"u","kind":"usage","projectId":"x".repeat(256)}),
            json!({"id":"u","kind":"usage","projectId":"😀".repeat(128)}),
        ] {
            assert!(validate_layout(&layout(tab.clone())).is_ok(), "{tab}");
        }
        for tab in [
            json!({"id":"u","kind":"usage","projectId":""}),
            json!({"id":"u","kind":"usage","projectId":4}),
            json!({"id":"u","kind":"usage","projectId":"x".repeat(257)}),
            json!({"id":"u","kind":"usage","projectId":"😀".repeat(129)}),
            json!({"id":"u","kind":"usage","projectId":null}),
            json!({"id":"u","kind":"usage","ownerSessionId":"session-a"}),
            json!({"id":"u","kind":"usage","ownerSessionId":null}),
        ] {
            assert!(validate_layout(&layout(tab.clone())).is_err(), "{tab}");
        }
    }
    #[test]
    fn side_bar_browser_pages_save_with_the_workspace_and_survive_layout_only_saves() {
        let temp = tempfile::tempdir().unwrap();
        let db = Database::open(&temp.path().join("runtime.sqlite")).unwrap();
        initialize(&db).unwrap();
        let layout = json!({"kind":"pane","id":"p","tabs":[],"activeTabId":null});
        let page = |n: u8| json!({"id":format!("workspace-browser:0f8e1c1e-6a52-4d36-9d0e-6f3f7b6d2a1{n}"),"url":"http://localhost:5173/","title":"Vite"});
        let saved = dispatch(&db,"workspace.save",&json!({"name":"w","layout":layout,"panelTabs":[page(1)],"expectedRevision":0,"operationId":"panel-1"})).unwrap().unwrap();
        assert_eq!(saved["panelTabs"][0]["id"], page(1)["id"]);
        let listed = || db.snapshot().unwrap().workspaces.into_iter().find(|w| w["id"] == saved["id"]).unwrap();
        assert_eq!(listed()["panelTabs"], json!([page(1)]));
        // A layout-only save (pane changes) keeps the pages; an array replaces them; an empty array clears them.
        dispatch(&db,"workspace.save",&json!({"id":saved["id"],"name":"w","layout":layout,"expectedRevision":1,"operationId":"panel-2"})).unwrap().unwrap();
        assert_eq!(listed()["panelTabs"], json!([page(1)]));
        dispatch(&db,"workspace.save",&json!({"id":saved["id"],"name":"w","layout":layout,"panelTabs":[page(2)],"expectedRevision":2,"operationId":"panel-3"})).unwrap().unwrap();
        assert_eq!(listed()["panelTabs"], json!([page(2)]));
        dispatch(&db,"workspace.save",&json!({"id":saved["id"],"name":"w","layout":layout,"panelTabs":[],"expectedRevision":3,"operationId":"panel-4"})).unwrap().unwrap();
        assert!(listed().get("panelTabs").is_none());
        for invalid in [
            json!([{"id":"web","url":"http://localhost/"}]),
            json!([{"id":"workspace-browser:not-a-uuid","url":"http://localhost/"}]),
            json!([page(1), page(1)]),
            json!([{"id":page(1)["id"],"url":"file:///C:/x"}]),
            json!([{"id":page(1)["id"],"url":"threadterm://new-tab"}]),
            json!([{"id":page(1)["id"],"url":"http://localhost/","title":"a\u{7}"}]),
            json!([{"id":page(1)["id"],"url":"http://localhost/","extra":1}]),
            json!({"id":page(1)["id"]}),
            json!((0..21).map(|i| json!({"id":format!("workspace-browser:0f8e1c1e-6a52-4d36-9d0e-6f3f7b6d2a{i:02}"),"url":"http://localhost/"})).collect::<Vec<_>>()),
        ] {
            assert_eq!(validate_panel_tabs(&invalid).unwrap_err().to_string(), "invalid_workspace_panel_tabs", "{invalid}");
        }
    }

    #[test]
    fn web_tabs_accept_only_http_pages_without_an_owner() {
        let layout = |tab: Value| json!({"kind":"pane","id":"p","tabs":[tab],"activeTabId":"w"});
        for url in ["http://localhost:5173/", "https://127.0.0.1:8443/app?x=1#top", "http://[::1]:3000"] {
            assert!(validate_layout(&layout(json!({"id":"w","kind":"web","url":url}))).is_ok(), "{url}");
        }
        let long = format!("http://localhost/{}", "a".repeat(2048));
        for url in [json!("file:///C:/Windows/win.ini"), json!("javascript:alert(1)"), json!("localhost:3000"), json!("http://"), json!("http://local host/"), json!("http://x/\u{85}"), json!(long), json!(""), json!(3), Value::Null] {
            assert!(validate_layout(&layout(json!({"id":"w","kind":"web","url":url}))).is_err(), "{url}");
        }
        assert!(validate_layout(&layout(json!({"id":"w","kind":"web"}))).is_err());
        // Owned views are reached only through a file header, which a web page does not have.
        assert!(validate_layout(&layout(json!({"id":"w","kind":"web","url":"http://localhost:3000","ownerSessionId":"session-a"}))).is_err());
    }
    #[test]
    fn web_tab_titles_use_a_bounded_utf8_control_free_contract() {
        let layout = |title: Value| json!({"kind":"pane","id":"p","tabs":[{"id":"w","kind":"web","url":"https://example.test/","title":title}],"activeTabId":"w"});
        for title in [String::new(), "a".repeat(512), "\u{1f600}".repeat(128)] {
            assert!(validate_layout(&layout(json!(title))).is_ok());
        }
        for title in [Value::Null, json!(4), json!("a".repeat(513)), json!("\u{1f600}".repeat(129)), json!("a\nb"), json!("a\u{85}b"), json!("a\u{7f}b")] {
            assert!(validate_layout(&layout(title)).is_err());
        }
    }
    #[test]
    fn web_tab_title_and_url_survive_database_reopen() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("web-title.sqlite");
        let layout = json!({"kind":"pane","id":"p","tabs":[{"id":"w","kind":"web","url":"https://example.test/last-page","title":"Last page title"}],"activeTabId":"w"});
        let saved_id = {
            let db = Database::open(&path).unwrap();
            initialize(&db).unwrap();
            let saved = dispatch(&db,"workspace.save",&json!({"name":"browser","layout":layout,"expectedRevision":0,"operationId":"web-title-save"})).unwrap().unwrap();
            assert_eq!(saved["layout"], layout);
            saved["id"].as_str().unwrap().to_owned()
        };
        let db = Database::open(&path).unwrap();
        initialize(&db).unwrap();
        let saved = db.snapshot().unwrap().workspaces.into_iter().find(|item|item["id"]==saved_id).unwrap();
        assert_eq!(saved["layout"],layout);
    }
    #[test]
    fn session_file_owners_are_optional_validated_and_persisted() {
        let temp = tempfile::tempdir().unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let mut layout = json!({"kind":"pane","id":"p","tabs":[{"id":"f","kind":"preview","projectId":"p","path":"README.md"}],"activeTabId":"f"});
        assert!(validate_layout(&layout).is_ok());
        layout["tabs"][0]["ownerSessionId"] = json!("session-a");
        let saved = dispatch(&db, "workspace.save", &json!({"name":"owned","layout":layout,"expectedRevision":0,"operationId":"owned-save"})).unwrap().unwrap();
        assert_eq!(saved["layout"], layout);
        for invalid in [
            Value::Null,
            json!(3),
            json!(""),
            json!("a\nb"),
            json!("x".repeat(257)),
        ] {
            layout["tabs"][0]["ownerSessionId"] = invalid;
            assert!(validate_layout(&layout).is_err());
        }
    }
    #[test]
    fn validate_layout_external_file_tabs_round_trip_without_changing_legacy_tabs() {
        let temp = tempfile::tempdir().unwrap();
        let native = temp.path().join("external-file.md").to_string_lossy().into_owned();
        let paths = [native, "/external/notes.md".into(), r"C:\external\notes.md".into(),
            "C:/external/notes.md".into(), r"\\server\share\notes.md".into(),
            format!("/{}", "x".repeat(16383)), format!("/{}abc", "😀".repeat(4095))];
        let layout = |tab: Value| json!({"kind":"pane","id":"p","tabs":[tab],"activeTabId":"f"});
        for kind in ["file", "preview"] {
            for path in &paths {
                for external_id in ["registered".into(), "x".repeat(256), "😀".repeat(128)] {
                    let tab = json!({"id":"f","kind":kind,"projectId":"p","ownerSessionId":"chat",
                        "externalId":external_id,"path":path});
                    assert!(validate_layout(&layout(tab)).is_ok());
                }
            }
        }
        let legacy = json!({"id":"f","kind":"diff","projectId":"p","path":"src/main.ts","staged":true});
        assert!(validate_layout(&layout(legacy.clone())).is_ok());
        let mut saved_layout = layout(legacy);
        saved_layout["tabs"].as_array_mut().unwrap().extend([
            json!({"id":"external-file","kind":"file","projectId":"p","ownerSessionId":"chat",
                "externalId":"registered-file","path":paths[0]}),
            json!({"id":"external-preview","kind":"preview","projectId":"p","ownerSessionId":"chat",
                "externalId":"registered-preview","path":paths[0]}),
        ]);
        let path = temp.path().join("external-layout.sqlite");
        let saved_id = {
            let db = Database::open(&path).unwrap();
            initialize(&db).unwrap();
            let saved = dispatch(&db, "workspace.save", &json!({"name":"external","layout":saved_layout,
                "expectedRevision":0,"operationId":"external-layout-save"})).unwrap().unwrap();
            assert_eq!(saved["layout"], saved_layout);
            saved["id"].as_str().unwrap().to_owned()
        };
        let db = Database::open(&path).unwrap();
        initialize(&db).unwrap();
        let saved = db.snapshot().unwrap().workspaces.into_iter().find(|item| item["id"] == saved_id).unwrap();
        assert_eq!(saved["layout"], saved_layout);
        assert!(validate_layout(&saved["layout"]).is_ok());
    }

    #[test]
    fn validate_layout_external_files_reject_invalid_identity_path_kind_and_staged() {
        let temp = tempfile::tempdir().unwrap();
        let base = json!({"id":"f","kind":"file","projectId":"p","externalId":"registered",
            "path":temp.path().join("external-file.md")});
        let mut patches = Vec::new();
        for external_id in [json!(""), Value::Null, json!(4), json!("x".repeat(257)), json!("😀".repeat(129)),
            json!("a\nb"), json!("a\u{7f}b"), json!("a\u{85}b")] {
            patches.push(json!({"externalId":external_id}));
        }
        for path in ["notes.md".to_owned(), "C:notes.md".into(), r"\notes.md".into(), r"\\server".into(),
            format!("/{}", "x".repeat(16384)), format!("/{}", "😀".repeat(4096)),
            "/a\nb".into(), "/a\u{7f}b".into(), "/a\u{85}b".into()] {
            patches.push(json!({"path":path}));
        }
        patches.extend([json!({"kind":"diff"}), json!({"kind":"session","sessionId":"chat"}),
            json!({"kind":"web","url":"https://example.test/"}), json!({"staged":false}),
            json!({"staged":true}), json!({"staged":null}), json!({"projectId":""}),
            json!({"projectId":null}), json!({"ownerSessionId":""})]);
        for patch in patches {
            let mut tab = base.clone();
            tab.as_object_mut().unwrap().extend(patch.as_object().unwrap().clone());
            let layout = json!({"kind":"pane","id":"p","tabs":[tab],"activeTabId":"f"});
            assert!(validate_layout(&layout).is_err(), "invalid patch: {patch}");
        }
    }

    /// A repository with one commit, configured for throwaway test commits.
    fn initialized_repository(repo: &Path) {
        fs::create_dir(repo).unwrap();
        git(repo, &["init"]).unwrap();
        git(repo, &["config", "user.email", "tests@threadterm.invalid"]).unwrap();
        git(repo, &["config", "user.name", "ThreadTerm Tests"]).unwrap();
        fs::write(repo.join("README.md"), "initial").unwrap();
        git(repo, &["add", "README.md"]).unwrap();
        git(repo, &["commit", "-m", "initial"]).unwrap();
    }

    /// A throwaway repository whose `origin/main` is available as a real
    /// remote-tracking ref. The parent TempDir owns both checkouts and remote.
    fn repository_with_local_bare_remote(parent: &Path) -> PathBuf {
        let repo = parent.join("repo");
        initialized_repository(&repo);
        git(&repo, &["branch", "-M", "main"]).unwrap();
        let remote = parent.join("origin.git");
        git(parent, &["init", "--bare", remote.to_str().unwrap()]).unwrap();
        git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]).unwrap();
        git(&repo, &["push", "-u", "origin", "main"]).unwrap();
        repo
    }

    /// Writes a hook that blocks Git at a barrier until the release file exists,
    /// with a wall-clock bound so a failed assertion can never hang the suite.
    fn barrier_hook(repo: &Path, name: &str, started: &Path, release: &Path) {
        let hook = repo.join(".git/hooks").join(name);
        let dash = |path: &Path| path.to_string_lossy().replace('\\', "/");
        fs::write(
            &hook,
            format!(
                "#!/bin/sh\nstart=$(date +%s)\n: > \"{}\"\ni=0\nwhile [ ! -f \"{}\" ]; do\n  i=$((i+1))\n  if [ $((i % 200)) -eq 0 ]; then\n    [ $(( $(date +%s) - start )) -ge 15 ] && exit 1\n  fi\ndone\nexit 0\n",
                dash(started),
                dash(release),
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&hook).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&hook, permissions).unwrap();
        }
    }

    /// F10: worktree Git used to run inside the global database transaction, so a
    /// slow repository hook froze every other durable write.
    #[test]
    fn a_blocked_worktree_hook_does_not_block_other_durable_writes() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        initialized_repository(&repo);
        let started = parent.path().join("hook-started");
        let release = parent.path().join("hook-release");
        barrier_hook(&repo, "post-checkout", &started, &release);
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let target = parent.path().join("feature");
        std::thread::scope(|scope| {
            let create = {
                let db = &db;
                let target = &target;
                let project_id = &project.id;
                scope.spawn(move || {
                    dispatch(
                        db,
                        "worktree.create",
                        &json!({"projectId":project_id,"path":target.to_string_lossy(),"branch":"feature","createBranch":true,"operationId":"worktree-create-blocked"}),
                    )
                })
            };
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !started.exists() {
                assert!(std::time::Instant::now() < deadline, "the worktree hook never started");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            // The hook is blocked inside Git now. An unrelated durable write must
            // not wait for it.
            let began = std::time::Instant::now();
            dispatch(
                &db,
                "draft.put",
                &json!({"projectId":project.id,"path":"README.md","content":"while a hook runs","baseFingerprint":"base","expectedRevision":0,"operationId":"draft-during-hook"}),
            )
            .unwrap();
            let elapsed = began.elapsed();
            fs::write(&release, b"go").unwrap();
            let created = create.join().unwrap().unwrap().unwrap();
            assert_eq!(created["branch"], "feature");
            assert!(
                elapsed < std::time::Duration::from_secs(2),
                "a blocked worktree hook held the database for {elapsed:?}"
            );
        });
        assert!(target.exists());
    }

    /// F24 follow-up: `worktree.list` refreshed the registrations with
    /// `git worktree list` inside the global database transaction.
    #[test]
    fn a_blocked_worktree_list_does_not_block_other_durable_writes() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        initialized_repository(&repo);
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        crate::git_read::git_barrier::arm(&repo, 1);
        std::thread::scope(|scope| {
            let list = {
                let db = &db;
                let project_id = &project.id;
                scope.spawn(move || {
                    dispatch(db, "worktree.list", &json!({"projectId":project_id}))
                })
            };
            assert!(
                crate::git_read::git_barrier::wait_held(1, std::time::Duration::from_secs(20)),
                "the worktree list never reached Git"
            );
            let began = std::time::Instant::now();
            dispatch(
                &db,
                "draft.put",
                &json!({"projectId":project.id,"path":"README.md","content":"while Git is blocked","baseFingerprint":"base","expectedRevision":0,"operationId":"draft-during-list"}),
            )
            .unwrap();
            let elapsed = began.elapsed();
            crate::git_read::git_barrier::release();
            let listed = list.join().unwrap().unwrap().unwrap();
            assert_eq!(listed.as_array().unwrap().len(), 1);
            assert!(
                elapsed < std::time::Duration::from_secs(2),
                "a blocked worktree list held the database for {elapsed:?}"
            );
        });
    }

    /// F24 follow-up: `worktree.relocate` ran `git worktree list` and
    /// `git rev-parse` inside the global database transaction.
    #[test]
    fn a_blocked_relocate_does_not_block_other_durable_writes() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        initialized_repository(&repo);
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        crate::session_configs::initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let old_path = parent.path().join("feature-old");
        let created = dispatch(
            &db,
            "worktree.create",
            &json!({"projectId":project.id,"path":old_path.to_string_lossy(),"branch":"feature","createBranch":true,"operationId":"worktree-create"}),
        )
        .unwrap()
        .unwrap();
        let new_path = parent.path().join("feature-new");
        git(
            &repo,
            &[
                "worktree",
                "move",
                old_path.to_str().unwrap(),
                new_path.to_str().unwrap(),
            ],
        )
        .unwrap();
        crate::git_read::git_barrier::arm(&repo, 1);
        std::thread::scope(|scope| {
            let relocate = {
                let db = &db;
                let id = created["id"].as_str().unwrap();
                let new_path = new_path.to_string_lossy().to_string();
                scope.spawn(move || {
                    dispatch(
                        db,
                        "worktree.relocate",
                        &json!({"id":id,"path":new_path,"operationId":"worktree-relocate-blocked"}),
                    )
                })
            };
            assert!(
                crate::git_read::git_barrier::wait_held(1, std::time::Duration::from_secs(20)),
                "the relocation never reached Git"
            );
            let began = std::time::Instant::now();
            // Another client's durable write, unrelated to the worktree.
            dispatch(
                &db,
                "workspace.save",
                &json!({"name":"During a blocked relocation","layout":{"kind":"pane","id":"main","tabs":[],"activeTabId":null},"expectedRevision":0,"operationId":"workspace-during-relocate"}),
            )
            .unwrap();
            let elapsed = began.elapsed();
            crate::git_read::git_barrier::release();
            let relocated = relocate.join().unwrap().unwrap().unwrap();
            assert_eq!(
                Path::new(relocated["path"].as_str().unwrap()).file_name(),
                new_path.file_name()
            );
            assert!(
                elapsed < std::time::Duration::from_secs(2),
                "a blocked relocation held the database for {elapsed:?}"
            );
        });
    }

    /// F10: a crash after Git created the worktree must be reconciled at startup,
    /// not repeated, and the replay must return the completed receipt.
    #[test]
    fn a_worktree_creation_interrupted_before_its_receipt_reconciles_at_startup() {
        let parent = tempfile::tempdir().unwrap();
        let repo = repository_with_local_bare_remote(parent.path());
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let target = parent.path().join("feature");
        let params = json!({"projectId":project.id,"path":target.to_string_lossy(),"branch":"feature","createBranch":true,"operationId":"worktree-create-crashed"});
        // Model the crash: the intent and the execution claim are durable, then Git
        // ran, then the process died before the receipt was committed.
        db.bind_operation("worktree-create-crashed", "worktree.create", &params)
            .unwrap();
        db.transaction(|tx| {
            tx.execute(
                "INSERT INTO worktree_intents(operation_id,method,project_id,path,branch,created_at) VALUES('worktree-create-crashed','worktree.create',?,?,?,'now')",
                params![project.id, target.to_string_lossy(), "feature"],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(db.claim_external_operation("worktree-create-crashed").unwrap());
        git(&repo, &["worktree", "add", "--no-track", "-b", "feature", target.to_str().unwrap(), "origin/main"]).unwrap();

        // Startup reconciliation registers the created worktree and completes the
        // operation instead of running `worktree add` a second time.
        initialize(&db).unwrap();
        let listed = dispatch(&db, "worktree.list", &json!({"projectId":project.id}))
            .unwrap()
            .unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 2);
        let replay = dispatch(&db, "worktree.create", &params).unwrap().unwrap();
        assert_eq!(replay["path"], listed[1]["path"]);
        assert_eq!(replay["branch"], "feature");
        let intents: i64 = db
            .transaction(|tx| Ok(tx.query_row("SELECT COUNT(*) FROM worktree_intents", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(intents, 0);
    }

    #[test]
    fn creating_from_local_or_remote_base_does_not_set_an_upstream() {
        let parent = tempfile::tempdir().unwrap();
        let repo = repository_with_local_bare_remote(parent.path());
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db.add_project(repo.to_str().unwrap(), Some("p"), "project-op").unwrap();

        for (base, branch) in [("origin/main", "from-remote"), ("main", "from-local")] {
            let target = parent.path().join(branch);
            let created = dispatch(&db, "worktree.create", &json!({"projectId":project.id,"path":target.to_string_lossy(),"branch":branch,"createBranch":true,"startPoint":base,"operationId":format!("worktree-create-{branch}")})).unwrap().unwrap();
            assert_eq!(git(&target, &["rev-parse", "HEAD"]).unwrap().trim(), git(&repo, &["rev-parse", base]).unwrap().trim());
            assert!(git(&target, &["rev-parse", "--abbrev-ref", "@{upstream}"]).is_err());
            assert_eq!(created["head"].as_str().unwrap(), git(&target, &["rev-parse", "HEAD"]).unwrap().trim());
        }
    }

    #[test]
    fn a_multibyte_worktree_base_is_limited_by_characters() {
        let parent = tempfile::tempdir().unwrap();
        let repo = repository_with_local_bare_remote(parent.path());
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db.add_project(repo.to_str().unwrap(), Some("p"), "project-op").unwrap();
        // Each ref component fits on disk, while the full ref exceeds 255 UTF-8 bytes.
        let base = format!("{}/{}", "基".repeat(43), "准".repeat(42));
        assert!(base.len() > 255);
        git(&repo, &["branch", &base]).unwrap();
        let target = parent.path().join("multibyte-base");
        let created = dispatch(&db, "worktree.create", &json!({"projectId":project.id,"path":target.to_string_lossy(),"branch":"multibyte-base","createBranch":true,"startPoint":base,"operationId":"worktree-create-multibyte-base"})).unwrap().unwrap();
        assert_eq!(created["head"].as_str().unwrap(), git(&repo, &["rev-parse", "main"]).unwrap().trim());
        assert!(git(&target, &["rev-parse", "--abbrev-ref", "@{upstream}"]).is_err());
        // Boundary validation happens before Git attempts to resolve the ref.
        for (count, expected) in [(255, "start_point_not_found"), (256, "invalid_request")] {
            let missing = "基".repeat(count);
            let error = dispatch(&db, "worktree.create", &json!({"projectId":project.id,"path":parent.path().join("missing-base").to_string_lossy(),"branch":"missing-base","createBranch":true,"startPoint":missing,"operationId":format!("worktree-create-multibyte-{count}")})).unwrap_err();
            assert_eq!(error.to_string(), expected);
        }
    }

    #[test]
    fn non_string_worktree_bases_are_rejected_in_both_branch_modes() {
        let parent = tempfile::tempdir().unwrap();
        let repo = repository_with_local_bare_remote(parent.path());
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db.add_project(repo.to_str().unwrap(), Some("p"), "project-op").unwrap();
        let target = parent.path().join("non-string-base");
        for create_branch in [true, false] {
            for start in [json!(1), json!(true), Value::Null, json!([]), json!({})] {
                let error = dispatch(&db, "worktree.create", &json!({"projectId":project.id,"path":target.to_string_lossy(),"branch":"non-string-base","createBranch":create_branch,"startPoint":start,"operationId":"worktree-create-non-string-base"})).unwrap_err();
                assert_eq!(error.to_string(), "invalid_request");
                assert!(!target.exists());
            }
        }
        let intents: i64 = db.transaction(|tx| Ok(tx.query_row("SELECT COUNT(*) FROM worktree_intents", [], |r| r.get(0))?)).unwrap();
        assert_eq!(intents, 0);
    }

    #[test]
    fn an_invalid_worktree_base_is_retryable_without_reserving_an_intent() {
        let parent = tempfile::tempdir().unwrap();
        let repo = repository_with_local_bare_remote(parent.path());
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db.add_project(repo.to_str().unwrap(), Some("p"), "project-op").unwrap();
        let target = parent.path().join("invalid-base");
        let params = json!({"projectId":project.id,"path":target.to_string_lossy(),"branch":"invalid-base","createBranch":true,"startPoint":"origin/missing","operationId":"worktree-create-invalid-base"});

        let first = dispatch(&db, "worktree.create", &params).unwrap_err().to_string();
        let retry = dispatch(&db, "worktree.create", &params).unwrap_err().to_string();
        assert_eq!(first, "start_point_not_found");
        assert_eq!(retry, first);
        assert!(!target.exists());
        assert!(git(&repo, &["rev-parse", "--verify", "--quiet", "refs/heads/invalid-base"]).is_err());
        let intents: i64 = db.transaction(|tx| Ok(tx.query_row("SELECT COUNT(*) FROM worktree_intents", [], |r| r.get(0))?)).unwrap();
        assert_eq!(intents, 0);
    }

    #[test]
    fn an_existing_branch_with_a_worktree_base_is_rejected() {
        let parent = tempfile::tempdir().unwrap();
        let repo = repository_with_local_bare_remote(parent.path());
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db.add_project(repo.to_str().unwrap(), Some("p"), "project-op").unwrap();
        let target = parent.path().join("existing-main");

        assert_eq!(dispatch(&db, "worktree.create", &json!({"projectId":project.id,"path":target.to_string_lossy(),"branch":"main","createBranch":false,"startPoint":"origin/main","operationId":"worktree-create-existing-base"})).unwrap_err().to_string(), "invalid_request");
        assert!(!target.exists());
    }

    /// A removal interrupted after Git already deleted the directory reconciles
    /// at startup: the registration and the intent go, the receipt is returned.
    #[test]
    fn a_worktree_removal_interrupted_after_its_effect_reconciles_at_startup() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        initialized_repository(&repo);
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let target = parent.path().join("feature");
        let created = dispatch(
            &db,
            "worktree.create",
            &json!({"projectId":project.id,"path":target.to_string_lossy(),"branch":"feature","createBranch":true,"operationId":"worktree-create"}),
        )
        .unwrap()
        .unwrap();
        let params = json!({"id":created["id"],"operationId":"worktree-remove-crashed"});
        db.bind_operation("worktree-remove-crashed", "worktree.remove", &params)
            .unwrap();
        db.transaction(|tx| {
            tx.execute(
                "INSERT INTO worktree_intents(operation_id,method,project_id,path,branch,created_at) VALUES('worktree-remove-crashed','worktree.remove',?,?,'feature','now')",
                params![project.id, created["path"].as_str().unwrap()],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(db.claim_external_operation("worktree-remove-crashed").unwrap());
        git(&repo, &["worktree", "remove", "--", created["path"].as_str().unwrap()]).unwrap();

        initialize(&db).unwrap();
        assert_eq!(
            dispatch(&db, "worktree.list", &json!({"projectId":project.id}))
                .unwrap()
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            dispatch(&db, "worktree.remove", &params).unwrap(),
            Some(Value::Null),
            "the reconciled removal replays its receipt"
        );
    }

    /// The mirror case: an interrupted removal whose Git effect never happened
    /// leaves nothing registered behind, and its retry still works.
    #[test]
    fn an_interrupted_worktree_removal_without_an_effect_can_be_retried() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        initialized_repository(&repo);
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let target = parent.path().join("feature");
        let created = dispatch(
            &db,
            "worktree.create",
            &json!({"projectId":project.id,"path":target.to_string_lossy(),"branch":"feature","createBranch":true,"operationId":"worktree-create"}),
        )
        .unwrap()
        .unwrap();
        let params = json!({"id":created["id"],"operationId":"worktree-remove-crashed"});
        db.bind_operation("worktree-remove-crashed", "worktree.remove", &params)
            .unwrap();
        db.transaction(|tx| {
            tx.execute(
                "INSERT INTO worktree_intents(operation_id,method,project_id,path,branch,created_at) VALUES('worktree-remove-crashed','worktree.remove',?,?,'feature','now')",
                params![project.id, created["path"].as_str().unwrap()],
            )?;
            Ok(())
        })
        .unwrap();
        initialize(&db).unwrap();
        // The directory is still there, so nothing was recorded as removed.
        assert!(target.exists());
        let listed = dispatch(&db, "worktree.list", &json!({"projectId":project.id}))
            .unwrap()
            .unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 2);
        let removed = dispatch(
            &db,
            "worktree.remove",
            &json!({"id":created["id"],"operationId":"worktree-remove-after-reconcile"}),
        )
        .unwrap();
        assert_eq!(removed, Some(Value::Null));
        assert!(!target.exists());
    }

    #[test]
    fn a_worktree_folder_deleted_by_hand_keeps_one_row() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init"]).unwrap();
        git(&repo, &["config", "user.email", "tests@threadterm.invalid"]).unwrap();
        git(&repo, &["config", "user.name", "ThreadTerm Tests"]).unwrap();
        fs::write(repo.join("README.md"), "initial").unwrap();
        git(&repo, &["add", "README.md"]).unwrap();
        git(&repo, &["commit", "-m", "initial"]).unwrap();
        let linked = parent.path().join("linked");
        git(&repo, &["worktree", "add", "-b", "feature", linked.to_str().unwrap()]).unwrap();
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let list = || {
            dispatch(&db, "worktree.list", &json!({"projectId":project.id}))
                .unwrap()
                .unwrap()
                .as_array()
                .unwrap()
                .clone()
        };
        let before = list();
        assert_eq!(before.len(), 2);
        let feature = before.iter().find(|row| row["branch"] == "feature").unwrap().clone();
        assert_eq!(feature["missing"], false);
        // Deleted by hand: Git keeps listing it (prunable) under its own spelling of the path.
        fs::remove_dir_all(&linked).unwrap();
        assert!(git(&repo, &["worktree", "list", "--porcelain"]).unwrap().contains("feature"));
        let after = list();
        assert_eq!(after.len(), 2, "one row per folder: {after:?}");
        let gone = after.iter().find(|row| row["branch"] == "feature").unwrap();
        assert_eq!(gone["id"], feature["id"]);
        assert_eq!(gone["path"], feature["path"]);
        assert_eq!(gone["missing"], true);
        assert_eq!(worktree_path_key(r"\\?\D:\Work\Tree\"), worktree_path_key("d:/work/tree"));
        assert_eq!(worktree_path_key(r"\\?\UNC\server\share\x"), worktree_path_key(r"\\server\share\x"));
    }

    #[test]
    fn creates_lists_and_removes_a_registered_worktree_idempotently() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init"]).unwrap();
        git(&repo, &["config", "user.email", "tests@threadterm.invalid"]).unwrap();
        git(&repo, &["config", "user.name", "ThreadTerm Tests"]).unwrap();
        fs::write(repo.join("README.md"), "initial").unwrap();
        git(&repo, &["add", "README.md"]).unwrap();
        git(&repo, &["commit", "-m", "initial"]).unwrap();
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let target = parent.path().join("feature");
        let params = json!({"projectId":project.id,"path":target.to_string_lossy(),"branch":"feature","createBranch":true,"operationId":"worktree-create"});
        let created = dispatch(&db, "worktree.create", &params).unwrap().unwrap();
        let replay = dispatch(&db, "worktree.create", &params).unwrap().unwrap();
        assert_eq!(created["id"], replay["id"]);
        let branches = dispatch(&db, "worktree.branches", &json!({"projectId":project.id}))
            .unwrap()
            .unwrap();
        assert!(!branches.as_array().unwrap().is_empty());
        let listed = dispatch(&db, "worktree.list", &json!({"projectId":project.id}))
            .unwrap()
            .unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 2);
        let layout = json!({"kind":"pane","id":"main","tabs":[],"activeTabId":null});
        let workspace = dispatch(
            &db,
            "workspace.save",
            &json!({"name":"Feature","projectId":project.id,"worktreePath":created["path"],"layout":layout,"expectedRevision":0,"operationId":"workspace-save"}),
        )
        .unwrap()
        .unwrap();
        assert!(dispatch(
            &db,
            "worktree.remove",
            &json!({"id":created["id"],"operationId":"worktree-remove-blocked"}),
        )
        .unwrap_err()
        .to_string()
        .contains("worktree_saved_workspace"));
        dispatch(
            &db,
            "workspace.delete",
            &json!({"id":workspace["id"],"expectedRevision":workspace["revision"],"operationId":"workspace-delete"}),
        )
        .unwrap();
        dispatch(
            &db,
            "worktree.remove",
            &json!({"id":created["id"],"operationId":"worktree-remove"}),
        )
        .unwrap();
        assert!(!target.exists());
    }
    #[test]
    fn relocates_registered_references_without_changing_draft_or_layout_data() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init"]).unwrap();
        git(&repo, &["config", "user.email", "tests@threadterm.invalid"]).unwrap();
        git(&repo, &["config", "user.name", "ThreadTerm Tests"]).unwrap();
        fs::write(repo.join("README.md"), "initial").unwrap();
        git(&repo, &["add", "README.md"]).unwrap();
        git(&repo, &["commit", "-m", "initial"]).unwrap();
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        crate::session_configs::initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let old_path = parent.path().join("feature-old");
        let created = dispatch(
            &db,
            "worktree.create",
            &json!({"projectId":project.id,"path":old_path.to_string_lossy(),"branch":"feature","createBranch":true,"operationId":"worktree-create"}),
        )
        .unwrap()
        .unwrap();
        let old_text = created["path"].as_str().unwrap().to_owned();
        let draft = dispatch(
            &db,
            "draft.put",
            &json!({"projectId":project.id,"worktreePath":old_text,"path":"README.md","content":"draft body","baseFingerprint":"base-before-relocation","expectedRevision":0,"operationId":"draft-save"}),
        )
        .unwrap()
        .unwrap();
        let layout = json!({"kind":"pane","id":"main","tabs":[{"id":"file","kind":"file","projectId":project.id,"path":"README.md"}],"activeTabId":"file"});
        let workspace = dispatch(
            &db,
            "workspace.save",
            &json!({"name":"Feature","projectId":project.id,"worktreePath":old_text,"layout":layout,"expectedRevision":0,"operationId":"workspace-save"}),
        )
        .unwrap()
        .unwrap();
        let child_cwd = old_path.join("nested");
        fs::create_dir(&child_cwd).unwrap();
        let session = db
            .create_session(crate::db::CreateSession {
                project_id: Some(&project.id),
                title: Some("relocated terminal"),
                provider: "shell",
                mode: "terminal",
                native_id: None,
                operation_id: "relocation-session",
            })
            .unwrap();
        db.bind_session(&session.id, Some(child_cwd.to_str().unwrap()), None)
            .unwrap();
        crate::session_configs::save_new(
            &db,
            &session.id,
            &crate::session_configs::LaunchSpec {
                provider: "shell".into(),
                mode: "terminal".into(),
                cwd: child_cwd.to_string_lossy().to_string(),
                project_id: Some(project.id.clone()),
                title: Some("relocated terminal".into()),
                executable: None,
                args: vec![],
            },
            None,
        )
        .unwrap();
        db.set_session_status(&session.id, "exited", Some(0))
            .unwrap();

        let new_path = parent.path().join("feature-new");
        git(
            &repo,
            &["worktree", "move", &old_text, new_path.to_str().unwrap()],
        )
        .unwrap();
        let relocated = dispatch(
            &db,
            "worktree.relocate",
            &json!({"id":created["id"],"path":new_path.to_string_lossy(),"operationId":"worktree-relocate"}),
        )
        .unwrap()
        .unwrap();
        let new_text = relocated["path"].as_str().unwrap();
        assert_ne!(new_text, old_text);
        let drafts = dispatch(
            &db,
            "draft.list",
            &json!({"projectId":project.id,"worktreePath":new_text}),
        )
        .unwrap()
        .unwrap();
        assert_eq!(drafts[0]["id"], draft["id"]);
        assert_eq!(drafts[0]["content"], "draft body");
        assert_eq!(drafts[0]["baseFingerprint"], "base-before-relocation");
        assert_eq!(drafts[0]["revision"], draft["revision"]);
        let saved = db
            .snapshot()
            .unwrap()
            .workspaces
            .into_iter()
            .find(|item| item["id"] == workspace["id"])
            .unwrap();
        assert_eq!(saved["worktreePath"], new_text);
        assert_eq!(saved["layout"], layout);
        assert_eq!(saved["revision"], workspace["revision"]);
        let expected_child = new_path.join("nested");
        let expected_child = expected_child.canonicalize().unwrap();
        assert_eq!(
            db.session_by_id(&session.id)
                .unwrap()
                .unwrap()
                .worktree_path
                .as_deref(),
            expected_child.to_str()
        );
        assert_eq!(
            crate::session_configs::read(&db, &session.id)
                .unwrap()
                .unwrap()
                .launch
                .cwd,
            expected_child.to_string_lossy()
        );
    }

    /// A project-level draft stores an empty scope and a legacy row may store a
    /// relative one: neither belongs to a worktree, so a relocation rebinds only
    /// the drafts inside it and leaves the project-level rows untouched.
    #[test]
    fn relocates_a_worktree_while_project_level_drafts_keep_their_own_scope() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        initialized_repository(&repo);
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        crate::session_configs::initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let old_path = parent.path().join("feature-old");
        let created = dispatch(
            &db,
            "worktree.create",
            &json!({"projectId":project.id,"path":old_path.to_string_lossy(),"branch":"feature","createBranch":true,"operationId":"worktree-create"}),
        )
        .unwrap()
        .unwrap();
        let old_text = created["path"].as_str().unwrap().to_owned();
        let project_draft = dispatch(
            &db,
            "draft.put",
            &json!({"projectId":project.id,"path":"README.md","content":"project level","baseFingerprint":"base","expectedRevision":0,"operationId":"project-draft"}),
        )
        .unwrap()
        .unwrap();
        assert_eq!(project_draft["worktreePath"], "");
        db.transaction(|tx| {
            tx.execute(
                "INSERT INTO drafts(id,project_id,worktree_path,path,content,base_fingerprint,revision,updated_at) VALUES('relative-scope-draft',?,'feature-old','README.md','relative scope','base',1,'now')",
                params![project.id],
            )?;
            Ok(())
        })
        .unwrap();
        let worktree_draft = dispatch(
            &db,
            "draft.put",
            &json!({"projectId":project.id,"worktreePath":old_text,"path":"README.md","content":"worktree body","baseFingerprint":"base","expectedRevision":0,"operationId":"worktree-draft"}),
        )
        .unwrap()
        .unwrap();
        let new_path = parent.path().join("feature-new");
        git(
            &repo,
            &[
                "worktree",
                "move",
                old_text.as_str(),
                new_path.to_str().unwrap(),
            ],
        )
        .unwrap();
        let relocated = dispatch(
            &db,
            "worktree.relocate",
            &json!({"id":created["id"],"path":new_path.to_string_lossy(),"operationId":"worktree-relocate"}),
        )
        .unwrap()
        .unwrap();
        let new_text = relocated["path"].as_str().unwrap().to_owned();
        assert_ne!(new_text, old_text);
        let draft_row = |db: &Database, id: &str| -> (String, String) {
            db.transaction(|tx| {
                Ok(tx.query_row(
                    "SELECT worktree_path,content FROM drafts WHERE id=?",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?)
            })
            .unwrap()
        };
        assert_eq!(
            draft_row(&db, project_draft["id"].as_str().unwrap()),
            (String::new(), "project level".to_owned())
        );
        assert_eq!(
            draft_row(&db, "relative-scope-draft"),
            ("feature-old".to_owned(), "relative scope".to_owned())
        );
        assert_eq!(
            draft_row(&db, worktree_draft["id"].as_str().unwrap()),
            (new_text, "worktree body".to_owned())
        );
    }

    /// The removal guard reads the same stored scopes: a project-level draft or
    /// workspace neither keeps a worktree alive nor is touched by its removal.
    #[test]
    fn a_project_level_draft_or_workspace_does_not_block_a_worktree_removal() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        initialized_repository(&repo);
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        crate::session_configs::initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let target = parent.path().join("feature");
        let created = dispatch(
            &db,
            "worktree.create",
            &json!({"projectId":project.id,"path":target.to_string_lossy(),"branch":"feature","createBranch":true,"operationId":"worktree-create"}),
        )
        .unwrap()
        .unwrap();
        let project_draft = dispatch(
            &db,
            "draft.put",
            &json!({"projectId":project.id,"path":"README.md","content":"project level","baseFingerprint":"base","expectedRevision":0,"operationId":"project-draft"}),
        )
        .unwrap()
        .unwrap();
        db.transaction(|tx| {
            tx.execute(
                "INSERT INTO drafts(id,project_id,worktree_path,path,content,base_fingerprint,revision,updated_at) VALUES('relative-scope-draft',?,'feature','README.md','relative scope','base',1,'now')",
                params![project.id],
            )?;
            Ok(())
        })
        .unwrap();
        let layout = json!({"kind":"pane","id":"main","tabs":[],"activeTabId":null});
        // A legacy row may store a relative scope; it is not inside any worktree.
        db.transaction(|tx| {
            tx.execute(
                "INSERT INTO workspaces(id,name,project_id,worktree_path,revision,layout,updated_at) VALUES('relative-scope-workspace','Relative',?,'feature',1,?,'now')",
                params![project.id, serde_json::to_string(&layout).unwrap()],
            )?;
            Ok(())
        })
        .unwrap();
        let workspace = dispatch(
            &db,
            "workspace.save",
            &json!({"name":"Project","projectId":project.id,"layout":layout,"expectedRevision":0,"operationId":"project-workspace"}),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            dispatch(
                &db,
                "worktree.remove",
                &json!({"id":created["id"],"operationId":"worktree-remove"}),
            )
            .unwrap(),
            Some(Value::Null)
        );
        assert!(!target.exists());
        let draft_row = |db: &Database, id: &str| -> (String, String) {
            db.transaction(|tx| {
                Ok(tx.query_row(
                    "SELECT worktree_path,content FROM drafts WHERE id=?",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?)
            })
            .unwrap()
        };
        assert_eq!(
            draft_row(&db, project_draft["id"].as_str().unwrap()),
            (String::new(), "project level".to_owned())
        );
        assert_eq!(
            draft_row(&db, "relative-scope-draft"),
            ("feature".to_owned(), "relative scope".to_owned())
        );
        let (scope, stored_layout): (Option<String>, String) = db
            .transaction(|tx| {
                Ok(tx.query_row(
                    "SELECT worktree_path,layout FROM workspaces WHERE id=?",
                    [workspace["id"].as_str().unwrap()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?)
            })
            .unwrap();
        assert_eq!(scope, None);
        assert_eq!(serde_json::from_str::<Value>(&stored_layout).unwrap(), layout);
        let (relative_scope, relative_layout): (String, String) = db
            .transaction(|tx| {
                Ok(tx.query_row(
                    "SELECT worktree_path,layout FROM workspaces WHERE id='relative-scope-workspace'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?)
            })
            .unwrap();
        assert_eq!(relative_scope, "feature");
        assert_eq!(
            serde_json::from_str::<Value>(&relative_layout).unwrap(),
            layout
        );
    }

    /// F24 follow-up: a relocation that stops after Git ran (the crash window of
    /// the old in-transaction call) leaves no partial rebinding, and the same
    /// operation id can be retried once the directory is a listed worktree again.
    #[test]
    fn an_interrupted_relocate_leaves_no_partial_rebinding_and_can_be_retried() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        initialized_repository(&repo);
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        crate::session_configs::initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let old_path = parent.path().join("feature-old");
        let created = dispatch(
            &db,
            "worktree.create",
            &json!({"projectId":project.id,"path":old_path.to_string_lossy(),"branch":"feature","createBranch":true,"operationId":"worktree-create"}),
        )
        .unwrap()
        .unwrap();
        let old_text = created["path"].as_str().unwrap().to_owned();
        let registered = created["id"].as_str().unwrap().to_owned();
        let draft = dispatch(
            &db,
            "draft.put",
            &json!({"projectId":project.id,"worktreePath":old_text,"path":"README.md","content":"draft body","baseFingerprint":"base","expectedRevision":0,"operationId":"draft-before-interruption"}),
        )
        .unwrap()
        .unwrap();
        // The directory moved but Git does not list it as a worktree: the
        // relocation stops after its Git stage, exactly like an interruption.
        let new_path = parent.path().join("feature-new");
        fs::rename(&old_path, &new_path).unwrap();
        let interrupted = dispatch(
            &db,
            "worktree.relocate",
            &json!({"id":registered,"path":new_path.to_string_lossy(),"operationId":"worktree-relocate-interrupted"}),
        )
        .unwrap_err();
        assert_eq!(interrupted.to_string(), "worktree_not_project_member");
        let registered_path: String = db
            .transaction(|tx| {
                Ok(tx.query_row("SELECT path FROM worktrees WHERE id=?", [&registered], |row| {
                    row.get(0)
                })?)
            })
            .unwrap();
        assert_eq!(registered_path, old_text);
        // The draft still belongs to the old scope: nothing was rebound.
        let draft_scope = |db: &Database| -> (String, String) {
            db.transaction(|tx| {
                Ok(tx.query_row(
                    "SELECT worktree_path,content FROM drafts WHERE id=?",
                    [draft["id"].as_str().unwrap()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?)
            })
            .unwrap()
        };
        assert_eq!(draft_scope(&db), (old_text.clone(), "draft body".into()));

        // Finishing the move and replaying the same operation reconciles it.
        fs::rename(&new_path, &old_path).unwrap();
        git(
            &repo,
            &[
                "worktree",
                "move",
                old_text.as_str(),
                new_path.to_str().unwrap(),
            ],
        )
        .unwrap();
        let relocated = dispatch(
            &db,
            "worktree.relocate",
            &json!({"id":registered,"path":new_path.to_string_lossy(),"operationId":"worktree-relocate-interrupted"}),
        )
        .unwrap()
        .unwrap();
        let new_text = relocated["path"].as_str().unwrap().to_owned();
        assert_ne!(new_text, old_text);
        assert_eq!(draft_scope(&db), (new_text, "draft body".into()));
    }
    /// The dirty guard still runs before the removal and a refusal leaves no
    /// reserved intent or execution claim behind, so the retry stays possible.
    #[test]
    fn a_dirty_worktree_is_refused_and_leaves_no_reserved_intent() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        initialized_repository(&repo);
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let target = parent.path().join("feature");
        let created = dispatch(
            &db,
            "worktree.create",
            &json!({"projectId":project.id,"path":target.to_string_lossy(),"branch":"feature","createBranch":true,"operationId":"worktree-create"}),
        )
        .unwrap()
        .unwrap();
        fs::write(target.join("README.md"), "uncommitted").unwrap();
        let refused = dispatch(
            &db,
            "worktree.remove",
            &json!({"id":created["id"],"operationId":"worktree-remove-dirty"}),
        )
        .unwrap_err();
        assert_eq!(refused.to_string(), "worktree_dirty");
        assert!(target.exists());
        let (intents, claims): (i64, i64) = db
            .transaction(|tx| {
                Ok((
                    tx.query_row("SELECT COUNT(*) FROM worktree_intents", [], |r| r.get(0))?,
                    tx.query_row("SELECT COUNT(*) FROM external_operations WHERE id='worktree-remove-dirty'", [], |r| r.get(0))?,
                ))
            })
            .unwrap();
        assert_eq!((intents, claims), (0, 0));
        // Cleaning the worktree makes the same removal succeed.
        git(&target, &["checkout", "--", "README.md"]).unwrap();
        assert_eq!(
            dispatch(
                &db,
                "worktree.remove",
                &json!({"id":created["id"],"operationId":"worktree-remove-clean"}),
            )
            .unwrap(),
            Some(Value::Null)
        );
        assert!(!target.exists());
    }

    #[test]
    fn removal_rejects_a_live_session_in_a_worktree_descendant() {
        let parent = tempfile::tempdir().unwrap();
        let repo = parent.path().join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init"]).unwrap();
        git(&repo, &["config", "user.email", "tests@threadterm.invalid"]).unwrap();
        git(&repo, &["config", "user.name", "ThreadTerm Tests"]).unwrap();
        fs::write(repo.join("README.md"), "initial").unwrap();
        git(&repo, &["add", "README.md"]).unwrap();
        git(&repo, &["commit", "-m", "initial"]).unwrap();
        let db = Database::open(&parent.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(repo.to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let worktree = parent.path().join("feature");
        let created = dispatch(
            &db,
            "worktree.create",
            &json!({"projectId":project.id,"path":worktree.to_string_lossy(),"branch":"feature","createBranch":true,"operationId":"worktree-create"}),
        )
        .unwrap()
        .unwrap();
        let child_cwd = worktree.join("nested");
        fs::create_dir(&child_cwd).unwrap();
        let session = db
            .create_session(crate::db::CreateSession {
                project_id: Some(&project.id),
                title: None,
                provider: "shell",
                mode: "terminal",
                native_id: None,
                operation_id: "child-session",
            })
            .unwrap();
        db.bind_session(&session.id, Some(child_cwd.to_str().unwrap()), None)
            .unwrap();
        assert!(dispatch(
            &db,
            "worktree.remove",
            &json!({"id":created["id"],"operationId":"worktree-remove"}),
        )
        .unwrap_err()
        .to_string()
        .contains("worktree_running_session"));
        assert!(worktree.exists());
    }
    #[test]
    fn reconciles_worktrees_into_the_registered_root_set() {
        let temp = tempfile::tempdir().unwrap();
        git(temp.path(), &["init"]).unwrap();
        let db = Database::open(&temp.path().join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(temp.path().to_str().unwrap(), Some("p"), "project-op")
            .unwrap();
        let listed = dispatch(&db, "worktree.list", &json!({"projectId":project.id}))
            .unwrap()
            .unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 1);
        assert_eq!(listed[0]["isMain"], true);
        let path = listed[0]["path"].as_str().unwrap();
        let resolved = db
            .transaction(|tx| root_for(tx, &project.id, Some(path)))
            .unwrap();
        assert_eq!(resolved, temp.path().canonicalize().unwrap());
    }

    /// Writes a fixture file, creating its directories.
    fn source_search_file(root: &Path, relative: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "class Fixture {}\n").unwrap();
    }

    fn source_search_project(root: &Path, operation_id: &str) -> (Database, String) {
        let db = Database::open(&root.join("db.sqlite")).unwrap();
        initialize(&db).unwrap();
        let project = db
            .add_project(root.to_str().unwrap(), Some("src"), operation_id)
            .unwrap();
        (db, project.id)
    }

    fn source_search_resolve(
        db: &Database,
        session_id: &str,
        path: &str,
        line: Option<u32>,
    ) -> Result<Value> {
        resolve_file_reference_with_source_search(db, session_id, path, line, None, true)
    }

    #[test]
    fn source_search_finds_jvm_sources_under_source_roots() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        source_search_file(&root, "src/main/java/com/example/Hello.java");
        source_search_file(&root, "api/src/main/java/com/example/Api.java");
        source_search_file(&root, "services/api/src/test/java/com/example/Nested.java");
        source_search_file(&root, "k/src/main/kotlin/com/example/Hello.kt");
        let (db, project_id) = source_search_project(&root, "source-project");
        let session = file_reference_session(&db, &project_id, &root, "codex", "source-session");
        for (path, expected) in [
            (
                "com/example/Hello.java",
                "src/main/java/com/example/Hello.java",
            ),
            (
                "com/example/Api.java",
                "api/src/main/java/com/example/Api.java",
            ),
            (
                "com/example/Nested.java",
                "services/api/src/test/java/com/example/Nested.java",
            ),
            (
                "com/example/Hello.kt",
                "k/src/main/kotlin/com/example/Hello.kt",
            ),
        ] {
            let resolved = source_search_resolve(&db, &session.id, path, Some(3)).unwrap();
            assert_eq!(resolved["path"], expected, "{path}");
            assert_eq!(resolved["line"], 3);
            assert_eq!(resolved["kind"], "text");
        }
        assert_eq!(
            source_search_resolve(&db, &session.id, "com/example/Missing.java", None)
                .unwrap_err()
                .to_string(),
            "file_reference_not_found"
        );
        // Without the flag the same text stays a literal cwd-relative path.
        assert_eq!(
            resolve_file_reference(&db, &session.id, "com/example/Hello.java", None, None)
                .unwrap_err()
                .to_string(),
            "file_reference_not_found"
        );
        assert_eq!(
            resolve_file_reference(
                &db,
                &session.id,
                "src/main/java/com/example/Hello.java",
                None,
                None,
            )
            .unwrap()["path"],
            "src/main/java/com/example/Hello.java"
        );
    }

    #[test]
    fn source_search_prefers_the_session_cwd_over_a_module() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        source_search_file(&root, "alpha/src/main/java/com/example/Hello.java");
        source_search_file(&root, "beta/src/main/java/com/example/Hello.java");
        let (db, project_id) = source_search_project(&root, "cwd-project");
        let session =
            file_reference_session(&db, &project_id, &root.join("beta"), "codex", "cwd-session");
        assert_eq!(
            source_search_resolve(&db, &session.id, "com/example/Hello.java", None).unwrap()
                ["path"],
            "beta/src/main/java/com/example/Hello.java"
        );
    }

    #[test]
    fn source_search_skips_build_and_hidden_directories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        source_search_file(&root, "keep/src/main/java/com/example/Keep.java");
        for skipped in ["target", "build", "out", "bin", "node_modules", ".cache"] {
            source_search_file(
                &root,
                &format!("{skipped}/src/main/java/com/example/Gone.java"),
            );
        }
        let (db, project_id) = source_search_project(&root, "skip-project");
        let session = file_reference_session(&db, &project_id, &root, "codex", "skip-session");
        assert_eq!(
            source_search_resolve(&db, &session.id, "com/example/Keep.java", None).unwrap()["path"],
            "keep/src/main/java/com/example/Keep.java"
        );
        assert_eq!(
            source_search_resolve(&db, &session.id, "com/example/Gone.java", None)
                .unwrap_err()
                .to_string(),
            "file_reference_not_found"
        );
        assert!(
            !SourceSearch::new()
                .children(&root)
                .iter()
                .any(|base| base.file_name().is_some_and(|name| name == "target")),
            "target must not be a search base"
        );
    }

    #[test]
    fn source_search_reaches_a_later_module_of_a_wide_tree() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        // 200 modules: cwd+root+200 children is 202 bases, so all of them are searched
        // before the cap, and the children are pushed before any grandchild.
        for index in 0..200 {
            fs::create_dir_all(root.join(format!("m{index:03}"))).unwrap();
        }
        source_search_file(&root, "m150/src/main/java/com/example/Hello.java");
        let (db, project_id) = source_search_project(&root, "wide-project");
        let session = file_reference_session(&db, &project_id, &root, "codex", "wide-session");
        assert_eq!(
            source_search_resolve(&db, &session.id, "com/example/Hello.java", None).unwrap()
                ["path"],
            "m150/src/main/java/com/example/Hello.java"
        );
    }

    #[test]
    fn source_search_walk_stops_enumerating_a_huge_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        // Far more directories than one directory read may examine, and more than the base cap.
        for index in 0..1200 {
            fs::create_dir_all(root.join(format!("d{index:04}"))).unwrap();
        }
        let started = Instant::now();
        let mut search = SourceSearch::new();
        let mut probed = 0usize;
        let hit = search.walk(&root, &root, |_| {
            probed += 1;
            None
        });
        let elapsed = started.elapsed();
        assert!(hit.is_none());
        assert!(
            search.examined_entries <= MAX_SOURCE_SEARCH_ENTRIES,
            "examined {} of 1200 entries",
            search.examined_entries
        );
        assert!(search.bases.len() <= MAX_SOURCE_SEARCH_BASES);
        assert_eq!(probed, search.bases.len(), "every base is probed once");
        assert_eq!(
            search.enumerated_directories, 1,
            "the walk must not descend into 256 modules of a 1200-directory root"
        );
        assert!(elapsed < Duration::from_secs(3), "walk took {elapsed:?}");
    }

    #[test]
    fn source_search_caps_the_base_count() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        for index in 0..400 {
            fs::create_dir_all(root.join(format!("m{index:03}"))).unwrap();
        }
        source_search_file(&root, "m000/src/main/java/com/example/Early.java");
        source_search_file(&root, "m399/src/main/java/com/example/Late.java");
        let (db, project_id) = source_search_project(&root, "cap-project");
        let session = file_reference_session(&db, &project_id, &root, "codex", "cap-session");
        assert_eq!(
            source_search_resolve(&db, &session.id, "com/example/Early.java", None).unwrap()
                ["path"],
            "m000/src/main/java/com/example/Early.java"
        );
        assert_eq!(
            source_search_resolve(&db, &session.id, "com/example/Late.java", None)
                .unwrap_err()
                .to_string(),
            "file_reference_not_found"
        );
    }

    #[test]
    fn source_search_refuses_paths_that_are_not_package_relative_sources() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        source_search_file(&root, "src/main/java/com/example/Hello.java");
        let (db, project_id) = source_search_project(&root, "invalid-project");
        let session = file_reference_session(&db, &project_id, &root, "codex", "invalid-session");
        let too_many = format!("{}/Hello.java", vec!["a"; 64].join("/"));
        for path in [
            "../com/example/Hello.java",
            "com\\example\\Hello.java",
            "/com/example/Hello.java",
            "com//example/Hello.java",
            "com/ex-ample/Hello.java",
            "com/example/Hello.txt",
            "com/example/Hello",
            "com/example/Hello.java:12",
            "C:/repo/com/example/Hello.java",
            too_many.as_str(),
        ] {
            assert_eq!(
                source_search_resolve(&db, &session.id, path, None)
                    .unwrap_err()
                    .to_string(),
                "file_reference_invalid_path",
                "{path}"
            );
        }
        // 64 segments is the inclusive limit, so the boundary is a search, not a refusal.
        assert_eq!(
            source_search_resolve(
                &db,
                &session.id,
                &format!("{}/Hello.java", vec!["a"; 63].join("/")),
                None
            )
            .unwrap_err()
            .to_string(),
            "file_reference_not_found"
        );
    }

    #[cfg(windows)]
    #[test]
    fn source_search_skips_junction_hits_outside_the_session_root() {
        use std::os::windows::process::CommandExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        let outside = temp.path().join("outside");
        source_search_file(&outside, "src/main/java/com/example/Escape.java");
        // The same frame also exists inside the root, after the junction in name order.
        source_search_file(&root, "zreal/src/main/java/com/example/Escape.java");
        let junction = root.join("aescape");
        assert!(Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&junction)
            .arg(&outside)
            .creation_flags(0x0800_0000)
            .output()
            .unwrap()
            .status
            .success());
        let (db, project_id) = source_search_project(&root, "junction-project");
        let session = file_reference_session(&db, &project_id, &root, "codex", "junction-session");
        // The junction comes first but is outside the root: the search continues instead of failing.
        assert_eq!(
            source_search_resolve(&db, &session.id, "com/example/Escape.java", None).unwrap()
                ["path"],
            "zreal/src/main/java/com/example/Escape.java"
        );
        // With only the escaping link left, the answer is "not found", never "outside scope".
        assert_eq!(
            source_search_resolve(&db, &session.id, "com/example/Outside.java", None)
                .unwrap_err()
                .to_string(),
            "file_reference_not_found"
        );
        source_search_file(&outside, "src/main/java/com/example/Outside.java");
        assert_eq!(
            source_search_resolve(&db, &session.id, "com/example/Outside.java", None)
                .unwrap_err()
                .to_string(),
            "file_reference_not_found"
        );
        fs::remove_dir(junction).unwrap();
    }

    #[test]
    fn quick_launch_runs_resolve_relative_references_against_the_launch_cwd() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src").join("main.rs"), "fn main() {}\n").unwrap();
        fs::write(root.join("tests.rs"), "#[test]\n").unwrap();
        fs::write(temp.path().join("outside.txt"), "outside").unwrap();
        let (db, project_id) = source_search_project(&root, "run-project");
        // A run session is a `custom` terminal with a fixed launch cwd, recorded by its run row.
        let session = file_reference_session(&db, &project_id, &root, "custom", "run-session");
        db.transaction(|tx| {
            let snapshot = crate::quick_launch::QuickLaunchCommand {
                id: "command".into(),
                project_id: project_id.clone(),
                revision: 1,
                name: "cargo build".into(),
                command: "cargo build".into(),
                shell: "cmd".into(),
                cwd: String::new(),
                kind: "task".into(),
                env: Vec::new(),
                depends_on: Vec::new(),
                preview_url: None,
                created_at: "now".into(),
                updated_at: "now".into(),
            };
            tx.execute(
                "INSERT INTO quick_launch_runs(session_id,command_id,project_id,root,snapshot_json,url,url_source,stop_requested,started_at) VALUES(?,?,?,?,?,NULL,NULL,0,?)",
                params![
                    session.id,
                    "command",
                    project_id,
                    root.to_string_lossy(),
                    serde_json::to_string(&snapshot)?,
                    "now"
                ],
            )?;
            Ok(())
        })
        .unwrap();
        let recorded = db.session_by_id(&session.id).unwrap().unwrap();
        assert!(
            recorded.run.is_some(),
            "the fixture session is a Quick Launch run"
        );
        let relative =
            resolve_file_reference(&db, &session.id, "src/main.rs", Some(10), Some(5)).unwrap();
        assert_eq!(relative["path"], "src/main.rs");
        assert_eq!(relative["line"], 10);
        assert_eq!(relative["column"], 5);
        assert_eq!(
            resolve_file_reference(&db, &session.id, "tests.rs", None, None).unwrap()["path"],
            "tests.rs"
        );
        // A relative location outside the root is still refused by containment.
        assert_eq!(
            resolve_file_reference(&db, &session.id, "../outside.txt", None, None)
                .unwrap_err()
                .to_string(),
            "file_reference_outside_scope"
        );
    }

    #[test]
    fn plain_custom_terminals_still_refuse_relative_references() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("same.txt"), "text").unwrap();
        let (db, project_id) = source_search_project(&root, "custom-project");
        let session = file_reference_session(&db, &project_id, &root, "custom", "custom-session");
        let recorded = db.session_by_id(&session.id).unwrap().unwrap();
        assert!(recorded.run.is_none());
        assert_eq!(
            resolve_file_reference(&db, &session.id, "same.txt", None, None)
                .unwrap_err()
                .to_string(),
            "file_reference_relative_requires_absolute"
        );
        assert_eq!(
            resolve_file_reference(
                &db,
                &session.id,
                root.join("same.txt").to_str().unwrap(),
                None,
                None,
            )
            .unwrap()["path"],
            "same.txt"
        );
        // The source search is still available to a plain terminal (it never was cwd-relative).
        source_search_file(&root, "src/main/java/com/example/Hello.java");
        assert_eq!(
            source_search_resolve(&db, &session.id, "com/example/Hello.java", None).unwrap()
                ["path"],
            "src/main/java/com/example/Hello.java"
        );
    }

    #[test]
    fn file_windows_preserve_utf8_crlf_and_reconstruct_successive_pages() {
        let temp = tempfile::tempdir().unwrap();
        let source = (0..20_000).map(|index| format!("{index}: €\r\n")).collect::<String>() + &"€".repeat(3_000);
        let path = temp.path().join("utf8.txt");
        fs::write(&path, &source).unwrap();
        let mut offset = 0;
        let mut rebuilt = String::new();
        let mut token = None;
        while offset < source.len() as u64 {
            let window = read_window_path(&path, offset, Some(4 * 1024), token.as_deref()).unwrap();
            assert!(window.end > offset, "window must advance at {offset}");
            assert!(window.content.len() <= 4 * 1024);
            token = Some(window.change_token);
            rebuilt.push_str(&window.content);
            offset = window.end;
        }
        assert_eq!(rebuilt, source);
    }

    #[test]
    fn file_window_handles_long_lines_eof_binary_changes_and_scope() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("long.txt");
        fs::write(&path, "x".repeat(MAX_FILE_WINDOW_BYTES * 2)).unwrap();
        let first = read_window_path(&path, 0, None, None).unwrap();
        assert!(first.ends_mid_line);
        assert_eq!(first.content.len(), MAX_FILE_WINDOW_BYTES);
        let last = read_window_path(&path, first.size - MAX_FILE_WINDOW_BYTES as u64, None, Some(&first.change_token)).unwrap();
        assert_eq!(last.end, last.size);
        assert!(last.starts_mid_line);
        assert_eq!(read_window_path(&path, last.size + 1, None, Some(&last.change_token)).unwrap().content, "");
        fs::write(&path, "changed").unwrap();
        assert_eq!(read_window_path(&path, 0, None, Some(&first.change_token)).unwrap_err().to_string(), "file_changed");
        fs::write(&path, "same-size").unwrap();
        fs::OpenOptions::new().write(true).open(&path).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(100)).unwrap();
        let mtime_token = read_window_path(&path, 0, None, None).unwrap().change_token;
        fs::OpenOptions::new().write(true).open(&path).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(101)).unwrap();
        assert_eq!(read_window_path(&path, 0, None, Some(&mtime_token)).unwrap_err().to_string(), "file_changed");
        fs::write(&path, b"ok\0bad").unwrap();
        assert_eq!(read_window_path(&path, 0, None, None).unwrap_err().to_string(), "binary_file");
        for invalid in [b"\x80text".as_slice(), b"line\n\x80text".as_slice(), b"\x80\x80\x80".as_slice(), b"text\xE2\x82".as_slice()] {
            fs::write(&path, invalid).unwrap();
            assert_eq!(read_window_path(&path, 0, None, None).unwrap_err().to_string(), "binary_file");
        }
        let workspace = temp.path().join("workspace");
        fs::create_dir(&workspace).unwrap();
        fs::write(temp.path().join("outside.txt"), "outside").unwrap();
        assert_eq!(read_window_document(&workspace, "../outside.txt", 0, None, None).unwrap_err().to_string(), "invalid_path");
    }
}
