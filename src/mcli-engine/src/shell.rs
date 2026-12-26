//! Just enough of shell syntax to see which files a command line would read.

use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 3;

/// One word, quoted so that `reads` sees it as one.
pub(crate) fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    /// `<`: the next word is read.
    Input,
    /// `>`, `>>`: the next word is written.
    Output,
    /// Ends a command.
    Break,
}

fn tokens(line: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut quoted: Option<char> = None;
    let mut chars = line.chars().peekable();
    macro_rules! end {
        () => {
            if std::mem::take(&mut started) {
                out.push(Token::Word(std::mem::take(&mut word)));
            }
        };
    }
    while let Some(c) = chars.next() {
        // A substitution runs even inside double quotes.
        let substitution = c == '`' || (c == '$' && chars.peek() == Some(&'('));
        if substitution && quoted != Some('\'') {
            if c == '$' {
                chars.next();
            }
            // `$(pwd)` names the directory rather than reading anything.
            let mut rest = chars.clone();
            if "pwd)".chars().all(|p| rest.next() == Some(p)) {
                chars = rest;
                word.push_str("$PWD");
                started = true;
                continue;
            }
            end!();
            out.push(Token::Break);
            quoted = None;
            continue;
        }
        match (quoted, c) {
            (Some(q), _) if c == q => quoted = None,
            (Some('"'), '\\') if matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => {
                word.extend(chars.next());
            }
            (Some(_), _) => word.push(c),
            (None, '\'' | '"') => {
                quoted = Some(c);
                started = true;
            }
            (None, '\\') => {
                if let Some(next) = chars.next().filter(|&n| n != '\n') {
                    word.push(next);
                    started = true;
                }
            }
            (None, ' ' | '\t' | '\r') => {
                end!();
            }
            (None, ';' | '|' | '&' | '\n' | '(' | ')') => {
                end!();
                out.push(Token::Break);
            }
            (None, '<') => {
                end!();
                out.push(Token::Input);
            }
            (None, '>') => {
                end!();
                out.push(Token::Output);
            }
            (None, _) => {
                word.push(c);
                started = true;
            }
        }
    }
    end!();
    out
}

/// Words the line would read, each with the directory it would be read from.
pub(crate) fn reads(line: &str, cwd: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    scan(line, cwd.to_path_buf(), 0, &mut out);
    out
}

fn scan(line: &str, mut cwd: PathBuf, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    let mut command: Vec<String> = Vec::new();
    let mut redirect = None;
    for token in tokens(line).into_iter().chain([Token::Break]) {
        match token {
            Token::Word(word) => match redirect.take() {
                Some(Token::Input) => out.push((word, cwd.clone())),
                Some(_) => {}
                None => command.push(word),
            },
            Token::Input | Token::Output => redirect = Some(token),
            Token::Break => {
                redirect = None;
                simple(&std::mem::take(&mut command), &mut cwd, depth, out);
            }
        }
    }
}

/// One command without its redirections.
fn simple(words: &[String], cwd: &mut PathBuf, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    // Assignments and prefixes come before the program that matters.
    let start = words.iter().position(|w| {
        !matches!(
            w.as_str(),
            "sudo" | "env" | "command" | "nohup" | "time" | "exec" | "xargs" | "then" | "do"
        ) && !w.starts_with('-')
            && !w.split_once('=').is_some_and(|(name, _)| {
                name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            })
    });
    let Some(start) = start else { return };
    let program = words[start].rsplit('/').next().unwrap_or_default();
    let arguments = &words[start + 1..];
    let mut skip = 0;
    match program {
        // These show names or change metadata, not content.
        "ls" | "rm" | "touch" | "chmod" | "chown" | "stat" | "test" | "[" | "mkdir" | "echo"
        | "printf" => return,
        "cd" => {
            if let Some(to) = arguments.first() {
                cwd.push(to);
            }
            return;
        }
        "git" => {
            let subcommand = arguments.iter().find(|a| !a.starts_with('-'));
            if matches!(
                subcommand.map(String::as_str),
                Some("add" | "rm" | "status" | "check-ignore" | "ls-files")
            ) {
                return;
            }
        }
        // The first operand is a pattern, not a file.
        "grep" | "egrep" | "fgrep" | "rg" => {
            let given = arguments.iter().any(|a| a == "-e" || a == "-f");
            skip = usize::from(!given);
        }
        "sh" | "bash" | "zsh" | "dash" | "eval" if depth < MAX_DEPTH => {
            let code = if program == "eval" {
                Some(arguments.join(" "))
            } else {
                arguments
                    .iter()
                    .position(|a| a.starts_with('-') && !a.starts_with("--") && a.ends_with('c'))
                    .and_then(|i| arguments.get(i + 1).cloned())
            };
            if let Some(code) = code {
                scan(&code, cwd.clone(), depth + 1, out);
                return;
            }
        }
        _ => {}
    }
    // The program itself may be a script that is sourced or run by path.
    for argument in arguments {
        if !argument.starts_with('-') && skip > 0 {
            skip -= 1;
            continue;
        }
        // `--data=@file`, `@file` and `rev:path` name a file too.
        let value = match argument.split_once('=') {
            Some((_, value)) => value,
            None => argument,
        };
        let value = value.trim_start_matches('@');
        let value = match value.split_once(':') {
            Some((_, path)) if program == "git" => path,
            _ => value,
        };
        out.push((value.to_owned(), cwd.clone()));
    }
}
