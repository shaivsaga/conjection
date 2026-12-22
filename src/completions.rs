//! Shell completion scripts, generated from the command table.

use crate::cli::{Command, COMMANDS, GLOBAL_FLAGS};

fn words(command: &Command) -> String {
    let mut all: Vec<&str> = command.switches.to_vec();
    all.extend(command.values);
    all.push("--help");
    all.join(" ")
}

fn names() -> String {
    COMMANDS.map(|c| c.name).join(" ")
}

fn bash() -> String {
    let mut arms = String::new();
    for c in &COMMANDS {
        arms += &format!("        {}) list=\"{}\" ;;\n", c.name, words(c));
    }
    format!(
        "_conjection() {{
    local cur=${{COMP_WORDS[COMP_CWORD]}} cmd= word list=
    for word in \"${{COMP_WORDS[@]:1:COMP_CWORD-1}}\"; do
        case $word in -*) ;; *) cmd=$word; break ;; esac
    done
    case $cmd in
        \"\") list=\"{} {}\" ;;
{arms}    esac
    COMPREPLY=($(compgen -W \"$list\" -- \"$cur\"))
}}
complete -o default -F _conjection conjection
",
        names(),
        GLOBAL_FLAGS.join(" ")
    )
}

fn zsh() -> String {
    let mut list = String::new();
    let mut arms = String::new();
    for c in &COMMANDS {
        list += &format!("            '{}:{}'\n", c.name, c.summary);
        arms += &format!("        {}) compadd -- {} ;;\n", c.name, words(c));
    }
    format!(
        "#compdef conjection
_conjection() {{
    local word cmd=
    for word in ${{words[2,CURRENT-1]}}; do
        case $word in -*) ;; *) cmd=$word; break ;; esac
    done
    if [[ -z $cmd ]]; then
        local -a commands
        commands=(
{list}        )
        _describe command commands
        compadd -- {}
        return
    fi
    case $cmd in
{arms}    esac
    _files
}}
compdef _conjection conjection
",
        GLOBAL_FLAGS.join(" ")
    )
}

fn fish() -> String {
    let mut out = String::new();
    for flag in GLOBAL_FLAGS {
        if let Some(long) = flag.strip_prefix("--") {
            out += &format!("complete -c conjection -n __fish_use_subcommand -l {long}\n");
        }
    }
    for c in &COMMANDS {
        out += &format!(
            "complete -c conjection -n __fish_use_subcommand -a {} -d '{}'\n",
            c.name, c.summary
        );
        let seen = format!("'__fish_seen_subcommand_from {}'", c.name);
        let switches = c.switches.iter().chain(&["--help"]).map(|&f| (f, ""));
        for (flag, takes) in switches.chain(c.values.iter().map(|&f| (f, " -r"))) {
            if let Some(long) = flag.strip_prefix("--") {
                out += &format!("complete -c conjection -n {seen} -l {long}{takes}\n");
            }
        }
    }
    out
}

/// The script for `shell`: bash, zsh or fish.
pub fn script(shell: &str) -> Option<String> {
    match shell {
        "bash" => Some(bash()),
        "zsh" => Some(zsh()),
        "fish" => Some(fish()),
        _ => None,
    }
}
