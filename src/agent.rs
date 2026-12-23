use crate::models::{
    now_ms, ApprovalRequest, FileStat, Item, LlmMessage, LlmToolCall, PermissionMode, ThreadEvent,
    ToolStatus,
};
use crate::provider::{self, ParsedToolCall, ProviderError};
use crate::state::{AppState, PendingApproval};
use crate::tools;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const MAX_TOOL_ROUNDS: usize = 32;

pub fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", Uuid::new_v4().simple())
}

pub fn derive_title(text: &str) -> String {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("New thread")
        .trim();
    let mut title: String = line.chars().take(52).collect();
    if line.chars().count() > 52 {
        title = title.trim_end().to_string();
        title.push('…');
    }
    if title.is_empty() {
        "New thread".into()
    } else {
        title
    }
}

struct TurnContext {
    state: Arc<AppState>,
    thread_id: String,
    cancel: CancellationToken,
    turn_started: Instant,
}

pub async fn run_turn(state: Arc<AppState>, thread_id: String, cancel: CancellationToken) {
    let context = TurnContext {
        state,
        thread_id,
        cancel,
        turn_started: Instant::now(),
    };
    let thread_id = context.thread_id.clone();
    let mut turn_changes: Vec<FileStat> = Vec::new();

    if let Err(message) = run_rounds(&context, &mut turn_changes).await {
        append_error_item(&context.state, &thread_id, &message);
    }

    // Append a summary card for files changed during this turn.
    let changes = turn_changes;
    if !changes.is_empty() {
        let aggregated = aggregate_changes(changes);
        let additions: u32 = aggregated.iter().map(|file| file.additions).sum();
        let deletions: u32 = aggregated.iter().map(|file| file.deletions).sum();
        let item = Item::Changes {
            id: new_id("changes"),
            files: aggregated,
            additions,
            deletions,
            created_at: now_ms(),
        };
        {
            let mut store = context.state.store.write().unwrap();
            if let Some(thread) = store.threads.get_mut(&thread_id) {
                thread.items.push(item.clone());
                thread.updated_at = now_ms();
            }
        }
        context.state.emit_item(&thread_id, &item);
    }

    {
        let mut store = context.state.store.write().unwrap();
        if let Some(thread) = store.threads.get_mut(&thread_id) {
            for item in &mut thread.items {
                if let Item::Assistant { streaming, .. } = item {
                    *streaming = false;
                }
            }
        }
    }
    context.state.persist_thread(&thread_id);
    {
        let mut turns = context.state.runtime.turns.lock().unwrap();
        turns.remove(&thread_id);
    }
    context.state.emit_state(&thread_id);
}

fn aggregate_changes(changes: Vec<FileStat>) -> Vec<FileStat> {
    let mut order: Vec<String> = Vec::new();
    let mut totals: HashMap<String, (u32, u32)> = HashMap::new();
    for change in changes {
        if !totals.contains_key(&change.path) {
            order.push(change.path.clone());
        }
        let entry = totals.entry(change.path).or_insert((0, 0));
        entry.0 += change.additions;
        entry.1 += change.deletions;
    }
    order
        .into_iter()
        .map(|path| {
            let (additions, deletions) = totals[&path];
            FileStat {
                path,
                additions,
                deletions,
            }
        })
        .collect()
}

/// Returns Err(message) when the turn should end with a visible error.
async fn run_rounds(context: &TurnContext, turn_changes: &mut Vec<FileStat>) -> Result<(), String> {
    let state = &context.state;
    let thread_id = &context.thread_id;

    for round in 1..=MAX_TOOL_ROUNDS {
        if context.cancel.is_cancelled() {
            return Ok(());
        }
        let (project_path, project_name, model, permission_mode, mut history, settings, workspace_name) = {
            let store = state.store.read().unwrap();
            let thread = store
                .threads
                .get(thread_id)
                .ok_or_else(|| "This thread no longer exists.".to_string())?;
            let project = store
                .projects
                .iter()
                .find(|project| project.id == thread.project_id)
                .ok_or_else(|| "The project for this thread was removed.".to_string())?;
            (
                PathBuf::from(&project.path),
                project.name.clone(),
                thread.model.clone(),
                thread.permission_mode.clone(),
                thread.llm_history.clone(),
                store.settings.clone(),
                project.name.clone(),
            )
        };

        let system = build_system_message(&project_path, &project_name);
        let mut request_messages = Vec::with_capacity(history.len() + 1);
        request_messages.push(system);
        request_messages.extend(history.clone());

        let item_id_cell = std::sync::Mutex::new(None::<String>);
        let on_delta = |text: &str| {
            if text.is_empty() {
                return;
            }
            let item_id = {
                let mut cell = item_id_cell.lock().unwrap();
                match cell.clone() {
                    Some(id) => id,
                    None => {
                        let id = new_id("item");
                        let item = Item::streaming_assistant(id.clone(), now_ms());
                        {
                            let mut store = state.store.write().unwrap();
                            if let Some(thread) = store.threads.get_mut(thread_id) {
                                thread.items.push(item.clone());
                                thread.updated_at = now_ms();
                            }
                        }
                        state.emit_item(thread_id, &item);
                        *cell = Some(id.clone());
                        id
                    }
                }
            };
            {
                let mut store = state.store.write().unwrap();
                if let Some(thread) = store.threads.get_mut(thread_id) {
                    thread.updated_at = now_ms();
                    if let Some(Item::Assistant { text: body, .. }) =
                        thread.items.iter_mut().find(|item| item.id() == item_id)
                    {
                        body.push_str(text);
                    }
                }
            }
            state.emit(thread_id, ThreadEvent::Delta {
                item_id,
                text: text.to_string(),
            });
        };

        let stream_result = provider::stream_chat(
            &state.client,
            &settings,
            &model,
            &request_messages,
            &tools::tool_specs(),
            &context.cancel,
            &on_delta,
        )
        .await;

        let streaming_id = item_id_cell.into_inner().unwrap();

        match stream_result {
            Err(ProviderError::Cancelled) => {
                if let Some(id) = streaming_id {
                    finalize_assistant_item(state, thread_id, &id, None, None);
                }
                return Ok(());
            }
            Err(ProviderError::Failed(message)) => {
                if let Some(id) = streaming_id {
                    finalize_assistant_item(state, thread_id, &id, None, None);
                }
                return Err(message);
            }
            Ok(outcome) => {
                let content = outcome.content.clone();
                let trimmed = content.trim().to_string();
                if outcome.tool_calls.is_empty() {
                    let worked_ms = Some(context.turn_started.elapsed().as_millis() as u64);
                    let error = if trimmed.is_empty() {
                        Some("The model returned an empty response. Try another model or check the provider settings.".to_string())
                    } else {
                        None
                    };
                    if let Some(id) = streaming_id.clone() {
                        finalize_assistant_item(state, thread_id, &id, worked_ms, error.clone());
                    } else {
                        let item = Item::Assistant {
                            id: new_id("item"),
                            text: trimmed.clone(),
                            created_at: now_ms(),
                            worked_ms,
                            error: error.clone(),
                            streaming: false,
                        };
                        {
                            let mut store = state.store.write().unwrap();
                            if let Some(thread) = store.threads.get_mut(thread_id) {
                                thread.items.push(item.clone());
                                thread.updated_at = now_ms();
                            }
                        }
                        state.emit_item(thread_id, &item);
                    }
                    {
                        let mut store = state.store.write().unwrap();
                        if let Some(thread) = store.threads.get_mut(thread_id) {
                            thread.llm_history.push(LlmMessage::assistant(trimmed.clone()));
                            thread.updated_at = now_ms();
                        }
                    }
                    state.persist_thread(thread_id);
                    return Ok(());
                }

                if let Some(id) = streaming_id {
                    finalize_assistant_item(state, thread_id, &id, None, None);
                }

                let tool_calls_json: Vec<LlmToolCall> = outcome
                    .tool_calls
                    .iter()
                    .map(|call| LlmToolCall {
                        id: call.id.clone(),
                        kind: "function".into(),
                        function: crate::models::LlmFunctionCall {
                            name: call.name.clone(),
                            arguments: call.arguments.clone(),
                        },
                    })
                    .collect();
                let history_len_before = history.len();
                {
                    let mut store = state.store.write().unwrap();
                    if let Some(thread) = store.threads.get_mut(thread_id) {
                        thread.llm_history.push(LlmMessage::assistant_with_tools(
                            if content.is_empty() { None } else { Some(content.clone()) },
                            tool_calls_json,
                        ));
                        thread.updated_at = now_ms();
                    }
                }
                state.persist_thread(thread_id);
                history.clear();

                for call in &outcome.tool_calls {
                    if context.cancel.is_cancelled() {
                        restore_history_len(state, thread_id, history_len_before);
                        return Ok(());
                    }
                    match execute_call(context, call, &project_path, &permission_mode).await {
                        Ok(changes) => turn_changes.extend(changes),
                        Err(message) => {
                            if message == "__cancelled__" {
                                restore_history_len(state, thread_id, history_len_before);
                                return Ok(());
                            }
                            append_error_item(state, thread_id, &message);
                            restore_history_len(state, thread_id, history_len_before);
                            return Ok(());
                        }
                    }
                }
                let _ = (round, workspace_name);
            }
        }
    }

    Err(format!(
        "Stopped after {MAX_TOOL_ROUNDS} tool rounds. Ask for a narrower task or continue in a new message."
    ))
}

fn restore_history_len(state: &AppState, thread_id: &str, len: usize) {
    let mut store = state.store.write().unwrap();
    if let Some(thread) = store.threads.get_mut(thread_id) {
        if thread.llm_history.len() > len {
            thread.llm_history.truncate(len);
        }
        thread.updated_at = now_ms();
    }
    drop(store);
    state.persist_thread(thread_id);
}

async fn execute_call(
    context: &TurnContext,
    call: &ParsedToolCall,
    project_path: &std::path::Path,
    permission_mode: &PermissionMode,
) -> Result<Vec<FileStat>, String> {
    let state = &context.state;
    let thread_id = &context.thread_id;
    let args: Value = match serde_json::from_str::<Value>(&call.arguments) {
        Ok(value) if value.is_object() => value,
        Ok(_) => json!({}),
        Err(_) => json!({}),
    };
    let title = tools::title_for(&call.name, &args);
    let item_id = new_id("tool");
    let needs_approval =
        *permission_mode == PermissionMode::Default && tools::requires_approval(&call.name);

    let initial_status = if needs_approval {
        ToolStatus::AwaitingApproval
    } else {
        ToolStatus::Running
    };
    let item = Item::Tool {
        id: item_id.clone(),
        call_id: call.id.clone(),
        name: call.name.clone(),
        args: args.clone(),
        title: title.clone(),
        output: None,
        status: initial_status,
        changes: Vec::new(),
        duration_ms: None,
        created_at: now_ms(),
    };
    {
        let mut store = state.store.write().unwrap();
        if let Some(thread) = store.threads.get_mut(thread_id) {
            thread.items.push(item.clone());
            thread.updated_at = now_ms();
        }
    }
    state.emit_item(thread_id, &item);
    state.persist_thread(thread_id);

    let mut final_title = title;
    let outcome = if needs_approval {
        let request = approval_request(&call.name, &args);
        let approval_id = request.id.clone();
        let (tx, rx) = oneshot::channel::<bool>();
        {
            let mut turns = state.runtime.turns.lock().unwrap();
            if let Some(handle) = turns.get_mut(thread_id) {
                handle.approval = Some(PendingApproval {
                    request: request.clone(),
                    respond: tx,
                });
            }
        }
        state.emit_state(thread_id);

        let decision = tokio::select! {
            _ = context.cancel.cancelled() => None,
            result = rx => Some(result.unwrap_or(false)),
        };
        {
            let mut turns = state.runtime.turns.lock().unwrap();
            if let Some(handle) = turns.get_mut(thread_id) {
                if handle
                    .approval
                    .as_ref()
                    .map(|pending| pending.request.id == approval_id)
                    .unwrap_or(false)
                {
                    handle.approval = None;
                }
            }
        }
        state.emit_state(thread_id);

        match decision {
            None => {
                update_tool_item(state, thread_id, &item_id, |item| {
                    if let Item::Tool { status, title, output, .. } = item {
                        *status = ToolStatus::Cancelled;
                        *title = "Stopped".into();
                        *output = Some("The user stopped this action.".into());
                    }
                });
                state.persist_thread(thread_id);
                return Err("__cancelled__".into());
            }
            Some(false) => {
                final_title = denial_title(&call.name, &args);
                tools::ToolOutcome {
                    output: "The user denied this action. Do not retry it. Ask the user how to proceed or choose another approach.".into(),
                    status: ToolStatus::Denied,
                    changes: Vec::new(),
                    duration_ms: 0,
                }
            }
            Some(true) => {
                update_tool_item(state, thread_id, &item_id, |item| {
                    if let Item::Tool { status, .. } = item {
                        *status = ToolStatus::Running;
                    }
                });
                tools::execute(&call.name, &args, project_path, &context.cancel).await
            }
        }
    } else {
        tools::execute(&call.name, &args, project_path, &context.cancel).await
    };

    if context.cancel.is_cancelled() {
        update_tool_item(state, thread_id, &item_id, |item| {
            if let Item::Tool { status, output, duration_ms, .. } = item {
                *status = ToolStatus::Cancelled;
                *output = Some("The user stopped this turn.".into());
                *duration_ms = Some(outcome.duration_ms);
            }
        });
        state.persist_thread(thread_id);
        return Err("__cancelled__".into());
    }

    let changes = outcome.changes.clone();
    let output_for_model = outcome.output.clone();
    let status = outcome.status.clone();
    let duration_ms = outcome.duration_ms;
    let final_output = tools::truncate_middle(&outcome.output, 20_000);
    let final_changes = changes.clone();
    update_tool_item(state, thread_id, &item_id, move |item| {
        if let Item::Tool {
            title: item_title,
            status: item_status,
            output,
            changes: item_changes,
            duration_ms: item_duration,
            ..
        } = item
        {
            *item_title = final_title;
            *item_status = status;
            *output = Some(final_output);
            *item_changes = final_changes;
            *item_duration = Some(duration_ms);
        }
    });
    {
        let mut store = state.store.write().unwrap();
        if let Some(thread) = store.threads.get_mut(thread_id) {
            let result_text = if output_for_model.trim().is_empty() {
                "(no output)".to_string()
            } else {
                output_for_model
            };
            thread
                .llm_history
                .push(LlmMessage::tool(call.id.clone(), call.name.clone(), result_text));
            thread.updated_at = now_ms();
        }
    }
    state.persist_thread(thread_id);
    Ok(changes)
}

fn approval_request(name: &str, args: &Value) -> ApprovalRequest {
    match name {
        "run_command" => {
            let command = args
                .get("command")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string();
            ApprovalRequest {
                id: new_id("approval"),
                tool: name.to_string(),
                summary: "OpenCodex wants to run a command".into(),
                command: Some(command),
                detail: Some("The command runs with your user permissions in the project folder.".into()),
            }
        }
        "delete_file" => {
            let path = args
                .get("path")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string();
            ApprovalRequest {
                id: new_id("approval"),
                tool: name.to_string(),
                summary: "OpenCodex wants to delete a file".into(),
                command: None,
                detail: Some(path),
            }
        }
        other => ApprovalRequest {
            id: new_id("approval"),
            tool: other.to_string(),
            summary: format!("OpenCodex wants to use {other}"),
            command: None,
            detail: None,
        },
    }
}

fn denial_title(name: &str, args: &Value) -> String {
    match name {
        "run_command" => {
            let command = args
                .get("command")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            format!("Not approved: {}", tools::one_line(command))
        }
        "delete_file" => {
            let path = args.get("path").and_then(|value| value.as_str()).unwrap_or("");
            format!("Not approved: delete {path}")
        }
        other => format!("Not approved: {other}"),
    }
}

fn update_tool_item(
    state: &AppState,
    thread_id: &str,
    item_id: &str,
    update: impl FnOnce(&mut Item),
) {
    let updated = {
        let mut store = state.store.write().unwrap();
        let Some(thread) = store.threads.get_mut(thread_id) else {
            return;
        };
        let Some(item) = thread.items.iter_mut().find(|item| item.id() == item_id) else {
            return;
        };
        update(item);
        thread.updated_at = now_ms();
        item.clone()
    };
    state.emit_item(thread_id, &updated);
}

fn finalize_assistant_item(
    state: &AppState,
    thread_id: &str,
    item_id: &str,
    worked_ms: Option<u64>,
    error: Option<String>,
) {
    let updated = {
        let mut store = state.store.write().unwrap();
        let Some(thread) = store.threads.get_mut(thread_id) else {
            return;
        };
        let Some(item) = thread.items.iter_mut().find(|item| item.id() == item_id) else {
            return;
        };
        if let Item::Assistant {
            streaming,
            worked_ms: item_worked,
            error: item_error,
            ..
        } = item
        {
            *streaming = false;
            if worked_ms.is_some() {
                *item_worked = worked_ms;
            }
            if error.is_some() {
                *item_error = error;
            }
        }
        thread.updated_at = now_ms();
        item.clone()
    };
    state.emit_item(thread_id, &updated);
}

fn append_error_item(state: &AppState, thread_id: &str, message: &str) {
    let item = Item::Assistant {
        id: new_id("item"),
        text: "I couldn't complete this turn.".into(),
        created_at: now_ms(),
        worked_ms: None,
        error: Some(message.to_string()),
        streaming: false,
    };
    {
        let mut store = state.store.write().unwrap();
        if let Some(thread) = store.threads.get_mut(thread_id) {
            thread.items.push(item.clone());
            thread.updated_at = now_ms();
        }
    }
    state.emit_item(thread_id, &item);
    state.persist_thread(thread_id);
}

fn build_system_message(workspace: &std::path::Path, project_name: &str) -> LlmMessage {
    let mut prompt = format!(
        "You are OpenCodex, a local coding agent working in the project \"{project_name}\" at {}.\n\
Use the provided tools to inspect the workspace, change files, and run commands. Stay inside the workspace.\n\n\
Guidelines:\n\
- Read the relevant files before you edit them. Use edit_file for small changes, and write_file for new files or full rewrites.\n\
- Keep changes focused on the request. Match the project's existing style and conventions.\n\
- Use run_command to run tests, builds, or checks when useful. Commands may need user approval; if a command is denied, do not retry it.\n\
- If AGENTS.md exists in the workspace, follow its project instructions.\n\
- Never claim a command or test passed unless you ran it and saw the result.\n\
- When finished, give a short summary of what changed and how you checked it. Use relative file paths.\n\
- Do not ask unnecessary questions. Make reasonable local choices and state them.",
        workspace.display()
    );
    if let Ok(agents) = fs::read_to_string(workspace.join("AGENTS.md")) {
        let agents = agents.trim();
        if !agents.is_empty() {
            prompt.push_str("\n\n# AGENTS.md instructions\n");
            prompt.push_str(&tools::truncate_middle(agents, 16_000));
        }
    }
    LlmMessage {
        role: "system".into(),
        content: Some(prompt),
        tool_calls: None,
        tool_call_id: None,
        name: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_title_shortens_first_line() {
        assert_eq!(derive_title("Fix the bug"), "Fix the bug");
        let long = "a".repeat(80);
        let title = derive_title(&long);
        assert_eq!(title.chars().count(), 53);
        assert!(title.ends_with('…'));
        assert_eq!(derive_title("\n\n  Hello there\nsecond"), "Hello there");
    }

    #[test]
    fn aggregate_changes_sums_by_path() {
        let result = aggregate_changes(vec![
            FileStat { path: "a.rs".into(), additions: 2, deletions: 1 },
            FileStat { path: "b.rs".into(), additions: 1, deletions: 0 },
            FileStat { path: "a.rs".into(), additions: 3, deletions: 4 },
        ]);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].path, "a.rs");
        assert_eq!((result[0].additions, result[0].deletions), (5, 5));
        assert_eq!(result[1].path, "b.rs");
    }
}
