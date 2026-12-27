//! Session-scoped speed samples. Page switches and hidden windows do not interrupt collection.
use crate::kernel::Control;
use futures_util::StreamExt;
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

#[derive(Clone, Debug, Serialize)]
pub struct Point {
    at: i64,
    upload: u64,
    download: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Traffic {
    pub upload: u64,
    pub download: u64,
    pub upload_total: u64,
    pub download_total: u64,
    pub connected: bool,
    pub samples: VecDeque<Point>,
}

#[derive(Default)]
struct Session {
    generation: u64,
    data: Traffic,
}

#[derive(Clone, Default)]
pub struct TrafficMeter(Arc<Mutex<Session>>);

impl TrafficMeter {
    pub fn read(&self) -> Traffic {
        self.0.lock().unwrap().data.clone()
    }
    pub fn generation(&self) -> u64 {
        self.0.lock().unwrap().generation
    }
    pub fn reset(&self) -> u64 {
        let mut session = self.0.lock().unwrap();
        session.generation = session.generation.wrapping_add(1);
        session.data = Traffic::default();
        session.generation
    }
    pub fn totals(&self, generation: u64, up: u64, down: u64) {
        let mut session = self.0.lock().unwrap();
        if session.generation != generation {
            return;
        }
        session.data.upload_total = up;
        session.data.download_total = down;
    }
    fn disconnected(&self, generation: u64) {
        let mut session = self.0.lock().unwrap();
        if session.generation != generation {
            return;
        }
        session.data.connected = false;
        session.data.upload = 0;
        session.data.download = 0;
    }
    fn push(&self, generation: u64, at: i64, upload: u64, download: u64) {
        let mut session = self.0.lock().unwrap();
        if session.generation != generation {
            return;
        }
        let data = &mut session.data;
        if data.samples.back().is_some_and(|point| point.at > at) {
            data.samples.clear();
        }
        while data.samples.len() >= 300
            || data
                .samples
                .front()
                .is_some_and(|point| point.at < at - 300_000)
        {
            data.samples.pop_front();
        }
        data.connected = true;
        data.upload = upload;
        data.download = download;
        data.samples.push_back(Point {
            at,
            upload,
            download,
        });
    }
}

async fn stream(control: &Control, meter: &TrafficMeter, generation: u64) {
    let url = format!("{}/traffic", control.base.replacen("http://", "ws://", 1));
    let Ok(mut request) = url.into_client_request() else {
        return;
    };
    if !control.secret.is_empty() {
        let Ok(value) = format!("Bearer {}", control.secret).parse() else {
            return;
        };
        request.headers_mut().insert("authorization", value);
    }
    let Ok(Ok((mut socket, _))) = tokio::time::timeout(
        Duration::from_secs(5),
        tokio_tungstenite::connect_async(request),
    )
    .await
    else {
        return;
    };
    while meter.generation() == generation {
        let Ok(Some(Ok(frame))) = tokio::time::timeout(Duration::from_secs(8), socket.next()).await
        else {
            break;
        };
        let Ok(text) = frame.to_text() else { continue };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
            continue;
        };
        let (Some(up), Some(down)) = (value["up"].as_u64(), value["down"].as_u64()) else {
            continue;
        };
        meter.push(generation, chrono::Utc::now().timestamp_millis(), up, down);
    }
}

pub async fn follow(control: Control, meter: TrafficMeter, generation: u64) {
    while meter.generation() == generation {
        stream(&control, &meter, generation).await;
        meter.disconnected(generation);
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_frames_cannot_overwrite_new_session() {
        let meter = TrafficMeter::default();
        let old = meter.reset();
        meter.push(old, 1, 500, 400);
        let new = meter.reset();
        meter.push(new, 2, 4, 5);
        meter.totals(new, 20, 30);
        meter.push(old, 3, 100, 200);
        meter.totals(old, 2000, 3000);
        meter.disconnected(old);
        let reading = meter.read();
        assert!(reading.connected);
        assert_eq!(
            (
                reading.samples.len(),
                reading.upload,
                reading.download_total
            ),
            (1, 4, 30)
        );
        meter.disconnected(new);
        assert_eq!(meter.read().upload, 0);
        assert_eq!(meter.read().download_total, 30);
    }
    #[test]
    fn history_rolls_over_and_respects_time_changes() {
        let meter = TrafficMeter::default();
        for n in 0..400 {
            meter.push(0, n * 1000, 0, 0);
        }
        assert_eq!(meter.read().samples.len(), 300);
        meter.push(0, 800_000, 0, 0);
        assert_eq!(meter.read().samples.len(), 1);
        meter.push(0, 0, 3, 0);
        assert_eq!(meter.read().samples.len(), 1);
    }
}
