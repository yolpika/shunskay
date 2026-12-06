use serde::Deserialize;
use serde_json::Value;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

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
struct RawConfig {
    commands: Vec<Value>,
}

#[derive(Deserialize)]
struct RawCommand {
    name: String,
    #[serde(rename = "type")]
    action_type: String,
    target: Option<String>,
    command: Option<String>,
    args: Option<Vec<String>>,
}

pub(crate) struct ConfigLoad {
    pub(crate) config: Config,
    pub(crate) status_message: Option<String>,
}

impl Config {
    pub(crate) fn default_config() -> Self {
        Self {
            commands: vec![
                CommandItem {
                    name: String::from("Open Google"),
                    action: Action::Url {
                        target: String::from("https://www.google.com"),
                    },
                },
                CommandItem {
                    name: String::from("Git Status"),
                    action: Action::Shell {
                        command: String::from("git"),
                        args: vec![String::from("status")],
                    },
                },
            ],
        }
    }
}

fn status_message(warnings: &[String]) -> Option<String> {
    let first = warnings.first()?;
    let remaining = warnings.len() - 1;
    let suffix = if remaining == 0 {
        String::new()
    } else {
        format!(" (+{remaining} more)")
    };
    Some(format!("Config warning: {first}{suffix}"))
}

fn parse_config(content: &str) -> Result<(Config, Vec<String>), String> {
    let raw_config: RawConfig =
        serde_json::from_str(content).map_err(|error| format!("invalid JSON: {error}"))?;
    let mut commands = Vec::new();
    let mut warnings = Vec::new();

    for (index, value) in raw_config.commands.into_iter().enumerate() {
        let command = match serde_json::from_value::<RawCommand>(value) {
            Ok(command) => command,
            Err(error) => {
                warnings.push(format!("command {} skipped: {error}", index + 1));
                continue;
            }
        };

        let name = command.name.trim();
        if name.is_empty() {
            warnings.push(format!("command {} skipped: name is empty", index + 1));
            continue;
        }

        let action = match command.action_type.as_str() {
            "url" => match command.target.filter(|target| !target.trim().is_empty()) {
                Some(target) => Action::Url { target },
                None => {
                    warnings.push(format!(
                        "command {} skipped: URL action requires a target",
                        index + 1
                    ));
                    continue;
                }
            },
            "exec" => match command.command.filter(|value| !value.trim().is_empty()) {
                Some(command_name) => Action::Exec {
                    command: command_name,
                    args: command.args.unwrap_or_default(),
                },
                None => {
                    warnings.push(format!(
                        "command {} skipped: exec action requires a command",
                        index + 1
                    ));
                    continue;
                }
            },
            "shell" => match command.command.filter(|value| !value.trim().is_empty()) {
                Some(command_name) => Action::Shell {
                    command: command_name,
                    args: command.args.unwrap_or_default(),
                },
                None => {
                    warnings.push(format!(
                        "command {} skipped: shell action requires a command",
                        index + 1
                    ));
                    continue;
                }
            },
            action_type => {
                warnings.push(format!(
                    "command {} skipped: unsupported type '{action_type}'",
                    index + 1
                ));
                continue;
            }
        };

        commands.push(CommandItem {
            name: name.to_string(),
            action,
        });
    }

    if commands.is_empty() {
        let reason = if warnings.is_empty() {
            "configuration contains no commands".to_string()
        } else {
            format!("no valid commands ({})", warnings.join("; "))
        };
        return Err(reason);
    }

    Ok((Config { commands }, warnings))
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
            .map(|directory| directory.join("config.json")),
        current_dir.map(|directory| directory.join("config.json")),
        home_dir.map(|directory| directory.join(".shunskay").join("config.json")),
    ];

    for path in paths.into_iter().flatten() {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    }

    candidates
}

fn load_config(paths: impl IntoIterator<Item = PathBuf>) -> (Config, Vec<String>) {
    let mut warnings = Vec::new();

    for path in paths {
        let content = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                warnings.push(format!("{} could not be read: {error}", path.display()));
                continue;
            }
        };

        match parse_config(&content) {
            Ok((config, mut parse_warnings)) => {
                warnings.append(&mut parse_warnings);
                return (config, warnings);
            }
            Err(error) => warnings.push(format!("{}: {error}", path.display())),
        }
    }

    (Config::default_config(), warnings)
}

pub(crate) fn load_from_environment() -> ConfigLoad {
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
    let (config, warnings) = load_config(candidates);
    let status_message = status_message(&warnings);

    ConfigLoad {
        config,
        status_message,
    }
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
                root.join("bin").join("config.json"),
                root.join("home").join(".shunskay").join("config.json"),
            ]
        );
    }

    #[test]
    fn config_parser_skips_invalid_entries_and_defaults_action_args() {
        let content = r#"
        {
            "commands": [
                {"name":"Site","type":"url","target":"https://example.com"},
                {"name":"Notepad","type":"exec","command":"notepad"},
                {"name":"Git","type":"shell","command":"git"},
                {"name":"Bad type","type":"other"},
                {"name":"Missing URL","type":"url"},
                {"type":"exec","command":"git"}
            ]
        }"#;

        let (config, warnings) = parse_config(content).unwrap();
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
        assert_eq!(warnings.len(), 3);
    }

    #[test]
    fn malformed_preferred_config_falls_through_to_next_path() {
        let root = TestDirectory::new();
        let exe_dir = root.0.join("exe");
        let current_dir = root.0.join("work");
        let home_dir = root.0.join("home");
        fs::create_dir_all(&exe_dir).unwrap();
        fs::create_dir_all(&current_dir).unwrap();
        fs::create_dir_all(&home_dir).unwrap();
        fs::write(exe_dir.join("config.json"), "{bad json").unwrap();
        write_named_config(&current_dir.join("config.json"), "Working directory");
        fs::create_dir_all(home_dir.join(".shunskay")).unwrap();
        write_named_config(
            &home_dir.join(".shunskay").join("config.json"),
            "Home config",
        );

        let executable = exe_dir.join("shunskay.exe");
        let paths = config_candidates(Some(&executable), Some(&current_dir), Some(&home_dir));
        let (config, warnings) = load_config(paths);

        assert_eq!(config.commands[0].name, "Working directory");
        assert_eq!(warnings.len(), 1);
        assert!(status_message(&warnings).unwrap().contains("invalid JSON"));
    }

    #[test]
    fn missing_or_invalid_configs_fall_back_to_defaults() {
        let root = TestDirectory::new();
        let invalid_path = root.0.join("config.json");
        fs::write(&invalid_path, r#"{"commands":[]}"#).unwrap();

        let (config, warnings) = load_config([invalid_path]);
        assert_eq!(config.commands.len(), 2);
        assert!(status_message(&warnings).is_some());

        let (config, warnings) = load_config([root.0.join("missing.json")]);
        assert_eq!(config.commands.len(), 2);
        assert!(warnings.is_empty());
    }
}
