//! The browser under the client, where it runs in one: `web/host.js` holds the other side (`window.ro`).

use wasm_bindgen::prelude::*;

/// Rust and Lua's C library must share an allocator: both are in one memory.
mod allocator {
    use std::alloc::{GlobalAlloc, Layout};
    use std::ffi::c_void;

    struct CLibrary;

    unsafe extern "C" {
        fn posix_memalign(at: *mut *mut c_void, align: usize, size: usize) -> i32;
        fn free(at: *mut c_void);
    }

    unsafe impl GlobalAlloc for CLibrary {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let mut at = std::ptr::null_mut();
            match unsafe { posix_memalign(&mut at, layout.align().max(size_of::<usize>()), layout.size()) } {
                0 => at.cast(),
                _ => std::ptr::null_mut(),
            }
        }

        unsafe fn dealloc(&self, at: *mut u8, _: Layout) {
            unsafe { free(at.cast()) };
        }
    }

    #[global_allocator]
    static ALLOCATOR: CLibrary = CLibrary;
}

#[wasm_bindgen]
extern "C" {
    /// The data's file by its client path.
    #[wasm_bindgen(js_namespace = ro)]
    pub fn data(path: &str) -> Option<Vec<u8>>;
    /// A loose file of the client's folder (never the archive's copy), by its client path.
    #[wasm_bindgen(js_namespace = ro)]
    pub fn loose(path: &str) -> Option<Vec<u8>>;
    /// A file beside the client: `BGM/08.mp3`, `fonts/tahoma.ttf`.
    #[wasm_bindgen(js_namespace = ro)]
    pub fn disk(path: &str) -> Option<Vec<u8>>;
    /// The files under a folder beside the client, a line each, from the folder on.
    #[wasm_bindgen(js_namespace = ro)]
    pub fn listing(folder: &str) -> String;
    /// Every path of the data, a line each, fetched before the client starts.
    #[wasm_bindgen(js_namespace = ro, js_name = takeIndex)]
    pub fn take_index() -> String;
    /// Whether what this map was seen to need before is in; asks for it the first time.
    #[wasm_bindgen(js_namespace = ro)]
    pub fn scene(name: &str) -> bool;

    #[wasm_bindgen(js_namespace = ro)]
    pub fn saved(key: &str) -> Option<String>;
    #[wasm_bindgen(js_namespace = ro)]
    pub fn save(key: &str, text: &str);
    #[wasm_bindgen(js_namespace = ro)]
    pub fn forget(key: &str);

    /// Plays a song beside the client on a loop, or none; `volume` 0 to 1.
    #[wasm_bindgen(js_namespace = ro)]
    pub fn music(path: Option<String>, volume: f32);
    #[wasm_bindgen(js_namespace = ro, js_name = openPage)]
    pub fn open_page(address: &str);
    #[wasm_bindgen(js_namespace = ro, js_name = copyText)]
    pub fn copy_text(text: &str);
    /// The text last copied in the client or pasted into the page.
    #[wasm_bindgen(js_namespace = ro, js_name = pastedText)]
    pub fn pasted_text() -> String;
    /// Shows or hides the phone's keyboard: whether the client has a field to type in.
    #[wasm_bindgen(js_namespace = ro)]
    pub fn typing(what: u32);
    /// Loading is over (the page takes its cover off), or what it's at.
    #[wasm_bindgen(js_namespace = ro)]
    pub fn progress(text: &str);
    #[wasm_bindgen(js_namespace = ro)]
    pub fn log(text: &str);

    /// The client closed: the page starts it over.
    #[wasm_bindgen(js_namespace = ro)]
    pub fn quit();

    /// A connection through the web server to one of the game's.
    pub type Socket;
    #[wasm_bindgen(js_namespace = ro)]
    pub fn connect(port: u16, heard: &Closure<dyn FnMut(Vec<u8>)>, closed: &Closure<dyn FnMut()>) -> Socket;
    #[wasm_bindgen(method)]
    pub fn send(this: &Socket, bytes: &[u8]);
    #[wasm_bindgen(method)]
    pub fn close(this: &Socket);
    /// Closes it and hears nothing more of it.
    #[wasm_bindgen(method)]
    pub fn forget(this: &Socket);
}
