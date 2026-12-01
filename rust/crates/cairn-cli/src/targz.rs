//! Minimal `.tar.gz` writer (ustar + stored-block gzip).

use std::io::Write;
use std::path::{Path, PathBuf};

/// ustar mode bits of a file: the Unix permission bits, 0o644 elsewhere.
fn file_mode(meta: &std::fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.permissions().mode() & 0o777
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0o644
    }
}

const BLOCK: usize = 512;
const NAME_MAX: usize = 100;
const PREFIX_MAX: usize = 155;

fn octal_field(out: &mut [u8], value: u64) {
    let text = format!("{value:011o}");
    let bytes = text.as_bytes();
    let n = bytes.len().min(out.len());
    out[..n].copy_from_slice(&bytes[..n]);
}

/// Where a member name lives in the ustar header.
enum MemberName {
    /// Fits the 100-byte `name` field.
    Short(String),
    /// Split across the 155-byte `prefix` field and `name`.
    Split { prefix: String, name: String },
    /// Needs a GNU long-name entry; `name` carries a 100-byte fallback.
    Long { name: String },
}

/// A member name is never lost.
fn member_name(path: &str) -> MemberName {
    if path.len() <= NAME_MAX {
        return MemberName::Short(path.to_string());
    }
    // Split at the last '/' that leaves <=100 name bytes and <=155 prefix bytes.
    let mut split = None;
    for (i, b) in path.bytes().enumerate() {
        if b != b'/' || i == 0 || path.len() - i - 1 > NAME_MAX || i > PREFIX_MAX {
            continue;
        }
        split = Some(i);
    }
    match split {
        Some(i) => MemberName::Split {
            prefix: path[..i].to_string(),
            name: path[i + 1..].to_string(),
        },
        None => MemberName::Long {
            name: short_field(path).to_string(),
        },
    }
}

fn header(path: &str, size: u64, mtime: u64, mode: u32, is_dir: bool) -> [u8; BLOCK] {
    header_with_typeflag(
        path,
        size,
        mtime,
        mode,
        if is_dir { b'5' } else { b'0' },
        &[],
    )
}

/// A ustar header; `linkname` (at most `NAME_MAX` bytes) fills the link field.
fn header_with_typeflag(
    path: &str,
    size: u64,
    mtime: u64,
    mode: u32,
    typeflag: u8,
    linkname: &[u8],
) -> [u8; BLOCK] {
    let mut h = [0u8; BLOCK];
    match member_name(path) {
        MemberName::Short(name) | MemberName::Long { name, .. } => {
            let bytes = name.as_bytes();
            h[..bytes.len()].copy_from_slice(bytes);
        }
        MemberName::Split { prefix, name } => {
            let bytes = name.as_bytes();
            h[..bytes.len()].copy_from_slice(bytes);
            let prefix = prefix.as_bytes();
            h[345..345 + prefix.len()].copy_from_slice(prefix);
        }
    }
    let mode_text = format!("{:07o}", mode & 0o7777);
    h[100..100 + mode_text.len()].copy_from_slice(mode_text.as_bytes());
    h[108..115].copy_from_slice(b"0000000"); // uid
    h[116..123].copy_from_slice(b"0000000"); // gid
    octal_field(&mut h[124..136], size);
    octal_field(&mut h[136..148], mtime);
    h[148..156].copy_from_slice(b"        "); // checksum placeholder
    h[156] = typeflag;
    h[157..157 + linkname.len()].copy_from_slice(linkname);
    h[257..263].copy_from_slice(b"ustar\0"); // magic
    h[263..265].copy_from_slice(b"00"); // version
    let sum: u32 = h.iter().map(|b| *b as u32).sum();
    let checksum = format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(checksum.as_bytes());
    h
}

/// A GNU `././@LongLink` entry of `typeflag` (`L` member name, `K` link
/// target) carrying `value` for the next header.
fn longlink_entry(typeflag: u8, value: &str) -> Vec<u8> {
    let data = format!("{value}\0").into_bytes();
    let mut out = Vec::with_capacity(BLOCK + data.len() + BLOCK);
    let h = header_with_typeflag("././@LongLink", data.len() as u64, 0, 0o644, typeflag, &[]);
    out.extend_from_slice(&h);
    out.extend_from_slice(&data);
    let pad = (BLOCK - (data.len() % BLOCK)) % BLOCK;
    out.extend(std::iter::repeat_n(0u8, pad));
    out
}

/// The first `NAME_MAX` bytes of `value` at a character boundary.
fn short_field(value: &str) -> &str {
    if value.len() <= NAME_MAX {
        return value;
    }
    let mut end = NAME_MAX;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

/// A symlink member: an optional long-link entry, then a type-2 header whose
/// `linkname` is the target.
fn symlink_member(name: &str, mtime: u64, target: &str) -> Vec<u8> {
    let mut out = Vec::new();
    if target.len() > NAME_MAX {
        out.extend(longlink_entry(b'K', target));
    }
    let field = short_field(target).as_bytes();
    out.extend_from_slice(&header_with_typeflag(name, 0, mtime, 0o777, b'2', field));
    out
}

/// The io error with the path it happened at.
pub(crate) fn io_at(e: &std::io::Error, path: &Path) -> std::io::Error {
    std::io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

/// One archive member: a directory, a regular file, or a symlink (never followed).
enum Member {
    Dir {
        name: String,
        mtime: u64,
    },
    File {
        name: String,
        size: u64,
        mode: u32,
        mtime: u64,
        path: PathBuf,
    },
    Symlink {
        name: String,
        mtime: u64,
        target: String,
    },
}

fn dir_entries(root: &Path) -> std::io::Result<Vec<(std::fs::FileType, std::fs::DirEntry)>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(root).map_err(|e| io_at(&e, root))? {
        let entry = entry.map_err(|e| io_at(&e, root))?;
        out.push((entry.file_type().map_err(|e| io_at(&e, root))?, entry));
    }
    Ok(out)
}

/// Every member under `root`, sorted; a directory that cannot be listed is an error.
fn walk_sorted(root: &Path, arc_prefix: &str, out: &mut Vec<Member>) -> std::io::Result<()> {
    let mut entries = dir_entries(root)?;
    entries.sort_by_key(|(_, e)| e.file_name());
    for (file_type, entry) in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        let arcname = if arc_prefix.is_empty() {
            name
        } else {
            format!("{arc_prefix}/{name}")
        };
        let path = entry.path();
        if file_type.is_symlink() {
            out.push(Member::Symlink {
                name: arcname,
                mtime: mtime_of(&path),
                target: std::fs::read_link(&path)
                    .map_err(|e| io_at(&e, &path))?
                    .to_string_lossy()
                    .to_string(),
            });
        } else if file_type.is_dir() {
            out.push(Member::Dir {
                name: arcname.clone(),
                mtime: mtime_of(&path),
            });
            walk_sorted(&path, &arcname, out)?;
        } else {
            let meta = match std::fs::metadata(&path) {
                Ok(meta) => meta,
                // Vanished between listing and statting: nothing left to archive.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(io_at(&e, &path)),
            };
            out.push(Member::File {
                name: arcname,
                size: meta.len(),
                mode: file_mode(&meta),
                mtime: mtime_of(&path),
                path,
            });
        }
    }
    Ok(())
}

fn mtime_of(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for byte in data {
        crc = table[((crc ^ *byte as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

/// Write `root` recursively as a ustar archive under `arcname`.
pub fn write_tar(root: &Path, arcname: &str, out_path: &Path) -> std::io::Result<()> {
    let tar = tar_bytes(root, arcname)?;
    write_renamed(out_path, |file| file.write_all(&tar))
}

/// Write `root` recursively as a gzip'd ustar archive under `arcname`.
pub fn write_tar_gz(root: &Path, arcname: &str, out_path: &Path) -> std::io::Result<()> {
    let tar = tar_bytes(root, arcname)?;
    let mut gz: Vec<u8> = Vec::new();
    // gzip header: deflate, no flags, mtime 0, unknown OS.
    gz.write_all(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xff])?;
    // deflate stored blocks: valid, deterministic, no compressor dependency.
    let mut offset = 0usize;
    while offset < tar.len() {
        let chunk = &tar[offset..(offset + 65_535).min(tar.len())];
        let last = offset + chunk.len() >= tar.len();
        let len = chunk.len() as u16;
        gz.write_all(&[if last { 1 } else { 0 }])?;
        gz.write_all(&len.to_le_bytes())?;
        gz.write_all(&(!len).to_le_bytes())?;
        gz.write_all(chunk)?;
        offset += chunk.len();
    }
    gz.write_all(&crc32(&tar).to_le_bytes())?;
    gz.write_all(&(tar.len() as u32).to_le_bytes())?;
    write_renamed(out_path, |file| file.write_all(&gz))
}

/// Write through a sibling temp file, renamed into place only on success.
fn write_renamed(
    out_path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut tmp_name = out_path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(".{}.{}.tmp", std::process::id(), nanos));
    let tmp = out_path.with_file_name(tmp_name);
    let written = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp).map_err(|e| io_at(&e, &tmp))?;
        write(&mut file)?;
        file.flush()?;
        std::fs::rename(&tmp, out_path).map_err(|e| io_at(&e, out_path))
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Whether `name` needs a GNU long-name entry ahead of its header.
fn needs_longname(name: &str) -> bool {
    matches!(member_name(name), MemberName::Long { .. })
}

fn tar_bytes(root: &Path, arcname: &str) -> std::io::Result<Vec<u8>> {
    let mut tar: Vec<u8> = Vec::new();
    let mtime = mtime_of(root);
    tar.extend_from_slice(&header(arcname, 0, mtime, 0o755, true));
    let mut members = Vec::new();
    walk_sorted(root, arcname, &mut members)?;
    for member in &members {
        match member {
            Member::Dir { name, mtime } => {
                tar.extend_from_slice(&header(name, 0, *mtime, 0o755, true));
            }
            Member::File {
                name,
                size,
                mode,
                mtime,
                path,
            } => {
                if needs_longname(name) {
                    tar.extend(longlink_entry(b'L', name));
                }
                tar.extend_from_slice(&header(name, *size, *mtime, *mode, false));
                if *size > 0 {
                    let data = std::fs::read(path).map_err(|e| io_at(&e, path))?;
                    tar.extend_from_slice(&data);
                    let pad = (BLOCK - (data.len() % BLOCK)) % BLOCK;
                    tar.extend(std::iter::repeat_n(0u8, pad));
                }
            }
            Member::Symlink {
                name,
                mtime,
                target,
            } => {
                if needs_longname(name) {
                    tar.extend(longlink_entry(b'L', name));
                }
                tar.extend(symlink_member(name, *mtime, target));
            }
        }
    }
    tar.extend(std::iter::repeat_n(0u8, BLOCK * 2));
    Ok(tar)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("cairn-targz-{tag}-{}-{nanos}", std::process::id()))
    }

    fn member_names(tar: &[u8]) -> Vec<String> {
        read_members(tar).into_iter().map(|m| m.name).collect()
    }

    #[test]
    fn crc32_matches_the_reference_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn tarball_round_trips_headers_and_bytes() {
        let dir = temp_dir("round-trip");
        let root = dir.join(".knowledge");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("a.md"), b"alpha").unwrap();
        std::fs::write(root.join("sub").join("b.md"), b"beta!").unwrap();

        let out = dir.join("bundle.tar.gz");
        write_tar_gz(&root, ".knowledge", &out).unwrap();
        let raw = std::fs::read(&out).unwrap();

        // gzip envelope
        assert_eq!(&raw[..3], &[0x1f, 0x8b, 0x08]);
        let crc = u32::from_le_bytes(raw[raw.len() - 8..raw.len() - 4].try_into().unwrap());
        let isize_ = u32::from_le_bytes(raw[raw.len() - 4..].try_into().unwrap());
        assert_eq!(isize_ as usize, gunzip_stored(&raw).len());
        assert_eq!(crc32(&gunzip_stored(&raw)), crc);

        // tar structure
        let tar = gunzip_stored(&raw);
        assert_eq!(&tar[257..263], b"ustar\0");
        assert_eq!(&tar[0..11], b".knowledge\0");
        assert_eq!(&tar[156..157], b"5"); // dir entry
        assert_eq!(
            member_names(&tar),
            vec![
                ".knowledge",
                ".knowledge/a.md",
                ".knowledge/sub",
                ".knowledge/sub/b.md"
            ]
        );
        let a = find_entry(&tar, ".knowledge/a.md");
        assert_eq!(&tar[a..a + 5], b"alpha");
        let b = find_entry(&tar, ".knowledge/sub/b.md");
        assert_eq!(&tar[b..b + 5], b"beta!");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn long_member_names_survive_prefix_and_longlink_paths() {
        let dir = temp_dir("long");
        let root = dir.join(".knowledge");
        // 106-byte member name: needs the ustar prefix field.
        let prefix_name = format!(
            ".knowledge/memory/raw/2026-10-16-cairn-doctor-exits-1-on-fail-environment-zcode-{}-f7cbd0.md",
            "x".repeat(16)
        );
        assert!(prefix_name.len() > NAME_MAX && prefix_name.len() <= NAME_MAX + PREFIX_MAX + 1);
        std::fs::create_dir_all(root.join("memory/raw")).unwrap();
        std::fs::write(root.join(&prefix_name[".knowledge/".len()..]), b"doc").unwrap();
        // 256+ byte member name: needs a GNU long-name entry.
        let deep = vec!["dddddddd"; 30].join("/");
        let long_name = format!(".knowledge/{deep}/n.md");
        assert!(long_name.len() > NAME_MAX + PREFIX_MAX + 1);
        std::fs::create_dir_all(root.join(&deep)).unwrap();
        std::fs::write(root.join(&deep).join("n.md"), b"deep").unwrap();

        let out = dir.join("bundle.tar.gz");
        write_tar_gz(&root, ".knowledge", &out).unwrap();
        let tar = gunzip_stored(&std::fs::read(&out).unwrap());
        let names = member_names(&tar);
        assert!(names.contains(&prefix_name), "prefix name lost: {names:?}");
        assert!(names.contains(&long_name), "long name lost: {names:?}");
        // The long-name carrier entry itself is metadata, not a member.
        assert!(!names.iter().any(|n| n.contains("@LongLink")));
        assert_eq!(
            &tar[find_entry(&tar, &prefix_name)..find_entry(&tar, &prefix_name) + 3],
            b"doc"
        );
        assert_eq!(
            &tar[find_entry(&tar, &long_name)..find_entry(&tar, &long_name) + 4],
            b"deep"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[cfg(unix)]
    fn symlinks_are_recorded_as_members_and_never_followed() {
        let dir = temp_dir("symlink");
        let root = dir.join(".knowledge");
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::fs::write(root.join("real/inner.md"), b"inner").unwrap();
        std::fs::write(root.join("a.md"), b"alpha").unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("linked-dir")).unwrap();
        std::os::unix::fs::symlink("nowhere.md", root.join("dangling")).unwrap();
        // A target past the 100-byte link field needs a GNU long-link entry.
        let deep_target = format!("../{}", vec!["ddddd"; 24].join("/"));
        assert!(deep_target.len() > NAME_MAX);
        std::os::unix::fs::symlink(&deep_target, root.join("long-link")).unwrap();

        let out = dir.join("bundle.tar");
        write_tar(&root, ".knowledge", &out).expect("a symlink must not abort the archive");
        let tar = std::fs::read(&out).unwrap();
        let members = read_members(&tar);
        let names: Vec<String> = members.iter().map(|m| m.name.clone()).collect();
        assert_eq!(
            names,
            vec![
                ".knowledge",
                ".knowledge/a.md",
                ".knowledge/dangling",
                ".knowledge/linked-dir",
                ".knowledge/long-link",
                ".knowledge/real",
                ".knowledge/real/inner.md",
            ]
        );
        let link = |name: &str| members.iter().find(|m| m.name == name).unwrap();
        assert_eq!(link(".knowledge/linked-dir").typeflag, b'2');
        assert_eq!(
            link(".knowledge/linked-dir").linkname,
            root.join("real").to_string_lossy()
        );
        assert_eq!(link(".knowledge/dangling").typeflag, b'2');
        assert_eq!(link(".knowledge/dangling").linkname, "nowhere.md");
        assert_eq!(link(".knowledge/long-link").linkname, deep_target);
        assert_eq!(link(".knowledge/a.md").typeflag, b'0');
        assert_eq!(link(".knowledge/a.md").linkname, "");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[cfg(unix)]
    fn an_unlistable_directory_fails_the_archive() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = temp_dir("locked");
        let root = dir.join(".knowledge");
        let locked = root.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("secret.md"), b"x").unwrap();
        std::fs::write(root.join("a.md"), b"alpha").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

        let out = dir.join("bundle.tar");
        let written = write_tar(&root, ".knowledge", &out);
        let listable = std::fs::read_dir(&locked).is_ok();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if listable {
            std::fs::remove_dir_all(&dir).ok();
            return; // a privileged runner is not restricted by the mode bits
        }
        let err = written.expect_err("an unlistable directory must not be omitted silently");
        assert!(err.to_string().contains("locked"), "{err}");
        assert!(!out.exists(), "no partial archive is left behind");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_archive_lands_by_rename_and_leaves_no_temp_file() {
        let dir = temp_dir("rename");
        let root = dir.join(".knowledge");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.md"), b"new").unwrap();
        let out = dir.join("bundle.tar");
        std::fs::write(&out, b"stale previous export").unwrap();

        write_tar(&root, ".knowledge", &out).unwrap();
        let raw = std::fs::read(&out).unwrap();
        assert_eq!(
            &raw[..11],
            b".knowledge\0",
            "the destination is the new archive"
        );
        let leftovers: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn gunzip_stored(raw: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut offset = 10;
        while offset < raw.len() - 8 {
            let bfinal = raw[offset] & 1;
            assert_eq!(raw[offset] >> 1, 0, "stored blocks only");
            let len = u16::from_le_bytes(raw[offset + 1..offset + 3].try_into().unwrap()) as usize;
            out.extend_from_slice(&raw[offset + 5..offset + 5 + len]);
            offset += 5 + len;
            if bfinal == 1 {
                break;
            }
        }
        out
    }

    fn header_size(tar: &[u8], offset: usize) -> u64 {
        let size_text = String::from_utf8_lossy(&tar[offset + 124..offset + 136]);
        u64::from_str_radix(size_text.trim_end_matches(['\0', ' ']).trim(), 8).unwrap_or(0)
    }

    /// A member header as tar reads it.
    struct ReadMember {
        name: String,
        data_at: usize,
        typeflag: u8,
        linkname: String,
    }

    /// Every member, resolving prefix fields and GNU long-name/long-link
    /// entries the way tar does, and rejecting headers whose checksum does
    /// not match, like both real readers.
    fn read_members(tar: &[u8]) -> Vec<ReadMember> {
        let mut out = Vec::new();
        let mut offset = 0;
        let mut pending: Vec<(u8, String)> = Vec::new();
        while offset + BLOCK <= tar.len() {
            if tar[offset..offset + BLOCK].iter().all(|b| *b == 0) {
                break;
            }
            let stored = &tar[offset..offset + BLOCK];
            let stored_sum =
                u64::from_str_radix(String::from_utf8_lossy(&stored[148..154]).trim(), 8)
                    .unwrap_or(u64::MAX);
            let computed: u32 = stored
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    if (148..156).contains(&i) {
                        b' ' as u32
                    } else {
                        *b as u32
                    }
                })
                .sum();
            assert_eq!(
                stored_sum, computed as u64,
                "bad checksum at header offset {offset}: stored 0o{stored_sum:o} computed 0o{computed:o}"
            );
            let size = header_size(tar, offset);
            let data_at = offset + BLOCK;
            let field = |from: usize, to: usize| -> String {
                let raw = &tar[offset + from..offset + to];
                let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
                String::from_utf8_lossy(&raw[..end]).to_string()
            };
            let typeflag = tar[offset + 156];
            let padded = BLOCK
                + (size as usize / BLOCK) * BLOCK
                + usize::from(!(size as usize).is_multiple_of(BLOCK)) * BLOCK;
            match typeflag {
                b'L' | b'K' => {
                    let end = tar[data_at..]
                        .iter()
                        .position(|b| *b == 0)
                        .unwrap_or(size as usize);
                    pending.push((
                        typeflag,
                        String::from_utf8_lossy(&tar[data_at..data_at + end]).to_string(),
                    ));
                }
                _ => {
                    let carrier = |flag: u8| {
                        pending
                            .iter()
                            .find(|(f, _)| *f == flag)
                            .map(|(_, value)| value.clone())
                    };
                    let name = carrier(b'L').unwrap_or_else(|| {
                        let prefix = field(345, 500);
                        let name = field(0, 100);
                        if prefix.is_empty() {
                            name
                        } else {
                            format!("{prefix}/{name}")
                        }
                    });
                    out.push(ReadMember {
                        name,
                        data_at,
                        typeflag,
                        linkname: carrier(b'K').unwrap_or_else(|| field(157, 257)),
                    });
                    pending.clear();
                }
            }
            offset += padded;
        }
        out
    }

    fn find_entry(tar: &[u8], name: &str) -> usize {
        read_members(tar)
            .into_iter()
            .find(|m| m.name == name)
            .map(|m| m.data_at)
            .unwrap_or_else(|| panic!("entry {name} not found"))
    }
}
