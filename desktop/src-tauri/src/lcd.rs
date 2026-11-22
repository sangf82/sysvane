use std::path::PathBuf;

/// Largest preview accepted. The core writes about 10 to 20 KB.
const MAX: u64 = 512 * 1024;

/// The LCD preview the core writes about once a second, as raw JPEG bytes. One fixed file and read only:
/// the webview names no path, so this reads nothing else.
#[tauri::command]
pub fn lcd_preview() -> Result<tauri::ipc::Response, String> {
    let base = std::env::var_os("ProgramData")
        .map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from);
    let path = base.join("SysVane").join("lcd").join("preview.jpg");
    let len = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
    if len > MAX {
        return Err("preview is too large".into());
    }
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return Err("preview is not a JPEG".into());
    }
    Ok(tauri::ipc::Response::new(bytes))
}

/// Opens the system file dialog for a background image and returns the chosen path, or `None` if cancelled. The dialog is the
/// only place a path comes from; the core still opens the file itself and checks it.
#[tauri::command]
pub async fn lcd_pick_image(
    app: tauri::AppHandle,
    picked: tauri::State<'_, Picked>,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let file = app
        .dialog()
        .file()
        .add_filter("Image", &["png", "jpg", "jpeg", "gif"])
        .blocking_pick_file();
    let Some(path) = file.and_then(|f| f.into_path().ok()) else {
        return Ok(None);
    };
    *picked.0.lock().map_err(|e| e.to_string())? = Some(path.clone());
    Ok(Some(path.to_string_lossy().into_owned()))
}

/// The file the user picked in the dialog. The webview never names a path: it can only read back this one, once picked.
#[derive(Default)]
pub struct Picked(std::sync::Mutex<Option<PathBuf>>);

/// Largest background image, as the core's own limit.
const MAX_IMAGE: u64 = 8 * 1024 * 1024;

/// The bytes of the image picked by `lcd_pick_image`, for the editor that fits it to the panel.
#[tauri::command]
pub fn lcd_picked_image(picked: tauri::State<Picked>) -> Result<tauri::ipc::Response, String> {
    let path = picked
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .clone()
        .ok_or("no image picked")?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if !matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg")) {
        return Err("not a png or jpg".into());
    }
    if std::fs::metadata(&path).map_err(|e| e.to_string())?.len() > MAX_IMAGE {
        return Err("image is larger than 8 MB".into());
    }
    Ok(tauri::ipc::Response::new(
        std::fs::read(&path).map_err(|e| e.to_string())?,
    ))
}

static STAGED: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Removes any staged JPEG temp file from a previous crop or upload.
pub fn cleanup_staged() {
    if let Ok(mut guard) = STAGED.lock()
        && let Some(prev) = guard.take()
    {
        let _ = std::fs::remove_file(prev);
    }
}

/// Writes the fitted 1600x720 JPEG the editor made to a new temp file and returns its path, for the core to import.
#[tauri::command]
pub fn lcd_stage_image(request: tauri::ipc::Request<'_>) -> Result<String, String> {
    use std::io::Write;
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("expected image bytes".into());
    };
    if bytes.len() as u64 > MAX_IMAGE || !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err("not a JPEG".into());
    }
    cleanup_staged();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let path =
        std::env::temp_dir().join(format!("sysvane-lcd-bg-{}-{nanos}.jpg", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    if let Ok(mut guard) = STAGED.lock() {
        *guard = Some(path.clone());
    }
    Ok(path.to_string_lossy().into_owned())
}
