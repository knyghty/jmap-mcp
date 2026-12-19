//! Secrets read from a value, a file or a command.

use anyhow::{Context as _, bail};
use serde::Deserialize;
use std::path::PathBuf;
use tokio::{fs, process::Command};

/// Where a password or token comes from.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Secret {
    /// Output of a shell command, trimmed.
    Command(String),
    /// Contents of a file, trimmed.
    File(PathBuf),
    /// The literal value.
    Value(String),
}

impl Secret {
    /// Returns the secret value.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be read, the command fails, or the result is empty.
    pub async fn resolve(&self) -> anyhow::Result<String> {
        let value = match self {
            Self::Value(value) => value.clone(),
            Self::File(path) => fs::read_to_string(path)
                .await
                .with_context(|| format!("failed to read {}", path.display()))?,
            Self::Command(command) => {
                let output = Command::new("sh")
                    .arg("-c")
                    .arg(command)
                    .output()
                    .await
                    .with_context(|| format!("failed to run {command}"))?;
                if !output.status.success() {
                    bail!("{command} exited with {}", output.status);
                }
                String::from_utf8(output.stdout).context("the command printed invalid UTF-8")?
            }
        };
        let trimmed = value.trim();
        if trimmed.is_empty() {
            bail!("the secret is empty");
        }
        Ok(trimmed.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::Secret;

    #[tokio::test]
    async fn value_is_trimmed() {
        let secret = Secret::Value(" hunter2\n".to_owned());
        assert_eq!(secret.resolve().await.unwrap(), "hunter2");
    }

    #[tokio::test]
    async fn command_output_is_used() {
        let secret = Secret::Command("printf 'from-command\\n'".to_owned());
        assert_eq!(secret.resolve().await.unwrap(), "from-command");
    }

    #[tokio::test]
    async fn empty_secret_is_rejected() {
        let secret = Secret::Value("  ".to_owned());
        secret.resolve().await.unwrap_err();
    }
}
