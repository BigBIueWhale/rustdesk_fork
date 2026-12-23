use hbb_common::{config, log};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::io::{BufRead, IsTerminal, Read as _};

#[cfg(not(any(target_os = "android", target_os = "ios")))]
const PASSWORD_CLI_USAGE: &str = "usage: rustdesk --password | rustdesk --password-stdin";

#[cfg(target_os = "linux")]
const LINUX_SERVICE_OWNED_WORKING_DIRECTORY: &str = "/";

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PasswordCliInput {
    Terminal,
    Stdin,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn password_cli_input(args: &[String]) -> Result<PasswordCliInput, &'static str> {
    match args.first().map(String::as_str) {
        Some("--password") if args.len() == 1 => Ok(PasswordCliInput::Terminal),
        Some("--password-stdin") if args.len() == 1 => Ok(PasswordCliInput::Stdin),
        _ => Err(PASSWORD_CLI_USAGE),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// `--port` alone shows the public port, and with a number it changes it.
fn port_cli_input(args: &[String]) -> Result<Option<u16>, &'static str> {
    const USAGE: &str = "usage: rustdesk --port [NUMBER], with a number from 1 to 65535";
    match args {
        [_] => Ok(None),
        [_, port] => hbb_common::direct_address::parse_port(port)
            .map(Some)
            .ok_or(USAGE),
        _ => Err(USAGE),
    }
}

/// Why the service or the server gave no answer.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn no_answer(err: &hbb_common::anyhow::Error) -> String {
    use std::io::ErrorKind::{ConnectionRefused, NotFound, PermissionDenied};
    match err.downcast_ref::<std::io::Error>().map(|err| err.kind()) {
        Some(PermissionDenied) if cfg!(unix) => {
            "Only the user of the desktop and root can do this. Use sudo.".to_owned()
        }
        Some(NotFound | ConnectionRefused) if cfg!(target_os = "linux") => {
            "RustDesk does not run here, neither its service nor a `rustdesk --server` of this account."
                .to_owned()
        }
        _ => err.to_string(),
    }
}

/// What the owner should know about the ports, one thing in each line.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn describe_ports(report: &crate::ipc::public_port::Report) -> String {
    let Some((chosen, others)) = report.ports.split_first() else {
        return String::new();
    };
    let is_open = |port| report.open.as_ref().map(|open| open.contains(port));
    let mut lines = vec![match is_open(chosen) {
        Some(true) => format!("Port {chosen} is open."),
        Some(false) => format!(
            "Port {chosen} is not open: there is no password, or another program has the port."
        ),
        None => format!("The port is {chosen}."),
    }];
    let missing: Vec<_> = report.missing.iter().map(ToString::to_string).collect();
    let over = match missing.join(" and over ") {
        none if none.is_empty() => none,
        missing => format!(" over {missing}"),
    };
    for former in others {
        lines.push(format!(
            "Port {former} stays open too until somebody has logged in on port {chosen} from the \
             internet{over}, because a firewall or a router may block that."
        ));
        let administrator = if cfg!(windows) { "" } else { "sudo " };
        lines.push(format!(
            "To close port {former} now: {administrator}rustdesk --port {chosen}"
        ));
    }
    lines.join("\n")
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// Returns the exit code: 0 if the port was shown, or if it was changed and nothing stands in its way.
fn run_port_cli(args: &[String]) -> i32 {
    use crate::{ipc::public_port, public_port_change::PublicPortChange};

    let port = match port_cli_input(args) {
        Ok(port) => port,
        Err(usage) => {
            eprintln!("{usage}");
            return 2;
        }
    };
    let Some(port) = port else {
        return match public_port::current() {
            Ok(report) => {
                println!("{}", describe_ports(&report));
                0
            }
            Err(err) => {
                eprintln!("The port is not known: {}", no_answer(&err));
                1
            }
        };
    };
    if is_cli_setting_change_disabled() {
        eprintln!("Settings are disabled!");
        return 1;
    }
    let show = || match public_port::current() {
        Ok(report) => println!("{}", describe_ports(&report)),
        Err(err) => eprintln!("How it stands now is not known: {}", no_answer(&err)),
    };
    let refused = match public_port::change(port) {
        Ok(PublicPortChange::Open) => {
            show();
            if i32::from(port) != config::DIRECT_PORT {
                println!("Viewers need port {port} in the address now, as in 203.0.113.7:{port}");
            }
            return 0;
        }
        Ok(PublicPortChange::Saved) => {
            println!("Saved. It opens within a few seconds.");
            show();
            return 0;
        }
        Ok(PublicPortChange::NoPassword) => {
            println!("Saved. Port {port} opens as soon as a password is set.");
            return 0;
        }
        Ok(PublicPortChange::Taken) => format!("another program uses port {port}."),
        Ok(PublicPortChange::Refused) => {
            format!("the system does not open port {port}. The log says why.")
        }
        Ok(PublicPortChange::Denied) if cfg!(windows) => {
            "only an administrator can do this. Open the terminal as an administrator.".to_owned()
        }
        Ok(PublicPortChange::Denied) => "only an administrator can do this. Use sudo.".to_owned(),
        Ok(PublicPortChange::Failed) => "it could not be stored. The log says why.".to_owned(),
        Err(err) => {
            eprintln!("No answer came: {}", no_answer(&err));
            return 1;
        }
    };
    eprintln!("Not changed: {refused}");
    1
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn validate_unattended_password(password: &str) -> Result<(), String> {
    if password.len() > crate::ipc::UNATTENDED_PASSWORD_MAX_BYTES {
        return Err(format!(
            "permanent password exceeds {} bytes",
            crate::ipc::UNATTENDED_PASSWORD_MAX_BYTES
        ));
    }
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct SensitivePasswordInput(Vec<u8>);

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Drop for SensitivePasswordInput {
    fn drop(&mut self) {
        crate::ipc::zeroize_sensitive_bytes(&mut self.0);
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn read_unattended_password_line(
    reader: &mut impl BufRead,
) -> Result<crate::ipc::SensitivePassword, String> {
    let mut bytes = SensitivePasswordInput(Vec::with_capacity(
        crate::ipc::UNATTENDED_PASSWORD_MAX_BYTES + 2,
    ));
    let mut bounded = reader.take((crate::ipc::UNATTENDED_PASSWORD_MAX_BYTES + 2) as u64);
    let read = bounded
        .read_until(b'\n', &mut bytes.0)
        .map_err(|err| format!("failed to read permanent password from stdin: {err}"))?;
    if read == 0 {
        return Err("stdin ended before a permanent password line was read".to_owned());
    }
    if bytes.0.last() == Some(&b'\n') {
        bytes.0.pop();
        if bytes.0.last() == Some(&b'\r') {
            bytes.0.pop();
        }
    }
    if bytes.0.len() > crate::ipc::UNATTENDED_PASSWORD_MAX_BYTES {
        return Err(format!(
            "permanent password exceeds {} bytes",
            crate::ipc::UNATTENDED_PASSWORD_MAX_BYTES
        ));
    }
    match String::from_utf8(std::mem::take(&mut bytes.0)) {
        Ok(password) => Ok(crate::ipc::SensitivePassword::new(password)),
        Err(err) => {
            let mut invalid = err.into_bytes();
            crate::ipc::zeroize_sensitive_bytes(&mut invalid);
            Err("permanent password is not valid UTF-8".to_owned())
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn read_unattended_password_from_stdin() -> Result<crate::ipc::SensitivePassword, String> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err("--password-stdin requires redirected standard input".to_owned());
    }
    let password = read_unattended_password_line(&mut stdin.lock())?;
    refuse_easy_password(password.as_str())?;
    Ok(password)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn prompt_unattended_password() -> Result<crate::ipc::SensitivePassword, String> {
    let password = crate::ipc::SensitivePassword::new(
        rpassword::prompt_password("New permanent password: ")
            .map_err(|err| format!("failed to read permanent password from the terminal: {err}"))?,
    );
    validate_unattended_password(password.as_str())?;
    refuse_easy_password(password.as_str())?;
    let mut confirmation = crate::ipc::SensitivePassword::new(
        rpassword::prompt_password("Confirm permanent password: ").map_err(|err| {
            format!("failed to read password confirmation from the terminal: {err}")
        })?,
    );
    validate_unattended_password(confirmation.as_str())?;
    let matches = password.constant_time_eq(&confirmation);
    if !confirmation.zeroize() {
        return Err("password confirmation could not be erased".to_owned());
    }
    if !matches {
        return Err("permanent password confirmation does not match".to_owned());
    }
    Ok(password)
}

/// An empty password removes the current one.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn refuse_easy_password(password: &str) -> Result<(), String> {
    use crate::password_rules::{names, suggestion, weakness};
    match weakness(password, &names()) {
        Some(reason) if !password.is_empty() => Err(format!(
            "This password was not set, because it is easy to guess. {reason}\nA good one is, for example: {}",
            suggestion()
        )),
        _ => Ok(()),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn set_cli_permanent_password(
    password: crate::ipc::SensitivePassword,
) -> hbb_common::ResultType<()> {
    crate::ipc::set_permanent_password_sensitive(password)?.into_result()
}

#[cfg(target_os = "linux")]
fn account_that_root_means() -> Option<crate::ipc::own_server::Account> {
    crate::ipc::own_server::Account::that_root_means().unwrap_or_else(|err| {
        eprintln!("{err}");
        std::process::exit(1)
    })
}

#[cfg(target_os = "linux")]
fn run_as(
    account: &crate::ipc::own_server::Account,
    args: &[String],
    password: Option<&crate::ipc::SensitivePassword>,
) -> ! {
    std::process::exit(account.run(args, password).unwrap_or_else(|err| {
        eprintln!("{err}");
        1
    }))
}

/// shared by flutter and sciter main function
///
/// [Note]
/// If it returns [`None`], then the process will terminate, and flutter gui will not be started.
/// If it returns [`Some`], then the process will continue, and flutter gui will be started.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn core_main() -> Option<Vec<String>> {
    let service_supervisor_role = crate::common::current_service_supervisor_role();
    if service_supervisor_role == crate::common::ServiceSupervisorRole::Malformed {
        eprintln!(
            "Rejected malformed service supervisor role; expected exact arguments: --service"
        );
        std::process::exit(1);
    }
    if crate::common::current_service_owned_server_role()
        == crate::common::ServiceOwnedServerRole::Malformed
    {
        eprintln!(
            "Rejected malformed internal service-owned server role; expected exact arguments: --server {}",
            crate::common::SERVICE_OWNED_SERVER_ARG
        );
        std::process::exit(1);
    }
    #[cfg(windows)]
    {
        use crate::platform::windows::{removal, trial};
        let arguments: Vec<_> = std::env::args_os().skip(1).collect();
        let arguments: Vec<_> = arguments.iter().map(|argument| argument.to_str().unwrap_or_default()).collect();
        // Windows Installer calls these during an update and a removal.
        let code = match arguments[..] {
            ["--trial", "prepare", new_product, new_version] => Some(trial::prepare_update(new_product, new_version)),
            ["--trial"] => Some(trial::run()),
            ["--trial", "service"] => Some(trial::watch_service()),
            ["--before-removal"] => Some(removal::end_programs()),
            _ => None,
        };
        if let Some(code) = code {
            std::process::exit(code);
        }
    }
    #[cfg(windows)]
    if service_supervisor_role == crate::common::ServiceSupervisorRole::Exact {
        // A SERVICE_WIN32_OWN_PROCESS image must connect its main thread to the
        // SCM before service-specific initialization. Keep only the mandatory
        // process-wide DLL-loader policy ahead of that receiver proof.
        if !crate::platform::windows::bootstrap() {
            eprintln!("Windows service process bootstrap failed closed");
            std::process::exit(1);
        }
        if let Err(err) = crate::start_os_service() {
            eprintln!("Windows service-control dispatcher authority failed closed: {err}");
            std::process::exit(1);
        }
        return None;
    }
    #[cfg(target_os = "macos")]
    if service_supervisor_role == crate::common::ServiceSupervisorRole::Exact {
        if let Err(err) = crate::platform::macos::run_service() {
            eprintln!("macOS service bootstrap authority failed closed: {err}");
            std::process::exit(1);
        }
        return None;
    }
    #[cfg(target_os = "linux")]
    let linux_service_owned_config_role = service_supervisor_role
        == crate::common::ServiceSupervisorRole::Exact
        || crate::common::is_service_owned_server_process();
    #[cfg(target_os = "linux")]
    if crate::common::is_service_owned_server_process() {
        // The service started this process as root. Nothing comes before this step. The logger does
        // not run yet, and the log of the service shows what is written here.
        if let Err(err) = crate::platform::linux::become_server_child() {
            eprintln!("The server child does not start: {err}");
            std::process::exit(1);
        }
    }
    #[cfg(target_os = "linux")]
    if linux_service_owned_config_role {
        let mut kept = crate::platform::linux::inherited_links();
        if service_supervisor_role == crate::common::ServiceSupervisorRole::Exact {
            kept.extend(crate::platform::linux::stored_ports());
        }
        if let Err(err) = crate::platform::close_service_owned_nonstdio_descriptors(&kept) {
            eprintln!(
                "Linux service-owned inherited file-descriptor authority failed closed: {err}"
            );
            std::process::exit(1);
        }
        if let Err(err) = std::env::set_current_dir(LINUX_SERVICE_OWNED_WORKING_DIRECTORY) {
            eprintln!("Linux service-owned working-directory authority failed closed: {err}");
            std::process::exit(1);
        }
    }
    #[cfg(target_os = "linux")]
    if crate::common::is_service_owned_server_process() {
        if let Err(err) = crate::platform::linux::take_supervisor_link() {
            eprintln!("The server child cannot take over the link to its service: {err}");
            std::process::exit(1);
        }
        if let Err(err) = crate::platform::linux::take_links() {
            eprintln!("The server child cannot take over its links: {err}");
            std::process::exit(1);
        }
    }
    if !crate::common::global_init() {
        return None;
    }
    crate::load_custom_client();
    #[cfg(target_os = "linux")]
    if linux_service_owned_config_role {
        // custom.txt may set the signed app name, but it does not touch Config storage.
        // Bind the service role to its passwd-derived config root before the first
        // Config read, so HOME/XDG_CONFIG_HOME from an init system or sudo policy
        // cannot select the credential namespace.
        if let Err(err) = config::Config::initialize_linux_service_owned_root() {
            eprintln!("Linux service-owned config authority failed closed: {err}");
            std::process::exit(1);
        }
    }
    #[cfg(windows)]
    if !crate::platform::windows::bootstrap() {
        // return None to terminate the process
        return None;
    }
    let mut args = Vec::new();
    let mut i = 0;
    // R-X9 (slices 2-4): the --elevate / --run-as-system / --quick_support flags are
    // excised — the portable run-mode and interactive/token-theft elevation they drove
    // are gone; the installed LocalSystem service is the sole controlled entry.
    let mut _is_flutter_invoke_new_connection = false;
    for arg in std::env::args() {
        if i > 0 {
            #[cfg(feature = "flutter")]
            if [
                "--connect",
                "--play",
                "--file-transfer",
                "--view-camera",
                "--port-forward",
                "--terminal",
                "--rdp",
            ]
            .contains(&arg.as_str())
            {
                _is_flutter_invoke_new_connection = true;
            }
            // R-X9 (slices 2-4): the --elevate / --run-as-system / --quick_support arg arms
            // are excised with the portable run-mode + elevation dispatch.
            // R-X10: the --no-server flag is excised (its no_server param was vestigial — the
            // controlled side starts only via the installed --service).
            args.push(arg);
        }
        i += 1;
    }
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    if args.is_empty() {
        #[cfg(target_os = "linux")]
        let should_check_start_tray =
            linux_user_session_ui_allowed(is_root()) && crate::check_process("--server", false);
        // We can use `crate::check_process("--server", false)` on Windows.
        // Because `--server` process is the System user's process. We can't get the arguments in `check_process()`.
        // We can assume that self service running means the server is also running on Windows.
        #[cfg(target_os = "windows")]
        let should_check_start_tray = crate::platform::is_self_service_running()
            && crate::platform::is_cur_exe_the_installed();
        if should_check_start_tray && !crate::check_process("--tray", true) {
            #[cfg(target_os = "linux")]
            hbb_common::allow_err!(crate::platform::check_autostart_config());
            hbb_common::allow_err!(crate::run_me(vec!["--tray"]));
        }
    }
    #[cfg(target_os = "linux")]
    #[cfg(feature = "flutter")]
    {
        let (k, v) = ("LIBGL_ALWAYS_SOFTWARE", "1");
        if config::option2bool(
            "allow-always-software-render",
            &config::Config::get_option("allow-always-software-render"),
        ) {
            std::env::set_var(k, v);
        } else {
            std::env::remove_var(k);
        }
    }
    #[cfg(windows)]
    if args.contains(&"--connect".to_string()) || args.contains(&"--view-camera".to_string()) {
        hbb_common::platform::windows::start_cpu_performance_monitor();
    }
    #[cfg(feature = "flutter")]
    if _is_flutter_invoke_new_connection {
        return core_main_invoke_new_connection(std::env::args());
    }
    #[cfg(windows)]
    if args.first().is_some_and(|argument| argument == crate::platform::windows::ADMINISTRATOR_WINDOW)
        && !crate::ipc::current_process_is_administrator().unwrap_or(false)
    {
        return None;
    }
    if args.len() > 0 {
        if args[0] == "--version" {
            // Upstream/machine contract: print ONLY the app/wire/package version (numeric), verbatim.
            // res/msi/preprocess.py runs `rustdesk --version`, requires the output to be a numeric
            // version EMBEDDED in the binary (it becomes the WiX ProductVersion), and other tooling
            // parses it too — so the FORK RELEASE identity is a SEPARATE `--fork-version` (below),
            // never mixed in here. (Mixing them broke the MSI build in this release's first attempt.)
            println!("{}", crate::VERSION);
            return None;
        } else if args[0] == "--fork-version" {
            // The fork RELEASE identity (docs/VERSIONING.md): <app-version>-hardened.<N>, embedded at
            // build time from the repo-root FORK_VERSION file (build.rs -> RUSTDESK_FORK_VERSION).
            // crate::VERSION (--version, above) stays the upstream base for tooling + wire negotiation.
            println!("{}", env!("RUSTDESK_FORK_VERSION"));
            #[cfg(any(windows, target_os = "linux"))]
            if let Some(failed) = crate::trial::failed_update() {
                println!("The update to {failed} did not work, so the former version is back.");
            }
            return None;
        } else if args[0] == "--build-date" {
            println!("{}", crate::BUILD_DATE);
            return None;
        }
    }
    // R-X9 (slices 2-4): the quick-support detection + `set_quick_support` is excised with
    // the portable run-mode (is_quick_support_exe / pre-elevate-service / is_elevated all
    // fed the now-deleted portable-service start path).
    let mut log_name = "".to_owned();
    if args.len() > 0 && args[0].starts_with("--") {
        let name = args[0].replace("--", "");
        if !name.is_empty() {
            log_name = name;
        }
    }
    hbb_common::init_log(false, &log_name);
    #[cfg(windows)]
    if matches!(args.first().map(String::as_str), None | Some("--tray" | "--cm")) {
        crate::ui_interface::forget_password_of_service();
    }

    #[cfg(target_os = "linux")]
    if args.first().map(|arg| arg.as_str())
        == Some(crate::platform::linux::REOPEN_AFTER_SERVICE_STOP_ARG)
    {
        let Some(secs) = args.get(1).and_then(|arg| arg.parse::<u32>().ok()) else {
            log::error!("Invalid delayed reopen argument");
            return None;
        };
        if secs > 30 {
            log::error!("Delayed reopen argument is out of range");
            return None;
        }
        crate::platform::linux::reopen_after_service_stop(secs);
        return None;
    }

    // linux uni (url) go here.
    // R-X6: the D-Bus deep-link transport (org.rustdesk.rustdesk `NewConnection`) is excised — a
    // co-installed same-session app could fire it (a local-IPC injection vector) and it claimed the
    // bus name with replace_existing (a name-hijack). A uni-link is now self-handled by this instance
    // (its embedded key/password/relay is stripped per R-X6 before any connect), never forwarded over
    // D-Bus to a running one.
    #[cfg(all(target_os = "linux", feature = "flutter"))]
    if args.len() > 0 && args[0].starts_with(&crate::get_uri_prefix()) {
        return Some(Vec::new());
    }

    // R-X9 (slices 2-4): the Windows run-mode dispatch is excised — the
    // quick-support -> start_portable_service launch and the
    // --elevate/--run-as-system -> elevate_or_run_as_system escalation are gone. On the
    // installed-service fork the controlled side is reached only via `--service`
    // (CreateProcessAsUserW -> `--server` -> `--tray`).
    if args.is_empty() || crate::common::is_empty_uni_link(&args[0]) {
        #[cfg(windows)]
        hbb_common::platform::windows::start_cpu_performance_monitor();
    } else {
        #[cfg(target_os = "linux")]
        let account = match args[0].as_str() {
            "--password" | "--password-stdin" => account_that_root_means(),
            "--port" | "--option" => {
                if let Some(account) = account_that_root_means() {
                    run_as(&account, &args, None);
                }
                None
            }
            _ => None,
        };
        #[cfg(target_os = "linux")]
        let asks_own_server =
            is_user_main_ipc_scope_cli_command(&args) && crate::ipc::own_server::stands_in_now();
        #[cfg(not(target_os = "linux"))]
        let asks_own_server = false;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        // Root CLI management commands that remain user-owned talk to the user `--server` main IPC.
        // Example: `sudo rustdesk --option custom-rendezvous-server` should query the
        // user's IPC instead of root's own; `connect()` still limits this
        // routing to empty-postfix main IPC only.
        let _user_main_ipc_scope = if crate::platform::is_installed()
            && is_root()
            && is_user_main_ipc_scope_cli_command(&args)
            && !asks_own_server
        {
            Some(crate::ipc::UserMainIpcScope::new())
        } else {
            None
        };

        // R-X1: the macOS DMG `--update` apply-handler is excised — it ran the
        // osascript-admin root DMG install (update_from_dmg / update_me); the fork
        // ships its own releases (§12). Its macos.rs source twin is also excised
        // and covered by the Apple source-conformance gate.
        // R-X4: the ungated `--remove <path>` file-delete gadget is excised — it
        // deleted any path with no install/root gate.
        if args[0] == "--tray" {
            #[cfg(target_os = "linux")]
            if !linux_user_session_ui_allowed(crate::platform::is_root()) {
                log::error!("Linux --tray is a user-session role and refuses root");
                std::process::exit(1);
            }
            if !crate::check_process("--tray", true) {
                crate::tray::start_tray();
            }
            return None;
        } else if args[0] == "--install-service" {
            #[cfg(windows)]
            {
                log::error!("Windows service installation is owned by Windows Installer");
                std::process::exit(1);
            }
            #[cfg(not(windows))]
            {
                log::info!("start --install-service");
                if !crate::platform::install_service() {
                    log::error!("--install-service failed");
                    std::process::exit(1);
                }
            }
            return None;
        } else if args[0] == "--uninstall-service" {
            #[cfg(windows)]
            {
                log::error!("Windows service removal is owned by Windows Installer");
                std::process::exit(1);
            }
            #[cfg(not(windows))]
            {
                log::info!("start --uninstall-service");
                if !crate::platform::uninstall_service(false, true) {
                    log::error!("--uninstall-service failed");
                    std::process::exit(1);
                }
            }
            return None;
        } else if service_supervisor_role == crate::common::ServiceSupervisorRole::Exact {
            log::info!("start --service");
            #[cfg(target_os = "linux")]
            {
                config::Config::repair_stored_password();
                if let Err(err) = crate::start_os_service() {
                    log::error!("Linux service lifecycle authority failed closed: {err}");
                    std::process::exit(1);
                }
            }
            return None;
        } else if args[0] == "--server" {
            log::info!("start --server with user {}", crate::username());
            #[cfg(windows)]
            if crate::common::is_service_owned_server_process() {
                if !crate::platform::is_root() {
                    log::error!("Windows service-owned --server must run as LocalSystem");
                    std::process::exit(1);
                }
                if let Err(err) =
                    crate::platform::windows::require_current_exe_is_fixed_service_runtime()
                {
                    log::error!(
                        "Rejected Windows service-owned --server outside fixed service root: {}",
                        err
                    );
                    std::process::exit(1);
                }
                if !crate::platform::windows::is_on_trial() {
                    std::thread::spawn(crate::platform::windows::start_missing_tray);
                }
            }
            #[cfg(target_os = "linux")]
            if linux_user_session_ui_allowed(crate::platform::is_root()) {
                hbb_common::allow_err!(crate::platform::check_autostart_config());
                // The tray owns its same-user singleton check in the `--tray` receiver.
                // Only a non-root user-session server may create this independent UI role.
                // It ends with this process: a stop of the service ends only the supervisor and
                // its server child, and after an update the new server starts the new tray.
                match crate::common::run_me_with_env_and_parent_death(
                    vec!["--tray"],
                    std::iter::empty::<(&str, &str)>(),
                ) {
                    Ok(child) => {
                        crate::platform::linux::own_child::OwnChild::new(child);
                    }
                    Err(error) => log::error!("Failed to start user-session tray: {error}"),
                }
            }
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            {
                crate::start_server();
            }
            #[cfg(target_os = "macos")]
            {
                let handler = std::thread::spawn(move || crate::start_server());
                crate::tray::start_tray();
                // prevent server exit when encountering errors from tray
                hbb_common::allow_err!(handler.join());
            }
            return None;
        // R-X4: `--import-config <path>` overwrote the entire config (trust anchor +
        // servers) from an attacker-suppliable file with no is_root gate — excised.
        } else if matches!(args[0].as_str(), "--password" | "--password-stdin") {
            let input = match password_cli_input(&args) {
                Ok(input) => input,
                Err(err) => {
                    eprintln!("{err}");
                    std::process::exit(2);
                }
            };
            if is_cli_setting_change_disabled() {
                eprintln!("Settings are disabled!");
                std::process::exit(1);
            }
            if config::Config::is_disable_change_permanent_password() {
                eprintln!("Changing permanent password is disabled!");
                std::process::exit(1);
            }
            #[cfg(windows)]
            if crate::ipc::can_request_service_owned_unattended_password_change() {
                if let Err(err) = crate::ipc::ensure_windows_service_password_rights() {
                    eprintln!("{err}");
                    std::process::exit(1);
                }
            }
            let password = match input {
                PasswordCliInput::Terminal => prompt_unattended_password(),
                PasswordCliInput::Stdin => read_unattended_password_from_stdin(),
            };
            let password = match password {
                Ok(password) => password,
                Err(err) => {
                    eprintln!("{err}");
                    std::process::exit(1);
                }
            };
            #[cfg(target_os = "linux")]
            if let Some(account) = account {
                run_as(&account, &["--password-stdin".to_owned()], Some(&password));
            }
            if let Err(err) = set_cli_permanent_password(password) {
                eprintln!("{}", no_answer(&err));
                std::process::exit(1);
            }
            println!("Done!");
            return None;
        // R-X4: the `--set-id` (rendezvous-ID change), `--config` (trust-anchor +
        // server adoption), `--assign`, and `--deploy` account/control-plane CLI
        // paths are excised from this serverless direct-IP fork.
        } else if args[0] == "--port" {
            match run_port_cli(&args) {
                0 => return None,
                code => std::process::exit(code),
            }
        } else if args[0] == "--option" {
            if args.len() != 2 && args.len() != 3 {
                eprintln!("usage: rustdesk --option <name> [<value>]");
                std::process::exit(2);
            }
            if is_cli_setting_change_disabled() {
                eprintln!("Settings are disabled!");
                std::process::exit(1);
            }
            if crate::platform::is_installed() && (is_root() || asks_own_server) {
                if args.len() == 2 {
                    let options = match crate::ipc::get_options() {
                        Ok(options) => options,
                        Err(err) => {
                            eprintln!("{err}");
                            std::process::exit(1);
                        }
                    };
                    println!("{}", options.get(&args[1]).unwrap_or(&"".to_owned()));
                } else if args.len() == 3 {
                    if let Err(err) = crate::ipc::set_option(&args[1], &args[2]) {
                        eprintln!("{err}");
                        std::process::exit(1);
                    }
                }
            } else {
                eprintln!("Installation and administrative privileges required!");
                std::process::exit(1);
            }
            return None;
        } else if args[0] == "--terminal-helper" {
            // Terminal helper process - runs as user to create ConPTY
            // This is needed because ConPTY has compatibility issues with CreateProcessAsUserW
            #[cfg(target_os = "windows")]
            {
                let helper_args: Vec<String> = args[1..].to_vec();
                let exit_code =
                    match crate::server::terminal_helper::run_terminal_helper(&helper_args) {
                        Ok(exit_code) => exit_code,
                        Err(err) => {
                            log::error!("Terminal helper failed: {}", err);
                            1
                        }
                    };
                std::process::exit(exit_code);
            }
            return None;
        } else if args[0] == "--cm" {
            // call connection manager to establish connections
            // meanwhile, return true to call flutter window to show control panel
            #[cfg(target_os = "windows")]
            if let Err(err) = crate::ipc::seal_windows_cm_launch_parent_handle() {
                log::error!("Failed to seal the connection-manager parent capability: {err}");
                return None;
            }
            crate::ui_interface::start_main_status_sync();
            #[cfg(not(feature = "flutter"))]
            {
                // The non-Flutter desktop binary is also the supported headless `--server`
                // runtime. Its connection-manager still owns the production IPC protocol and
                // client registry; only UI event publication is absent.
                crate::ui_cm_interface::start_cm_no_ui();
                return None;
            }
        } else if args[0] == "--cm-no-ui" {
            #[cfg(target_os = "windows")]
            if let Err(err) = crate::ipc::seal_windows_cm_launch_parent_handle() {
                log::error!("Failed to seal the connection-manager parent capability: {err}");
                return None;
            }
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                crate::ui_interface::start_main_status_sync();
                crate::ui_cm_interface::start_cm_no_ui();
            }
            return None;
        } else if args[0] == "--files-as-administrator" {
            #[cfg(target_os = "windows")]
            match crate::ipc::seal_windows_cm_launch_parent_handle() {
                Ok(()) => crate::ui_cm_interface::start_cm_no_ui(),
                Err(err) => log::error!("Failed to seal the parent capability: {err}"),
            }
            return None;
        } else if args[0] == "--whiteboard" {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                crate::whiteboard::run();
            }
            return None;
        }
    }
    //_async_logger_holder.map(|x| x.flush());
    #[cfg(feature = "flutter")]
    return Some(Vec::new());
    #[cfg(not(feature = "flutter"))]
    return Some(args);
}

/// Dispatch a connection command through the platform's instance handoff.
/// If it returns [`None`], then the process will terminate, and flutter gui will not be started.
/// If it returns [`Some`], then the process will continue, and flutter gui will be started.
#[cfg(feature = "flutter")]
fn core_main_invoke_new_connection(args: std::env::Args) -> Option<Vec<String>> {
    let args: Vec<String> = args.collect();
    #[cfg(not(target_os = "linux"))]
    let is_own = !carries_link(&args);
    let uni_links = connection_link(args.into_iter())?;

    // R-X6: D-Bus deep-link transport excised — self-handle the uni-link in this instance (no forward).
    #[cfg(target_os = "linux")]
    {
        let _ = &uni_links;
        return Some(Vec::new());
    }

    #[cfg(any(windows, target_os = "macos"))]
    {
        return if let Err(_) = crate::ipc::send_start(uni_links, is_own) {
            Some(Vec::new())
        } else {
            None
        };
    }
}

/// A browser or another program reaches the program only with a link, as `"%1"` on Windows, and a quote in that link
/// can add arguments. So a command line with a link anywhere is somebody else's. Without one, the owner has started the
/// program, with a shortcut, a recent document or by hand, and nothing is asked.
#[cfg(feature = "flutter")]
fn carries_link(args: &[String]) -> bool {
    let scheme = crate::get_uri_prefix().trim_end_matches('/').to_ascii_lowercase();
    args.iter().skip(1).any(|arg| arg.to_ascii_lowercase().starts_with(&scheme))
}

/// The link to the computer that the command line names.
#[cfg(feature = "flutter")]
pub(crate) fn connection_link(mut args: impl Iterator<Item = String>) -> Option<String> {
    let mut authority = None;
    let mut id = None;
    let mut relay_requested = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--connect" | "--file-transfer" | "--view-camera" | "--port-forward"
            | "--terminal" | "--rdp" => {
                authority = Some((&arg.to_string()[2..]).to_owned());
                id = args.next();
            }
            "--play" => {
                authority = Some("play".to_owned());
                // Windows passes the path of the file in the list of recent documents.
                id = args.next().map(|value| {
                    let extension = format!(".{}", crate::get_app_name().to_lowercase());
                    let address = value.strip_suffix(&extension).and_then(|path| {
                        let name = path.rsplit(['/', '\\']).next()?;
                        hbb_common::direct_address::from_link(name)
                    });
                    address.unwrap_or(value)
                });
            }
            "--password" => {
                // R-X6 (stricter): NEVER fold an embedded credential into the connect URI. A
                // password on argv or in a rustdesk:// link is a footgun — it leaks into shell
                // history, logs, and URL handoff. Consume-and-drop it: the connect proceeds to the
                // address only, and the operator authenticates via the normal password prompt (the
                // CPace secret). The strip holds in BOTH layers — this Rust core AND the Dart
                // handleUriLink parser (spec R-X6; a Dart-only strip is bypassable since the raw URI
                // reaches the core via bind.sendUrlScheme).
                let _ = args.next();
            }
            "--relay" => {
                relay_requested = true;
            }
            _ => {}
        }
    }
    if relay_requested {
        log::warn!("rejecting --relay on direct-only fork");
        return None;
    }
    let mut uni_links = Default::default();
    if let Some(authority) = authority {
        if let Some(id) = id {
            // R-X6 (stricter): the connect URI carries the ADDRESS ONLY — no embedded
            // password/key/relay query params (they are consumed-and-dropped / rejected
            // above), so a link or CLI arg can never convey a credential or trust anchor
            // into URL handoff, nor into the connect it triggers.
            let id = hbb_common::direct_address::to_link(&id);
            uni_links = format!("{}{}/{}", crate::get_uri_prefix(), authority, id);
        }
    }
    (!uni_links.is_empty()).then_some(uni_links)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn is_root() -> bool {
    #[cfg(windows)]
    {
        return crate::platform::is_elevated(None).unwrap_or_default()
            || crate::platform::is_root();
    }
    #[allow(unreachable_code)]
    crate::platform::is_root()
}

#[cfg(any(target_os = "linux", test))]
fn linux_user_session_ui_allowed(is_root: bool) -> bool {
    !is_root
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn is_user_main_ipc_scope_cli_command(args: &[String]) -> bool {
    matches!(args.first().map(String::as_str), Some("--option"))
}

#[inline]
fn is_cli_setting_change_disabled() -> bool {
    let option = config::keys::OPTION_ALLOW_COMMAND_LINE_SETTINGS_WHEN_SETTINGS_DISABLED;
    let allow_command_line_settings =
        config::option2bool(option, &crate::get_builtin_option(option));
    config::is_disable_settings() && !allow_command_line_settings
}

#[cfg(all(test, feature = "flutter"))]
mod connection_link_tests {
    use super::connection_link;

    fn link(arguments: &[&str]) -> Option<String> {
        connection_link(std::iter::once("rustdesk").chain(arguments.iter().copied()).map(str::to_owned))
    }

    #[test]
    fn the_command_line_leads_to_the_computer_that_it_names() {
        for kind in ["connect", "play", "file-transfer", "view-camera", "port-forward", "rdp", "terminal"] {
            let option = format!("--{kind}");
            for address in ["192.0.2.10", "192.0.2.10:21118", "host.example", "host.example:21118"] {
                let expected = Some(format!("{}{kind}/{address}", crate::get_uri_prefix()));
                assert_eq!(link(&[&option, address]), expected);
                crate::ipc::validate_desktop_url_ipc_open_url(expected.as_ref().unwrap()).unwrap();
                // A password on the command line can be read by others, so it goes nowhere.
                assert_eq!(link(&[&option, address, "--password", "secret"]), expected);
                assert_eq!(link(&["--password", "secret", &option, address]), expected);
                assert_eq!(link(&[&option, address, "--relay"]), None);
            }
            assert_eq!(link(&[&option]), None);
        }
        assert_eq!(link(&[]), None);
        assert_eq!(link(&["192.0.2.10"]), None);
    }

    #[test]
    fn a_start_with_a_link_in_it_is_somebody_elses() {
        let args = |values: &[&str]| values.iter().map(|value| value.to_string()).collect::<Vec<_>>();
        let link = format!("{}connect/192.0.2.10", crate::get_uri_prefix());
        for own in [
            &["rustdesk.exe", "--connect", "192.0.2.10"][..],
            &["rustdesk.exe", "--play", "C:\\Users\\a\\Recent\\192.0.2.10.rustdesk"],
            &["rustdesk.exe", "--terminal", "host.example"],
        ] {
            assert!(!super::carries_link(&args(own)), "{own:?}");
        }
        for foreign in [
            &["rustdesk.exe", link.as_str()][..],
            &["rustdesk.exe", "RUSTDESK:anything"],
            // A quote in a link has added what looks like the owner's own command.
            &["rustdesk.exe", link.as_str(), "--connect", "192.0.2.11"],
            &["rustdesk.exe", "--connect", "192.0.2.11", link.as_str()],
        ] {
            assert!(super::carries_link(&args(foreign)), "{foreign:?}");
        }
    }

    #[test]
    fn a_recent_document_of_windows_leads_to_its_computer() {
        let extension = format!(".{}", crate::get_app_name().to_lowercase());
        let expected = Some(format!("{}play/192.0.2.10", crate::get_uri_prefix()));
        for name in ["192.0.2.10", "C:\\Users\\a\\Recent\\192.0.2.10"] {
            assert_eq!(link(&["--play", &format!("{name}{extension}")]), expected);
        }
        // Only what opens such a document takes the end of the name away.
        let named = link(&["--connect", &format!("192.0.2.10{extension}")]).unwrap();
        assert!(named.contains(&extension) && crate::ipc::validate_desktop_url_ipc_open_url(&named).is_ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn user_main_ipc_scope_cli_command_matches_option_only() {
        assert!(is_user_main_ipc_scope_cli_command(&args(&["--option"])));

        for command in [
            "--assign",
            "--service",
            "--server",
            "--tray",
            "--cm",
            "--password",
            "--password-stdin",
            "--connect",
        ] {
            assert!(!is_user_main_ipc_scope_cli_command(&args(&[command])));
        }
    }

    #[test]
    fn obsolete_get_id_command_has_no_user_main_ipc_scope() {
        assert!(!is_user_main_ipc_scope_cli_command(&args(&["--get-id"])));
    }

    #[test]
    fn r_s11e46_linux_tray_requires_non_root_principal() {
        assert!(linux_user_session_ui_allowed(false));
        assert!(!linux_user_session_ui_allowed(true));
    }

    #[test]
    fn port_cli_takes_one_port_or_none() {
        assert_eq!(port_cli_input(&args(&["--port"])), Ok(None));
        assert_eq!(port_cli_input(&args(&["--port", "443"])), Ok(Some(443)));
        for wrong in [
            &["--port", "0"][..],
            &["--port", "65536"],
            &["--port", "+443"],
            &["--port", ""],
            &["--port", "443", "444"],
        ] {
            assert!(port_cli_input(&args(wrong)).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn port_says_what_an_owner_far_away_has_to_know() {
        use hbb_common::public_port::Family;

        let says_with = |ports: &[u16], open: Option<&[u16]>, missing: &[Family]| {
            describe_ports(&crate::ipc::public_port::Report {
                ports: ports.to_vec(),
                open: open.map(<[u16]>::to_vec),
                missing: missing.to_vec(),
            })
        };
        let says = |ports: &[u16], open: Option<&[u16]>| says_with(ports, open, &[]);
        assert_eq!(says(&[4443], Some(&[4443])), "Port 4443 is open.");
        assert!(says(&[4443], Some(&[])).starts_with("Port 4443 is not open:"));
        assert_eq!(says(&[4443], None), "The port is 4443.");
        let both = says(&[4443, 21118], Some(&[4443, 21118]));
        let lines: Vec<_> = both.lines().collect();
        assert_eq!((lines.len(), lines[0]), (3, "Port 4443 is open."));
        assert!(lines[1].starts_with("Port 21118 stays open too until"));
        assert!(lines[2].ends_with("rustdesk --port 4443"));
        for (missing, expected) in [
            (&[][..], "from the internet, because"),
            (&[Family::Ipv6], "from the internet over IPv6, because"),
            (&Family::BOTH, "from the internet over IPv4 and over IPv6, because"),
        ] {
            let said = says_with(&[4443, 21118], None, missing);
            assert!(said.contains(expected), "{said}");
        }

        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(no_answer(&denied.into()).ends_with("Use sudo."), cfg!(unix));
        let other = std::io::Error::from(std::io::ErrorKind::ConnectionReset);
        assert!(!no_answer(&other.into()).contains("sudo"));
    }

    #[test]
    fn password_cli_rejects_positional_secrets() {
        assert_eq!(
            password_cli_input(&args(&["--password"])),
            Ok(PasswordCliInput::Terminal)
        );
        assert_eq!(
            password_cli_input(&args(&["--password-stdin"])),
            Ok(PasswordCliInput::Stdin)
        );
        assert_eq!(
            password_cli_input(&args(&["--password", "secret"])),
            Err(PASSWORD_CLI_USAGE)
        );
        assert_eq!(
            password_cli_input(&args(&["--password-stdin", "secret"])),
            Err(PASSWORD_CLI_USAGE)
        );
    }

    #[test]
    fn password_stdin_reader_is_line_bounded_and_utf8_only() {
        use std::io::Cursor;

        assert_eq!(
            read_unattended_password_line(&mut Cursor::new(b"secret\n"))
                .unwrap()
                .as_str(),
            "secret"
        );
        assert_eq!(
            read_unattended_password_line(&mut Cursor::new(b"secret\r\n"))
                .unwrap()
                .as_str(),
            "secret"
        );
        assert_eq!(
            read_unattended_password_line(&mut Cursor::new(b"secret"))
                .unwrap()
                .as_str(),
            "secret"
        );
        assert_eq!(
            read_unattended_password_line(&mut Cursor::new(b"\n"))
                .unwrap()
                .as_str(),
            ""
        );
        assert!(read_unattended_password_line(&mut Cursor::new(Vec::<u8>::new())).is_err());
        assert!(read_unattended_password_line(&mut Cursor::new(vec![0xff, b'\n'])).is_err());

        let maximum = "a".repeat(crate::ipc::UNATTENDED_PASSWORD_MAX_BYTES);
        assert_eq!(
            read_unattended_password_line(&mut Cursor::new(format!("{maximum}\n").into_bytes()))
                .unwrap()
                .as_str(),
            maximum
        );
        let oversized = "a".repeat(crate::ipc::UNATTENDED_PASSWORD_MAX_BYTES + 1);
        assert!(read_unattended_password_line(&mut Cursor::new(
            format!("{oversized}\n").into_bytes()
        ))
        .is_err());
    }
}

// R-X9 (slices 2-4): `is_quick_support_exe` is excised — quick-support detection drove
// the now-deleted portable run-mode; the installed-service fork has a single entry path.
