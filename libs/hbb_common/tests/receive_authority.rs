//! Root receives where another account can interfere, and both receive onto FAT volumes. Runs as root in
//! the verifier VM only.

#[cfg(target_os = "linux")]
mod linux {
    use hbb_common::{
        anyhow::{anyhow, ensure},
        fs::{rename_file, JobType, Pieces, TransferJob},
        libc,
        message_proto::{file_transfer_send_confirm_request, FileEntry, FileTransferBlock, FileTransferDigest},
        path_style::PathStyle,
        ResultType,
    };
    use std::{
        fs, io,
        os::unix::{fs::{chown, symlink, MetadataExt, PermissionsExt}, process::CommandExt},
        path::{Path, PathBuf},
        process::Command,
    };

    const OTHER: u32 = 4001;
    const CONTENT: &[u8] = b"abcdef";

    /// Runs a shell command as the other account.
    fn other(directory: &Path, command: &str) -> ResultType<()> {
        let mut shell = Command::new("/bin/sh");
        shell.args(["-ec", command]).current_dir(directory);
        unsafe {
            shell.pre_exec(|| {
                if libc::setgroups(0, std::ptr::null()) != 0 || libc::setresgid(OTHER, OTHER, OTHER) != 0
                    || libc::setresuid(OTHER, OTHER, OTHER) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let output = shell.output()?;
        ensure!(output.status.success(), "{command}: {}", String::from_utf8_lossy(&output.stderr));
        Ok(())
    }

    fn directory(path: &Path, owner: u32, mode: u32) -> ResultType<PathBuf> {
        fs::create_dir(path)?;
        chown(path, Some(owner), Some(owner))?;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        Ok(path.to_owned())
    }

    fn names(directory: &Path) -> ResultType<Vec<String>> {
        let mut names = Vec::new();
        for entry in fs::read_dir(directory)? { names.push(entry?.file_name().to_string_lossy().into_owned()); }
        names.sort();
        Ok(names)
    }

    fn part(directory: &Path) -> ResultType<String> {
        names(directory)?.into_iter().find(|name| name.ends_with(".rustdesk.part"))
            .ok_or_else(|| anyhow!("no part in {}", directory.display()))
    }

    struct Receive(TransferJob);

    impl Receive {
        /// Up to the moment at which the sender is told to start.
        async fn start(directory: &Path, name: &str, size: u64, offset: u64) -> ResultType<Self> {
            let mut job = TransferJob::new_write(1, JobType::Generic, String::new(), directory.to_owned(), 0,
                false, false, true).with_files(vec![FileEntry {
                    name: name.to_owned(), size, modified_time: 1_700_000_000, ..Default::default() }])?;
            let digest = FileTransferDigest { id: 1, file_num: 0, file_size: size,
                last_modified: 1_700_000_000, ..Default::default() };
            job.inspect_receive_digest(&digest, offset > 0).await?;
            let answer = job.confirm_with_offset(0, offset).await?;
            // What cannot be continued starts over, beside the file that was there.
            ensure!(offset == 0 || matches!(answer.union,
                Some(file_transfer_send_confirm_request::Union::Resume(ref resume)) if resume.offset as u64 == offset),
                "the file starts over");
            Ok(Self(job))
        }

        async fn write(&mut self, data: &[u8]) -> ResultType<()> {
            self.0.write(FileTransferBlock { id: 1, file_num: 0, data: data.to_vec().into(),
                ..Default::default() }).await
        }

        async fn finish(mut self) -> ResultType<()> {
            let result = self.0.finalize_write(1).await;
            self.0.retire_current_file_state()?;
            result
        }
    }

    async fn receive(directory: &Path, name: &str) -> ResultType<()> {
        let mut receive = Receive::start(directory, name, CONTENT.len() as u64, 0).await?;
        receive.write(CONTENT).await?;
        receive.finish().await?;
        ensure!(fs::read(directory.join(name))? == CONTENT);
        Ok(())
    }

    /// What no other account may be able to change or read through root.
    struct Secret { path: PathBuf, before: (u64, u32, u32, u64, i64) }

    impl Secret {
        fn new(root: &Path) -> ResultType<Self> {
            let path = directory(&root.join("secret"), 0, 0o755)?.join("system");
            fs::write(&path, b"abc")?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            let before = Self::state(&path)?;
            Ok(Self { path, before })
        }

        fn state(path: &Path) -> ResultType<(u64, u32, u32, u64, i64)> {
            let m = fs::symlink_metadata(path)?;
            Ok((m.ino(), m.uid(), m.mode(), m.nlink(), m.mtime()))
        }

        fn check(&self, case: &str) -> ResultType<()> {
            let folder = self.path.parent().ok_or_else(|| anyhow!("no parent"))?;
            ensure!(Self::state(&self.path)? == self.before && fs::read(&self.path)? == b"abc"
                && names(folder)? == ["system"], "{case} reached a file of root");
            println!("RECEIVE_AUTHORITY_CASE=pass case={case}");
            Ok(())
        }
    }

    async fn interference(root: &Path) -> ResultType<()> {
        let secret = Secret::new(root)?;
        let (system, folder) = (secret.path.display().to_string(), root.join("secret").display().to_string());
        // Whose directory it is and who else may write there makes no difference.
        for (index, (owner, mode)) in [(OTHER, 0o755), (0, 0o777), (0, 0o1777), (0, 0o2775)].iter().copied().enumerate() {
            let shared = directory(&root.join(format!("shared{index}")), owner, mode)?;
            if mode == 0o2775 { chown(&shared, Some(0), Some(OTHER))?; }
            receive(&shared, "file").await?;
            receive(&shared, "file").await?;
            ensure!(names(&shared)? == ["file"] && fs::metadata(shared.join("file"))?.uid() == 0);
            secret.check(&format!("ordinary-{mode:o}"))?;
            if mode == 0o1777 { continue; }

            // The part is exchanged while it arrives: root notices, and has written only its own file.
            for (kind, command) in [("link", format!("ln -s {system}")), ("file", "echo planted >".to_owned())] {
                let mut receive = Receive::start(&shared, "file", 6, 0).await?;
                receive.write(b"abc").await?;
                let part = part(&shared)?;
                other(&shared, &format!("mv {part} moved; {command} {part}"))?;
                receive.write(b"def").await?;
                let error = receive.finish().await.err().ok_or_else(|| anyhow!("an exchanged {kind} was accepted"))?;
                ensure!(error.to_string().contains("exchanged"), "{error}");
                ensure!(fs::read(shared.join("moved"))? == CONTENT);
                other(&shared, "rm -f moved file")?;
                secret.check(&format!("exchanged-{kind}-{mode:o}"))?;
            }
            // A part is planted for root to continue it.
            receive(&shared, "file").await?;
            fs::remove_file(shared.join("file"))?;
            let mut first = Receive::start(&shared, "file", 6, 0).await?;
            first.write(b"abc").await?;
            let part = part(&shared)?;
            drop(first);
            for command in [format!("ln -s {system} {part}"), format!("printf abc > {part}")] {
                other(&shared, &format!("rm -f {part}; {command}"))?;
                ensure!(Receive::start(&shared, "file", 6, 3).await.is_err(), "a planted part was continued");
                let planted = fs::symlink_metadata(shared.join(&part))?.ino();
                receive(&shared, "file").await?;
                ensure!(fs::symlink_metadata(shared.join(&part))?.ino() == planted);
                fs::remove_file(shared.join("file"))?;
            }
            // The kernel usually forbids this link, so root makes it.
            fs::remove_file(shared.join(&part))?;
            fs::hard_link(&secret.path, shared.join(&part))?;
            ensure!(Receive::start(&shared, "file", 6, 3).await.is_err(), "a hard link was continued");
            receive(&shared, "file").await?;
            fs::remove_file(shared.join(&part))?;
            secret.check(&format!("planted-{mode:o}"))?;
        }

        // The directory itself is exchanged after root has opened it.
        let home = directory(&root.join("home"), OTHER, 0o755)?;
        other(&home, "mkdir inside")?;
        let mut receive_there = Receive::start(&home.join("inside"), "system", 6, 0).await?;
        other(&home, &format!("mv inside kept; ln -s {folder} inside"))?;
        receive_there.write(CONTENT).await?;
        receive_there.finish().await?;
        ensure!(fs::read(home.join("kept/system"))? == CONTENT);
        secret.check("exchanged-directory")?;

        // Links in the path that the user chose.
        ensure!(receive(&home.join("inside"), "system").await.is_err(), "a link of another account led to root");
        other(&home, "rm inside; ln -s kept inside")?;
        receive(&home.join("inside"), "own").await?;
        ensure!(home.join("kept/own").is_file());
        // His own directory, but in a place that he cannot reach.
        let closed = directory(&root.join("closed"), 0, 0o700)?;
        directory(&closed.join("backup"), OTHER, 0o755)?;
        other(&home, &format!("ln -s {} backup", closed.join("backup").display()))?;
        ensure!(receive(&home.join("backup"), "file").await.is_err(), "a link led to an unreachable directory");
        ensure!(names(&closed.join("backup"))?.is_empty());
        // Root's own link, and one that comes from the sender's side.
        symlink("kept", home.join("roots"))?;
        receive(&home.join("roots"), "through").await?;
        ensure!(receive(&home, "roots/below").await.is_err() && !home.join("kept/below").exists());
        secret.check("links")
    }

    /// A FAT16 volume of 4 MiB, as `mkfs.vfat` makes it.
    fn fat_volume(image: &Path) -> ResultType<()> {
        const SECTORS: usize = 8192;
        const TABLE: usize = 32;
        let mut volume = vec![0u8; SECTORS * 512];
        volume[..3].copy_from_slice(&[0xeb, 0x3c, 0x90]);
        volume[3..11].copy_from_slice(b"MSDOS5.0");
        // 512 bytes per sector, 1 sector per cluster, 1 reserved, 2 tables, 512 entries in the root.
        volume[11..24].copy_from_slice(&[0, 2, 1, 1, 0, 2, 0, 2, (SECTORS & 255) as u8, (SECTORS >> 8) as u8,
            0xf8, TABLE as u8, 0]);
        volume[24..28].copy_from_slice(&[32, 0, 64, 0]);
        volume[36] = 0x80;
        volume[38] = 0x29;
        volume[43..54].copy_from_slice(b"NO NAME    ");
        volume[54..62].copy_from_slice(b"FAT16   ");
        volume[510..512].copy_from_slice(&[0x55, 0xaa]);
        for table in [1, 1 + TABLE] {
            volume[table * 512..table * 512 + 4].copy_from_slice(&[0xf8, 0xff, 0xff, 0xff]);
        }
        fs::write(image, &volume)?;
        Ok(())
    }

    /// A folder with names that Linux stores and FAT refuses, or cannot tell from each other.
    async fn refused_names(volume: &Path) -> ResultType<()> {
        let source = std::env::temp_dir().join(format!("receive-names-{}", std::process::id()));
        let files = [("12:30.log", "12_30 (2).log"), ("12_30.log", "12_30.log"), ("README", "README"), ("readme", "readme (2)"),
            ("back\\slash", "back_slash"), ("what?/a|b", "what_/a_b")];
        for folder in ["what?", "empty*"] { fs::create_dir_all(source.join(folder))?; }
        for (name, _) in files { fs::write(source.join(name), name)?; }
        let pieces = Pieces { styles: (PathStyle::Unix, PathStyle::Unix), start_at: String::new() };
        let mut sender = TransferJob::new_read_in_pieces(1, JobType::Generic, String::new(), source.clone(), 0, true, false,
            true, pieces)?;
        let mut receiver = TransferJob::new_write(1, JobType::Generic, String::new(), volume.join("Logs 12:30"), 0, true,
            false, true);
        let list = sender.list_for_receiver();
        receiver.take_list(list.entries, list.piece.into_option()).await?;
        ensure!(receiver.take_names_changed_here().is_some(), "nothing was renamed");
        loop {
            let file_num = sender.file_num();
            if let Some((last_modified, file_size)) = sender.init_data_stream_for_cm().await? {
                let digest = FileTransferDigest { id: 1, file_num, file_size, last_modified, ..Default::default() };
                receiver.inspect_receive_digest(&digest, false).await?;
                sender.confirm(&receiver.confirm_with_offset(file_num, 0).await?).await?;
            } else if let Some(block) = sender.read().await? {
                receiver.write(block).await?;
            } else {
                receiver.finalize_write(file_num).await?;
                break;
            }
        }
        let copy = volume.join("Logs 12_30");
        for (name, stored) in files { ensure!(fs::read(copy.join(stored))? == name.as_bytes(), "{name}"); }
        ensure!(copy.join("empty_").is_dir() && names(&copy)?.len() == 7, "{:?}", names(&copy)?);
        fs::remove_dir_all(&copy)?;
        fs::remove_dir_all(&source)?;
        Ok(())
    }

    async fn on_volume(volume: &Path) -> ResultType<()> {
        refused_names(volume).await?;
        // What an earlier version left when this drive refused its layout.
        fs::create_dir(volume.join(format!(".rustdesk-receive-{}", "a".repeat(32))))?;
        receive(volume, "file").await?;
        ensure!(names(volume)? == ["file"]);
        // As the owner copied it: an empty file, umlauts and a long name in a folder.
        for name in ["Ümläute & spaces (1).txt".to_owned(), "n".repeat(240)] {
            receive(&volume.join("Holiday 2026 – Österreich"), &name).await?;
        }
        Receive::start(volume, "empty", 0, 0).await?.finish().await?;
        ensure!(fs::metadata(volume.join("empty"))?.len() == 0);
        fs::remove_file(volume.join("empty"))?;
        fs::remove_dir_all(volume.join("Holiday 2026 – Österreich"))?;
        receive(volume, "file").await?;
        // A lost connection, and the same file again.
        let mut interrupted = Receive::start(volume, "file", 6, 0).await?;
        interrupted.write(b"abc").await?;
        drop(interrupted);
        let mut continued = Receive::start(volume, "file", 6, 3).await?;
        continued.write(b"def").await?;
        continued.finish().await?;
        ensure!(names(volume)? == ["file"] && fs::read(volume.join("file"))? == CONTENT);
        // The file manager can change the case of a name here.
        rename_file(&volume.join("file").to_string_lossy(), "FILE")?;
        ensure!(names(volume)? == ["FILE"]);
        rename_file(&volume.join("FILE").to_string_lossy(), "file")?;
        // What cannot be saved here is refused before the first byte.
        for (name, size, reason) in [("a:b", 6, "the file name is not allowed on this drive"),
            ("large", 5 << 30, "the file is too large for this drive")] {
            let error = Receive::start(volume, name, size, 0).await.err()
                .ok_or_else(|| anyhow!("{name} was accepted"))?;
            ensure!(error.to_string().contains(reason), "{error}");
        }
        // A full volume keeps the previous file.
        let size = 8u64 << 20;
        let mut large = Receive::start(volume, "file", size, 0).await?;
        let error = loop {
            if let Err(error) = large.write(&[7; 1 << 16]).await { break error; }
        };
        ensure!(error.downcast_ref::<io::Error>().and_then(io::Error::raw_os_error) == Some(libc::ENOSPC), "{error}");
        large.0.retire_current_file_state()?;
        ensure!(names(volume)? == ["file"] && fs::read(volume.join("file"))? == CONTENT);
        fs::remove_file(volume.join("file"))?;
        Ok(())
    }

    async fn volumes(root: &Path) -> ResultType<()> {
        let (image, volume) = (root.join("volume.img"), root.join("volume"));
        fs::create_dir(&volume)?;
        // The stick of the desktop user, and one that everybody can write.
        for (owner, mask) in [(OTHER, "0022"), (0, "0000")] {
            fat_volume(&image)?;
            let run = |command: &mut Command| -> ResultType<()> {
                let output = command.output()?;
                ensure!(output.status.success(), "{command:?}: {}", String::from_utf8_lossy(&output.stderr));
                Ok(())
            };
            run(Command::new("mount").args(["-t", "vfat", "-o"])
                .arg(format!("loop,nodev,nosuid,uid={owner},gid={owner},umask={mask}")).arg(&image).arg(&volume))?;
            let received = async {
                on_volume(&volume).await?;
                let mut own = Command::new(std::env::current_exe()?);
                own.arg("volume").arg(&volume).uid(OTHER).gid(OTHER);
                run(&mut own)
            }.await;
            run(Command::new("umount").arg(&volume))?;
            received?;
            println!("RECEIVE_AUTHORITY_CASE=pass case=vfat-owner-{owner}-umask-{mask}");
        }
        fs::remove_dir(&volume)?;
        fs::remove_file(&image)?;
        Ok(())
    }

    pub async fn entry() -> ResultType<()> {
        ensure!(fs::read_to_string("/proc/cmdline")?.split_whitespace()
            .any(|s| s == "rustdesk.verifier_vm=1"), "owned verifier VM required");
        let args: Vec<_> = std::env::args().collect();
        match (args.get(1).map(String::as_str), args.get(2)) {
            (Some("volume"), Some(volume)) => on_volume(Path::new(volume)).await,
            (Some("run"), Some(root)) => {
                ensure!(unsafe { libc::geteuid() } == 0, "this test needs root");
                let root = Path::new(root).join("fixtures");
                directory(&root, 0, 0o755)?;
                let result = async { interference(&root).await?; volumes(&root).await }.await;
                fs::remove_dir_all(&root)?;
                result?;
                println!("RECEIVE_NATIVE_AUTHORITY=pass receiver_uid=0 other_uid={OTHER} fixture=retired");
                Ok(())
            }
            _ => Err(anyhow!("usage: receive_authority run DIRECTORY")),
        }
    }
}

#[cfg(target_os = "linux")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> hbb_common::ResultType<()> {
    linux::entry().await
}

#[cfg(not(target_os = "linux"))]
fn main() -> Result<(), &'static str> {
    Err("this native authority target requires the owned Linux verifier VM")
}
