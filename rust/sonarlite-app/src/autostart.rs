//! Autostart via HKCU\...\Run, the same entries the former .NET app used. Enabling it also parks GG's
//! own Run entry (the official stack would otherwise start at login and fight with us);
//! disabling puts it back.

use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_ALL_ACCESS};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const PARKED_KEY: &str = r"Software\SonarLite\ParkedRun";
const OWN_VALUE: &str = "SonarLite";
const GG_VALUE: &str = "SteelSeriesGG";

fn hkcu() -> RegKey {
    RegKey::predef(HKEY_CURRENT_USER)
}

fn has_run_value(name: &str) -> bool {
    hkcu().open_subkey(RUN_KEY).and_then(|run| run.get_raw_value(name)).is_ok()
}

pub fn is_enabled() -> bool {
    has_run_value(OWN_VALUE)
}

/// True when GG has re-added its autostart entry (e.g. after a GG update).
pub fn is_gg_autostart_active() -> bool {
    has_run_value(GG_VALUE)
}

pub fn enable() -> std::io::Result<()> {
    let (run, _) = hkcu().create_subkey(RUN_KEY)?;
    let exe = std::env::current_exe()?;
    run.set_value(OWN_VALUE, &format!("\"{}\" --minimized", exe.display()))?;
    if let Ok(gg_command) = run.get_value::<String, _>(GG_VALUE) {
        let (parked, _) = hkcu().create_subkey(PARKED_KEY)?;
        parked.set_value(GG_VALUE, &gg_command)?;
        run.delete_value(GG_VALUE)?;
    }
    Ok(())
}

pub fn disable() -> std::io::Result<()> {
    let (run, _) = hkcu().create_subkey(RUN_KEY)?;
    let _ = run.delete_value(OWN_VALUE);
    if let Ok(parked) = hkcu().open_subkey_with_flags(PARKED_KEY, KEY_ALL_ACCESS)
        && let Ok(gg_command) = parked.get_value::<String, _>(GG_VALUE)
    {
        run.set_value(GG_VALUE, &gg_command)?;
        parked.delete_value(GG_VALUE)?;
    }
    Ok(())
}

/// GG's launch command, from its Run entry or our parked copy.
pub fn gg_command() -> Option<String> {
    let from_run = hkcu().open_subkey(RUN_KEY).and_then(|run| run.get_value::<String, _>(GG_VALUE));
    from_run
        .or_else(|_| hkcu().open_subkey(PARKED_KEY).and_then(|parked| parked.get_value::<String, _>(GG_VALUE)))
        .ok()
}

/// Splits a Run-style command line into the executable and the rest of the arguments.
pub fn split_command(command: &str) -> (String, String) {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        return match rest.find('"') {
            Some(end) => (rest[..end].to_owned(), rest[end + 1..].trim().to_owned()),
            None => (rest.to_owned(), String::new()),
        };
    }
    match command.split_once(' ') {
        Some((exe, args)) => (exe.to_owned(), args.to_owned()),
        None => (command.to_owned(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::split_command;

    #[test]
    fn splits_quoted_and_plain_commands() {
        assert_eq!(
            split_command(r#""C:\Program Files\GG\GGEZ.exe" -dataPath="C:\x" -auto=true"#),
            (r"C:\Program Files\GG\GGEZ.exe".into(), r#"-dataPath="C:\x" -auto=true"#.into())
        );
        assert_eq!(split_command("app.exe -a"), ("app.exe".into(), "-a".into()));
        assert_eq!(split_command("app.exe"), ("app.exe".into(), String::new()));
    }
}
