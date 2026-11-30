//! A private, verified launch image. The selected path can be replaced at any time.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
};

pub(crate) struct VerifiedExecutable {
    pub path: PathBuf,
    directory: PathBuf,
}

impl Drop for VerifiedExecutable {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

impl VerifiedExecutable {
    pub fn stage(path: &Path, expected: &str, limit: u64, kind: ErrorKind) -> Result<Self, Error> {
        let failure = || {
            err(
                kind.clone(),
                "Cannot stage the approved executable, or its contents changed. Review the executable again.",
            )
        };
        let (source, file, metadata) = open_regular_file(path, true).map_err(|_| failure())?;
        if metadata.len() > limit {
            return Err(failure());
        }
        let executable_name = source.file_name().ok_or_else(failure)?;
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let selected =
                std::ffi::CString::new(source.as_os_str().as_bytes()).map_err(|_| failure())?;
            // A readable file on a non-executable path must not become runnable by staging it.
            if unsafe { libc::access(selected.as_ptr(), libc::X_OK) } != 0
                || std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o111 == 0
            {
                return Err(failure());
            }
        }
        let mut random = [0u8; 24];
        getrandom::fill(&mut random).map_err(|_| failure())?;
        let directory =
            std::env::temp_dir().join(format!("kithscope-exec-{:x}", Sha256::digest(random)));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&directory).map_err(|_| failure())?;
        let mut staged = Self {
            path: directory.join(executable_name),
            directory,
        };
        #[cfg(unix)]
        {
            let parent = source.parent().ok_or_else(failure)?;
            let bin = parent
                .file_name()
                .filter(|name| matches!(name.to_str(), Some("bin" | "dist" | "MacOS")));
            // The macOS AWS CLI installer puts its PyInstaller runtime beside
            // aws, including when the user chooses a custom install directory.
            let bundled_aws = cfg!(target_os = "macos")
                && executable_name == "aws"
                && parent.join("Python").is_file();
            // SDK launchers find libraries relative to their executable. Keep the
            // install layout while only the approved entry point is copied.
            if bin.is_some() || bundled_aws {
                let runtime_dir = if let Some(bin) = bin {
                    let bin_dir = staged.directory.join(bin);
                    fs::create_dir(&bin_dir).map_err(|_| failure())?;
                    staged.path = bin_dir.join(executable_name);
                    bin_dir
                } else {
                    staged.directory.clone()
                };
                for (index, entry) in fs::read_dir(parent).map_err(|_| failure())?.enumerate() {
                    if index >= 4096 {
                        return Err(err(
                            ErrorKind::Capacity,
                            "The executable install directory exceeds the staging limit.",
                        ));
                    }
                    let entry = entry.map_err(|_| failure())?;
                    if entry.file_name() != executable_name {
                        std::os::unix::fs::symlink(
                            entry.path(),
                            runtime_dir.join(entry.file_name()),
                        )
                        .map_err(|_| failure())?;
                    }
                }
            }
            if bin.is_some()
                && let Some(root) = parent.parent()
            {
                for name in [
                    "lib",
                    "lib64",
                    "libexec",
                    "platform",
                    "Resources",
                    "Frameworks",
                ] {
                    std::os::unix::fs::symlink(root.join(name), staged.directory.join(name))
                        .map_err(|_| failure())?;
                }
            }
        }
        let mut dest = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged.path)
            .map_err(|_| failure())?;
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::AsRawFd;
            // Preserve quarantine and signing attributes without inheriting set-ID or ACLs.
            if unsafe {
                libc::fcopyfile(
                    file.as_raw_fd(),
                    dest.as_raw_fd(),
                    std::ptr::null_mut(),
                    libc::COPYFILE_XATTR,
                )
            } != 0
            {
                return Err(failure());
            }
        }
        let mut input = file.take(limit + 1);
        let mut count = 0;
        let mut digest = Sha256::new();
        let mut buf = vec![0; 64 * 1024];
        loop {
            let n = input.read(&mut buf).map_err(|_| failure())?;
            if n == 0 {
                break;
            }
            count += n as u64;
            if count > limit {
                return Err(failure());
            }
            dest.write_all(&buf[..n]).map_err(|_| failure())?;
            digest.update(&buf[..n]);
        }
        if format!("{:x}", digest.finalize()) != expected {
            return Err(failure());
        }
        #[cfg(unix)]
        dest.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o500))
            .map_err(|_| failure())?;
        Ok(staged)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn replacing_the_original_after_verification_cannot_change_the_launched_image() {
        let dir = std::env::temp_dir().join(format!("kithscope-image-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("synthetic-helper");
        let approved = b"#!/bin/sh\nprintf approved";
        fs::write(&path, approved).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let digest = format!("{:x}", Sha256::digest(approved));
        let image =
            VerifiedExecutable::stage(&path, &digest, 1024, ErrorKind::UnsupportedAuth).unwrap();
        let replacement = dir.join("next");
        fs::write(&replacement, b"#!/bin/sh\nprintf replacement").unwrap();
        fs::set_permissions(&replacement, fs::Permissions::from_mode(0o700)).unwrap();
        fs::rename(replacement, &path).unwrap();
        assert_eq!(
            std::process::Command::new(&image.path)
                .output()
                .unwrap()
                .stdout,
            b"approved"
        );
        assert!(
            VerifiedExecutable::stage(&path, &digest, 1024, ErrorKind::UnsupportedAuth).is_err()
        );
        let staged = image.path.clone();
        drop(image);
        assert!(!staged.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
