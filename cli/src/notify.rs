use std::ffi::OsString;
use std::io::{self, Write};

pub(crate) fn run(args: &[OsString]) -> i32 {
    dispatch(args, deliver, &mut io::stderr().lock())
}

fn dispatch(
    args: &[OsString],
    send: impl FnOnce(&str, &str) -> Result<(), String>,
    err: &mut impl Write,
) -> i32 {
    let [title, body] = args else {
        let _ = writeln!(err, "usage: gev notify <title> <body>");
        return 2;
    };
    let (Some(title), Some(body)) = (title.to_str(), body.to_str()) else {
        let _ = writeln!(err, "gev: notify expects a UTF-8 title and body");
        return 2;
    };
    match send(title, body) {
        Ok(()) => 0,
        Err(reason) => {
            let _ = writeln!(err, "gev: notification unavailable ({reason})");
            1
        }
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn submit(backend: &str, command: &mut std::process::Command) -> Result<(), String> {
    let output = command
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("{backend}: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr);
    let detail: String = detail
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(512)
        .collect();
    if detail.is_empty() {
        Err(format!("{backend} returned {}", output.status))
    } else {
        Err(format!("{backend}: {detail}"))
    }
}

#[cfg(target_os = "linux")]
fn deliver(title: &str, body: &str) -> Result<(), String> {
    submit(
        "notify-send",
        std::process::Command::new("notify-send").args(["--", title, body]),
    )
}

#[cfg(target_os = "macos")]
fn deliver(title: &str, body: &str) -> Result<(), String> {
    submit(
        "osascript",
        std::process::Command::new("/usr/bin/osascript").args([
            "-e",
            "on run argv",
            "-e",
            "display notification (item 2 of argv) with title (item 1 of argv)",
            "-e",
            "end run",
            "--",
            title,
            body,
        ]),
    )
}

#[cfg(windows)]
fn deliver(title: &str, body: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt as _;
    use std::path::PathBuf;

    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const TOAST: &str = r#"
$ErrorActionPreference = 'Stop'
try {
    if ((Get-Process -Id $PID).SessionId -eq 0) { throw 'no interactive Windows session' }
    $app = Get-StartApps | Where-Object {
        $_.AppID -eq '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe'
    } | Select-Object -First 1
    if ($null -eq $app) { throw 'the Windows PowerShell Start menu registration is unavailable' }
    $manager = [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime]
    $template = [Windows.UI.Notifications.ToastTemplateType, Windows.UI.Notifications, ContentType=WindowsRuntime]
    $toast = [Windows.UI.Notifications.ToastNotification, Windows.UI.Notifications, ContentType=WindowsRuntime]
    $notifier = $manager::CreateToastNotifier($app.AppID)
    if ($notifier.Setting.ToString() -ne 'Enabled') { throw "toast setting: $($notifier.Setting)" }
    $xml = $manager::GetTemplateContent($template::ToastText02)
    $text = $xml.GetElementsByTagName('text')
    $null = $text.Item(0).AppendChild($xml.CreateTextNode([string]$env:GEV_NOTIFY_TITLE))
    $null = $text.Item(1).AppendChild($xml.CreateTextNode([string]$env:GEV_NOTIFY_BODY))
    $notifier.Show($toast::new($xml))
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
"#;
    let windows = std::env::var_os("SystemRoot").ok_or("SystemRoot is unavailable")?;
    let powershell = PathBuf::from(windows).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    submit(
        "Windows toast",
        std::process::Command::new(powershell)
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                TOAST,
            ])
            .env("GEV_NOTIFY_TITLE", title)
            .env("GEV_NOTIFY_BODY", body),
    )
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn deliver(_title: &str, _body: &str) -> Result<(), String> {
    Err("desktop notifications are unsupported on this platform".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notify_validates_arguments_and_reports_backend_acceptance() {
        let mut err = Vec::new();
        assert_eq!(
            dispatch(
                &["one".into()],
                |_, _| panic!("backend must stay idle"),
                &mut err
            ),
            2
        );
        let args = ["--title & 'quoted'".into(), "body\n<xml>".into()];
        err.clear();
        assert_eq!(
            dispatch(
                &args,
                |title, body| {
                    assert_eq!(title, "--title & 'quoted'");
                    assert_eq!(body, "body\n<xml>");
                    Ok(())
                },
                &mut err
            ),
            0
        );
        assert!(err.is_empty());
        assert_eq!(
            dispatch(&args, |_, _| Err("no desktop session".into()), &mut err),
            1
        );
        assert!(String::from_utf8(err)
            .unwrap()
            .contains("no desktop session"));
    }
}
