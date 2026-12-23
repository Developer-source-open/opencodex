use crate::models::{
    now_ms, ApprovalRequest, Item, Thread, ThreadEvent, ThreadSummary, ThreadView,
};
use crate::store::Store;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, RwLock};
use tokio::sync::{broadcast, oneshot};
use tokio_util::sync::CancellationToken;

pub struct PendingApproval {
    pub request: ApprovalRequest,
    pub respond: oneshot::Sender<bool>,
}

pub struct TurnHandle {
    pub cancel: CancellationToken,
    pub approval: Option<PendingApproval>,
}

pub struct Runtime {
    pub turns: Mutex<HashMap<String, TurnHandle>>,
    pub events: Mutex<HashMap<String, broadcast::Sender<ThreadEvent>>>,
}

pub struct AppState {
    pub data_dir: PathBuf,
    pub store: RwLock<Store>,
    pub runtime: Runtime,
    pub client: reqwest::Client,
}

impl AppState {
    pub fn new(data_dir: PathBuf, client: reqwest::Client) -> Self {
        Self {
            store: RwLock::new(Store::load(data_dir.clone())),
            data_dir,
            runtime: Runtime {
                turns: Mutex::new(HashMap::new()),
                events: Mutex::new(HashMap::new()),
            },
            client,
        }
    }

    pub fn emit(&self, thread_id: &str, event: ThreadEvent) {
        let sender = {
            let mut events = self.runtime.events.lock().unwrap();
            events
                .entry(thread_id.to_string())
                .or_insert_with(|| broadcast::channel(512).0)
                .clone()
        };
        let _ = sender.send(event);
    }

    pub fn subscribe(&self, thread_id: &str) -> broadcast::Receiver<ThreadEvent> {
        let mut events = self.runtime.events.lock().unwrap();
        events
            .entry(thread_id.to_string())
            .or_insert_with(|| broadcast::channel(512).0)
            .subscribe()
    }

    pub fn emit_item(&self, thread_id: &str, item: &Item) {
        self.emit(thread_id, ThreadEvent::Item { item: item.clone() });
    }

    pub fn emit_state(&self, thread_id: &str) {
        let (title, updated_at) = {
            let store = self.store.read().unwrap();
            match store.threads.get(thread_id) {
                Some(thread) => (thread.title.clone(), thread.updated_at),
                None => (String::new(), now_ms()),
            }
        };
        let (running, pending_approval) = self.runtime_view(thread_id);
        self.emit(
            thread_id,
            ThreadEvent::State {
                running,
                pending_approval,
                title,
                updated_at,
            },
        );
    }

    pub fn runtime_view(&self, thread_id: &str) -> (bool, Option<ApprovalRequest>) {
        let turns = self.runtime.turns.lock().unwrap();
        match turns.get(thread_id) {
            Some(handle) => (
                true,
                handle.approval.as_ref().map(|pending| pending.request.clone()),
            ),
            None => (false, None),
        }
    }

    pub fn thread_view(&self, thread: &Thread) -> ThreadView {
        let (running, pending_approval) = self.runtime_view(&thread.id);
        ThreadView {
            thread: thread.clone(),
            running,
            pending_approval,
        }
    }

    pub fn thread_summary(&self, thread: &Thread) -> ThreadSummary {
        let (running, pending_approval) = self.runtime_view(&thread.id);
        ThreadSummary {
            id: thread.id.clone(),
            project_id: thread.project_id.clone(),
            title: thread.title.clone(),
            model: thread.model.clone(),
            permission_mode: thread.permission_mode.clone(),
            created_at: thread.created_at,
            updated_at: thread.updated_at,
            running,
            pending_approval,
        }
    }

    pub fn persist_thread(&self, thread_id: &str) {
        let store = self.store.read().unwrap();
        if let Some(thread) = store.threads.get(thread_id) {
            store.save_thread(thread);
        }
    }
}
