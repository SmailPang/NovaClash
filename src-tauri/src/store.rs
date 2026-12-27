//! Where subscriptions live on disk: their metadata in one file, each profile
//! body beside it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::kernel::data_dir;
use crate::subscription::Subscription;

#[derive(Default, Serialize, Deserialize)]
struct Index {
    active: Option<String>,
    #[serde(default)]
    selected: std::collections::BTreeMap<String, std::collections::BTreeMap<String,String>>,
    #[serde(default)]
    items: Vec<Subscription>,
}

pub struct Store {
    root: PathBuf,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            root: data_dir().join("subscriptions"),
        }
    }
}

impl Store {

    fn index_path(&self) -> PathBuf {
        self.root.join("index.json")
    }

    fn body_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.yaml"))
    }

    fn read_index(&self) -> Index {
        std::fs::read_to_string(self.index_path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn write_index(&self, index: &Index) -> Result<(), String> {
        std::fs::create_dir_all(&self.root).map_err(|error| error.to_string())?;
        let text = serde_json::to_string_pretty(index).map_err(|error| error.to_string())?;
        let temp = self.root.join(format!("{}.tmp",uuid::Uuid::new_v4()));
        let result = std::fs::write(&temp, text).and_then(|_|std::fs::rename(&temp,self.index_path()));
        if result.is_err() && temp.parent()==Some(self.root.as_path()) { let _ = std::fs::remove_file(temp); }
        result.map_err(|error|error.to_string())
    }

    pub fn list(&self) -> (Vec<Subscription>, Option<String>) {
        let index = self.read_index();
        (index.items, index.active)
    }

    fn checked_index(&self) -> Result<Index, String> {
        match std::fs::read(self.index_path()) {
            Ok(data) => serde_json::from_slice(&data).map_err(|_| "配置索引损坏，已取消操作".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Index::default()),
            Err(_) => Err("无法读取配置索引".into()),
        }
    }

    pub fn backup_items(&self) -> Result<Vec<(Subscription,String)>,String> {
        let mut size = 0;
        let mut result = Vec::new();
        for item in self.checked_index()?.items {
            uuid::Uuid::parse_str(&item.id).map_err(|_| "配置编号无效")?;
            let body = self.body(&item.id).ok_or("配置文件缺失")?;
            size += body.len();
            if size > 16 * 1024 * 1024 || body.len() > 4 * 1024 * 1024 || result.len() >= 100 {
                return Err("备份限制：100 项、每项 4 MiB、总计 16 MiB".into());
            }
            result.push((item,body));
        }
        Ok(result)
    }

    // Each restored profile gets a fresh local UUID. Publish the new index only after every write.
    pub fn merge_backup(&self, items: Vec<(Subscription,String)>) -> Result<usize,String> {
        use std::io::Write;
        let mut index = self.checked_index()?;
        let mut created = Vec::new();
        let result = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(&self.root)?;
            for (mut item,body) in items {
                if index.items.iter().any(|old| (!item.url.is_empty() && old.url == item.url) ||
                    (item.url.is_empty() && old.name == item.name && old.url.is_empty() && self.body(&old.id).as_ref() == Some(&body))) { continue; }
                item.id = uuid::Uuid::new_v4().to_string();
                item.refresh_hours = 0;
                let path = self.body_path(&item.id);
                let mut file = std::fs::File::create_new(&path)?;
                created.push(path);
                file.write_all(body.as_bytes())?;
                index.items.push(item);
            }
            if created.is_empty() { return Ok(()); }
            let temp = self.root.join(format!("{}.tmp",uuid::Uuid::new_v4()));
            let mut file = std::fs::File::create_new(&temp)?;
            created.push(temp.clone());
            file.write_all(&serde_json::to_vec_pretty(&index)?)?;
            drop(file);
            std::fs::rename(temp,self.index_path())?;
            created.pop();
            Ok(())
        })();
        if result.is_err() {
            for file in created { if file.parent() == Some(self.root.as_path()) { let _ = std::fs::remove_file(file); } }
            return Err("无法写入恢复的配置，原索引未变更".into());
        }
        Ok(created.len())
    }

    pub fn selections(&self, id:&str) -> std::collections::BTreeMap<String,String> {
        self.read_index().selected.remove(id).unwrap_or_default()
    }

    pub fn remember(&self,id:&str,group:String,name:String) -> Result<(),String> {
        let mut index = self.checked_index()?;
        if !index.items.iter().any(|item|item.id==id) { return Err("运行中的配置已移除".into()); }
        index.selected.entry(id.into()).or_default().insert(group,name);
        self.write_index(&index)
    }

    pub fn set_overrides(&self, id: &str, rules: Vec<String>) -> Result<(), String> {
        let mut index = self.checked_index()?;
        let item = index.items.iter_mut().find(|item|item.id==id).ok_or("配置不存在")?;
        item.overrides = rules;
        self.write_index(&index)
    }

    pub fn set_refresh(&self, id: &str, hours: u16) -> Result<(), String> {
        if !matches!(hours, 0 | 1 | 6 | 12 | 24 | 72 | 168) { return Err("不支持的更新间隔".into()); }
        let mut index = self.read_index();
        let item = index.items.iter_mut().find(|s| s.id == id).ok_or("订阅不存在")?;
        if item.url.is_empty() { return Err("本地配置无需在线更新".into()); }
        item.refresh_hours = hours;
        self.write_index(&index)
    }

    pub fn unchanged(&self, before: &Subscription, body: &Option<String>) -> bool {
        self.read_index().items.contains(before) && self.body(&before.id) == *body
    }

    pub fn body(&self, id: &str) -> Option<String> {
        std::fs::read_to_string(self.body_path(id)).ok()
    }

    /// Writes the body first: an index entry without a body would break start.
    pub fn put(&self, item: Subscription, body: &str) -> Result<(), String> {
        std::fs::create_dir_all(&self.root).map_err(|error| error.to_string())?;
        std::fs::write(self.body_path(&item.id), body).map_err(|error| error.to_string())?;
        let mut index = self.read_index();
        match index.items.iter_mut().find(|existing| existing.id == item.id) {
            Some(existing) => *existing = item,
            None => index.items.push(item),
        }
        self.write_index(&index)
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let mut index = self.read_index();
        index.selected.remove(id);
        index.items.retain(|item| item.id != id);
        if index.active.as_deref() == Some(id) {
            index.active = None;
        }
        let _ = std::fs::remove_file(self.body_path(id));
        self.write_index(&index)
    }

    pub fn set_active(&self, id: Option<&str>) -> Result<(), String> {
        let mut index = self.read_index();
        index.active = id.map(str::to_string);
        self.write_index(&index)
    }

    pub fn active(&self) -> Option<(Subscription, String)> {
        let index = self.read_index();
        let id = index.active?;
        let item = index.items.into_iter().find(|item| item.id == id)?;
        let body = self.body(&item.id)?;
        Some((item, body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_choices_belong_to_the_loaded_profile() {
        let token = uuid::Uuid::new_v4().to_string();
        let root = std::env::temp_dir().join(format!("novaclash-test-{token}"));
        let store = Store { root: root.clone() };
        for id in ["first","second"] {
            let item: Subscription = serde_json::from_value(serde_json::json!({"id":id,"name":id,"url":"","updatedAt":1})).unwrap();
            store.put(item,"test").unwrap();
            store.remember(id,"work".into(),id.into()).unwrap();
        }
        store.set_active(Some("second")).unwrap();
        assert_eq!(store.selections("first")["work"],"first");
        assert_eq!(store.selections("second")["work"],"second");
        store.remove("first").unwrap();
        assert!(store.selections("first").is_empty());
        assert!(store.remember("first","work".into(),"A".into()).is_err());
        assert_eq!(root.parent(),Some(std::env::temp_dir().as_path()));
        assert_eq!(root.file_name().unwrap().to_str().unwrap(),format!("novaclash-test-{token}"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restore_preserves_current_and_deduplicates_remote_items() {
        let token = uuid::Uuid::new_v4().to_string();
        let root = std::env::temp_dir().join(format!("novaclash-test-{token}"));
        let store = Store { root: root.clone() };
        let mut item: Subscription = serde_json::from_str(r#"{"id":"example","name":"one","url":"https://example.invalid","updatedAt":100,"refreshHours":24}"#).unwrap();
        store.put(item.clone(), "initial").unwrap();
        store.set_active(Some("example")).unwrap();
        store.set_overrides("example",vec!["DOMAIN,example.invalid,DIRECT".into()]).unwrap();
        assert_eq!(store.active().unwrap().0.overrides.len(),1);
        assert_eq!(store.merge_backup(vec![(item.clone(),"skip".into())]).unwrap(),0);
        item.url = "https://example.invalid/another".into();
        item.overrides = vec!["DOMAIN,backup.invalid,DIRECT".into()];
        item.id = "not-a-local-file-name".into();
        assert_eq!(store.merge_backup(vec![(item,"second".into())]).unwrap(),1);
        assert_eq!(store.active().unwrap().1,"initial");
        let restored = store.list().0.pop().unwrap();
        assert!(uuid::Uuid::parse_str(&restored.id).is_ok());
        assert_eq!(restored.refresh_hours,0);
        assert_eq!(restored.overrides,["DOMAIN,backup.invalid,DIRECT"]);
        assert_eq!(store.body(&restored.id).unwrap(),"second");
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        assert_eq!(root.file_name().unwrap().to_str().unwrap(), format!("novaclash-test-{token}"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_downloads_cannot_overwrite_edits_or_resurrect_removed_profiles() {
        let token = uuid::Uuid::new_v4().to_string();
        let root = std::env::temp_dir().join(format!("novaclash-test-{token}"));
        let store = Store { root: root.clone() };
        let item: Subscription = serde_json::from_str(r#"{"id":"example","name":"example","url":"https://example.invalid","updatedAt":100}"#).unwrap();
        store.put(item.clone(), "old").unwrap();
        let before = store.body(&item.id);
        assert!(store.unchanged(&item, &before));
        assert!(store.set_refresh(&item.id, 2).is_err());
        store.set_refresh(&item.id, 24).unwrap();
        assert!(!store.unchanged(&item, &before));
        store.put(item.clone(), "new").unwrap();
        assert!(!store.unchanged(&item, &before));
        store.remove(&item.id).unwrap();
        assert!(!store.unchanged(&item, &None));
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        assert_eq!(root.file_name().unwrap().to_str().unwrap(), format!("novaclash-test-{token}"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
