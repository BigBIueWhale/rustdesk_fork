// Included after exact production filesystem functions by the isolated component builder.
#[macro_export]
macro_rules! bail {
    ($($text:tt)*) => { return Err($crate::error!($($text)*)) };
}
#[macro_export]
macro_rules! error {
    ($($text:tt)*) => { Box::<dyn std::error::Error + Send + Sync>::from(format!($($text)*)) };
}
pub mod anyhow {
    pub use crate::error as anyhow;
}
pub mod platform {
    #[path = "/source/libs/hbb_common/src/platform/trusted_executable.rs"]
    pub mod trusted_executable;
}
#[path = "/source/src/platform/linux/service_child_account.rs"]
mod service_child_account;
struct ServiceChildCredentials {
    uid: libc::uid_t,
    gid: libc::gid_t,
    supplementary_groups: Vec<libc::gid_t>,
}

/// As root: start this program again in the way of the service, for UID 4001.
fn start_account_child() {
    let program = match service_child_account::program() {
        Ok(program) => program,
        Err(error) => {
            eprintln!("ERR {error}");
            std::process::exit(3);
        }
    };
    let credentials = ServiceChildCredentials { uid: 4001, gid: 4001, supplementary_groups: vec![4001, 44] };
    let mut command = std::process::Command::new(program);
    command.args(["account-child", "-", "-"]).env_clear();
    let values = [("HOME", "/home/of-the-user".into()), ("DISPLAY", ":77".into())];
    service_child_account::pass(&mut command, std::process::id() as _, Some(&credentials), &values);
    assert!(command.status().unwrap().success());
}

fn wait_for_line() {
    assert_eq!(std::io::stdin().read_line(&mut String::new()).unwrap(), 1);
}

fn account_child() {
    let own = |name| std::env::var(name).ok();
    // A library may have started threads by now, and none of them may stay root.
    std::thread::spawn(|| loop { std::thread::park(); });
    println!("ROOT {} home={:?}", std::process::id(), own("HOME"));
    wait_for_line();
    let service = service_child_account::enter().unwrap();
    service_child_account::take_over_environment();
    let mut names: Vec<_> = std::env::vars().map(|(name, value)| format!("{name}={value}")).collect();
    names.sort();
    let regained = unsafe { libc::setuid(0) == 0 || libc::setgid(0) == 0 };
    println!("USER parent={} regained={regained} {}", service == unsafe { libc::getppid() }, names.join(" "));
    wait_for_line();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    assert_eq!(args.len(), 4);
    assert!(std::path::Path::new("/run/rustdesk-verifier-vm").is_dir());
    match args[1].as_str() {
        "account-service" => return start_account_child(),
        "account-child" => return account_child(),
        _ => {}
    }
    if args[1].starts_with("path") {
        let uid = args[2].parse::<u32>().unwrap();
        let path = config::Config::ipc_path_for_uid(uid, &args[3]);
        if args[1] == "path" {
            assert_eq!(config::Config::ipc_path(&args[3]), path);
        }
        println!("{path}");
        return;
    }
    let path = std::path::Path::new(&args[2]);
    assert!(path.starts_with("/var/tmp/rustdesk-verifier-authority/ipc-parent-native/data")
        || path.starts_with("/run/RustDesk-service"));
    assert!(!path.components().any(|part| matches!(part, std::path::Component::ParentDir)));
    let result = match args[1].as_str() {
        "ensure" => ensure_secure_ipc_parent_dir(&args[2], &args[3]),
        _ => panic!("unknown fixture operation"),
    };
    match result {
        Ok(scrub) => println!("OK {scrub}"),
        Err(error) => {
            eprintln!("ERR {error}");
            std::process::exit(3);
        }
    }
}
