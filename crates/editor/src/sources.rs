//! The target root's source files: each commit is written to them at once, and the history
//! of commits undoes and redoes them (ENG-EDIT, Edits reach sources on commit; Undo).

use std::collections::VecDeque;
use std::fs;
use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::EditError;
use crate::rewrite::{self, EntryOp};

/// How many steps the history holds; a commit beyond that drops the oldest.
pub const HISTORY_LIMIT: usize = 1000;

/// The files a commit, an undo, or a redo changed, as one reload batch for hot reload: each
/// file with its new text, or `None` if it was removed (ENG-DATA, Hot reload).
pub type ReloadBatch = Vec<(String, Option<String>)>;

/// A file to write: its name, the content it holds now, and the content to write.
type FileWrite<'a> = (&'a str, &'a Option<String>, &'a Option<String>);

/// A span edit of one file (ENG-EDIT, Rewriting sources): byte ranges a parser reported in
/// the text the file held, each replaced with new text.
#[derive(Debug, Clone, PartialEq)]
struct SpanEdit {
    file: String,
    before: String,
    edits: Vec<(Range<usize>, String)>,
}

/// One editing action's changes, file by file. A file's edits apply in the order given.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Commit {
    label: String,
    files: Vec<(String, Vec<EntryOp>)>,
    spans: Vec<SpanEdit>,
    moves: Vec<(String, String)>,
}

impl Commit {
    /// An empty commit, named for the history.
    pub fn new(label: &str) -> Self {
        Self {
            label: label.to_owned(),
            files: Vec::new(),
            spans: Vec::new(),
            moves: Vec::new(),
        }
    }

    /// Adds a span edit of a file of the target root: each byte range of `before`, the text
    /// the ranges were found in, is replaced with its new text. The commit is refused if the
    /// file no longer holds `before`.
    pub fn replace(mut self, file: &str, before: &str, edits: Vec<(Range<usize>, String)>) -> Self {
        self.spans.push(SpanEdit {
            file: file.to_owned(),
            before: before.to_owned(),
            edits,
        });
        self
    }

    /// Adds moving a file of the target root, such as an asset's source file in a rename,
    /// from one path to another. The commit is refused if `from` is missing or `to` exists.
    pub fn move_file(mut self, from: &str, to: &str) -> Self {
        self.moves.push((from.to_owned(), to.to_owned()));
        self
    }

    /// The files it moves, each from and to.
    pub fn moves(&self) -> &[(String, String)] {
        &self.moves
    }

    /// The files whose text it changes, in the order it writes them.
    pub fn files(&self) -> Vec<&str> {
        let ops = self.files.iter().map(|(f, _)| f.as_str());
        ops.chain(self.spans.iter().map(|s| s.file.as_str()))
            .collect()
    }

    /// Adds an edit to a file of the target root, given by its path relative to the root.
    pub fn op(mut self, file: &str, op: EntryOp) -> Self {
        match self.files.iter_mut().find(|(f, _)| f == file) {
            Some((_, ops)) => ops.push(op),
            None => self.files.push((file.to_owned(), vec![op])),
        }
        self
    }

    /// Its name in the history.
    pub fn label(&self) -> &str {
        &self.label
    }
}

/// One file's content before and after a history step, `None` where it didn't exist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStep {
    /// The file, relative to the target root.
    pub file: String,
    /// Its content before the step.
    pub before: Option<String>,
    /// Its content after the step.
    pub after: Option<String>,
}

/// One commit in the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// The commit's name.
    pub label: String,
    /// Every file whose text it changed.
    pub files: Vec<FileStep>,
    /// Every file it moved, each from and to.
    pub moves: Vec<(String, String)>,
}

/// The source files of one target root, and the editor session's history of commits to them.
/// Nothing is held unsaved: a commit is in its files when `commit` returns.
#[derive(Debug)]
pub struct Sources {
    root: PathBuf,
    steps: VecDeque<Step>,
    /// How many steps, from the oldest, can be undone; the rest can be redone.
    done: usize,
}

impl Sources {
    /// The sources under a target root, with an empty history.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            steps: VecDeque::new(),
            done: 0,
        }
    }

    /// The target root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A file's content as it is on disk now, `None` if it doesn't exist.
    pub fn read(&self, file: &str) -> Result<Option<String>, EditError> {
        let path = self.path(file)?;
        match fs::read_to_string(&path) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(EditError::Io {
                file: file.to_owned(),
                message: format!("can't read it: {e}"),
            }),
        }
    }

    /// Applies a commit to the files as they are on disk now, writes them, and records the
    /// step. Every file changes, or none does. Returns the reload batch, which holds the
    /// files whose text changed; a moved file reaches the running game through asset hot
    /// reload, which watches the files (ENG-ASSET, Asset hot reload).
    pub fn commit(&mut self, commit: &Commit) -> Result<ReloadBatch, EditError> {
        let mut files = Vec::new();
        for (file, ops) in &commit.files {
            // Only TOML is rewritten by entry; dialogue is written from the text pane or by
            // span edits (ENG-EDIT, Rewriting sources).
            if !file.ends_with(".toml") {
                return Err(EditError::Invalid {
                    file: file.clone(),
                    message: "only TOML files are edited by entry; edit this file in the \
                              text pane"
                        .to_owned(),
                });
            }
            // Re-read, so a hand edit since the last commit is never overwritten.
            let before = self.read(file)?;
            let after = rewrite::apply(file, before.as_deref(), ops)?;
            // A file whose last entry was deleted is removed.
            let deletes = ops.iter().any(|op| matches!(op, EntryOp::Delete { .. }));
            let after = (!deletes || !after.trim().is_empty()).then_some(after);
            if before != after {
                files.push(FileStep {
                    file: file.clone(),
                    before,
                    after,
                });
            }
        }
        for span in &commit.spans {
            let before = self.read(&span.file)?;
            if before.as_deref() != Some(span.before.as_str()) {
                return Err(EditError::Changed {
                    file: span.file.clone(),
                });
            }
            if commit.files.iter().any(|(f, _)| *f == span.file) {
                return Err(EditError::Invalid {
                    file: span.file.clone(),
                    message: "a commit edits a file either by entries or by spans".to_owned(),
                });
            }
            let after = apply_spans(&span.file, &span.before, &span.edits)?;
            if before.as_deref() != Some(after.as_str()) {
                files.push(FileStep {
                    file: span.file.clone(),
                    before,
                    after: Some(after),
                });
            }
        }
        if files.is_empty() && commit.moves.is_empty() {
            return Ok(Vec::new());
        }
        let writes: Vec<_> = files
            .iter()
            .map(|f| (f.file.as_str(), &f.before, &f.after))
            .collect();
        let moves: Vec<_> = commit
            .moves
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        self.write_with_moves(&writes, &moves)?;
        let batch = files
            .iter()
            .map(|f| (f.file.clone(), f.after.clone()))
            .collect();
        self.steps.truncate(self.done);
        self.steps.push_back(Step {
            label: commit.label.clone(),
            files,
            moves: commit.moves.clone(),
        });
        if self.steps.len() > HISTORY_LIMIT {
            self.steps.pop_front();
        }
        self.done = self.steps.len();
        Ok(batch)
    }

    /// Writes the next step to undo's before content back, as a commit of its own. Refused,
    /// naming the file, if any of its files changed since the step.
    pub fn undo(&mut self) -> Result<ReloadBatch, EditError> {
        let step = self
            .done
            .checked_sub(1)
            .and_then(|i| self.steps.get(i))
            .ok_or(EditError::NothingToUndo)?;
        let writes: Vec<_> = step
            .files
            .iter()
            .map(|f| (f.file.as_str(), &f.after, &f.before))
            .collect();
        let moves: Vec<_> = step
            .moves
            .iter()
            .rev()
            .map(|(a, b)| (b.as_str(), a.as_str()))
            .collect();
        let batch = self.restore(&writes, &moves)?;
        self.done -= 1;
        Ok(batch)
    }

    /// Writes the next step to redo's after content again. Refused, naming the file, if any
    /// of its files changed since the step was undone.
    pub fn redo(&mut self) -> Result<ReloadBatch, EditError> {
        let step = self.steps.get(self.done).ok_or(EditError::NothingToRedo)?;
        let writes: Vec<_> = step
            .files
            .iter()
            .map(|f| (f.file.as_str(), &f.before, &f.after))
            .collect();
        let moves: Vec<_> = step
            .moves
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let batch = self.restore(&writes, &moves)?;
        self.done += 1;
        Ok(batch)
    }

    /// Drops every step undo could still reach, such as one blocked by a hand edit and the
    /// older steps behind it. The steps redo could reach stay.
    pub fn discard_undo(&mut self) {
        self.steps.drain(..self.done);
        self.done = 0;
    }

    /// How many steps can be undone.
    pub fn undo_len(&self) -> usize {
        self.done
    }

    /// How many steps can be redone.
    pub fn redo_len(&self) -> usize {
        self.steps.len() - self.done
    }

    /// The step undo would reach next.
    pub fn next_undo(&self) -> Option<&Step> {
        self.done.checked_sub(1).and_then(|i| self.steps.get(i))
    }

    /// Checks that each file holds what the step expects, then writes the step's other side.
    fn restore(
        &self,
        writes: &[FileWrite<'_>],
        moves: &[(&str, &str)],
    ) -> Result<ReloadBatch, EditError> {
        for (file, expected, _) in writes {
            if self.read(file)? != **expected {
                return Err(EditError::Changed {
                    file: (*file).to_owned(),
                });
            }
        }
        self.write_with_moves(writes, moves)?;
        Ok(writes
            .iter()
            .map(|(file, _, text)| ((*file).to_owned(), (*text).clone()))
            .collect())
    }

    /// Moves the files, then writes the texts; if a write fails, the files move back.
    fn write_with_moves(
        &self,
        writes: &[FileWrite<'_>],
        moves: &[(&str, &str)],
    ) -> Result<(), EditError> {
        self.move_all(moves)?;
        self.write_all(writes).inspect_err(|_| {
            for (from, to) in moves.iter().rev() {
                if let (Ok(from), Ok(to)) = (self.path(from), self.path(to)) {
                    let _ = fs::rename(to, from);
                }
            }
        })
    }

    /// Moves each file, once every one is checked: its source exists and can be written,
    /// and its destination doesn't exist. If a move fails, the files already moved go back,
    /// so no file is left moved.
    fn move_all(&self, moves: &[(&str, &str)]) -> Result<(), EditError> {
        let mut paths = Vec::with_capacity(moves.len());
        for (from, to) in moves {
            let (from_path, to_path) = (self.path(from)?, self.path(to)?);
            match fs::metadata(&from_path) {
                Ok(meta) if meta.permissions().readonly() => {
                    return Err(EditError::Io {
                        file: (*from).to_owned(),
                        message: "can't move it: the file is read-only".to_owned(),
                    });
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return Err(EditError::Changed {
                        file: (*from).to_owned(),
                    });
                }
                Err(e) => return Err(io_error(from, e)),
            }
            if fs::symlink_metadata(&to_path).is_ok() {
                return Err(EditError::Invalid {
                    file: (*to).to_owned(),
                    message: "a file already exists there".to_owned(),
                });
            }
            paths.push((from_path, to_path));
        }
        for (i, (from, to)) in paths.iter().enumerate() {
            let moved = to
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::rename(from, to));
            let Err(e) = moved else {
                continue;
            };
            let mut message = format!("can't move it: {e}");
            for (done_from, done_to) in paths[..i].iter().rev() {
                if let Err(e) = fs::rename(done_to, done_from) {
                    message.push_str(&format!("; moving back an earlier file failed too: {e}"));
                }
            }
            return Err(EditError::Io {
                file: moves[i].0.to_owned(),
                message,
            });
        }
        Ok(())
    }

    /// Writes each file's new content, one by one, each atomically. If a write fails, the
    /// files already written get their old content back, so no file is left changed.
    fn write_all(&self, writes: &[FileWrite<'_>]) -> Result<(), EditError> {
        for (i, (file, _, new)) in writes.iter().enumerate() {
            let path = self.path(file)?;
            let Err(e) = write_atomic(&path, new.as_deref()) else {
                continue;
            };
            let mut message = format!("can't write it: {e}");
            for (done, old, _) in writes[..i].iter().rev() {
                let undone = self
                    .path(done)
                    .and_then(|p| write_atomic(&p, old.as_deref()).map_err(|e| io_error(done, e)));
                if let Err(e) = undone {
                    message.push_str(&format!("; writing back the old content failed too: {e}"));
                }
            }
            return Err(EditError::Io {
                file: (*file).to_owned(),
                message,
            });
        }
        Ok(())
    }

    /// A file's path. File names are relative to the target root, with `/` between
    /// components, and can't lead outside it (ENG-EDIT, Content roots).
    fn path(&self, file: &str) -> Result<PathBuf, EditError> {
        let inside = !file.is_empty()
            && !file.contains(['\\', ':'])
            && file
                .split('/')
                .all(|c| !c.is_empty() && c != "." && c != "..");
        if inside {
            Ok(self.root.join(file))
        } else {
            Err(EditError::OutsideRoot {
                file: file.to_owned(),
            })
        }
    }
}

/// Replaces byte ranges of a text, leaving every other byte as it was. The ranges must lie
/// on character boundaries and not overlap.
fn apply_spans(
    file: &str,
    text: &str,
    edits: &[(Range<usize>, String)],
) -> Result<String, EditError> {
    let mut sorted: Vec<_> = edits.iter().collect();
    sorted.sort_by_key(|(r, _)| (r.start, r.end));
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (range, new) in sorted {
        let Some(kept) = (range.start >= at)
            .then(|| text.get(at..range.start))
            .flatten()
            .filter(|_| text.get(range.clone()).is_some())
        else {
            return Err(EditError::Invalid {
                file: file.to_owned(),
                message: format!(
                    "the span {}..{} doesn't fit the file",
                    range.start, range.end
                ),
            });
        };
        out.push_str(kept);
        out.push_str(new);
        at = range.end;
    }
    out.push_str(&text[at..]);
    Ok(out)
}

fn io_error(file: &str, e: io::Error) -> EditError {
    EditError::Io {
        file: file.to_owned(),
        message: e.to_string(),
    }
}

/// Replaces a file's content atomically: written to a temporary file beside it, flushed, and
/// renamed over it. `None` removes the file. A read-only file is never written.
pub(crate) fn write_atomic(path: &Path, text: Option<&str>) -> io::Result<()> {
    let existing = match fs::metadata(path) {
        Ok(meta) => Some(meta.permissions()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if existing.as_ref().is_some_and(|p| p.readonly()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the file is read-only",
        ));
    }
    let Some(text) = text else {
        return match existing {
            Some(_) => fs::remove_file(path),
            None => Ok(()),
        };
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Another extension than a source file's, so the file watcher ignores it.
    let tmp = path.with_file_name(format!(".{name}.edit-tmp"));
    let written = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        if let Some(perms) = existing {
            fs::set_permissions(&tmp, perms)?;
        }
        fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}
