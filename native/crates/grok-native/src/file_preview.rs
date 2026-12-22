//! Read-only previews. File contents are never evaluated as HTML or executed.
use std::{collections::{HashSet, VecDeque}, ffi::{OsStr, OsString}, fs, io::Read, path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock}, time::{Duration, Instant, SystemTime}};
use crate::i18n::Notice;
const LIMIT: usize = 512 * 1024;

#[derive(Clone, Debug)]
pub enum Content { Text { text: String, truncated: bool }, Image, Directory, Binary, Ambiguous(Vec<PathBuf>), Located }
#[derive(Clone, Debug)]
pub struct Preview { pub path: PathBuf, pub size: u64, pub content: Content }

fn local(path: &str) -> bool { !path.starts_with("\\\\") && !path.starts_with("//") && !path.contains("://") && !path.contains('\0') }
fn comparable(path: &Path) -> String { path.to_string_lossy().replace('\\', "/").to_lowercase() }
fn suffix_matches(path: &Path, suffix: &str) -> bool {
    let path = comparable(path); let suffix = suffix.replace('\\', "/").to_lowercase();
    path == suffix || path.ends_with(&format!("/{suffix}")) || !suffix.contains('/') && suffix.starts_with('.') && suffix[1..].contains('.') && path.ends_with(&suffix)
}

const MAX_INDEXED_FILES: usize = 12_000;
const MAX_INDEXED_DIRECTORIES: usize = 512;

struct FileIndex {
    roots: Vec<PathBuf>,
    directories: Vec<(PathBuf, SystemTime)>,
    names: Vec<(usize, OsString)>,
}

fn file_indexes() -> &'static Mutex<VecDeque<Arc<FileIndex>>> {
    static INDEXES: OnceLock<Mutex<VecDeque<Arc<FileIndex>>>> = OnceLock::new();
    INDEXES.get_or_init(Default::default)
}

fn modified(path: &Path) -> Option<SystemTime> { fs::metadata(path).ok()?.modified().ok() }

fn current_index(roots: &[PathBuf]) -> Option<Arc<FileIndex>> {
    let entry = {
        let mut entries = file_indexes().lock().ok()?;
        let index = entries.iter().position(|entry| entry.roots == roots)?;
        entries.remove(index)?
    };
    if !entry.directories.iter().all(|(dir, stamp)| modified(dir) == Some(*stamp)) { return None; }
    if let Ok(mut entries) = file_indexes().lock() {
        entries.retain(|existing| existing.roots != roots);
        entries.push_front(entry.clone());
        entries.truncate(2);
    }
    Some(entry)
}

fn candidate_path(dir: &Path, name: &OsStr, suffix: &str, basename: &str, legacy_suffix: bool) -> Option<PathBuf> {
    let text = name.to_string_lossy();
    let matches_name = if legacy_suffix { text.to_lowercase().ends_with(basename) }
        else { text.eq_ignore_ascii_case(basename) || !text.is_ascii() && text.to_lowercase() == basename };
    if !matches_name { return None; }
    let path = dir.join(name);
    (!suffix.contains('/') || suffix_matches(&path, suffix)).then_some(path)
}

fn io_error(error: std::io::Error) -> Notice {
    if error.kind() == std::io::ErrorKind::NotFound { Notice::Key("preview.missing") } else { error.to_string().into() }
}

fn locate(request: &str, roots: &[PathBuf], hints: &[PathBuf], recorded: bool) -> Result<Vec<PathBuf>, Notice> {
    if !local(request) || request.trim().is_empty() { return Err(Notice::Key("preview.unsupportedPath")); }
    let request_path = PathBuf::from(request);
    if request_path.is_absolute() {
        fs::metadata(&request_path).map_err(io_error)?;
        return Ok(vec![request_path]);
    }
    let mut exact = Vec::new();
    let mut inaccessible = None;
    for root in roots.iter().filter(|root| local(&root.to_string_lossy())) {
        let candidate = root.join(&request_path);
        match candidate.try_exists() {
            Ok(true) => exact.push(candidate),
            Ok(false) => {},
            Err(error) => { inaccessible.get_or_insert(error); }
        }
    }
    dedupe(&mut exact);
    if !exact.is_empty() { return Ok(exact); }
    if recorded { return Err(inaccessible.map_or(Notice::Key("preview.missing"), io_error)); }
    let mut suffix = request;
    while suffix.starts_with("./") || suffix.starts_with(".\\") { suffix = &suffix[2..]; }
    let mut matches: Vec<_> = hints.iter().filter(|path| path.is_absolute() && local(&path.to_string_lossy()) && suffix_matches(path, suffix) && path.exists()).cloned().collect();
    dedupe(&mut matches);
    if !matches.is_empty() { return Ok(matches); }
    let normalized = suffix.replace('\\', "/").to_lowercase();
    let basename = normalized.rsplit('/').next().unwrap_or(&normalized);
    let legacy_suffix = !normalized.contains('/') && normalized.starts_with('.') && normalized[1..].contains('.');
    if let Some(index) = current_index(roots) {
        let mut paths: Vec<_> = index.names.iter().filter_map(|(dir, name)| {
            candidate_path(&index.directories[*dir].0, name, &normalized, basename, legacy_suffix)
        }).filter(|path| path.is_file()).collect();
        dedupe(&mut paths);
        return if paths.is_empty() { Err(inaccessible.map_or(Notice::Key("preview.missing"), io_error)) } else { Ok(paths) };
    }
    let started = Instant::now(); let mut count = 0usize; let mut stack = Vec::new(); let mut incomplete = false;
    let mut complete_stamps = true;
    for root in roots.iter().filter(|path| !too_broad(path) && local(&path.to_string_lossy())) {
        let meta = fs::metadata(root).ok().filter(|meta| meta.is_dir());
        if let Some(meta) = meta { stack.push((root.clone(), 0, meta.modified().ok())); }
        else { complete_stamps = false; }
    }
    let mut visited = HashSet::new();
    let mut directories = Vec::new();
    let mut names = Vec::new();
    while let Some((dir, depth, stamp)) = stack.pop() {
        if started.elapsed() > Duration::from_secs(2) || count >= 50_000 { incomplete = true; break; }
        if !visited.insert(comparable(&dir)) { continue; }
        let dir_index = directories.len();
        if let Some(stamp) = stamp.filter(|_| dir_index < MAX_INDEXED_DIRECTORIES) { directories.push((dir.clone(), stamp)); }
        else { complete_stamps = false; }
        let Ok(entries) = fs::read_dir(&dir) else { complete_stamps = false; continue; };
        for entry in entries.flatten() {
            count += 1;
            if count > 50_000 || started.elapsed() > Duration::from_secs(2) { incomplete = true; break; }
            let Ok(kind) = entry.file_type() else { continue; };
            if kind.is_symlink() { continue; }
            if kind.is_file() {
                let name = entry.file_name();
                if let Some(path) = candidate_path(&dir, &name, &normalized, basename, legacy_suffix) { matches.push(path); }
                if complete_stamps && names.len() < MAX_INDEXED_FILES { names.push((dir_index, name)); }
                else { complete_stamps = false; }
                continue;
            }
            if kind.is_dir() && depth < 12 && !["node_modules", ".git", "dist", "release", "target", "__pycache__", ".venv", "venv", ".next", "coverage", "vendor", "build", ".cache", "out"]
                .contains(&entry.file_name().to_string_lossy().as_ref()) {
                stack.push((entry.path(), depth + 1, entry.metadata().ok().and_then(|meta| meta.modified().ok())));
            }
        }
    }
    dedupe(&mut matches);
    if incomplete { return Err(Notice::Key("preview.searchIncomplete")); }
    if complete_stamps && !directories.is_empty() {
        if let Ok(mut entries) = file_indexes().lock() {
            entries.retain(|entry| entry.roots != roots);
            entries.push_front(Arc::new(FileIndex { roots: roots.to_vec(), names, directories }));
            entries.truncate(2);
        }
    }
    if matches.is_empty() { Err(inaccessible.map_or(Notice::Key("preview.missing"), io_error)) } else { Ok(matches) }
}

/// Resolve a path already recorded in the transcript without inferring paths
/// from free-form model output. An exact hint can point to an excluded build folder.
pub fn transcript_hint(path: &Path, cwd: Option<&Path>) -> Option<PathBuf> {
    if !local(&path.to_string_lossy()) { return None; }
    if path.is_absolute() { return Some(path.to_path_buf()); }
    if path.as_os_str().is_empty() || path.components().any(|part| !matches!(part, std::path::Component::Normal(_) | std::path::Component::CurDir)) {
        return None;
    }
    Some(cwd.filter(|dir| dir.is_absolute())?.join(path))
}
fn too_broad(path: &Path) -> bool {
    let parts: Vec<_> = path.components().filter_map(|component| if let std::path::Component::Normal(part) = component {
        Some(part.to_string_lossy().to_lowercase())
    } else { None }).collect();
    parts.len() < 2 || parts.len() == 2 && ["users", "windows", "program files", "program files (x86)", "programdata"].contains(&parts[0].as_str())
}
fn dedupe(paths: &mut Vec<PathBuf>) { let mut seen = HashSet::new(); paths.retain(|path| seen.insert(comparable(path))); }

pub fn resolve_link(request: &str, roots: &[PathBuf], hints: &[PathBuf]) -> Option<PathBuf> {
    let mut paths = locate(request, roots, hints, false).ok()?;
    if paths.len() != 1 { return None; }
    let path = paths.pop()?;
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_dir() && (!meta.is_file() || fs::File::open(&path).is_err()) { return None; }
    Some(path)
}

pub fn read(request: &str, roots: &[PathBuf], hints: &[PathBuf], contents: bool, recorded: bool) -> Result<Preview, Notice> {
    let paths = locate(request, roots, hints, recorded)?;
    if paths.len() > 1 { return Ok(Preview { path: PathBuf::from(request), size: 0, content: Content::Ambiguous(paths) }); }
    let path = paths.into_iter().next().ok_or(Notice::Key("preview.missing"))?;
    if !contents { return Ok(Preview { path, size: 0, content: Content::Located }); }
    let meta = fs::metadata(&path).map_err(io_error)?;
    if meta.is_dir() { return Ok(Preview { path, size: meta.len(), content: Content::Directory }); }
    if crate::media::image_extension(&path) {
        return Ok(Preview { path, size: meta.len(), content: Content::Image });
    }
    let mut bytes = Vec::new();
    fs::File::open(&path).map_err(io_error)?.take((LIMIT + 1) as u64).read_to_end(&mut bytes).map_err(io_error)?;
    let truncated = bytes.len() > LIMIT; bytes.truncate(LIMIT);
    let text = decode(&bytes, truncated);
    Ok(Preview { path, size: meta.len(), content: text.map(|text| Content::Text { text, truncated }).unwrap_or(Content::Binary) })
}
fn decode(bytes: &[u8], truncated: bool) -> Option<String> {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little = bytes[0] == 0xff;
        if (bytes.len() - 2) % 2 != 0 && !truncated { return None; }
        let mut units: Vec<_> = bytes[2..].chunks_exact(2).map(|pair| if little { u16::from_le_bytes([pair[0], pair[1]]) } else { u16::from_be_bytes([pair[0], pair[1]]) }).collect();
        if truncated && units.last().is_some_and(|last| (0xd800..=0xdbff).contains(last)) { units.pop(); }
        String::from_utf16(&units).ok()
    } else {
        if bytes.contains(&0) { return None; }
        let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
        match std::str::from_utf8(bytes) {
            Ok(text) => Some(text.into()),
            Err(error) if truncated && error.error_len().is_none() => std::str::from_utf8(&bytes[..error.valid_up_to()]).ok().map(str::to_string),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_decodes_text_and_preserves_ambiguous_project_files() {
        assert_eq!(decode(&[0xff,0xfe,b'A',0], false).as_deref(), Some("A"));
        assert_eq!(decode(&[0xfe,0xff,0,b'A'], false).as_deref(), Some("A"));
        assert!(decode(&[b'A',0,b'B'], false).is_none());
        assert_eq!(decode(&[b'a',0xe4,0xb8], true).as_deref(), Some("a"));
        assert!(locate("\\\\server\\share\\file.txt", &[], &[], false).is_err());
        let root = std::env::temp_dir().join(format!("grok-preview-{}", std::process::id()));
        fs::create_dir_all(root.join("one")).unwrap(); fs::create_dir_all(root.join("two")).unwrap();
        let first = root.join("one/note.txt"); let second = root.join("two/note.txt");
        fs::write(&first, "hello").unwrap(); fs::write(&second, "world").unwrap();
        assert_eq!(locate("note.txt", &[root.clone()], &[], false).unwrap().len(), 2);
        assert!(resolve_link("note.txt", std::slice::from_ref(&root), &[]).is_none());
        assert!(resolve_link("missing.md", std::slice::from_ref(&root), &[]).is_none());
        assert_eq!(resolve_link("one/note.txt", std::slice::from_ref(&root), &[]), Some(first.clone()));
        let added = root.join("two/new.txt");
        assert_eq!(locate("new.txt", std::slice::from_ref(&root), &[], false), Err(Notice::Key("preview.missing")));
        fs::write(&added, "added").unwrap();
        assert_eq!(locate("new.txt", std::slice::from_ref(&root), &[], false).unwrap(), [added.clone()]);
        fs::remove_file(added).unwrap();
        assert_eq!(locate("note.txt", &[root.clone()], &[first.clone()], true), Err(Notice::Key("preview.missing")));
        let missing = root.join("note.txt");
        assert_eq!(locate(missing.to_str().unwrap(), &[root.clone()], &[first.clone()], false), Err(Notice::Key("preview.missing")));
        assert!(matches!(read("one/note.txt", &[root.clone()], &[], true, true).unwrap().content, Content::Text { .. }));
        assert!(matches!(read(first.to_str().unwrap(), &[], &[], false, false).unwrap().content, Content::Located));
        fs::create_dir(root.join("dist")).unwrap();
        let generated = root.join("dist/summary.txt");
        fs::write(&generated, "sample report").unwrap();
        assert_eq!(locate("summary.txt", std::slice::from_ref(&root), &[], false), Err(Notice::Key("preview.missing")));
        let hint = transcript_hint(Path::new("dist/summary.txt"), Some(&root)).unwrap();
        assert_eq!(locate("summary.txt", std::slice::from_ref(&root), &[hint], false).unwrap(), [generated.clone()]);
        assert!(transcript_hint(Path::new("../summary.txt"), Some(&root)).is_none());
        fs::remove_file(generated).unwrap(); fs::remove_dir(root.join("dist")).unwrap();
        fs::remove_file(first).unwrap(); fs::remove_file(second).unwrap();
        fs::remove_dir(root.join("one")).unwrap(); fs::remove_dir(root.join("two")).unwrap(); fs::remove_dir(root).unwrap();
    }
}
