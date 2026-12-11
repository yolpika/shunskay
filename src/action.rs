use crate::config::{Action, CommandItem};
use std::process::Command;

#[cfg(windows)]
fn exec_program(command: &str) -> String {
    if std::path::Path::new(command).extension().is_none() {
        format!("{command}.exe")
    } else {
        command.to_string()
    }
}

#[cfg(not(windows))]
fn exec_program(command: &str) -> String {
    command.to_string()
}

#[cfg(windows)]
fn open_url(target: &str) -> Result<(), String> {
    use std::{
        ffi::OsStr,
        os::windows::ffi::OsStrExt,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

    let operation: Vec<u16> = OsStr::new("open").encode_wide().chain(Some(0)).collect();
    let target: Vec<u16> = OsStr::new(target).encode_wide().chain(Some(0)).collect();
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;

    if result <= 32 {
        Err(format!(
            "Windows could not open the URL (ShellExecute error {result})"
        ))
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn open_url(_target: &str) -> Result<(), String> {
    Err("opening URLs is only supported on Windows".to_string())
}

struct CommandSpec {
    program: String,
    args: Vec<String>,
}

fn command_spec(action: &Action) -> Option<CommandSpec> {
    match action {
        Action::Url { .. } => None,
        Action::Exec { command, args } => Some(CommandSpec {
            program: exec_program(command),
            args: args.clone(),
        }),
        Action::Shell { command, args } => {
            let mut command_args = vec![
                String::from("/c"),
                String::from("start"),
                String::new(),
                String::from("cmd.exe"),
                String::from("/k"),
                command.clone(),
            ];
            command_args.extend(args.iter().cloned());
            Some(CommandSpec {
                program: String::from("cmd.exe"),
                args: command_args,
            })
        }
    }
}

pub(crate) fn execute(item: &CommandItem) -> Result<(), String> {
    if let Action::Url { target } = &item.action {
        return open_url(target);
    }

    let Some(spec) = command_spec(&item.action) else {
        return Err("no process is configured for this action".to_string());
    };
    Command::new(spec.program)
        .args(spec.args)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_and_shell_actions_build_distinct_process_specs() {
        let direct = command_spec(&Action::Exec {
            command: String::from(r"C:\Program Files\Editor\editor"),
            args: vec![String::from("project folder")],
        })
        .unwrap();
        #[cfg(windows)]
        assert_eq!(direct.program, r"C:\Program Files\Editor\editor.exe");
        #[cfg(not(windows))]
        assert_eq!(direct.program, r"C:\Program Files\Editor\editor");
        assert_eq!(direct.args, vec!["project folder"]);

        let shell = command_spec(&Action::Shell {
            command: String::from("git"),
            args: vec![String::from("status")],
        })
        .unwrap();
        assert_eq!(shell.program, "cmd.exe");
        assert_eq!(
            shell.args,
            vec!["/c", "start", "", "cmd.exe", "/k", "git", "status"]
        );

        let url = command_spec(&Action::Url {
            target: String::from("https://example.com"),
        });
        assert!(url.is_none());
    }

    #[test]
    fn exec_program_preserves_explicit_extensions() {
        assert_eq!(exec_program("notepad.exe"), "notepad.exe");
        #[cfg(windows)]
        assert_eq!(exec_program("notepad"), "notepad.exe");
        #[cfg(not(windows))]
        assert_eq!(exec_program("notepad"), "notepad");
    }
}
