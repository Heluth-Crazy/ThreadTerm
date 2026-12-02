use std::cell::Cell;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use serde::Deserialize;
use threadterm_client::browser::BrowserClient;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PageKey {
    pub source_session_id: String,
    pub tab_id: String,
    pub document_generation: u64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum PageLife {
    NavigationStarting,
    DocumentReady,
    SameDocumentChanged,
    Hidden,
    Closed,
    SourceGone,
}

/// The COM event updates this clock before any GPUI event can run. An executor
/// callback from the previous document stops as soon as WebView2 starts moving.
#[derive(Default)]
pub(in crate::browser) struct PageClock {
    pub document: Arc<AtomicU64>,
    pub revision: Arc<AtomicU64>,
    pub ready: Cell<bool>,
    pub navigation: Cell<Option<u64>>,
    pub instance: Cell<u64>,
}

impl PageClock {
    pub fn change_document(&self) {
        self.ready.set(false);
        self.document.fetch_add(1, Ordering::AcqRel);
        self.change_route();
    }

    pub fn change_route(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
    }

    pub fn mark(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn document_generation(&self) -> u64 {
        self.document.load(Ordering::Acquire)
    }

    pub fn replace_view(&self) -> u64 {
        self.change_document();
        self.navigation.set(None);
        let instance = self.instance.get().wrapping_add(1);
        self.instance.set(instance);
        instance
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Access {
    Read,
    Control,
}

impl Access {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Control => "control",
        }
    }
}

#[derive(Clone)]
pub(super) struct Intent {
    pub page: PageKey,
    pub origin: String,
    pub lease: i64,
    pub connection: u64,
    // The control pipe authenticates with the database epoch.
    pub control_epoch: String,
    pub access: Access,
    pub generation: u64,
    pub token: Arc<AtomicBool>,
}

impl Intent {
    pub fn alive(&self) -> bool {
        self.token.load(Ordering::Acquire)
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Attachment {
    pub attachment_id: String,
    pub attachment_generation: u64,
    pub runtime_epoch: String,
    pub view_generation: u64,
}

#[derive(Clone)]
pub(super) struct Registered {
    pub client: BrowserClient,
    pub attachment: Attachment,
    pub tab: String,
}

pub(super) enum State {
    Off,
    Confirming(Intent),
    Attaching(Intent),
    Read(Intent, Registered),
    Control(Intent, Registered),
}

pub(super) struct PageGrant {
    pub state: State,
    pub clock: Rc<PageClock>,
    pub tab_id: String,
    generation: u64,
}

impl Default for PageGrant {
    fn default() -> Self {
        Self {
            state: State::Off,
            clock: Rc::default(),
            tab_id: crate::store::operation_id(),
            generation: 0,
        }
    }
}

impl PageGrant {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn intent(&self) -> Option<&Intent> {
        match &self.state {
            State::Off => None,
            State::Confirming(intent)
            | State::Attaching(intent)
            | State::Read(intent, _)
            | State::Control(intent, _) => Some(intent),
        }
    }

    pub fn active(&self) -> Option<(&Intent, &Registered)> {
        match &self.state {
            State::Read(intent, registered) | State::Control(intent, registered)
                if intent.alive() =>
            {
                Some((intent, registered))
            }
            _ => None,
        }
    }

    pub fn clear(&mut self) -> Option<Registered> {
        self.generation = self.generation.wrapping_add(1);
        if let Some(intent) = self.intent() {
            intent.token.store(false, Ordering::Release);
        }
        match std::mem::replace(&mut self.state, State::Off) {
            State::Read(_, registered) | State::Control(_, registered) => Some(registered),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelling_an_intent_retires_it_before_reopening() {
        let mut grant = PageGrant::default();
        let token = Arc::new(AtomicBool::new(true));
        let intent = Intent {
            page: PageKey {
                source_session_id: "a".into(),
                tab_id: grant.tab_id.clone(),
                document_generation: 1,
            },
            origin: "http://localhost:3000".into(),
            lease: 1,
            connection: 1,
            control_epoch: "database".into(),
            access: Access::Read,
            generation: grant.generation(),
            token: token.clone(),
        };
        grant.state = State::Attaching(intent.clone());
        grant.clear();
        assert!(!intent.alive());
        assert_ne!(grant.generation(), intent.generation);
        assert!(matches!(grant.state, State::Off));
    }

    #[test]
    fn routes_fence_old_operations_without_replacing_the_document() {
        let clock = PageClock::default();
        clock.change_document();
        clock.ready.set(true);
        let old = clock.mark();
        clock.change_route();
        assert_ne!(clock.mark(), old);
        assert_eq!(clock.document_generation(), 1);
        assert!(clock.ready.get());
        clock.change_document();
        assert_eq!(clock.document_generation(), 2);
        assert!(!clock.ready.get());
    }
}
