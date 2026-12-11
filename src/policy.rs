use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use crate::model::Provider;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode { #[default] Cautious, Balanced, Unattended }

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Policy {
    pub mode: Mode,
    pub allow_command_agents: bool,
    pub allow_external_api: bool,
    pub allow_mcp_servers: bool,
    pub allow_mcp_calls: bool,
}
impl Policy {
    pub fn provider(&self, provider: &Provider) -> Result<()> {
        match provider {
            Provider::McpTool { .. } if !(self.allow_command_agents && self.allow_mcp_servers && self.allow_mcp_calls) => bail!("MCP providers require command agents, MCP servers, and MCP calls to be enabled"),
            Provider::Command { .. } if !self.allow_command_agents => bail!("Command-line AIs are switched off for this workspace. Allow them on the AI's card in Settings > AI Providers."),
            Provider::OpenAiCompatible { .. } if !self.allow_external_api => bail!("API providers are switched off for this workspace. Allow them on the AI's card in Settings > AI Providers."),
            _ => Ok(())
        }
    }
    pub fn run(&self, reviewed: bool) -> Result<()> {
        if !reviewed && matches!(self.mode, Mode::Cautious) {
            bail!("Cautious mode requires plan followed by resume, or --approve");
        }
        Ok(())
    }
    pub fn mcp(&self, calling: bool, approved: bool) -> Result<()> {
        if !self.allow_mcp_servers { bail!("MCP servers disabled by autonomy policy"); }
        if calling && !self.allow_mcp_calls { bail!("MCP calls disabled by autonomy policy"); }
        if !approved && !matches!(self.mode, Mode::Unattended) { bail!("MCP operation requires --approve"); }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cautious_requires_approval() {
        let policy=Policy::default();
        assert!(policy.run(false).is_err());
        assert!(policy.run(true).is_ok());
    }
    #[test]
    fn unattended_still_enforces_switches() {
        let mut policy=Policy{mode:Mode::Unattended,..Policy::default()};
        assert!(policy.run(false).is_ok());
        assert!(policy.mcp(false,false).is_err());
        policy.allow_mcp_servers=true;
        assert!(policy.mcp(false,false).is_ok());
        assert!(policy.mcp(true,false).is_err());
        policy.allow_mcp_calls=true;
        assert!(policy.mcp(true,false).is_ok());
    }
}
