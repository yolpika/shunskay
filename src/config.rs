use serde::Deserialize;
use serde_json::Value;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

const CONFIG_FILE_NAME: &str = "shunskay.conf";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommandItem {
    pub(crate) name: String,
    pub(crate) action: Action,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Url { target: String },
    Exec { command: String, args: Vec<String> },
    Shell { command: String, args: Vec<String> },
}

#[derive(Debug)]
pub(crate) struct Config {
    pub(crate) commands: Vec<CommandItem>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    commands: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCommand {
    name: String,
    #[serde(rename = "type")]
    action_type: String,
    target: Option<String>,
    command: Option<String>,
    args: Option<Vec<String>>,
}

fn parse_config(content: &str) -> Result<Config, String> {
    let raw_config: RawConfig =
        serde_json::from_str(content).map_err(|error| format!("invalid JSON: {error}"))?;
    let mut commands = Vec::new();

    for (index, value) in raw_config.commands.into_iter().enumerate() {
        let command = serde_json::from_value::<RawCommand>(value)
            .map_err(|error| format!("command {} is invalid: {error}", index + 1))?;

        let name = command.name.trim();
        if name.is_empty() {
            return Err(format!("command {} has an empty name", index + 1));
        }

        let action = match command.action_type.as_str() {
            "url" => {
                if command.command.is_some() || command.args.is_some() {
                    return Err(format!(
                        "command {} has fields not allowed for type 'url'",
                        index + 1
                    ));
                }
                let target = command
                    .target
                    .filter(|target| !target.trim().is_empty())
                    .ok_or_else(|| format!("command {} requires a non-empty target", index + 1))?;
                Action::Url { target }
            }
            "exec" | "shell" => {
                if command.target.is_some() {
                    return Err(format!(
                        "command {} has a target field not allowed for type '{}'",
                        index + 1,
                        command.action_type
                    ));
                }
                let command_name = command
                    .command
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| {
                        format!(
                            "command {} of type '{}' requires a non-empty command",
                            index + 1,
                            command.action_type
                        )
                    })?;
                let args = command.args.unwrap_or_default();
                if command.action_type == "exec" {
                    Action::Exec {
                        command: command_name,
                        args,
                    }
                } else {
                    Action::Shell {
                        command: command_name,
                        args,
                    }
                }
            }
            action_type => {
                return Err(format!(
                    "command {} has unsupported type '{action_type}'",
                    index + 1
                ))
            }
        };

        commands.push(CommandItem {
            name: name.to_string(),
            action,
        });
    }

    if commands.is_empty() {
        return Err("configuration contains no commands".to_string());
    }

    Ok(Config { commands })
}

fn config_candidates(
    executable: Option<&Path>,
    current_dir: Option<&Path>,
    home_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let paths = [
        executable
            .and_then(Path::parent)
            .map(|directory| directory.join(CONFIG_FILE_NAME)),
        current_dir.map(|directory| directory.join(CONFIG_FILE_NAME)),
        home_dir.map(|directory| directory.join(".shunskay").join(CONFIG_FILE_NAME)),
    ];

    for path in paths.into_iter().flatten() {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    }

    candidates
}

fn load_config(paths: impl IntoIterator<Item = PathBuf>) -> Result<Config, String> {
    let paths = paths.into_iter().collect::<Vec<_>>();
    for path in &paths {
        let content = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(format!("could not read {}: {error}", path.display()));
            }
        };

        return parse_config(&content).map_err(|error| format!("{}: {error}", path.display()));
    }

    if paths.is_empty() {
        return Err(format!(
            "could not determine where to look for {CONFIG_FILE_NAME}"
        ));
    }

    Err(format!(
        "{CONFIG_FILE_NAME} not found; searched: {}",
        paths
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

pub(crate) fn load_from_environment() -> Result<Config, String> {
    let executable = env::current_exe().ok();
    let current_dir = env::current_dir().ok();
    let home_dir = env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from);
    let candidates = config_candidates(
        executable.as_deref(),
        current_dir.as_deref(),
        home_dir.as_deref(),
    );
    load_config(candidates)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            for _ in 0..100 {
                let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
                let path =
                    env::temp_dir().join(format!("shunskay-test-{}-{id}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("could not create test directory: {error}"),
                }
            }
            panic!("could not create a unique test directory");
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!(
                    "could not remove test directory {}: {error}",
                    self.0.display()
                );
            }
        }
    }

    fn write_named_config(path: &Path, name: &str) {
        fs::write(
            path,
            format!(
                r#"{{"commands":[{{"name":"{name}","type":"url","target":"https://example.com"}}]}}"#
            ),
        )
        .unwrap();
    }

    #[test]
    fn config_paths_are_ordered_and_deduplicated() {
        let root = PathBuf::from(r"C:\test");
        let exe = root.join("bin").join("shunskay.exe");
        let cwd = root.join("bin");
        let home = root.join("home");

        assert_eq!(
            config_candidates(Some(&exe), Some(&cwd), Some(&home)),
            vec![
                root.join("bin").join(CONFIG_FILE_NAME),
                root.join("home").join(".shunskay").join(CONFIG_FILE_NAME),
            ]
        );
    }

    #[test]
    fn config_parser_parses_all_actions_and_defaults_action_args() {
        let content = r#"
        {
            "commands": [
                {"name":"Site","type":"url","target":"https://example.com"},
                {"name":"Notepad","type":"exec","command":"notepad"},
                {"name":"Git","type":"shell","command":"git"}
            ]
        }"#;

        let config = parse_config(content).unwrap();
        assert_eq!(config.commands.len(), 3);
        assert_eq!(
            config.commands[1].action,
            Action::Exec {
                command: "notepad".to_string(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            config.commands[2].action,
            Action::Shell {
                command: "git".to_string(),
                args: Vec::new(),
            }
        );
    }

    #[test]
    fn shunskay_conf_file_contains_json_configuration() {
        let root = TestDirectory::new();
        let path = root.0.join(CONFIG_FILE_NAME);
        write_named_config(&path, "Example");

        let config = load_config([path]).unwrap();
        assert_eq!(config.commands[0].name, "Example");
    }

    #[test]
    fn invalid_preferred_config_is_reported_instead_of_falling_through() {
        let root = TestDirectory::new();
        let exe_dir = root.0.join("exe");
        let current_dir = root.0.join("work");
        let home_dir = root.0.join("home");
        fs::create_dir_all(&exe_dir).unwrap();
        fs::create_dir_all(&current_dir).unwrap();
        fs::create_dir_all(&home_dir).unwrap();
        fs::write(exe_dir.join(CONFIG_FILE_NAME), "{bad json").unwrap();
        write_named_config(&current_dir.join(CONFIG_FILE_NAME), "Working directory");
        fs::create_dir_all(home_dir.join(".shunskay")).unwrap();
        write_named_config(
            &home_dir.join(".shunskay").join(CONFIG_FILE_NAME),
            "Home config",
        );

        let executable = exe_dir.join("shunskay.exe");
        let paths = config_candidates(Some(&executable), Some(&current_dir), Some(&home_dir));
        let error = load_config(paths).unwrap_err();

        assert!(error.contains(&exe_dir.join(CONFIG_FILE_NAME).display().to_string()));
        assert!(error.contains("invalid JSON"));
    }

    #[test]
    fn missing_config_is_reported_without_internal_defaults() {
        let root = TestDirectory::new();

        let error = load_config([root.0.join(CONFIG_FILE_NAME)]).unwrap_err();
        assert!(error.contains("shunskay.conf not found"));
    }

    #[test]
    fn invalid_command_schema_reports_the_command_and_cause() {
        let content = r#"{"commands":[{"name":"Open Google","type":"url"}]}"#;

        let error = parse_config(content).unwrap_err();
        assert!(error.contains("command 1"));
        assert!(error.contains("target"));
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let content = r#"{"commands":[],"unexpected":true}"#;

        let error = parse_config(content).unwrap_err();
        assert!(error.contains("unknown field"));
    }

    #[test]
    fn unsupported_action_types_and_empty_command_lists_are_rejected() {
        let unsupported = r#"{"commands":[{"name":"Bad","type":"other"}]}"#;
        let error = parse_config(unsupported).unwrap_err();
        assert!(error.contains("command 1"));
        assert!(error.contains("unsupported type 'other'"));

        let empty = r#"{"commands":[]}"#;
        assert!(parse_config(empty)
            .unwrap_err()
            .contains("configuration contains no commands"));
    }
}
