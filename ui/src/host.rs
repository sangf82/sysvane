//! What the window asks of Windows: the React UI's `lib/host.ts` minus what needs the core or a
//! shell window. Paths go to the program as one argument, never through a shell.
//! To show a file in Explorer, call `cx.reveal_path`.

use crate::i18n::t;
use gpui_kit::*;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const REPARSE_POINT: u32 = 0x400;
const IMAGES: [&str; 4] = ["png", "jpg", "jpeg", "gif"];

fn env_dir(name: &str, fallback: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from(fallback), PathBuf::from)
}

fn real_dir(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() && m.file_attributes() & REPARSE_POINT == 0 => Ok(()),
        _ => Err(t("The log folder is missing or is not a regular folder.").into()),
    }
}

/// Opens the core's log folder in Explorer. A link in its place is refused.
#[allow(dead_code)] // For the Settings page.
pub fn open_log_folder(admin: bool) -> Result<(), String> {
    // `admin` is `Host.admin`: a core without rights keeps its data under the user.
    let data = sysvane_wire::data_dir(admin);
    real_dir(&data)?;
    let logs = data.join("logs");
    real_dir(&logs)?;
    Command::new(env_dir("SystemRoot", r"C:\Windows").join("explorer.exe"))
        .arg(logs)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

fn is_image(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| IMAGES.iter().any(|i| e.eq_ignore_ascii_case(i)))
}

/// The system file dialog for a background image. `None` when cancelled or not an image:
/// GPUI's dialog has no file type filter.
#[allow(dead_code)] // For the Cooler LCD page.
pub fn pick_image(cx: &mut App) -> Task<Option<PathBuf>> {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    cx.spawn(async move |_| {
        let picked = paths.await.ok()?.ok()??;
        picked.into_iter().next().filter(|p| is_image(p))
    })
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI exports its own `test` macro.
    use super::is_image;
    use std::path::Path;

    #[test]
    fn only_image_files_are_accepted() {
        assert!(is_image(Path::new(r"C:\a b\x.JPG")));
        assert!(!is_image(Path::new(r"C:\x.exe")));
        assert!(!is_image(Path::new(r"C:\png")));
    }
}
