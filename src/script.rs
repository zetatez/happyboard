use anyhow::Result;
use std::process::Command;

pub fn run_shell(command: &str, r#async: bool) -> Result<()> {
    let run = || -> Result<()> {
        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("cmd");
            c.arg("/c").arg(command);
            c
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = Command::new("sh");
            c.arg("-c").arg(command);
            c
        };
        let status = cmd.status()?;
        if !status.success() {
            anyhow::bail!("command exited with status {:?}", status.code());
        }
        Ok(())
    };

    if r#async {
        let command = command.to_string();
        std::thread::spawn(move || {
            let run = || -> Result<()> {
                #[cfg(windows)]
                let mut cmd = {
                    let mut c = Command::new("cmd");
                    c.arg("/c").arg(&command);
                    c
                };
                #[cfg(not(windows))]
                let mut cmd = {
                    let mut c = Command::new("sh");
                    c.arg("-c").arg(&command);
                    c
                };
                let status = cmd.status()?;
                if !status.success() {
                    anyhow::bail!("command exited with status {:?}", status.code());
                }
                Ok(())
            };
            if let Err(e) = run() {
                log::error!("shell: async command failed: {e}");
            }
        });
        return Ok(());
    }
    run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_command_runs_and_reports_failure() {
        assert!(run_shell("true", false).is_ok());
        assert!(run_shell("exit 3", false).is_err());
    }

    #[test]
    fn async_command_returns_immediately() {
        assert!(run_shell("sleep 0.2", true).is_ok());
    }
}
