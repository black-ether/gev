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

#[cfg(any(target_os = "linux", target_os = "macos"))]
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
fn windows_toast_error(code: Option<i32>) -> String {
    let reason = match code {
        Some(10) => "no interactive Windows session",
        Some(11) => "could not register the gev notification identity",
        Some(12) => "Windows could not create a toast notifier for gev",
        Some(13) => "could not read the Windows toast setting for gev",
        Some(14) => "notifications are disabled for gev",
        Some(15) => "notifications are disabled for this Windows user",
        Some(16) => "notifications are disabled by Windows group policy",
        Some(17) => "Windows has disabled notifications for this app identity",
        Some(18) => "could not construct the toast payload",
        Some(19) => "Windows rejected the toast request",
        Some(code) => return format!("Windows toast: notification helper exited with code {code}"),
        None => return "Windows toast: notification helper did not complete".into(),
    };
    format!("Windows toast: {reason}")
}

#[cfg(windows)]
fn deliver(title: &str, body: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt as _;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x08000000;
    // The helper reports only stage-specific exit codes. PowerShell's error text
    // and WinRT projection details stay out of the CLI diagnostic.
    const TOAST: &str = r#"
$ErrorActionPreference = 'Stop'
$stage = 10
try {
    if ((Get-Process -Id $PID).SessionId -eq 0) { exit 10 }
    $stage = 11
    $appId = 'BlackEther.Gev'
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Software\Classes\AppUserModelId\$appId")
    if ($null -eq $key) { exit 11 }
    try {
        if ($key.GetValue('DisplayName') -ne 'gev') {
            $key.SetValue('DisplayName', 'gev', [Microsoft.Win32.RegistryValueKind]::String)
        }
    } finally {
        $key.Dispose()
    }

    $stage = 12
    $manager = [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime]
    $notifier = $manager::CreateToastNotifier($appId)
    if ($null -eq $notifier) { exit 12 }

    $stage = 13
    try {
        # Reading Setting directly in PowerShell can mask a WinRT getter failure.
        $setting = $notifier.GetType().GetProperty('Setting').GetValue($notifier)
        switch ([string]$setting) {
            'Enabled' {}
            'DisabledForApplication' { exit 14 }
            'DisabledForUser' { exit 15 }
            'DisabledByGroupPolicy' { exit 16 }
            'DisabledByManifest' { exit 17 }
            default { exit 13 }
        }
    } catch {
        # A newly registered sender can lack a settings entry until its first toast.
        if ($_.Exception.GetBaseException().HResult -ne 0x80070490) { throw }
    }

    $stage = 18
    $toastType = [Windows.UI.Notifications.ToastNotification, Windows.UI.Notifications, ContentType=WindowsRuntime]
    $xml = [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType=WindowsRuntime]::new()
    $xml.LoadXml('<toast><visual><binding template="ToastGeneric"><text/><text/></binding></visual></toast>')
    $text = $xml.GetElementsByTagName('text')
    $null = $text.Item(0).AppendChild($xml.CreateTextNode([string]$env:GEV_NOTIFY_TITLE))
    $null = $text.Item(1).AppendChild($xml.CreateTextNode([string]$env:GEV_NOTIFY_BODY))
    $toast = $toastType::new($xml)
    $stage = 19
    $notifier.Show($toast)
} catch {
    exit $stage
}
exit 0
"#;
    let windows =
        std::env::var_os("SystemRoot").ok_or("Windows toast: SystemRoot is unavailable")?;
    let powershell = PathBuf::from(windows).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let status = Command::new(powershell)
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            TOAST,
        ])
        .env("GEV_NOTIFY_TITLE", title)
        .env("GEV_NOTIFY_BODY", body)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| format!("Windows toast: could not start Windows PowerShell ({error})"))?;
    if status.success() {
        Ok(())
    } else {
        Err(windows_toast_error(status.code()))
    }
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

    #[cfg(windows)]
    #[test]
    fn windows_toast_reports_missing_notifier_and_disabled_settings() {
        assert_eq!(
            windows_toast_error(Some(12)),
            "Windows toast: Windows could not create a toast notifier for gev"
        );
        assert_eq!(
            windows_toast_error(Some(15)),
            "Windows toast: notifications are disabled for this Windows user"
        );
    }
}
