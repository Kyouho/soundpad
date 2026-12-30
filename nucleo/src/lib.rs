//! Audio que comparten el soundpad y su filtro de micrófono.

pub mod link;
pub mod mic;
pub mod resample;

/// Deja intacto lo que esté bajo 0,8 y comprime el resto sin pasar de 1.
pub fn soft_limit(x: f32) -> f32 {
    const KNEE: f32 = 0.8;
    let level = x.abs();
    if level <= KNEE {
        return x;
    }
    (KNEE + (1.0 - KNEE) * ((level - KNEE) / (1.0 - KNEE)).tanh()).copysign(x)
}
