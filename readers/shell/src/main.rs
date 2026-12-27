//! Tells which function calls which in shell, PowerShell and batch scripts. All of it comes from their syntax: a call is a
//! link only where the script itself says which function it is, and what is only known when it runs is named as that.

use anyhow::{Result, bail};
use forma_lines::{Asked, ended, hand_over};
use forma_shell::{bash, batch, powershell};

fn main() -> std::process::ExitCode {
    ended(run())
}

fn run() -> Result<()> {
    let asked = Asked::read(std::env::args().skip(1))?;
    if let Some(word) = asked.own.first() {
        bail!("it does not know the word {word}");
    }
    let mut out = String::new();
    for unit in &asked.units {
        let tell = match unit.rsplit_once('.').map(|(_, ending)| ending) {
            Some("sh" | "bash") => bash::tell,
            Some("ps1" | "psm1") => powershell::tell,
            Some("bat" | "cmd") => batch::tell,
            _ => bail!("{unit} is no script it can read"),
        };
        out += &tell(&asked.root, unit);
    }
    hand_over(&asked.out, &out)
}
