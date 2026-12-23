use std::path::Path;

use object::{Architecture, BinaryFormat, Object};

#[derive(Clone, Debug)]
pub struct ExecCheck {
    pub format: String,
    pub arch: Option<String>,
    pub compatible: bool,
    pub warning: Option<String>,
}

pub fn expected_format() -> &'static str {
    if cfg!(target_os = "macos") {
        "macho"
    } else if cfg!(target_os = "windows") {
        "pe"
    } else {
        "elf"
    }
}

pub fn host_arch() -> &'static str {
    std::env::consts::ARCH
}

fn format_name(f: BinaryFormat) -> Option<&'static str> {
    match f {
        BinaryFormat::Elf => Some("elf"),
        BinaryFormat::MachO => Some("macho"),
        BinaryFormat::Pe => Some("pe"),
        _ => None,
    }
}

fn arch_name(a: Architecture) -> Option<&'static str> {
    match a {
        Architecture::X86_64 | Architecture::X86_64_X32 => Some("x86_64"),
        Architecture::Aarch64 => Some("aarch64"),
        Architecture::Arm => Some("arm"),
        Architecture::I386 => Some("x86"),
        Architecture::Riscv64 => Some("riscv64"),
        Architecture::Riscv32 => Some("riscv32"),
        _ => None,
    }
}

pub fn inspect_bytes(data: &[u8]) -> ExecCheck {
    match object::File::parse(data) {
        Ok(file) => {
            let format = format_name(file.format()).map(|s| s.to_string());
            let arch = arch_name(file.architecture()).map(|s| s.to_string());
            build(format, arch)
        }
        Err(_) => ExecCheck {
            format: "unknown".into(),
            arch: None,
            compatible: false,
            warning: Some("unrecognized executable format (expected ELF, Mach-O or PE)".into()),
        },
    }
}

pub fn inspect_file(path: &Path) -> std::io::Result<ExecCheck> {
    let data = std::fs::read(path)?;
    Ok(inspect_bytes(&data))
}

fn build(format: Option<String>, arch: Option<String>) -> ExecCheck {
    let expected = expected_format();
    let host = host_arch();
    let format_str = format.clone().unwrap_or_else(|| "unknown".into());
    let compatible = format.as_deref() == Some(expected) && arch.as_deref() == Some(host);
    let warning = if format.is_none() {
        Some("unrecognized executable format (expected ELF, Mach-O or PE)".to_string())
    } else if format.as_deref() != Some(expected) {
        Some(format!(
            "executable is {} but this {} host runs {} binaries",
            format_str,
            if cfg!(target_os = "macos") { "macOS" } else if cfg!(target_os = "windows") { "Windows" } else { "Linux" },
            expected.to_uppercase()
        ))
    } else if arch.as_deref() != Some(host) {
        Some(format!(
            "executable is built for {} but this host is {}",
            arch.clone().unwrap_or_else(|| "an unknown architecture".into()),
            host
        ))
    } else {
        None
    };
    ExecCheck { format: format_str, arch, compatible, warning }
}

pub fn host_firewall_command(public_range: (u16, u16), single_port: Option<u16>) -> crate::models::FirewallInfo {
    let spec = match single_port {
        Some(p) => p.to_string(),
        None => format!("{}-{}", public_range.0, public_range.1),
    };
    if cfg!(target_os = "windows") {
        let range = public_range.0..=public_range.1;
        let local_port = single_port.map(|p| p.to_string()).unwrap_or_else(|| format!("{}-{}", range.start(), range.end()));
        let ps = format!(
            "New-NetFirewallRule -DisplayName \"Kriel apps {spec}\" -Direction Inbound -Protocol TCP -LocalPort {local_port} -Action Allow"
        );
        crate::models::FirewallInfo {
            public_range_command: ps.clone(),
            other_commands: vec![crate::models::FirewallCommand { name: "Windows Firewall (PowerShell as Administrator)".into(), command: ps }],
            dashboard_note: "The dashboard listens on KRIEL_SERVER_HOST:KRIEL_SERVER_PORT (default 127.0.0.1:8080). Open the dashboard port only if you need remote access; prefer an SSH tunnel or a TLS reverse proxy.".into(),
        }
    } else if cfg!(target_os = "macos") {
        crate::models::FirewallInfo {
            public_range_command: format!("# macOS has no built-in port-range firewall CLI. Allow kriel in System Settings > Network > Firewall, or use pfctl:"),
            other_commands: vec![
                crate::models::FirewallCommand { name: "pfctl (add to /etc/pf.conf, then reload)".into(), command: format!("pass in proto tcp from any to any port {spec}") },
                crate::models::FirewallCommand { name: "reload pf".into(), command: "sudo pfctl -f /etc/pf.conf && sudo pfctl -e".into() },
            ],
            dashboard_note: "The dashboard listens on KRIEL_SERVER_HOST:KRIEL_SERVER_PORT (default 127.0.0.1:8080). Open the dashboard port only if you need remote access; prefer an SSH tunnel or a TLS reverse proxy.".into(),
        }
    } else {
        let other = vec![
            crate::models::FirewallCommand { name: "ufw".into(), command: format!("sudo ufw allow {spec}/tcp") },
            crate::models::FirewallCommand { name: "firewalld".into(), command: format!("sudo firewall-cmd --permanent --add-port={spec}/tcp && sudo firewall-cmd --reload") },
            crate::models::FirewallCommand { name: "nftables".into(), command: format!("sudo nft add rule inet filter input tcp dport {{{spec}}} accept") },
        ];
        crate::models::FirewallInfo {
            public_range_command: format!("sudo ufw allow {spec}/tcp"),
            other_commands: other,
            dashboard_note: "The dashboard listens on KRIEL_SERVER_HOST:KRIEL_SERVER_PORT (default 127.0.0.1:8080). Open the dashboard port only if you need remote access; prefer an SSH tunnel or a TLS reverse proxy.".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_current_exe() {
        let exe = std::env::current_exe().unwrap();
        let c = inspect_file(&exe).unwrap();
        assert_eq!(c.format, expected_format());
        assert_eq!(c.arch.as_deref(), Some(host_arch()));
        assert!(c.compatible, "warning: {:?}", c.warning);
    }

    #[test]
    fn rejects_text() {
        let c = inspect_bytes(b"#!/bin/sh\necho hi\n");
        assert_eq!(c.format, "unknown");
        assert!(!c.compatible);
        assert!(c.warning.is_some());
    }
}
