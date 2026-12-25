use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use unity_package_core::find_project_root_from;
use unity_package_merge::{
    ConflictResolver, MergeChoice, MergeOptions, MergePolicy, MergeProgress,
    merge_with_policy_progress, merge_with_resolver_and_progress,
};

use crate::commands::{CommandError, MergeArgs};
use crate::progress::Progress;

pub fn run(args: MergeArgs, progress: &Progress) -> Result<(), CommandError> {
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
    let destination = match args.destination {
        Some(destination) => destination,
        None => {
            let cwd = env::current_dir()?;
            resolve_destination(None, &cwd)?
        }
    };
    let options = MergeOptions {
        dry_run: args.dry_run,
        policy,
        unity_yaml_merge: args.unity_yaml_merge,
    };
    let summary =
        if policy == MergePolicy::Ask && io::stdin().is_terminal() && io::stdout().is_terminal() {
            let mut resolver = InteractiveResolver {
                progress,
                choose_all: MergeChoice::None,
            };
            merge_with_resolver_and_progress(
                &args.old_package,
                &args.new_package,
                &destination,
                options,
                &mut resolver,
                |event| report_progress(progress, event),
            )?
        } else {
            merge_with_policy_progress(
                &args.old_package,
                &args.new_package,
                &destination,
                options,
                |event| report_progress(progress, event),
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

struct InteractiveResolver<'a> {
    progress: &'a Progress,
    choose_all: MergeChoice,
}

impl ConflictResolver for InteractiveResolver<'_> {
    fn resolve(&mut self, description: &str, editable_path: Option<&Path>) -> MergeChoice {
        if self.choose_all != MergeChoice::None {
            return self.choose_all;
        }
        self.progress.suspend(|| {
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
        })
    }
}

fn report_progress(progress: &Progress, event: MergeProgress) {
    match event {
        MergeProgress::ReadingOldPackage => progress.phase("Reading old package"),
        MergeProgress::ReadingNewPackage => progress.phase("Reading new package"),
        MergeProgress::ReadingDestination => progress.phase("Reading destination project"),
        MergeProgress::ScanningDestination(scan) => progress.scan_project(&scan),
        MergeProgress::Planning { completed, total } => {
            if completed == 0 {
                progress.begin("Planning merge", total);
            } else {
                progress.set_position(completed);
            }
        }
        MergeProgress::Committing { completed, total } => {
            if completed == 0 {
                progress.begin("Applying merge", total);
            } else {
                progress.set_position(completed);
            }
        }
        MergeProgress::ConflictDetected => progress.finish_and_clear(),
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

fn resolve_destination(explicit: Option<PathBuf>, cwd: &Path) -> Result<PathBuf, CommandError> {
    match explicit {
        Some(destination) => Ok(destination),
        None => Ok(find_project_root_from(cwd, &[])?),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;
    use unity_package_core::ProjectError;

    use super::*;

    #[test]
    fn explicit_destination_is_preserved_outside_project() {
        let root = TempDir::new().unwrap();
        let outside = root.path().join("Outside");
        let explicit = root.path().join("Explicit");
        fs::create_dir_all(&outside).unwrap();

        assert_eq!(
            resolve_destination(Some(explicit.clone()), &outside).unwrap(),
            explicit
        );
    }

    #[test]
    fn omitted_destination_defaults_to_enclosing_unity_project() {
        let root = TempDir::new().unwrap();
        let project = create_project(root.path(), "Project");
        let nested = project.join("Assets/Nested");
        fs::create_dir_all(&nested).unwrap();

        assert_eq!(resolve_destination(None, &project).unwrap(), project);
        assert_eq!(resolve_destination(None, &nested).unwrap(), project);
    }

    #[test]
    fn omitted_destination_errors_outside_unity_project() {
        let root = TempDir::new().unwrap();
        let outside = root.path().join("Outside");
        fs::create_dir_all(&outside).unwrap();

        let error = resolve_destination(None, &outside).unwrap_err();
        assert!(matches!(
            error,
            CommandError::Project(ProjectError::NoCommonRoot)
        ));
        assert_eq!(error.exit_code(), 2);
    }

    fn create_project(root: &Path, name: &str) -> PathBuf {
        let project = root.join(name);
        fs::create_dir_all(project.join("Assets")).unwrap();
        fs::create_dir_all(project.join("Packages")).unwrap();
        fs::create_dir_all(project.join("ProjectSettings")).unwrap();
        fs::write(
            project.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.0f1\n",
        )
        .unwrap();
        project
    }
}
