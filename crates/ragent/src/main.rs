use ragent_core::chat::{Chat, Provider};
use serde::Deserialize;
use std::{collections::HashMap, env, fs, path::PathBuf};

#[derive(Deserialize)]
struct Config {
    model: String,
    providers: HashMap<String, Endpoint>,
}
#[derive(Deserialize)]
struct Endpoint {
    protocol: String,
    base_url: String,
    api_key_env: Option<String>,
    include_usage: Option<bool>,
}

fn load() -> Result<(String, Provider), String> {
    let mut args = env::args().skip(1);
    let mut selected = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mock" => return Ok(("mock".into(), Provider::Mock)),
            "--model" => {
                selected = Some(args.next().ok_or("Expected provider/model after --model")?)
            }
            _ => return Err("Usage: ragent [--mock | --model provider/model]".into()),
        }
    }
    let path = PathBuf::from(env::var_os("HOME").ok_or("HOME unavailable. Use --mock")?)
        .join(".ragent/config.toml");
    let raw = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && selected.is_none() => {
            return Ok(("mock".into(), Provider::Mock));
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
    let key = endpoint
        .api_key_env
        .as_ref()
        .map(|var| {
            env::var(var)
                .ok()
                .filter(|s| !s.trim().is_empty())
                .ok_or("Missing API key. Set the variable named by api_key_env or use --mock")
        })
        .transpose()?;
    let provider = Provider::openai(
        &endpoint.base_url,
        model,
        key,
        endpoint.include_usage.unwrap_or(true),
    )?;
    Ok((name, provider))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (name, provider) = load()?;
    ragent_tui::run(name, Chat::new(provider)?)?;
    Ok(())
}
