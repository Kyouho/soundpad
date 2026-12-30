//! Filtro de audio de Windows (APO). Windows lo carga en su servicio de audio y
//! le pasa la voz del micrófono; el filtro le suma los sonidos del soundpad.
//!
//! Con el soundpad cerrado la voz sale idéntica a como entró.

mod com;
mod processor;
#[cfg(windows)]
pub mod shared;

pub use com::{CLSID_TEXT, class_object};
pub use processor::Processor;

#[cfg(windows)]
#[unsafe(no_mangle)]
unsafe extern "system" fn DllGetClassObject(
    clsid: *const com::Guid,
    iid: *const com::Guid,
    object: *mut *mut core::ffi::c_void,
) -> i32 {
    unsafe { class_object(clsid, iid, object) }
}

#[cfg(windows)]
#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> i32 {
    com::can_unload()
}
