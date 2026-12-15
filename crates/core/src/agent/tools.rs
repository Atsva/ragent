use schemars::{JsonSchema, schema_for};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc};

pub type Output = Result<String, String>;
pub(crate) type Action = Pin<Box<dyn Future<Output = Output> + Send>>;
type Prepare = Box<dyn Fn(&str) -> Result<(String, Action), String> + Send + Sync>;

pub trait Tool: Send + Sync + 'static {
    type Args: DeserializeOwned + serde::Serialize + JsonSchema + Send + 'static;
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn validate(&self, _args: &Self::Args) -> Result<(), String> {
        Ok(())
    }
    fn run(&self, args: Self::Args) -> impl Future<Output = Output> + Send;
}

#[derive(Debug)]
pub struct Definition {
    pub name: &'static str,
    pub description: &'static str,
    pub parameters: Value,
}

#[derive(Default)]
pub struct Registry {
    entries: BTreeMap<&'static str, (Definition, Prepare)>,
}

impl Registry {
    pub fn register<T: Tool>(&mut self, tool: T) -> Result<(), String> {
        let name = tool.name();
        if name.trim().is_empty() || self.entries.contains_key(name) {
            return Err("invalid or duplicate tool name".into());
        }
        let definition = Definition {
            name,
            description: tool.description(),
            parameters: schema_for!(T::Args).into(),
        };
        let tool = Arc::new(tool);
        let prepare: Prepare = Box::new(move |raw| {
            let args: T::Args = serde_json::from_str(raw).map_err(|_| "invalid arguments")?;
            tool.validate(&args)?;
            let tool = tool.clone();
            // Delay even the call to run until approval.
            let arguments = serde_json::to_string(&args).map_err(|_| "invalid arguments")?;
            Ok((arguments, Box::pin(async move { tool.run(args).await })))
        });
        self.entries.insert(name, (definition, prepare));
        Ok(())
    }

    pub fn definitions(&self) -> Vec<&Definition> {
        self.entries.values().map(|(d, _)| d).collect()
    }

    pub(crate) fn prepare(&self, call: &super::Call) -> Result<(String, Action), String> {
        let (_, prepare) = self.entries.get(call.name.as_str()).ok_or("unknown tool")?;
        prepare(&call.arguments)
    }
}
