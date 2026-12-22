//! Durable draft attachments and queued turns. Restored queues wait for explicit resume.
use super::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn queue_value(item: &QueuedTurn) -> Value {
    json!({"id": item.id, "text": item.text, "images": item.images, "files": item.files})
}
fn paths(value: &Value) -> Vec<PathBuf> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from).collect()
}
fn queued(value: &Value) -> Option<QueuedTurn> {
    Some(QueuedTurn { id: value["id"].as_u64()?, text: value["text"].as_str()?.into(), images: paths(&value["images"]), files: paths(&value["files"]) })
}
fn state_path() -> PathBuf { crate::paths::app_config_dir().join("native-runtime.json") }

impl Shell {
    pub(super) fn persist_runtime(&mut self) -> Result<(), String> {
        if !self.runtime_loaded { return Err("待发消息尚未恢复，暂不能保存或重启".into()); }
        let mut entries = BTreeMap::new();
        for session in &self.sessions {
            let active = self.active_id.as_deref() == Some(session.id.as_str());
            let images = if active { &self.pending_images } else { self.draft_images.get(&session.id).unwrap_or(&EMPTY_PATHS) };
            let files = if active { &self.pending_files } else { self.draft_files.get(&session.id).unwrap_or(&EMPTY_PATHS) };
            let run = self.runs.get(&session.id);
            let queue: Vec<_> = run.into_iter().flat_map(|run| run.queue.iter()).map(queue_value).collect();
            let rejected: Vec<_> = run.into_iter().flat_map(|run| {
                run.queue.iter().filter(|item| run.rejected_403.contains(&item.id)).map(|item| item.id)
            }).collect();
            let steer = run.and_then(|run| run.steer_pending.as_ref()).map(queue_value);
            let pending = run.and_then(|run| run.pending_turn.as_ref()).map(|turn| queue_value(&turn.item));
            if queue.is_empty() && steer.is_none() && pending.is_none() && images.is_empty() && files.is_empty() { continue; }
            entries.insert(&session.id, json!({"images": images, "files": files, "queue": queue,
                "steerPending": steer, "pendingTurn": pending, "uncertainSteers": run.map(|run| &run.uncertain_steer),
                "rejected403": rejected}));
        }
        if entries.is_empty() && self.runtime_saved.is_empty() { return Ok(()); }
        let text = serde_json::to_string(&json!({"schemaVersion": 1, "sessions": entries})).map_err(|error| error.to_string())?;
        if text == self.runtime_saved { return Ok(()); }
        crate::file_store::write_atomic(&state_path(), text.as_bytes()).map_err(|error| error.to_string())?;
        self.runtime_saved = text; Ok(())
    }

    pub(super) fn restore_runtime(&mut self) {
        if self.runtime_loaded { return; }
        let text = match std::fs::read_to_string(state_path()) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => { self.runtime_loaded = true; return; }
            Err(error) => { self.status = Notice::Fields("run.pendingError", vec![("error", error.to_string())]); return; }
        };
        let data = match serde_json::from_str::<Value>(&text) {
            Ok(data) if data["schemaVersion"] == 1 && data["sessions"].is_object() => data,
            _ => { self.status = Notice::Key("run.pendingInvalid"); return; }
        };
        for session in &self.sessions {
            let Some(entry) = data["sessions"].get(&session.id) else { continue; };
            for (target, saved) in [(self.draft_images.entry(session.id.clone()).or_default(), paths(&entry["images"])),
                (self.draft_files.entry(session.id.clone()).or_default(), paths(&entry["files"]))] {
                for path in saved { if !target.contains(&path) { target.push(path); } }
            }
            let saved = restore_run(entry);
            for item in &saved.queue { self.next_queue_id = self.next_queue_id.max(item.id.saturating_add(1)); }
            if !saved.queue.is_empty() {
                let run = self.runs.entry(session.id.clone()).or_insert_with(SessionRun::new);
                merge_restored_queue(run, saved, &mut self.next_queue_id);
            }
        }
        self.runtime_loaded = true; self.runtime_saved = text;
    }

    pub(super) fn restore_active_attachments(&mut self) {
        if let Some(id) = &self.active_id {
            for (target, saved) in [(&mut self.pending_images, self.draft_images.remove(id).unwrap_or_default()),
                (&mut self.pending_files, self.draft_files.remove(id).unwrap_or_default())] {
                for path in saved { if !target.contains(&path) { target.push(path); } }
            }
        }
    }
}

static EMPTY_PATHS: Vec<PathBuf> = Vec::new();

fn merge_restored_queue(run: &mut SessionRun, mut saved: SessionRun, next_id: &mut u64) {
    // Startup may finish after the user has already opened or queued in this chat.
    // Retain both sets; IDs from the previous process can collide with new IDs.
    for mut item in saved.queue.drain(..).rev() {
        let uncertain = saved.uncertain_steer.contains(&item.id);
        let rejected = saved.rejected_403.contains(&item.id);
        if run.queue.iter().any(|existing| existing.id == item.id) || run.steer_pending.as_ref().is_some_and(|existing| existing.id == item.id)
            || run.pending_turn.as_ref().is_some_and(|existing| existing.item.id == item.id) {
            item.id = *next_id; *next_id = next_id.saturating_add(1);
        }
        if uncertain { run.uncertain_steer.insert(item.id); }
        if rejected { run.rejected_403.insert(item.id); }
        run.queue.push_front(item);
    }
    run.queue_paused = true;
}

fn restore_run(entry: &Value) -> SessionRun {
    let mut run = SessionRun::new();
    run.queue = entry["queue"].as_array().into_iter().flatten().filter_map(queued).collect();
    run.uncertain_steer = entry["uncertainSteers"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
    run.rejected_403 = entry["rejected403"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
    if let Some(id) = entry["uncertainSteer"].as_u64() { run.uncertain_steer.insert(id); }
    for pending in [queued(&entry["steerPending"]), queued(&entry["pendingTurn"])].into_iter().flatten() {
        run.queue.retain(|item| item.id != pending.id);
        run.rejected_403.remove(&pending.id);
        run.uncertain_steer.insert(pending.id); run.queue.push_front(pending);
    }
    run.queue_paused = true;
    run.status = Notice::Key("run.queueRestored"); run
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queued_messages_restore_paused_and_keep_uncertain_interjection() {
        let item = QueuedTurn { id: 42, text: "draft".into(), images: vec!["C:\\image one.png".into()], files: vec!["C:\\project\\doc.md".into()] };
        let mut run = restore_run(&json!({"queue": [queue_value(&item)], "steerPending": queue_value(&QueuedTurn { id: 43, ..item.clone() }),
            "pendingTurn": queue_value(&QueuedTurn { id: 44, ..item.clone() })}));
        assert_eq!(run.queue.len(), 3); assert!(run.uncertain_steer.contains(&43) && run.uncertain_steer.contains(&44));
        assert_eq!(run.queue[2].images, item.images); assert_eq!(run.queue[2].files, item.files);
        assert!(run.take_next_queued().is_none());
        run.queue_paused = false; assert!(run.take_next_queued().is_none());
        run.uncertain_steer.clear(); assert_eq!(run.take_next_queued().unwrap().id, 44);
        let mut active = SessionRun::new(); active.queue.push_back(item.clone()); active.uncertain_steer.insert(item.id);
        let rejected = QueuedTurn { id: 41, ..item.clone() };
        active.queue.push_back(rejected.clone());
        let saved = restore_run(&json!({"steerPending": queue_value(&item), "queue":[queue_value(&rejected)],
            "rejected403":[41]}));
        let mut next = 44;
        merge_restored_queue(&mut active, saved, &mut next);
        assert_eq!(active.queue.iter().map(|item| item.id).collect::<Vec<_>>(), vec![45, 44, 42, 41]);
        assert_eq!(active.rejected_403.iter().copied().collect::<Vec<_>>(), vec![44]);
        assert_eq!(active.uncertain_steer.iter().copied().collect::<Vec<_>>(), vec![42, 45]); assert!(active.queue_paused);
    }
}
