//! File-compare engine — the diff behind the file managers' compare views.
//!
//! The model: two sides, **left** (the base) and **right** (the target). A
//! side is a local path or a remote one; the remote reads themselves live in
//! the SSH module — `SftpManager::read_whole` for a live session, and
//! [`SftpCommand::DiffCompare`] for the TUI, whose second host is reached the
//! relay way, from inside the background task. Everything past the bytes is
//! here, pure and frontend-agnostic:
//!
//! - [`compute`] — read bytes to a [`DiffOutcome`]: identical, a text diff of
//!   blocks, binary (no line diff to show), or past the compare cap.
//! - [`apply_blocks`] — the one mutation a compare offers: per block keep,
//!   splice the **left** lines over the **right** ones (to right), or the
//!   reverse (to left) — and both sides' new whole-file contents, each
//!   present only when that side has an applied block.
//! - [`aligned_rows`] — the two-column row model both compare views render.
//!
//! Lines keep their endings (`split_inclusive('\n')`), so a merged write-back
//! reproduces the bytes it was shown; the last line may end without one.

use anyhow::Context;

use sha2::{Digest, Sha256};

use crate::ssh::client::Host;
use crate::ssh::sftp::{unix_secs, SftpManager};

/// A side past this many bytes is not diffed — it would be held whole in
/// memory and shipped whole through the frontends' JSON. Aligned with the
/// viewer's whole-file edit limit: what can be edited can be compared.
pub const DIFF_MAX_BYTES: u64 = 5 * 1024 * 1024;
/// A side past this many lines is not diffed either — a diff of line-shaped
/// text stays cheap, one of a handful of giant lines would not.
pub const DIFF_MAX_LINES: usize = 60_000;

/// Whether bytes look like a file to show a line diff of: a NUL byte or
/// invalid UTF-8 makes a lossy rewrite corrupt it, so it is metadata-only
/// instead. The same rule the viewer's pages apply.
pub fn looks_binary(bytes: &[u8]) -> bool {
    bytes.contains(&0) || std::str::from_utf8(bytes).is_err()
}

/// One side's whole file, as a compare read it: size and mtime as reported,
/// whether it is past [`DIFF_MAX_BYTES`] (the bytes are then dropped, not
/// held), and whether it looks binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WholeRead {
    /// Size in bytes as the filesystem reported it (`None`-less SFTP answers 0).
    pub size: u64,
    /// Last modification time, seconds since the Unix epoch, when known.
    pub modified: Option<i64>,
    /// Past [`DIFF_MAX_BYTES`]; `bytes` is then empty.
    pub too_large: bool,
    /// A NUL byte or invalid UTF-8 was seen.
    pub binary: bool,
    /// The whole file's bytes, when `too_large` is false.
    pub bytes: Vec<u8>,
}

impl WholeRead {
    /// A side from bytes alone — for tests, and callers that already hold the
    /// content. `too_large`/`binary` are derived; `modified` is unknown.
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        let too_large = bytes.len() as u64 > DIFF_MAX_BYTES;
        let binary = !too_large && looks_binary(&bytes);
        let size = bytes.len() as u64;
        let bytes = if too_large { Vec::new() } else { bytes };
        Self {
            size,
            modified: None,
            too_large,
            binary,
            bytes,
        }
    }
}

/// The machine facts a compare shows about one side. The endpoint itself —
/// local or which host — is the caller's own state; this is what the file
/// says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideMeta {
    /// The path as the compare was given it.
    pub path: String,
    /// Size in bytes.
    pub size: u64,
    /// Last modification time, seconds since the Unix epoch, when known.
    pub modified: Option<i64>,
    /// The file's SHA-256, hex-encoded; equal hashes are an equal file.
    pub sha256: String,
}

/// A run of consecutive changed lines: a half-open `[start, start + len)`
/// range on each side. A block where one side's `len` is `0` is an insertion
/// or deletion; where both are non-zero, a replacement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffBlock {
    /// The block's lines on the left (base) side.
    pub left: LineSpan,
    /// The block's lines on the right (target) side.
    pub right: LineSpan,
}

/// A half-open `[start, start + len)` range of lines, 0-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineSpan {
    /// First line of the range.
    pub start: u32,
    /// Number of lines in the range.
    pub len: u32,
}

/// The line diff itself: both sides' lines with their endings kept, and the
/// blocks between them, ordered by line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDiff {
    /// The left (base) side's lines.
    pub left_lines: Vec<String>,
    /// The right (target) side's lines.
    pub right_lines: Vec<String>,
    /// The changed blocks, ordered left and right by line.
    pub blocks: Vec<DiffBlock>,
}

/// What a compare found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffKind {
    /// The sides are byte-identical (same SHA-256).
    Same,
    /// A line diff, block by block.
    Text(Box<TextDiff>),
    /// Not line-diffable — at least one side looks binary. Only metadata and
    /// the hashes are shown; there is nothing to apply.
    Binary,
    /// At least one side is past [`DIFF_MAX_BYTES`] or [`DIFF_MAX_LINES`].
    /// Metadata only, again with nothing to apply.
    TooLarge,
}

/// A compare's whole result: what kind of difference, plus each side's facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffOutcome {
    /// What the two sides are to each other.
    pub kind: DiffKind,
    /// The left (base) side.
    pub left: SideMeta,
    /// The right (target) side.
    pub right: SideMeta,
}

/// One visual row of the side-by-side view: the pair of lines shown across
/// from each other — either both, or just one side's when a block has more
/// lines on that side — and the block a changed row belongs to, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlignedRow {
    /// Index into [`TextDiff::left_lines`], when this row has a left line.
    pub left: Option<u32>,
    /// Index into [`TextDiff::right_lines`], when this row has a right line.
    pub right: Option<u32>,
    /// The block this row belongs to; `None` for equal rows.
    pub block: Option<u32>,
}

/// Turns two whole-file reads into a [`DiffOutcome`]. Pure: hashing, the
/// UTF-8 decode (lossy — binary sides never get here with bytes to show),
/// and the line diff.
pub fn compute(
    left_path: &str,
    left: &WholeRead,
    right_path: &str,
    right: &WholeRead,
) -> DiffOutcome {
    let left_meta = meta_of(left_path, left);
    let right_meta = meta_of(right_path, right);
    let kind = if left.too_large || right.too_large {
        DiffKind::TooLarge
    } else if left_meta.sha256 == right_meta.sha256 {
        DiffKind::Same
    } else if left.binary || right.binary {
        DiffKind::Binary
    } else {
        let left_lines = lines_of(&String::from_utf8_lossy(&left.bytes));
        let right_lines = lines_of(&String::from_utf8_lossy(&right.bytes));
        if left_lines.len() > DIFF_MAX_LINES || right_lines.len() > DIFF_MAX_LINES {
            DiffKind::TooLarge
        } else {
            let left_text = String::from_utf8_lossy(&left.bytes);
            let right_text = String::from_utf8_lossy(&right.bytes);
            DiffKind::Text(Box::new(text_diff(&left_text, &right_text)))
        }
    };
    DiffOutcome {
        kind,
        left: left_meta,
        right: right_meta,
    }
}

/// A side's [`SideMeta`] from its read: path as given, size and mtime as
/// read, and the hash of the bytes.
fn meta_of(path: &str, read: &WholeRead) -> SideMeta {
    SideMeta {
        path: path.to_string(),
        size: read.size,
        modified: read.modified,
        sha256: hex_of(&Sha256::digest(&read.bytes)),
    }
}

/// Lower-case hex of a digest.
fn hex_of(digest: &[u8]) -> String {
    // `format!` per byte: 32 per hash, one per line's worth of budget.
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The whole file's text as lines with their endings kept.
fn lines_of(text: &str) -> Vec<String> {
    text.split_inclusive('\n').map(str::to_owned).collect()
}

/// The line diff: `similar`'s changes, grouped into blocks. Each changed run —
/// deletes and inserts with no equal line between them — becomes one block
/// whose spans are where the run started on each side plus its length there;
/// equal runs outside the blocks stay unlisted, they are everything else.
///
/// `similar` tokenizes by lines with the newline attached, the same split
/// [`lines_of`] makes, so the changes' positions line up with those arrays.
fn text_diff(left_text: &str, right_text: &str) -> TextDiff {
    use similar::{ChangeTag, TextDiff as SimilarDiff};

    let diff = SimilarDiff::from_lines(left_text, right_text);
    let mut blocks = Vec::new();
    // Where the next line of each side sits — every change consumes its
    // side's line(s) in order, so these walk the files as the changes do.
    let mut left_pos: u32 = 0;
    let mut right_pos: u32 = 0;
    let mut pending: Option<DiffBlock> = None;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Equal => {
                if let Some(block) = pending.take() {
                    blocks.push(block);
                }
                left_pos += 1;
                right_pos += 1;
            }
            ChangeTag::Delete => {
                let block = pending.get_or_insert(DiffBlock {
                    left: LineSpan {
                        start: left_pos,
                        len: 0,
                    },
                    right: LineSpan {
                        start: right_pos,
                        len: 0,
                    },
                });
                block.left.len += 1;
                left_pos += 1;
            }
            ChangeTag::Insert => {
                let block = pending.get_or_insert(DiffBlock {
                    left: LineSpan {
                        start: left_pos,
                        len: 0,
                    },
                    right: LineSpan {
                        start: right_pos,
                        len: 0,
                    },
                });
                block.right.len += 1;
                right_pos += 1;
            }
        }
    }
    if let Some(block) = pending.take() {
        blocks.push(block);
    }
    TextDiff {
        left_lines: lines_of(left_text),
        right_lines: lines_of(right_text),
        blocks,
    }
}

/// One block's decision: keep it as the diff shows it, splice its **left**
/// lines over its **right** ones (`ToRight`), or the reverse (`ToLeft`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockDecision {
    /// Neither side changes.
    Keep,
    /// The block's right lines are replaced by its left lines.
    ToRight,
    /// The block's left lines are replaced by its right lines.
    ToLeft,
}

/// Both sides' whole-file contents after [`apply_blocks`]. A side is `None`
/// when no block was applied toward it — then it has nothing to write, and
/// the caller leaves that file alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedMerge {
    /// The left side's new content, when some block went to the left.
    pub left: Option<String>,
    /// The right side's new content, when some block went to the right.
    pub right: Option<String>,
}

/// The merge the decisions describe: every `ToRight` block's **right** lines
/// replaced by its **left** ones, every `ToLeft` block's **left** lines
/// replaced by its **right** ones, everything else kept line for line. Pure —
/// the caller writes each present side wherever that side lives.
pub fn apply_blocks(diff: &TextDiff, decisions: &[BlockDecision]) -> AppliedMerge {
    // Each side is built the same way: its own lines walk out in order, a
    // block decided toward it swaps its span for the other side's lines. A
    // side with no decision toward it is not built at all — `None`, not an
    // unchanged copy, so the caller can tell "nothing to write".
    let right = decisions
        .contains(&BlockDecision::ToRight)
        .then(|| merged_side(diff, decisions, BlockDecision::ToRight));
    let left = decisions
        .contains(&BlockDecision::ToLeft)
        .then(|| merged_side(diff, decisions, BlockDecision::ToLeft));
    AppliedMerge { left, right }
}

/// One side's whole-file content for [`apply_blocks`]: the side `toward`
/// points at is the one being written. Its own lines are kept except where a
/// block decided toward it, whose span is replaced by the other side's lines.
fn merged_side(diff: &TextDiff, decisions: &[BlockDecision], toward: BlockDecision) -> String {
    let (own_lines, other_lines) = match toward {
        BlockDecision::ToRight => (&diff.right_lines, &diff.left_lines),
        BlockDecision::ToLeft => (&diff.left_lines, &diff.right_lines),
        BlockDecision::Keep => unreachable!("only a to-right or to-left side is built"),
    };
    let mut out = String::new();
    let mut i: usize = 0;
    for (block, &decision) in diff.blocks.iter().zip(decisions) {
        // The lines before this block are equal on both sides.
        let (own, other) = spans(toward, block);
        while i < own.start as usize {
            out.push_str(&own_lines[i]);
            i += 1;
        }
        let end = (own.start + own.len) as usize;
        if decision == toward {
            let range = (other.start as usize)..((other.start + other.len) as usize);
            for line in &other_lines[range] {
                out.push_str(line);
            }
        } else {
            out.push_str(&own_lines[own.start as usize..end].concat());
        }
        // The block's own lines are consumed either way: replaced by the
        // other side's, or kept — both by the branches above.
        i = end;
    }
    while i < own_lines.len() {
        out.push_str(&own_lines[i]);
        i += 1;
    }
    out
}

/// A block's span on the side `toward` points at, with the other side's
/// beside it — the pair [`merged_side`] walks per block.
fn spans(toward: BlockDecision, block: &DiffBlock) -> (LineSpan, LineSpan) {
    match toward {
        BlockDecision::ToRight => (block.right, block.left),
        BlockDecision::ToLeft => (block.left, block.right),
        BlockDecision::Keep => unreachable!("only a to-right or to-left side is built"),
    }
}

/// The side-by-side rows of a text diff: equal lines paired across, a block
/// pairing its lines up to the shorter side and showing the rest one-sided,
/// each changed row tagged with its block's index. Rows are in file order.
pub fn aligned_rows(diff: &TextDiff) -> Vec<AlignedRow> {
    let mut rows = Vec::new();
    let mut left_i: u32 = 0;
    let mut right_i: u32 = 0;
    for (block, index) in diff.blocks.iter().zip(0u32..) {
        // The equal run before this block pairs both sides line for line.
        while left_i < block.left.start && right_i < block.right.start {
            rows.push(AlignedRow {
                left: Some(left_i),
                right: Some(right_i),
                block: None,
            });
            left_i += 1;
            right_i += 1;
        }
        // The block itself: the paired head, then the left-over longer side.
        let paired = block.left.len.min(block.right.len);
        for _ in 0..paired {
            rows.push(AlignedRow {
                left: Some(left_i),
                right: Some(right_i),
                block: Some(index),
            });
            left_i += 1;
            right_i += 1;
        }
        for _ in 0..(block.left.len - paired) {
            rows.push(AlignedRow {
                left: Some(left_i),
                right: None,
                block: Some(index),
            });
            left_i += 1;
        }
        for _ in 0..(block.right.len - paired) {
            rows.push(AlignedRow {
                left: None,
                right: Some(right_i),
                block: Some(index),
            });
            right_i += 1;
        }
    }
    // The equal tail.
    while (left_i as usize) < diff.left_lines.len() && (right_i as usize) < diff.right_lines.len() {
        rows.push(AlignedRow {
            left: Some(left_i),
            right: Some(right_i),
            block: None,
        });
        left_i += 1;
        right_i += 1;
    }
    rows
}

// ---------------------------------------------------------------------------
// Compare sides — the endpoint model and the reads behind a compare
// ---------------------------------------------------------------------------

/// One side of a compare, as the GUI holds it: a local path, or a remote path
/// on a session it has open. Reading the remote runs beside the transfer
/// queue on a side channel of the same login (see [`SftpManager::read_whole`]).
#[derive(Clone)]
pub enum FileSide {
    /// A file on the local machine.
    Local { path: String },
    /// A file on a host a session is already open to.
    Remote { manager: SftpManager, path: String },
}

impl FileSide {
    /// The side's path as it was given.
    pub fn path(&self) -> &str {
        match self {
            FileSide::Local { path } => path,
            FileSide::Remote { path, .. } => path,
        }
    }
}

/// One side of a compare, as the TUI states it. The TUI has one SFTP session
/// open, so a remote side is either a path on that session's host or one on
/// another host — the other host's login is made inside the compare itself,
/// asking for its password through `prompt_tx` the relay way, and closes with
/// the compare.
#[derive(Debug, Clone)]
pub enum DiffSideSpec {
    /// A file on the local machine.
    Local { path: String },
    /// A file on this session's host.
    Remote { path: String },
    /// A file on another host, reached by a login of its own for the compare.
    RemoteHost { host: Box<Host>, path: String },
}

impl DiffSideSpec {
    /// The side's path as it was given.
    pub fn path(&self) -> &str {
        match self {
            DiffSideSpec::Local { path } => path,
            DiffSideSpec::Remote { path } => path,
            DiffSideSpec::RemoteHost { path, .. } => path,
        }
    }
}

/// The sides a compare ran on — sent back with its result so the TUI can
/// write the right side back, and swap them for a re-run.
#[derive(Debug, Clone)]
pub struct DiffSides {
    /// The left (base) side.
    pub left: DiffSideSpec,
    /// The right (target) side — the write-back's destination.
    pub right: DiffSideSpec,
}

/// Reads both sides and compares them. Each side is read whole, bounded by
/// [`DIFF_MAX_BYTES`]; the reads are sequential, so a pair of slow hosts costs
/// their latency, not both at once.
///
/// # Errors
/// When a side cannot be read — no such file, past a permission line, a
/// directory, or the remote login's channel would not open.
pub async fn compare_sides(left: &FileSide, right: &FileSide) -> anyhow::Result<DiffOutcome> {
    let left_read = read_file_side(left).await?;
    let right_read = read_file_side(right).await?;
    Ok(compute(left.path(), &left_read, right.path(), &right_read))
}

/// Reads one side whole, bounded by [`DIFF_MAX_BYTES`].
async fn read_file_side(side: &FileSide) -> anyhow::Result<WholeRead> {
    match side {
        FileSide::Local { path } => read_local_whole(path).await,
        FileSide::Remote { manager, path } => manager.read_whole(path).await,
    }
}

// ---------------------------------------------------------------------------
// Local file I/O of a compare — whole reads for the diff, the write of a merge
// ---------------------------------------------------------------------------

/// Reads a local file whole for a compare, bounded by [`DIFF_MAX_BYTES`].
///
/// # Errors
/// When the path is not a readable regular file.
pub async fn read_local_whole(path: &str) -> anyhow::Result<WholeRead> {
    check_local_path(path)?;
    let meta = tokio::fs::metadata(path)
        .await
        .with_context(|| format!("read local file '{path}'"))?;
    let modified = unix_secs(meta.modified());
    if meta.is_dir() {
        anyhow::bail!("'{path}' is a directory");
    }
    let size = meta.len();
    if size > DIFF_MAX_BYTES {
        return Ok(WholeRead {
            size,
            modified,
            too_large: true,
            binary: false,
            bytes: Vec::new(),
        });
    }
    let bytes = tokio::fs::read(path)
        .await
        .with_context(|| format!("read local file '{path}'"))?;
    let binary = looks_binary(&bytes);
    Ok(WholeRead {
        size,
        modified,
        too_large: false,
        binary,
        bytes,
    })
}

/// Writes a merge's content to a local file, whole.
///
/// # Errors
/// When the path is not a writable file.
pub async fn write_local_file(path: &str, content: &str) -> anyhow::Result<()> {
    check_local_path(path)?;
    tokio::fs::write(path, content)
        .await
        .with_context(|| format!("write local file '{path}'"))
}

/// Rejects a local path that could not name a compare's file: null bytes, or
/// `..` climbing somewhere else.
fn check_local_path(path: &str) -> anyhow::Result<()> {
    if path.contains('\0') {
        anyhow::bail!("Path contains null bytes");
    }
    if std::path::Path::new(path)
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        anyhow::bail!("Path contains '..': {path}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff_of(left: &str, right: &str) -> TextDiff {
        text_diff(left, right)
    }

    fn span(start: u32, len: u32) -> LineSpan {
        LineSpan { start, len }
    }

    #[test]
    fn identical_texts_are_the_same_kind() {
        let text = "one\ntwo\nthree\n";
        let outcome = compute(
            "/l",
            &WholeRead::from_bytes(text.as_bytes().to_vec()),
            "/r",
            &WholeRead::from_bytes(text.as_bytes().to_vec()),
        );
        assert_eq!(outcome.kind, DiffKind::Same);
        assert_eq!(outcome.left.sha256, outcome.right.sha256);
    }

    #[test]
    fn a_changed_line_becomes_one_replacement_block() {
        let diff = diff_of("one\ntwo\nthree\n", "one\nTWO\nthree\n");
        assert_eq!(
            diff.blocks,
            vec![DiffBlock {
                left: span(1, 1),
                right: span(1, 1)
            }]
        );
    }

    #[test]
    fn an_inserted_line_is_right_only_in_its_block() {
        let diff = diff_of("a\nb\n", "a\nX\nb\n");
        // The insert sits between left lines 0 and 1; left span empty at 1.
        assert_eq!(
            diff.blocks,
            vec![DiffBlock {
                left: span(1, 0),
                right: span(1, 1)
            }]
        );
    }

    #[test]
    fn a_deleted_line_is_left_only_in_its_block() {
        let diff = diff_of("a\nb\nc\n", "a\nc\n");
        assert_eq!(
            diff.blocks,
            vec![DiffBlock {
                left: span(1, 1),
                right: span(1, 0)
            }]
        );
    }

    #[test]
    fn adjacent_changes_merge_into_one_block_until_an_equal_line_parts_them() {
        let diff = diff_of("1\n2\n3\n", "X\nY\n3\n");
        assert_eq!(diff.blocks.len(), 1);
        assert_eq!(
            diff.blocks[0],
            DiffBlock {
                left: span(0, 2),
                right: span(0, 2)
            }
        );
    }

    #[test]
    fn lines_keep_their_endings_and_the_last_may_have_none() {
        let diff = diff_of("a\r\nb", "a\r\nc");
        assert_eq!(diff.left_lines, ["a\r\n".to_string(), "b".to_string()]);
        assert_eq!(
            diff.blocks,
            vec![DiffBlock {
                left: span(1, 1),
                right: span(1, 1)
            }]
        );
    }

    #[test]
    fn empty_files_diff_to_one_empty_block_or_same() {
        let diff = diff_of("", "");
        assert!(diff.blocks.is_empty());
        let outcome = compute(
            "/l",
            &WholeRead::from_bytes(vec![]),
            "/r",
            &WholeRead::from_bytes(vec![]),
        );
        assert_eq!(outcome.kind, DiffKind::Same);
    }

    #[test]
    fn binary_or_oversized_sides_are_metadata_only_kinds() {
        let text = WholeRead::from_bytes(b"plain text".to_vec());
        let binary = WholeRead::from_bytes(vec![0, 1, 2, 0]);
        assert_eq!(compute("/l", &binary, "/r", &text).kind, DiffKind::Binary);

        let big = WholeRead {
            size: DIFF_MAX_BYTES + 1,
            modified: None,
            too_large: true,
            binary: false,
            bytes: Vec::new(),
        };
        assert_eq!(compute("/l", &big, "/r", &text).kind, DiffKind::TooLarge);
    }

    #[test]
    fn past_the_line_cap_is_too_large_not_a_diff_of_giant_lines() {
        let text: String = std::iter::repeat("line\n")
            .take(DIFF_MAX_LINES + 1)
            .collect();
        let left = WholeRead::from_bytes(text.into_bytes());
        let right = WholeRead::from_bytes(Vec::new());
        assert_eq!(compute("/l", &left, "/r", &right).kind, DiffKind::TooLarge);
    }

    #[test]
    fn applying_nothing_keeps_the_right_side_as_is() {
        let diff = diff_of("a\nb1\nc\n", "a\nb2\nc\n");
        // Every block kept: neither side is written, both files stand.
        let merge = apply_blocks(&diff, &[BlockDecision::Keep]);
        assert_eq!(merge.right, None);
        assert_eq!(merge.left, None);
    }

    #[test]
    fn applying_everything_takes_the_left_side_whole() {
        let diff = diff_of("1\n2\n", "one\n2\n");
        assert_eq!(
            diff.blocks,
            vec![DiffBlock {
                left: span(0, 1),
                right: span(0, 1)
            }]
        );
        let merge = apply_blocks(&diff, &[BlockDecision::ToRight]);
        assert_eq!(merge.right.as_deref(), Some("1\n2\n"));
        assert_eq!(merge.left, None);
    }

    #[test]
    fn applying_a_mixed_choice_splices_only_the_chosen_blocks() {
        // Two blocks: `A`→`X` at line 1, then a right-only insert `Y` at line 3.
        let diff = diff_of("1\nA\n2\n", "1\nX\n2\nY\n");
        assert_eq!(
            diff.blocks,
            vec![
                DiffBlock {
                    left: span(1, 1),
                    right: span(1, 1)
                },
                DiffBlock {
                    left: span(3, 0),
                    right: span(3, 1)
                },
            ]
        );
        // To-right on the replace, keep on the insert: the right side takes
        // the `A` and keeps `Y`; the left side is not written at all.
        let merge = apply_blocks(&diff, &[BlockDecision::ToRight, BlockDecision::Keep]);
        assert_eq!(merge.right.as_deref(), Some("1\nA\n2\nY\n"));
        assert_eq!(merge.left, None);
        // To-right on the insert alone drops `Y`: the left has no line there.
        let merge = apply_blocks(&diff, &[BlockDecision::Keep, BlockDecision::ToRight]);
        assert_eq!(merge.right.as_deref(), Some("1\nX\n2\n"));
        assert_eq!(merge.left, None);
    }

    #[test]
    fn applying_both_ways_writes_both_sides_each_toward_its_decision() {
        // The same two-block diff, decided both ways at once: block 0 goes to
        // the right (`X` → `A`), block 1 to the left (`B` → `Y`).
        let diff = diff_of("1\nA\n2\nB\n", "1\nX\n2\nY\n");
        let merge = apply_blocks(&diff, &[BlockDecision::ToRight, BlockDecision::ToLeft]);
        // The right side takes block 0's `A` and keeps its `Y`; the left side
        // keeps its `A` and takes block 1's `Y`. The two files meet.
        assert_eq!(merge.right.as_deref(), Some("1\nA\n2\nY\n"));
        assert_eq!(merge.left.as_deref(), Some("1\nA\n2\nY\n"));
    }

    #[test]
    fn applying_only_to_the_left_writes_the_left_side_alone() {
        let diff = diff_of("1\nA\n2\n", "1\nX\n2\n");
        let merge = apply_blocks(&diff, &[BlockDecision::ToLeft]);
        // The left side takes the right's `X`; the right side is not written.
        assert_eq!(merge.left.as_deref(), Some("1\nX\n2\n"));
        assert_eq!(merge.right, None);
    }

    #[test]
    fn a_left_only_block_applied_to_the_left_deletes_it_from_the_left() {
        // `gone` exists only on the left (a deletion in right's terms); to
        // the left it takes the right's (empty) lines — it goes.
        let diff = diff_of("a\ngone\nc\n", "a\nc\n");
        assert_eq!(
            diff.blocks,
            vec![DiffBlock {
                left: span(1, 1),
                right: span(1, 0)
            }]
        );
        let merge = apply_blocks(&diff, &[BlockDecision::ToLeft]);
        assert_eq!(merge.left.as_deref(), Some("a\nc\n"));
        assert_eq!(merge.right, None);
    }

    #[test]
    fn aligned_rows_pair_equal_lines_and_show_blocks_sided() {
        let diff = diff_of("1\n2\n", "1\nX\nY\n");
        let rows = aligned_rows(&diff);
        // Row 0: equal `1`. Row 1: block 0 pairs 2/X. Row 2: block 0's right-only Y.
        assert_eq!(
            rows,
            vec![
                AlignedRow {
                    left: Some(0),
                    right: Some(0),
                    block: None
                },
                AlignedRow {
                    left: Some(1),
                    right: Some(1),
                    block: Some(0)
                },
                AlignedRow {
                    left: None,
                    right: Some(2),
                    block: Some(0)
                },
            ]
        );
    }

    #[tokio::test]
    async fn local_reads_and_writes_round_trip_for_the_compare_helpers() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("app.conf");
        let path = path.to_str().expect("utf-8 temp dir");
        write_local_file(path, "one\ntwo\n").await.expect("write");
        let read = read_local_whole(path).await.expect("read");
        assert_eq!(read.bytes, b"one\ntwo\n");
        assert!(!read.binary);
        assert_eq!(read.size, 8);
        assert!(read.modified.is_some());

        let dir = tmp.path().to_str().expect("utf-8 temp dir");
        assert!(read_local_whole(dir).await.is_err());
        assert!(read_local_whole(&format!("{path}\0bad")).await.is_err());
        assert!(read_local_whole("../escape").await.is_err());
    }
}
