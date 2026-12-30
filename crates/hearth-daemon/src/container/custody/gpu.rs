use super::*;
use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct NvidiaGpu([u8; 16]);

impl fmt::Debug for NvidiaGpu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NvidiaGpu(<private>)")
    }
}

impl NvidiaGpu {
    pub fn from_inventory(report: &[u8]) -> Option<Self> {
        let line = report.strip_suffix(b"\n").unwrap_or(report);
        if line.len() != 40 {
            return None;
        }
        let digits = std::str::from_utf8(line).ok()?.strip_prefix("GPU-")?;
        let mut bytes = [0; 16];
        hex::decode_to_slice(digits.replace('-', ""), &mut bytes).ok()?;
        let gpu = Self(bytes);
        (bytes != [0; 16] && gpu.uuid().as_bytes() == line).then_some(gpu)
    }

    pub fn pool(self) -> Hash {
        let payload = SigningPayload::new("hearth/pool/nvidia/v1").field(self.0);
        Sha256::digest(payload.as_bytes()).into()
    }

    pub(in crate::container) fn uuid(self) -> String {
        let s = hex::encode(self.0);
        format!(
            "GPU-{}-{}-{}-{}-{}",
            &s[..8],
            &s[8..12],
            &s[12..16],
            &s[16..20],
            &s[20..],
        )
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Devices {
    requests: Option<Vec<Request>>,
    direct: serde_json::Value,
    rules: serde_json::Value,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Request {
    driver: String,
    count: i64,
    #[serde(rename = "DeviceIDs")]
    ids: Option<Vec<String>>,
    capabilities: Vec<Vec<String>>,
    options: serde_json::Value,
}

impl Devices {
    pub(super) fn only(&self, gpu: NvidiaGpu) -> bool {
        let Some([request]) = self.requests.as_deref() else {
            return false;
        };
        let empty = |v: &serde_json::Value| v.is_null() || v.as_array().is_some_and(Vec::is_empty);
        empty(&self.direct)
            && empty(&self.rules)
            && matches!(request.driver.as_str(), "" | "nvidia")
            && request.count == 0
            && request.ids.as_deref() == Some([gpu.uuid()].as_slice())
            && request.capabilities == [["gpu"]]
            && (request.options.is_null()
                || request
                    .options
                    .as_object()
                    .is_some_and(|map| map.is_empty()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "GPU-00010203-0405-0607-0809-0a0b0c0d0e0f";

    #[test]
    fn a_whole_gpu_has_one_private_pool_in_display_order() {
        let gpu = NvidiaGpu::from_inventory(ID.as_bytes()).unwrap();
        assert_eq!(gpu.uuid(), ID);
        assert_eq!(
            NvidiaGpu::from_inventory(format!("{ID}\n").as_bytes()),
            Some(gpu)
        );
        assert!(!format!("{gpu:?}").contains("00010203"));
        assert_eq!(
            hex::encode(gpu.pool()),
            "70bb36d3f194a96442e1565b05a2080faabafc3abf186177ecccc0dc6393add4"
        );
        let other = NvidiaGpu::from_inventory(ID.replace("0f", "10").as_bytes()).unwrap();
        assert_ne!(gpu.pool(), other.pool());
    }

    #[test]
    fn partial_ambiguous_and_noncanonical_inventory_is_unavailable() {
        for bad in [
            "",
            "0",
            "GPU-00000000-0000-0000-0000-000000000000",
            "GPU-0001020-30405-0607-0809-0a0b0c0d0e0f",
            &ID[..39],
            &ID.to_uppercase(),
            &ID.replace("GPU", "MIG"),
            &ID.replace("0f", "0x"),
            &format!("{ID}\n{ID}"),
            &format!("{ID}\n\n"),
            &format!("{ID} "),
            &format!("{ID}\r\n"),
        ] {
            assert!(NvidiaGpu::from_inventory(bad.as_bytes()).is_none());
        }
        assert!(NvidiaGpu::from_inventory(&[255; 40]).is_none());
    }
}
