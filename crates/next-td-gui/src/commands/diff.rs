//! File-compare commands (tech-gui.md §4.2). `diff_open` reads both sides
//! through the core's `compare_sides` and returns the whole outcome directly
//! — a compare is a read, the caller wants its result at once, and nothing
//! about it travels as an event. `diff_apply` builds the merge from what
//! `diff_open` returned (pure): each side with an applied block gets its new
//! whole-file content; the writes then go through the existing paths —
//! `sftp_write` for a remote side, `write_local_file` for a local one.

use tauri::State;

use next_td_core::diff::{self, BlockDecision, FileSide, TextDiff};

use crate::dto::{BlockDecisionDto, DiffEndpointDto, DiffMergeDto, DiffResultDto, DiffTextDto};
use crate::error::CommandError;
use crate::state::GuiState;

/// Compares two files, `left` the base and `right` the target (tech-gui.md
/// §4.2). A `local` side is read from disk; a `remote` one through its
/// session's manager, beside that session's transfer queue the way a deep
/// search runs, so a compare never waits behind a transfer. The whole
// outcome — kind, each side's facts, and for text the line arrays and
/// blocks — comes back in one piece.
#[tauri::command]
#[specta::specta]
pub async fn diff_open(
    state: State<'_, GuiState>,
    left: DiffEndpointDto,
    right: DiffEndpointDto,
) -> Result<DiffResultDto, CommandError> {
    let left = to_file_side(&state, left)?;
    let right = to_file_side(&state, right)?;
    let outcome = diff::compare_sides(&left, &right)
        .await
        .map_err(|e| CommandError {
            message: format!("{e:#}"),
        })?;
    Ok(DiffResultDto::from(&outcome))
}

/// Builds a text compare's merge from the per-block decisions: every
/// `toRight` block splices its **left** lines over its **right** ones, every
/// `toLeft` block the reverse — and each side that has an applied block comes
/// back with its new whole-file content, the other as `null`. Pure, and
/// direct — the caller writes each present side wherever that side lives.
#[tauri::command]
#[specta::specta]
pub fn diff_apply(diff: DiffTextDto, decisions: Vec<BlockDecisionDto>) -> DiffMergeDto {
    let diff = TextDiff::from(diff);
    let decisions: Vec<BlockDecision> = decisions.into_iter().map(BlockDecision::from).collect();
    DiffMergeDto::from(diff::apply_blocks(&diff, &decisions))
}

/// Writes a compare merge's content to a local file (tech-gui.md §4.2),
/// whole — the local counterpart of the editor's `sftp_write`.
#[tauri::command]
#[specta::specta]
pub async fn write_local_file(path: String, content: String) -> Result<(), CommandError> {
    diff::write_local_file(&path, &content)
        .await
        .map_err(|e| CommandError {
            message: format!("{e:#}"),
        })
}

/// Maps a compare's endpoint to the core's side: a local path, or the
/// session's manager for a remote one.
fn to_file_side(state: &GuiState, endpoint: DiffEndpointDto) -> Result<FileSide, CommandError> {
    Ok(match endpoint {
        DiffEndpointDto::Local { path } => FileSide::Local { path },
        DiffEndpointDto::Remote { session_id, path } => {
            let manager = state.sftp_manager(session_id).ok_or_else(|| CommandError {
                message: format!("no file session {session_id}"),
            })?;
            FileSide::Remote { manager, path }
        }
    })
}
