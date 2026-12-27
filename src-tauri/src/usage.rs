//! Local daily totals use core counters. Rankings are estimates from open connections.
use crate::{AppState, api, control_of, kernel};
use chrono::{Days, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    time::{Duration, Instant},
};
use tauri::{Manager, State};

#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Debug)]
struct Bytes {
    up: u64,
    down: u64,
}

impl Bytes {
    fn diff(self, prev: Self) -> Self {
        Self {
            up: self.up.saturating_sub(prev.up),
            down: self.down.saturating_sub(prev.down),
        }
    }
    fn add(&mut self, amount: Self) {
        self.up = self.up.saturating_add(amount.up);
        self.down = self.down.saturating_add(amount.down);
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Day {
    total: Bytes,
    ranks: [BTreeMap<String, Bytes>; 3],
}

#[derive(Default, Serialize, Deserialize)]
struct History {
    details: bool,
    days: BTreeMap<NaiveDate, Day>,
}

#[derive(Default)]
pub struct Meter {
    history: History,
    previous: Bytes,
    connections: HashMap<String, Bytes>,
    generation: u64,
    active: bool,
    baseline: bool,
    skip_details: bool,
    dirty: bool,
    failed: bool,
}

fn path() -> PathBuf {
    kernel::data_dir().join("usage-v1.json")
}

impl Meter {
    pub fn load() -> Self {
        let mut meter = Self::default();
        if path().exists() {
            match std::fs::read(path())
                .ok()
                .and_then(|buf| serde_json::from_slice(&buf).ok())
            {
                Some(history) => meter.history = history,
                None => meter.failed = true,
            }
        }
        meter.prune(Local::now().date_naive());
        meter
    }

    fn prune(&mut self, date: NaiveDate) {
        let before = self.history.days.len();
        self.history
            .days
            .retain(|day, _| *day >= date - Days::new(89));
        self.dirty |= before != self.history.days.len();
    }

    fn flush(&mut self) {
        if !self.dirty || self.failed {
            return;
        }
        let dest = path();
        let temp = dest.with_extension("tmp");
        let result = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(kernel::data_dir())?;
            std::fs::write(&temp, serde_json::to_vec(&self.history)?)?;
            std::fs::rename(&temp, &dest)
        })();
        if result.is_ok() {
            self.dirty = false;
        } else {
            self.failed = true;
            let _ = std::fs::remove_file(temp);
        }
    }

    pub fn start(&mut self) {
        self.generation += 1;
        self.previous = Bytes::default();
        self.active = true;
        self.baseline = false;
        self.skip_details = false;
        self.connections.clear();
    }

    pub fn stop(&mut self) {
        self.generation += 1;
        self.active = false;
        self.connections.clear();
        self.flush();
    }

    fn options(&mut self, details: bool, clear: bool) {
        self.generation += 1;
        self.history.details = details;
        self.connections.clear();
        self.skip_details = true;
        if clear {
            self.history.days.clear();
            self.baseline = true;
            self.failed = false;
        } else if !details {
            for day in self.history.days.values_mut() {
                day.ranks = Default::default();
            }
        }
        self.dirty = true;
    }

    fn sample(&mut self, generation: u64, date: NaiveDate, data: &Value) {
        if !self.active || self.generation != generation {
            return;
        }
        let (Some(up), Some(down)) = (data["uploadTotal"].as_u64(), data["downloadTotal"].as_u64())
        else {
            return;
        };
        let totals = Bytes { up, down };
        let delta = totals.diff(self.previous);
        self.previous = totals;
        self.prune(date);
        if !self.baseline && delta != Bytes::default() {
            self.history.days.entry(date).or_default().total.add(delta);
            self.dirty = true;
        }
        self.baseline = false;
        if !self.history.details {
            return;
        }
        let mut current = HashMap::new();
        for row in data["connections"].as_array().into_iter().flatten() {
            let Some(id) = row["id"].as_str() else {
                continue;
            };
            let count = Bytes {
                up: row["upload"].as_u64().unwrap_or_default(),
                down: row["download"].as_u64().unwrap_or_default(),
            };
            current.insert(id.to_owned(), count);
            let change = count.diff(self.connections.get(id).copied().unwrap_or_default());
            if self.skip_details || change == Bytes::default() {
                continue;
            }
            let m = &row["metadata"];
            let process = m["process"]
                .as_str()
                .and_then(|p| p.rsplit(['/', '\\']).next());
            let labels = [process, m["host"].as_str(), row["chains"][0].as_str()];
            let day = self.history.days.entry(date).or_default();
            for (rank, label) in day.ranks.iter_mut().zip(labels) {
                let name: String = label
                    .filter(|s| !s.is_empty() && !s.contains(['/', '@', '?', '#']))
                    .unwrap_or("未知")
                    .chars()
                    .take(128)
                    .collect();
                let key = if rank.len() >= 200 && !rank.contains_key(&name) {
                    "其他".into()
                } else {
                    name
                };
                rank.entry(key).or_default().add(change);
            }
            self.dirty = true;
        }
        self.connections = current;
        self.skip_details = false;
    }
}

pub async fn run(app: tauri::AppHandle) {
    let mut last = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let state = app.state::<AppState>();
        let session = state.meter.generation();
        let generation = {
            let meter = state.usage.lock().unwrap();
            if !meter.active {
                continue;
            }
            meter.generation
        };
        let Ok(control) = control_of(&state) else {
            continue;
        };
        let Ok(data) = api::get(&control, "/connections").await else {
            continue;
        };
        if let (Some(up),Some(down)) = (data["uploadTotal"].as_u64(), data["downloadTotal"].as_u64()) {
            state.meter.totals(session,up,down);
        }
        let mut meter = state.usage.lock().unwrap();
        meter.sample(generation, Local::now().date_naive(), &data);
        if last.elapsed().as_secs() >= 30 {
            meter.flush();
            last = Instant::now();
        }
    }
}

#[tauri::command]
pub fn usage_history(state: State<'_, AppState>, days: u64) -> Value {
    let today = Local::now().date_naive();
    let mut meter = state.usage.lock().unwrap();
    meter.prune(today);
    let mut ranks: [BTreeMap<String, Bytes>; 3] = Default::default();
    let mut daily = Vec::new();
    for offset in (0..days.clamp(1, 90)).rev() {
        let date = today - Days::new(offset);
        let day = meter.history.days.get(&date);
        daily.push(
            json!({"date":date.to_string(), "bytes":day.map(|d| d.total).unwrap_or_default()}),
        );
        if let Some(day) = day {
            for (out, rank) in ranks.iter_mut().zip(&day.ranks) {
                for (key, value) in rank {
                    out.entry(key.clone()).or_default().add(*value);
                }
            }
        }
    }
    json!({"daily":daily,"ranks":ranks,"details":meter.history.details,"failed":meter.failed})
}

#[tauri::command]
pub fn usage_options(state: State<'_, AppState>, details: bool, clear: bool) -> Result<(), String> {
    let mut meter = state.usage.lock().unwrap();
    meter.options(details, clear);
    meter.flush();
    if meter.failed {
        return Err("本地统计文件无法更新，变更尚未保存".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot(n: u64) -> Value {
        json!({"uploadTotal":n,"downloadTotal":2*n,"connections":[{"id":"A","upload":n,"download":2*n,"metadata":{"process":"C:\\example.exe","host":"test.invalid"},"chains":["choice"]}]})
    }
    #[test]
    fn repeated_and_stale_samples_do_not_count_twice() {
        let mut m = Meter::default();
        m.start();
        let day = Local::now().date_naive();
        m.sample(1, day, &snapshot(3));
        m.sample(1, day, &snapshot(3));
        m.sample(1, day + Days::new(1), &snapshot(5));
        assert_eq!(m.history.days[&day].total.up, 3);
        assert_eq!(m.history.days[&(day + Days::new(1))].total.down, 4);
        m.start();
        m.sample(1, day, &snapshot(500));
        m.sample(2, day, &snapshot(1));
        assert_eq!(m.history.days[&day].total.up, 4);
        m.prune(day + Days::new(90));
        assert_eq!(m.history.days.len(), 1);
    }
    #[test]
    fn details_opt_in_and_clear_do_not_backfill() {
        let mut m = Meter::default();
        m.start();
        let day = Local::now().date_naive();
        m.sample(1, day, &snapshot(10));
        assert!(m.history.days[&day].ranks[0].is_empty());
        m.options(true, false);
        m.sample(2, day, &snapshot(15));
        m.sample(2, day, &snapshot(18));
        assert_eq!(m.history.days[&day].ranks[0]["example.exe"].up, 3);
        let json = serde_json::to_string(&m.history).unwrap();
        assert!(serde_json::from_str::<History>(&json).is_ok());
        m.options(false, false);
        assert!(
            !serde_json::to_string(&m.history)
                .unwrap()
                .contains("test.invalid")
        );
        m.options(false, true);
        m.sample(4, day, &snapshot(20));
        assert!(m.history.days.is_empty());
        m.sample(4, day, &snapshot(22));
        assert_eq!(m.history.days[&day].total.up, 2);
    }
}
