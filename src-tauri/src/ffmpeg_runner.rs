//! FFmpeg 를 찾고, 시간 제한을 두고 음원을 바꾼다.
//!
//! `-rs` 뷰어 여섯 곳(DEFLATE·GRC·Muse Dash·STARGAZER·STARTRAIL·UNBEATABLE)이 이 파일을 똑같이 쓴다.
//! 예전에는 저마다 복사본을 두어 같은 결함을 여섯 번 고쳐야 했다. 고칠 때는 여섯 곳을 함께 바꿀 것.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// 변환 한 건의 최대 시간. 손상된 입력에 FFmpeg 가 멈춰도 작업 스레드가 영영 붙잡히지 않게 한다.
const CONVERT_TIMEOUT: Duration = Duration::from_secs(120);

/// 프로세스가 끝난 뒤 남은 stderr 를 기다리는 시간.
const STDERR_GRACE: Duration = Duration::from_secs(2);

const POLL_INTERVAL: Duration = Duration::from_millis(25);
const MAX_STDERR_BYTES: u64 = 64 * 1024;

pub fn find() -> Option<PathBuf> {
    let default_install = PathBuf::from(r"C:\ffmpeg\bin\ffmpeg.exe");
    if default_install.is_file() {
        return Some(default_install);
    }

    let on_path = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join("ffmpeg.exe"))
            .find(|candidate| candidate.is_file())
    });
    if on_path.is_some() {
        return on_path;
    }

    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    [
        r"DeflateBmsViewer\ffmpeg\ffmpeg.exe",
        r"MuseDashBmsViewer\ffmpeg\ffmpeg.exe",
        r"MuseDashBgmTool\ffmpeg\ffmpeg.exe",
        r"YouTubeTool\ffmpeg\ffmpeg.exe",
    ]
    .iter()
    .map(|sub| local.join(sub))
    .find(|candidate| candidate.is_file())
}

pub fn convert(ffmpeg: &Path, input: &Path, output: &Path, format: &str) -> Result<(), String> {
    let codec: &[&str] = match format {
        "mp3" => &["-c:a", "libmp3lame", "-b:a", "320k"],
        "wav" => &["-c:a", "pcm_s16le"],
        "flac" => &["-c:a", "flac"],
        _ => &["-c:a", "libvorbis", "-q:a", "8"],
    };

    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(input)
        .arg("-vn")
        .args(codec)
        .arg(output);

    run_with_timeout(&mut cmd, CONVERT_TIMEOUT, &format!("FFmpeg 변환 ({format})"))
}

fn run_with_timeout(cmd: &mut Command, timeout: Duration, label: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }

    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{label} 실행 실패: {e}"))?;

    // 파이프가 가득 차 FFmpeg 가 멈추지 않도록 다른 스레드에서 끝까지 읽어 낸다. 보관은 앞부분만 한다.
    //
    // 스레드를 join 하지 않고 채널로 받는다. 패키지 관리자가 까는 ffmpeg.exe 는 진짜 FFmpeg 를 자식으로 띄우는
    // 껍데기일 수 있는데, 껍데기를 강제로 끝내도 자식이 파이프를 쥐고 있으면 읽기가 끝나지 않는다.
    // 예전에는 거기서 join 하느라 시간 제한이 지나도 함께 멈춰 있었다.
    let (sender, stderr) = mpsc::channel();
    if let Some(mut pipe) = child.stderr.take() {
        thread::spawn(move || {
            let mut head = Vec::new();
            let _ = pipe.by_ref().take(MAX_STDERR_BYTES).read_to_end(&mut head);
            let _ = std::io::copy(&mut pipe, &mut std::io::sink());
            let _ = sender.send(head);
        });
    }

    let started = Instant::now();
    let status = loop {
        let failure = match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => {
                thread::sleep(POLL_INTERVAL);
                continue;
            }
            Ok(None) => format!("{label} 시간 초과 ({}초)", timeout.as_secs()),
            Err(e) => format!("{label} 대기 실패: {e}"),
        };

        let _ = child.kill();
        let _ = child.wait();
        return Err(failure);
    };

    if status.success() {
        return Ok(());
    }

    let stderr = stderr.recv_timeout(STDERR_GRACE).unwrap_or_default();
    let message = String::from_utf8_lossy(&stderr);
    Err(match message.trim() {
        "" => format!("{label} 실패 ({status})"),
        message => format!("{label} 실패: {message}"),
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn shell(script: &str) -> Command {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", script]);
        cmd
    }

    #[test]
    fn succeeds_when_the_program_succeeds() {
        assert!(run_with_timeout(&mut shell("exit 0"), Duration::from_secs(10), "시험").is_ok());
    }

    #[test]
    fn reports_stderr_when_the_program_fails() {
        let mut cmd = shell("echo broken input 1>&2 & exit 3");
        let err = run_with_timeout(&mut cmd, Duration::from_secs(10), "시험").unwrap_err();
        assert!(err.contains("broken input"), "{err}");
    }

    /// 껍데기(cmd)를 끝내도 자식(ping)이 stderr 를 쥐고 있다. 그래도 제한 시간에 돌아와야 한다.
    #[test]
    fn returns_at_the_deadline_even_if_a_grandchild_keeps_the_pipe_open() {
        let started = Instant::now();
        let mut cmd = shell("ping -n 9 127.0.0.1 >nul");
        let err = run_with_timeout(&mut cmd, Duration::from_millis(200), "시험").unwrap_err();
        assert!(err.contains("시간 초과"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    }

    /// stderr 를 파이프 크기보다 많이 써도 멈추지 않는다.
    #[test]
    fn drains_more_stderr_than_it_keeps() {
        let line = "x".repeat(100);
        let mut cmd = shell(&format!("(for /L %i in (1,1,1500) do @echo {line}) 1>&2"));
        assert!(run_with_timeout(&mut cmd, Duration::from_secs(30), "시험").is_ok());
    }
}
