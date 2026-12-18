use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::Command;

use unity_package_merge::{
    ConflictResolver, MergeChoice, MergeOptions, MergePolicy, merge_with_policy,
    merge_with_resolver,
};

use crate::commands::{CommandError, MergeArgs};

pub fn run(args: MergeArgs) -> Result<(), CommandError> {
    if args.keep_local && args.keep_upstream {
        return Err(CommandError::InvalidArguments(
            "--keep-local and --keep-upstream cannot be used together".to_owned(),
        ));
    }
    let policy = if args.keep_local {
        MergePolicy::KeepLocal
    } else if args.keep_upstream {
        MergePolicy::KeepUpstream
    } else {
        MergePolicy::Ask
    };
    let options = MergeOptions {
        dry_run: args.dry_run,
        policy,
        unity_yaml_merge: args.unity_yaml_merge,
    };
    let summary =
        if policy == MergePolicy::Ask && io::stdin().is_terminal() && io::stdout().is_terminal() {
            let mut resolver = InteractiveResolver::default();
            merge_with_resolver(
                &args.old_package,
                &args.new_package,
                &args.destination,
                options,
                &mut resolver,
            )?
        } else {
            merge_with_policy(
                &args.old_package,
                &args.new_package,
                &args.destination,
                options,
            )?
        };
    for message in summary.messages {
        println!("{message}");
    }
    println!(
        "{}: {} destination operation(s)",
        if args.dry_run {
            "Dry run complete"
        } else {
            "Merged"
        },
        summary.destination_operations
    );
    Ok(())
}

#[derive(Default)]
struct InteractiveResolver {
    choose_all: MergeChoice,
}

impl ConflictResolver for InteractiveResolver {
    fn resolve(&mut self, description: &str, editable_path: Option<&Path>) -> MergeChoice {
        if self.choose_all != MergeChoice::None {
            return self.choose_all;
        }
        eprintln!("Conflict: {description}");
        eprint!(
            "Choose (L = Local, U = Upstream, Shift+L/U = all, {}Q = abort): ",
            if editable_path.is_some() {
                "E = edit, "
            } else {
                ""
            }
        );
        let _ = io::stderr().flush();
        loop {
            let mut answer = String::new();
            if io::stdin().read_line(&mut answer).is_err() {
                return MergeChoice::Abort;
            }
            let normalized = answer.trim();
            match normalized {
                "L" => {
                    self.choose_all = MergeChoice::Local;
                    return MergeChoice::Local;
                }
                "U" => {
                    self.choose_all = MergeChoice::Upstream;
                    return MergeChoice::Upstream;
                }
                "l" => return MergeChoice::Local,
                "u" => return MergeChoice::Upstream,
                "q" | "Q" | "\u{1b}" => {
                    self.choose_all = MergeChoice::Abort;
                    return MergeChoice::Abort;
                }
                "e" | "E" => {
                    let Some(path) = editable_path else {
                        continue;
                    };
                    match open_editor(path) {
                        Ok(()) => {
                            eprintln!(
                                "Opened: {}. Save and close it, then press Enter to continue.",
                                path.display()
                            );
                            let mut input = String::new();
                            if io::stdin().read_line(&mut input).is_err() {
                                return MergeChoice::Abort;
                            }
                            return MergeChoice::Edit;
                        }
                        Err(error) => {
                            eprintln!("Failed to open conflict file in an editor: {error}");
                            eprint!("Choose another action: ");
                            let _ = io::stderr().flush();
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn open_editor(path: &Path) -> io::Result<()> {
    if let Some(editor) = env::var_os("VISUAL").or_else(|| env::var_os("EDITOR")) {
        let editor = editor.to_string_lossy().into_owned();
        let mut parts = editor.split_whitespace();
        let executable = parts.next().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "the editor command is empty")
        })?;
        let mut command = Command::new(executable);
        command.args(parts).arg(path);
        command.status()?;
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer").arg(path).status()?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new("xdg-open").arg(path).status()?;
    }
    Ok(())
}
