#[cfg(test)]
#[path = "conn_context_tests.rs"]
mod tests;

use std::sync::Arc;

use crate::error::Result;
use crate::reported_parameters::ReportedParameters;
use crate::type_registry::{EMPTY_TYPE_REGISTRY, TypeRegistry};

#[derive(Debug, Clone)]
pub struct ConnContext {
    registry: Arc<TypeRegistry>,
    server_params: ReportedParameters,
    server_major_version: Option<u32>,
}

impl ConnContext {
    pub fn new(registry: Arc<TypeRegistry>, server_params: ReportedParameters) -> Self {
        let server_major_version = major_version(&server_params);
        Self {
            registry,
            server_params,
            server_major_version,
        }
    }

    pub fn registry(&self) -> &TypeRegistry {
        &self.registry
    }

    pub fn server_params(&self) -> &ReportedParameters {
        &self.server_params
    }

    pub fn server_major_version(&self) -> Option<u32> {
        self.server_major_version
    }

    pub(crate) fn set_registry(&mut self, registry: Arc<TypeRegistry>) {
        self.registry = registry;
    }

    pub(crate) fn set_server_param<N, V>(&mut self, name: N, value: V) -> Result<()>
    where
        N: AsRef<str> + Into<String>,
        V: AsRef<str> + Into<String>,
    {
        self.server_params.set(name, value)?;
        self.server_major_version = major_version(&self.server_params);
        Ok(())
    }
}

impl Default for ConnContext {
    fn default() -> Self {
        Self::new(
            Arc::clone(&EMPTY_TYPE_REGISTRY),
            ReportedParameters::default(),
        )
    }
}

fn major_version(server_params: &ReportedParameters) -> Option<u32> {
    let server_version = server_params.server_version.as_deref()?;
    let digits_end = server_version
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(server_version.len());
    server_version.get(..digits_end)?.parse().ok()
}
