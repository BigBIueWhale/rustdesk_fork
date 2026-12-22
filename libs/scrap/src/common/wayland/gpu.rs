//! Buffers in the layout of a graphics card, turned into a plain picture by that card.
//!
//! The libraries of the system for this (EGL and OpenGL ES) are loaded when they are needed first. They
//! work with the rights of the user, as in every program with a window.

use super::read::unsupported;
use hbb_common::libc::{c_char, c_int, c_void, dlopen, dlsym, RTLD_LOCAL, RTLD_NOW};
use rustdesk_screen::{Picture, Plane};
use std::{
    ffi::CStr,
    io,
    os::fd::{AsRawFd as _, OwnedFd},
    ptr::{null, null_mut},
};

type Handle = *mut c_void;

macro_rules! functions {
    ($($name:ident: fn($($kind:ty),*) $(-> $result:ty)?;)*) => {
        #[allow(non_snake_case)]
        struct Functions { $($name: unsafe extern "C" fn($($kind),*) $(-> $result)?,)* }

        impl Functions {
            fn load() -> io::Result<Self> {
                // SAFETY: a library of the system. It stays loaded.
                let library = unsafe { dlopen(b"libEGL.so.1\0".as_ptr().cast(), RTLD_NOW | RTLD_LOCAL) };
                if library.is_null() {
                    return Err(unsupported("the system has no EGL library"));
                }
                let find = unsafe { dlsym(library, b"eglGetProcAddress\0".as_ptr().cast()) };
                if find.is_null() {
                    return Err(unsupported("the EGL library is incomplete"));
                }
                let find: unsafe extern "C" fn(*const c_char) -> Handle = unsafe { std::mem::transmute(find) };
                Ok(Self { $($name: {
                    let name = concat!(stringify!($name), "\0").as_ptr().cast();
                    // Older versions find only extensions with the first way.
                    let function = match unsafe { dlsym(library, name) } {
                        function if function.is_null() => unsafe { find(name) },
                        function => function,
                    };
                    if function.is_null() {
                        return Err(unsupported(concat!("the graphics driver has no ", stringify!($name))));
                    }
                    // SAFETY: the types are those of the specifications.
                    unsafe { std::mem::transmute(function) }
                },)* })
            }
        }
    };
}

functions! {
    eglQueryDevicesEXT: fn(c_int, *mut Handle, *mut c_int) -> u32;
    eglQueryDeviceStringEXT: fn(Handle, c_int) -> *const c_char;
    eglGetPlatformDisplayEXT: fn(u32, Handle, *const c_int) -> Handle;
    eglInitialize: fn(Handle, *mut c_int, *mut c_int) -> u32;
    eglTerminate: fn(Handle) -> u32;
    eglBindAPI: fn(u32) -> u32;
    eglCreateContext: fn(Handle, Handle, Handle, *const c_int) -> Handle;
    eglDestroyContext: fn(Handle, Handle) -> u32;
    eglMakeCurrent: fn(Handle, Handle, Handle, Handle) -> u32;
    eglCreateImageKHR: fn(Handle, Handle, u32, Handle, *const c_int) -> Handle;
    eglDestroyImageKHR: fn(Handle, Handle) -> u32;
    eglGetError: fn() -> c_int;
    glEGLImageTargetTexture2DOES: fn(u32, Handle);
    glGetString: fn(u32) -> *const c_char;
    glGetError: fn() -> u32;
    glGenTextures: fn(c_int, *mut u32);
    glDeleteTextures: fn(c_int, *const u32);
    glBindTexture: fn(u32, u32);
    glTexParameteri: fn(u32, u32, c_int);
    glTexImage2D: fn(u32, c_int, c_int, c_int, c_int, c_int, u32, u32, *const c_void);
    glGenFramebuffers: fn(c_int, *mut u32);
    glBindFramebuffer: fn(u32, u32);
    glFramebufferTexture2D: fn(u32, u32, u32, u32, c_int);
    glCheckFramebufferStatus: fn(u32) -> u32;
    glViewport: fn(c_int, c_int, c_int, c_int);
    glClearColor: fn(f32, f32, f32, f32);
    glClear: fn(u32);
    glEnable: fn(u32);
    glDisable: fn(u32);
    glBlendFunc: fn(u32, u32);
    glCreateShader: fn(u32) -> u32;
    glShaderSource: fn(u32, c_int, *const *const c_char, *const c_int);
    glCompileShader: fn(u32);
    glCreateProgram: fn() -> u32;
    glAttachShader: fn(u32, u32);
    glBindAttribLocation: fn(u32, u32, *const c_char);
    glLinkProgram: fn(u32);
    glGetProgramiv: fn(u32, u32, *mut c_int);
    glUseProgram: fn(u32);
    glGetUniformLocation: fn(u32, *const c_char) -> c_int;
    glUniform1f: fn(c_int, f32);
    glVertexAttribPointer: fn(u32, c_int, u32, u8, c_int, *const c_void);
    glEnableVertexAttribArray: fn(u32);
    glDrawArrays: fn(u32, c_int, c_int);
    glPixelStorei: fn(u32, c_int);
    glReadPixels: fn(c_int, c_int, c_int, c_int, u32, u32, *mut c_void);
}

const EGL_NONE: c_int = 0x3038;
const EGL_PLATFORM_DEVICE: u32 = 0x313f;
const EGL_DRM_DEVICE_FILE: c_int = 0x3233;
const EGL_OPENGL_ES_API: u32 = 0x30a0;
const EGL_CONTEXT_CLIENT_VERSION: c_int = 0x3098;
const EGL_LINUX_DMA_BUF: u32 = 0x3270;
const EGL_WIDTH: c_int = 0x3057;
const EGL_HEIGHT: c_int = 0x3056;
const EGL_FORMAT: c_int = 0x3271;
/// Descriptor, offset, pitch, and the lower half of the modifier, for each part of a buffer.
const EGL_PARTS: [[c_int; 4]; 4] = [
    [0x3272, 0x3273, 0x3274, 0x3443],
    [0x3275, 0x3276, 0x3277, 0x3445],
    [0x3278, 0x3279, 0x327a, 0x3447],
    [0x3440, 0x3441, 0x3442, 0x3449],
];
const GL_RENDERER: u32 = 0x1f01;
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_TEXTURE_EXTERNAL: u32 = 0x8d65;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_FLOAT: u32 = 0x1406;
const GL_FRAMEBUFFER: u32 = 0x8d40;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8cd5;
const GL_COLOR_ATTACHMENT0: u32 = 0x8ce0;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_BLEND: u32 = 0x0be2;
const GL_ONE: u32 = 1;
const GL_ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
const GL_TRIANGLE_STRIP: u32 = 5;
const GL_LINK_STATUS: u32 = 0x8b82;
const GL_PACK_ALIGNMENT: u32 = 0x0d05;
/// Minifying and magnifying filter, wrapping in both directions.
const GL_PARAMETERS: [(u32, c_int); 4] = [
    (0x2801, 0x2601),
    (0x2800, 0x2601),
    (0x2802, 0x812f),
    (0x2803, 0x812f),
];

const VERTEX: &str = "attribute vec2 place; attribute vec2 source; varying vec2 at;
void main() { gl_Position = vec4(place, 0.0, 1.0); at = source; }";
/// Our pictures begin with blue.
const FRAGMENT: &str = "#extension GL_OES_EGL_image_external : require
precision mediump float; varying highp vec2 at; uniform samplerExternalOES image; uniform float alpha;
void main() { gl_FragColor = texture2D(image, at).bgra * alpha; }";

pub struct Gpu {
    functions: Functions,
    display: Handle,
    context: Handle,
    /// A picture of this size is drawn into this texture.
    target: (u32, (u32, u32)),
    alpha: c_int,
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: both were made by `open` and are not used any more.
        unsafe {
            (self.functions.eglMakeCurrent)(self.display, null_mut(), null_mut(), null_mut());
            if !self.context.is_null() {
                (self.functions.eglDestroyContext)(self.display, self.context);
            }
            (self.functions.eglTerminate)(self.display);
        }
    }
}

impl Gpu {
    /// The card that shows the picture, or else another one that may understand its buffers.
    pub fn open(card: u32) -> io::Result<Self> {
        let functions = Functions::load()?;
        let mut devices = [null_mut(); 16];
        let mut count = 0;
        // SAFETY: at most as many as there is room for.
        if unsafe {
            (functions.eglQueryDevicesEXT)(devices.len() as c_int, devices.as_mut_ptr(), &mut count)
        } == 0
        {
            return Err(unsupported("the graphics driver lists no cards"));
        }
        let path = format!("/dev/dri/card{card}");
        let file = |device: &Handle| {
            // SAFETY: a text of the library, or nothing.
            let file = unsafe { (functions.eglQueryDeviceStringEXT)(*device, EGL_DRM_DEVICE_FILE) };
            (!file.is_null()).then(|| {
                unsafe { CStr::from_ptr(file) }
                    .to_string_lossy()
                    .into_owned()
            })
        };
        let mut devices: Vec<Handle> = devices[..count.clamp(0, 16) as usize].to_vec();
        // One without a file computes on the processor.
        devices.retain(|device| file(device).is_some());
        devices.sort_by_key(|device| file(device).as_ref() != Some(&path));
        drop(functions);
        let mut result = Err(unsupported("no graphics driver for this card"));
        for device in devices {
            result = Self::open_device(device);
            if result.is_ok() {
                break;
            }
        }
        result
    }

    fn open_device(device: Handle) -> io::Result<Self> {
        let functions = Functions::load()?;
        // SAFETY: as the specifications ask for. Each step uses only what the one before has returned.
        unsafe {
            let display = (functions.eglGetPlatformDisplayEXT)(EGL_PLATFORM_DEVICE, device, null());
            if display.is_null() || (functions.eglInitialize)(display, null_mut(), null_mut()) == 0
            {
                return Err(functions.egl_error("opening the card"));
            }
            let mut gpu = Self {
                functions,
                display,
                context: null_mut(),
                target: (0, (0, 0)),
                alpha: 0,
            };
            (gpu.functions.eglBindAPI)(EGL_OPENGL_ES_API);
            let version = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
            gpu.context =
                (gpu.functions.eglCreateContext)(display, null_mut(), null_mut(), version.as_ptr());
            gpu.make_current()?;
            let renderer = (gpu.functions.glGetString)(GL_RENDERER);
            if !renderer.is_null() {
                let renderer = CStr::from_ptr(renderer).to_string_lossy().to_lowercase();
                if ["llvmpipe", "softpipe", "swrast"]
                    .iter()
                    .any(|name| renderer.contains(name))
                {
                    return Err(unsupported("the graphics driver computes on the processor"));
                }
            }
            gpu.prepare()?;
            Ok(gpu)
        }
    }

    fn make_current(&self) -> io::Result<()> {
        if self.context.is_null()
            || unsafe {
                (self.functions.eglMakeCurrent)(self.display, null_mut(), null_mut(), self.context)
            } == 0
        {
            return Err(self.functions.egl_error("using the card"));
        }
        Ok(())
    }

    unsafe fn prepare(&mut self) -> io::Result<()> {
        let gl = &self.functions;
        let program = (gl.glCreateProgram)();
        for (kind, text) in [(0x8b31, VERTEX), (0x8b30, FRAGMENT)] {
            let shader = (gl.glCreateShader)(kind);
            (gl.glShaderSource)(shader, 1, &text.as_ptr().cast(), &(text.len() as c_int));
            (gl.glCompileShader)(shader);
            (gl.glAttachShader)(program, shader);
        }
        (gl.glBindAttribLocation)(program, 0, b"place\0".as_ptr().cast());
        (gl.glBindAttribLocation)(program, 1, b"source\0".as_ptr().cast());
        (gl.glLinkProgram)(program);
        let mut linked = 0;
        (gl.glGetProgramiv)(program, GL_LINK_STATUS, &mut linked);
        if linked == 0 {
            return Err(unsupported(
                "the graphics driver cannot read foreign buffers",
            ));
        }
        (gl.glUseProgram)(program);
        self.alpha = (gl.glGetUniformLocation)(program, b"alpha\0".as_ptr().cast());
        (gl.glEnableVertexAttribArray)(0);
        (gl.glEnableVertexAttribArray)(1);
        (gl.glPixelStorei)(GL_PACK_ALIGNMENT, 1);
        (gl.glClearColor)(0.0, 0.0, 0.0, 1.0);
        (gl.glBlendFunc)(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
        let mut frame = 0;
        (gl.glGenFramebuffers)(1, &mut frame);
        (gl.glBindFramebuffer)(GL_FRAMEBUFFER, frame);
        Ok(())
    }

    unsafe fn resize(&mut self, size: (u32, u32)) -> io::Result<()> {
        if self.target.1 == size {
            return Ok(());
        }
        let gl = &self.functions;
        (gl.glDeleteTextures)(1, &self.target.0);
        self.target = (0, (0, 0));
        let mut texture = 0;
        (gl.glGenTextures)(1, &mut texture);
        (gl.glBindTexture)(GL_TEXTURE_2D, texture);
        let (width, height) = (size.0 as c_int, size.1 as c_int);
        (gl.glTexImage2D)(
            GL_TEXTURE_2D,
            0,
            GL_RGBA as c_int,
            width,
            height,
            0,
            GL_RGBA,
            GL_UNSIGNED_BYTE,
            null(),
        );
        (gl.glFramebufferTexture2D)(
            GL_FRAMEBUFFER,
            GL_COLOR_ATTACHMENT0,
            GL_TEXTURE_2D,
            texture,
            0,
        );
        self.target.0 = texture;
        if (gl.glCheckFramebufferStatus)(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE {
            return Err(unsupported(
                "the graphics card cannot draw a picture of this size",
            ));
        }
        (gl.glViewport)(0, 0, width, height);
        self.target.1 = size;
        Ok(())
    }

    /// `target` has 4 bytes for each pixel of the monitor.
    pub fn picture(
        &mut self,
        picture: &Picture,
        buffers: &[OwnedFd],
        target: &mut [u8],
    ) -> io::Result<()> {
        let size = (picture.width, picture.height);
        if target.len() as u64 != u64::from(size.0) * u64::from(size.1) * 4 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.make_current()?;
        // SAFETY: the context is current, and `target` has the size that is read.
        unsafe {
            self.resize(size)?;
            (self.functions.glDisable)(GL_BLEND);
            (self.functions.glClear)(GL_COLOR_BUFFER_BIT);
            for (index, plane) in picture.planes[..picture.count as usize].iter().enumerate() {
                if index == 1 {
                    (self.functions.glEnable)(GL_BLEND);
                }
                self.draw(plane, buffers, size)?;
            }
            let (width, height) = (size.0 as c_int, size.1 as c_int);
            (self.functions.glReadPixels)(
                0,
                0,
                width,
                height,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                target.as_mut_ptr().cast(),
            );
            match (self.functions.glGetError)() {
                0 => Ok(()),
                error => Err(unsupported(&format!(
                    "the graphics driver reports error {error:#x}"
                ))),
            }
        }
    }

    unsafe fn draw(&self, plane: &Plane, buffers: &[OwnedFd], size: (u32, u32)) -> io::Result<()> {
        let mut attributes = vec![
            EGL_WIDTH,
            plane.buffer_width as c_int,
            EGL_HEIGHT,
            plane.buffer_height as c_int,
            EGL_FORMAT,
            plane.format as c_int,
        ];
        for part in 0..plane.parts as usize {
            let [descriptor, offset, pitch, modifier] = EGL_PARTS[part];
            let buffer = &buffers[plane.descriptor[part] as usize];
            attributes.extend([
                descriptor,
                buffer.as_raw_fd(),
                offset,
                plane.offset[part] as c_int,
                pitch,
                plane.pitch[part] as c_int,
            ]);
            if plane.has_modifier != 0 {
                attributes.extend([
                    modifier,
                    plane.modifier as c_int,
                    modifier + 1,
                    (plane.modifier >> 32) as c_int,
                ]);
            }
        }
        attributes.push(EGL_NONE);
        let egl = &self.functions;
        let image = (egl.eglCreateImageKHR)(
            self.display,
            null_mut(),
            EGL_LINUX_DMA_BUF,
            null_mut(),
            attributes.as_ptr(),
        );
        if image.is_null() {
            return Err(egl.egl_error("taking the buffer over"));
        }
        let mut texture = 0;
        (egl.glGenTextures)(1, &mut texture);
        (egl.glBindTexture)(GL_TEXTURE_EXTERNAL, texture);
        for (name, value) in GL_PARAMETERS {
            (egl.glTexParameteri)(GL_TEXTURE_EXTERNAL, name, value);
        }
        (egl.glEGLImageTargetTexture2DOES)(GL_TEXTURE_EXTERNAL, image);
        let corners = corners(plane, size);
        // Two numbers for the place and two for the source, for each corner.
        let step = 4 * std::mem::size_of::<f32>() as c_int;
        (egl.glVertexAttribPointer)(0, 2, GL_FLOAT, 0, step, corners.as_ptr().cast());
        (egl.glVertexAttribPointer)(
            1,
            2,
            GL_FLOAT,
            0,
            step,
            corners.as_ptr().cast::<f32>().add(2).cast(),
        );
        (egl.glUniform1f)(self.alpha, plane.alpha.min(0xffff) as f32 / 65535.0);
        (egl.glDrawArrays)(GL_TRIANGLE_STRIP, 0, 4);
        (egl.glDeleteTextures)(1, &texture);
        (egl.eglDestroyImageKHR)(self.display, image);
        Ok(())
    }
}

impl Functions {
    fn egl_error(&self, what: &str) -> io::Error {
        unsupported(&format!("{what} failed with error {:#x}", unsafe {
            (self.eglGetError)()
        }))
    }
}

/// Where the corners of a plane are on the monitor, from -1 to 1 with the first row at -1, because rows
/// are read from there, and in its buffer, from 0 to 1.
fn corners(plane: &Plane, (width, height): (u32, u32)) -> [[f32; 4]; 4] {
    let (width, height) = (width as f32, height as f32);
    let [x, y, w, h] = plane.source.map(|value| value as f32 / 65536.0);
    let turned = |across: f32, down: f32| {
        // `DRM_MODE_REFLECT_X` and `_Y` come before the rotation, which is counter-clockwise.
        let (across, down) = match plane.rotation & 0xf {
            2 => (1.0 - down, across),
            4 => (1.0 - across, 1.0 - down),
            8 => (down, 1.0 - across),
            _ => (across, down),
        };
        let across = if plane.rotation & 0x10 != 0 {
            1.0 - across
        } else {
            across
        };
        let down = if plane.rotation & 0x20 != 0 {
            1.0 - down
        } else {
            down
        };
        (across, down)
    };
    [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].map(|(across, down)| {
        let (u, v) = turned(across, down);
        [
            (plane.x as f32 + across * plane.width as f32) / width * 2.0 - 1.0,
            (plane.y as f32 + down * plane.height as f32) / height * 2.0 - 1.0,
            (x + u * w) / plane.buffer_width as f32,
            (y + v * h) / plane.buffer_height as f32,
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plane(rotation: u32) -> Plane {
        Plane {
            width: 100,
            height: 200,
            source: [0, 0, 200 << 16, 100 << 16],
            buffer_width: 200,
            buffer_height: 100,
            rotation,
            ..Default::default()
        }
    }

    #[test]
    fn a_turned_plane_shows_its_corners_where_the_kernel_says() {
        let source =
            |rotation| corners(&plane(rotation), (100, 200)).map(|corner| (corner[2], corner[3]));
        // Upper left, upper right, lower left, lower right of the monitor.
        assert_eq!(source(1), [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]);
        // A quarter counter-clockwise: the upper right corner of the buffer is now at the upper left.
        assert_eq!(source(2), [(1.0, 0.0), (1.0, 1.0), (0.0, 0.0), (0.0, 1.0)]);
        assert_eq!(source(4), [(1.0, 1.0), (0.0, 1.0), (1.0, 0.0), (0.0, 0.0)]);
        assert_eq!(source(8), [(0.0, 1.0), (0.0, 0.0), (1.0, 1.0), (1.0, 0.0)]);
        assert_eq!(
            corners(&plane(1), (100, 200)).map(|corner| (corner[0], corner[1])),
            [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
        );
    }
}
