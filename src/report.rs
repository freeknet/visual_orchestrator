// ============================================================================
// Module:       report
// Description:  The plain-text summary `--once` prints.
//
// Dependencies: anyhow, std::io; crate::{board, feed}
// ============================================================================

//! The summary for a terminal or a script: who worked where, and which
//! files changed most.

use std::io::Write;

use crate::activity::Kind;
use crate::board::{Board, Scope};
use crate::feed::Snapshot;

/// Files listed per session.
const FILES: usize = 8;

/// Writes the summary of every session in `snapshot`.
///
/// # Errors
///
/// When `out` cannot be written to.
pub fn write(out: &mut impl Write, snapshot: &Snapshot) -> anyhow::Result<()> {
    let repo = &snapshot.repo;
    writeln!(
        out,
        "{} ({}): {} files in {} areas",
        repo.name,
        repo.branch,
        repo.files.len(),
        repo.areas.len()
    )?;
    for session in snapshot.agents.iter().filter(|agent| agent.is_session()) {
        let scope = Scope::Session(session.session.clone());
        let board = Board::new(snapshot.clone(), scope);
        let heat = board.heat(i64::MAX, [true; 3], None);
        writeln!(
            out,
            "\n{} [{}], {} agent(s), {} touches",
            session.name,
            session.state.label(),
            board.agents().count(),
            board.touches().count()
        )?;
        let mut areas: Vec<_> = heat.areas.iter().collect();
        areas.sort_by_key(|(_, mark)| std::cmp::Reverse(mark.count.iter().sum::<u32>()));
        for (area, mark) in areas {
            let name = repo.areas.get(*area).map_or("?", String::as_str);
            writeln!(
                out,
                "  {name:<28} read {:>4}  checked {:>3}  edited {:>3}  +{} -{}",
                mark.of(Kind::Read).1,
                mark.of(Kind::Check).1,
                mark.of(Kind::Edit).1,
                mark.added,
                mark.removed
            )?;
        }
        let mut files: Vec<_> = heat
            .files
            .iter()
            .filter(|(_, mark)| mark.of(Kind::Edit).1 > 0)
            .collect();
        files.sort_by_key(|(path, mark)| (std::cmp::Reverse(mark.added + mark.removed), *path));
        for (path, mark) in files.into_iter().take(FILES) {
            writeln!(out, "    {path}  +{} -{}", mark.added, mark.removed)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_summary_names_sessions_and_changed_files() -> anyhow::Result<()> {
        let mut out = Vec::new();
        super::write(&mut out, &crate::board::tests::snapshot())?;
        let text = String::from_utf8(out)?;
        assert!(text.contains("s1 [Working], 2 agent(s)"), "{text}");
        assert!(text.contains("crates/ui/src/app.rs  +5 -0"), "{text}");
        Ok(())
    }
}
