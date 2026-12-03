//! GStreamer's NVIDIA decoders (plugin `nvcodec`) stall inside GTK's media
//! backend on this driver: two frames, then nothing, at 100 % CPU. Inline
//! videos play through GTK, so codey drops those decoders to rank NONE in its
//! own registry and GStreamer picks the software decoders. The stage (WebKit's
//! own processes) and programs run in the terminal are not affected.
//!
//! GTK links GStreamer itself; the functions are looked up at runtime so codey
//! needs no GStreamer development package to build.

use gtk::glib;
use std::ffi::{CStr, c_char, c_void};

#[repr(C)]
struct GList {
    data: *mut c_void,
    next: *mut GList,
    prev: *mut GList,
}

unsafe fn sym<T>(name: &CStr) -> Option<T> {
    let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    (!p.is_null()).then(|| unsafe { std::mem::transmute_copy(&p) })
}

pub fn avoid_nvidia_decoders() {
    type Init = unsafe extern "C" fn(*mut i32, *mut *mut *mut c_char);
    type RegistryGet = unsafe extern "C" fn() -> *mut c_void;
    type ByPlugin = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut GList;
    type SetRank = unsafe extern "C" fn(*mut c_void, u32);
    type GetName = unsafe extern "C" fn(*mut c_void) -> *mut c_char;
    type ListFree = unsafe extern "C" fn(*mut GList);
    unsafe {
        let (Some(init), Some(registry), Some(by_plugin), Some(set_rank), Some(get_name), Some(free)) = (
            sym::<Init>(c"gst_init"),
            sym::<RegistryGet>(c"gst_registry_get"),
            sym::<ByPlugin>(c"gst_registry_get_feature_list_by_plugin"),
            sym::<SetRank>(c"gst_plugin_feature_set_rank"),
            sym::<GetName>(c"gst_object_get_name"),
            sym::<ListFree>(c"gst_plugin_feature_list_free"),
        ) else {
            return;
        };
        init(std::ptr::null_mut(), std::ptr::null_mut());
        let list = by_plugin(registry(), c"nvcodec".as_ptr());
        let mut node = list;
        while !node.is_null() {
            let feature = (*node).data;
            let name = get_name(feature);
            if !name.is_null() {
                if CStr::from_ptr(name).to_bytes().ends_with(b"dec") {
                    set_rank(feature, 0);
                }
                glib::ffi::g_free(name.cast());
            }
            node = (*node).next;
        }
        free(list);
    }
}
