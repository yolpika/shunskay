use crate::config::{Action, CommandItem};
use std::{
    collections::{BTreeSet, HashMap},
    process::Command,
};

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

pub(crate) fn execute(
    item: &CommandItem,
    parameters: &HashMap<String, String>,
) -> Result<(), String> {
    if let Action::Url { target } = &item.action {
        return open_url(&substitute_url(target, parameters)?);
    }
    if !parameters.is_empty() {
        return Err("parameters are currently supported only for URL actions".to_string());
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

fn substitute_url(target: &str, parameters: &HashMap<String, String>) -> Result<String, String> {
    let mut result = String::new();
    let mut remainder = target;
    let mut used_parameters = BTreeSet::new();

    while let Some(index) = remainder.find(['{', '}']) {
        result.push_str(&remainder[..index]);
        if remainder.as_bytes()[index] == b'}' {
            return Err("URL template contains an unmatched '}'".to_string());
        }

        let placeholder_start = index + 1;
        let Some(relative_end) = remainder[placeholder_start..].find('}') else {
            return Err("URL template contains an unclosed placeholder".to_string());
        };
        let placeholder_end = placeholder_start + relative_end;
        let name = &remainder[placeholder_start..placeholder_end];
        if name.contains('{') || !valid_parameter_name(name) {
            return Err(format!("URL template has invalid placeholder '{{{name}}}'"));
        }
        let Some(value) = parameters.get(name) else {
            return Err(format!("missing required parameter '{name}'"));
        };
        result.push_str(&encode_url_component(value));
        used_parameters.insert(name);
        remainder = &remainder[placeholder_end + 1..];
    }
    result.push_str(remainder);

    if let Some(name) = parameters
        .keys()
        .find(|name| !used_parameters.contains(name.as_str()))
    {
        return Err(format!("unknown parameter '{name}' for this URL"));
    }

    Ok(result)
}

fn valid_parameter_name(name: &str) -> bool {
    let mut characters = name.chars();
    matches!(characters.next(), Some(first) if first.is_ascii_alphabetic() || first == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn encode_url_component(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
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

    #[test]
    fn url_placeholders_are_substituted_and_component_encoded() {
        let parameters = HashMap::from([
            ("workId".to_string(), "16818093077558822670".to_string()),
            ("episodeId".to_string(), "11054822668753412302".to_string()),
            ("paragraph".to_string(), "222".to_string()),
        ]);
        assert_eq!(
            substitute_url(
                "https://example.com/works/{workId}/episodes/{episodeId}#p{paragraph}",
                &parameters
            )
            .unwrap(),
            "https://example.com/works/16818093077558822670/episodes/11054822668753412302#p222"
        );

        let encoded = encode_url_component("a/b & c#日");
        assert_eq!(encoded, "a%2Fb%20%26%20c%23%E6%97%A5");
    }

    #[test]
    fn url_placeholders_require_all_and_only_declared_parameters() {
        let missing = substitute_url("https://example.com/{pid}", &HashMap::new()).unwrap_err();
        assert!(missing.contains("missing required parameter 'pid'"));

        let unknown = substitute_url(
            "https://example.com/{pid}",
            &HashMap::from([
                ("pid".to_string(), "1".to_string()),
                ("other".to_string(), "2".to_string()),
            ]),
        )
        .unwrap_err();
        assert!(unknown.contains("unknown parameter 'other'"));

        assert!(substitute_url("https://example.com/{pid", &HashMap::new())
            .unwrap_err()
            .contains("unclosed placeholder"));
    }
}
