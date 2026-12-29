//! Куди йде результат: буфер обміну, файл, сповіщення та повідомлення про помилки.

use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::scene::ukrainian;

/// Вибір рядка за мовою інтерфейсу.
pub fn tr(uk: &'static str, en: &'static str) -> &'static str {
    if ukrainian() { uk } else { en }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").filter(|v| !v.is_empty()).map_or_else(|| ".".into(), PathBuf::from)
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(".config"))
}

fn notify(critical: bool, icon: Option<&Path>, title: &str, body: &str) {
    let mut cmd = Command::new("notify-send");
    cmd.args(["-a", "JamShot"]);
    if critical {
        cmd.args(["-u", "critical"]);
    }
    if let Some(p) = icon {
        cmd.arg("-i").arg(p);
    }
    let _ = cmd.arg("--").arg(title).arg(body).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

/// Помилка, яку користувач має побачити, навіть якщо JamShot запущено гарячою клавішею.
pub fn report(msg: &str) {
    eprintln!("jamshot: {msg}");
    notify(true, None, "JamShot", msg);
}

pub fn fail(uk: &'static str, en: &'static str) -> ! {
    report(tr(uk, en));
    std::process::exit(1)
}

/// Тека зображень із `user-dirs.dirs` (вона може бути перекладена), інакше `~/Pictures`.
fn pictures_dir(user_dirs: &str, home: &Path) -> PathBuf {
    user_dirs
        .lines()
        .filter_map(|l| l.trim().strip_prefix("XDG_PICTURES_DIR="))
        .map(|v| v.trim().trim_matches('"'))
        .filter_map(|v| match v.strip_prefix("$HOME") {
            Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
            None => Some(PathBuf::from(v)).filter(|p| p.is_absolute()),
        })
        .next_back()
        // тека, що збігається з домашньою, означає «вимкнено»
        .filter(|p| p != home && p != &home.join(""))
        .unwrap_or_else(|| home.join("Pictures"))
}

/// Записує PNG у нову теку/файл і ніколи не перезаписує наявний знімок.
fn write_unique(dir: &Path, stem: &str, png: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    for n in 1..1000 {
        let name = if n == 1 { format!("{stem}.png") } else { format!("{stem}_{n}.png") };
        let path = dir.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(png) {
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

fn save(png: &[u8]) -> std::io::Result<PathBuf> {
    let dirs = std::fs::read_to_string(config_dir().join("user-dirs.dirs")).unwrap_or_default();
    let dir = pictures_dir(&dirs, &home()).join("Screenshots");
    write_unique(&dir, &format!("JamShot_{}", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")), png)
}

pub fn save_png(png: &[u8]) -> bool {
    match save(png) {
        Ok(path) => {
            notify(false, Some(&path), tr("Скріншот збережено", "Screenshot saved"), &path.to_string_lossy());
            true
        }
        Err(e) => {
            report(&format!("{}: {e}", tr("не вдалося зберегти знімок", "could not save the screenshot")));
            false
        }
    }
}

fn wl_copy(png: &[u8]) -> std::io::Result<()> {
    let mut ch = Command::new("wl-copy").args(["--type", "image/png"]).stdin(Stdio::piped()).spawn()?;
    let sent = ch.stdin.take().map_or(Ok(()), |mut si| si.write_all(png));
    let status = ch.wait()?;
    sent?;
    if status.success() { Ok(()) } else { Err(std::io::Error::other(status.to_string())) }
}

/// Копіює в буфер обміну; якщо не вийшло — зберігає файл, щоб знімок не пропав.
pub fn copy_png(png: &[u8]) -> bool {
    let Err(e) = wl_copy(png) else { return true };
    eprintln!("jamshot: wl-copy: {e}");
    match save(png) {
        Ok(path) => report(&format!(
            "{} {}",
            tr(
                "не вдалося скопіювати (перевірте, чи встановлено wl-clipboard). Знімок збережено:",
                "could not copy (is wl-clipboard installed?). The screenshot was saved to",
            ),
            path.display()
        )),
        Err(e) => report(&format!("{}: {e}", tr("не вдалося ні скопіювати, ні зберегти знімок", "could not copy or save the screenshot"))),
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_dir_follows_user_dirs() {
        let h = Path::new("/home/u");
        assert_eq!(pictures_dir("", h), h.join("Pictures"));
        assert_eq!(pictures_dir("# c\nXDG_PICTURES_DIR=\"$HOME/Зображення\"\n", h), h.join("Зображення"));
        assert_eq!(pictures_dir("XDG_PICTURES_DIR=\"/data/pics\"", h), Path::new("/data/pics"));
        assert_eq!(pictures_dir("XDG_PICTURES_DIR=\"$HOME/\"", h), h.join("Pictures"));
        assert_eq!(pictures_dir("XDG_PICTURES_DIR=\"relative\"", h), h.join("Pictures"));
    }

    #[test]
    fn saving_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("jamshot-test-{}", std::process::id()));
        let a = write_unique(&dir, "x", b"one").unwrap();
        let b = write_unique(&dir, "x", b"two").unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        assert_eq!(std::fs::read(&b).unwrap(), b"two");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
