#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>
#include <tchar.h>
#include <windows.h>

#include <algorithm>
#include <iostream>
#include <string>
#include <vector>

#include "win32_desktop.h"
#include "flutter_window.h"
#include "utils.h"

typedef char** (*FUNC_RUSTDESK_CORE_MAIN)(int*);
typedef void (*FUNC_RUSTDESK_FREE_ARGS)( char**, int);
typedef int (*FUNC_RUSTDESK_GET_APP_NAME)(wchar_t*, int);
typedef bool (*FUNC_RUSTDESK_SEND_URL_SCHEME)(const char*);
/// Note: `--server`, `--service` are already handled in [core_main.rs].
const std::vector<std::string> parameters_white_list = {"--cm", "--administrator-window"};

const wchar_t* getWindowClassName();

namespace {

// These sources also give the program inside rustdesk-viewer.exe (libs/portable/src/viewer_starter.rs). It begins at
// another place in the library, and that is the only way there.
#ifdef RUSTDESK_VIEWER_FILE
constexpr bool kIsViewerFile = true;
constexpr char kCoreMain[] = "rustdesk_viewer_main_args";
#else
constexpr bool kIsViewerFile = false;
constexpr char kCoreMain[] = "rustdesk_core_main_args";
#endif

std::wstring GetExecutableDirectory() {
  std::vector<wchar_t> module_path(MAX_PATH);
  for (;;) {
    DWORD copied = GetModuleFileNameW(nullptr, module_path.data(),
                                      static_cast<DWORD>(module_path.size()));
    if (copied == 0) {
      return L"";
    }
    if (copied < module_path.size()) {
      std::wstring path(module_path.data(), copied);
      size_t separator = path.find_last_of(L"\\/");
      if (separator == std::wstring::npos) {
        return L"";
      }
      return path.substr(0, separator);
    }
    if (module_path.size() >= 32768) {
      return L"";
    }
    module_path.resize(std::min<size_t>(module_path.size() * 2, 32768));
  }
}

/// The main window of another process, if there is one. Each copy of the viewer in a single file is on its own.
HWND FindOtherInstance(const std::wstring& app_name) {
  if constexpr (kIsViewerFile) {
    return nullptr;
  } else {
    return ::FindWindowW(getWindowClassName(), app_name.c_str());
  }
}

HINSTANCE LoadRustDeskCoreModule() {
  std::wstring directory = GetExecutableDirectory();
  if (directory.empty()) {
    return nullptr;
  }
  std::wstring dll_path = directory + L"\\librustdesk.dll";
  return LoadLibraryExW(
      dll_path.c_str(), nullptr,
      LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_APPLICATION_DIR |
          LOAD_LIBRARY_SEARCH_SYSTEM32);
}

}

int APIENTRY wWinMain(_In_ HINSTANCE instance, _In_opt_ HINSTANCE prev,
                      _In_ wchar_t *command_line, _In_ int show_command)
{
  HINSTANCE hInstance = LoadRustDeskCoreModule();
  if (!hInstance)
  {
    std::cout << "Failed to load librustdesk.dll." << std::endl;
    return EXIT_FAILURE;
  }
  FUNC_RUSTDESK_CORE_MAIN rustdesk_core_main =
      (FUNC_RUSTDESK_CORE_MAIN)GetProcAddress(hInstance, kCoreMain);
  if (!rustdesk_core_main)
  {
    std::cout << "Failed to get rustdesk_core_main." << std::endl;
    return EXIT_FAILURE;
  }
  FUNC_RUSTDESK_FREE_ARGS free_c_args =
      (FUNC_RUSTDESK_FREE_ARGS)GetProcAddress(hInstance, "free_c_args");
  if (!free_c_args)
  {
    std::cout << "Failed to get free_c_args." << std::endl;
    return EXIT_FAILURE;
  }
  std::vector<std::string> command_line_arguments =
      GetCommandLineArguments();
  // Remove possible trailing whitespace from command line arguments
  for (auto& argument : command_line_arguments) {
    argument.erase(argument.find_last_not_of(" \n\r\t"));
  }

  int args_len = 0;
  char** c_args = rustdesk_core_main(&args_len);
  if (!c_args)
  {
    std::string args_str = "";
    for (const auto& argument : command_line_arguments) {
      args_str += (argument + " ");
    }
    // std::cout << "RustDesk [" << args_str << "], core returns false, exiting without launching Flutter app." << std::endl;
    return EXIT_SUCCESS;
  }
  std::vector<std::string> rust_args(c_args, c_args + args_len);
  free_c_args(c_args, args_len);
  if constexpr (kIsViewerFile) {
    // Only what the library has let through.
    command_line_arguments.clear();
  }

  std::wstring app_name = L"RustDesk";
  FUNC_RUSTDESK_GET_APP_NAME get_rustdesk_app_name = (FUNC_RUSTDESK_GET_APP_NAME)GetProcAddress(hInstance, "get_rustdesk_app_name");
  if (get_rustdesk_app_name) {
    wchar_t app_name_buffer[512] = {0};
    if (get_rustdesk_app_name(app_name_buffer, 512) == 0) {
      app_name = std::wstring(app_name_buffer);
    }
  }
  FUNC_RUSTDESK_SEND_URL_SCHEME send_rustdesk_url_scheme =
      (FUNC_RUSTDESK_SEND_URL_SCHEME)GetProcAddress(hInstance, "rustdesk_send_url_scheme");

  // Uri links dispatch
  HWND hwnd = FindOtherInstance(app_name);
  if (hwnd != NULL) {
    // Allow multiple flutter instances when being executed by parameters
    // contained in whitelists.
    bool allow_multiple_instances = false;
    for (auto& whitelist_param : parameters_white_list) {
      allow_multiple_instances =
          allow_multiple_instances ||
          std::find(command_line_arguments.begin(),
                    command_line_arguments.end(),
                    whitelist_param) != command_line_arguments.end();
    }
    if (!allow_multiple_instances && !command_line_arguments.empty() &&
        send_rustdesk_url_scheme) {
      for (const auto& argument : command_line_arguments) {
        if (send_rustdesk_url_scheme(argument.c_str())) {
          return EXIT_FAILURE;
        }
      }
    }
    if (!allow_multiple_instances && command_line_arguments.empty()) {
      // Not called with arguments, or just open the app shortcut on desktop.
      // So we just show the main window instead.
      ::ShowWindow(hwnd, SW_NORMAL);
      ::SetForegroundWindow(hwnd);
      return EXIT_FAILURE;
    }
  }

  // Attach to console when present (e.g., 'flutter run') or create a
  // new console when running with a debugger.
  if (!::AttachConsole(ATTACH_PARENT_PROCESS) && ::IsDebuggerPresent())
  {
    CreateAndAttachConsole();
  }

  // Initialize COM, so that it is available for use in the library and/or
  // plugins.
  ::CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);

  flutter::DartProject project(L"data");
  // R-F5: the engine's default renderer changed; the remote picture keeps the one that is in use until
  // a pixel test on Windows has passed with the new one.
  project.set_impeller_switch(flutter::ImpellerSwitch::Disabled);
  // connection manager hide icon from taskbar
  bool is_cm_page = false;
  auto cmParam = std::string("--cm");
  if (!command_line_arguments.empty() && command_line_arguments.front().compare(0, cmParam.size(), cmParam.c_str()) == 0) {
    is_cm_page = true;
  }
  const bool is_administrator_window =
      !command_line_arguments.empty() && command_line_arguments.front() == "--administrator-window";
  command_line_arguments.insert(command_line_arguments.end(), rust_args.begin(), rust_args.end());
  project.set_dart_entrypoint_arguments(std::move(command_line_arguments));

  FlutterWindow window(project);

  // Get primary monitor's work area.
  Win32Window::Point workarea_origin(0, 0);
  Win32Window::Size workarea_size(0, 0);

  Win32Desktop::GetWorkArea(workarea_origin, workarea_size);

  // Compute window bounds for default main window position: (10, 10) x(800, 600)
  Win32Window::Point relative_origin(10, 10);

  Win32Window::Point origin(workarea_origin.x + relative_origin.x, workarea_origin.y + relative_origin.y);
  Win32Window::Size size(800u, 600u);

  // Fit the window to the monitor's work area.
  Win32Desktop::FitToWorkArea(origin, size);

  std::wstring window_title;
  if (is_cm_page) {
    window_title = app_name + L" - Connection Manager";
  } else if (is_administrator_window) {
    // Not the name alone, by which other starts find the main window.
    window_title = app_name + L" - Administrator";
  } else {
    window_title = app_name;
  }
  if (!window.CreateAndShow(window_title, origin, size, !is_cm_page)) {
      return EXIT_FAILURE;
  }
  window.SetQuitOnClose(true);

  ::MSG msg;
  while (::GetMessage(&msg, nullptr, 0, 0))
  {
    ::TranslateMessage(&msg);
    ::DispatchMessage(&msg);
  }

  ::CoUninitialize();
  return EXIT_SUCCESS;
}
