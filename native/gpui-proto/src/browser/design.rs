//! Host-owned saved annotations and draft handoff data.
//!
//! Page messages can describe targets. They cannot save a note or attach it to
//! a chat draft. This window-local queue survives a source chat disappearing.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{IssueRect, IssueViewport};

/// A host-assigned browser tab plus its top-level document generation.
/// `tab_id` is never inferred from a URL and generations are unrelated to
/// capture request ids.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageKey {
    pub source_session_id: String,
    pub tab_id: String,
    pub document_generation: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageTargetKind {
    Element,
    Region,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageTarget {
    pub kind: PageTargetKind,
    pub node_ref: Option<String>,
    pub selector: String,
    pub text: String,
    pub rect: IssueRect,
    pub viewport: IssueViewport,
    pub scroll_x: f64,
    pub scroll_y: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shot {
    pub id: String,
    pub png_data_url: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Annotation {
    pub id: String,
    pub number: u32,
    pub page: PageKey,
    pub url: String,
    pub target: PageTarget,
    pub comment: String,
    pub screenshot: Option<Shot>,
    pub stale: bool,
    pub source_gone: bool,
    #[serde(default)]
    pub(super) style_edits: Vec<super::styles::StyleEdit>,
}

impl Annotation {
    pub fn draft_text(&self, zh: bool) -> String {
        let label = if self.target.text.trim().is_empty() {
            &self.target.selector
        } else {
            &self.target.text
        };
        let mut draft = if zh {
            format!(
                "页面批注 #{}\n地址：{}\n目标：{}\n选择器：{}\n位置：{:.0}×{:.0}，坐标 ({:.0}, {:.0})\n\n{}",
                self.number,
                self.url,
                label,
                self.target.selector,
                self.target.rect.width,
                self.target.rect.height,
                self.target.rect.x,
                self.target.rect.y,
                self.comment
            )
        } else {
            format!(
                "Page annotation #{}\nURL: {}\nTarget: {}\nSelector: {}\nRect: {:.0}×{:.0} at ({:.0}, {:.0})\n\n{}",
                self.number,
                self.url,
                label,
                self.target.selector,
                self.target.rect.width,
                self.target.rect.height,
                self.target.rect.x,
                self.target.rect.y,
                self.comment
            )
        };
        if !self.style_edits.is_empty() {
            draft.push_str(if zh { "\n\nCSS 属性" } else { "\n\nCSS properties" });
            for edit in &self.style_edits {
                use std::fmt::Write as _;
                let _ = write!(draft, "\n{}: {} → {}", edit.property, edit.before_computed, edit.after);
            }
        }
        draft
    }
}

#[derive(Clone, Debug)]
pub struct DraftBatch {
    pub batch_id: String,
    pub source_session_id: String,
    pub notes: Vec<Annotation>,
}

impl DraftBatch {
    pub fn note_ids(&self) -> Vec<String> {
        self.notes.iter().map(|note| note.id.clone()).collect()
    }
    pub fn selected_shots(&self, selected_images: &[String]) -> Vec<(String, String)> {
        let selected: HashSet<_> = selected_images.iter().map(String::as_str).collect();
        self.notes
            .iter()
            .filter(|note| selected.contains(note.id.as_str()))
            .filter_map(|note| {
                note.screenshot
                    .as_ref()
                    .map(|shot| (note.id.clone(), shot.png_data_url.clone()))
            })
            .collect()
    }
    pub fn all_shot_note_ids(&self) -> Vec<String> {
        self.notes
            .iter()
            .filter(|note| note.screenshot.is_some())
            .map(|note| note.id.clone())
            .collect()
    }
}

/// The queue is cleared only by an exact conclusive receipt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DraftReceipt {
    Added {
        batch_id: String,
        note_ids: Vec<String>,
    },
    NeedsImageChoice {
        note_ids: Vec<String>,
    },
    DraftUnavailable,
    SourceGone,
}

/// Saved annotations for this native window.
#[derive(Default)]
pub struct AnnotationQueue {
    notes: HashMap<String, Annotation>,
    order: Vec<String>,
    next_number: u32,
    next_id: u64,
    next_batch: u64,
    batches: HashMap<String, Vec<String>>,
    closed_tabs: HashSet<String>,
}

impl AnnotationQueue {
    pub fn close_tab(&mut self, page: &PageKey) {
        if self
            .notes
            .values()
            .any(|note| note.page.tab_id == page.tab_id)
        {
            self.closed_tabs.insert(page.tab_id.clone());
        }
    }

    /// When the visible tab has no pending notes, expose the oldest closed
    /// tab from the same source session. Each handoff still has one tab owner.
    pub fn pending_page(&self, current: &PageKey) -> PageKey {
        if self
            .notes
            .values()
            .any(|note| note.page.tab_id == current.tab_id)
        {
            return current.clone();
        }
        self.order
            .iter()
            .filter_map(|id| self.notes.get(id))
            .find(|note| {
                note.page.source_session_id == current.source_session_id
                    && self.closed_tabs.contains(&note.page.tab_id)
            })
            .map_or_else(|| current.clone(), |note| note.page.clone())
    }

    pub fn retain_sources(&mut self, known: &HashSet<String>) {
        for note in self.notes.values_mut() {
            if !known.contains(&note.page.source_session_id) {
                note.source_gone = true;
            }
        }
    }

    pub fn save(&mut self, mut note: Annotation) -> Annotation {
        if note.id.is_empty() {
            self.next_id = self.next_id.wrapping_add(1);
            note.id = format!("annotation-{}", self.next_id);
        }
        if let Some(previous) = self.notes.get(&note.id) {
            note.number = previous.number;
        } else {
            self.next_number = self.next_number.saturating_add(1).max(1);
            note.number = self.next_number;
            self.order.push(note.id.clone());
        }
        self.notes.insert(note.id.clone(), note.clone());
        note
    }
    pub fn get(&self, id: &str) -> Option<&Annotation> {
        self.notes.get(id)
    }
    pub fn next_number(&self) -> u32 {
        self.next_number.saturating_add(1).max(1)
    }
    /// Notes remain visible after a reload. The active document controls pins
    /// and targets, while this list retains the same source tab's history.
    pub fn notes_for(&self, page: &PageKey) -> Vec<Annotation> {
        self.page_notes(page).cloned().collect()
    }

    pub fn page_notes<'a>(&'a self, page: &'a PageKey) -> impl Iterator<Item = &'a Annotation> {
        self.order
            .iter()
            .filter_map(|id| self.notes.get(id))
            .filter(|note| {
                note.page.source_session_id == page.source_session_id
                    && note.page.tab_id == page.tab_id
            })
    }
    pub fn orphan_notes(&self) -> impl Iterator<Item = &Annotation> {
        self.order
            .iter()
            .filter_map(|id| self.notes.get(id))
            .filter(|note| note.source_gone)
    }
    pub fn batch_for_page(&mut self, page: &PageKey) -> DraftBatch {
        self.next_batch = self.next_batch.wrapping_add(1);
        let notes = self.notes_for(page);
        let batch_id = format!(
            "{}:{}:{}:{}",
            page.source_session_id, page.tab_id, page.document_generation, self.next_batch
        );
        self.batches.insert(
            batch_id.clone(),
            notes.iter().map(|note| note.id.clone()).collect(),
        );
        DraftBatch {
            batch_id,
            source_session_id: page.source_session_id.clone(),
            notes,
        }
    }
    /// Replace a saved preview only while the same image remains its source.
    pub(super) fn replace_screenshot(&mut self, id: &str, source_id: &str, shot: Shot) {
        if let Some(note) = self.notes.get_mut(id)
            && note.screenshot.as_ref().is_some_and(|image| image.id == source_id)
        {
            note.screenshot = Some(shot);
        }
    }

    pub fn remove(&mut self, id: &str) -> Option<Annotation> {
        let note = self.notes.remove(id)?;
        self.order.retain(|known| known != id);
        Some(note)
    }
    pub fn mark_source_gone(&mut self, source_session_id: &str) {
        for note in self
            .notes
            .values_mut()
            .filter(|note| note.page.source_session_id == source_session_id)
        {
            note.source_gone = true;
        }
    }
    pub fn mark_stale(&mut self, id: &str) {
        if let Some(note) = self.notes.get_mut(id) {
            note.stale = true;
        }
    }
    pub fn mark_document_stale(&mut self, page: &PageKey) {
        for note in self.notes.values_mut().filter(|note| note.page == *page) {
            note.stale = true;
        }
    }
    /// Drops a frozen submission snapshot when its browser UI is dismissed.
    /// A capacity-choice retry keeps the snapshot until it is either added or
    /// explicitly discarded.
    pub fn discard_batch(&mut self, batch_id: &str) {
        self.batches.remove(batch_id);
    }

    pub fn batch_is_live(&self, batch: &DraftBatch) -> bool {
        self.batches.get(&batch.batch_id).is_some_and(|ids| {
            !ids.is_empty()
                && ids.iter().all(|id| {
                    self.notes
                        .get(id)
                        .is_some_and(|note| note.page.source_session_id == batch.source_session_id)
                })
        })
    }
    pub fn clear_added(&mut self, receipt: &DraftReceipt) -> bool {
        let DraftReceipt::Added { batch_id, note_ids } = receipt else {
            return false;
        };
        let wanted: HashSet<_> = note_ids.iter().map(String::as_str).collect();
        let matching = self.batches.get(batch_id).is_some_and(|frozen| {
            frozen.len() == wanted.len() && frozen.iter().all(|id| wanted.contains(id.as_str()))
        });
        if !matching {
            return false;
        }
        self.order.retain(|id| !wanted.contains(id.as_str()));
        self.notes.retain(|id, _| !wanted.contains(id.as_str()));
        self.batches.remove(batch_id);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn page(tab_id: &str) -> PageKey {
        PageKey {
            source_session_id: "a".into(),
            tab_id: tab_id.into(),
            document_generation: 3,
        }
    }
    fn note(page: PageKey) -> Annotation {
        Annotation {
            id: String::new(),
            number: 0,
            url: "https://example.test".into(),
            page,
            target: PageTarget {
                kind: PageTargetKind::Element,
                node_ref: Some("n1".into()),
                selector: "#one".into(),
                text: "one".into(),
                rect: IssueRect {
                    x: 1.,
                    y: 2.,
                    width: 3.,
                    height: 4.,
                },
                viewport: IssueViewport {
                    width: 100.,
                    height: 100.,
                },
                scroll_x: 0.,
                scroll_y: 0.,
            },
            comment: "note".into(),
            screenshot: None,
            stale: false,
            source_gone: false,
            style_edits: Vec::new(),
        }
    }
    #[test]
    fn numbers_stay_stable_when_an_earlier_note_is_deleted() {
        let mut queue = AnnotationQueue::default();
        let first = queue.save(note(page("one")));
        let second = queue.save(note(page("one")));
        queue.remove(&first.id);
        assert_eq!(queue.get(&second.id).unwrap().number, 2);
    }
    #[test]
    fn same_url_tabs_have_independent_batches() {
        let mut queue = AnnotationQueue::default();
        queue.save(note(page("one")));
        queue.save(note(page("two")));
        assert_eq!(queue.batch_for_page(&page("one")).notes.len(), 1);
        assert_eq!(queue.batch_for_page(&page("two")).notes.len(), 1);
    }
    #[test]
    fn source_gone_retains_notes() {
        let mut queue = AnnotationQueue::default();
        let saved = queue.save(note(page("one")));
        queue.mark_source_gone("a");
        assert!(queue.get(&saved.id).unwrap().source_gone);
        assert_eq!(queue.orphan_notes().count(), 1);
    }
    #[test]
    fn only_matching_added_receipt_clears_the_batch() {
        let mut queue = AnnotationQueue::default();
        let saved = queue.save(note(page("one")));
        let batch = queue.batch_for_page(&page("one"));
        assert!(!queue.clear_added(&DraftReceipt::Added {
            batch_id: "old".into(),
            note_ids: vec![saved.id.clone()]
        }));
        assert!(queue.get(&saved.id).is_some());
        assert!(queue.clear_added(&DraftReceipt::Added {
            batch_id: batch.batch_id,
            note_ids: vec![saved.id.clone()]
        }));
        assert!(queue.get(&saved.id).is_none());
    }

    #[test]
    fn stale_document_notes_join_their_original_tab_batch() {
        let mut queue = AnnotationQueue::default();
        let old_page = page("one");
        let old = queue.save(note(old_page.clone()));
        queue.mark_document_stale(&old_page);
        let new_page = PageKey {
            document_generation: 4,
            ..old_page
        };
        let new = queue.save(note(new_page.clone()));
        assert!(queue.get(&old.id).unwrap().stale);
        assert!(!queue.get(&new.id).unwrap().stale);
        let batch = queue.batch_for_page(&new_page);
        assert_eq!(batch.note_ids(), [old.id, new.id]);
    }

    #[test]
    fn concurrent_snapshots_cannot_repeat_a_handoff() {
        let mut queue = AnnotationQueue::default();
        queue.save(note(page("one")));
        let first = queue.batch_for_page(&page("one"));
        let second = queue.batch_for_page(&page("one"));
        assert!(queue.batch_is_live(&first));
        let note_ids = first.note_ids();
        assert!(queue.clear_added(&DraftReceipt::Added {
            batch_id: first.batch_id,
            note_ids,
        }));
        assert!(!queue.batch_is_live(&second));
    }
}
