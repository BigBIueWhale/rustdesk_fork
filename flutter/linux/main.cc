#include <dlfcn.h>
#include <malloc.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "my_application.h"

#define RUSTDESK_LIB_PATH "$ORIGIN/lib/librustdesk.so"
typedef bool (*RustDeskCoreMain)();
bool gIsConnectionManager = false;

bool flutter_rustdesk_core_main(bool* should_start_ui) {
   if (!should_start_ui) {
      fprintf(stderr, "RustDesk core UI decision output is null\n");
      return false;
   }
   void* librustdesk = dlopen(RUSTDESK_LIB_PATH, RTLD_NOW | RTLD_LOCAL);
   if (!librustdesk) {
      fprintf(stderr, "Failed to load \"%s\"\n", RUSTDESK_LIB_PATH);
      const char* error;
      if ((error = dlerror()) != nullptr) {
        fprintf(stderr, "%s\n", error);
      }
     return false;
   }
   dlerror();
   auto core_main = (RustDeskCoreMain) dlsym(librustdesk,"rustdesk_core_main");
   const char* error;
   if ((error = dlerror()) != nullptr) {
       fprintf(stderr, "Program entry \"rustdesk_core_main\" is not found: %s\n", error);
       return false;
   }
   *should_start_ui = core_main();
   return true;
}

int main(int argc, char** argv) {
  // The C library makes up to eight heaps for each processor core and keeps the
  // free end of each. Every session has new threads, which get any of them, so
  // the program would grow for a long time. It has no threads yet.
  mallopt(M_ARENA_MAX, 4);
  // The shared Rust core does not run Rust's executable startup. Broken pipes
  // must reach its I/O error handling instead of terminating this process.
  struct sigaction broken_pipe_action = {};
  broken_pipe_action.sa_handler = SIG_IGN;
  if (sigemptyset(&broken_pipe_action.sa_mask) != 0 ||
      sigaction(SIGPIPE, &broken_pipe_action, nullptr) != 0) {
    perror("Failed to initialize broken-pipe handling");
    return EXIT_FAILURE;
  }
  bool should_start_ui = false;
  if (!flutter_rustdesk_core_main(&should_start_ui)) {
      return EXIT_FAILURE;
  }
  if (!should_start_ui) {
      return EXIT_SUCCESS;
  }
  for (int i = 0; i < argc; i++) {
    if (strcmp(argv[i], "--cm") == 0) {
      gIsConnectionManager = true;
    }
  }
  g_autoptr(MyApplication) app = my_application_new();
  return g_application_run(G_APPLICATION(app), argc, argv);
}
