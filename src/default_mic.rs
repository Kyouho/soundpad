//! Decide qué micrófono predeterminado poner al abrir y cuál devolver al cerrar.
//!
//! Windows guarda tres: el general, el multimedia y el de comunicaciones.

pub const ROLES: usize = 3;

/// Identificadores de Windows, uno por uso.
pub type Mics = [Option<String>; ROLES];
pub type Previous = Mics;

/// Lo que hay que recordar antes de poner el cable. Si el cable ya estaba
/// puesto, conserva lo recordado: es de una vez que se cerró de golpe.
pub fn remember(current: &Mics, cable: &str, previous: Option<&Previous>) -> Previous {
    std::array::from_fn(|role| match &current[role] {
        Some(id) if id != cable => Some(id.clone()),
        _ => previous.and_then(|p| p[role].clone()),
    })
}

/// Lo que hay que volver a poner. Respeta lo que la persona haya cambiado
/// mientras tanto.
pub fn restore(current: &Mics, cable: &str, previous: &Previous) -> Mics {
    std::array::from_fn(|role| match &current[role] {
        Some(id) if id != cable => None,
        _ => previous[role].clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mics(ids: [&str; ROLES]) -> Mics {
        ids.map(|id| (!id.is_empty()).then(|| id.to_owned()))
    }

    #[test]
    fn puts_back_what_was_there() {
        let before = mics(["real", "real", "casco"]);
        let previous = remember(&before, "cable", None);
        assert_eq!(restore(&mics(["cable"; 3]), "cable", &previous), before);
    }

    #[test]
    fn survives_a_crash() {
        let previous = remember(&mics(["real"; 3]), "cable", None);
        // Al reabrir, el predeterminado sigue siendo el cable.
        let previous = remember(&mics(["cable"; 3]), "cable", Some(&previous));
        assert_eq!(previous, mics(["real"; 3]));
    }

    #[test]
    fn respects_changes_made_meanwhile() {
        let previous = mics(["real"; 3]);
        let now = mics(["nuevo", "cable", "nuevo"]);
        assert_eq!(restore(&now, "cable", &previous), mics(["", "real", ""]));
    }

    #[test]
    fn leaves_the_cable_if_it_was_chosen_by_hand() {
        let previous = remember(&mics(["cable"; 3]), "cable", None);
        assert_eq!(
            restore(&mics(["cable"; 3]), "cable", &previous),
            mics([""; 3])
        );
    }
}
