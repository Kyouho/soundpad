//! Las interfaces COM que Windows pide a un filtro de audio, escritas a mano.
//!
//! El servicio de audio crea los filtros «agregados»: otro objeto (el externo) se
//! hace pasar por ellos y lleva la cuenta de referencias. Por eso hay dos
//! `IUnknown`: el propio, que solo usa el externo, y el de las demás interfaces,
//! que lo reenvía todo al externo.

use core::ffi::c_void;
use std::{
    mem::offset_of,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::null_mut,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
    },
};

use nucleo::link::Link;

use crate::Processor;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Guid(u32, u16, u16, [u8; 8]);

const fn guid(value: u128) -> Guid {
    Guid(
        (value >> 96) as u32,
        (value >> 80) as u16,
        (value >> 64) as u16,
        (value as u64).to_be_bytes(),
    )
}

/// Filtro por programa, en el hueco de efectos de flujo. Windows no lo usa con
/// los programas que piden el micrófono sin procesar.
const CLSID_STREAM: Guid = guid(0x7C0B5E52_3D0C_4E1B_9A57_5B6F2D1E8A34);
/// El mismo filtro, en la lista de efectos de modo. Solo actúa en el modo sin
/// procesar, para que ningún programa oiga los sonidos dos veces.
const CLSID_MODE: Guid = guid(0x7C0B5E52_3D0C_4E1B_9A57_5B6F2D1E8A35);
const RAW: Guid = guid(0x9E90EA20_B493_4FD1_A1A8_7E1361A956CF);

const IUNKNOWN: Guid = guid(0x00000000_0000_0000_C000_000000000046);
const ICLASS_FACTORY: Guid = guid(0x00000001_0000_0000_C000_000000000046);
const IAPO: Guid = guid(0xFD7F2B29_24D0_4B5C_B177_592C39F9CA10);
const IAPO_RT: Guid = guid(0x9E1D6A6D_DDBC_4E95_A4C7_AD64BA37846C);
const IAPO_CONFIGURATION: Guid = guid(0x0E5ED805_ABA6_49C3_8F9A_2B8C889C4FA8);
const ISYSTEM_EFFECTS: Guid = guid(0x5FA00F27_ADD6_499A_8A9D_6B98521FA75B);
const ISYSTEM_EFFECTS2: Guid = guid(0xBAFE99D2_7436_44CE_9E0E_4D89AFBFFF56);
const IEEE_FLOAT: Guid = guid(0x00000003_0000_0010_8000_00AA00389B71);

const S_OK: i32 = 0;
const S_FALSE: i32 = 1;
const E_NOINTERFACE: i32 = 0x8000_4002_u32 as i32;
const E_POINTER: i32 = 0x8000_4003_u32 as i32;
const E_OUTOFMEMORY: i32 = 0x8007_000E_u32 as i32;
const CLASS_E_NOAGGREGATION: i32 = 0x8004_0110_u32 as i32;
const CLASS_E_CLASSNOTAVAILABLE: i32 = 0x8004_0111_u32 as i32;
const APOERR_FORMAT_NOT_SUPPORTED: i32 = 0x887D_0003_u32 as i32;
const APOERR_ALREADY_UNLOCKED: i32 = 0x887D_0006_u32 as i32;
const APOERR_NUM_CONNECTIONS_INVALID: i32 = 0x887D_0007_u32 as i32;
const APOERR_APO_LOCKED: i32 = 0x887D_000A_u32 as i32;

/// Mismas tramas, canales y bits a la entrada y a la salida, y puede trabajar
/// sobre el mismo búfer.
const FLAGS: u32 = 0xF;
const BUFFER_VALID: u32 = 1;
const BUFFER_SILENT: u32 = 2;

type This = *mut c_void;

#[repr(C)]
struct UnknownVtbl {
    query: unsafe extern "system" fn(This, *const Guid, *mut This) -> i32,
    add_ref: unsafe extern "system" fn(This) -> u32,
    release: unsafe extern "system" fn(This) -> u32,
}

#[repr(C)]
struct ApoVtbl {
    base: UnknownVtbl,
    reset: unsafe extern "system" fn(This) -> i32,
    latency: unsafe extern "system" fn(This, *mut i64) -> i32,
    registration: unsafe extern "system" fn(This, *mut *mut Registration) -> i32,
    initialize: unsafe extern "system" fn(This, u32, *const u8) -> i32,
    input_format: unsafe extern "system" fn(This, This, This, *mut This) -> i32,
    output_format: unsafe extern "system" fn(This, This, This, *mut This) -> i32,
    channel_count: unsafe extern "system" fn(This, *mut u32) -> i32,
}

#[repr(C)]
struct RtVtbl {
    base: UnknownVtbl,
    process:
        unsafe extern "system" fn(This, u32, *const *const Connection, u32, *const *mut Connection),
    input_frames: unsafe extern "system" fn(This, u32) -> u32,
    output_frames: unsafe extern "system" fn(This, u32) -> u32,
}

#[repr(C)]
struct ConfigurationVtbl {
    base: UnknownVtbl,
    lock: unsafe extern "system" fn(
        This,
        u32,
        *const *const Descriptor,
        u32,
        *const *const Descriptor,
    ) -> i32,
    unlock: unsafe extern "system" fn(This) -> i32,
}

#[repr(C)]
struct EffectsVtbl {
    base: UnknownVtbl,
    list: unsafe extern "system" fn(This, *mut *mut Guid, *mut u32, *mut c_void) -> i32,
}

/// APO_CONNECTION_PROPERTY
#[repr(C)]
struct Connection {
    buffer: usize,
    frames: u32,
    flags: u32,
    signature: u32,
}

/// APO_CONNECTION_DESCRIPTOR
#[repr(C)]
struct Descriptor {
    kind: i32,
    buffer: usize,
    max_frames: u32,
    format: This,
    signature: u32,
}

/// IAudioMediaType
#[repr(C)]
struct MediaTypeVtbl {
    base: UnknownVtbl,
    is_compressed: usize,
    is_equal: usize,
    format: usize,
    uncompressed: unsafe extern "system" fn(This, *mut Format) -> i32,
}

/// UNCOMPRESSEDAUDIOFORMAT
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct Format {
    kind: Guid,
    channels: u32,
    container_bytes: u32,
    valid_bits: u32,
    rate: f32,
    mask: u32,
}

/// APO_REG_PROPERTIES
#[repr(C)]
struct Registration {
    clsid: Guid,
    flags: u32,
    name: [u16; 256],
    copyright: [u16; 256],
    major: u32,
    minor: u32,
    min_inputs: u32,
    max_inputs: u32,
    min_outputs: u32,
    max_outputs: u32,
    max_instances: u32,
    interfaces: u32,
    interface: Guid,
}

#[repr(C)]
struct Filter {
    own: *const UnknownVtbl,
    apo: *const ApoVtbl,
    rt: *const RtVtbl,
    configuration: *const ConfigurationVtbl,
    effects: *const EffectsVtbl,
    clsid: Guid,
    outer: This,
    references: AtomicU32,
    channels: AtomicU32,
    raw: AtomicBool,
    /// Solo lo tocan el bloqueo y el desbloqueo, que nunca coinciden con el
    /// proceso de audio: el hilo de audio no espera aquí.
    state: Mutex<Option<State>>,
}

struct State {
    channels: usize,
    processor: Option<Processor<'static>>,
    /// Bloques procesados y cuántos llevaban sonidos, para el diagnóstico.
    blocks: u64,
    sounded: u64,
}

static OBJECTS: AtomicU32 = AtomicU32::new(0);

pub fn can_unload() -> i32 {
    if OBJECTS.load(SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

fn state(filter: &Filter) -> MutexGuard<'_, Option<State>> {
    filter.state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Puntero al filtro desde el puntero a una de sus interfaces.
macro_rules! filter {
    ($this:expr, $field:ident) => {{
        #[allow(unused_unsafe)]
        unsafe {
            &*$this.byte_sub(offset_of!(Filter, $field)).cast::<Filter>()
        }
    }};
}

/// `IUnknown` de una interfaz: reenvía al objeto externo.
macro_rules! forwarding {
    ($field:ident) => {{
        unsafe extern "system" fn query(this: This, iid: *const Guid, out: *mut This) -> i32 {
            let outer = filter!(this, $field).outer;
            unsafe { ((**outer.cast::<*const UnknownVtbl>()).query)(outer, iid, out) }
        }
        unsafe extern "system" fn add_ref(this: This) -> u32 {
            unsafe { retain(filter!(this, $field).outer) }
        }
        unsafe extern "system" fn release(this: This) -> u32 {
            let outer = filter!(this, $field).outer;
            unsafe { ((**outer.cast::<*const UnknownVtbl>()).release)(outer) }
        }
        UnknownVtbl {
            query,
            add_ref,
            release,
        }
    }};
}

unsafe fn retain(object: This) -> u32 {
    unsafe { ((**object.cast::<*const UnknownVtbl>()).add_ref)(object) }
}

static OWN: UnknownVtbl = UnknownVtbl {
    query: own_query,
    add_ref: own_add_ref,
    release: own_release,
};
static APO: ApoVtbl = ApoVtbl {
    base: forwarding!(apo),
    reset,
    latency,
    registration,
    initialize,
    input_format: negotiate,
    output_format: negotiate,
    channel_count,
};
static RT: RtVtbl = RtVtbl {
    base: forwarding!(rt),
    process,
    input_frames: same_frames,
    output_frames: same_frames,
};
static CONFIGURATION: ConfigurationVtbl = ConfigurationVtbl {
    base: forwarding!(configuration),
    lock,
    unlock,
};
static EFFECTS: EffectsVtbl = EffectsVtbl {
    base: forwarding!(effects),
    list: effects_list,
};

unsafe extern "system" fn own_query(this: This, iid: *const Guid, out: *mut This) -> i32 {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let offset = match unsafe { iid.read_unaligned() } {
        IUNKNOWN => offset_of!(Filter, own),
        IAPO => offset_of!(Filter, apo),
        IAPO_RT => offset_of!(Filter, rt),
        IAPO_CONFIGURATION => offset_of!(Filter, configuration),
        ISYSTEM_EFFECTS | ISYSTEM_EFFECTS2 => offset_of!(Filter, effects),
        _ => {
            unsafe { *out = null_mut() };
            return E_NOINTERFACE;
        }
    };
    unsafe {
        let interface = this.byte_add(offset);
        retain(interface);
        *out = interface;
    }
    S_OK
}

unsafe extern "system" fn own_add_ref(this: This) -> u32 {
    filter!(this, own).references.fetch_add(1, SeqCst) + 1
}

unsafe extern "system" fn own_release(this: This) -> u32 {
    let left = filter!(this, own).references.fetch_sub(1, SeqCst) - 1;
    if left == 0 {
        drop(unsafe { Box::from_raw(this.cast::<Filter>()) });
        OBJECTS.fetch_sub(1, SeqCst);
    }
    left
}

unsafe extern "system" fn reset(_: This) -> i32 {
    S_OK
}

unsafe extern "system" fn latency(_: This, time: *mut i64) -> i32 {
    if time.is_null() {
        return E_POINTER;
    }
    // La voz pasa sin retraso; solo esperan los sonidos.
    unsafe { *time = 0 };
    S_OK
}

unsafe extern "system" fn registration(this: This, out: *mut *mut Registration) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    let memory = allocate(size_of::<Registration>()).cast::<Registration>();
    unsafe { *out = memory };
    if memory.is_null() {
        return E_OUTOFMEMORY;
    }
    let mut name = [0; 256];
    for (slot, unit) in name.iter_mut().zip("Soundpad".encode_utf16()) {
        *slot = unit;
    }
    unsafe {
        memory.write(Registration {
            clsid: filter!(this, apo).clsid,
            flags: FLAGS,
            name,
            copyright: [0; 256],
            major: 1,
            minor: 0,
            min_inputs: 1,
            max_inputs: 1,
            min_outputs: 1,
            max_outputs: 1,
            max_instances: u32::MAX,
            interfaces: 1,
            interface: IAPO,
        })
    };
    S_OK
}

#[cfg(windows)]
fn allocate(bytes: usize) -> *mut c_void {
    unsafe { windows_sys::Win32::System::Com::CoTaskMemAlloc(bytes) }
}

#[cfg(not(windows))]
fn allocate(bytes: usize) -> *mut c_void {
    Box::leak(vec![0u64; bytes.div_ceil(8)].into_boxed_slice())
        .as_mut_ptr()
        .cast()
}

unsafe extern "system" fn initialize(this: This, size: u32, data: *const u8) -> i32 {
    // Posición del modo dentro de APOInitSystemEffects2.
    const MODE: usize = 64;
    let mode = (!data.is_null() && size as usize >= MODE + size_of::<Guid>())
        .then(|| unsafe { data.add(MODE).cast::<Guid>().read_unaligned() });
    let filter = filter!(this, apo);
    filter.raw.store(mode == Some(RAW), SeqCst);
    note(filter, &format!("inicio, {size} bytes, modo {mode:X?}"));
    S_OK
}

/// Lee un formato si es el que usa el motor de audio de Windows: `f32`.
unsafe fn read_format(media: This) -> Option<Format> {
    if media.is_null() {
        return None;
    }
    let mut format = Format {
        kind: IUNKNOWN,
        channels: 0,
        container_bytes: 0,
        valid_bits: 0,
        rate: 0.0,
        mask: 0,
    };
    let result =
        unsafe { ((**media.cast::<*const MediaTypeVtbl>()).uncompressed)(media, &mut format) };
    let usable = result >= 0
        && format.kind == IEEE_FLOAT
        && format.container_bytes == 4
        && (1..=64).contains(&format.channels)
        && (8_000.0..=768_000.0).contains(&format.rate);
    usable.then_some(format)
}

/// Acepta cualquier formato `f32` igual al del otro lado.
unsafe extern "system" fn negotiate(
    _: This,
    opposite: This,
    requested: This,
    supported: *mut This,
) -> i32 {
    if requested.is_null() || supported.is_null() {
        return E_POINTER;
    }
    unsafe {
        *supported = null_mut();
        let wanted = read_format(requested);
        let other = read_format(opposite);
        let matches = |a: Format, b: Format| a.channels == b.channels && a.rate == b.rate;
        let (answer, result) = match (wanted, other) {
            (Some(_), None) if opposite.is_null() => (requested, S_OK),
            (Some(a), Some(b)) if matches(a, b) => (requested, S_OK),
            // Propone el del otro lado.
            (_, Some(_)) => (opposite, S_FALSE),
            _ => return APOERR_FORMAT_NOT_SUPPORTED,
        };
        retain(answer);
        *supported = answer;
        result
    }
}

unsafe extern "system" fn channel_count(this: This, count: *mut u32) -> i32 {
    if count.is_null() {
        return E_POINTER;
    }
    unsafe { *count = filter!(this, apo).channels.load(SeqCst) };
    S_OK
}

unsafe extern "system" fn same_frames(_: This, frames: u32) -> u32 {
    frames
}

unsafe extern "system" fn effects_list(
    _: This,
    ids: *mut *mut Guid,
    count: *mut u32,
    _: *mut c_void,
) -> i32 {
    if ids.is_null() || count.is_null() {
        return E_POINTER;
    }
    // No anuncia ningún efecto: Windows no tiene nada que mostrar ni apagar.
    unsafe {
        *ids = null_mut();
        *count = 0;
    }
    S_OK
}

unsafe extern "system" fn lock(
    this: This,
    inputs: u32,
    input: *const *const Descriptor,
    outputs: u32,
    output: *const *const Descriptor,
) -> i32 {
    if inputs != 1 || outputs != 1 {
        return APOERR_NUM_CONNECTIONS_INVALID;
    }
    if input.is_null() || output.is_null() || unsafe { (*input).is_null() || (*output).is_null() } {
        return E_POINTER;
    }
    let filter = filter!(this, configuration);
    let mut state = state(filter);
    if state.is_some() {
        return APOERR_APO_LOCKED;
    }
    let formats = unsafe {
        (
            read_format((**input).format),
            read_format((**output).format),
        )
    };
    let (Some(from), Some(to)) = formats else {
        return APOERR_FORMAT_NOT_SUPPORTED;
    };
    if from.channels != to.channels || from.rate != to.rate {
        return APOERR_FORMAT_NOT_SUPPORTED;
    }
    let channels = from.channels as usize;
    // Sin enlace con el soundpad, la voz pasa tal cual.
    let ours = (filter.clsid == CLSID_MODE) == filter.raw.load(SeqCst);
    let processor = catch_unwind(|| {
        let link = shared_link().filter(|_| ours)?;
        Some(Processor::new(link, from.rate as u32, channels))
    })
    .ok()
    .flatten();
    let active = processor.is_some();
    note(
        filter,
        &format!(
            "abierto, {channels} canales, {} Hz, activo {active}",
            from.rate
        ),
    );
    *state = Some(State {
        channels,
        processor,
        blocks: 0,
        sounded: 0,
    });
    filter.channels.store(from.channels, SeqCst);
    S_OK
}

unsafe extern "system" fn unlock(this: This) -> i32 {
    let filter = filter!(this, configuration);
    match state(filter).take() {
        Some(state) => {
            note(
                filter,
                &format!(
                    "cerrado, {} bloques, {} con sonidos",
                    state.blocks, state.sounded
                ),
            );
            S_OK
        }
        None => APOERR_ALREADY_UNLOCKED,
    }
}

/// Apunta un paso en el diagnóstico, si el instalador lo activó.
fn note(filter: &Filter, text: &str) {
    let slot = if filter.clsid == CLSID_MODE {
        "modo"
    } else {
        "flujo"
    };
    #[cfg(windows)]
    crate::shared::note(&format!("{slot}: {text}"));
    #[cfg(not(windows))]
    let _ = (slot, text);
}

#[cfg(windows)]
fn shared_link() -> Option<&'static Link> {
    crate::shared::for_filter()
}

#[cfg(not(windows))]
fn shared_link() -> Option<&'static Link> {
    tests_link()
}

#[cfg(all(not(windows), not(test)))]
fn tests_link() -> Option<&'static Link> {
    None
}

unsafe extern "system" fn process(
    this: This,
    inputs: u32,
    input: *const *const Connection,
    outputs: u32,
    output: *const *mut Connection,
) {
    if inputs != 1 || outputs != 1 {
        return;
    }
    let (input, output) = unsafe { (&**input, &mut **output) };
    let (flags, frames) = (input.flags, input.frames as usize);
    output.frames = input.frames;
    output.flags = flags;
    if flags != BUFFER_VALID && flags != BUFFER_SILENT {
        return;
    }
    let silent = flags == BUFFER_SILENT;
    let (from, to) = (input.buffer as *const f32, output.buffer as *mut f32);
    // Nadie más lo tiene mientras hay audio; si pasara, este bloque se omite.
    let Ok(mut state) = filter!(this, rt).state.try_lock() else {
        output.flags = BUFFER_SILENT;
        return;
    };
    let Some(state) = state.as_mut() else {
        output.flags = BUFFER_SILENT;
        return;
    };
    let copy = |channels: usize| {
        if !silent && !std::ptr::eq(from, to) {
            unsafe { std::ptr::copy(from, to, frames * channels) };
        }
    };
    state.blocks += 1;
    let Some(processor) = &mut state.processor else {
        copy(state.channels);
        return;
    };
    let done = catch_unwind(AssertUnwindSafe(|| unsafe {
        processor.process(from, to, frames, silent)
    }));
    match done {
        Ok(true) => {
            output.flags = BUFFER_VALID;
            state.sounded += u64::from(processor.is_playing());
        }
        Ok(false) => output.flags = BUFFER_SILENT,
        // Un error nuestro no debe tumbar el audio de Windows.
        Err(_) => {
            state.processor = None;
            copy(state.channels);
        }
    }
}

#[repr(C)]
struct FactoryVtbl {
    base: UnknownVtbl,
    create: unsafe extern "system" fn(This, This, *const Guid, *mut This) -> i32,
    lock_server: unsafe extern "system" fn(This, i32) -> i32,
}

#[repr(C)]
struct Factory {
    vtbl: *const FactoryVtbl,
    clsid: Guid,
}
// Es solo un puntero a una tabla constante y un identificador.
unsafe impl Sync for Factory {}

static FACTORY: FactoryVtbl = FactoryVtbl {
    base: UnknownVtbl {
        query: factory_query,
        add_ref: always_one,
        release: always_one,
    },
    create,
    lock_server,
};
static STREAM_FACTORY: Factory = Factory {
    vtbl: &FACTORY,
    clsid: CLSID_STREAM,
};
static MODE_FACTORY: Factory = Factory {
    vtbl: &FACTORY,
    clsid: CLSID_MODE,
};

unsafe extern "system" fn always_one(_: This) -> u32 {
    1
}

unsafe extern "system" fn factory_query(this: This, iid: *const Guid, out: *mut This) -> i32 {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let known = matches!(unsafe { iid.read_unaligned() }, IUNKNOWN | ICLASS_FACTORY);
    unsafe { *out = if known { this } else { null_mut() } };
    if known { S_OK } else { E_NOINTERFACE }
}

unsafe extern "system" fn lock_server(_: This, on: i32) -> i32 {
    if on != 0 {
        OBJECTS.fetch_add(1, SeqCst);
    } else {
        OBJECTS.fetch_sub(1, SeqCst);
    }
    S_OK
}

unsafe extern "system" fn create(this: This, outer: This, iid: *const Guid, out: *mut This) -> i32 {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    unsafe { *out = null_mut() };
    // Quien agrega solo puede pedir el IUnknown propio.
    if !outer.is_null() && unsafe { iid.read_unaligned() } != IUNKNOWN {
        return CLASS_E_NOAGGREGATION;
    }
    let filter = Box::into_raw(Box::new(Filter {
        own: &OWN,
        apo: &APO,
        rt: &RT,
        configuration: &CONFIGURATION,
        effects: &EFFECTS,
        clsid: unsafe { (*this.cast::<Factory>()).clsid },
        outer,
        references: AtomicU32::new(1),
        channels: AtomicU32::new(0),
        raw: AtomicBool::new(false),
        state: Mutex::new(None),
    }));
    OBJECTS.fetch_add(1, SeqCst);
    let own = filter.cast::<c_void>();
    unsafe {
        if outer.is_null() {
            (*filter).outer = own;
        }
        let result = own_query(own, iid, out);
        own_release(own);
        result
    }
}

/// # Safety
/// Los punteros deben cumplir el contrato de `DllGetClassObject`.
pub unsafe fn class_object(clsid: *const Guid, iid: *const Guid, out: *mut This) -> i32 {
    if out.is_null() || clsid.is_null() {
        return E_POINTER;
    }
    unsafe { *out = null_mut() };
    let factory = match unsafe { clsid.read_unaligned() } {
        CLSID_STREAM => &raw const STREAM_FACTORY,
        CLSID_MODE => &raw const MODE_FACTORY,
        _ => return CLASS_E_CLASSNOTAVAILABLE,
    };
    unsafe { factory_query(factory.cast_mut().cast(), iid, out) }
}

const _: () = {
    assert!(size_of::<Connection>() == 24);
    assert!(size_of::<Descriptor>() == 40);
    assert!(size_of::<Format>() == 36);
    assert!(size_of::<Registration>() == 1092);
};

#[cfg(test)]
mod tests;
#[cfg(all(test, not(windows)))]
use tests::tests_link;
