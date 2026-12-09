//! Opening a file in the user's own editor (`e` in the app; close-the-loop step 4).
//!
//! Concede isn't a full editor yet, so `e` hands the selected file and line to one:
//! `$CONCEDE_EDITOR` when set (a template such as `code -g {file}:{line}` or
//! `rider --line {line} {file}`), else VS Code when `code` is on PATH, else whatever the
//! operating system opens the file with (no line then). Building the command is pure and
//! tested; [`open_in_editor`] spawns it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The environment variable holding the editor template.
pub const EDITOR_VAR: &str = "CONCEDE_EDITOR";

/// A program and its arguments, ready to spawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorCommand {
    pub program: String,
    pub args: Vec<String>,
}

/// The command that opens `file` at `line` (1-based; `None` means the top).
///
/// `template` is `$CONCEDE_EDITOR`: split on whitespace (double quotes group words), with
/// `{file}` and `{line}` replaced in every word; when it names no `{file}`, the file is
/// added at the end. Without a template, `code` (the path VS Code's launcher was found at,
/// if any) gets `-g file:line`; without that, the platform's opener gets the file.
pub fn editor_command(
    template: Option<&str>,
    code: Option<&Path>,
    file: &Path,
    line: Option<u32>,
) -> EditorCommand {
    let file_text = file.display().to_string();
    let line_text = line.unwrap_or(1).max(1).to_string();
    if let Some(template) = template.filter(|t| !t.trim().is_empty()) {
        let mut words = split_words(template);
        let names_file = words.iter().any(|w| w.contains("{file}"));
        for word in &mut words {
            *word = word
                .replace("{file}", &file_text)
                .replace("{line}", &line_text);
        }
        if !names_file {
            words.push(file_text);
        }
        let program = words.remove(0);
        return EditorCommand {
            program,
            args: words,
        };
    }
    if let Some(code) = code {
        return EditorCommand {
            program: code.display().to_string(),
            args: vec!["-g".to_owned(), format!("{file_text}:{line_text}")],
        };
    }
    let (program, mut args) = if cfg!(windows) {
        // Explorer opens a file with its default app (and returns at once).
        ("explorer", Vec::new())
    } else if cfg!(target_os = "macos") {
        ("open", Vec::new())
    } else {
        ("xdg-open", Vec::new())
    };
    args.push(file_text);
    EditorCommand {
        program: program.to_owned(),
        args,
    }
}

/// Split a template into words on whitespace; double quotes keep spaces inside a word
/// (`"C:\Program Files\Editor\ed.exe" {file}`) and are dropped.
fn split_words(template: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in template.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

/// Where VS Code's `code` launcher is on PATH, if it is (`code.cmd` on Windows).
pub fn find_code() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let extensions: &[&str] = if cfg!(windows) {
        &["exe", "cmd", "bat"]
    } else {
        &[]
    };
    std::env::split_paths(&path).find_map(|dir| {
        if extensions.is_empty() {
            Some(dir.join("code")).filter(|p| p.is_file())
        } else {
            extensions
                .iter()
                .map(|ext| dir.join(format!("code.{ext}")))
                .find(|p| p.is_file())
        }
    })
}

/// Open `file` (absolute) at `line` in the user's editor, as [`editor_command`] decides
/// from `$CONCEDE_EDITOR` and PATH. Returns once the editor has started; a thread waits
/// for it so it leaves no zombie behind. Looks at PATH and starts a process: not on a UI
/// thread.
pub fn open_in_editor(file: &Path, line: Option<u32>) -> std::io::Result<EditorCommand> {
    // The editor may resolve a relative path against another folder (a running VS Code
    // window's): hand it an absolute one.
    let file = std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf());
    let file = file.as_path();
    let template = std::env::var(EDITOR_VAR).ok();
    let code = if template.is_some() {
        None
    } else {
        find_code()
    };
    let command = editor_command(template.as_deref(), code.as_deref(), file, line);
    let mut child = Command::new(&command.program)
        .args(&command.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(command: &EditorCommand) -> Vec<&str> {
        std::iter::once(command.program.as_str())
            .chain(command.args.iter().map(String::as_str))
            .collect()
    }

    #[test]
    fn a_template_gets_the_file_and_line() {
        let file = Path::new("/repo/src/Order.cs");
        let cmd = editor_command(Some("code -g {file}:{line}"), None, file, Some(42));
        assert_eq!(words(&cmd), ["code", "-g", "/repo/src/Order.cs:42"]);

        let cmd = editor_command(Some("rider --line {line} {file}"), None, file, None);
        assert_eq!(words(&cmd), ["rider", "--line", "1", "/repo/src/Order.cs"]);

        // No {file}: it goes at the end.
        let cmd = editor_command(Some("  subl  "), None, file, Some(3));
        assert_eq!(words(&cmd), ["subl", "/repo/src/Order.cs"]);
    }

    #[test]
    fn quotes_keep_spaces_in_a_word() {
        let file = Path::new("C:/My Repo/A.cs");
        let cmd = editor_command(
            Some(r#""C:\Program Files\Ed\ed.exe" "{file}" -n{line}"#),
            None,
            file,
            Some(7),
        );
        assert_eq!(
            words(&cmd),
            [r"C:\Program Files\Ed\ed.exe", "C:/My Repo/A.cs", "-n7"]
        );
    }

    #[test]
    fn without_a_template_code_then_the_os_opener() {
        let file = Path::new("/repo/A.cs");
        let code = Path::new("/usr/bin/code");
        let cmd = editor_command(None, Some(code), file, Some(9));
        assert_eq!(words(&cmd), ["/usr/bin/code", "-g", "/repo/A.cs:9"]);
        // A blank template counts as none.
        let cmd = editor_command(Some(" "), Some(code), file, None);
        assert_eq!(words(&cmd), ["/usr/bin/code", "-g", "/repo/A.cs:1"]);

        let cmd = editor_command(None, None, file, Some(9));
        assert_eq!(cmd.args, ["/repo/A.cs"], "no line for the OS opener");
        assert!(["explorer", "open", "xdg-open"].contains(&cmd.program.as_str()));
    }
}
