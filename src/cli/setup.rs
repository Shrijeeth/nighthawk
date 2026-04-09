use super::paths;
use std::path::{Path, PathBuf};

/// Supported shell identifiers.
const SUPPORTED_SHELLS: &[&str] = &["zsh", "bash", "fish", "powershell", "pwsh"];

/// Map shell name to plugin filename and rc file path.
fn shell_info(shell: &str) -> Result<(&str, PathBuf), String> {
    let home = dirs::home_dir().ok_or("Cannot determine home directory")?;
    match shell {
        "zsh" => Ok(("nighthawk.zsh", home.join(".zshrc"))),
        "bash" => Ok(("nighthawk.bash", home.join(".bashrc"))),
        "fish" => Ok((
            "nighthawk.fish",
            dirs::config_dir()
                .unwrap_or_else(|| home.join(".config"))
                .join("fish")
                .join("conf.d")
                .join("nighthawk.fish"),
        )),
        "powershell" => {
            // Windows PowerShell 5.1 uses Documents\WindowsPowerShell\
            let docs = dirs::document_dir().unwrap_or_else(|| home.join("Documents"));
            Ok((
                "nighthawk.ps1",
                docs.join("WindowsPowerShell")
                    .join("Microsoft.PowerShell_profile.ps1"),
            ))
        }
        "pwsh" => {
            // PowerShell 7+ uses Documents\PowerShell\
            let docs = dirs::document_dir().unwrap_or_else(|| home.join("Documents"));
            Ok((
                "nighthawk.ps1",
                docs.join("PowerShell")
                    .join("Microsoft.PowerShell_profile.ps1"),
            ))
        }
        _ => Err(format!(
            "Unknown shell: {shell}\nSupported: zsh, bash, fish, powershell, pwsh"
        )),
    }
}

/// Return the embedded shell plugin content for a given filename.
/// Plugins are compiled into the binary so setup works from anywhere.
fn plugin_content(filename: &str) -> Option<&'static str> {
    match filename {
        "nighthawk.zsh" => Some(include_str!("../../shells/nighthawk.zsh")),
        "nighthawk.bash" => Some(include_str!("../../shells/nighthawk.bash")),
        "nighthawk.fish" => Some(include_str!("../../shells/nighthawk.fish")),
        "nighthawk.ps1" => Some(include_str!("../../shells/nighthawk.ps1")),
        _ => None,
    }
}

/// Find the specs/ directory in the repo (for copying to config dir).
fn find_specs_dir() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            // Dev layout: target/debug/ -> repo root specs/
            let repo_specs = dir.join("../../specs");
            if repo_specs.exists() {
                return Some(repo_specs);
            }
        }
    }
    None
}

/// Extract embedded specs or copy from dev layout as fallback.
fn ensure_specs(dest_specs_dir: &Path) -> Result<bool, Box<dyn std::error::Error>> {
    // Try embedded specs first (works after cargo install)
    match super::embedded_specs::extract_specs(dest_specs_dir) {
        Ok(super::embedded_specs::ExtractResult::Extracted { .. }) => {
            return Ok(true);
        }
        Ok(super::embedded_specs::ExtractResult::AlreadyCurrent) => {
            return Ok(false);
        }
        Ok(super::embedded_specs::ExtractResult::NoEmbeddedSpecs) => {
            // Fall through to dev-layout fallback
        }
        Err(e) => {
            eprintln!("Warning: could not extract embedded specs: {e}");
            // Fall through to dev-layout fallback
        }
    }

    // Dev-layout fallback: copy from repo specs/ directory
    let source = match find_specs_dir() {
        Some(d) => d,
        None => return Ok(false),
    };

    std::fs::create_dir_all(dest_specs_dir)?;

    let mut copied = 0;
    for entry in std::fs::read_dir(&source)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().map(|e| e == "json").unwrap_or(false) {
            let dest = dest_specs_dir.join(entry.file_name());
            std::fs::copy(&path, &dest)?;
            copied += 1;
        }
    }

    if copied > 0 {
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Default config.toml content with documented options.
const DEFAULT_CONFIG: &str = r#"# nighthawk configuration
# See: https://github.com/SushaanthSrinivasan/nighthawk

[daemon]
# log_level = "info"          # trace, debug, info, warn, error

[tiers]
# enable_history = true       # Tier 0: shell history prefix match
# enable_specs = true         # Tier 1: CLI spec lookup
# enable_local_llm = false    # Tier 2: local LLM (requires --features local-llm)
# enable_cloud = false        # Tier 3: cloud API (not yet implemented)

# Uncomment and configure to enable local LLM completions.
# Requires: cargo install nighthawk --features local-llm
# [local_llm]
# endpoint = "http://localhost:11434/v1"  # ollama default
# model = "qwen2.5-coder:1.5b"
# budget_ms = 500
# temperature = 0.0
# max_tokens = 64
"#;

/// Create a default config.toml if one doesn't exist yet.
fn ensure_config() -> Result<bool, Box<dyn std::error::Error>> {
    let config_path = paths::config_dir().join("config.toml");
    if config_path.exists() {
        return Ok(false);
    }
    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&config_path, DEFAULT_CONFIG)?;
    Ok(true)
}

/// Platform-appropriate binary names for nh and nighthawk-daemon.
fn binary_names() -> (&'static str, &'static str) {
    if cfg!(windows) {
        ("nh.exe", "nighthawk-daemon.exe")
    } else {
        ("nh", "nighthawk-daemon")
    }
}

/// Find all nighthawk binaries next to the current exe.
/// Returns (nh_path, daemon_path) if both exist.
fn find_own_binaries() -> Option<(PathBuf, PathBuf)> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let (nh_name, daemon_name) = binary_names();
    let nh = dir.join(nh_name);
    let daemon = dir.join(daemon_name);
    if nh.exists() && daemon.exists() {
        Some((nh, daemon))
    } else {
        None
    }
}

/// Copy nighthawk binaries to the standard install directory.
/// Returns the install directory path, or None if binaries weren't found.
fn install_binaries() -> Result<Option<PathBuf>, Box<dyn std::error::Error>> {
    let (nh_src, daemon_src) = match find_own_binaries() {
        Some(pair) => pair,
        None => {
            eprintln!("Note: could not find binaries next to nh, skipping install to PATH");
            return Ok(None);
        }
    };

    let bin_dir = paths::bin_dir();

    // If we're already running from the install dir, skip the copy
    if let Ok(exe) = std::env::current_exe() {
        if let Ok(exe_canon) = exe.canonicalize() {
            if let Ok(bin_canon) = bin_dir.canonicalize() {
                if exe_canon.starts_with(&bin_canon) {
                    return Ok(Some(bin_dir));
                }
            }
        }
    }

    std::fs::create_dir_all(&bin_dir)?;

    let (nh_name, daemon_name) = binary_names();
    std::fs::copy(&nh_src, bin_dir.join(nh_name))?;
    std::fs::copy(&daemon_src, bin_dir.join(daemon_name))?;

    println!("Installed binaries to {}", bin_dir.display());

    Ok(Some(bin_dir))
}

/// Generate the PATH addition line for a given shell and directory.
fn path_line(shell: &str, bin_dir: &Path) -> String {
    let dir_str = bin_dir.to_string_lossy();
    match shell {
        "powershell" | "pwsh" => format!(
            "\n# nighthawk \u{2014} add to PATH\n\
             if ($env:Path -notlike \"*{}*\") {{ $env:Path = \"{};$env:Path\" }}\n",
            dir_str, dir_str
        ),
        "fish" => format!(
            "\n# nighthawk \u{2014} add to PATH\nfish_add_path \"{}\"\n",
            dir_str
        ),
        _ => format!(
            "\n# nighthawk \u{2014} add to PATH\nexport PATH=\"{}:$PATH\"\n",
            dir_str
        ),
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Shell detection helpers (for interactive wizard)
// ─────────────────────────────────────────────────────────────────────────────

/// Friendly display name for a shell identifier.
fn shell_display_name(shell: &str) -> &str {
    match shell {
        "zsh" => "Zsh",
        "bash" => "Bash",
        "fish" => "Fish",
        "powershell" => "PowerShell (5.1 / Windows)",
        "pwsh" => "PowerShell 7+ (pwsh)",
        _ => shell,
    }
}

/// Map a display name back to its canonical shell identifier.
/// This is the inverse of `shell_display_name()` and avoids fragile
/// `.to_lowercase()` conversions on user-facing labels.
fn display_name_to_shell(display: &str) -> Option<&'static str> {
    match display {
        "Zsh" => Some("zsh"),
        "Bash" => Some("bash"),
        "Fish" => Some("fish"),
        "PowerShell (5.1 / Windows)" => Some("powershell"),
        "PowerShell 7+ (pwsh)" => Some("pwsh"),
        _ => None,
    }
}

/// Normalize raw shell paths / names into a supported identifier.
/// For example: "/usr/bin/zsh" -> "zsh", "pwsh.exe" -> "pwsh".
fn normalize_shell_name(raw: &str) -> String {
    // Extract the binary name from a path (e.g., /usr/bin/zsh -> zsh)
    let name = raw
        .rsplit('/')
        .next()
        .unwrap_or(raw)
        .rsplit('\\')
        .next()
        .unwrap_or(raw);

    // Strip .exe suffix on Windows
    let name = name.strip_suffix(".exe").unwrap_or(name);

    // Lowercase for consistent matching
    name.to_lowercase()
}

/// Try to detect the current shell from environment variables.
/// Returns `Some("zsh")` etc. if a supported shell is detected, `None` otherwise.
fn detect_shell() -> Option<String> {
    // 1. Check specific env vars first (most reliable)
    if std::env::var("ZSH_VERSION").is_ok() {
        return Some("zsh".to_string());
    }
    if std::env::var("BASH_VERSION").is_ok() {
        return Some("bash".to_string());
    }
    if std::env::var("FISH_VERSION").is_ok() {
        return Some("fish".to_string());
    }
    // PowerShell sets PSModulePath
    if std::env::var("PSModulePath").is_ok() {
        // Distinguish 5.1 vs 7+: check if pwsh is on PATH
        if let Ok(path) = std::env::var("PATH") {
            if path.to_lowercase().contains("powershell\\7")
                || path.to_lowercase().contains("powershell/7")
            {
                return Some("pwsh".to_string());
            }
        }
        return Some("powershell".to_string());
    }

    // 2. Fall back to $SHELL (common on Unix)
    if let Ok(shell_var) = std::env::var("SHELL") {
        let normalized = normalize_shell_name(&shell_var);
        if SUPPORTED_SHELLS.contains(&normalized.as_str()) {
            return Some(normalized);
        }
    }

    None
}

/// Count the number of JSON spec files in the specs directory.
fn count_specs(specs_dir: &Path) -> usize {
    std::fs::read_dir(specs_dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.path()
                        .extension()
                        .map(|ext| ext == "json")
                        .unwrap_or(false)
                })
                .count()
        })
        .unwrap_or(0)
}

// ─────────────────────────────────────────────────────────────────────────────
// Interactive setup wizard
// ─────────────────────────────────────────────────────────────────────────────

/// Interactive setup wizard launched when `nh setup` is run with no arguments.
/// Returns `Err` if any critical setup step fails (plugin install, shell config).
/// The daemon is only started after all critical steps succeed.
pub fn setup_interactive() -> Result<(), Box<dyn std::error::Error>> {
    use dialoguer::{Confirm, Select};

    println!();
    println!("Welcome to nighthawk! Let's get you set up.");
    println!();

    // ── Step 1: Detect or prompt for shell ──
    let shell = match detect_shell() {
        Some(detected) => {
            let display = shell_display_name(&detected);
            let confirmed = Confirm::new()
                .with_prompt(format!("Detected shell: {display}. Is this correct?"))
                .default(true)
                .interact()?;

            if confirmed {
                detected
            } else {
                prompt_shell_selection()?
            }
        }
        None => {
            println!("Could not auto-detect your shell.");
            prompt_shell_selection()?
        }
    };

    let display = shell_display_name(&shell);
    println!();
    println!("Setting up nighthawk for {display}...");
    println!();

    // Track whether any critical step failed
    let mut has_critical_failure = false;
    let mut steps_ok: Vec<String> = Vec::new();
    let mut steps_warn: Vec<String> = Vec::new();

    // ── Step 2: Install shell plugin (CRITICAL) ──
    match install_plugin(&shell) {
        Ok(()) => {
            println!("  \u{2713} Installed shell plugin");
            steps_ok.push("Shell plugin installed".to_string());
        }
        Err(e) => {
            println!("  \u{2717} Shell plugin: {e}");
            steps_warn.push(format!("Shell plugin failed: {e}"));
            has_critical_failure = true;
        }
    }

    // ── Step 3: Copy specs ──
    let specs_dest = paths::specs_dir();
    match ensure_specs(&specs_dest) {
        Ok(true) => {
            let n = count_specs(&specs_dest);
            println!("  \u{2713} Copied {n} CLI specs");
            steps_ok.push(format!("{n} CLI specs installed"));
        }
        Ok(false) => {
            println!("  \u{2713} CLI specs already up to date");
            steps_ok.push("CLI specs already up to date".to_string());
        }
        Err(e) => {
            println!("  \u{2717} Specs: {e}");
            steps_warn.push(format!("Specs failed: {e}"));
        }
    }

    // ── Step 4: Create default config ──
    match ensure_config() {
        Ok(true) => {
            println!("  \u{2713} Created default config");
            steps_ok.push("Default config created".to_string());
        }
        Ok(false) => {
            println!("  \u{2713} Config already exists");
            steps_ok.push("Config already exists".to_string());
        }
        Err(e) => {
            println!("  \u{2717} Config: {e}");
            steps_warn.push(format!("Config creation failed: {e}"));
        }
    }

    // ── Step 5: Install binaries ──
    let installed_bin_dir = match install_binaries() {
        Ok(Some(dir)) => {
            println!("  \u{2713} Installed binaries to {}", dir.display());
            steps_ok.push(format!("Binaries installed to {}", dir.display()));
            Some(dir)
        }
        Ok(None) => {
            println!("  - Skipped binary install (not applicable)");
            None
        }
        Err(e) => {
            println!("  \u{2717} Binary install: {e}");
            steps_warn.push(format!("Binary install failed: {e}"));
            None
        }
    };

    // ── Step 6: Configure rc file (source line + PATH) (CRITICAL) ──
    match configure_shell_rc(&shell, installed_bin_dir.as_deref()) {
        Ok(msg) => {
            println!("  \u{2713} {msg}");
            steps_ok.push(msg);
        }
        Err(e) => {
            println!("  \u{2717} Shell config: {e}");
            steps_warn.push(format!("Shell config failed: {e}"));
            has_critical_failure = true;
        }
    }

    // ── Step 7: Start daemon (only if critical steps succeeded) ──
    if has_critical_failure {
        println!("  - Skipped daemon start (critical setup steps failed)");
        steps_warn.push("Daemon not started due to prior failures".to_string());
    } else {
        match super::daemon_ctl::start() {
            Ok(()) => {
                println!("  \u{2713} Daemon started");
                steps_ok.push("Daemon started".to_string());
            }
            Err(e) => {
                println!("  \u{2717} Daemon: {e}");
                steps_warn.push(format!("Daemon failed to start: {e}"));
            }
        }
    }

    // ── Summary ──
    println!();
    if steps_warn.is_empty() {
        println!("Done! All {} steps completed successfully.", steps_ok.len());
    } else {
        println!(
            "Done! {} steps succeeded, {} warnings:",
            steps_ok.len(),
            steps_warn.len()
        );
        for w in &steps_warn {
            println!("  \u{26a0} {w}");
        }
    }
    println!();
    println!("Restart your shell to activate nighthawk.");
    println!();

    // Return Err if any critical step failed so the CLI exits with code 1
    if has_critical_failure {
        Err("Setup completed with critical failures. See warnings above.".into())
    } else {
        Ok(())
    }
}

/// Prompt the user to select a shell from the supported list.
/// Uses explicit display-name-to-identifier mapping (Bug #5 fix)
/// instead of fragile `.to_lowercase()` on labels.
fn prompt_shell_selection() -> Result<String, Box<dyn std::error::Error>> {
    use dialoguer::Select;

    let display_names: Vec<&str> = SUPPORTED_SHELLS
        .iter()
        .map(|s| shell_display_name(s))
        .collect();

    let selection = Select::new()
        .with_prompt("Which shell do you use?")
        .items(&display_names)
        .default(0)
        .interact()?;

    // Use the index into SUPPORTED_SHELLS directly for a safe mapping.
    // This is equivalent to display_name_to_shell() but using the index
    // avoids any possible mismatch between display string and identifier.
    Ok(SUPPORTED_SHELLS[selection].to_string())
}

/// Install the shell plugin file to the plugin directory.
fn install_plugin(shell: &str) -> Result<(), Box<dyn std::error::Error>> {
    let (plugin_filename, _) =
        shell_info(shell).map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;

    let content = plugin_content(plugin_filename)
        .ok_or(format!("No embedded plugin for: {plugin_filename}"))?;

    let plugin_dest = paths::plugin_dir().join(plugin_filename);
    if let Some(parent) = plugin_dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Normalize CRLF -> LF for consistent cross-platform behavior
    std::fs::write(&plugin_dest, content.replace("\r\n", "\n"))?;

    Ok(())
}

/// Configure the shell's rc file with the source line and PATH entry.
/// Returns a human-readable message on success.
fn configure_shell_rc(
    shell: &str,
    installed_bin_dir: Option<&Path>,
) -> Result<String, Box<dyn std::error::Error>> {
    let (plugin_filename, rc_path) =
        shell_info(shell).map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;

    let plugin_dest = paths::plugin_dir().join(plugin_filename);

    // Fish uses conf.d — no rc file editing needed
    if shell == "fish" {
        if let Some(bin_dir) = installed_bin_dir {
            let fish_path_line = path_line("fish", bin_dir);
            let fish_conf_dir = dirs::config_dir()
                .unwrap_or_else(|| {
                    dirs::home_dir()
                        .unwrap_or_else(|| PathBuf::from("."))
                        .join(".config")
                })
                .join("fish")
                .join("conf.d");
            let path_conf = fish_conf_dir.join("nighthawk_path.fish");
            if !path_conf.exists() {
                std::fs::create_dir_all(&fish_conf_dir)?;
                std::fs::write(&path_conf, fish_path_line)?;
                return Ok(format!("Added PATH to {}", path_conf.display()));
            }
        }
        return Ok(format!("Fish plugin installed to {}", rc_path.display()));
    }

    let source_line = if shell == "powershell" || shell == "pwsh" {
        format!(
            "\n# nighthawk \u{2014} terminal autocomplete\n. \"{}\"\n",
            plugin_dest.display()
        )
    } else {
        format!(
            "\n# nighthawk \u{2014} terminal autocomplete\nsource \"{}\"\n",
            plugin_dest.display()
        )
    };

    let rc_contents = if rc_path.exists() {
        std::fs::read_to_string(&rc_path).unwrap_or_default()
    } else {
        String::new()
    };

    let already_configured = rc_path.exists() && rc_contents.contains(plugin_filename);

    let needs_path = installed_bin_dir
        .as_ref()
        .is_some_and(|bin_dir| !rc_contents.contains(&bin_dir.to_string_lossy().to_string()));

    if already_configured && !needs_path {
        return Ok(format!("Already configured in {}", rc_path.display()));
    }

    if let Some(parent) = rc_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&rc_path)?;

    if !already_configured {
        std::io::Write::write_all(&mut file, source_line.as_bytes())?;
    }

    if needs_path {
        if let Some(bin_dir) = installed_bin_dir {
            let pl = path_line(shell, bin_dir);
            std::io::Write::write_all(&mut file, pl.as_bytes())?;
        }
    }

    if already_configured {
        Ok(format!("Added PATH to {}", rc_path.display()))
    } else {
        Ok(format!("Configured {}", rc_path.display()))
    }
}

/// Non-interactive setup for a specific shell.
/// Called by `nh setup <shell>`. Delegates to the same `install_plugin()`
/// and `configure_shell_rc()` helpers used by the interactive wizard to
/// ensure consistent behavior (Bug #4 fix).
pub fn setup_shell(shell: &str) -> Result<(), Box<dyn std::error::Error>> {
    // 1. Install shell plugin (shared helper)
    install_plugin(shell)?;
    let (plugin_filename, _) =
        shell_info(shell).map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
    println!("Installed plugin to {}", paths::plugin_dir().join(plugin_filename).display());

    // 2. Copy specs if needed
    let specs_dest = paths::specs_dir();
    match ensure_specs(&specs_dest) {
        Ok(true) => println!("Installed specs to {}", specs_dest.display()),
        Ok(false) => {} // Already there or source not found
        Err(e) => eprintln!("Warning: could not copy specs: {e}"),
    }

    // 3. Create default config.toml if missing
    match ensure_config() {
        Ok(true) => println!(
            "Created config at {}",
            paths::config_dir().join("config.toml").display()
        ),
        Ok(false) => {} // Already exists
        Err(e) => eprintln!("Warning: could not create config: {e}"),
    }

    // 4. Install binaries to standard location
    let installed_bin_dir = match install_binaries() {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("Warning: could not install binaries: {e}");
            None
        }
    };

    // 5. Configure rc file (shared helper — same logic as interactive wizard)
    match configure_shell_rc(shell, installed_bin_dir.as_deref()) {
        Ok(msg) => println!("{msg}"),
        Err(e) => eprintln!("Warning: could not configure shell: {e}"),
    }

    // 6. Start the daemon so it's ready when the user opens a new shell
    match super::daemon_ctl::start() {
        Ok(()) => {}
        Err(e) => eprintln!("Warning: could not start daemon: {e}"),
    }

    println!("\nRestart your shell to activate nighthawk.");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- Existing tests (backward compatibility) ---

    #[test]
    fn powershell_shell_info_returns_ps1_plugin() {
        let (filename, _) = shell_info("powershell").unwrap();
        assert_eq!(filename, "nighthawk.ps1");
    }

    #[test]
    fn pwsh_shell_info_returns_ps1_plugin() {
        let (filename, _) = shell_info("pwsh").unwrap();
        assert_eq!(filename, "nighthawk.ps1");
    }

    #[test]
    fn powershell_and_pwsh_use_same_plugin_file() {
        let (file1, _) = shell_info("powershell").unwrap();
        let (file2, _) = shell_info("pwsh").unwrap();
        assert_eq!(file1, file2);
    }

    #[test]
    fn powershell_and_pwsh_use_different_profile_dirs() {
        let (_, ps51_path) = shell_info("powershell").unwrap();
        let (_, pwsh_path) = shell_info("pwsh").unwrap();
        let ps51_str = ps51_path.to_string_lossy();
        let pwsh_str = pwsh_path.to_string_lossy();
        assert!(
            ps51_str.contains("WindowsPowerShell"),
            "PS 5.1 should use WindowsPowerShell, got: {ps51_str}"
        );
        assert!(
            pwsh_str.contains("PowerShell") && !pwsh_str.contains("WindowsPowerShell"),
            "pwsh should use PowerShell (not WindowsPowerShell), got: {pwsh_str}"
        );
    }

    #[test]
    fn powershell_profile_path_ends_correctly() {
        let (_, path) = shell_info("powershell").unwrap();
        let path_str = path.to_string_lossy();
        assert!(
            path_str.contains("WindowsPowerShell")
                && path_str.contains("Microsoft.PowerShell_profile.ps1"),
            "Unexpected profile path: {path_str}"
        );
    }

    #[test]
    fn powershell_source_line_uses_dot_source() {
        let plugin_path = PathBuf::from(r"C:\Users\test\nighthawk.ps1");
        let source_line = format!(
            "\n# nighthawk \u{2014} terminal autocomplete\n. \"{}\"\n",
            plugin_path.display()
        );
        assert!(source_line.contains(". \""), "Should use dot-source syntax");
        assert!(
            !source_line.contains("source "),
            "Should not use bash source syntax"
        );
    }

    #[test]
    fn unknown_shell_returns_error() {
        assert!(shell_info("nushell_unknown").is_err());
    }

    #[test]
    fn zsh_still_works() {
        let (filename, _) = shell_info("zsh").unwrap();
        assert_eq!(filename, "nighthawk.zsh");
    }

    // --- PATH line tests ---

    #[test]
    fn path_line_zsh_exports_path() {
        let line = path_line("zsh", Path::new("/home/user/.local/bin"));
        assert!(line.contains("export PATH=\"/home/user/.local/bin:$PATH\""));
    }

    #[test]
    fn path_line_bash_exports_path() {
        let line = path_line("bash", Path::new("/home/user/.local/bin"));
        assert!(line.contains("export PATH=\"/home/user/.local/bin:$PATH\""));
    }

    #[test]
    fn path_line_powershell_uses_env_path() {
        let line = path_line(
            "powershell",
            Path::new(r"C:\Users\test\AppData\Local\Programs\nighthawk"),
        );
        assert!(line.contains("$env:Path"));
        assert!(line.contains("-notlike"));
    }

    #[test]
    fn path_line_pwsh_same_as_powershell() {
        let dir = Path::new("/some/dir");
        assert_eq!(path_line("pwsh", dir), path_line("powershell", dir));
    }

    #[test]
    fn path_line_fish_uses_fish_add_path() {
        let line = path_line("fish", Path::new("/home/user/.local/bin"));
        assert!(line.contains("fish_add_path"));
    }

    #[test]
    fn bin_dir_returns_valid_path() {
        let dir = paths::bin_dir();
        let dir_str = dir.to_string_lossy();
        if cfg!(windows) {
            assert!(
                dir_str.contains("Programs") && dir_str.contains("nighthawk"),
                "Expected Windows install path, got: {dir_str}"
            );
        } else {
            assert!(
                dir_str.contains(".local") && dir_str.contains("bin"),
                "Expected Unix install path, got: {dir_str}"
            );
        }
    }

    // --- New tests for interactive setup helpers ---

    #[test]
    fn normalize_known_shells() {
        assert_eq!(normalize_shell_name("/usr/bin/zsh"), "zsh");
        assert_eq!(normalize_shell_name("/bin/bash"), "bash");
        assert_eq!(normalize_shell_name("/usr/local/bin/fish"), "fish");
        assert_eq!(normalize_shell_name("pwsh"), "pwsh");
        assert_eq!(normalize_shell_name("powershell"), "powershell");
    }

    #[test]
    fn normalize_strips_exe_suffix() {
        assert_eq!(normalize_shell_name("pwsh.exe"), "pwsh");
        assert_eq!(normalize_shell_name("powershell.exe"), "powershell");
    }

    #[test]
    fn normalize_is_case_insensitive() {
        assert_eq!(normalize_shell_name("ZSH"), "zsh");
        assert_eq!(normalize_shell_name("BASH"), "bash");
        assert_eq!(normalize_shell_name("Fish"), "fish");
    }

    #[test]
    fn normalize_unknown_shell_passes_through() {
        assert_eq!(normalize_shell_name("nushell"), "nushell");
        assert_eq!(normalize_shell_name("/usr/bin/nu"), "nu");
    }

    #[test]
    fn shell_display_name_maps_correctly() {
        assert_eq!(shell_display_name("zsh"), "Zsh");
        assert_eq!(shell_display_name("bash"), "Bash");
        assert_eq!(shell_display_name("fish"), "Fish");
        assert_eq!(shell_display_name("powershell"), "PowerShell (5.1 / Windows)");
        assert_eq!(shell_display_name("pwsh"), "PowerShell 7+ (pwsh)");
    }

    #[test]
    fn shell_display_name_unknown_returns_input() {
        assert_eq!(shell_display_name("nushell"), "nushell");
    }

    #[test]
    fn supported_shells_list_is_complete() {
        // All shells in SUPPORTED_SHELLS must be recognized by shell_info
        for &shell in SUPPORTED_SHELLS {
            assert!(
                shell_info(shell).is_ok(),
                "{shell} is in SUPPORTED_SHELLS but not recognized by shell_info"
            );
        }
    }

    #[test]
    fn count_specs_handles_missing_dir() {
        let nonexistent = Path::new("/tmp/nighthawk_nonexistent_dir_xyz");
        assert_eq!(count_specs(nonexistent), 0);
    }

    #[test]
    fn count_specs_counts_json_files() {
        let tmp = std::env::temp_dir().join("nighthawk_test_count_specs");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("git.json"), "{}").unwrap();
        std::fs::write(tmp.join("curl.json"), "{}").unwrap();
        std::fs::write(tmp.join("readme.txt"), "ignore").unwrap();
        assert_eq!(count_specs(&tmp), 2);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detect_shell_returns_supported_or_none() {
        // detect_shell should return either None or a supported shell
        if let Some(shell) = detect_shell() {
            assert!(
                SUPPORTED_SHELLS.contains(&shell.as_str()),
                "detect_shell returned unsupported shell: {shell}"
            );
        }
    }

    // --- Bug #5 fix: display_name_to_shell mapping tests ---

    #[test]
    fn display_name_to_shell_maps_all_supported() {
        // Every SUPPORTED_SHELLS entry must round-trip through display name
        for &shell in SUPPORTED_SHELLS {
            let display = shell_display_name(shell);
            let back = display_name_to_shell(display);
            assert_eq!(
                back,
                Some(shell),
                "display_name_to_shell({display:?}) should map back to {shell:?}"
            );
        }
    }

    #[test]
    fn display_name_to_shell_unknown_returns_none() {
        assert_eq!(display_name_to_shell("Nushell"), None);
        assert_eq!(display_name_to_shell(""), None);
    }

    // --- Bug #1 fix: test_setup_interactive_no_tty ---
    // This test verifies that setup_interactive() does not silently succeed
    // when no TTY is available. We wrap in catch_unwind to handle both the
    // Err (dialoguer returns an error) and panic (dialoguer panics) cases.
    // The test passes as long as setup_interactive() does NOT return Ok(()).
    #[test]
    fn test_setup_interactive_no_tty() {
        let result = std::panic::catch_unwind(|| setup_interactive());
        match result {
            // Function returned without panicking
            Ok(inner) => {
                // It should be Err since there is no TTY for dialoguer
                assert!(
                    inner.is_err(),
                    "setup_interactive() should return Err without a TTY, got Ok(())"
                );
            }
            // Function panicked (dialoguer panic on missing TTY) — acceptable
            Err(_) => {
                // Panic is an acceptable failure mode; the test passes
                // because the function did not silently return Ok(()).
            }
        }
    }
}
