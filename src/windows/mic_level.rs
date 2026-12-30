//! Mantiene el volumen del micrófono de Windows en el nivel elegido.
//!
//! WhatsApp y otros programas lo cambian solos según lo fuerte que oyen, y la
//! voz se queda baja. Windows avisa de cada cambio, así que no hay que vigilar.

use std::sync::mpsc::Sender;

use windows::{
    Win32::{
        Media::Audio::{
            AUDIO_VOLUME_NOTIFICATION_DATA,
            Endpoints::{
                IAudioEndpointVolume, IAudioEndpointVolumeCallback,
                IAudioEndpointVolumeCallback_Impl,
            },
            IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole,
        },
        System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
    },
    core::{GUID, Result, implement},
};

use super::app::Event;

/// Marca nuestros propios cambios, para no responder a ellos.
const OURS: GUID = GUID::from_u128(0x5E0C7F0E_9D1B_4C57_8A0E_3B1B7E64C2D1);
/// Diferencia que introduce Windows al redondear.
const TOLERANCE: f32 = 0.005;

pub struct MicLevel {
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}

// SAFETY: el objeto se crea en el apartamento multihilo de COM, que permite
// usarlo desde cualquier hilo.
unsafe impl Send for MicLevel {}

impl MicLevel {
    /// Envía `Event::MicLevelChanged` cuando otro programa cambia el volumen del
    /// micrófono predeterminado.
    pub fn watch(events: Sender<Event>) -> Result<Self> {
        // SAFETY: llamadas COM normales; si el hilo ya usa COM, basta con eso.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let volume: IAudioEndpointVolume = devices
                .GetDefaultAudioEndpoint(eCapture, eConsole)?
                .Activate(CLSCTX_ALL, None)?;
            let callback = Callback { events }.into();
            volume.RegisterControlChangeNotify(&callback)?;
            Ok(Self { volume, callback })
        }
    }

    pub fn set(&self, percent: u8) -> Result<()> {
        let level = percent.min(100) as f32 / 100.0;
        // SAFETY: `volume` sigue vivo; si el micrófono se desconectó, da error.
        unsafe {
            if (self.volume.GetMasterVolumeLevelScalar()? - level).abs() > TOLERANCE {
                self.volume.SetMasterVolumeLevelScalar(level, &OURS)?;
            }
        }
        Ok(())
    }
}

impl Drop for MicLevel {
    fn drop(&mut self) {
        // SAFETY: es el mismo aviso que se registró.
        let _ = unsafe { self.volume.UnregisterControlChangeNotify(&self.callback) };
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct Callback {
    events: Sender<Event>,
}

impl IAudioEndpointVolumeCallback_Impl for Callback_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        // SAFETY: Windows entrega datos válidos durante la llamada.
        if unsafe { data.as_ref() }.is_some_and(|data| data.guidEventContext != OURS) {
            let _ = self.events.send(Event::MicLevelChanged);
        }
        Ok(())
    }
}
