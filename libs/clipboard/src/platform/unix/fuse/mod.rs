mod cs;
mod fusermount_fd;
mod fusermount_process;

use super::filetype::FileDescription;
use crate::{ClipboardFile, CliprdrError};
use cs::{FuseFileContentResponse, FuseFileContentResponseRouter, FuseServer};
use fuser::MountOption;
use fusermount_fd::duplicate_owned_fd;
use hbb_common::{
    config::APP_NAME,
    log,
    platform::linux::{
        configure_command_close_nonstdio_on_exec, configure_command_descriptor_allowlist_on_exec,
    },
};
use parking_lot::Mutex;
use std::{
    ffi::{CString, OsStr},
    fs, io,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
        io::{AsRawFd, OwnedFd, RawFd},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::Duration,
};

lazy_static::lazy_static! {
    // Where the files of the peer are, or will be if nothing is in the way.
    static ref FUSE_MOUNT_POINT_CLIENT: Mutex<Arc<String>> =
        Mutex::new(Arc::new(usual_mount_point("cliprdr-client")));
    static ref FUSE_MOUNT_POINT_SERVER: Mutex<Arc<String>> =
        Mutex::new(Arc::new(usual_mount_point("cliprdr-server")));

    static ref FUSE_CONTEXT_CLIENT: Arc<Mutex<Option<FuseContext>>> = Arc::new(Mutex::new(None));
    static ref FUSE_CONTEXT_SERVER: Arc<Mutex<Option<FuseContext>>> = Arc::new(Mutex::new(None));
}

/// In the runtime directory of the account, where no other account can create anything. An account
/// without a login session has none and uses a directory of its own in `/tmp`. Programs of the desktop
/// open both, and the AppArmor profile of `fusermount3` allows both.
fn usual_mount_point(name: &str) -> String {
    let app = APP_NAME.read().unwrap();
    let uid = unsafe { libc::geteuid() };
    let runtime = format!("/run/user/{uid}");
    let is_ours =
        fs::symlink_metadata(&runtime).is_ok_and(|found| found.is_dir() && found.uid() == uid);
    if is_ours {
        format!("{runtime}/{app}-clipboard/{name}")
    } else {
        format!("/tmp/{app}-clipboard-{uid}/{name}")
    }
}

/// Where nobody can have been first.
fn unusual_mount_point(usual: &str) -> Option<PathBuf> {
    let usual = Path::new(usual);
    let app = usual.parent()?.file_name()?.to_str()?;
    Some(Path::new("/tmp").join(format!("{app}-{:016x}", rand::random::<u64>())).join(usual.file_name()?))
}

/// Prepares the mount point, elsewhere if another account has taken the usual directory in `/tmp`.
fn choose_mount_point(place: &Mutex<Arc<String>>) -> Result<PathBuf, CliprdrError> {
    let mut place = place.lock();
    let usual = PathBuf::from(place.as_str());
    let Err(error) = prepare_fuse_mount_point(&usual) else {
        return Ok(usual);
    };
    log::warn!("cannot use {}: {error}", usual.display());
    let other = unusual_mount_point(&place).ok_or(CliprdrError::CliprdrInit)?;
    prepare_fuse_mount_point(&other)?;
    *place = Arc::new(other.to_string_lossy().into_owned());
    Ok(other)
}

static FUSE_TIMEOUT: Duration = Duration::from_secs(3);
const FUSE_COMMFD_ENV: &str = "_FUSE_COMMFD";
const FUSERMOUNT_HELPERS: &[&str] = &[
    "/usr/bin/fusermount3",
    "/bin/fusermount3",
    "/usr/bin/fusermount",
    "/bin/fusermount",
];

enum FusermountOperation {
    Mount { communication_fd: RawFd },
    Unmount,
}

fn configure_fusermount_process_context(
    command: &mut Command,
    operation: FusermountOperation,
) {
    command.env_clear().current_dir("/").stdin(Stdio::null());
    match operation {
        FusermountOperation::Mount { communication_fd } => {
            command.env(FUSE_COMMFD_ENV, communication_fd.to_string());
        }
        FusermountOperation::Unmount => {}
    }
}

pub fn get_exclude_paths(is_client: bool) -> Arc<String> {
    if is_client {
        FUSE_MOUNT_POINT_CLIENT.lock().clone()
    } else {
        FUSE_MOUNT_POINT_SERVER.lock().clone()
    }
}

pub fn is_fuse_context_inited(is_client: bool) -> bool {
    if is_client {
        FUSE_CONTEXT_CLIENT.lock().is_some()
    } else {
        FUSE_CONTEXT_SERVER.lock().is_some()
    }
}

pub fn init_fuse_context(is_client: bool) -> Result<(), CliprdrError> {
    let mut fuse_context_lock = if is_client {
        FUSE_CONTEXT_CLIENT.lock()
    } else {
        FUSE_CONTEXT_SERVER.lock()
    };
    if fuse_context_lock.is_some() {
        return Ok(());
    }
    let mount_point = choose_mount_point(if is_client {
        &FUSE_MOUNT_POINT_CLIENT
    } else {
        &FUSE_MOUNT_POINT_SERVER
    })?;
    let (server, response_router) = FuseServer::new(FUSE_TIMEOUT);
    let server = Arc::new(Mutex::new(server));

    let mnt_opts = [
        MountOption::FSName("rustdesk-cliprdr-fs".to_string()),
        MountOption::NoAtime,
        MountOption::RO,
    ];
    let mount = Some(mount_clipboard_fuse(server.clone(), &mount_point, &mnt_opts)?);

    let ctx = FuseContext {
        server,
        response_router,
        mount_point,
        mount,
        conn_id: 0,
    };
    *fuse_context_lock = Some(ctx);
    Ok(())
}

pub fn uninit_fuse_context(is_client: bool) {
    uninit_fuse_context_(is_client)
}

pub fn format_data_response_to_urls(
    is_client: bool,
    format_data: Vec<u8>,
    conn_id: i32,
) -> Result<Vec<String>, CliprdrError> {
    let mut ctx = if is_client {
        FUSE_CONTEXT_CLIENT.lock()
    } else {
        FUSE_CONTEXT_SERVER.lock()
    };
    ctx.as_mut()
        .ok_or(CliprdrError::CliprdrInit)?
        .format_data_response_to_urls(format_data, conn_id)
}

pub fn handle_file_content_response(
    is_client: bool,
    conn_id: i32,
    clip: ClipboardFile,
) -> Result<(), CliprdrError> {
    // we don't know its corresponding request, no resend can be performed
    let ctx = if is_client {
        FUSE_CONTEXT_CLIENT.lock()
    } else {
        FUSE_CONTEXT_SERVER.lock()
    };
    ctx.as_ref()
        .ok_or(CliprdrError::CliprdrInit)?
        .response_router
        .dispatch(FuseFileContentResponse { conn_id, clip })?;
    Ok(())
}

pub fn empty_local_files(is_client: bool, conn_id: i32) -> bool {
    let ctx = if is_client {
        FUSE_CONTEXT_CLIENT.lock()
    } else {
        FUSE_CONTEXT_SERVER.lock()
    };
    ctx.as_ref()
        .map(|c| c.empty_local_files(conn_id))
        .unwrap_or(false)
}

struct FuseContext {
    server: Arc<Mutex<FuseServer>>,
    response_router: FuseFileContentResponseRouter,
    mount_point: PathBuf,
    mount: Option<ClipboardFuseMountGuard>,
    // Indicates the connection ID of that set the clipboard content
    conn_id: i32,
}

struct FdGuard(RawFd);

impl Drop for FdGuard {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.0);
        }
    }
}

struct ClipboardFuseMountGuard {
    mount_point: PathBuf,
    fuse_fd: OwnedFd,
    unmounted: bool,
}

impl ClipboardFuseMountGuard {
    fn new(mount_point: PathBuf, fuse_fd: OwnedFd) -> Self {
        Self {
            mount_point,
            fuse_fd,
            unmounted: false,
        }
    }

    fn unmount(&mut self) {
        if self.unmounted {
            return;
        }
        self.unmounted = true;
        if !fuse_device_still_mounted(&self.fuse_fd) {
            return;
        }
        unmount_clipboard_fuse_mount(&self.mount_point);
    }
}

impl Drop for ClipboardFuseMountGuard {
    fn drop(&mut self) {
        self.unmount();
    }
}

fn fuse_common_error(description: impl Into<String>) -> CliprdrError {
    CliprdrError::CommonError {
        description: description.into(),
    }
}

fn mount_clipboard_fuse(
    server: Arc<Mutex<FuseServer>>,
    mount_point: &Path,
    options: &[MountOption],
) -> Result<ClipboardFuseMountGuard, CliprdrError> {
    log::info!("mounting clipboard FUSE to {}", mount_point.display());
    let (fuse_fd, mount) = mount_with_fixed_fusermount(mount_point, options)?;
    let session = fuser::Session::from_fd(
        FuseServer::client(server),
        fuse_fd,
        fuser::SessionACL::Owner,
    );
    // Nobody waits for the end of this thread. After the unmount, the kernel keeps the session until the last program has
    // closed its file, which can take any time. The program gets an error for what it reads meanwhile.
    thread::Builder::new()
        .name("rustdesk-cliprdr-fuse".to_string())
        .spawn(move || {
            let mut session = session;
            if let Err(err) = session.run() {
                log::debug!("clipboard FUSE session stopped with error: {err}");
            }
        })
        .map_err(|e| {
            log::error!("failed to spawn clipboard FUSE session thread: {e}");
            CliprdrError::CliprdrInit
        })?;
    Ok(mount)
}

fn mount_with_fixed_fusermount(
    mount_point: &Path,
    options: &[MountOption],
) -> Result<(OwnedFd, ClipboardFuseMountGuard), CliprdrError> {
    let helper = trusted_fusermount_helper()?;
    let mount_options = clipboard_fuse_mount_options_arg(options)?;
    let (child_socket, receive_socket) = UnixStream::pair().map_err(|e| {
        fuse_common_error(format!("failed to create fusermount fd socket pair: {e}"))
    })?;
    let mut command = Command::new(&helper);
    configure_fusermount_process_context(
        &mut command,
        FusermountOperation::Mount {
            communication_fd: child_socket.as_raw_fd(),
        },
    );
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .arg("-o")
        .arg(mount_options)
        .arg("--")
        .arg(mount_point);
    configure_command_descriptor_allowlist_on_exec(&mut command, &[child_socket.as_raw_fd()])
        .map_err(|e| {
            fuse_common_error(format!(
                "failed to constrain trusted fusermount helper descriptors: {e}"
            ))
        })?;
    let retained_path = mount_point.to_path_buf();
    let (output, mount_guard) = fusermount_process::mount(
        &mut command,
        child_socket,
        receive_socket,
        move |fd| ClipboardFuseMountGuard::new(retained_path, fd),
    )
    .map_err(|e| {
        fuse_common_error(format!(
            "trusted fusermount mount transaction {} failed: {e}",
            helper.display()
        ))
    })?;
    log_fusermount_output("mount", &output);
    if !output.status.success() {
        drop(mount_guard);
        return Err(fuse_common_error(format!(
            "trusted fusermount helper {} failed: {}",
            helper.display(),
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    let fuse_fd = duplicate_owned_fd(mount_guard.fuse_fd.as_raw_fd()).map_err(|err| {
        fuse_common_error(format!("failed to duplicate completed FUSE fd: {err}"))
    })?;
    Ok((fuse_fd, mount_guard))
}

fn fuse_device_still_mounted(fuse_fd: &OwnedFd) -> bool {
    let mut poll_result = libc::pollfd {
        fd: fuse_fd.as_raw_fd(),
        events: 0,
        revents: 0,
    };
    loop {
        let res = unsafe { libc::poll(&mut poll_result, 1, 0) };
        match res {
            0 => return true,
            1 => return (poll_result.revents & libc::POLLERR) != 0,
            -1 => {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                log::warn!("failed to poll clipboard FUSE fd before unmount: {err}");
                return true;
            }
            _ => return true,
        }
    }
}

fn clipboard_fuse_mount_options_arg(options: &[MountOption]) -> Result<String, CliprdrError> {
    let mut rendered = Vec::with_capacity(options.len());
    for option in options {
        rendered.push(clipboard_fuse_mount_option_arg(option)?);
    }
    Ok(rendered.join(","))
}

fn clipboard_fuse_mount_option_arg(option: &MountOption) -> Result<String, CliprdrError> {
    match option {
        MountOption::FSName(name) if safe_fuse_option_value(name) => Ok(format!("fsname={name}")),
        MountOption::NoAtime => Ok("noatime".to_string()),
        MountOption::RO => Ok("ro".to_string()),
        _ => Err(fuse_common_error(format!(
            "unsupported clipboard FUSE mount option: {option:?}"
        ))),
    }
}

fn safe_fuse_option_value(value: &str) -> bool {
    !value.is_empty() && !value.as_bytes().iter().any(|b| *b == b',' || *b == 0)
}

fn trusted_fusermount_helper() -> Result<PathBuf, CliprdrError> {
    for candidate in FUSERMOUNT_HELPERS {
        let path = Path::new(candidate);
        if let Some(helper) = trusted_fusermount_path(path) {
            return Ok(helper);
        }
    }
    Err(fuse_common_error(
        "no trusted fixed-path fusermount helper is available",
    ))
}

fn trusted_fusermount_path(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute()
        || !path
            .parent()
            .map(trusted_root_owned_not_writable_dir)
            .unwrap_or(false)
    {
        return None;
    }
    let canonical = fs::canonicalize(path).ok()?;
    if !canonical.is_absolute()
        || !canonical
            .parent()
            .map(trusted_root_owned_not_writable_dir)
            .unwrap_or(false)
    {
        return None;
    }
    fs::metadata(&canonical).ok().and_then(|metadata| {
        trusted_fusermount_metadata(
            metadata.is_file(),
            metadata.uid(),
            metadata.permissions().mode(),
        )
        .then_some(canonical)
    })
}

fn trusted_root_owned_not_writable_dir(path: &Path) -> bool {
    fs::metadata(path)
        .map(|metadata| {
            trusted_fusermount_parent_metadata(
                metadata.is_dir(),
                metadata.uid(),
                metadata.permissions().mode(),
            )
        })
        .unwrap_or(false)
}

fn trusted_fusermount_metadata(is_file: bool, uid: u32, mode: u32) -> bool {
    is_file && uid == 0 && mode & 0o022 == 0 && mode & 0o111 != 0
}

fn trusted_fusermount_parent_metadata(is_dir: bool, uid: u32, mode: u32) -> bool {
    is_dir && uid == 0 && mode & 0o022 == 0
}

fn log_fusermount_output(action: &str, output: &std::process::Output) {
    if !output.stdout.is_empty() {
        log::debug!(
            "fusermount {action} stdout: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
    if !output.stderr.is_empty() {
        log::debug!(
            "fusermount {action} stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn fuse_component_cstring(component: &OsStr, label: &str) -> Result<CString, CliprdrError> {
    let bytes = component.as_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') {
        return Err(fuse_common_error(format!(
            "unsafe FUSE mount {label} component: {:?}",
            component
        )));
    }
    CString::new(bytes).map_err(|e| {
        fuse_common_error(format!(
            "unsafe FUSE mount {label} component contains NUL: {e}"
        ))
    })
}

fn open_base_dir_no_follow(base: &Path) -> Result<FdGuard, CliprdrError> {
    let base_c = fuse_mount_path_cstring(base)?;
    let fd = unsafe {
        libc::open(
            base_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return Err(fuse_common_error(format!(
            "failed to open {} for FUSE mount setup: {}",
            base.display(),
            std::io::Error::last_os_error()
        )));
    }
    Ok(FdGuard(fd))
}

fn ensure_trusted_child_dir(
    parent_fd: RawFd,
    name: &CString,
    display: &Path,
) -> Result<FdGuard, CliprdrError> {
    let rc = unsafe { libc::mkdirat(parent_fd, name.as_ptr(), 0o755 as libc::mode_t) };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EEXIST) {
            return Err(fuse_common_error(format!(
                "failed to create FUSE mount directory {}: {err}",
                display.display()
            )));
        }
    }

    let fd = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return Err(fuse_common_error(format!(
            "failed to open FUSE mount directory no-follow {}: {}",
            display.display(),
            std::io::Error::last_os_error()
        )));
    }
    let guard = FdGuard(fd);
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(guard.0, &mut stat) } != 0 {
        return Err(fuse_common_error(format!(
            "failed to stat FUSE mount directory {}: {}",
            display.display(),
            std::io::Error::last_os_error()
        )));
    }
    if (stat.st_mode & libc::S_IFMT) != libc::S_IFDIR {
        return Err(fuse_common_error(format!(
            "FUSE mount path is not a directory: {}",
            display.display()
        )));
    }
    let current_euid = unsafe { libc::geteuid() };
    if stat.st_uid != current_euid {
        return Err(fuse_common_error(format!(
            "refusing foreign-owned FUSE mount directory {}: uid={} euid={}",
            display.display(),
            stat.st_uid,
            current_euid
        )));
    }
    if unsafe { libc::fchmod(guard.0, 0o755 as libc::mode_t) } != 0 {
        return Err(fuse_common_error(format!(
            "failed to set FUSE mount directory mode 0755 on {}: {}",
            display.display(),
            std::io::Error::last_os_error()
        )));
    }
    Ok(guard)
}

fn fuse_mount_path_cstring(mount_point: &Path) -> Result<CString, CliprdrError> {
    CString::new(mount_point.as_os_str().as_bytes()).map_err(|e| {
        fuse_common_error(format!(
            "unsafe FUSE mount path contains NUL {}: {e}",
            mount_point.display()
        ))
    })
}

fn unmount_clipboard_fuse_mount(mount_point: &Path) {
    let mount_c = match fuse_mount_path_cstring(mount_point) {
        Ok(mount_c) => mount_c,
        Err(e) => {
            log::warn!("refusing to unmount clipboard FUSE mount: {e}");
            return;
        }
    };
    if unsafe { libc::umount2(mount_c.as_ptr(), libc::UMOUNT_NOFOLLOW) } == 0 {
        return;
    }

    let err = std::io::Error::last_os_error();
    match err.raw_os_error() {
        Some(libc::EINVAL) | Some(libc::ENOENT) => {
            log::debug!(
                "no clipboard FUSE mount at {}: {}",
                mount_point.display(),
                err
            );
        }
        _ => {
            if let Err(helper_err) = fixed_fusermount_unmount(mount_point) {
                log::warn!(
                    "failed to unmount clipboard FUSE mount at {}: {}; helper failed: {}",
                    mount_point.display(),
                    err,
                    helper_err
                );
            }
        }
    }
}

fn fixed_fusermount_unmount(mount_point: &Path) -> Result<(), CliprdrError> {
    let helper = trusted_fusermount_helper()?;
    let mut command = Command::new(&helper);
    configure_fusermount_process_context(&mut command, FusermountOperation::Unmount);
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .arg("-u")
        .arg("-q")
        .arg("-z")
        .arg("--")
        .arg(mount_point);
    configure_command_close_nonstdio_on_exec(&mut command).map_err(|e| {
        fuse_common_error(format!(
            "failed to constrain trusted fusermount unmount helper descriptors: {e}"
        ))
    })?;
    let output = fusermount_process::unmount(&mut command).map_err(|e| {
        fuse_common_error(format!(
            "trusted fusermount unmount transaction {} failed: {e}",
            helper.display()
        ))
    })?;
    log_fusermount_output("unmount", &output);
    if output.status.success() {
        Ok(())
    } else {
        Err(fuse_common_error(format!(
            "trusted fusermount unmount helper {} failed: {}",
            helper.display(),
            String::from_utf8_lossy(&output.stderr)
        )))
    }
}

fn unmount_stale_fuse_mount(mount_point: &Path) {
    unmount_clipboard_fuse_mount(mount_point);
}

// this function must be called after the main IPC is up
fn prepare_fuse_mount_point(mount_point: &Path) -> Result<(), CliprdrError> {
    let parent = mount_point.parent().ok_or_else(|| {
        fuse_common_error(format!(
            "FUSE mount point has no parent: {}",
            mount_point.display()
        ))
    })?;
    let grandparent = parent.parent().ok_or_else(|| {
        fuse_common_error(format!(
            "FUSE mount parent has no grandparent: {}",
            parent.display()
        ))
    })?;
    let app_component = parent.file_name().ok_or_else(|| {
        fuse_common_error(format!(
            "FUSE mount parent has no basename: {}",
            parent.display()
        ))
    })?;
    let mount_component = mount_point.file_name().ok_or_else(|| {
        fuse_common_error(format!(
            "FUSE mount point has no basename: {}",
            mount_point.display()
        ))
    })?;
    let app_c = fuse_component_cstring(app_component, "app")?;
    let mount_c = fuse_component_cstring(mount_component, "mount")?;

    let base = open_base_dir_no_follow(grandparent)?;
    let app_dir = ensure_trusted_child_dir(base.0, &app_c, parent)?;
    // After a crash the mount is still there, and its directory cannot even be opened. Nobody else can
    // have put anything into the parent.
    unmount_stale_fuse_mount(mount_point);
    drop(ensure_trusted_child_dir(app_dir.0, &mount_c, mount_point)?);
    Ok(())
}

fn uninit_fuse_context_(is_client: bool) {
    if is_client {
        let _ = FUSE_CONTEXT_CLIENT.lock().take();
    } else {
        let _ = FUSE_CONTEXT_SERVER.lock().take();
    }
}

impl Drop for FuseContext {
    fn drop(&mut self) {
        log::info!(
            "unmounting clipboard FUSE from {}",
            self.mount_point.display()
        );
        self.mount.take();
        // A program that keeps a file open keeps the session, but not the list of all files. A read can hold the lock for
        // FUSE_TIMEOUT, so nobody here waits for it.
        let server = self.server.clone();
        let emptied = thread::Builder::new()
            .name("rustdesk-cliprdr-end".to_string())
            .spawn(move || server.lock().load_file_list(vec![]).ok());
        if let Err(err) = emptied {
            log::warn!("the list of pasted files stays until their programs end: {err}");
        }
    }
}

impl FuseContext {
    pub fn empty_local_files(&self, conn_id: i32) -> bool {
        if conn_id != 0 && self.conn_id != conn_id {
            return false;
        }
        let mut fuse_guard = self.server.lock();
        let _ = fuse_guard.load_file_list(vec![]);
        true
    }

    pub fn format_data_response_to_urls(
        &mut self,
        format_data: Vec<u8>,
        conn_id: i32,
    ) -> Result<Vec<String>, CliprdrError> {
        let files = FileDescription::parse_file_descriptors(format_data, conn_id)?;
        let files = FileDescription::sanitize_relative_names(files)?;

        let paths = {
            let mut fuse_guard = self.server.lock();
            fuse_guard.load_file_list(files)?;
            self.conn_id = conn_id;

            fuse_guard.list_root()
        };

        let prefix = self.mount_point.clone();
        Ok(paths
            .into_iter()
            .map(|p| prefix.join(p).to_string_lossy().to_string())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn fuse_mount_component_rejects_empty_dot_dotdot_slash_and_nul() {
        for component in [
            OsString::from(""),
            OsString::from("."),
            OsString::from(".."),
            OsString::from("bad/name"),
            OsString::from_vec(b"bad\0name".to_vec()),
        ] {
            assert!(fuse_component_cstring(&component, "test").is_err());
        }
    }

    #[test]
    fn fuse_mount_component_accepts_expected_mount_name() {
        let component = OsString::from("cliprdr-client");
        let c_string = fuse_component_cstring(&component, "test").unwrap();
        assert_eq!(c_string.as_bytes(), b"cliprdr-client");
    }

    #[test]
    fn a_taken_directory_does_not_stop_pasting() {
        let taken = format!("/tmp/clipboard-taken-{:016x}", rand::random::<u64>());
        let place = Mutex::new(Arc::new(format!("{taken}/cliprdr-server")));
        // Nothing is in the way.
        let usual = choose_mount_point(&place).unwrap();
        assert_eq!(usual.to_str().unwrap(), place.lock().as_str());
        assert!(usual.is_dir());
        fs::remove_dir(&usual).unwrap();
        fs::remove_dir(&taken).unwrap();

        // Something that is not our directory. One of another account is refused in the same place.
        fs::write(&taken, "").unwrap();
        let other = choose_mount_point(&place).unwrap();
        assert_ne!(other, usual);
        assert!(other.is_dir() && other.starts_with("/tmp") && other.ends_with("cliprdr-server"));
        assert_eq!(other.to_str().unwrap(), place.lock().as_str());
        // From then on that is the usual one.
        assert_eq!(choose_mount_point(&place).unwrap(), other);
        fs::remove_dir(&other).unwrap();
        fs::remove_dir(other.parent().unwrap()).unwrap();
        fs::remove_file(&taken).unwrap();
    }

    #[test]
    fn fuse_mount_path_cstring_rejects_nul() {
        let path = PathBuf::from(OsString::from_vec(b"/tmp/rustdesk/bad\0name".to_vec()));
        assert!(fuse_mount_path_cstring(&path).is_err());
    }

    #[test]
    fn clipboard_fuse_mount_options_are_owner_only() {
        let options = [
            MountOption::FSName("rustdesk-cliprdr-fs".to_string()),
            MountOption::NoAtime,
            MountOption::RO,
        ];
        assert_eq!(
            clipboard_fuse_mount_options_arg(&options).unwrap(),
            "fsname=rustdesk-cliprdr-fs,noatime,ro"
        );
        assert!(clipboard_fuse_mount_options_arg(&[MountOption::AllowOther]).is_err());
        assert!(clipboard_fuse_mount_options_arg(&[MountOption::AutoUnmount]).is_err());
        assert!(
            clipboard_fuse_mount_options_arg(&[MountOption::FSName("bad,name".to_string())])
                .is_err()
        );
    }

    #[test]
    fn trusted_fusermount_metadata_requires_root_regular_unwritable_file() {
        assert!(trusted_fusermount_metadata(true, 0, 0o4755));
        assert!(!trusted_fusermount_metadata(false, 0, 0o4755));
        assert!(!trusted_fusermount_metadata(true, 1000, 0o4755));
        assert!(!trusted_fusermount_metadata(true, 0, 0o4775));
        assert!(!trusted_fusermount_metadata(true, 0, 0o4777));
        assert!(!trusted_fusermount_metadata(true, 0, 0o644));
    }

    #[test]
    fn trusted_fusermount_parent_requires_root_unwritable_directory() {
        assert!(trusted_fusermount_parent_metadata(true, 0, 0o755));
        assert!(!trusted_fusermount_parent_metadata(false, 0, 0o755));
        assert!(!trusted_fusermount_parent_metadata(true, 1000, 0o755));
        assert!(!trusted_fusermount_parent_metadata(true, 0, 0o775));
        assert!(!trusted_fusermount_parent_metadata(true, 0, 0o777));
    }

    #[test]
    fn trusted_fusermount_path_rejects_relative_path() {
        assert!(trusted_fusermount_path(Path::new("fusermount3")).is_none());
    }

    #[test]
    fn r_s11e67_fusermount_mount_process_context_is_exact() {
        let mut command = Command::new("/usr/bin/env");
        command.env("RUSTDESK_AMBIENT_SENTINEL", "attacker-controlled");
        configure_fusermount_process_context(
            &mut command,
            FusermountOperation::Mount {
                communication_fd: 9,
            },
        );
        assert_eq!(command.get_current_dir(), Some(Path::new("/")));

        let output = command.output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"_FUSE_COMMFD=9\n");
    }

    #[test]
    fn r_s11e67_fusermount_unmount_process_context_is_exact() {
        let mut command = Command::new("/usr/bin/env");
        command.env("RUSTDESK_AMBIENT_SENTINEL", "attacker-controlled");
        configure_fusermount_process_context(&mut command, FusermountOperation::Unmount);
        assert_eq!(command.get_current_dir(), Some(Path::new("/")));

        let output = command.output().unwrap();
        assert!(output.status.success());
        assert!(output.stdout.is_empty());
    }
}
