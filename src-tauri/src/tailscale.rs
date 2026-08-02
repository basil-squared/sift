//! Getting a non-technical user onto the tailnet without a browser login.
//!
//! The mechanism is a Tailscale auth key: `tailscale up --auth-key=tskey-…`
//! registers the machine with no interactive sign-in, so nobody needs access to
//! the tailnet owner's GitHub/Google account.
//!
//! Two deliberate choices:
//!
//! - **The key must not be tagged.** Tagged identities are meant for servers,
//!   and Tailscale explicitly documents them as unsuitable for end-user devices
//!   — applying a tag replaces the user identity on the node. An untagged key
//!   registers her laptop under the key creator's identity, which is what we
//!   want for a personal device.
//! - **Installation is visible, not silent.** Installing a VPN client behind
//!   someone's back is a bad pattern even when convenient, and on Windows it
//!   needs elevation regardless — UAC will prompt no matter what we do. So the
//!   installer is downloaded automatically, then launched where she can see it.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TailscaleStatus {
    pub installed: bool,
    /// Backend is running and logged in.
    pub connected: bool,
    pub ip: Option<String>,
    /// MagicDNS name, which is more durable than the IP.
    pub name: Option<String>,
    /// Present when we know the CLI exists but couldn't talk to it.
    pub detail: Option<String>,
}

/// Where the CLI lives per platform. On Windows the installer doesn't add
/// itself to PATH for already-open processes, so the absolute path matters.
fn cli_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        for base in [
            "C:\\Program Files\\Tailscale",
            "C:\\Program Files (x86)\\Tailscale",
        ] {
            let p = PathBuf::from(base).join("tailscale.exe");
            if p.exists() {
                return Some(p);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for p in [
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
            "/usr/local/bin/tailscale",
            "/opt/homebrew/bin/tailscale",
        ] {
            let p = PathBuf::from(p);
            if p.exists() {
                return Some(p);
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        for p in ["/usr/bin/tailscale", "/usr/local/bin/tailscale"] {
            let p = PathBuf::from(p);
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

/// Run the CLI without flashing a console window on Windows.
fn run(cli: &PathBuf, args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut cmd = Command::new(cli);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.output()
}

#[tauri::command]
pub fn tailscale_status() -> TailscaleStatus {
    let Some(cli) = cli_path() else {
        return TailscaleStatus {
            installed: false,
            connected: false,
            ip: None,
            name: None,
            detail: None,
        };
    };

    let out = match run(&cli, &["status", "--json"]) {
        Ok(o) => o,
        Err(e) => {
            return TailscaleStatus {
                installed: true,
                connected: false,
                ip: None,
                name: None,
                detail: Some(e.to_string()),
            }
        }
    };

    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);

    // BackendState is "Running" only when logged in and up. "NeedsLogin" and
    // "Stopped" both mean we still have work to do.
    let state = json["BackendState"].as_str().unwrap_or("");
    let ip = json["Self"]["TailscaleIPs"][0].as_str().map(str::to_string);
    let name = json["Self"]["DNSName"]
        .as_str()
        .map(|s| s.trim_end_matches('.').to_string())
        .filter(|s| !s.is_empty());

    TailscaleStatus {
        installed: true,
        connected: state == "Running",
        ip,
        name,
        detail: if state.is_empty() {
            Some(String::from_utf8_lossy(&out.stderr).trim().to_string())
        } else {
            None
        },
    }
}

/// Download the official installer and launch it. Returns a message describing
/// what happened, or an error the wizard can show verbatim.
///
/// On platforms where unattended install isn't reasonable (macOS ships as an
/// app bundle or App Store build; Linux distros each want their own package),
/// this returns the download page instead and the caller opens it.
#[tauri::command]
pub async fn tailscale_install() -> Result<InstallOutcome, String> {
    #[cfg(target_os = "windows")]
    {
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "amd64"
        };
        // `latest` redirects to the current release, so there's no version to
        // pin and go stale.
        let url = format!("https://pkgs.tailscale.com/stable/tailscale-setup-latest-{arch}.msi");

        let bytes = reqwest::get(&url)
            .await
            .map_err(|e| format!("Couldn't download Tailscale: {e}"))?
            .error_for_status()
            .map_err(|e| format!("Couldn't download Tailscale: {e}"))?
            .bytes()
            .await
            .map_err(|e| format!("Download was interrupted: {e}"))?;

        let path = std::env::temp_dir().join("tailscale-setup.msi");
        std::fs::write(&path, &bytes).map_err(|e| format!("Couldn't save the installer: {e}"))?;

        // -Verb RunAs triggers the UAC prompt. /qb shows a progress bar so the
        // install isn't invisible; -Wait blocks until it's finished.
        let script = format!(
            "Start-Process msiexec -ArgumentList '/i',\"{}\",'/qb','/norestart' -Verb RunAs -Wait",
            path.display()
        );
        let status = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .status()
            .map_err(|e| format!("Couldn't start the installer: {e}"))?;

        if !status.success() {
            return Err(
                "The installer didn't finish. If you clicked No on the permission prompt, try again and click Yes."
                    .into(),
            );
        }

        return Ok(InstallOutcome {
            installed: true,
            open_url: None,
        });
    }

    #[cfg(not(target_os = "windows"))]
    {
        Ok(InstallOutcome {
            installed: false,
            open_url: Some("https://tailscale.com/download".to_string()),
        })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallOutcome {
    pub installed: bool,
    /// Set when the user has to finish the install themselves.
    pub open_url: Option<String>,
}

/// Join the tailnet using a pre-authorized key.
#[tauri::command]
pub fn tailscale_connect(auth_key: String) -> Result<TailscaleStatus, String> {
    let key = auth_key.trim();
    if !key.starts_with("tskey-") {
        return Err("That doesn't look like a Tailscale key — they start with tskey-".into());
    }

    let cli = cli_path()
        .ok_or("Tailscale doesn't seem to be installed yet. Install it first, then try again.")?;

    // Auth keys are case-sensitive, so the key is passed through untouched.
    let out = run(&cli, &["up", &format!("--auth-key={key}")])
        .map_err(|e| format!("Couldn't run Tailscale: {e}"))?;

    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = err.trim();
        // The two failures worth translating; everything else is passed along.
        return Err(if msg.contains("expired") || msg.contains("invalid") {
            "That network key has expired or already been used. Ask for a fresh one.".into()
        } else if msg.is_empty() {
            "Tailscale couldn't connect, and didn't say why. Try opening the Tailscale app once, then retry.".into()
        } else {
            msg.to_string()
        });
    }

    Ok(tailscale_status())
}
