// ============================================================================
// Module:       shell
// Description:  The files, folders and packages a shell command names.
//
// Dependencies: crate::repo (which decides what is really a path)
// ============================================================================

//! Reading a shell command for the places it touches.
//!
//! Agents do much of their reading through the shell: in the strobe session
//! this was built against, 208 of about 390 tool calls were shell commands.
//! Leaving them out would leave most of the map dark.
//!
//! This is not a shell parser. It splits a command into words and keeps the
//! ones that name something in the repository, so a wrong split costs a
//! missed file rather than an invented one. Two things are left out on
//! purpose: the body of a here-document, which is text being written rather
//! than files being read, and `git add`, `commit` and `push`, which name
//! files without looking at them.

use crate::activity::Target;
use crate::repo::Repo;

/// What a command touches.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Named {
    /// Files and folders in the repository, each once, in order.
    pub places: Vec<(String, Target)>,
    /// Areas whose package cargo was pointed at with `-p`.
    pub packages: Vec<String>,
}

/// One word of a command, or the boundary between two commands.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    /// A word, without its quotes.
    Word(String),
    /// `;`, `&&`, `|`, a newline: the next word starts a new command.
    Break,
}

/// `command` with the bodies of its here-documents removed.
fn without_heredocs(command: &str) -> String {
    let mut kept = String::with_capacity(command.len());
    let mut until: Option<String> = None;
    for line in command.lines() {
        if let Some(end) = &until {
            if line.trim() == end {
                until = None;
            }
            continue;
        }
        kept.push_str(line);
        kept.push('\n');
        // `<<<` is a here-string: its text is on the same line.
        if let Some((_, rest)) = line.split_once("<<")
            && !rest.starts_with('<')
        {
            let word: String = rest
                .trim_start_matches('-')
                .trim_start()
                .trim_start_matches(['\'', '"', '\\'])
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !word.is_empty() {
                until = Some(word);
            }
        }
    }
    kept
}

/// Splits a command into words and command boundaries.
fn tokens(command: &str) -> Vec<Token> {
    let mut found = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let flush = |word: &mut String, found: &mut Vec<Token>| {
        if !word.is_empty() {
            found.push(Token::Word(std::mem::take(word)));
        }
    };
    for c in command.chars() {
        match (quote, c) {
            (Some(open), _) if c == open => quote = None,
            (Some(_), _) => word.push(c),
            (None, '\'' | '"') => quote = Some(c),
            (None, ';' | '|' | '&' | '\n' | '(' | ')' | '`') => {
                // A line ending in `\` or a backtick carries on.
                if c == '\n' && word == "\\" {
                    word.clear();
                    continue;
                }
                flush(&mut word, &mut found);
                found.push(Token::Break);
            }
            (None, '<' | '>' | '=' | ',') => flush(&mut word, &mut found),
            (None, _) if c.is_whitespace() => flush(&mut word, &mut found),
            (None, _) => word.push(c),
        }
    }
    flush(&mut word, &mut found);
    found
}

/// The path in a word: without a `HEAD:` in front, a `:120` behind, or a
/// glob, which stands for the folder it searches.
fn path_in(word: &str) -> &str {
    let mut path = word;
    while let Some((head, tail)) = path.rsplit_once(':') {
        if !head.is_empty() && tail.chars().all(|c| c.is_ascii_digit() || c == '-') {
            path = head;
        } else if head.len() > 1 {
            path = tail;
        } else {
            break;
        }
    }
    match path.find(['*', '?', '{', '[']) {
        Some(glob) => path
            .get(..glob)
            .and_then(|fixed| fixed.rsplit_once('/'))
            .map_or("", |(folder, _)| folder),
        None => path,
    }
}

/// Whether a word is shaped like a path. A bare `docs` in a sentence is a
/// word that happens to match a folder; `docs/` or `README.md` is not.
fn looks_like_path(word: &str) -> bool {
    !word.contains(char::is_whitespace) && word.contains(['/', '\\', '.'])
}

/// Everything in `repo` that `command`, run in `cwd`, names.
#[must_use]
pub fn named(command: &str, cwd: &str, repo: &Repo) -> Named {
    let mut out = Named::default();
    let mut base = cwd.to_owned();
    let mut segment: Vec<String> = Vec::new();
    for token in tokens(&without_heredocs(command)) {
        let word = match token {
            Token::Break => {
                segment.clear();
                continue;
            }
            Token::Word(word) => word,
        };
        let before = segment.last().map(String::as_str);
        if before == Some("cd") {
            base = crate::repo::normalise(&word, &base);
        } else if matches!(before, Some("-p" | "--package")) {
            let cargo = segment.iter().any(|word| word == "cargo");
            if cargo
                && let Some(area) = repo.package(&word)
                && !out.packages.iter().any(|known| known == area)
            {
                out.packages.push(area.to_owned());
            }
        } else if !bookkeeping(&segment)
            && looks_like_path(&word)
            && let Some(place) = repo.resolve(path_in(&word), &base)
            // The root itself says nothing about where the work is.
            && !place.0.is_empty()
            && !out.places.contains(&place)
        {
            out.places.push(place);
        }
        segment.push(word);
    }
    out
}

/// Whether a command so far is git recording work rather than looking at it.
fn bookkeeping(segment: &[String]) -> bool {
    let mut words = segment.iter().map(String::as_str);
    words.next() == Some("git") && words.any(|word| matches!(word, "add" | "commit" | "push"))
}

#[cfg(test)]
mod tests {
    use super::named;
    use crate::repo::tests::{ROOT, demo};

    /// The paths `command` names, run at the repository's root.
    fn paths(command: &str) -> Vec<String> {
        named(command, ROOT, &demo())
            .places
            .into_iter()
            .map(|(path, _)| path)
            .collect()
    }

    #[test]
    fn files_are_found_through_the_usual_spellings() {
        for command in [
            "sed -n '1,40p' crates/ui/src/app.rs",
            "cat \"crates/ui/src/app.rs\" | head -5",
            "cd crates/ui && grep -n fn src/app.rs",
            "git show HEAD:crates/ui/src/app.rs",
            "vim crates/ui/src/app.rs:120",
            "diff <(cat crates/ui/src/app.rs) /tmp/x",
        ] {
            assert_eq!(paths(command), ["crates/ui/src/app.rs"], "{command}");
        }
    }

    #[test]
    fn a_glob_is_its_folder() {
        assert_eq!(
            paths("wc -l crates/core/src/*.rs"),
            ["crates/core/src"],
            "glob"
        );
    }

    #[test]
    fn prose_and_bookkeeping_name_nothing() {
        for command in [
            "echo the docs folder",
            "git commit -m 'docs: edit crates/ui/src/app.rs'",
            "git add crates/ui/src/app.rs",
            "cat > /tmp/x <<'EOF'\ncrates/ui/src/app.rs\nEOF",
            "ls .",
        ] {
            assert!(paths(command).is_empty(), "{command}: {:?}", paths(command));
        }
    }

    #[test]
    fn a_heredoc_ends_where_it_says() {
        assert_eq!(
            paths("cat > /tmp/x <<EOF\ntext\nEOF\ncat README.md"),
            ["README.md"],
            "the command after the body counts"
        );
    }

    #[test]
    fn cargo_packages_are_areas() {
        let found = named("cargo test -p ui --locked", ROOT, &demo());
        assert_eq!(found.packages, ["crates/ui"], "the crate's folder");
        let other = named("mkdir -p ui", ROOT, &demo());
        assert!(other.packages.is_empty(), "only cargo's -p names a crate");
    }
}
