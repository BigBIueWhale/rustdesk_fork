vcpkg_check_linkage(ONLY_STATIC_LIBRARY)

if("$ENV{RUSTDESK_VCPKG_DISTFILES_DIR}" STREQUAL "")
    message(FATAL_ERROR "RUSTDESK_VCPKG_DISTFILES_DIR is required: it holds the pinned source archive")
endif()
file(TO_CMAKE_PATH "$ENV{RUSTDESK_VCPKG_DISTFILES_DIR}" DISTFILES_DIR)
if(CMAKE_HOST_WIN32)
    set(DISTFILES_DIR "/${DISTFILES_DIR}")
endif()

# The publisher's release archive. It contains the generated configure script, so the builders need no autotools.
vcpkg_download_distfile(ARCHIVE
    URLS "file://${DISTFILES_DIR}/libsodium-${VERSION}.tar.gz"
    FILENAME "libsodium-${VERSION}.tar.gz"
    SHA512 8f392de781f09578d9a32000a4198e8d199ab910743017af3b3c5cae8053f745bcc885a9417fcaffb03b832400d829aef3a93c065bbb77b92598d882b6dcf187
)
vcpkg_extract_source_archive(SOURCE_PATH ARCHIVE "${ARCHIVE}")

if(VCPKG_TARGET_IS_WINDOWS)
    vcpkg_msbuild_install(
        SOURCE_PATH "${SOURCE_PATH}"
        PROJECT_SUBPATH builds/msvc/vs2022/libsodium/libsodium.vcxproj
        RELEASE_CONFIGURATION ReleaseLIB
        DEBUG_CONFIGURATION DebugLIB
    )
    file(INSTALL "${SOURCE_PATH}/src/libsodium/include/sodium.h" "${SOURCE_PATH}/src/libsodium/include/sodium"
        DESTINATION "${CURRENT_PACKAGES_DIR}/include"
        PATTERN "version.h.in" EXCLUDE
    )
    file(INSTALL "${SOURCE_PATH}/builds/msvc/version.h" DESTINATION "${CURRENT_PACKAGES_DIR}/include/sodium")
else()
    # Position-independent code comes from the toolchain. libsodium's own -fPIE would override it.
    vcpkg_configure_make(SOURCE_PATH "${SOURCE_PATH}" OPTIONS --disable-pie)
    if(VCPKG_TARGET_IS_LINUX)
        # The builder can run this target, so check the library that this compiler produced.
        vcpkg_build_make(BUILD_TARGET check LOGFILE_ROOT check)
    endif()
    vcpkg_install_make()
    vcpkg_fixup_pkgconfig()
    file(REMOVE_RECURSE "${CURRENT_PACKAGES_DIR}/debug/include" "${CURRENT_PACKAGES_DIR}/debug/share")
endif()

vcpkg_install_copyright(FILE_LIST "${SOURCE_PATH}/LICENSE")
