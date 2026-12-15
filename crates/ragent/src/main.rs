use ragent_core::chat::DEFAULT_MAX_STEPS;
use ragent_core::chat::{Chat, Provider};
use serde::Deserialize;
use std::num::NonZeroUsize;
use std::{collections::HashMap, env, fs, path::PathBuf};

#[derive(Deserialize)]
struct Config {
    #[serde(default)]
    agent: AgentConfig,
    model: String,
    providers: HashMap<String, Endpoint>,
}
#[derive(Default, Deserialize)]
struct AgentConfig {
    max_steps: Option<NonZeroUsize>,
}
#[derive(Deserialize)]
struct Endpoint {
    protocol: String,
    base_url: String,
    api_key: Option<String>,
    api_key_env: Option<String>,
    include_usage: Option<bool>,
}

impl Endpoint {
    fn resolve_key(
        &self,
        lookup: impl FnOnce(&str) -> Option<String>,
    ) -> Result<Option<String>, &'static str> {
        let key = match (&self.api_key, &self.api_key_env) {
            (Some(_), Some(_)) => {
                return Err("Conflicting api_key and api_key_env. Set only one per provider");
            }
            (None, None) => return Ok(None),
            (Some(value), None) => value.clone(),
            (None, Some(name)) => {
                if name.trim().is_empty() || name.starts_with("sk-") {
                    return Err(
                        "api_key_env expects an environment variable name. Use api_key for a literal key",
                    );
                }
                lookup(name).ok_or("Missing API key. Export the variable named by api_key_env")?
            }
        };
        if key.trim().is_empty() || key.contains(char::is_control) {
            return Err("Invalid API key. Check api_key or the variable named by api_key_env");
        }
        Ok(Some(key.trim().to_owned()))
    }
}

fn load() -> Result<(String, Provider, bool, NonZeroUsize), String> {
    let mut args = env::args().skip(1);
    let mut selected = None;
    let mut read_only = false;
    let mut mock = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--read-only" => read_only = true,
            "--mock" => mock = true,
            "--model" => {
                selected = Some(args.next().ok_or("Expected provider/model after --model")?)
            }
            _ => {
                return Err("Usage: ragent [--read-only] [--mock | --model provider/model]".into());
            }
        }
    }
    if mock {
        return Ok(("mock".into(), Provider::Mock, read_only, DEFAULT_MAX_STEPS));
    }
    let path = PathBuf::from(env::var_os("HOME").ok_or("HOME unavailable. Use --mock")?)
        .join(".ragent/config.toml");
    let raw = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && selected.is_none() => {
            return Ok(("mock".into(), Provider::Mock, read_only, DEFAULT_MAX_STEPS));
        }
        Err(e) => return Err(format!("Cannot read ~/.ragent/config.toml ({})", e.kind())),
    };
    let config: Config = toml::from_str(&raw)
        .map_err(|_| "Invalid ~/.ragent/config.toml (see config.example.toml)")?;
    let name = selected.unwrap_or(config.model);
    let (alias, model) = name
        .split_once('/')
        .filter(|(a, m)| !a.is_empty() && !m.is_empty() && !name.contains(char::is_control))
        .ok_or("Expected provider/model")?;
    let endpoint = config.providers.get(alias).ok_or("Unknown provider")?;
    if endpoint.protocol != "openai" {
        return Err("Only protocol = openai is supported".into());
    }
    let key = endpoint.resolve_key(|name| env::var(name).ok())?;
    let provider = Provider::openai(
        &endpoint.base_url,
        model,
        key,
        endpoint.include_usage.unwrap_or(true),
    )?;
    Ok((
        name,
        provider,
        read_only,
        config.agent.max_steps.unwrap_or(DEFAULT_MAX_STEPS),
    ))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (mut name, provider, read_only, max_steps) = load()?;
    let chat = if read_only {
        if matches!(provider, Provider::Mock) {
            return Err("--read-only requires a configured provider".into());
        }
        #[cfg(not(unix))]
        return Err("--read-only requires Unix".into());
        #[cfg(unix)]
        {
            name.push_str(" · read-only");
            Chat::read_only_with_budget(provider, &env::current_dir()?, max_steps)?
        }
    } else {
        Chat::new(provider)?
    };
    ragent_tui::run(name, chat)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn step_budget_config() {
        let parse = |extra: &str| {
            toml::from_str::<Config>(&format!("model='test/m'\n[providers]\n{extra}"))
        };
        assert_eq!(
            parse("")
                .unwrap()
                .agent
                .max_steps
                .unwrap_or(DEFAULT_MAX_STEPS)
                .get(),
            16
        );
        assert_eq!(
            parse("[agent]\nmax_steps=1")
                .unwrap()
                .agent
                .max_steps
                .unwrap()
                .get(),
            1
        );
        for invalid in ["0", "-1", "1.5", "'2'"] {
            assert!(parse(&format!("[agent]\nmax_steps={invalid}")).is_err());
        }
    }
    fn endpoint(fields: &str) -> Endpoint {
        toml::from_str(&format!(
            "protocol='openai'\nbase_url='https://example.com/v1'\n{fields}"
        ))
        .unwrap()
    }
    #[test]
    fn literal_key_skips_env() {
        assert_eq!(
            endpoint("api_key='fixture'")
                .resolve_key(|_| panic!())
                .unwrap()
                .as_deref(),
            Some("fixture")
        );
    }
    #[test]
    fn env_key_requires_export() {
        let ep = endpoint("api_key_env='MY_KEY'");
        assert!(ep.resolve_key(|_| None).is_err());
        assert_eq!(
            ep.resolve_key(|n| (n == "MY_KEY").then(|| "fixture".into()))
                .unwrap()
                .as_deref(),
            Some("fixture")
        );
    }
    #[test]
    fn conflict_does_not_leak_key() {
        let err = endpoint("api_key='fixture'\napi_key_env='MY_KEY'")
            .resolve_key(|_| panic!())
            .unwrap_err();
        assert!(err.contains("api_key_env") && err.contains("api_key") && !err.contains("fixture"));
    }
    #[test]
    fn blank_and_omitted_differ() {
        assert!(endpoint("api_key=' '").resolve_key(|_| None).is_err());
        assert_eq!(endpoint("").resolve_key(|_| None), Ok(None));
    }
}
