//! `strada.ps1`.

use sb_js::Regex;
use sb_proc::host::{win32_dirname, win32_join};

use crate::strada::{NODE_VERSION, WindowsShell, architecture, launcher_argv};

/// The download, the check and the extraction, in the script's own lines, run by
/// `powershell.exe` with the names in the environment.
pub const DOWNLOAD_POWERSHELL: &str = r#"$ErrorActionPreference = "Stop"
$nodeVersion = $env:STRADA_NODE_VERSION
$zipName = $env:STRADA_NODE_ZIP
$tempDir = $env:STRADA_NODE_TMP
$url = "https://nodejs.org/dist/${nodeVersion}/${zipName}"
$zipPath = Join-Path $tempDir $zipName
try {
    [System.Net.ServicePointManager]::SecurityProtocol = [System.Net.SecurityProtocolType]::Tls12
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest -Uri $url -OutFile $zipPath -UseBasicParsing
    $sumsPath = Join-Path $tempDir "SHASUMS256.txt"
    Invoke-WebRequest -Uri "https://nodejs.org/dist/${nodeVersion}/SHASUMS256.txt" -OutFile $sumsPath -UseBasicParsing
    $expectedHash = Get-Content -LiteralPath $sumsPath |
      ForEach-Object { $fields = $_.Trim() -split '\s+'; if ($fields.Count -eq 2 -and $fields[1] -eq $zipName) { $fields[0] } } |
      Select-Object -First 1
    if (-not $expectedHash) { throw "SHASUMS256.txt lists no $zipName" }
    $zipStream = [System.IO.File]::OpenRead($zipPath)
    try {
      $actualHash = [System.BitConverter]::ToString([System.Security.Cryptography.SHA256]::Create().ComputeHash($zipStream)).Replace('-', '')
    } finally {
      $zipStream.Dispose()
    }
    if ($actualHash -ne $expectedHash) { throw "SHA-256 mismatch for ${zipName}: expected $expectedHash, got $actualHash" }
    Write-Host "Extracting..."
    $extractedFolder = Join-Path $tempDir "node-${nodeVersion}-win-$env:STRADA_NODE_ARCH"
    if (Test-Path -LiteralPath $extractedFolder) { Remove-Item -LiteralPath $extractedFolder -Recurse -Force }
    [void][Reflection.Assembly]::LoadWithPartialName('System.IO.Compression.FileSystem')
    [System.IO.Compression.ZipFile]::ExtractToDirectory($zipPath, $tempDir)
}
catch {
    Write-Host ""
    Write-Host "Failed to download Node.js: $_"
    Write-Host ""
    Write-Host "You can install Node.js manually from https://nodejs.org"
    Write-Host "Or download it yourself and set STRADA_NODE_PATH=<path-to-node.exe>"
    exit 1
}
"#;

fn local_folder(shell: &dyn WindowsShell) -> String {
    shell
        .var("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| {
            let profile = shell.var("USERPROFILE").unwrap_or_default();
            win32_join(&[&profile, "AppData\\Local"])
        })
}

/// `Find-StradaNode`.
fn find(shell: &dyn WindowsShell) -> Option<String> {
    if let Some(node) = shell.var("STRADA_NODE_PATH").filter(|v| !v.is_empty()) {
        return Some(node);
    }
    if let Some(node) = shell.find_node(false) {
        return Some(node);
    }
    let portable = win32_join(&[&local_folder(shell), "Strada\\node\\node.exe"]);
    shell.exists(&portable).then_some(portable)
}

fn copy(shell: &mut dyn WindowsShell, extracted: &str, dir: &str) -> Result<(), String> {
    shell.copy_file(
        &win32_join(&[extracted, "node.exe"]),
        &win32_join(&[dir, "node.exe"]),
    )?;
    for item in [
        "npm",
        "npm.cmd",
        "npx",
        "npx.cmd",
        "corepack",
        "corepack.cmd",
        "node_modules",
    ] {
        let from = win32_join(&[extracted, item]);
        if !shell.exists(&from) {
            continue;
        }
        let to = win32_join(&[dir, item]);
        if shell.is_folder(&from) {
            // `Copy-Item -Recurse` onto a folder that is there puts the folder inside it.
            let to = if shell.exists(&to) {
                win32_join(&[&to, item])
            } else {
                to
            };
            shell.copy_folder(&from, &to)?;
        } else {
            shell.copy_file(&from, &to)?;
        }
    }
    Ok(())
}

/// `Install-StradaNode`: the node it installed, or the code the script leaves with.
fn install(shell: &mut dyn WindowsShell) -> Result<String, i32> {
    let dir = win32_join(&[&local_folder(shell), "Strada\\node"]);
    let portable = win32_join(&[&dir, "node.exe"]);
    if shell.exists(&portable) {
        return Ok(portable);
    }
    let arch = architecture(shell, str::eq_ignore_ascii_case);
    let zip = format!("node-{NODE_VERSION}-win-{arch}.zip");

    shell.line("");
    shell.line("Node.js is not installed on this system.");
    shell.line("Strada requires Node.js 20+ to run.");
    shell.line("");
    shell.line(&format!(
        "Strada can download a portable Node.js ({NODE_VERSION} {arch}) automatically."
    ));
    shell.line(&format!("It will be installed to: {dir}"));
    shell.line("This is a one-time download (~30 MB) and will NOT modify your system PATH.");
    shell.line("");

    // Anything but a no is a yes.
    let response = shell
        .ask("Download portable Node.js now? [Y/n]: ")
        .unwrap_or_default();
    let response = sb_js::to_lower_case(&response);
    if response == "n" || response == "no" {
        shell.line("");
        shell.line("You can install Node.js manually from https://nodejs.org");
        shell.line("Or set STRADA_NODE_PATH to point to your node.exe");
        return Err(1);
    }

    shell.line("");
    shell.line(&format!("Downloading Node.js {NODE_VERSION} ({arch})..."));

    let temp = win32_join(&[&shell.temp_path(), "strada-node-install"]);
    let installed = (|| {
        shell.make_folder(&temp).map_err(Some)?;
        shell.make_folder(&dir).map_err(Some)?;
        let names = [
            ("STRADA_NODE_TMP", temp.as_str()),
            ("STRADA_NODE_ZIP", zip.as_str()),
            ("STRADA_NODE_VERSION", NODE_VERSION),
            ("STRADA_NODE_ARCH", arch),
        ];
        // A download that fails has said why.
        if !shell.powershell(DOWNLOAD_POWERSHELL, &names) {
            return Err(None);
        }
        let extracted = win32_join(&[&temp, &format!("node-{NODE_VERSION}-win-{arch}")]);
        copy(shell, &extracted, &dir).map_err(Some)
    })();
    let result = match installed {
        Ok(()) => {
            shell.line(&format!("Node.js {NODE_VERSION} installed to {dir}"));
            shell.line("");
            Ok(portable)
        }
        Err(why) => {
            if let Some(why) = why {
                shell.line("");
                shell.line(&format!("Failed to download Node.js: {why}"));
                shell.line("");
                shell.line("You can install Node.js manually from https://nodejs.org");
                shell.line("Or download it yourself and set STRADA_NODE_PATH=<path-to-node.exe>");
            }
            Err(1)
        }
    };
    // `finally`.
    if shell.exists(&temp) {
        shell.remove_folder(&temp);
    }
    result
}

/// `[int]($nodeVer -replace '^v(\d+)\..*', '$1')`.
fn major(lines: &[String]) -> Result<i32, String> {
    let line = match lines {
        [] => return Ok(0),
        [line] => line,
        _ => {
            return Err(
                "Cannot convert the \"System.Object[]\" value of type \"System.Object[]\" to type \"System.Int32\"."
                    .to_owned(),
            );
        }
    };
    let number = Regex::new("^v(\\d+)\\..*", "i")
        .and_then(|mut version| version.replace(line, "$1"))
        .map_err(|e| e.message)?;
    let trimmed = sb_js::trim(&number);
    if trimmed.is_empty() {
        return Ok(0);
    }
    trimmed.parse().map_err(|_| {
        format!(
            "Cannot convert value \"{number}\" to type \"System.Int32\". Error: \"Input string was not in a correct format.\""
        )
    })
}

/// PowerShell's `-like`: `*`, `?`, `[set]` and the backtick escape, without case.
fn like(text: &[char], pattern: &[char]) -> bool {
    let Some((&first, rest)) = pattern.split_first() else {
        return text.is_empty();
    };
    if first == '*' {
        return (0..=text.len()).any(|at| like(text.get(at..).unwrap_or_default(), rest));
    }
    let Some((&c, after)) = text.split_first() else {
        return false;
    };
    match first {
        '?' => like(after, rest),
        '`' if !rest.is_empty() => {
            rest.first() == Some(&c) && like(after, rest.get(1..).unwrap_or_default())
        }
        '[' => {
            let Some(end) = rest.iter().position(|&p| p == ']') else {
                return c == '[' && like(after, rest);
            };
            let set = rest.get(..end).unwrap_or_default();
            let mut at = 0;
            let mut found = false;
            while let Some(&low) = set.get(at) {
                match (set.get(at + 1), set.get(at + 2)) {
                    (Some('-'), Some(&high)) => {
                        found |= (low..=high).contains(&c);
                        at += 3;
                    }
                    _ => {
                        found |= low == c;
                        at += 1;
                    }
                }
            }
            found && like(after, rest.get(end + 1..).unwrap_or_default())
        }
        _ => first == c && like(after, rest),
    }
}

/// `strada.ps1`. `script` is `$MyInvocation.MyCommand.Path`.
pub fn strada_ps1(shell: &mut dyn WindowsShell, script: &str, args: &[String]) -> i32 {
    let node = match find(shell) {
        Some(node) => node,
        None => match install(shell) {
            Ok(node) => node,
            Err(code) => return code,
        },
    };

    let verified = shell
        .node_version(&node)
        .and_then(|lines| Ok((major(&lines)?, lines.join(" "))));
    match verified {
        Ok((major, version)) if major < 20 => {
            shell.line(&format!("Strada requires Node.js 20+, but found {version}"));
            shell.line("Please update Node.js or set STRADA_NODE_PATH to a newer version.");
            return 1;
        }
        Ok(_) => {}
        Err(why) => {
            shell.line(&format!("Failed to verify Node.js at: {node}"));
            shell.line(&format!("Error: {why}"));
            return 1;
        }
    }

    let root = win32_dirname(script);
    shell.set_var("STRADA_NODE_PATH", &node);
    // `Split-Path -Parent`, which has nothing to say of a bare name.
    let named = node.replace('/', "\\");
    let dir = if named.contains('\\') {
        win32_dirname(&named)
    } else {
        String::new()
    };
    let path = shell.var("PATH").unwrap_or_default();
    let fold = |text: &str| sb_js::to_lower_case(text).chars().collect::<Vec<_>>();
    if !like(&fold(&path), &fold(&format!("*{dir}*"))) {
        shell.set_var("PATH", &format!("{dir};{path}"));
    }
    let argv = launcher_argv("powershell", script, args);
    shell.launch(&root, &node, &argv)
}
