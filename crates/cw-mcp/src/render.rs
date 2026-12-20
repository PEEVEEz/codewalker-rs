//! `render`: pictures through the CodeWalker RS app itself. The app is started with
//! `--render <json>` (no window): it draws the model viewer or the world view with its own
//! renderer and settings into a PNG, which is returned scaled down as a JPEG.

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

/// The app binary: `CW_APP`, else `codewalker(.exe)` next to this server.
fn app_path() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("CW_APP") {
        return Ok(PathBuf::from(p));
    }
    let exe = std::env::current_exe()?;
    let name = if cfg!(windows) {
        "codewalker.exe"
    } else {
        "codewalker"
    };
    let p = exe.with_file_name(name);
    if !p.is_file() {
        bail!(
            "{} not found: build the app next to cw-mcp (cargo build --release -p codewalker) or set CW_APP",
            p.display()
        );
    }
    Ok(p)
}

/// Run the app with a render request; its JSON reply.
pub fn run_app(request: &Value, timeout: Duration) -> Result<Value> {
    let app = app_path()?;
    let mut cmd = Command::new(&app);
    cmd.arg("--render").arg(request.to_string());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {}", app.display()))?;
    let start = std::time::Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            bail!("the render took longer than {} s", timeout.as_secs());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let out = child.wait_with_output()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let last = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("");
        bail!("render failed: {last}");
    }
    let line = stdout
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .ok_or_else(|| anyhow!("the app printed no result"))?;
    Ok(serde_json::from_str(line)?)
}

/// The PNG at `path` scaled to fit `max` pixels and encoded as JPEG (small enough for a chat).
pub fn preview_jpeg(path: &std::path::Path, max: u32) -> Result<Vec<u8>> {
    let img = image::open(path).with_context(|| format!("reading {}", path.display()))?;
    let img = if img.width() > max || img.height() > max {
        img.resize(max, max, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let mut out = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&img.to_rgb8())?;
    Ok(out.into_inner())
}

/// A default output file in the temp folder.
pub fn default_out(label: &str) -> PathBuf {
    let safe: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    std::env::temp_dir()
        .join("cw-mcp-renders")
        .join(format!("{safe}_{stamp}.png"))
}

/// The request for a world render looking at `target`.
pub fn world_request(target: [f32; 3], common: &Value) -> Value {
    let mut v = common.clone();
    v["mode"] = json!("world");
    v["target"] = json!(target);
    v
}
