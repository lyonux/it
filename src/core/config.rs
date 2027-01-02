use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

pub const CONFIG_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_THREADS: u32 = 8;
pub const MAX_THREADS: u32 = 128;
pub const CLOUDFLARE_ID: &str = "cloudflare-speed";
pub const CACHEFLY_ID: &str = "cachefly";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressEntry {
    pub id: String,
    pub name: String,
    pub url: String,
    pub built_in: bool,
}

impl AddressEntry {
    pub fn cloudflare() -> Self {
        Self {
            id: CLOUDFLARE_ID.to_owned(),
            name: "Cloudflare Speed".to_owned(),
            url: "https://speed.cloudflare.com/__down?bytes=274877906944".to_owned(),
            built_in: true,
        }
    }

    pub fn cachefly() -> Self {
        Self {
            id: CACHEFLY_ID.to_owned(),
            name: "Cachefly".to_owned(),
            url: "https://web1.cachefly.net/speedtest/downloading".to_owned(),
            built_in: true,
        }
    }

    pub fn custom(name: &str, url: &str) -> Result<Self, String> {
        let name = name.trim();
        let url = url.trim();
        validate_address(name, url)?;
        Ok(Self {
            id: Uuid::new_v4().to_string(),
            name: name.to_owned(),
            url: url.to_owned(),
            built_in: false,
        })
    }
}

pub fn validate_address(name: &str, url: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("名称不能为空".to_owned());
    }
    if url.trim().is_empty() {
        return Err("URL 不能为空".to_owned());
    }
    let parsed = Url::parse(url.trim()).map_err(|_| "URL 格式不合法".to_owned())?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("URL 必须是包含主机名的 http:// 或 https:// 地址".to_owned());
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DataUnit {
    KB,
    MB,
    GB,
}

impl DataUnit {
    pub const ALL: [Self; 3] = [Self::KB, Self::MB, Self::GB];

    pub fn label(self) -> &'static str {
        match self {
            Self::KB => "KB",
            Self::MB => "MB",
            Self::GB => "GB",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|unit| unit.label() == label)
    }

    fn multiplier(self) -> u128 {
        match self {
            Self::KB => 1024,
            Self::MB => 1024 * 1024,
            Self::GB => 1024 * 1024 * 1024,
        }
    }
}

/// 带宽单位。序列化名随展示名写作 `Kbps` 系列；旧配置与旧记录里的
/// `Kbit/s` 系列仍按别名读取。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RateUnit {
    #[serde(rename = "Kbps", alias = "Kbit/s")]
    Kbit,
    #[serde(rename = "Mbps", alias = "Mbit/s")]
    Mbit,
    #[serde(rename = "Gbps", alias = "Gbit/s")]
    Gbit,
}

impl RateUnit {
    pub const ALL: [Self; 3] = [Self::Kbit, Self::Mbit, Self::Gbit];

    pub fn label(self) -> &'static str {
        match self {
            Self::Kbit => "Kbps",
            Self::Mbit => "Mbps",
            Self::Gbit => "Gbps",
        }
    }

    fn legacy_label(self) -> &'static str {
        match self {
            Self::Kbit => "Kbit/s",
            Self::Mbit => "Mbit/s",
            Self::Gbit => "Gbit/s",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|unit| unit.label() == label || unit.legacy_label() == label)
    }

    fn multiplier(self) -> u128 {
        match self {
            Self::Kbit => 1_000,
            Self::Mbit => 1_000_000,
            Self::Gbit => 1_000_000_000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NumericLimit<U> {
    pub enabled: bool,
    pub value: String,
    pub unit: U,
}

impl<U> NumericLimit<U> {
    pub fn unlimited(unit: U) -> Self {
        Self {
            enabled: false,
            value: "1".to_owned(),
            unit,
        }
    }
}

pub type TrafficLimit = NumericLimit<DataUnit>;
pub type BandwidthLimit = NumericLimit<RateUnit>;

impl TrafficLimit {
    pub fn as_bytes(&self) -> Result<Option<u64>, String> {
        if !self.enabled {
            return Ok(None);
        }
        parse_scaled_decimal(&self.value, self.unit.multiplier()).map(Some)
    }
}

impl BandwidthLimit {
    pub fn as_bits_per_second(&self) -> Result<Option<u64>, String> {
        if !self.enabled {
            return Ok(None);
        }
        parse_scaled_decimal(&self.value, self.unit.multiplier()).map(Some)
    }
}

/// 将最多两位小数的十进制输入精确换算为目标整数单位，四舍五入到 1 个目标单位。
fn parse_scaled_decimal(input: &str, multiplier: u128) -> Result<u64, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("请输入数值".to_owned());
    }
    if input.starts_with('-') {
        return Err("数值必须大于 0".to_owned());
    }
    let mut parts = input.split('.');
    let whole = parts.next().unwrap_or_default();
    let fraction = parts.next();
    if parts.next().is_some()
        || whole.is_empty()
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || fraction.is_some_and(|part| {
            part.is_empty() || part.len() > 2 || !part.bytes().all(|byte| byte.is_ascii_digit())
        })
    {
        return Err("请输入最多两位小数的正数".to_owned());
    }
    let whole = whole
        .parse::<u128>()
        .map_err(|_| "数值超出可表示范围".to_owned())?;
    let fraction = fraction.unwrap_or("0");
    let fraction = if fraction.len() == 1 {
        format!("{fraction}0")
    } else {
        fraction.to_owned()
    };
    let fraction = fraction
        .parse::<u128>()
        .map_err(|_| "数值格式不合法".to_owned())?;
    let hundredths = whole
        .checked_mul(100)
        .and_then(|value| value.checked_add(fraction))
        .ok_or_else(|| "数值超出可表示范围".to_owned())?;
    let scaled = hundredths
        .checked_mul(multiplier)
        .ok_or_else(|| "数值超出可表示范围".to_owned())?;
    let rounded = scaled
        .checked_add(50)
        .ok_or_else(|| "数值超出可表示范围".to_owned())?
        / 100;
    if rounded == 0 {
        return Err("数值换算后必须大于 0".to_owned());
    }
    u64::try_from(rounded).map_err(|_| "数值超出可表示范围".to_owned())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub schema_version: u32,
    pub selected_address_id: String,
    pub custom_addresses: Vec<AddressEntry>,
    pub threads: u32,
    pub keep_background: bool,
    pub total_traffic: TrafficLimit,
    pub bandwidth: BandwidthLimit,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            selected_address_id: CLOUDFLARE_ID.to_owned(),
            custom_addresses: Vec::new(),
            threads: DEFAULT_THREADS,
            keep_background: true,
            total_traffic: TrafficLimit::unlimited(DataUnit::GB),
            bandwidth: BandwidthLimit::unlimited(RateUnit::Mbit),
        }
    }
}

impl AppConfig {
    pub fn all_addresses(&self) -> Vec<AddressEntry> {
        let mut addresses = vec![AddressEntry::cloudflare(), AddressEntry::cachefly()];
        addresses.extend(self.custom_addresses.iter().cloned());
        addresses
    }

    pub fn selected_address(&self) -> AddressEntry {
        self.all_addresses()
            .into_iter()
            .find(|address| address.id == self.selected_address_id)
            .unwrap_or_else(AddressEntry::cloudflare)
    }

    pub fn add_address(&mut self, name: &str, url: &str) -> Result<AddressEntry, String> {
        let address = AddressEntry::custom(name, url)?;
        self.custom_addresses.push(address.clone());
        self.selected_address_id = address.id.clone();
        Ok(address)
    }

    pub fn delete_custom_address(&mut self, id: &str) -> Result<AddressEntry, String> {
        let index = self
            .custom_addresses
            .iter()
            .position(|address| address.id == id)
            .ok_or_else(|| "内置地址不可删除，或自定义地址不存在".to_owned())?;
        let removed = self.custom_addresses.remove(index);
        if self.selected_address_id == id {
            self.selected_address_id = CLOUDFLARE_ID.to_owned();
        }
        Ok(removed)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(1..=MAX_THREADS).contains(&self.threads) {
            return Err("线程数必须为 1～128 的整数".to_owned());
        }
        let selected = self.selected_address();
        validate_address(&selected.name, &selected.url)?;
        self.total_traffic.as_bytes()?;
        self.bandwidth.as_bits_per_second()?;
        Ok(())
    }

    /// 修复持久化配置中的单个非法字段，保留其他可用配置。
    pub fn sanitized(mut self) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        if self.schema_version != CONFIG_SCHEMA_VERSION {
            warnings.push(format!(
                "配置版本 {} 已按当前版本 {} 读取",
                self.schema_version, CONFIG_SCHEMA_VERSION
            ));
            self.schema_version = CONFIG_SCHEMA_VERSION;
        }
        if !(1..=MAX_THREADS).contains(&self.threads) {
            self.threads = DEFAULT_THREADS;
            warnings.push("线程数配置无效，已恢复为 8".to_owned());
        }
        let before = self.custom_addresses.len();
        self.custom_addresses.retain(|address| {
            !address.built_in
                && !address.id.is_empty()
                && validate_address(&address.name, &address.url).is_ok()
        });
        if self.custom_addresses.len() != before {
            warnings.push("已忽略无法解析的自定义地址".to_owned());
        }
        if !self
            .all_addresses()
            .iter()
            .any(|address| address.id == self.selected_address_id)
        {
            self.selected_address_id = CLOUDFLARE_ID.to_owned();
            warnings.push("选中地址不存在，已回退到 Cloudflare Speed".to_owned());
        }
        if self.total_traffic.as_bytes().is_err() {
            self.total_traffic = TrafficLimit::unlimited(DataUnit::GB);
            warnings.push("总流量配置无效，已恢复为不限".to_owned());
        }
        if self.bandwidth.as_bits_per_second().is_err() {
            self.bandwidth = BandwidthLimit::unlimited(RateUnit::Mbit);
            warnings.push("带宽配置无效，已恢复为不限".to_owned());
        }
        (self, warnings)
    }

    pub fn reset_preserving_addresses(self) -> Self {
        Self {
            custom_addresses: self.custom_addresses,
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_requirements() {
        let config = AppConfig::default();
        assert_eq!(config.selected_address().name, "Cloudflare Speed");
        assert_eq!(config.all_addresses().len(), 2);
        assert_eq!(config.threads, 8);
        assert!(config.keep_background);
        assert_eq!(config.total_traffic.as_bytes(), Ok(None));
        assert_eq!(config.bandwidth.as_bits_per_second(), Ok(None));
    }

    #[test]
    fn decimal_limits_use_exact_unit_rules() {
        let mut traffic = TrafficLimit::unlimited(DataUnit::KB);
        traffic.enabled = true;
        traffic.value = "1.50".to_owned();
        assert_eq!(traffic.as_bytes(), Ok(Some(1536)));
        let mut bandwidth = BandwidthLimit::unlimited(RateUnit::Mbit);
        bandwidth.enabled = true;
        bandwidth.value = "2.25".to_owned();
        assert_eq!(bandwidth.as_bits_per_second(), Ok(Some(2_250_000)));
    }

    #[test]
    fn invalid_decimal_limits_are_rejected() {
        for invalid in ["", "-1", "1.", "1.234", "abc", "1e3", ".5"] {
            let mut limit = TrafficLimit::unlimited(DataUnit::GB);
            limit.enabled = true;
            limit.value = invalid.to_owned();
            assert!(limit.as_bytes().is_err(), "should reject {invalid:?}");
        }
    }

    #[test]
    fn rate_units_write_their_new_names_and_read_the_legacy_ones() {
        assert_eq!(RateUnit::Mbit.label(), "Mbps");
        assert_eq!(RateUnit::from_label("Mbps"), Some(RateUnit::Mbit));
        assert_eq!(RateUnit::from_label("Mbit/s"), Some(RateUnit::Mbit));
        assert_eq!(RateUnit::from_label("Kbit"), None);
        assert_eq!(serde_json::to_string(&RateUnit::Gbit).unwrap(), "\"Gbps\"");
        let legacy: BandwidthLimit =
            serde_json::from_str(r#"{"enabled":true,"value":"200","unit":"Kbit/s"}"#).unwrap();
        assert_eq!(legacy.unit, RateUnit::Kbit);
        assert_eq!(legacy.as_bits_per_second(), Ok(Some(200_000)));
    }

    #[test]
    fn deleting_selected_custom_address_falls_back() {
        let mut config = AppConfig::default();
        let custom = config
            .add_address("内网节点", "https://speed.example.test/file")
            .unwrap();
        assert_eq!(config.selected_address_id, custom.id);
        config.delete_custom_address(&custom.id).unwrap();
        assert_eq!(config.selected_address_id, CLOUDFLARE_ID);
        assert!(config.delete_custom_address(CLOUDFLARE_ID).is_err());
    }

    #[test]
    fn reset_keeps_custom_addresses_only() {
        let mut config = AppConfig::default();
        config
            .add_address("节点", "https://speed.example.test/file")
            .unwrap();
        config.threads = 64;
        config.keep_background = false;
        let reset = config.reset_preserving_addresses();
        assert_eq!(reset.custom_addresses.len(), 1);
        assert_eq!(reset.threads, 8);
        assert_eq!(reset.selected_address_id, CLOUDFLARE_ID);
        assert!(reset.keep_background);
    }
}
