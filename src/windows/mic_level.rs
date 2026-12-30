//! Cuida el volumen del micrófono de Windows mientras suenan sonidos.
//!
//! WhatsApp y otros programas lo bajan solos al oír algo fuerte y luego no lo
//! suben, así que la voz se queda baja.

use std::time::{Duration, Instant};

use windows::Win32::{
    Media::Audio::{
        Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
        eConsole,
    },
    System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
};

/// Cada cuánto se mira. Solo ocurre mientras se cuida.
pub const CHECK: Duration = Duration::from_millis(250);
/// Lo que se sigue cuidando después del último sonido.
const AFTER: Duration = Duration::from_secs(10);
/// Diferencia que no se oye y que Windows introduce al redondear.
const TOLERANCE: f32 = 0.01;

pub struct MicLevel {
    volume: IAudioEndpointVolume,
    level: f32,
    until: Instant,
}

// SAFETY: el objeto se crea en el apartamento multihilo de COM, que permite
// usarlo desde cualquier hilo.
unsafe impl Send for MicLevel {}

impl MicLevel {
    /// Recuerda el volumen actual del micrófono predeterminado.
    pub fn watch(sound_end: Instant) -> windows::core::Result<Self> {
        // SAFETY: llamadas COM normales; si el hilo ya usa COM, basta con eso.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let volume: IAudioEndpointVolume = devices
                .GetDefaultAudioEndpoint(eCapture, eConsole)?
                .Activate(CLSCTX_ALL, None)?;
            let level = volume.GetMasterVolumeLevelScalar()?;
            Ok(Self {
                volume,
                level,
                until: sound_end + AFTER,
            })
        }
    }

    pub fn extend(&mut self, sound_end: Instant) {
        self.until = self.until.max(sound_end + AFTER);
    }

    /// Los sonidos se detuvieron antes de acabar.
    pub fn stopped(&mut self) {
        self.until = Instant::now() + AFTER;
    }

    /// Repone el volumen si alguien lo bajó. Devuelve si hay que seguir.
    pub fn check(&mut self) -> bool {
        // SAFETY: `volume` sigue vivo; si el micrófono se desconectó, da error.
        let now = unsafe { self.volume.GetMasterVolumeLevelScalar() };
        let Ok(now) = now else { return false };
        if now > self.level {
            // Subirlo solo lo hace la persona.
            self.level = now;
        } else if now < self.level - TOLERANCE {
            let _ = unsafe {
                self.volume
                    .SetMasterVolumeLevelScalar(self.level, std::ptr::null())
            };
        }
        Instant::now() < self.until
    }
}
