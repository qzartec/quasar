use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

pub(crate) const VMCONNECT_PORT: u16 = 2179;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct VmConnectId(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct InvalidVmConnectId;

impl fmt::Display for InvalidVmConnectId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("invalid Hyper-V VM ID")
    }
}

impl FromStr for VmConnectId {
    type Err = InvalidVmConnectId;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value.trim();
        let value = value
            .strip_prefix('{')
            .and_then(|value| value.strip_suffix('}'))
            .unwrap_or(value);
        if value.len() != 36
            || !value.bytes().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            })
            || value == "00000000-0000-0000-0000-000000000000"
        {
            return Err(InvalidVmConnectId);
        }

        Ok(Self(value.to_ascii_lowercase()))
    }
}

impl TryFrom<String> for VmConnectId {
    type Error = InvalidVmConnectId;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<VmConnectId> for String {
    fn from(value: VmConnectId) -> Self {
        value.0
    }
}

impl VmConnectId {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VmConnectMode {
    Basic,
    Enhanced,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VmConnectProfile {
    pub(crate) id: VmConnectId,
    pub(crate) mode: VmConnectMode,
}


