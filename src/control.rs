use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender, SyncSender},
    thread,
};

use crate::layout::{TabAppearance, TabIcon};

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    Ping,
    GroupCreate {
        title: String,
        icon: Option<String>,
    },
    TabCreate {
        cwd: PathBuf,
        title: Option<String>,
        icon: Option<String>,
        group: Option<usize>,
        no_focus: bool,
    },
    List,
    TabSet {
        tab: usize,
        title: Option<String>,
        icon: Option<String>,
    },
    TabFocus {
        tab: usize,
    },
    TabMove {
        tab: usize,
        group: Option<usize>,
    },
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Reply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Reply {
    pub fn success(result: impl Serialize) -> Self {
        Self {
            ok: true,
            result: serde_json::to_value(result).ok(),
            error: None,
        }
    }
    pub fn failure(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            result: None,
            error: Some(error.into()),
        }
    }
}

pub struct Request {
    pub command: Command,
    pub reply: SyncSender<Reply>,
}

pub struct Endpoint {
    pub receiver: Receiver<Request>,
    path: PathBuf,
    stop: Sender<()>,
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        let _ = fs::remove_file(&self.path);
    }
}

impl Endpoint {
    pub fn start() -> Option<Self> {
        let directory = crate::appearance::config_directory().ok()?;
        fs::create_dir_all(&directory).ok()?;
        let path = directory.join("control.sock");
        if UnixStream::connect(&path).is_ok() {
            return None;
        }
        if let Ok(metadata) = fs::symlink_metadata(&path) {
            use std::os::unix::fs::FileTypeExt;
            if !metadata.file_type().is_socket() {
                return None;
            }
            let _ = fs::remove_file(&path);
        }
        let listener = UnixListener::bind(&path).ok()?;
        listener.set_nonblocking(true).ok()?;
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).ok()?;
        let (sender, receiver) = mpsc::channel::<Request>();
        let (stop, stopped) = mpsc::channel::<()>();
        thread::Builder::new()
            .name("monoterm-control".into())
            .spawn(move || {
                loop {
                    if stopped.try_recv().is_ok() {
                        break;
                    }
                    let connection = match listener.accept() {
                        Ok((connection, _)) => connection,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(std::time::Duration::from_millis(40));
                            continue;
                        }
                        Err(_) => break,
                    };
                    let _ = connection.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    let _ = connection.set_write_timeout(Some(std::time::Duration::from_secs(5)));
                    if let Some((command, mut stream)) = read_command(connection) {
                        let (reply, result) = mpsc::sync_channel(1);
                        if sender.send(Request { command, reply }).is_ok() {
                            if let Ok(response) = result.recv() {
                                if let Ok(mut bytes) = serde_json::to_vec(&response) {
                                    bytes.push(b'\n');
                                    let _ = stream.write_all(&bytes);
                                }
                            }
                        }
                    }
                }
            })
            .ok()?;
        Some(Self {
            receiver,
            path,
            stop,
        })
    }
}

fn read_command(stream: UnixStream) -> Option<(Command, UnixStream)> {
    let mut line = String::new();
    BufReader::new(stream.try_clone().ok()?)
        .read_line(&mut line)
        .ok()?;
    Some((serde_json::from_str(&line).ok()?, stream))
}

pub fn client(command: Command) -> Result<(), String> {
    let path = crate::appearance::config_directory()
        .map_err(|e| e.to_string())?
        .join("control.sock");
    let mut stream = UnixStream::connect(path)
        .map_err(|_| "Could not reach MonoTerm. Open the app first and try again.".to_string())?;
    serde_json::to_writer(&mut stream, &command).map_err(|e| e.to_string())?;
    stream.write_all(b"\n").map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let reply: Reply =
        serde_json::from_str(&line).map_err(|e| format!("Invalid MonoTerm response: {e}"))?;
    if !reply.ok {
        return Err(reply
            .error
            .unwrap_or_else(|| "MonoTerm command failed".into()));
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&reply.result).unwrap_or_default()
    );
    Ok(())
}

const COMMANDS: &[(&str, &str, &str, &str)] = &[
    (
        "group",
        "create",
        "--title <组名> [--icon <图标>]",
        "创建分组并返回 group_id。默认图标为 folder。",
    ),
    (
        "tab",
        "create",
        "[--group <组ID>] [--cwd <绝对目录>] [--title <名称>] [--icon <图标>] [--no-focus]",
        "创建标签并返回 tab_id 和 pane_id。省略目录时使用调用者的工作目录，省略分组时创建独立标签。--no-focus 在后台创建。",
    ),
    (
        "tab",
        "list",
        "",
        "列出分组和标签，包含 ID、标题、图标、选中状态和活动窗格的目录。",
    ),
    (
        "tab",
        "set",
        "--tab <标签ID> [--title <名称>] [--icon <图标>]",
        "修改指定标签的名称或图标。空标题恢复自动名称，--icon auto 恢复自动图标。",
    ),
    (
        "tab",
        "focus",
        "--tab <标签ID>",
        "切换到指定标签并返回 tab_id 和活动窗格的 pane_id。",
    ),
    (
        "tab",
        "move",
        "--tab <标签ID> --group <组ID|none>",
        "将已有标签移入分组。--group none 将标签移出分组。",
    ),
];

fn show_help(topic: &[String]) -> Result<(), String> {
    if topic.is_empty() {
        println!(
            "用法：monoterm [目录]\n      monoterm <group|tab> <子命令> [选项]\n\n\
            monoterm .     在新标签打开当前目录，也可传相对或绝对路径。\n\
            monoterm group 管理标签分组\nmonoterm tab   管理本地标签\n\n\
            运行 monoterm tab --help 或 monoterm group --help 查看命令和示例。\n\
            每个子命令都支持 --help 和 -h。"
        );
        return Ok(());
    }
    let group = topic[0].as_str();
    let mut found = false;
    let mut icons = false;
    for &(family, name, options, description) in COMMANDS {
        if family == group && topic.len() <= 2 && topic.get(1).is_none_or(|sub| sub == name) {
            println!("monoterm {family} {name} {options} [--json]\n  {description}");
            found = true;
            icons |= options.contains("--icon");
        }
    }
    if !found {
        return Err("未知命令。运行 monoterm --help 查看用法。".into());
    }
    println!("\n管理命令需要先打开 MonoTerm 主窗口。默认输出 JSON，ID 取自创建结果或 tab list。");
    if icons {
        let names = TabIcon::ALL.map(|icon| icon.name()).join("、");
        println!("可选图标：{names}、auto。");
    }
    if topic.len() == 1 || topic[1] == "create" {
        println!(
            "\n示例：\n  monoterm group create --title '支付项目' --icon folder\n  \
            monoterm tab create --group 12 --cwd \"$HOME/Projects/payment\" --title '支付后端' --icon server --no-focus\n  \
            请将 12 替换为上一步返回的 group_id，目录替换为已有的项目目录。"
        );
    }
    Ok(())
}

pub fn cli(args: &[String]) -> Result<(), String> {
    if let Some((first, topic)) = args.split_first()
        && first == "help"
    {
        return show_help(topic);
    }
    if let Some((flag, topic)) = args.split_last()
        && matches!(flag.as_str(), "--help" | "-h")
        && topic.len() <= 2
    {
        return show_help(topic);
    }
    let [group, subcommand, rest @ ..] = args else {
        return show_help(args);
    };
    let mut title = None;
    let mut icon = None;
    let mut cwd = None;
    let mut tab = None;
    let mut group_id = None;
    let mut no_focus = false;
    let mut clear_group = false;
    let mut index = 0;
    while index < rest.len() {
        match rest[index].as_str() {
            "--title" | "--icon" | "--cwd" | "--tab" | "--group" => {
                let option = rest[index].as_str();
                let value = rest
                    .get(index + 1)
                    .ok_or_else(|| format!("{option} requires a value"))?;
                match option {
                    "--title" => title = Some(value.clone()),
                    "--icon" => icon = Some(value.clone()),
                    "--cwd" => cwd = Some(PathBuf::from(value)),
                    "--tab" => tab = Some(value.parse().map_err(|_| "tab ID must be a number")?),
                    "--group" if value == "none" => clear_group = true,
                    "--group" => {
                        group_id = Some(value.parse().map_err(|_| "group ID must be a number")?)
                    }
                    _ => {}
                }
                index += 2;
            }
            "--no-focus" => {
                no_focus = true;
                index += 1;
            }
            "--json" => {
                index += 1;
            }
            unknown => return Err(format!("Unknown option: {unknown}")),
        }
    }
    let command = match (group.as_str(), subcommand.as_str()) {
        ("group", "create") => Command::GroupCreate {
            title: title.ok_or("--title is required")?,
            icon,
        },
        ("tab", "create") => Command::TabCreate {
            cwd: cwd.unwrap_or(std::env::current_dir().map_err(|e| e.to_string())?),
            title,
            icon,
            group: if clear_group { None } else { group_id },
            no_focus,
        },
        ("tab", "list") => Command::List,
        ("tab", "set") => Command::TabSet {
            tab: tab.ok_or("--tab is required")?,
            title,
            icon,
        },
        ("tab", "focus") => Command::TabFocus {
            tab: tab.ok_or("--tab is required")?,
        },
        ("tab", "move") => Command::TabMove {
            tab: tab.ok_or("--tab is required")?,
            group: if clear_group { None } else { group_id },
        },
        _ => return Err("Usage: monoterm group create | tab create|list|set|focus|move".into()),
    };
    client(command)
}

pub fn appearance(title: Option<String>, icon: Option<String>) -> Result<TabAppearance, String> {
    let icon = icon
        .filter(|name| name != "auto")
        .map(|name| {
            TabIcon::ALL
                .into_iter()
                .find(|icon| icon.name() == name)
                .ok_or_else(|| {
                    format!(
                        "Unknown icon '{name}'. Use 'auto' or one of: {}",
                        TabIcon::ALL
                            .iter()
                            .map(|i| i.name())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })
        })
        .transpose()?;
    Ok(TabAppearance::new(title.as_deref().unwrap_or(""), icon))
}
