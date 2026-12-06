use crate::config::{Action, CommandItem};
use std::process::Command;

struct CommandSpec {
    program: String,
    args: Vec<String>,
}

fn command_spec(action: &Action) -> CommandSpec {
    match action {
        Action::Url { target } => CommandSpec {
            program: String::from("rundll32.dll"),
            args: vec![String::from("url.dll,FileProtocolHandler"), target.clone()],
        },
        Action::Exec { command, args } => CommandSpec {
            program: command.clone(),
            args: args.clone(),
        },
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
            CommandSpec {
                program: String::from("cmd.exe"),
                args: command_args,
            }
        }
    }
}

pub(crate) fn execute(item: &CommandItem) -> Result<(), String> {
    let spec = command_spec(&item.action);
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
    fn action_types_build_distinct_process_specs() {
        let direct = command_spec(&Action::Exec {
            command: String::from(r"C:\Program Files\Editor\editor.exe"),
            args: vec![String::from("project folder")],
        });
        assert_eq!(direct.program, r"C:\Program Files\Editor\editor.exe");
        assert_eq!(direct.args, vec!["project folder"]);

        let shell = command_spec(&Action::Shell {
            command: String::from("git"),
            args: vec![String::from("status")],
        });
        assert_eq!(shell.program, "cmd.exe");
        assert_eq!(
            shell.args,
            vec!["/c", "start", "", "cmd.exe", "/k", "git", "status"]
        );

        let url = command_spec(&Action::Url {
            target: String::from("https://example.com"),
        });
        assert_eq!(url.program, "rundll32.dll");
        assert_eq!(
            url.args,
            vec!["url.dll,FileProtocolHandler", "https://example.com"]
        );
    }
}
