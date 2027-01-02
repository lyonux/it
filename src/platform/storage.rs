use crate::core::{
    config::AppConfig,
    records::{RECORD_SCHEMA_VERSION, RecordLoad, SpeedRecord, stored_schema_version},
};

const CONFIG_KEY: &str = "config";
const RECORD_PREFIX: &str = "record:";

fn record_key(id: &str) -> String {
    format!("{RECORD_PREFIX}{id}")
}

pub async fn load_config() -> Result<Option<(AppConfig, Vec<String>)>, String> {
    let raw = platform::get(CONFIG_KEY).await?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    Ok(Some(parse_config(&raw)))
}

fn parse_config(raw: &str) -> (AppConfig, Vec<String>) {
    if let Ok(config) = serde_json::from_str::<AppConfig>(raw) {
        return config.sanitized();
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        return (
            AppConfig::default(),
            vec!["当前配置无法解析，已恢复默认值".to_owned()],
        );
    };
    let Some(source) = value.as_object() else {
        return (
            AppConfig::default(),
            vec!["当前配置不是有效对象，已恢复默认值".to_owned()],
        );
    };
    let mut merged =
        serde_json::to_value(AppConfig::default()).expect("default config is serializable");
    let mut warnings = Vec::new();
    for key in [
        "schema_version",
        "selected_address_id",
        "threads",
        "keep_background",
        "total_traffic",
        "bandwidth",
    ] {
        let Some(value) = source.get(key) else {
            continue;
        };
        let mut candidate = merged.clone();
        candidate[key] = value.clone();
        if serde_json::from_value::<AppConfig>(candidate.clone()).is_ok() {
            merged = candidate;
        } else {
            warnings.push(format!("配置字段 {key} 无效，已恢复对应默认值"));
        }
    }
    let mut config = serde_json::from_value::<AppConfig>(merged).unwrap_or_default();
    if let Some(addresses) = source.get("custom_addresses") {
        if let Some(addresses) = addresses.as_array() {
            let mut readable = Vec::new();
            for address in addresses {
                match serde_json::from_value(address.clone()) {
                    Ok(address) => readable.push(address),
                    Err(_) => warnings.push("已忽略一条无法解析的自定义地址".to_owned()),
                }
            }
            config.custom_addresses = readable;
        } else {
            warnings.push("自定义地址列表无效，已恢复为空列表".to_owned());
        }
    }
    let (config, mut sanitize_warnings) = config.sanitized();
    warnings.append(&mut sanitize_warnings);
    (config, warnings)
}

#[cfg(test)]
mod config_recovery_tests {
    use super::*;

    #[test]
    fn keeps_readable_fields_and_custom_addresses() {
        let raw = serde_json::json!({
            "threads": 64,
            "keep_background": false,
            "total_traffic": {"enabled": true, "value": "bad", "unit": "GB"},
            "bandwidth": 17,
            "custom_addresses": [
                {"id": "one", "name": "节点一", "url": "https://one.example.test/file", "built_in": false},
                {"id": "bad", "name": "坏地址", "url": 7, "built_in": false},
                {"id": "two", "name": "节点二", "url": "https://two.example.test/file", "built_in": false}
            ]
        })
        .to_string();
        let (config, warnings) = parse_config(&raw);
        assert_eq!(config.threads, 64);
        assert!(!config.keep_background);
        assert_eq!(config.custom_addresses.len(), 2);
        assert!(!config.total_traffic.enabled);
        assert!(!config.bandwidth.enabled);
        assert!(!warnings.is_empty());
    }

    #[test]
    fn malformed_json_falls_back_without_panicking() {
        let (config, warnings) = parse_config("{broken");
        assert_eq!(config, AppConfig::default());
        assert_eq!(warnings.len(), 1);
    }
}

pub async fn save_config(config: &AppConfig) -> Result<(), String> {
    let raw = serde_json::to_string(config).map_err(|error| format!("配置序列化失败：{error}"))?;
    platform::put(CONFIG_KEY, raw).await
}

pub async fn load_records() -> Result<RecordLoad, String> {
    let values = platform::record_values().await?;
    let mut loaded = RecordLoad::default();
    for raw in values {
        // 其他版本的记录不迁移、不兼容读取，也不提示：原样留在存储里。
        if stored_schema_version(&raw).is_some_and(|version| version != RECORD_SCHEMA_VERSION) {
            continue;
        }
        match serde_json::from_str::<SpeedRecord>(&raw) {
            Ok(record) if record.is_readable() => loaded.records.push(record),
            Ok(_) => loaded
                .warnings
                .push("已隔离一条内容不完整的记录".to_owned()),
            Err(error) => loaded
                .warnings
                .push(format!("已隔离一条无法解析的测速记录（{error}）")),
        }
    }
    loaded.sort_and_deduplicate();
    Ok(loaded)
}

pub async fn save_record(record: &SpeedRecord) -> Result<(), String> {
    if !record.is_readable() {
        return Err("测速结果不完整，不能保存".to_owned());
    }
    let raw = serde_json::to_string(record).map_err(|error| format!("记录序列化失败：{error}"))?;
    platform::put(&record_key(&record.id), raw).await
}

pub async fn delete_record(id: &str) -> Result<(), String> {
    if uuid::Uuid::parse_str(id).is_err() {
        return Err("记录标识不合法".to_owned());
    }
    platform::remove(&record_key(id)).await
}

/// 一次事务里删掉全部测速记录；配置与其他条目不动。
pub async fn delete_all_records() -> Result<(), String> {
    platform::remove_records().await
}

#[cfg(not(target_arch = "wasm32"))]
mod platform {
    use std::{path::PathBuf, sync::Mutex};

    use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};

    use super::*;

    const TABLE: TableDefinition<&str, &str> = TableDefinition::new("entries");
    static REDB_IO_LOCK: Mutex<()> = Mutex::new(());

    fn serialized<T>(operation: impl FnOnce() -> T) -> T {
        let _guard = REDB_IO_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        operation()
    }

    struct NativeStore {
        path: PathBuf,
    }

    impl NativeStore {
        fn open(&self) -> Result<Database, String> {
            if let Some(parent) = self.path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("无法创建应用数据目录：{error}"))?;
            }
            Database::create(&self.path).map_err(|error| format!("无法打开本地数据库：{error}"))
        }

        /// Reads the table of a store nothing was written to yet as empty:
        /// redb only makes it with the first write.
        fn read_table(
            &self,
            transaction: &redb::ReadTransaction,
        ) -> Result<Option<redb::ReadOnlyTable<&'static str, &'static str>>, String> {
            match transaction.open_table(TABLE) {
                Ok(table) => Ok(Some(table)),
                Err(redb::TableError::TableDoesNotExist(_)) => Ok(None),
                Err(error) => Err(format!("无法打开本地数据表：{error}")),
            }
        }

        fn get(&self, key: &str) -> Result<Option<String>, String> {
            let database = self.open()?;
            let transaction = database
                .begin_read()
                .map_err(|error| format!("无法读取本地配置：{error}"))?;
            let Some(table) = self.read_table(&transaction)? else {
                return Ok(None);
            };
            table
                .get(key)
                .map(|value| value.map(|value| value.value().to_owned()))
                .map_err(|error| format!("读取本地数据失败：{error}"))
        }

        fn put(&self, key: &str, value: String) -> Result<(), String> {
            let database = self.open()?;
            let transaction = database
                .begin_write()
                .map_err(|error| format!("无法启动本地写入事务：{error}"))?;
            {
                let mut table = transaction
                    .open_table(TABLE)
                    .map_err(|error| format!("无法打开本地数据表：{error}"))?;
                table
                    .insert(key, value.as_str())
                    .map_err(|error| format!("写入本地数据失败：{error}"))?;
            }
            transaction
                .commit()
                .map_err(|error| format!("本地写入未落盘：{error}"))
        }

        fn remove(&self, key: &str) -> Result<(), String> {
            let database = self.open()?;
            let transaction = database
                .begin_write()
                .map_err(|error| format!("无法启动本地删除事务：{error}"))?;
            {
                let mut table = transaction
                    .open_table(TABLE)
                    .map_err(|error| format!("无法打开本地数据表：{error}"))?;
                table
                    .remove(key)
                    .map_err(|error| format!("删除本地数据失败：{error}"))?;
            }
            transaction
                .commit()
                .map_err(|error| format!("本地删除未落盘：{error}"))
        }

        fn remove_records(&self) -> Result<(), String> {
            let database = self.open()?;
            let transaction = database
                .begin_write()
                .map_err(|error| format!("无法启动本地删除事务：{error}"))?;
            {
                match transaction.open_table(TABLE) {
                    Ok(mut table) => table
                        .retain(|key: &str, _: &str| !key.starts_with(RECORD_PREFIX))
                        .map_err(|error| format!("删除本地记录失败：{error}"))?,
                    // 还没有写过任何东西的库没有表，也就没有记录可删。
                    Err(redb::TableError::TableDoesNotExist(_)) => {}
                    Err(error) => return Err(format!("无法打开本地数据表：{error}")),
                }
            }
            transaction
                .commit()
                .map_err(|error| format!("本地删除未落盘：{error}"))
        }

        fn record_values(&self) -> Result<Vec<String>, String> {
            let database = self.open()?;
            let transaction = database
                .begin_read()
                .map_err(|error| format!("无法读取测速记录：{error}"))?;
            let Some(table) = self.read_table(&transaction)? else {
                return Ok(Vec::new());
            };
            let mut values = Vec::new();
            let rows = table
                .iter()
                .map_err(|error| format!("遍历测速记录失败：{error}"))?;
            for row in rows {
                let (key, value) = row.map_err(|error| format!("读取测速记录失败：{error}"))?;
                if key.value().starts_with(RECORD_PREFIX) {
                    values.push(value.value().to_owned());
                }
            }
            Ok(values)
        }
    }

    fn store() -> Result<NativeStore, String> {
        let directory =
            nsh_core::data_dir().ok_or_else(|| "当前环境没有可用的应用私有存储目录".to_owned())?;
        Ok(NativeStore {
            path: directory.join("it.redb"),
        })
    }

    pub async fn get(key: &str) -> Result<Option<String>, String> {
        let store = store()?;
        let key = key.to_owned();
        nsh_core::element::blocking(move || serialized(|| store.get(&key)))
            .await
            .map_err(|error| format!("本地读取任务失败：{error}"))?
    }

    pub async fn put(key: &str, value: String) -> Result<(), String> {
        let store = store()?;
        let key = key.to_owned();
        nsh_core::element::blocking(move || serialized(|| store.put(&key, value)))
            .await
            .map_err(|error| format!("本地写入任务失败：{error}"))?
    }

    pub async fn remove(key: &str) -> Result<(), String> {
        let store = store()?;
        let key = key.to_owned();
        nsh_core::element::blocking(move || serialized(|| store.remove(&key)))
            .await
            .map_err(|error| format!("本地删除任务失败：{error}"))?
    }

    pub async fn remove_records() -> Result<(), String> {
        let store = store()?;
        nsh_core::element::blocking(move || serialized(|| store.remove_records()))
            .await
            .map_err(|error| format!("本地记录删除任务失败：{error}"))?
    }

    pub async fn record_values() -> Result<Vec<String>, String> {
        let store = store()?;
        nsh_core::element::blocking(move || serialized(|| store.record_values()))
            .await
            .map_err(|error| format!("本地记录读取任务失败：{error}"))?
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::core::{
            records::SpeedRecord, speed::SpeedSample, state::RunStatus, stats::StatsSnapshot,
        };

        fn test_store() -> (tempfile::TempDir, NativeStore) {
            let directory = tempfile::tempdir().unwrap();
            let store = NativeStore {
                path: directory.path().join("test.redb"),
            };
            (directory, store)
        }

        fn record() -> SpeedRecord {
            SpeedRecord::new(
                123,
                AppConfig::default(),
                StatsSnapshot {
                    bytes: 100,
                    active_ms: 1_000,
                    average_bits_per_second: 800,
                },
                RunStatus::Paused,
                vec![SpeedSample {
                    recorded_at_unix_ms: 123,
                    bytes_per_second: 100,
                }],
                Vec::new(),
            )
        }

        #[test]
        fn a_store_nothing_was_written_to_reads_as_empty() {
            let (_directory, store) = test_store();
            // A first launch must not report a missing table as a failure.
            assert_eq!(store.get(CONFIG_KEY).unwrap(), None);
            assert_eq!(store.record_values().unwrap(), Vec::<String>::new());
            // Nor must removing every record from it.
            store.remove_records().unwrap();
            store.put(CONFIG_KEY, "{}".to_owned()).unwrap();
            assert_eq!(store.get(CONFIG_KEY).unwrap(), Some("{}".to_owned()));
        }

        #[test]
        fn removing_every_record_keeps_the_config() {
            let (_directory, store) = test_store();
            store.put(CONFIG_KEY, "{}".to_owned()).unwrap();
            let first = record();
            store
                .put(
                    &record_key(&first.id),
                    serde_json::to_string(&first).unwrap(),
                )
                .unwrap();
            let second = SpeedRecord::new(
                456,
                AppConfig::default(),
                first.stats,
                RunStatus::Paused,
                first.speed_samples.clone(),
                Vec::new(),
            );
            store
                .put(
                    &record_key(&second.id),
                    serde_json::to_string(&second).unwrap(),
                )
                .unwrap();
            store.remove_records().unwrap();
            assert!(store.record_values().unwrap().is_empty());
            assert_eq!(store.get(CONFIG_KEY).unwrap(), Some("{}".to_owned()));
        }

        #[test]
        fn writes_are_durable_after_reopening() {
            let (_directory, store) = test_store();
            let record = record();
            store
                .put(
                    &record_key(&record.id),
                    serde_json::to_string(&record).unwrap(),
                )
                .unwrap();
            drop(store.open().unwrap());
            let values = store.record_values().unwrap();
            assert_eq!(values.len(), 1);
            assert_eq!(
                serde_json::from_str::<SpeedRecord>(&values[0]).unwrap(),
                record
            );
            store.remove(&record_key(&record.id)).unwrap();
            assert!(store.record_values().unwrap().is_empty());
        }

        #[test]
        fn one_bad_record_does_not_hide_valid_records() {
            let (_directory, store) = test_store();
            store.put("record:bad", "{broken".to_owned()).unwrap();
            store
                .put(
                    &record_key(&record().id),
                    serde_json::to_string(&record()).unwrap(),
                )
                .unwrap();
            let values = store.record_values().unwrap();
            assert_eq!(values.len(), 2);
            assert!(values.iter().any(|value| value == "{broken"));
        }

        #[test]
        fn database_file_is_created_inside_app_directory() {
            let (_directory, store) = test_store();
            store.put(CONFIG_KEY, "{}".to_owned()).unwrap();
            assert!(store.path.exists());
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod platform {
    use rexie::{KeyRange, ObjectStore, Rexie, TransactionMode};
    use wasm_bindgen::JsValue;

    use super::*;

    const STORE: &str = "entries";

    async fn database() -> Result<Rexie, String> {
        Rexie::builder("it-infra-tool")
            .version(1)
            .add_object_store(ObjectStore::new(STORE))
            .build()
            .await
            .map_err(|error| format!("无法打开浏览器站点存储：{error}"))
    }

    pub async fn get(key: &str) -> Result<Option<String>, String> {
        let database = database().await?;
        let transaction = database
            .transaction(&[STORE], TransactionMode::ReadOnly)
            .map_err(|error| format!("无法启动站点读取事务：{error}"))?;
        let store = transaction
            .store(STORE)
            .map_err(|error| format!("无法打开站点数据表：{error}"))?;
        let value = store
            .get(JsValue::from_str(key))
            .await
            .map_err(|error| format!("读取站点数据失败：{error}"))?;
        Ok(value.and_then(|value| value.as_string()))
    }

    pub async fn put(key: &str, value: String) -> Result<(), String> {
        let database = database().await?;
        let transaction = database
            .transaction(&[STORE], TransactionMode::ReadWrite)
            .map_err(|error| format!("无法启动站点写入事务：{error}"))?;
        let store = transaction
            .store(STORE)
            .map_err(|error| format!("无法打开站点数据表：{error}"))?;
        store
            .put(&JsValue::from_str(&value), Some(&JsValue::from_str(key)))
            .await
            .map_err(|error| format!("站点数据写入失败：{error}"))?;
        transaction
            .done()
            .await
            .map_err(|error| format!("站点写入未提交：{error}"))?;
        Ok(())
    }

    pub async fn remove(key: &str) -> Result<(), String> {
        let database = database().await?;
        let transaction = database
            .transaction(&[STORE], TransactionMode::ReadWrite)
            .map_err(|error| format!("无法启动站点删除事务：{error}"))?;
        let store = transaction
            .store(STORE)
            .map_err(|error| format!("无法打开站点数据表：{error}"))?;
        store
            .delete(JsValue::from_str(key))
            .await
            .map_err(|error| format!("站点数据删除失败：{error}"))?;
        transaction
            .done()
            .await
            .map_err(|error| format!("站点删除未提交：{error}"))?;
        Ok(())
    }

    /// 全部测速记录所在的键范围。
    fn record_range() -> Result<KeyRange, String> {
        KeyRange::bound(
            &JsValue::from_str(RECORD_PREFIX),
            &JsValue::from_str(&format!("{RECORD_PREFIX}\u{10FFFF}")),
            Some(false),
            Some(false),
        )
        .map_err(|error| format!("无法确定记录范围：{error}"))
    }

    pub async fn remove_records() -> Result<(), String> {
        let database = database().await?;
        let transaction = database
            .transaction(&[STORE], TransactionMode::ReadWrite)
            .map_err(|error| format!("无法启动记录删除事务：{error}"))?;
        let store = transaction
            .store(STORE)
            .map_err(|error| format!("无法打开站点数据表：{error}"))?;
        // One request on the transaction, as `record_values` makes.
        store
            .delete(JsValue::from(record_range()?))
            .await
            .map_err(|error| format!("站点记录删除失败：{error}"))?;
        transaction
            .done()
            .await
            .map_err(|error| format!("站点删除未提交：{error}"))?;
        Ok(())
    }

    pub async fn record_values() -> Result<Vec<String>, String> {
        let database = database().await?;
        let transaction = database
            .transaction(&[STORE], TransactionMode::ReadOnly)
            .map_err(|error| format!("无法启动记录读取事务：{error}"))?;
        let store = transaction
            .store(STORE)
            .map_err(|error| format!("无法打开站点数据表：{error}"))?;
        // One request for every record: a browser commits an IndexedDB
        // transaction once one of its requests is answered and the app goes
        // on awaiting, so a second request on it fails.
        let values = store
            .get_all(Some(record_range()?), None)
            .await
            .map_err(|error| format!("读取站点记录失败：{error}"))?;
        Ok(values
            .into_iter()
            .filter_map(|value| value.as_string())
            .collect())
    }
}
