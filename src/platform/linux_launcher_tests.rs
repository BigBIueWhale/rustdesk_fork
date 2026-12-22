//! `flutter/linux/main.cc`, the program that loads our library on Linux, here with a small library in its place.

use std::{path::Path, process::Command};

const LIBRARY: &str = r#"
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <unistd.h>

/* Even a constructor of the library, which runs before all of our code, may write to a closed pipe. */
__attribute__((constructor)) static void write_to_closed_pipe(void) {
  const char *how = getenv("WRITE");
  int pair[2];
  char byte = 'x';
  struct iovec part = {&byte, 1};
  if (strcmp(how, "nothing") == 0) return;
  if (strcmp(how, "pipe") == 0 ? pipe(pair) : socketpair(AF_UNIX, SOCK_STREAM, 0, pair)) _exit(80);
  close(pair[0]);
  if ((strcmp(how, "vector") == 0 ? writev(pair[1], &part, 1) : write(pair[1], &byte, 1)) != -1 || errno != EPIPE) _exit(81);
}

_Bool rustdesk_core_main(void) { return 0; }
"#;
const WINDOW: &str = r#"
#include "my_application.h"
#include <stdlib.h>
MyApplication* my_application_new() { abort(); }
"#;

#[test]
fn the_launcher_outlives_a_closed_pipe() {
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("flutter/linux");
    let place = std::env::temp_dir().join(format!("launcher-{}", std::process::id()));
    std::fs::create_dir_all(place.join("lib")).unwrap();
    std::fs::write(place.join("library.c"), LIBRARY).unwrap();
    std::fs::write(place.join("window.cc"), WINDOW).unwrap();
    let status = Command::new("sh")
        .args(["-euc", r#"cc -Wall -Werror -fPIC -shared library.c -o lib/librustdesk.so
            c++ -std=c++14 -Wall -Werror -I"$0" "$0/main.cc" window.cc -o launcher -ldl $(pkg-config --cflags --libs gtk+-3.0)"#])
        .arg(sources)
        .current_dir(&place)
        .status()
        .unwrap();
    assert!(status.success(), "the launcher does not compile");
    for write in ["nothing", "pipe", "socket", "vector"] {
        let status = Command::new(place.join("launcher"))
            .env("WRITE", write)
            .status()
            .unwrap();
        assert!(status.success(), "{write}: {status}");
    }
    std::fs::remove_dir_all(place).unwrap();
}
