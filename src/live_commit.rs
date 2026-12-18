// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! Conditional publication of an approved live edit.
use std::path::Path;

/// Check the snapshot while holding the filesystem transaction's writer lock.
/// No nontransactional replacement is safe if the filesystem cannot provide it.
pub(crate) fn commit(
    target: &Path,
    bytes: &[u8],
    limit: usize,
    verify: impl Fn(&str) -> Result<(), String>,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::commit(target, bytes, limit, verify)
    }
    #[cfg(not(windows))]
    {
        let _ = (target, bytes, limit, verify);
        Err(
            "Conditional atomic commits are unavailable on this filesystem. No changes saved."
                .into(),
        )
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        fs::File,
        io::{self, Read, Seek, SeekFrom, Write},
        mem::MaybeUninit,
        os::windows::{
            ffi::OsStrExt,
            io::{AsRawHandle, FromRawHandle},
        },
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            CommitTransaction, CreateFileTransactedW, CreateTransaction,
            GetFileInformationByHandle, GetVolumeInformationByHandleW, RollbackTransaction,
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_READ, OPEN_EXISTING,
        },
        System::SystemServices::FILE_SUPPORTS_TRANSACTIONS,
    };

    struct Transaction {
        handle: HANDLE,
        committed: bool,
    }

    impl Transaction {
        fn new() -> Result<Self, String> {
            // SAFETY: Optional arguments are null and all flags use their defaults.
            let handle = unsafe { CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 0, null()) };
            if handle == INVALID_HANDLE_VALUE {
                return Err(format!(
                    "Cannot start a filesystem transaction: {}. No changes saved.",
                    io::Error::last_os_error()
                ));
            }
            Ok(Self {
                handle,
                committed: false,
            })
        }

        fn commit(mut self) -> Result<(), String> {
            // SAFETY: The handle is live, and all transacted file handles are closed.
            if unsafe { CommitTransaction(self.handle) } == 0 {
                return Err(format!(
                    "Cannot commit the filesystem transaction: {}",
                    io::Error::last_os_error()
                ));
            }
            self.committed = true;
            Ok(())
        }
    }

    impl Drop for Transaction {
        fn drop(&mut self) {
            // SAFETY: This object owns the transaction handle.
            unsafe {
                if !self.committed {
                    RollbackTransaction(self.handle);
                }
                CloseHandle(self.handle);
            }
        }
    }

    fn information(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION, String> {
        let mut info = MaybeUninit::uninit();
        // SAFETY: The file is open and info points to writable storage.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
            return Err(format!(
                "Cannot inspect the file: {}",
                io::Error::last_os_error()
            ));
        }
        // SAFETY: GetFileInformationByHandle initialized the structure on success.
        Ok(unsafe { info.assume_init() })
    }

    fn identity(info: &BY_HANDLE_FILE_INFORMATION) -> (u32, u32, u32) {
        (
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        )
    }

    pub(super) fn commit(
        target: &Path,
        bytes: &[u8],
        limit: usize,
        verify: impl Fn(&str) -> Result<(), String>,
    ) -> Result<(), String> {
        let transaction = Transaction::new()?;
        let wide: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: The path is terminated and the transaction remains live. Sharing
        // only reads prevents other writers and renames while this handle is open.
        let handle = unsafe {
            CreateFileTransactedW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
                transaction.handle,
                null(),
                null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(format!(
                "Cannot open the file transactionally: {}. No changes saved.",
                io::Error::last_os_error()
            ));
        }
        // SAFETY: Ownership of the newly opened handle is transferred to File.
        let mut file = unsafe { File::from_raw_handle(handle) };
        let mut flags = 0;
        // SAFETY: The flags pointer is valid and all other outputs are optional.
        if unsafe {
            GetVolumeInformationByHandleW(
                file.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                &mut flags,
                null_mut(),
                0,
            )
        } == 0
            || flags & FILE_SUPPORTS_TRANSACTIONS == 0
        {
            return Err(
                "This volume does not support conditional atomic commits. No changes saved.".into(),
            );
        }
        let original = information(&file)?;
        if original.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || original.nNumberOfLinks != 1
            || !file.metadata().map_err(|e| e.to_string())?.is_file()
        {
            return Err(
                "Live commits require a regular file with one link. No changes saved.".into(),
            );
        }
        let mut disk = Vec::new();
        (&mut file)
            .take(limit as u64 + 1)
            .read_to_end(&mut disk)
            .map_err(|e| e.to_string())?;
        if disk.len() > limit {
            return Err("File exceeds the editing size limit. No changes saved.".into());
        }
        let disk = std::str::from_utf8(&disk).map_err(|_| "The file is no longer UTF 8 text.")?;
        verify(disk)?;
        // These changes remain invisible outside the transaction until commit.
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        file.write_all(bytes).map_err(|e| e.to_string())?;
        file.set_len(bytes.len() as u64)
            .map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;

        // A parent could have moved before the first write pinned its path.
        // Verify that the current path still names this same file.
        let current =
            File::open(target).map_err(|e| format!("File target changed after review: {e}"))?;
        let current_info = information(&current)?;
        if identity(&original) != identity(&current_info) || current_info.nNumberOfLinks != 1 {
            return Err("File target changed after review. No changes saved.".into());
        }
        drop(current);
        drop(file);
        // The transaction retains its writer lock after the handle closes.
        verify(disk)?;
        transaction.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    struct Workspace(std::path::PathBuf);

    #[cfg(windows)]
    impl Workspace {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("agenthera-commit-{}", crate::history::new_id()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    #[cfg(windows)]
    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(windows)]
    #[test]
    fn external_replacement_cannot_win_between_validation_and_commit() {
        use std::{cell::Cell, fs, thread};

        let workspace = Workspace::new();
        let target = workspace.0.join("source.rs");
        let replacement = workspace.0.join("external.rs");
        fs::write(&target, "original\n").unwrap();
        fs::write(&replacement, "external\n").unwrap();
        let checks = Cell::new(0);
        commit(&target, "雪 🚀\n".as_bytes(), 1024, |disk| {
            assert_eq!(disk, "original\n");
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                // The transaction has already staged its changes. Other readers
                // still see the old file and competing replacements must fail.
                let target = target.clone();
                let replacement = replacement.clone();
                thread::spawn(move || {
                    assert_eq!(fs::read_to_string(&target).unwrap(), "original\n");
                    assert!(fs::write(&target, "other writer\n").is_err());
                    assert!(fs::rename(&replacement, &target).is_err());
                })
                .join()
                .unwrap();
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(checks.get(), 2);
        assert_eq!(fs::read_to_string(target).unwrap(), "雪 🚀\n");
        assert_eq!(fs::read_to_string(replacement).unwrap(), "external\n");
    }

    #[cfg(windows)]
    #[test]
    fn rejection_after_staging_rolls_back() {
        use std::{cell::Cell, fs};

        let workspace = Workspace::new();
        let target = workspace.0.join("source.rs");
        fs::write(&target, "original\n").unwrap();
        let checks = Cell::new(0);
        let result = commit(&target, b"new\n", 1024, |disk| {
            assert_eq!(disk, "original\n");
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                Err("Cancelled.".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(result.unwrap_err(), "Cancelled.");
        assert_eq!(checks.get(), 2);
        assert_eq!(fs::read_to_string(target).unwrap(), "original\n");
    }

    #[cfg(windows)]
    #[test]
    fn stale_snapshot_and_multiple_links_are_rejected() {
        use std::fs;

        let workspace = Workspace::new();
        let target = workspace.0.join("source.rs");
        fs::write(&target, "external\n").unwrap();
        let result = commit(&target, b"new\n", 1024, |disk| {
            if disk == "original\n" {
                Ok(())
            } else {
                Err("Revision conflict.".into())
            }
        });
        assert_eq!(result.unwrap_err(), "Revision conflict.");
        assert_eq!(fs::read_to_string(&target).unwrap(), "external\n");

        let link = workspace.0.join("linked.rs");
        fs::hard_link(&target, &link).unwrap();
        assert!(commit(&target, b"new\n", 1024, |_| Ok(())).is_err());
        assert_eq!(fs::read_to_string(target).unwrap(), "external\n");
        assert_eq!(fs::read_to_string(link).unwrap(), "external\n");
    }

    #[cfg(not(windows))]
    #[test]
    fn unsupported_platform_refuses_without_touching_target() {
        let path =
            std::env::temp_dir().join(format!("agenthera-commit-{}", crate::history::new_id()));
        std::fs::write(&path, "original").unwrap();
        let result = commit(&path, b"new", 1024, |_| Ok(()));
        let disk = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(result.is_err());
        assert_eq!(disk, "original");
    }
}
