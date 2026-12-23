#include "wayland_loan.h"

#if defined(GDK_WINDOWING_WAYLAND) && defined(HAS_WAYLAND_PROTOCOLS)

#include <gdk/gdkwayland.h>
#include <algorithm>
#include <vector>

namespace wayland {
namespace {

struct Loan {
  void** object;
  void (*give_back)(void*);
  void (*on_lost)(void*);
  void* data;
};

const int kMissedTurns = 4;

GMutex mutex;
GCond has_loans;
// Both threads use these, with the mutex.
// It is never destroyed, because the thread still looks at it while the program ends.
std::vector<Loan>& loans = *new std::vector<Loan>;
guint turns = 0;
// Only the main thread uses this one.
guint pulse = 0;

gpointer watch(gpointer display) {
  guint seen = 0;
  int missed = 0;
  g_mutex_lock(&mutex);
  while (true) {
    if (loans.empty()) {
      missed = 0;
      g_cond_wait(&has_loans, &mutex);
      continue;
    }
    // It counts its own seconds, so that a computer or a program that was halted as a whole has not missed any.
    if (g_cond_wait_until(&has_loans, &mutex, g_get_monotonic_time() + G_USEC_PER_SEC)) continue;
    missed = turns == seen ? missed + 1 : 0;
    seen = turns;
    if (missed < kMissedTurns) continue;
    for (const Loan& loan : loans) {
      if (*loan.object != nullptr) loan.give_back(*loan.object);
      *loan.object = nullptr;
    }
    wl_display_flush(static_cast<wl_display*>(display));
  }
  return nullptr;
}

gboolean on_turn(gpointer /*data*/) {
  g_mutex_lock(&mutex);
  turns++;
  const auto lost = std::stable_partition(loans.begin(), loans.end(), [](const Loan& loan) { return *loan.object != nullptr; });
  const std::vector<Loan> to_tell(lost, loans.end());
  loans.erase(lost, loans.end());
  const bool goes_on = !loans.empty();
  if (!goes_on) pulse = 0;
  g_mutex_unlock(&mutex);
  for (const Loan& loan : to_tell) loan.on_lost(loan.data);
  return goes_on ? G_SOURCE_CONTINUE : G_SOURCE_REMOVE;
}

}  // namespace

void lend(void** object, void (*give_back)(void*), void (*on_lost)(void*), void* data) {
  static GThread* const watcher =
      g_thread_new("hang-watch", watch, gdk_wayland_display_get_wl_display(gdk_display_get_default()));
  (void)watcher;
  g_mutex_lock(&mutex);
  loans.push_back({object, give_back, on_lost, data});
  g_cond_signal(&has_loans);
  g_mutex_unlock(&mutex);
  if (pulse == 0) pulse = g_timeout_add_seconds(1, on_turn, nullptr);
}

void settle(void** object) {
  g_mutex_lock(&mutex);
  loans.erase(std::remove_if(loans.begin(), loans.end(), [object](const Loan& loan) { return loan.object == object; }), loans.end());
  g_mutex_unlock(&mutex);
}

}  // namespace wayland

#endif  // defined(GDK_WINDOWING_WAYLAND) && defined(HAS_WAYLAND_PROTOCOLS)
