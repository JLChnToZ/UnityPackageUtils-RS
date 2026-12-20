use std::io::{self, Write};

use crate::commands::CommandError;
use crate::progress::Progress;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplacePolicy {
    Ask,
    Replace,
    Keep,
}

pub fn select_policy(
    replace: bool,
    keep: bool,
    dry_run: bool,
) -> Result<ReplacePolicy, CommandError> {
    if replace && keep {
        return Err(CommandError::InvalidArguments(
            "--replace and --keep cannot be used together".to_owned(),
        ));
    }
    if replace {
        Ok(ReplacePolicy::Replace)
    } else if keep || dry_run {
        Ok(ReplacePolicy::Keep)
    } else {
        Ok(ReplacePolicy::Ask)
    }
}

pub fn resolve_conflict(
    policy: &mut ReplacePolicy,
    prompt: &str,
    progress: &Progress,
) -> Result<bool, CommandError> {
    match policy {
        ReplacePolicy::Replace => Ok(true),
        ReplacePolicy::Keep => Ok(false),
        ReplacePolicy::Ask => progress.suspend(|| {
            eprint!("{prompt} [y/N/a/s] ");
            io::stderr().flush()?;
            let mut answer = String::new();
            io::stdin().read_line(&mut answer)?;
            match answer.trim().to_ascii_lowercase().as_str() {
                "y" => Ok(true),
                "a" => {
                    *policy = ReplacePolicy::Replace;
                    Ok(true)
                }
                "s" => {
                    *policy = ReplacePolicy::Keep;
                    Ok(false)
                }
                _ => Ok(false),
            }
        }),
    }
}
