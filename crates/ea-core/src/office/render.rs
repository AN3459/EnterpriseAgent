use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use tokio::process::Command;
use url::Url;
use uuid::Uuid;

use super::{extension, package::Package};

pub const MAX_PAGES: usize = 6;
const TIMEOUT: Duration = Duration::from_secs(30);
static CONCURRENT_RENDERERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
static PREVIEW_LOCKS: [tokio::sync::Mutex<()>; 16] =
    [const { tokio::sync::Mutex::const_new(()) }; 16];

#[derive(Default)]
pub struct RenderRuntime {
    pub soffice: Option<PathBuf>,
    pub python: Option<PathBuf>,
    pub pdftoppm: Option<PathBuf>,
    pub pdfinfo: Option<PathBuf>,
    pub protected_dirs: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
pub struct Frame {
    pub page: u32,
    pub width: u32,
    pub height: u32,
    #[serde(skip)]
    pub path: PathBuf,
}

fn executable(path: &Path) -> bool {
    // Keep the virtualenv launcher path rather than dereferencing it to the system Python.
    path.is_absolute() && path.is_file()
}

pub fn office_python() -> Option<PathBuf> {
    std::env::var_os("EA_OFFICE_PYTHON")
        .map(PathBuf::from)
        .filter(|p| executable(p))
}

pub fn program(names: &[&str]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        names
            .iter()
            .map(|name| dir.join(name))
            .find(|p| executable(p))
    })
}

fn soffice() -> Option<PathBuf> {
    let configured = std::env::var_os("EA_SOFFICE_BIN")
        .map(PathBuf::from)
        .filter(|p| executable(p));
    let system = PathBuf::from("/Applications/LibreOffice.app/Contents/MacOS/soffice");
    let windows = PathBuf::from(r"C:\Program Files\LibreOffice\program\soffice.exe");
    configured
        .or_else(|| executable(&system).then_some(system))
        .or_else(|| program(&["soffice", "libreoffice", "soffice.exe"]))
        .or_else(|| executable(&windows).then_some(windows))
}

impl RenderRuntime {
    pub fn discover() -> Self {
        Self {
            soffice: soffice(),
            python: office_python(),
            pdftoppm: program(&["pdftoppm", "pdftoppm.exe"]),
            pdfinfo: program(&["pdfinfo", "pdfinfo.exe"]),
            protected_dirs: Vec::new(),
        }
    }

    pub async fn render(
        &self,
        input: &Path,
        output: &Path,
        pages: &[u32],
        dpi: u32,
    ) -> Result<Vec<Frame>> {
        ensure!(
            pages.len() <= MAX_PAGES && pages.iter().all(|n| *n > 0),
            "Provide up to six positive page numbers"
        );
        ensure!((96..=200).contains(&dpi), "DPI must be between 96 and 200");
        ensure!(
            self.python.is_some() || self.pdftoppm.is_some(),
            "No PDF rasterizer is available"
        );
        let _permit = CONCURRENT_RENDERERS.acquire().await?;
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        let is_pdf = extension(input) == "pdf";
        let pdf = if is_pdf {
            let local = root.join("source.pdf");
            tokio::fs::copy(input, &local).await?;
            local
        } else {
            self.convert(input, &root).await?
        };
        let frames = self.rasterize(&pdf, &root, pages, dpi).await?;
        tokio::fs::create_dir_all(output).await?;
        let mut frames_out = Vec::new();
        let id = Uuid::new_v4().simple().to_string();
        for page in frames {
            let temporary = root.join(format!("page_{page}.png"));
            let final_path = output.join(format!("{id}_page_{page}.png"));
            let mut frame = read_frame(&temporary, page)?;
            tokio::fs::copy(&temporary, &final_path).await?;
            frame.path = final_path;
            frames_out.push(frame);
        }
        Ok(frames_out)
    }

    /// Cache conversion separately from rasterization so turning a page does not launch LibreOffice.
    pub async fn cached_slide(&self, input: &Path, output: &Path, page: u32) -> Result<PathBuf> {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};

        let image = output.join(format!("slide_{page}.png"));
        if read_frame(&image, page).is_ok() {
            return Ok(image);
        }
        let key = BuildHasherDefault::<DefaultHasher>::default().hash_one(output) as usize
            % PREVIEW_LOCKS.len();
        let _cache_guard = PREVIEW_LOCKS[key].lock().await;
        if read_frame(&image, page).is_ok() {
            return Ok(image);
        }
        let _permit = CONCURRENT_RENDERERS.acquire().await?;
        tokio::fs::create_dir_all(output).await?;
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        let cached_pdf = output.join("document.pdf");
        let pdf = if cached_pdf.is_file() {
            let local = root.join("cached.pdf");
            tokio::fs::copy(&cached_pdf, &local).await?;
            local
        } else {
            let converted = self.convert(input, &root).await?;
            publish(&converted, &cached_pdf)?;
            converted
        };
        let pages = self.rasterize(&pdf, &root, &[page], 144).await?;
        ensure!(pages.contains(&page), "Slide page could not be rendered");
        let source = root.join(format!("page_{page}.png"));
        read_frame(&source, page)?;
        publish(&source, &image)?;
        Ok(image)
    }

    async fn convert(&self, input: &Path, temp: &Path) -> Result<PathBuf> {
        let soffice = self
            .soffice
            .as_deref()
            .context("LibreOffice is unavailable")?;
        let ext = extension(input);
        ensure!(
            matches!(ext.as_str(), "xlsx" | "xlsm" | "pptx"),
            "Unsupported Office render format"
        );
        let source = input.to_path_buf();
        tokio::task::spawn_blocking(move || check_external_content(&source)).await??;
        let profile = temp.join("lo-profile");
        let user_profile = profile.join("user");
        let profile_uri = Url::from_directory_path(&profile)
            .map_err(|_| anyhow::anyhow!("Invalid LibreOffice profile path"))?;
        tokio::fs::create_dir_all(&user_profile).await?;
        tokio::fs::write(user_profile.join("registrymodifications.xcu"),br#"<?xml version="1.0" encoding="UTF-8"?><oor:items xmlns:oor="http://openoffice.org/2001/registry"><item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="DisableMacrosExecution" oor:op="fuse"><value>true</value></prop><prop oor:name="MacroSecurityLevel" oor:op="fuse"><value>3</value></prop></item><item oor:path="/org.openoffice.Office.Calc/Content/Update"><prop oor:name="Link" oor:op="fuse"><value>2</value></prop></item></oor:items>"#).await?;
        let copy = temp.join(format!("source.{ext}"));
        tokio::fs::copy(input, &copy).await?;
        let mut cmd = command(soffice, temp, &self.protected_dirs);
        cmd.arg(format!("-env:UserInstallation={profile_uri}"))
            .args([
                "--headless",
                "--nologo",
                "--nofirststartwizard",
                "--norestore",
                "--convert-to",
                "pdf",
                "--outdir",
            ])
            .arg(temp)
            .arg(&copy);
        run(cmd, "LibreOffice").await?;
        let pdf = temp.join("source.pdf");
        let size = tokio::fs::metadata(&pdf).await?.len();
        ensure!(
            size > 0 && size < 128 * 1024 * 1024,
            "LibreOffice PDF is empty or too large"
        );
        Ok(pdf)
    }

    async fn rasterize(
        &self,
        pdf: &Path,
        temp: &Path,
        pages: &[u32],
        dpi: u32,
    ) -> Result<Vec<u32>> {
        if let Some(python) = &self.python {
            let mut cmd = command(python, temp, &self.protected_dirs);
            cmd.args(["-I", "-c", PYTHON_RASTER])
                .arg(pdf)
                .arg(temp)
                .arg(dpi.to_string())
                .args(pages.iter().map(u32::to_string));
            if let Ok(out) = run(cmd, "Python PDF preview").await {
                let frames = parse_pages(&out);
                if !frames.is_empty() {
                    return Ok(frames);
                }
            }
        }

        let pp = self
            .pdftoppm
            .as_deref()
            .context("No working PDF rasterizer is available")?;
        let mut count = None;
        if let Some(info) = &self.pdfinfo {
            let mut cmd = command(info, temp, &self.protected_dirs);
            cmd.arg(pdf);
            if let Ok(out) = run(cmd, "PDF page count").await {
                count = out
                    .lines()
                    .find_map(|line| line.strip_prefix("Pages:")?.trim().parse::<u32>().ok());
            }
        }
        let defaults = [1, 2, 3, 4];
        let requested = if pages.is_empty() {
            &defaults[..]
        } else {
            pages
        };
        let mut rendered = Vec::new();
        for &page in requested {
            if count.is_some_and(|n| page > n) || rendered.contains(&page) {
                continue;
            }
            let mut cmd = command(pp, temp, &self.protected_dirs);
            let n = page.to_string();
            cmd.args([
                "-png",
                "-singlefile",
                "-f",
                &n,
                "-l",
                &n,
                "-r",
                &dpi.to_string(),
                "-W",
                "3000",
                "-H",
                "3000",
            ])
            .arg(pdf)
            .arg(temp.join(format!("page_{page}")));
            if run(cmd, "PDF preview").await.is_ok()
                && read_frame(&temp.join(format!("page_{page}.png")), page).is_ok()
            {
                rendered.push(page);
            }
        }
        ensure!(!rendered.is_empty(), "No requested pages could be rendered");
        Ok(rendered)
    }
}

fn parse_pages(output: &str) -> Vec<u32> {
    output
        .lines()
        .last()
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|s| s.parse().ok())
        .take(MAX_PAGES)
        .collect()
}

fn command(program: &Path, temporary: &Path, _protected_dirs: &[PathBuf]) -> Command {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        cmd.arg("-p")
            .arg(renderer_profile(program, temporary, _protected_dirs))
            .arg(program);
        cmd
    };
    #[cfg(not(target_os = "macos"))]
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .current_dir(temporary)
        .kill_on_drop(true)
        .env("HOME", temporary)
        .env("TMPDIR", temporary)
        .env("TMP", temporary)
        .env("TEMP", temporary)
        .env("LANG", "en_US.UTF-8")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for key in ["PATH", "SystemRoot", "WINDIR"] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd
}

#[cfg(target_os = "macos")]
fn renderer_profile(program: &Path, temp: &Path, protected_dirs: &[PathBuf]) -> String {
    // The input is staged in the temporary directory. Keep the daemon data,
    // other workspaces, and the network outside the renderer's profile.
    let escaped = |path: &Path| {
        path.to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    };
    let mut profile = format!(
        r#"(version 1)
        (deny default)
        (allow process* signal sysctl-read mach-lookup ipc-posix-shm*)
        (allow file-read*)
        (allow file-read* file-write* (subpath "{}") (literal "/dev/null"))"#,
        escaped(temp),
    );
    let home = std::env::var_os("HOME").map(PathBuf::from);
    for path in
        protected_dirs
            .iter()
            .cloned()
            .chain(home.iter().flat_map(|dir| {
                [".ssh", ".aws", ".gnupg", "Library/Keychains"].map(|name| dir.join(name))
            }))
    {
        let canonical = dunce::canonicalize(&path).unwrap_or(path);
        if canonical != Path::new("/") && !temp.starts_with(&canonical) {
            profile.push_str(&format!(
                "\n(deny file-read* (subpath \"{}\"))",
                escaped(&canonical)
            ));
        }
    }
    for executable in [
        program.to_path_buf(),
        dunce::canonicalize(program).unwrap_or_else(|_| program.to_path_buf()),
    ] {
        let Some(parent) = executable.parent() else {
            continue;
        };
        let runtime = parent
            .ancestors()
            .find(|path| path.extension().is_some_and(|ext| ext == "app"))
            .or_else(|| {
                parent
                    .ancestors()
                    .find(|path| path.file_name().is_some_and(|name| name == "bin"))
                    .and_then(Path::parent)
            })
            .unwrap_or(parent);
        if runtime != Path::new("/") {
            profile.push_str(&format!(
                "\n(allow file-read* (subpath \"{}\"))",
                escaped(runtime)
            ));
        }
    }
    profile
}

async fn run(mut cmd: Command, label: &str) -> Result<String> {
    let child = cmd
        .spawn()
        .with_context(|| format!("Could not start {label}"))?;
    let output = tokio::time::timeout(TIMEOUT, child.wait_with_output())
        .await
        .with_context(|| format!("{label} timed out"))??;
    ensure!(output.status.success(), "{label} exited unsuccessfully");
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn check_external_content(source: &Path) -> Result<()> {
    let mut package = Package::open(source)?;
    let rels: Vec<_> = package
        .names()
        .filter(|name| name.ends_with(".rels"))
        .map(str::to_owned)
        .collect();
    for part in rels {
        let root = package.xml(&part)?;
        ensure!(
            !root.elements().any(|e| {
                e.attr("TargetMode")
                    .is_some_and(|mode| mode.eq_ignore_ascii_case("external"))
                    && e.attr("Type").is_none_or(|t| !t.ends_with("/hyperlink"))
            }),
            "Office preview defers external document links"
        );
    }
    Ok(())
}

fn publish(source: &Path, dest: &Path) -> Result<()> {
    let mut tmp =
        tempfile::NamedTempFile::new_in(dest.parent().context("Invalid preview cache path")?)?;
    let mut file = std::fs::File::open(source)?;
    std::io::copy(&mut file, tmp.as_file_mut())?;
    tmp.persist(dest)?;
    Ok(())
}

pub fn read_frame(path: &Path, page: u32) -> Result<Frame> {
    let mut file = std::fs::File::open(path)?;
    ensure!(
        file.metadata()?.len() <= 16 * 1024 * 1024,
        "Preview image is too large"
    );
    let mut header = [0u8; 24];
    file.read_exact(&mut header)?;
    ensure!(
        header.starts_with(b"\x89PNG\r\n\x1a\n") && &header[12..16] == b"IHDR",
        "Invalid preview image"
    );
    let width = u32::from_be_bytes(header[16..20].try_into()?);
    let height = u32::from_be_bytes(header[20..24].try_into()?);
    ensure!(
        (1..=4096).contains(&width) && (1..=4096).contains(&height),
        "Invalid preview image dimensions"
    );
    Ok(Frame {
        page,
        width,
        height,
        path: path.to_path_buf(),
    })
}

/// Renders Mermaid diagram source to a PNG image completely in pure Rust (`xai-grok-mermaid`),
/// requiring no headless browser, Node.js, or external network access.
pub fn render_mermaid_to_png(
    mermaid_source: &str,
    output_path: &Path,
    dark_theme: bool,
) -> Result<(u32, u32)> {
    let theme = if dark_theme {
        xai_grok_mermaid::MermaidTheme::Dark
    } else {
        xai_grok_mermaid::MermaidTheme::Light
    };
    let engine = xai_grok_mermaid::default_engine();
    let params = xai_grok_mermaid::RenderParams::for_os_viewer(theme, 960, 4096);
    let rendered = xai_grok_mermaid::render_checked(
        engine.as_ref(),
        mermaid_source,
        &params,
        &xai_grok_mermaid::RenderLimits::default(),
    )
    .map_err(|e| anyhow::anyhow!("Mermaid render failed: {e}"))?;
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(output_path, &rendered.png)?;
    Ok((rendered.width_px, rendered.height_px))
}

const PYTHON_RASTER: &str = r#"
import pathlib, sys
import pypdfium2 as pdfium

source, output, dpi, *pages = sys.argv[1:]
with pdfium.PdfDocument(source) as document:
    requested = list(dict.fromkeys(map(int, pages))) or range(1, min(4, len(document)) + 1)
    completed = []
    for number in requested:
        if not 1 <= number <= len(document):
            continue
        with document[number - 1] as page:
            scale = min(float(dpi) / 72.0, 3000.0 / max(page.get_size()))
            with page.render(scale=scale) as bitmap:
                bitmap.to_pil().save(pathlib.Path(output) / f"page_{number}.png")
        completed.append(str(number))
    print(" ".join(completed))
"#;
