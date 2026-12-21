// Native checks for the libyuv functions scrap calls. See test-libyuv-port.py.
#include <limits.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

#include <functional>
#include <string>
#include <vector>

#include "libyuv/convert.h"
#include "libyuv/convert_argb.h"
#include "libyuv/convert_from_argb.h"
#include "libyuv/cpu_id.h"
#include "libyuv/planar_functions.h"
#include "libyuv/rotate_argb.h"

using namespace libyuv;

static bool fail_malloc = false;
extern "C" void* __real_malloc(size_t size);
extern "C" void* __wrap_malloc(size_t size) {
  return fail_malloc ? nullptr : __real_malloc(size);
}

static const size_t kPage = 4096;

// Rows `stride` bytes apart. The last row ends at an unmapped page, so reading
// or writing one byte past the image faults, in C and in SIMD assembly alike.
// Only pages holding rows are committed, so a stride may be gigabytes.
struct Image {
  uint8_t* map;
  uint8_t* base;
  size_t length, row, rows, stride;
  Image(size_t row_bytes, size_t row_count, size_t row_stride, uint32_t seed)
      : row(row_bytes), rows(row_count), stride(row_stride) {
    const size_t span = stride * (rows - 1) + row;
    const size_t body = (span + kPage - 1) / kPage * kPage;
    length = body + 2 * kPage;
    void* p = mmap(nullptr, length, PROT_NONE,
                   MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    if (p == MAP_FAILED) abort();
    map = static_cast<uint8_t*>(p);
    base = map + kPage + body - span;
    for (size_t y = 0; y < rows; ++y) {
      uint8_t* first = base + y * stride;
      uint8_t* page = map + (first - map) / kPage * kPage;
      if (mprotect(page, first + row - page, PROT_READ | PROT_WRITE)) abort();
    }
    for (size_t y = 0; y < rows; ++y)
      for (size_t x = 0; x < row; ++x)
        base[y * stride + x] = (seed = seed * 1103515245u + 12345u) >> 16;
  }
  ~Image() { munmap(map, length); }
  Image(const Image&) = delete;
  uint64_t digest(uint64_t h) const {
    for (size_t y = 0; y < rows; ++y)
      for (size_t x = 0; x < row; ++x)
        h = (h ^ base[y * stride + x]) * 1099511628211ull;
    return h;
  }
};

struct Plane { int row, rows; };
struct Call {
  const char* name;
  std::vector<Plane> (*src)(int w, int h);
  std::vector<Plane> (*dst)(int w, int h);
  std::function<int(uint8_t**, int*, uint8_t**, int*, int, int)> run;
};

static std::vector<Plane> argb(int w, int h) { return {{w * 4, h}}; }
static std::vector<Plane> turned(int w, int h) { return {{h * 4, w}}; }
static std::vector<Plane> rgb565(int w, int h) { return {{w * 2, h}}; }
static std::vector<Plane> i420(int w, int h) {
  return {{w, h}, {(w + 1) / 2, (h + 1) / 2}, {(w + 1) / 2, (h + 1) / 2}};
}
static std::vector<Plane> i444(int w, int h) { return {{w, h}, {w, h}, {w, h}}; }
static std::vector<Plane> nv12(int w, int h) {
  return {{w, h}, {(w + 1) / 2 * 2, (h + 1) / 2}};
}

#define YUV_TO_RGB(F) [](uint8_t** s, int* t, uint8_t** d, int* e, int w, int h) \
  { return F(s[0], t[0], s[1], t[1], s[2], t[2], d[0], e[0], w, h); }
#define RGB_TO_YUV(F) [](uint8_t** s, int* t, uint8_t** d, int* e, int w, int h) \
  { return F(s[0], t[0], d[0], e[0], d[1], e[1], d[2], e[2], w, h); }
#define RGB_TO_NV(F) [](uint8_t** s, int* t, uint8_t** d, int* e, int w, int h) \
  { return F(s[0], t[0], d[0], e[0], d[1], e[1], w, h); }
#define RGB_TO_RGB(F) [](uint8_t** s, int* t, uint8_t** d, int* e, int w, int h) \
  { return F(s[0], t[0], d[0], e[0], w, h); }
#define ROTATE(MODE) [](uint8_t** s, int* t, uint8_t** d, int* e, int w, int h) \
  { return ARGBRotate(s[0], t[0], d[0], e[0], w, h, MODE); }

static const std::vector<Call> kCalls = {
    {"I420ToARGB", i420, argb, YUV_TO_RGB(I420ToARGB)},
    {"I420ToABGR", i420, argb, YUV_TO_RGB(I420ToABGR)},
    {"I444ToARGB", i444, argb, YUV_TO_RGB(I444ToARGB)},
    {"I444ToABGR", i444, argb, YUV_TO_RGB(I444ToABGR)},
    {"ARGBToI420", argb, i420, RGB_TO_YUV(ARGBToI420)},
    {"ABGRToI420", argb, i420, RGB_TO_YUV(ABGRToI420)},
    {"RGB565ToI420", rgb565, i420, RGB_TO_YUV(RGB565ToI420)},
    {"ARGBToI444", argb, i444, RGB_TO_YUV(ARGBToI444)},
    {"ARGBToNV12", argb, nv12, RGB_TO_NV(ARGBToNV12)},
    {"ABGRToNV12", argb, nv12, RGB_TO_NV(ABGRToNV12)},
    {"RGB565ToARGB", rgb565, argb, RGB_TO_RGB(RGB565ToARGB)},
    {"ABGRToARGB", argb, argb, RGB_TO_RGB(ABGRToARGB)},
    {"ARGBMirror", argb, argb, RGB_TO_RGB(ARGBMirror)},
    {"ARGBRotate90", argb, turned, ROTATE(kRotate90)},
    {"ARGBRotate180", argb, argb, ROTATE(kRotate180)},
    {"ARGBRotate270", argb, turned, ROTATE(kRotate270)},
};

// `src_gap`/`dst_gap` replace the tight stride when nonzero.
static int invoke(const Call& c, int w, int h, int pad, int64_t src_gap,
                  int64_t dst_gap, uint64_t* digest) {
  const int rows = abs(h);
  std::vector<Image*> images;
  uint8_t *s[3] = {}, *d[3] = {};
  int st[3] = {}, dt[3] = {};
  uint32_t seed = w * 31 + rows;
  int i = 0;
  for (Plane p : c.src(w, rows)) {
    images.push_back(new Image(p.row, p.rows, src_gap ? src_gap : p.row + pad, ++seed));
    s[i] = images.back()->base; st[i++] = images.back()->stride;
  }
  const size_t outputs = images.size();
  i = 0;
  for (Plane p : c.dst(w, rows)) {
    images.push_back(new Image(p.row, p.rows, dst_gap ? dst_gap : p.row + pad, ++seed));
    d[i] = images.back()->base; dt[i++] = images.back()->stride;
  }
  const int result = c.run(s, st, d, dt, w, h);
  if (digest)
    for (size_t k = outputs; k < images.size(); ++k) *digest = images[k]->digest(*digest);
  for (Image* image : images) delete image;
  return result;
}

static const Call& find(const char* name) {
  for (const Call& c : kCalls) if (!strcmp(c.name, name)) return c;
  abort();
}

// Digest of every output byte for each function, instruction set, and shape.
static void pixels() {
  const struct { const char* name; int mask; } levels[] = {
      {"c", kCpuInitialized}, {"baseline", ~(kCpuHasAVX | kCpuHasAVX2 | kCpuHasERMS |
                                             kCpuHasAVX512BW | kCpuHasAVX512VL)},
      {"native", -1}};
  for (const auto& level : levels) {
    MaskCpuFlags(level.mask);
    for (const Call& c : kCalls) {
      uint64_t digest = 1469598103934665603ull;
      int cases = 0;
      for (int w = 1; w <= 132; ++w)
        for (int h : {1, 2, 3, 8, 9, -1, -2, -5})
          for (int pad : {0, 4, 64}) {
            if (invoke(c, w, h, pad, 0, 0, &digest)) abort();
            ++cases;
          }
      printf("pixels %s %s cases=%d digest=%016llx\n", c.name, level.name, cases,
             static_cast<unsigned long long>(digest));
    }
  }
}

int main(int argc, char** argv) {
  const std::string mode = argc > 1 ? argv[1] : "";
  if (mode == "pixels" && argc == 2) { pixels(); return 0; }
  if (argc != 3) return 90;
  const Call& c = find(argv[2]);
  uint64_t digest = 0;
  int result;
  if (mode == "far-source") result = invoke(c, 4, 13, 0, 1 << 30, 0, &digest);
  else if (mode == "far-target") result = invoke(c, 4, 13, 0, 0, 1 << 30, &digest);
  else if (mode == "far-flip") result = invoke(c, 4, -13, 0, 1 << 30, 1 << 30, &digest);
  else if (mode == "no-memory") { fail_malloc = true; result = invoke(c, 33, 4, 0, 0, 0, nullptr); }
  else if (mode == "wide" || mode == "low") {
    // Refused before any access, so one row of each plane is enough.
    std::vector<uint8_t> row(4096);
    uint8_t* p[3] = {row.data(), row.data(), row.data()};
    int stride[3] = {0, 0, 0};
    result = mode == "wide" ? c.run(p, stride, p, stride, INT_MAX, 1)
                            : c.run(p, stride, p, stride, 1, INT_MIN);
  } else if (mode == "coalesce") {
    // 3 x 178956971 is 536870913 pixels: 4 bytes each no longer fits int.
    // One 3 MiB memory file repeats through both views, so 4 GiB costs 6 MiB.
    const int w = 3, h = 178956971;
    const size_t tile = 3 << 20, size = size_t{12} * h;
    uint8_t* view[2];
    for (int k = 0; k < 2; ++k) {
      const int fd = memfd_create("tile", 0);
      if (fd < 0 || ftruncate(fd, tile)) abort();
      view[k] = static_cast<uint8_t*>(mmap(nullptr, size + tile, PROT_NONE,
          MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0));
      for (size_t at = 0; at < size; at += tile)
        if (mmap(view[k] + at, tile, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED,
                 fd, 0) == MAP_FAILED) abort();
    }
    uint8_t* s[1] = {view[0]}; uint8_t* d[1] = {view[1]};
    int stride[1] = {w * 4};
    result = c.run(s, stride, d, stride, w, h);
  } else return 91;
  printf("%s %s result=%d digest=%016llx\n", mode.c_str(), c.name, result,
         static_cast<unsigned long long>(digest));
  return 0;
}
