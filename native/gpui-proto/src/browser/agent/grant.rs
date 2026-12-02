use std::cell::Cell;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use serde::Deserialize;
use threadterm_client::browser::BrowserClient;

use crate::browser::PageKey;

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
    revocation: Rc<Cell<Option<Arc<AtomicBool>>>>,
    generation: u64,
}

impl Default for PageGrant {
    fn default() -> Self {
        Self {
            state: State::Off,
            revocation: Rc::default(),
            generation: 0,
        }
    }
}

impl PageGrant {
    pub fn revoker(&self) -> impl Fn() + use<> {
        let revocation = self.revocation.clone();
        move || Self::revoke(&revocation)
    }

    pub fn confirm(&mut self, intent: Intent) {
        self.revocation.set(Some(intent.token.clone()));
        self.state = State::Confirming(intent);
    }

    fn revoke(revocation: &Cell<Option<Arc<AtomicBool>>>) {
        if let Some(token) = revocation.take() {
            token.store(false, Ordering::Release);
        }
    }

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
        Self::revoke(&self.revocation);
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
                tab_id: "tab".into(),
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
        grant.confirm(intent.clone());
        grant.state = State::Attaching(intent.clone());
        grant.clear();
        assert!(!intent.alive());
        assert_ne!(grant.generation(), intent.generation);
        assert!(matches!(grant.state, State::Off));
    }

    #[test]
    fn native_navigation_retires_the_grant_before_queued_ui_cleanup() {
        use crate::browser::{PageFence, PageLife};

        let page = PageFence::new("session".into(), "tab".into());
        let mut grant = PageGrant::default();
        let intent = Intent {
            page: page.finish(),
            origin: "http://localhost:3000".into(),
            lease: 1,
            connection: 1,
            control_epoch: "database".into(),
            access: Access::Read,
            generation: grant.generation(),
            token: Arc::new(AtomicBool::new(true)),
        };
        grant.confirm(intent.clone());
        let revoke = grant.revoker();
        *page.listener.borrow_mut() = Some(Rc::new(move |event| {
            if matches!(event, PageLife::NavigationStarting(_)) {
                revoke();
            }
        }));
        page.start();
        assert!(!intent.alive());
        assert!(matches!(grant.state, State::Confirming(_)));
        assert_eq!(grant.generation(), intent.generation);
    }
}
