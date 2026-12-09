use crate::{ApplicationState, locale::Language};
use gpui::{App, PromptLevel};
use std::{
    fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

fn install(launcher: &Path, bin: &Path) -> io::Result<()> {
    let metadata = fs::metadata(launcher)?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(io::Error::other("CLI launcher is not executable"));
    }
    fs::create_dir_all(bin)?;
    let destination = bin.join("monoterm");
    match symlink(launcher, &destination) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let previous = fs::read_link(&destination).map_err(|_| error)?;
            if previous == launcher {
                return Ok(());
            }
            if !previous.ends_with("MonoTerm · ONES.app/Contents/Resources/monoterm") {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    destination.display().to_string(),
                ));
            }
            let replacement = bin.join(format!(".monoterm-install-{}", std::process::id()));
            symlink(launcher, &replacement)?;
            let result = fs::rename(&replacement, &destination);
            if result.is_err() {
                let _ = fs::remove_file(replacement);
            }
            result
        }
        result => result,
    }
}

pub(crate) fn from_menu(cx: &mut App) {
    let language = cx.global::<ApplicationState>().terminal.read(cx).language;
    let result = (|| {
        let home =
            std::env::home_dir().ok_or_else(|| io::Error::other("Home directory unavailable"))?;
        let bin = home.join(".local/bin");
        let executable = std::env::current_exe()?;
        let contents = executable
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| io::Error::other("App bundle unavailable"))?;
        install(&contents.join("Resources/monoterm"), &bin)
    })();
    let (level, title, detail) = match result {
        Ok(()) => (PromptLevel::Info, language.text("monoterm CLI installed"), match language {
            Language::Chinese => "已安装到 ~/.local/bin/monoterm。运行 monoterm . 即可打开当前目录。如果 shell 找不到命令，请将 ~/.local/bin 加入 PATH。",
            Language::English => "Installed to ~/.local/bin/monoterm. Run monoterm . to open the current directory. If your shell cannot find the command, add ~/.local/bin to PATH.",
        }.to_string()),
        Err(error) => (PromptLevel::Warning, language.text("Could not install monoterm CLI"), error.to_string()),
    };
    if let Some(handle) = cx
        .active_window()
        .or_else(|| cx.windows().into_iter().next())
    {
        let _ = handle.update(cx, |_, window, cx| {
            drop(window.prompt(level, title, Some(&detail), &["OK"], cx));
        });
    } else {
        let _ = std::process::Command::new("/usr/bin/osascript")
            .args(["-e", "on run argv", "-e", "display dialog (item 2 of argv) with title (item 1 of argv) buttons {\"OK\"} default button 1", "-e", "end run", "--", title, &detail])
            .spawn();
    }
}
