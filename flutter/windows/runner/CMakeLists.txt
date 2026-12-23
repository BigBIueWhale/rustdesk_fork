cmake_minimum_required(VERSION 3.14)
project(runner LANGUAGES CXX)

# Windows Installer does not replace a file that has the same version. So the last number contains the release of the
# fork, like the version of the package.
set(FORK_VERSION_FILE "${CMAKE_SOURCE_DIR}/../../FORK_VERSION")
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${FORK_VERSION_FILE}")
file(STRINGS "${FORK_VERSION_FILE}" FORK_VERSION)
string(REGEX REPLACE "^.*-hardened\\." "" FORK_RELEASE "${FORK_VERSION}")
math(EXPR FILE_VERSION_BUILD "${FLUTTER_VERSION_PATCH} * 1000 + ${FORK_RELEASE}")

# The application target, and the same once more as the program inside rustdesk-viewer.exe. To change its name, change
# BINARY_NAME in the top-level CMakeLists.txt, not the value here, or `flutter run` will no longer work.
#
# Any new source files that you add to the application should be added here.
foreach(PROGRAM ${BINARY_NAME} ${VIEWER_NAME})
  add_executable(${PROGRAM} WIN32
    "flutter_window.cpp"
    "main.cpp"
    "utils.cpp"
    "win32_desktop.cpp"
    "win32_window.cpp"
    "${FLUTTER_MANAGED_DIR}/generated_plugin_registrant.cc"
    "Runner.rc"
    "runner.exe.manifest"
  )

  # Apply the standard set of build settings. This can be removed for applications
  # that need different build settings.
  apply_standard_settings(${PROGRAM})

  # Add preprocessor definitions for the build version.
  target_compile_definitions(${PROGRAM} PRIVATE "FLUTTER_VERSION=\"${FLUTTER_VERSION}\"")
  target_compile_definitions(${PROGRAM} PRIVATE "FLUTTER_VERSION_MAJOR=${FLUTTER_VERSION_MAJOR}")
  target_compile_definitions(${PROGRAM} PRIVATE "FLUTTER_VERSION_MINOR=${FLUTTER_VERSION_MINOR}")
  target_compile_definitions(${PROGRAM} PRIVATE "FLUTTER_VERSION_PATCH=${FLUTTER_VERSION_PATCH}")
  target_compile_definitions(${PROGRAM} PRIVATE "FLUTTER_VERSION_BUILD=${FILE_VERSION_BUILD}")

  # Disable Windows macros that collide with C++ standard library functions.
  target_compile_definitions(${PROGRAM} PRIVATE "NOMINMAX")

  # Add dependency libraries and include directories. Add any application-specific
  # dependencies here.
  target_link_libraries(${PROGRAM} PRIVATE flutter flutter_wrapper_app)
  target_include_directories(${PROGRAM} PRIVATE "${CMAKE_SOURCE_DIR}")

  # Run the Flutter tool portions of the build. This must not be removed.
  add_dependencies(${PROGRAM} flutter_assemble)
endforeach()

# Not beside the application, whose folder goes into the installer as it is.
target_compile_definitions(${VIEWER_NAME} PRIVATE "RUSTDESK_VIEWER_FILE")
set_target_properties(${VIEWER_NAME} PROPERTIES RUNTIME_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/viewer")
