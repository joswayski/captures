use std::{env, net::SocketAddr};

#[derive(Clone)]
pub struct Config {
    pub bind: SocketAddr,
    pub discord_webhook_url: Option<String>,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let bind = env::var("CAPTURES_API_BIND")
            .unwrap_or_else(|_| "127.0.0.1:3001".into())
            .parse()
            .map_err(|_| "CAPTURES_API_BIND is invalid".to_string())?;
        Ok(Self {
            bind,
            discord_webhook_url: discord_webhook_url()?,
        })
    }
}

fn discord_webhook_url() -> Result<Option<String>, String> {
    let Some(value) = env::var("DISCORD_WEBHOOK_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        return Ok(None);
    };
    validate_discord_webhook_url(&value).map(Some)
}

fn validate_discord_webhook_url(value: &str) -> Result<String, String> {
    let url = reqwest::Url::parse(value)
        .map_err(|_| "DISCORD_WEBHOOK_URL must be a valid Discord HTTPS webhook URL".to_string())?;
    if url.scheme() != "https"
        || !matches!(url.host_str(), Some("discord.com" | "discordapp.com"))
        || !url.path().starts_with("/api/webhooks/")
    {
        return Err("DISCORD_WEBHOOK_URL must be a valid Discord HTTPS webhook URL".into());
    }
    Ok(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discord_webhook_url_requires_https_discord_webhook_path() {
        assert!(
            validate_discord_webhook_url("https://discord.com/api/webhooks/12345/secret-token")
                .is_ok()
        );
        assert!(
            validate_discord_webhook_url("https://discordapp.com/api/webhooks/12345/secret-token")
                .is_ok()
        );
        for invalid in [
            "http://discord.com/api/webhooks/12345/secret-token",
            "https://example.com/api/webhooks/12345/secret-token",
            "https://discord.com/api/v10/channels",
            "not-a-url",
        ] {
            assert!(validate_discord_webhook_url(invalid).is_err(), "{invalid}");
        }
    }
}
