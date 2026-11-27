use crate::{attachments, db::Database, review_drafts};
use anyhow::{anyhow, ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{io::Cursor, path::Path};

const MAX_BYTES: usize = 640 * 1024;

fn field<'a>(value: &'a Value, key: &str, limit: usize) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|text| text.chars().count() <= limit)
        .ok_or_else(|| anyhow!("invalid_page_comment"))
}

fn image(encoded: &str) -> Result<(Vec<u8>, u32, u32)> {
    ensure!(
        encoded.len() <= MAX_BYTES.div_ceil(3) * 4,
        "image_too_large"
    );
    let bytes = STANDARD.decode(encoded)?;
    ensure!(bytes.len() <= MAX_BYTES, "image_too_large");
    let mut decoder = png::Decoder::new(Cursor::new(&bytes));
    decoder.set_limits(png::Limits {
        bytes: 24 * 1024 * 1024,
    });
    let mut reader = decoder.read_info()?;
    let (width, height) = reader.info().size();
    ensure!(
        width > 0
            && height > 0
            && width <= 2048
            && height <= 2048
            && reader.info().animation_control.is_none(),
        "invalid_image"
    );
    reader.next_frame(&mut vec![0; reader.output_buffer_size()])?;
    reader.finish()?;
    Ok((bytes, width, height))
}

fn element(target: &Value) -> Result<Value> {
    let attrs = target["attributes"]
        .as_object()
        .ok_or_else(|| anyhow!("invalid_element"))?;
    ensure!(
        attrs.len() <= 32
            && attrs
                .iter()
                .all(|(key, v)| key.len() <= 80
                    && v.as_str().is_some_and(|s| s.chars().count() <= 300)),
        "invalid_element"
    );
    let rect = &target["rect"];
    ensure!(
        ["x", "y", "width", "height"]
            .iter()
            .all(|key| rect[key].is_number())
            && target["type"] == "element",
        "invalid_element"
    );
    let mut element = json!({"type":"element","rect":rect,"attributes":attrs});
    for (key, limit) in [
        ("selector", 500),
        ("label", 160),
        ("tag", 80),
        ("html", 600),
    ] {
        element[key] = json!(field(target, key, limit)?);
    }
    if let Some(styles) = target["computedStyles"].as_object() {
        ensure!(
            styles.len() <= 6
                && styles
                    .iter()
                    .all(|(k, v)| k.len() <= 80
                        && v.as_str().is_some_and(|s| s.chars().count() <= 1000)),
            "invalid_styles"
        );
        element["computedStyles"] = json!(styles);
    }
    if let Some(components) = target["components"].as_array() {
        ensure!(
            components.len() <= 6
                && components
                    .iter()
                    .all(|v| v.as_str().is_some_and(|s| s.chars().count() <= 80)),
            "invalid_element"
        );
        element["components"] = json!(components);
    }
    if let Some(source) = target.get("source") {
        let file = field(source, "file", 400)?;
        let framework = field(source, "framework", 12)?;
        ensure!(
            matches!(framework, "react" | "vue" | "svelte" | "attribute"),
            "invalid_element"
        );
        let mut hint = json!({"file":file,"framework":framework});
        for key in ["line", "column"] {
            if let Some(item) = source.get(key) {
                hint[key] = json!(item
                    .as_u64()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| anyhow!("invalid_element"))?);
            }
        }
        element["source"] = hint;
    }
    Ok(element)
}

fn pick(value: &Value) -> Result<Value> {
    ensure!(
        serde_json::to_vec(value)?.len() <= 96 * 1024,
        "invalid_page_comment"
    );
    let url = field(value, "url", 2048)?;
    let parsed = reqwest::Url::parse(url)?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https" | "file")
            && parsed.username().is_empty()
            && parsed.password().is_none(),
        "invalid_page_url"
    );
    let viewport = &value["viewport"];
    let target = &value["target"];
    let rect = &target["rect"];
    for axis in ["width", "height"] {
        ensure!(
            viewport[axis]
                .as_f64()
                .is_some_and(|n| n > 0.0 && n <= 10000.0),
            "invalid_viewport"
        );
        ensure!(rect[axis].as_f64().is_some_and(|n| n > 0.0), "invalid_rect");
    }
    ensure!(
        rect["x"].is_number() && rect["y"].is_number(),
        "invalid_rect"
    );
    let target = match target["type"].as_str() {
        Some("area") => {
            let labels = target["elements"]
                .as_array()
                .ok_or_else(|| anyhow!("invalid_area"))?;
            ensure!(
                labels.len() <= 8
                    && labels
                        .iter()
                        .all(|s| s.as_str().is_some_and(|v| v.chars().count() <= 160)),
                "invalid_area"
            );
            json!({"type":"area","rect":rect,"elements":labels})
        }
        Some("element") => element(target)?,
        _ => anyhow::bail!("invalid_target"),
    };
    let mut picked =
        json!({"url":url,"title":field(value,"title",200)?,"viewport":viewport,"target":target});
    if let Some(elements) = value["elements"].as_array() {
        ensure!(elements.len() <= 8, "invalid_element");
        picked["elements"] = json!(elements.iter().map(element).collect::<Result<Vec<_>>>()?);
    }
    for (edits, key, limit) in [
        ("textEdits", "selector", 500),
        ("cssEdits", "property", 120),
    ] {
        if let Some(items) = value[edits].as_array() {
            ensure!(items.len() <= 80, "invalid_edits");
            let mut validated = Vec::new();
            for item in items {
                let mut edit =
                    json!({"before":field(item,"before",1000)?,"after":field(item,"after",1000)?});
                edit[key] = json!(field(item, key, limit)?);
                validated.push(edit);
            }
            picked[edits] = json!(validated);
        }
    }
    Ok(picked)
}

pub fn add(db: &Database, data: &Path, params: &Value) -> Result<Value> {
    let session_id = field(params, "sessionId", 200)?;
    let session = db
        .session_by_id(session_id)?
        // `ChatView.tsx::isEnded`: an exited chat whose resources were only released can still be continued.
        .filter(|s| s.mode == "chat" && !s.read_only && (s.status != "exited" || s.released))
        .ok_or_else(|| anyhow!("session_not_found"))?;
    let id = field(params, "id", 36)?;
    ensure!(
        uuid::Uuid::parse_str(id)?.to_string() == id,
        "invalid_comment_id"
    );
    let body = field(params, "body", 4000)?.trim();
    ensure!(!body.is_empty(), "invalid_page_comment");
    let mut comment = pick(&params["pick"])?;
    let encoded = params["png"]
        .as_str()
        .ok_or_else(|| anyhow!("invalid_image"))?;
    let (bytes, width, height) = image(encoded)?;
    let operation = format!("chrome-comment:{id}");
    use sha2::{Digest, Sha256};
    db.bind_operation(
        &operation,
        "pageComments.add",
        &json!({"sha256":hex::encode(Sha256::digest(serde_json::to_vec(params)?))}),
    )?;
    let receipt = attachments::dispatch(
        db,
        data,
        "attachment.upload",
        &json!({
            "uploadId":id,"sessionId":session_id,"name":"page-comment.png","size":bytes.len(),
            "offset":0,"chunk":encoded,"final":true
        }),
    )?
    .ok_or_else(|| anyhow!("upload_failed"))?;
    let path = &receipt["hostPath"];
    comment.as_object_mut().unwrap().extend(json!({
        "kind":"page","id":id,"body":body,"projectId":session.project_id,"root":session.worktree_path,
        "createdAt":chrono::Utc::now().to_rfc3339(),"provenance":{"previewId":"chrome","sessionId":session_id,"sessionTitle":session.title},
        "shot":{"id":id,"width":width,"height":height,"path":path}
    }).as_object().unwrap().clone());
    let result = review_drafts::mutate(
        db,
        "reviewDrafts.upsert",
        &json!({
            "operationId":operation,"draftId":format!("chrome:{id}"),"draft":comment,
            "scopeProjectId":"chrome-composer","scopeRoot":session_id,"assetPaths":[path],"expectedRevision":0
        }),
    )?;
    ensure!(result["status"] == "ok", "comment_conflict");
    Ok(json!({"id":id}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_only_valid_crops_and_replays_without_duplicate_notes() {
        let temp = tempfile::tempdir().unwrap();
        let db = Database::open(&temp.path().join("db")).unwrap();
        db.transaction(|tx| {
            tx.execute("INSERT INTO sessions(id,title,provider,mode,status,created_at,updated_at) VALUES('s','test','codex','chat','idle','t','t')",[])?;
            Ok(())
        }).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let mut request = json!({"id":id,"sessionId":"s","body":"Review","pick":{"url":"https://example.test","title":"Test","viewport":{"width":800,"height":600},"target":{"type":"area","rect":{"x":1,"y":1,"width":8,"height":8},"elements":[]}},"png":STANDARD.encode(b"not an image")});
        assert!(add(&db, temp.path(), &request).is_err());
        let mut bytes = Vec::new();
        png::Encoder::new(&mut bytes, 1, 1)
            .write_header()
            .unwrap()
            .write_image_data(&[0])
            .unwrap();
        request["png"] = json!(STANDARD.encode(&bytes));
        for _ in 0..2 {
            assert_eq!(add(&db, temp.path(), &request).unwrap()["id"], id);
        }
        let rows = review_drafts::read(
            &db,
            "reviewDrafts.list",
            &json!({"scopeProjectId":"chrome-composer","scopeRoot":"s"}),
        )
        .unwrap();
        assert_eq!(rows["drafts"].as_array().unwrap().len(), 1);
        let shot = &rows["drafts"][0]["draft"]["shot"];
        assert_eq!(
            std::fs::read(shot["path"].as_str().unwrap()).unwrap(),
            bytes
        );
        // A released chat reads as exited but can be continued; an exited one cannot.
        db.transaction(|tx| {
            tx.execute("INSERT INTO sessions(id,title,provider,mode,status,created_at,updated_at,released) VALUES('r','released','codex','chat','exited','t','t',1),('x','ended','codex','chat','exited','t','t',0)",[])?;
            Ok(())
        }).unwrap();
        for (session, accepted) in [("r", true), ("x", false)] {
            let mut other = request.clone();
            other["sessionId"] = json!(session);
            other["id"] = json!(uuid::Uuid::new_v4().to_string());
            assert_eq!(add(&db, temp.path(), &other).is_ok(), accepted, "{session}");
        }
        request["sessionId"] = json!("gone");
        assert!(add(&db, temp.path(), &request)
            .unwrap_err()
            .to_string()
            .contains("session_not_found"));
        assert!(image(&"A".repeat(MAX_BYTES * 2)).is_err());
    }
}
