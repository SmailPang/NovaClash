use crate::{AppState, Subscription, now, refresh_one};
use std::{collections::HashMap, time::Duration};
use tauri::{Manager, State};

#[tauri::command]
pub fn set_refresh(state: State<'_, AppState>, id: String, hours: u16) -> Result<(), String> {
    let _guard = state.profile_lock.lock().unwrap();
    state.store.set_refresh(&id, hours)
}

pub fn due(item: &Subscription, time: i64) -> bool {
    !item.url.is_empty() && item.refresh_hours > 0
        && time.saturating_sub(item.updated_at) >= i64::from(item.refresh_hours) * 3600
}

pub async fn run(app: tauri::AppHandle) {
    let mut retry = HashMap::<String, i64>::new();
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let state = app.state::<AppState>();
        let time = now();
        retry.retain(|_, until| *until > time);
        for item in state.store.list().0 {
            if !due(&item, time) || retry.contains_key(&item.id) { continue; }
            if refresh_one(&state, &item.id, true).await.is_err() {
                retry.insert(item.id, now() + 900);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_profiles_are_opt_in_and_local_files_never_refresh() {
        let mut item: Subscription = serde_json::from_str(r#"{"id":"example","name":"example","url":"https://example.invalid","updatedAt":100}"#).unwrap();
        assert!(!due(&item, 100000));
        item.refresh_hours = 6;
        assert!(!due(&item, 21699));
        assert!(due(&item, 21700));
        item.url.clear();
        assert!(!due(&item, 21700));
    }
}
