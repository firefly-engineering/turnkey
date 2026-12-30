//! Tests through a real Linux FUSE mount
//!
//! Each test mounts a view and uses it as any program would, with `std::fs`.
//! They need `/dev/fuse` and `fusermount3`, and say so and pass without them:
//!
//! ```bash
//! cargo test -p composition --features fuse --test fuse_mount
//! ```

#![cfg(all(target_os = "linux", feature = "fuse"))]

use std::fs::{self, File, FileTimes};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use composition::fuse::{FuseBackend, check_fuse_availability};
use composition::{CellConfig, CompositionBackend, CompositionConfig};
use tempfile::TempDir;

/// A repository, a cell and an output directory, mounted together
struct Mounted {
    // Dropped first, which unmounts
    backend: FuseBackend,
    dir: TempDir,
}

impl Mounted {
    /// Mount the view, with `configure` applied to its configuration.
    /// `None` if this machine can't mount FUSE filesystems.
    fn new(configure: impl FnOnce(CompositionConfig) -> CompositionConfig) -> Option<Self> {
        let availability = check_fuse_availability();
        if !availability.is_available() {
            eprintln!("SKIPPED: FUSE is not available here");
            return None;
        }

        let dir = TempDir::new().unwrap();
        let at = |path: &str| dir.path().join(path);
        for (path, content) in [
            ("repo/src/main.rs", "fn main() {}\n"),
            ("repo/.envrc", "use flake\n"),
            ("repo/go-deps.toml", "\n"),
            ("repo/.buckconfig", "the repo's own\n"),
            ("cell/vendor/lib.go", "package lib\n"),
        ] {
            fs::create_dir_all(at(path).parent().unwrap()).unwrap();
            fs::write(at(path), content).unwrap();
        }
        // As in the Nix store
        fs::set_permissions(at("cell/vendor/lib.go"), PermissionsExt::from_mode(0o444)).unwrap();

        let config = CompositionConfig::new(at("mnt"), at("repo"))
            .with_output_mount("buck-out", at("out/buck"));
        let mut backend = FuseBackend::new(configure(config));
        backend.mount().expect("mount");
        Some(Self { backend, dir })
    }

    fn path(&self, path: &str) -> PathBuf {
        self.dir.path().join("mnt").join(path)
    }

    /// A path outside the mount
    fn real(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn with_editable_cell() -> Option<Self> {
        Self::new(|config| {
            let source = config.repo_root.with_file_name("cell");
            config
                .with_cell(CellConfig::new("godeps", source).with_editable(true))
                .with_editing(true)
        })
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn assert_read_only<T: std::fmt::Debug>(result: std::io::Result<T>) {
    assert_eq!(result.unwrap_err().kind(), ErrorKind::ReadOnlyFilesystem);
}

#[test]
fn buckconfig_is_at_the_mount_root() {
    let Some(m) = Mounted::with_editable_cell() else {
        return;
    };

    let config = fs::read_to_string(m.path(".buckconfig")).unwrap();
    assert!(config.contains("    root = root\n"), "{config}");
    assert!(
        config.contains("    godeps = external/godeps\n"),
        "{config}"
    );
    assert!(m.path(".buckroot").is_file());

    // The source cell has its own, which only names the build files
    let source_config = fs::read_to_string(m.path("root/.buckconfig")).unwrap();
    assert_eq!(source_config, "[buildfile]\n    name = rules.star\n");

    assert_eq!(
        names(&m.path("")),
        [
            ".buckconfig",
            ".buckroot",
            ".envrc",
            "buck-out",
            "external",
            "root"
        ]
    );
    assert_eq!(names(&m.path("external")), ["godeps"]);
}

#[test]
fn source_is_served_read_only() {
    let Some(m) = Mounted::new(|config| config) else {
        return;
    };

    let main = m.path("root/src/main.rs");
    assert_eq!(fs::read_to_string(&main).unwrap(), "fn main() {}\n");
    assert_read_only(fs::write(&main, "changed"));
    assert_read_only(fs::write(m.path("root/new"), "new"));
    assert_read_only(fs::remove_file(&main));
    assert_read_only(fs::create_dir(m.path("new")));
    assert_read_only(fs::set_permissions(&main, PermissionsExt::from_mode(0o600)));
    assert_read_only(fs::rename(&main, m.path("buck-out/main.rs")));
    assert_eq!(
        fs::read_to_string(m.real("repo/src/main.rs")).unwrap(),
        "fn main() {}\n"
    );
}

#[test]
fn excluded_entries_are_hidden() {
    let Some(m) =
        Mounted::new(|config| config.with_excludes(vec![".envrc".into(), "*-deps.toml".into()]))
    else {
        return;
    };

    assert_eq!(names(&m.path("root")), [".buckconfig", "src"]);
    for hidden in ["root/.envrc", "root/go-deps.toml"] {
        let error = fs::metadata(m.path(hidden)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NotFound, "{hidden}");
    }
}

#[test]
fn output_mounts_map_to_their_directories() {
    let Some(m) = Mounted::new(|config| {
        let target = config.repo_root.with_file_name("cargo-target");
        config.with_output_mount("target", target)
    }) else {
        return;
    };

    fs::write(m.path("buck-out/a"), "a").unwrap();
    fs::write(m.path("target/b"), "b").unwrap();
    assert_eq!(fs::read_to_string(m.real("out/buck/a")).unwrap(), "a");
    assert_eq!(fs::read_to_string(m.real("cargo-target/b")).unwrap(), "b");

    // And back, for a file that appears behind the mount
    fs::write(m.real("out/buck/c"), "c").unwrap();
    assert_eq!(fs::read_to_string(m.path("buck-out/c")).unwrap(), "c");
}

/// As `serve` configures a view: no output of its own
#[test]
fn the_default_buck_out_is_writable() {
    let Some(m) = Mounted::new(|mut config| {
        config.output_mounts.clear();
        let cache = config.repo_root.with_file_name("cache");
        config.with_default_buck_out(&cache)
    }) else {
        return;
    };

    fs::write(m.path("buck-out/a"), "a").unwrap();
    fs::rename(m.path("buck-out/a"), m.path("buck-out/b")).unwrap();
    assert_eq!(fs::read_to_string(m.path("buck-out/b")).unwrap(), "a");

    // It is in the cache directory, not in the repository
    let [mount_dir] = &names(&m.real("cache/turnkey/composed"))[..] else {
        panic!("expected one directory in the cache");
    };
    let real = m.real(&format!("cache/turnkey/composed/{mount_dir}/buck-out/b"));
    assert_eq!(fs::read_to_string(real).unwrap(), "a");
    assert!(!m.real("repo/buck-out").exists());

    fs::remove_file(m.path("buck-out/b")).unwrap();
    assert!(names(&m.path("buck-out")).is_empty());
}

#[test]
fn files_are_created_and_written() {
    let Some(m) = Mounted::new(|config| config) else {
        return;
    };
    let path = m.path("buck-out/file");

    // More than one request's worth, at offsets
    let content: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    let mut file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    file.write_all(&content).unwrap();
    file.write_all_at(b"patched", 1_500_000).unwrap();
    file.sync_all().unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    let mut read = Vec::new();
    file.read_to_end(&mut read).unwrap();

    let mut expected = content;
    expected[1_500_000..1_500_007].copy_from_slice(b"patched");
    assert!(read == expected);
    assert!(fs::read(m.real("out/buck/file")).unwrap() == expected);

    let again = File::options().write(true).create_new(true).open(&path);
    assert_eq!(again.unwrap_err().kind(), ErrorKind::AlreadyExists);

    let mut file = File::options().append(true).open(&path).unwrap();
    file.write_all(b"end").unwrap();
    assert!(fs::read(&path).unwrap().ends_with(b"end"));

    fs::write(&path, "short").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "short");
}

#[test]
fn a_file_created_read_only_can_be_written_by_its_creator() {
    let Some(m) = Mounted::new(|config| config) else {
        return;
    };
    let path = m.path("buck-out/artifact");

    let mut file = File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o444)
        .open(&path)
        .unwrap();
    file.write_all(b"content").unwrap();
    file.set_len(4).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "cont");
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o444);
}

#[test]
fn directories_and_files_are_removed() {
    let Some(m) = Mounted::new(|config| config) else {
        return;
    };
    let dir = m.path("buck-out/a/b");

    fs::create_dir_all(&dir).unwrap();
    assert!(m.real("out/buck/a/b").is_dir());
    fs::write(dir.join("file"), "x").unwrap();

    let error = fs::remove_dir(&dir).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::DirectoryNotEmpty);
    fs::remove_file(dir.join("file")).unwrap();
    assert!(!dir.join("file").exists());

    // More entries than one readdir reply holds, removed while listing
    for i in 0..2000 {
        fs::write(dir.join(format!("a-rather-long-file-name-{i}")), "").unwrap();
    }
    assert_eq!(names(&dir).len(), 2000);
    fs::remove_dir_all(m.path("buck-out/a")).unwrap();
    assert!(!m.real("out/buck/a").exists());

    // buck2 clean removes buck-out itself, and the next build makes it again
    fs::remove_dir_all(m.path("buck-out")).unwrap();
    fs::create_dir(m.path("buck-out")).unwrap();
    fs::write(m.path("buck-out/file"), "x").unwrap();
}

#[test]
fn an_unlinked_file_stays_usable_while_open() {
    let Some(m) = Mounted::new(|config| config) else {
        return;
    };
    let path = m.path("buck-out/file");

    fs::write(&path, "old").unwrap();
    let mut old = File::options().read(true).write(true).open(&path).unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, "the new one").unwrap();

    old.write_all_at(b"OLD!", 0).unwrap();
    assert_eq!(old.metadata().unwrap().len(), 4);
    old.set_permissions(PermissionsExt::from_mode(0o600))
        .unwrap();
    let mut content = String::new();
    old.read_to_string(&mut content).unwrap();
    assert_eq!(content, "OLD!");
    assert_eq!(fs::read_to_string(&path).unwrap(), "the new one");
}

#[test]
fn entries_are_renamed() {
    let Some(m) = Mounted::new(|config| config) else {
        return;
    };
    let at = |path: &str| m.path("buck-out").join(path);

    // A directory, with a file in it that is open and known to the kernel
    fs::create_dir(at("dir")).unwrap();
    fs::write(at("dir/file"), "moved").unwrap();
    let open = File::open(at("dir/file")).unwrap();
    fs::rename(at("dir"), at("renamed")).unwrap();
    assert!(!at("dir").exists());
    assert_eq!(fs::read_to_string(at("renamed/file")).unwrap(), "moved");
    assert_eq!(open.metadata().unwrap().len(), 5);
    fs::write(at("renamed/file"), "still there").unwrap();
    assert_eq!(open.metadata().unwrap().len(), 11);

    // Over an existing file, as atomic writes do
    fs::write(at("target"), "old").unwrap();
    let replaced = File::open(at("target")).unwrap();
    fs::write(at("temporary"), "new content").unwrap();
    fs::rename(at("temporary"), at("target")).unwrap();
    assert_eq!(fs::read_to_string(at("target")).unwrap(), "new content");
    assert_eq!(std::io::read_to_string(replaced).unwrap(), "old");
    assert_eq!(names(&m.path("buck-out")), ["renamed", "target"]);
}

#[test]
fn symlinks_are_created_and_followed() {
    let Some(m) = Mounted::new(|config| config) else {
        return;
    };
    let link = m.path("buck-out/link");

    // Within the mount, from an output into the sources
    symlink("../root/src/main.rs", &link).unwrap();
    assert_eq!(
        fs::read_link(&link).unwrap(),
        Path::new("../root/src/main.rs")
    );
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&link).unwrap(), "fn main() {}\n");

    fs::remove_file(&link).unwrap();
    symlink("nowhere", &link).unwrap();
    assert!(!link.exists());
    assert!(m.path("root/src/main.rs").exists());
}

#[test]
fn mode_size_and_times_are_applied() {
    let Some(m) = Mounted::new(|config| config) else {
        return;
    };
    let path = m.path("buck-out/file");
    let real = m.real("out/buck/file");
    fs::write(&path, "0123456789").unwrap();

    fs::set_permissions(&path, PermissionsExt::from_mode(0o750)).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, 0o750);
    assert_eq!(fs::metadata(&real).unwrap().mode() & 0o7777, 0o750);

    let file = File::options().write(true).open(&path).unwrap();
    file.set_len(4).unwrap();
    assert_eq!(fs::read_to_string(&real).unwrap(), "0123");
    file.set_len(6).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"0123\0\0");

    let accessed = SystemTime::UNIX_EPOCH + Duration::new(1_000_000_000, 5);
    let modified = SystemTime::UNIX_EPOCH - Duration::new(3, 250_000_000);
    file.set_times(
        FileTimes::new()
            .set_accessed(accessed)
            .set_modified(modified),
    )
    .unwrap();
    for path in [&path, &real] {
        let meta = fs::metadata(path).unwrap();
        assert_eq!(meta.modified().unwrap(), modified, "{path:?}");
        assert_eq!(meta.accessed().unwrap(), accessed, "{path:?}");
    }

    // One alone leaves the other as it was
    let later = accessed + Duration::from_secs(60);
    file.set_modified(later).unwrap();
    let meta = fs::metadata(&real).unwrap();
    assert_eq!(meta.modified().unwrap(), later);
    assert_eq!(meta.accessed().unwrap(), accessed);
}

#[test]
fn cells_are_read_only_unless_editable() {
    let Some(m) = Mounted::new(|config| {
        let source = config.repo_root.with_file_name("cell");
        config
            .with_cell(CellConfig::new("godeps", source))
            .with_editing(true)
    }) else {
        return;
    };
    let lib = m.path("external/godeps/vendor/lib.go");

    assert!(
        fs::symlink_metadata(m.path("external/godeps"))
            .unwrap()
            .is_dir()
    );
    assert_eq!(names(lib.parent().unwrap()), ["lib.go"]);
    assert_eq!(fs::read_to_string(&lib).unwrap(), "package lib\n");
    assert_read_only(fs::write(&lib, "changed"));
}

#[test]
fn edits_to_an_editable_cell_go_to_the_overlay() {
    let Some(m) = Mounted::with_editable_cell() else {
        return;
    };
    let lib = m.path("external/godeps/vendor/lib.go");
    let edited = m.real("repo/.turnkey/edits/godeps/vendor/lib.go");
    let reader = File::open(&lib).unwrap();

    let mut file = File::options().append(true).open(&lib).unwrap();
    assert!(!edited.exists(), "copied before anything was written");
    file.write_all(b"// edited, and longer than it was\n")
        .unwrap();

    let expected = "package lib\n// edited, and longer than it was\n";
    assert_eq!(fs::read_to_string(&lib).unwrap(), expected);
    assert_eq!(fs::metadata(&lib).unwrap().len(), expected.len() as u64);
    assert_eq!(std::io::read_to_string(reader).unwrap(), expected);
    assert_eq!(fs::read_to_string(&edited).unwrap(), expected);
    assert_eq!(
        fs::read_to_string(m.real("cell/vendor/lib.go")).unwrap(),
        "package lib\n"
    );

    // Truncating and changing attributes edit the copy too
    fs::write(&lib, "short\n").unwrap();
    fs::set_permissions(&lib, PermissionsExt::from_mode(0o600)).unwrap();
    assert_eq!(fs::read_to_string(&edited).unwrap(), "short\n");
    assert_eq!(fs::metadata(&edited).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(m.real("cell/vendor/lib.go")).unwrap().mode() & 0o777,
        0o444
    );

    // The overlay holds edited files, not new ones
    assert_read_only(fs::write(m.path("external/godeps/new.go"), "new"));
}

#[test]
fn a_reverted_edit_brings_the_original_back() {
    let Some(m) = Mounted::with_editable_cell() else {
        return;
    };
    let vendor = m.path("external/godeps/vendor");
    let lib = vendor.join("lib.go");
    let original_mode = fs::metadata(m.real("cell/vendor")).unwrap().mode();
    fs::write(&lib, "edited").unwrap();

    // The overlay's directories are not edits of the cell's
    let edits = m.real("repo/.turnkey/edits/godeps");
    fs::set_permissions(edits.join("vendor"), PermissionsExt::from_mode(0o700)).unwrap();
    assert_eq!(fs::metadata(&vendor).unwrap().mode(), original_mode);

    // As `tk compose reset` does, from another process
    fs::remove_dir_all(&edits).unwrap();
    std::thread::sleep(Duration::from_millis(1100)); // the attribute TTL
    assert_eq!(fs::read_to_string(&lib).unwrap(), "package lib\n");
    fs::write(&lib, "edited again").unwrap();
    assert_eq!(fs::read_to_string(&lib).unwrap(), "edited again");
}

#[test]
fn a_symlink_in_an_editable_cell_stays_one() {
    let Some(m) = Mounted::with_editable_cell() else {
        return;
    };
    symlink("vendor", m.real("cell/link")).unwrap();
    let link = m.path("external/godeps/link");

    let touched = std::process::Command::new("touch")
        .args(["-h", "-d", "@1000"])
        .arg(&link)
        .status()
        .unwrap();
    assert!(touched.success());
    let meta = fs::symlink_metadata(&link).unwrap();
    assert!(meta.is_symlink());
    assert_eq!(meta.mtime(), 1000);
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("vendor"));
}

#[test]
fn cell_access_waits_for_a_build_to_finish() {
    let Some(m) = Mounted::with_editable_cell() else {
        return;
    };
    let state = m.backend.state_machine();
    state.set_ready().unwrap();
    state.trigger_update(vec!["godeps".into()]).unwrap();
    state.start_build(vec![m.path("external/godeps")]).unwrap();

    // The default policy leaves everything but the cells alone
    assert!(m.path("root/src/main.rs").exists());
    fs::write(m.path("buck-out/file"), "x").unwrap();

    let (done, finished) = mpsc::channel();
    let lib = m.path("external/godeps/vendor/lib.go");
    let reader = std::thread::spawn(move || {
        done.send(fs::read_to_string(lib)).unwrap();
    });
    assert!(
        finished.recv_timeout(Duration::from_millis(500)).is_err(),
        "read a cell that is being rebuilt"
    );
    state.build_complete().unwrap();
    state.transition_complete().unwrap();
    let content = finished.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(content.unwrap(), "package lib\n");
    reader.join().unwrap();
}

#[test]
fn a_failed_mount_is_an_error() {
    let Some(m) = Mounted::new(|config| config) else {
        return;
    };
    // fusermount3 refuses a directory the user can't write to
    let unwritable = m.real("unwritable");
    fs::create_dir(&unwritable).unwrap();
    fs::set_permissions(&unwritable, PermissionsExt::from_mode(0o555)).unwrap();
    let config = CompositionConfig::new(unwritable, m.real("repo"));
    let mut backend = FuseBackend::new(config);
    assert!(backend.mount().is_err());
    assert!(!backend.is_mounted());
}
