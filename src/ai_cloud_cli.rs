use anyhow::{ensure, Context, Result};
use serde_json::Value;
use zeroize::Zeroizing;

pub const ACQUISITION_LIMITATION: &str = "Azure CLI get-access-token использует MSAL silent acquisition, которая может обновлять token по сети. У команды нет подтверждённого offline-only режима. Qzartec не запускает её автоматически и не читает внутренний MSAL cache. Можно явно импортировать отдельно полученный JSON; это не выполняет вход и не подтверждает личность аккаунта.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AzureResource {
    Foundry,
    Cognitive,
    Management,
}
impl AzureResource {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "foundry" => Ok(Self::Foundry),
            "cognitive" => Ok(Self::Cognitive),
            "management" => Ok(Self::Management),
            _ => anyhow::bail!(crate::i18n::text("msg.1b4ebeedcfcab696")),
        }
    }
    pub fn audience(self) -> &'static str {
        match self {
            Self::Foundry => "https://ai.azure.com",
            Self::Cognitive => "https://cognitiveservices.azure.com",
            Self::Management => "https://management.azure.com",
        }
    }
}
fn bounded_id(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 128
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
        crate::i18n::text("msg.294f9ec1e1192938")
    );
    Ok(())
}
pub fn import_export(
    bytes: &[u8],
    tenant: &str,
    subscription: &str,
    resource: AzureResource,
    now: u64,
) -> Result<Zeroizing<String>> {
    bounded_id(tenant)?;
    bounded_id(subscription)?;
    ensure!(
        bytes.len() <= 256 * 1024,
        crate::i18n::text("msg.e6db438747754df6")
    );
    let mut value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.82a5752376eb69ef")))?;
    let result = (|| -> Result<Zeroizing<String>> {
        ensure!(
            value["tokenType"]
                .as_str()
                .is_some_and(|v| v.eq_ignore_ascii_case("bearer")),
            crate::i18n::text("msg.7dc5a4aaad96e525")
        );
        ensure!(
            value["tenant"].as_str() == Some(tenant),
            crate::i18n::text("msg.808fae32d094576c")
        );
        ensure!(
            value["subscription"].as_str() == Some(subscription),
            crate::i18n::text("msg.6851a76742c08c21")
        );
        let expiry = value["expires_on"]
            .as_u64()
            .or_else(|| value["expires_on"].as_str().and_then(|v| v.parse().ok()))
            .context(crate::i18n::text("msg.e0cd27dd30791067"))?;
        ensure!(
            expiry > now.saturating_add(60) && expiry <= now.saturating_add(86400),
            crate::i18n::text("msg.c37844db8f333def")
        );
        let token = value["accessToken"]
            .as_str()
            .context(crate::i18n::text("msg.1e316d68c7c61f20"))?;
        ensure!(
            !token.is_empty()
                && token.len() <= 128 * 1024
                && !token.chars().any(|c| c.is_control() || c.is_whitespace()),
            crate::i18n::text("msg.2e21f1182152992a")
        );
        let mut payload = serde_json::json!({"access_token":token,"token_type":"Bearer","expires_at":expiry,"audience":resource.audience(),"tenant":tenant,"subscription":subscription,"source":"explicit-azure-cli-export","identity_verified":false});
        let result = serde_json::to_string(&payload)
            .map(Zeroizing::new)
            .map_err(Into::into);
        wipe(&mut payload);
        result
    })();
    wipe(&mut value);
    result
}
fn wipe(value: &mut Value) {
    match value {
        Value::String(s) => {
            use zeroize::Zeroize;
            s.zeroize();
        }
        Value::Array(a) => {
            for v in a {
                wipe(v)
            }
        }
        Value::Object(o) => {
            for v in o.values_mut() {
                wipe(v)
            }
        }
        _ => {}
    }
}


