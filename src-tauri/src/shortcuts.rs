use crate::{AppState, desktop, kernel, start_kernel, stop_kernel};
use std::{collections::BTreeMap, sync::Mutex};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

type Bindings = BTreeMap<String, String>;
static ACTIVE: Mutex<Bindings> = Mutex::new(BTreeMap::new());
static FAILED: Mutex<Bindings> = Mutex::new(BTreeMap::new());

fn valid(action: &str, combo: &str) -> bool {
    matches!(
        action,
        "window"
            | "kernel"
            | "mode"
            | "ruleMode"
            | "globalMode"
            | "directMode"
            | "proxy"
            | "tun"
            | "delayTest"
            | "updateProfiles"
            | "copyEnv"
            | "exit"
    ) && (combo.is_empty()
        || [
            "Ctrl+Alt+",
            "Ctrl+Shift+",
            "Alt+Shift+",
            "Cmd+Shift+",
            "Cmd+Alt+",
            "Cmd+Ctrl+",
        ]
            .iter()
            .any(|prefix| {
                combo
                    .strip_prefix(prefix)
                    .is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_uppercase())
            }))
}

pub fn dispatch(app: &AppHandle, action: &str) {
    if !valid(action, "") {
        return;
    }
    if action == "exit" {
        app.exit(0);
        return;
    }
    if matches!(
        action,
        "tun" | "delayTest" | "updateProfiles" | "copyEnv" | "proxy"
    ) {
        desktop::show(app);
    }
    let _ = app.emit_to("main", "desktop-action", action);
}

fn register(app: &AppHandle, action: &str, combo: &str) -> Result<(), String> {
    let action = action.to_owned();
    app.global_shortcut()
        .on_shortcut(combo, move |app, _, event| {
            if event.state != ShortcutState::Pressed {
                return;
            }
            if action == "window" {
                if let Some(main) = app.get_webview_window("main") {
                    if main.is_visible().unwrap_or(false) && !main.is_minimized().unwrap_or(false) {
                        let _ = main.hide();
                    } else {
                        desktop::show(app);
                    }
                }
            } else if action == "kernel" {
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let state = handle.state::<AppState>();
                    let running = state.online.load(std::sync::atomic::Ordering::Acquire);
                    if running {
                        let _ = stop_kernel(state).await;
                    } else if start_kernel(state, None).await.is_err() {
                        desktop::show(&handle);
                    }
                });
            } else {
                dispatch(app, &action);
            }
        })
        .map_err(|_| "快捷键被占用或不受系统支持".to_owned())
}

pub fn restore(app: &AppHandle) {
    let path = kernel::data_dir().join("shortcuts.json");
    let Some(saved) = std::fs::read(path)
        .ok()
        .and_then(|data| serde_json::from_slice::<Bindings>(&data).ok())
    else {
        return;
    };
    for (action, combo) in saved {
        if !valid(&action, &combo) || combo.is_empty() {
            continue;
        }
        if register(app, &action, &combo).is_ok() {
            ACTIVE.lock().unwrap().insert(action, combo);
        } else {
            FAILED.lock().unwrap().insert(action, combo);
        }
    }
}

#[tauri::command]
pub fn get_shortcuts() -> serde_json::Value {
    let active = ACTIVE.lock().unwrap().clone();
    serde_json::json!({"active":active,"failed":FAILED.lock().unwrap().clone()})
}

#[tauri::command]
pub fn set_shortcut(app: AppHandle, action: String, combo: String) -> Result<(), String> {
    if !valid(&action, &combo) {
        return Err("不支持的快捷键".into());
    }
    let mut active = ACTIVE.lock().unwrap();
    let mut failed = FAILED.lock().unwrap();
    let old = active.get(&action).cloned();
    if old.as_ref() == Some(&combo) {
        return Ok(());
    }
    if !combo.is_empty() {
        if active.values().any(|value| *value == combo) {
            return Err("快捷键已用于其他操作".into());
        }
        register(&app, &action, &combo)?;
    }
    let mut saved = failed.clone();
    saved.extend(active.clone());
    saved.remove(&action);
    if !combo.is_empty() {
        saved.insert(action.clone(), combo.clone());
    }
    let dir = kernel::data_dir();
    let result = std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(dir.join("shortcuts.tmp"), serde_json::to_vec(&saved)?))
        .and_then(|_| std::fs::rename(dir.join("shortcuts.tmp"), dir.join("shortcuts.json")));
    if result.is_err() {
        if !combo.is_empty() {
            let _ = app.global_shortcut().unregister(combo.as_str());
        }
        return Err("无法保存快捷键".into());
    }
    if let Some(old) = old {
        let _ = app.global_shortcut().unregister(old.as_str());
    }
    active.remove(&action);
    failed.remove(&action);
    if !combo.is_empty() {
        active.insert(action, combo);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_keys_to_explicit_combinations() {
        for action in [
            "mode",
            "globalMode",
            "ruleMode",
            "directMode",
            "proxy",
            "tun",
            "delayTest",
            "updateProfiles",
            "copyEnv",
            "exit",
        ] {
            assert!(valid(action, "Ctrl+Shift+W"));
            assert!(!valid(action, "Alt+W"));
        }
        assert!(valid("window", "Ctrl+Alt+N"));
        assert!(valid("kernel", ""));
        assert!(!valid("window", "A"));
        assert!(!valid("window", "Ctrl+Alt+Delete"));
        assert!(!valid("unknown", "Ctrl+Shift+X"));
    }
}
