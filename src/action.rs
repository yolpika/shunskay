use crate::config::{Action, CommandItem};
use std::{
    collections::{BTreeSet, HashMap},
    process::{Command, Stdio},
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

#[derive(Debug)]
struct CommandSpec {
    program: String,
    args: Vec<String>,
    suppress_console_output: bool,
}

fn command_spec(
    action: &Action,
    parameters: &HashMap<String, String>,
) -> Result<Option<CommandSpec>, String> {
    match action {
        Action::Url { .. } => Ok(None),
        Action::Exec { command, args } => Ok(Some(CommandSpec {
            program: exec_program(command),
            args: substitute_exec_args(args, parameters)?,
            suppress_console_output: true,
        })),
        Action::Shell { command, args } => {
            if !parameters.is_empty() {
                return Err(
                    "parameters are currently supported only for URL and exec actions".to_string(),
                );
            }
            let mut command_args = vec![
                String::from("/c"),
                String::from("start"),
                String::new(),
                String::from("cmd.exe"),
                String::from("/k"),
                command.clone(),
            ];
            command_args.extend(args.iter().cloned());
            Ok(Some(CommandSpec {
                program: String::from("cmd.exe"),
                args: command_args,
                suppress_console_output: false,
            }))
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

    let Some(spec) = command_spec(&item.action, parameters)? else {
        return Err("no process is configured for this action".to_string());
    };

    let CommandSpec {
        program,
        args,
        suppress_console_output,
    } = spec;
    let mut process = Command::new(program);
    process.args(args);
    if suppress_console_output {
        process
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

            process.creation_flags(CREATE_NO_WINDOW);
        }
    }

    process
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

pub(crate) fn parameter_names(action: &Action) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    let mut collect = |template: &str, template_kind: &str| -> Result<(), String> {
        for part in parse_template(template, template_kind)? {
            if let TemplatePart::Parameter(name) = part {
                if !names.iter().any(|existing| existing == name) {
                    names.push(name.to_string());
                }
            }
        }
        Ok(())
    };

    match action {
        Action::Url { target } => collect(target, "URL template")?,
        Action::Exec { args, .. } => {
            for argument in args {
                collect(argument, "exec argument template")?;
            }
        }
        Action::Shell { .. } => {}
    }

    Ok(names)
}

fn substitute_url(target: &str, parameters: &HashMap<String, String>) -> Result<String, String> {
    let mut used_parameters = BTreeSet::new();
    let result = substitute_template(
        target,
        parameters,
        &mut used_parameters,
        "URL template",
        encode_url_component,
    )?;
    reject_unused_parameters(parameters, &used_parameters, "URL")?;
    Ok(result)
}

fn substitute_exec_args(
    args: &[String],
    parameters: &HashMap<String, String>,
) -> Result<Vec<String>, String> {
    let mut used_parameters = BTreeSet::new();
    let substituted_args = args
        .iter()
        .map(|argument| {
            substitute_template(
                argument,
                parameters,
                &mut used_parameters,
                "exec argument template",
                |value| value.to_string(),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    reject_unused_parameters(parameters, &used_parameters, "exec action")?;
    Ok(substituted_args)
}

enum TemplatePart<'a> {
    Literal(&'a str),
    Parameter(&'a str),
}

fn parse_template<'a>(
    template: &'a str,
    template_kind: &str,
) -> Result<Vec<TemplatePart<'a>>, String> {
    let mut parts = Vec::new();
    let mut remainder = template;
    while let Some(index) = remainder.find(['{', '}']) {
        if index > 0 {
            parts.push(TemplatePart::Literal(&remainder[..index]));
        }
        if remainder.as_bytes()[index] == b'}' {
            return Err(format!("{template_kind} contains an unmatched '}}'"));
        }

        let placeholder_start = index + 1;
        let Some(relative_end) = remainder[placeholder_start..].find('}') else {
            return Err(format!("{template_kind} contains an unclosed placeholder"));
        };
        let placeholder_end = placeholder_start + relative_end;
        let name = &remainder[placeholder_start..placeholder_end];
        if name.contains('{') || !valid_parameter_name(name) {
            return Err(format!(
                "{template_kind} has invalid placeholder '{{{name}}}'"
            ));
        }
        parts.push(TemplatePart::Parameter(name));
        remainder = &remainder[placeholder_end + 1..];
    }
    if !remainder.is_empty() {
        parts.push(TemplatePart::Literal(remainder));
    }

    Ok(parts)
}

fn substitute_template(
    template: &str,
    parameters: &HashMap<String, String>,
    used_parameters: &mut BTreeSet<String>,
    template_kind: &str,
    transform_value: fn(&str) -> String,
) -> Result<String, String> {
    let mut result = String::new();
    for part in parse_template(template, template_kind)? {
        match part {
            TemplatePart::Literal(text) => result.push_str(text),
            TemplatePart::Parameter(name) => {
                let Some(value) = parameters.get(name) else {
                    return Err(format!("missing required parameter '{name}'"));
                };
                result.push_str(&transform_value(value));
                used_parameters.insert(name.to_string());
            }
        }
    }

    Ok(result)
}

fn reject_unused_parameters(
    parameters: &HashMap<String, String>,
    used_parameters: &BTreeSet<String>,
    action_kind: &str,
) -> Result<(), String> {
    if let Some(name) = parameters
        .keys()
        .find(|name| !used_parameters.contains(name.as_str()))
    {
        return Err(format!("unknown parameter '{name}' for this {action_kind}"));
    }
    Ok(())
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
        let direct = command_spec(
            &Action::Exec {
                command: String::from(r"C:\Program Files\Editor\editor"),
                args: vec![String::from("project folder")],
            },
            &HashMap::new(),
        )
        .unwrap()
        .unwrap();
        #[cfg(windows)]
        assert_eq!(direct.program, r"C:\Program Files\Editor\editor.exe");
        #[cfg(not(windows))]
        assert_eq!(direct.program, r"C:\Program Files\Editor\editor");
        assert_eq!(direct.args, vec!["project folder"]);
        assert!(direct.suppress_console_output);

        let shell = command_spec(
            &Action::Shell {
                command: String::from("git"),
                args: vec![String::from("status")],
            },
            &HashMap::new(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(shell.program, "cmd.exe");
        assert_eq!(
            shell.args,
            vec!["/c", "start", "", "cmd.exe", "/k", "git", "status"]
        );
        assert!(!shell.suppress_console_output);

        let url = command_spec(
            &Action::Url {
                target: String::from("https://example.com"),
            },
            &HashMap::new(),
        )
        .unwrap();
        assert!(url.is_none());
    }

    #[test]
    fn exec_placeholders_preserve_argument_boundaries_and_raw_values() {
        let parameters = HashMap::from([
            (
                "path".to_string(),
                r"C:\My Data\folder & 100%\input.csv".to_string(),
            ),
            ("label".to_string(), "a value with spaces".to_string()),
        ]);
        assert_eq!(
            command_spec(
                &Action::Exec {
                    command: "python".to_string(),
                    args: vec![
                        "--input".to_string(),
                        "{path}".to_string(),
                        "--label={label}".to_string(),
                    ],
                },
                &parameters,
            )
            .unwrap()
            .unwrap()
            .args,
            vec![
                "--input",
                r"C:\My Data\folder & 100%\input.csv",
                "--label=a value with spaces"
            ]
        );
    }

    #[test]
    fn exec_placeholders_require_all_and_only_declared_parameters() {
        let missing = substitute_exec_args(&["{path}".to_string()], &HashMap::new()).unwrap_err();
        assert!(missing.contains("missing required parameter 'path'"));

        let unknown = substitute_exec_args(
            &["{path}".to_string()],
            &HashMap::from([
                ("path".to_string(), "input.csv".to_string()),
                ("other".to_string(), "unused".to_string()),
            ]),
        )
        .unwrap_err();
        assert!(unknown.contains("unknown parameter 'other' for this exec action"));
    }

    #[test]
    fn exec_placeholders_validate_template_syntax() {
        let unclosed = substitute_exec_args(&["{path".to_string()], &HashMap::new()).unwrap_err();
        assert!(unclosed.contains("unclosed placeholder"));

        let invalid =
            substitute_exec_args(&["{bad-name}".to_string()], &HashMap::new()).unwrap_err();
        assert!(invalid.contains("invalid placeholder"));
    }

    #[test]
    fn shell_actions_reject_parameters() {
        let error = command_spec(
            &Action::Shell {
                command: "git".to_string(),
                args: vec!["checkout".to_string(), "{branch}".to_string()],
            },
            &HashMap::from([("branch".to_string(), "main".to_string())]),
        )
        .unwrap_err();

        assert!(error.contains("only for URL and exec actions"));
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
