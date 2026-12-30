//! Se comporta como el servicio de audio: agrega el filtro, negocia el formato
//! y le pasa bloques.

use super::*;
use std::sync::OnceLock;

fn link() -> &'static Link {
    static LINK: OnceLock<&'static Link> = OnceLock::new();
    LINK.get_or_init(|| {
        let link: &'static Link = Box::leak(unsafe { Box::<Link>::new_zeroed().assume_init() });
        link.open();
        link
    })
}

pub fn tests_link() -> Option<&'static Link> {
    Some(link())
}

#[repr(C)]
struct Outer {
    vtbl: *const UnknownVtbl,
    references: AtomicU32,
    inner: This,
}

unsafe extern "system" fn outer_query(this: This, iid: *const Guid, out: *mut This) -> i32 {
    unsafe {
        if *iid == IUNKNOWN {
            retain(this);
            *out = this;
            return S_OK;
        }
        let inner = (*this.cast::<Outer>()).inner;
        ((**inner.cast::<*const UnknownVtbl>()).query)(inner, iid, out)
    }
}
unsafe extern "system" fn outer_add_ref(this: This) -> u32 {
    unsafe { (*this.cast::<Outer>()).references.fetch_add(1, SeqCst) + 1 }
}
unsafe extern "system" fn outer_release(this: This) -> u32 {
    unsafe { (*this.cast::<Outer>()).references.fetch_sub(1, SeqCst) - 1 }
}
static OUTER: UnknownVtbl = UnknownVtbl {
    query: outer_query,
    add_ref: outer_add_ref,
    release: outer_release,
};

#[repr(C)]
struct Media {
    vtbl: *const MediaTypeVtbl,
    references: AtomicU32,
    format: Format,
}
unsafe extern "system" fn media_add_ref(this: This) -> u32 {
    unsafe { (*this.cast::<Media>()).references.fetch_add(1, SeqCst) + 1 }
}
unsafe extern "system" fn media_format(this: This, out: *mut Format) -> i32 {
    unsafe { *out = (*this.cast::<Media>()).format };
    S_OK
}
static MEDIA: MediaTypeVtbl = MediaTypeVtbl {
    base: UnknownVtbl {
        query: outer_query,
        add_ref: media_add_ref,
        release: always_one,
    },
    is_compressed: 0,
    is_equal: 0,
    format: 0,
    uncompressed: media_format,
};

fn media(channels: u32, rate: f32, kind: Guid) -> Media {
    let format = Format {
        kind,
        channels,
        container_bytes: 4,
        valid_bits: 32,
        rate,
        mask: 0,
    };
    Media {
        vtbl: &MEDIA,
        references: AtomicU32::new(1),
        format,
    }
}

fn this<T>(value: &mut T) -> This {
    (value as *mut T).cast()
}

unsafe fn vtbl<T>(object: This) -> &'static T {
    unsafe { &**object.cast::<*const T>() }
}

fn factory() -> This {
    let mut factory = null_mut();
    assert_eq!(
        unsafe { class_object(&CLSID_STREAM, &ICLASS_FACTORY, &mut factory) },
        S_OK
    );
    factory
}

/// La cuenta de objetos es de todo el proceso: las pruebas van de una en una.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

#[test]
fn works_like_the_audio_service_expects() {
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let factory = factory();
        let mut outer = Outer {
            vtbl: &OUTER,
            references: AtomicU32::new(1),
            inner: null_mut(),
        };
        let outer_ptr = this(&mut outer);
        let mut inner = null_mut();
        let create = vtbl::<FactoryVtbl>(factory).create;
        // Agregado solo puede pedirse IUnknown.
        assert_eq!(
            create(factory, outer_ptr, &IAPO, &mut inner),
            CLASS_E_NOAGGREGATION
        );
        assert_eq!(create(factory, outer_ptr, &IUNKNOWN, &mut inner), S_OK);
        outer.inner = inner;
        assert_eq!(can_unload(), S_FALSE);

        // Todas las interfaces se alcanzan desde cualquiera y cuentan en el externo.
        let mut found = [null_mut(); 5];
        let iids = [
            IAPO,
            IAPO_RT,
            IAPO_CONFIGURATION,
            ISYSTEM_EFFECTS,
            ISYSTEM_EFFECTS2,
        ];
        for (iid, slot) in iids.iter().zip(&mut found) {
            assert_eq!(outer_query(outer_ptr, iid, slot), S_OK);
            let mut identity = null_mut();
            assert_eq!(
                (vtbl::<UnknownVtbl>(*slot).query)(*slot, &IUNKNOWN, &mut identity),
                S_OK
            );
            assert_eq!(identity, outer_ptr);
            outer_release(identity);
        }
        assert_eq!(outer.references.load(SeqCst), 6);
        assert_eq!(filter!(inner, own).references.load(SeqCst), 1);
        let [apo, rt, configuration, effects, _] = found;

        let mut properties = null_mut();
        assert_eq!(
            (vtbl::<ApoVtbl>(apo).registration)(apo, &mut properties),
            S_OK
        );
        assert_eq!((*properties).clsid, CLSID_STREAM);
        let (mut list, mut count) = (null_mut(), 9);
        assert_eq!(
            (vtbl::<EffectsVtbl>(effects).list)(effects, &mut list, &mut count, null_mut()),
            S_OK
        );
        assert_eq!(count, 0);

        // Formatos.
        let negotiate = vtbl::<ApoVtbl>(apo).input_format;
        let mut stereo = media(2, 48_000.0, IEEE_FLOAT);
        let mut mono = media(1, 48_000.0, IEEE_FLOAT);
        let mut integer = media(2, 48_000.0, IUNKNOWN);
        let mut chosen = null_mut();
        let stereo_ptr = this(&mut stereo);
        assert_eq!(negotiate(apo, null_mut(), stereo_ptr, &mut chosen), S_OK);
        assert_eq!(chosen, stereo_ptr);
        assert_eq!(
            negotiate(apo, stereo_ptr, this(&mut mono), &mut chosen),
            S_FALSE
        );
        assert_eq!(chosen, stereo_ptr);
        assert_eq!(
            negotiate(apo, null_mut(), this(&mut integer), &mut chosen),
            APOERR_FORMAT_NOT_SUPPORTED
        );
        assert!(chosen.is_null());

        // Audio.
        let descriptor = |format| Descriptor {
            kind: 0,
            buffer: 0,
            max_frames: 480,
            format,
            signature: 0,
        };
        let good = descriptor(stereo_ptr);
        let bad = descriptor(this(&mut mono));
        let config = vtbl::<ConfigurationVtbl>(configuration);
        assert_eq!(
            (config.lock)(configuration, 1, &(&raw const good), 1, &(&raw const bad)),
            APOERR_FORMAT_NOT_SUPPORTED
        );
        assert_eq!((config.unlock)(configuration), APOERR_ALREADY_UNLOCKED);
        assert_eq!(
            (config.lock)(configuration, 1, &(&raw const good), 1, &(&raw const good)),
            S_OK
        );
        assert_eq!(
            (config.lock)(configuration, 1, &(&raw const good), 1, &(&raw const good)),
            APOERR_APO_LOCKED
        );

        let mut voice = [0.25f32; 960];
        let mut out = [9.0f32; 960];
        let run = |flags, voice: &mut [f32; 960], out: &mut [f32; 960]| {
            let input = Connection {
                buffer: voice.as_ptr() as usize,
                frames: 480,
                flags,
                signature: 0,
            };
            let mut output = Connection {
                buffer: out.as_mut_ptr() as usize,
                frames: 0,
                flags: 0,
                signature: 0,
            };
            (vtbl::<RtVtbl>(rt).process)(rt, 1, &(&raw const input), 1, &(&raw mut output));
            assert_eq!(output.frames, 480);
            output.flags
        };
        assert_eq!(run(BUFFER_VALID, &mut voice, &mut out), BUFFER_VALID);
        assert_eq!(out, voice);
        assert_eq!(run(BUFFER_SILENT, &mut voice, &mut out), BUFFER_SILENT);
        link().set_active(true);
        link().write(&[0.5; 4_800]);
        assert_eq!(run(BUFFER_VALID, &mut voice, &mut out), BUFFER_VALID);
        assert!((out[959] - 0.75).abs() < 1e-3);
        assert_eq!(run(BUFFER_SILENT, &mut voice, &mut out), BUFFER_VALID);
        assert!((out[959] - 0.5).abs() < 1e-3);
        assert_eq!((config.unlock)(configuration), S_OK);

        for interface in found {
            (vtbl::<UnknownVtbl>(interface).release)(interface);
        }
        assert_eq!(outer.references.load(SeqCst), 1);
        assert_eq!(own_release(inner), 0);
        assert_eq!(can_unload(), S_OK);
    }
}

/// Cada hueco actúa en sus modos y nunca los dos a la vez.
#[test]
fn only_one_slot_is_active_per_mode() {
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    for (clsid, raw, active) in [
        (CLSID_STREAM, false, true),
        (CLSID_STREAM, true, false),
        (CLSID_MODE, false, false),
        (CLSID_MODE, true, true),
    ] {
        unsafe {
            let (mut factory, mut own) = (null_mut(), null_mut());
            assert_eq!(class_object(&clsid, &ICLASS_FACTORY, &mut factory), S_OK);
            let create = vtbl::<FactoryVtbl>(factory).create;
            assert_eq!(create(factory, null_mut(), &IUNKNOWN, &mut own), S_OK);
            let filter = &*own.cast::<Filter>();
            let apo = own.byte_add(offset_of!(Filter, apo));
            let configuration = own.byte_add(offset_of!(Filter, configuration));

            let mut data = [0u8; 88];
            if raw {
                data[64..80].copy_from_slice(&std::mem::transmute::<Guid, [u8; 16]>(RAW));
            }
            assert_eq!((APO.initialize)(apo, 88, data.as_ptr()), S_OK);
            let mut stereo = media(2, 48_000.0, IEEE_FLOAT);
            let good = Descriptor {
                kind: 0,
                buffer: 0,
                max_frames: 480,
                format: this(&mut stereo),
                signature: 0,
            };
            let good = &raw const good;
            assert_eq!(
                (CONFIGURATION.lock)(configuration, 1, &good, 1, &good),
                S_OK
            );
            assert_eq!(state(filter).as_ref().unwrap().processor.is_some(), active);
            assert_eq!((CONFIGURATION.unlock)(configuration), S_OK);
            own_release(own);
        }
    }
}
