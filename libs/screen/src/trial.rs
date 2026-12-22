//! `rustdesk-screen test`: can this computer's Wayland desktop be shown and controlled?
//!
//! For the owner, once, on a computer with a real graphics card. It goes the way of the service and of the
//! server process, reads one picture of each monitor, and says in plain words what works. It changes and
//! leaves nothing.

use crate::session::value;
use rustdesk_screen::{
    client::{self, Input},
    connector_name,
    read::Reader,
    wire, Display, Picture, OK,
};
use std::{
    fs::File,
    io::{self, IsTerminal as _},
    os::{
        fd::{AsRawFd as _, FromRawFd as _, OwnedFd},
        unix::process::CommandExt as _,
    },
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

fn other(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Other, text)
}

struct User {
    uid: libc::uid_t,
    gid: libc::gid_t,
    groups: Vec<libc::gid_t>,
}

impl User {
    fn new(uid: libc::uid_t) -> io::Result<Self> {
        let mut groups = vec![0; 1024];
        let mut count = groups.len() as libc::c_int;
        // SAFETY: this program has one thread, and `count` says how much room there is.
        let gid = unsafe {
            let account = libc::getpwuid(uid).as_ref().ok_or_else(|| other("the account of the desktop is unknown"))?;
            if libc::getgrouplist(account.pw_name, account.pw_gid, groups.as_mut_ptr(), &mut count) < 0 {
                return Err(other("the account of the desktop has too many groups"));
            }
            account.pw_gid
        };
        groups.truncate(count as usize);
        Ok(Self { uid, gid, groups })
    }
}

/// As the service starts it.
fn start_part(name: &str, session: &str, terminal: &str) -> io::Result<(Child, [OwnedFd; 3])> {
    let ([requests, bell, answers], ours) = wire::link()?;
    let number = requests.as_raw_fd();
    let mut command = Command::new("/proc/self/exe");
    command
        .args([name, session, terminal, &std::process::id().to_string(), &number.to_string()])
        .env_clear()
        .stdin(Stdio::from(bell))
        .stdout(Stdio::from(answers));
    // SAFETY: one system call.
    unsafe {
        command.pre_exec(move || match libc::fcntl(number, libc::F_SETFD, 0) {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        });
    }
    Ok((command.spawn()?, ours))
}

pub fn run() -> io::Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(other("this test needs the rights of root. Start it with sudo"));
    }
    let session = value("/run/systemd/seats/seat0", "ACTIVE=").filter(|session| !session.is_empty());
    let session = session.ok_or_else(|| {
        other("a text console is on the screen. Switch to the desktop or the login screen, then try again")
    })?;
    let file = format!("/run/systemd/sessions/{session}");
    let of_session = |name| value(&file, name).unwrap_or_default();
    match of_session("TYPE=").as_str() {
        "wayland" => {}
        "x11" => {
            println!("This desktop uses X11, not Wayland. RustDesk does not need the graphics card there.");
            return Ok(());
        }
        _ => return Err(other("no desktop is on the screen. Switch to it, then try again")),
    }
    let uid = of_session("UID=").parse().map_err(|_| other("the account of the desktop is unknown"))?;
    let user = User::new(uid)?;
    let terminal = Some(of_session("VTNR=")).filter(|number| !number.is_empty()).unwrap_or_else(|| "0".to_owned());
    let (mut picture, picture_link) = start_part("picture", &session, &terminal)?;
    let (mut input, input_link) = start_part("input", &session, &terminal)?;
    // The rest has the rights of the user, like the server process.
    let links: Vec<libc::c_int> = picture_link.iter().chain(&input_link).map(|link| link.as_raw_fd()).collect();
    let mut command = Command::new("/proc/self/exe");
    command.arg("look").args(links.iter().map(|link| link.to_string()));
    // SAFETY: system calls and memory that was made before.
    unsafe {
        command.pre_exec(move || {
            let changed = libc::setgroups(user.groups.len(), user.groups.as_ptr()) == 0
                && libc::setresgid(user.gid, user.gid, user.gid) == 0
                && libc::setresuid(user.uid, user.uid, user.uid) == 0
                && links.iter().all(|&link| libc::fcntl(link, libc::F_SETFD, 0) == 0);
            if changed { Ok(()) } else { Err(io::Error::last_os_error()) }
        });
    }
    let result = command.status();
    drop((picture_link, input_link));
    picture.wait()?;
    input.wait()?;
    match result?.code() {
        Some(0) => Ok(()),
        _ => Err(other("something does not work, see above")),
    }
}

/// The second half, with the rights of the user.
pub fn look(numbers: &[&str]) -> io::Result<()> {
    let take = |number: &str| -> io::Result<OwnedFd> {
        let number: libc::c_int = number.parse().map_err(|_| io::ErrorKind::InvalidInput)?;
        if number <= libc::STDERR_FILENO || unsafe { libc::fcntl(number, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // SAFETY: it is open, and only this function knows its number.
        Ok(unsafe { OwnedFd::from_raw_fd(number) })
    };
    let [a, b, c, d, e, f] = numbers else { return Err(io::ErrorKind::InvalidInput.into()) };
    let nobody = File::options().read(true).write(true).open("/dev/null")?;
    client::connect([take(a)?, take(b)?, take(c)?], [take(d)?, take(e)?, take(f)?], nobody.into())?;

    let input = Input::new();
    let mut works = true;
    match &input {
        Ok(_) => println!("Keyboard and mouse: work."),
        Err(err) => {
            works = false;
            println!("Keyboard and mouse: do NOT work ({err}).");
        }
    }
    let displays = lit_displays(input.is_ok()).map_err(|err| match err.kind() {
        io::ErrorKind::NotFound => {
            other("the kernel shows no picture of this desktop. With an NVIDIA card, nvidia_drm.modeset=1 is needed")
        }
        _ => err,
    })?;
    if displays.is_empty() {
        println!("No monitor is connected. RustDesk will pretend that there is one while a viewer is connected.");
    }
    for display in &displays {
        works &= tell(display);
    }
    if !works {
        println!("\nPlease report the lines above, and the name of the graphics card.");
        return Err(other("not everything works"));
    }
    Ok(())
}

/// Dark monitors light up when the pointer moves.
fn lit_displays(can_move: bool) -> io::Result<Vec<Display>> {
    let end = Instant::now() + Duration::from_secs(5);
    let mut step = 1;
    loop {
        let displays = client::displays()?.ok_or_else(|| other("another desktop came onto the screen. Try again"))?;
        let is_lit = displays.is_empty() || displays.iter().any(|display| display.width != 0);
        if is_lit || !can_move || Instant::now() > end {
            return Ok(displays);
        }
        client::move_by(step, 0)?;
        step = -step;
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn tell(display: &Display) -> bool {
    let driver = String::from_utf8_lossy(&display.driver);
    let driver = driver.trim_end_matches('\0');
    print!("Monitor {} (driver {driver}): ", connector_name(display.connector, display.connector_number));
    if display.width == 0 {
        println!("dark, so nothing was tried. Switch it on, then try again.");
        return true;
    }
    let mut pixels = Vec::new();
    let mut reader = Reader::new(display.id, driver);
    match read_twice(display, &mut reader, &mut pixels) {
        Err((err, picture)) => {
            println!("does NOT work.\n  {err}. {}", describe(&picture));
            false
        }
        Ok((picture, time)) => {
            let (width, height) = (picture.width as usize, picture.height as usize);
            println!("{width}x{height}, read in {:.1} ms. {}", time.as_secs_f64() * 1000.0, describe(&picture));
            let first = &pixels[..3];
            if pixels.chunks_exact(4).all(|pixel| &pixel[..3] == first) {
                println!("  It does NOT work if the monitor shows more than one colour: every pixel is the same.");
                return false;
            }
            if io::stdout().is_terminal() {
                println!("  It works if this looks like the monitor, only coarse:");
                print_small(&pixels, width, height);
            } else {
                println!("  It works. In a terminal, this test also shows a small picture to compare.");
            }
            true
        }
    }
}

/// The first time includes the start of the graphics driver.
fn read_twice(
    display: &Display,
    reader: &mut Reader,
    pixels: &mut Vec<u8>,
) -> Result<(Picture, Duration), (io::Error, Picture)> {
    let mut last = (Picture::default(), Duration::ZERO);
    for _ in 0..2 {
        let begin = Instant::now();
        let (picture, buffers) = client::picture(display.id, 0).map_err(|err| (err, last.0))?;
        if picture.status != OK {
            return Err((other("the monitor has gone dark"), picture));
        }
        pixels.resize(picture.width as usize * picture.height as usize * 4, 0);
        reader.picture(&picture, &buffers, pixels).map_err(|err| (err, picture))?;
        last = (picture, begin.elapsed());
    }
    Ok(last)
}

fn describe(picture: &Picture) -> String {
    let planes = &picture.planes[..picture.count as usize];
    let layers: Vec<String> = planes
        .iter()
        .map(|plane| {
            let format = plane.format.to_le_bytes().map(char::from);
            let layout = if plane.has_modifier != 0 { format!("{:#x}", plane.modifier) } else { "unknown".to_owned() };
            let turned = if plane.rotation == 1 { "" } else { ", turned" };
            format!("{} with layout {layout}{turned}", String::from_iter(format))
        })
        .collect();
    format!("Layers: {}.", layers.join("; "))
}

/// Two pixels in each letter: the upper half and the background.
fn print_small(pixels: &[u8], width: usize, height: usize) {
    const COLUMNS: usize = 72;
    let rows = (COLUMNS * height / width).clamp(2, 80) / 2 * 2;
    // The mean of a grid of points in the block.
    let color = |column: usize, row: usize| {
        const POINTS: usize = 4;
        let mut sum = [0u32; 3];
        for point in 0..POINTS * POINTS {
            let x = (column * POINTS + point % POINTS) * width / (COLUMNS * POINTS);
            let y = (row * POINTS + point / POINTS) * height / (rows * POINTS);
            let pixel = &pixels[(y * width + x) * 4..][..3];
            (0..3).for_each(|index| sum[index] += u32::from(pixel[index]));
        }
        let [blue, green, red] = sum.map(|sum| sum / (POINTS * POINTS) as u32);
        format!("{red};{green};{blue}")
    };
    for row in (0..rows).step_by(2) {
        let line: String =
            (0..COLUMNS).map(|column| format!("\x1b[38;2;{}m\x1b[48;2;{}m\u{2580}", color(column, row), color(column, row + 1))).collect();
        println!("  {line}\x1b[0m");
    }
}
